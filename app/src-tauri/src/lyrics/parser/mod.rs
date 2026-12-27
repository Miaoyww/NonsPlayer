use std::{
    cmp::Reverse,
    collections::{BTreeMap, BinaryHeap},
    panic::{catch_unwind, AssertUnwindSafe},
};

use amll_lyric::{lrc, qrc, yrc, LyricLineOwned};
use quick_xml::{events::Event, Reader};
use serde::{Deserialize, Serialize};
use ttml_processor::{
    amll::{to_amll_lyrics, to_ttml_result, AmllLyricLine, AmllLyricResult, AmllLyricWord},
    generate_ttml,
    model::TTMLResult,
    GeneratorConfig,
};

use crate::{
    infrastructure::diagnostics,
    model::{Lyrics, MAX_LYRIC_BYTES},
};

const AUXILIARY_TOLERANCE_MS: u64 = 500;
const FALLBACK_LINE_DURATION_MS: u64 = 5_000;
const MAX_TIMESTAMP_MS: u64 = 59_999_999;
const MAX_XML_DEPTH: usize = 256;

mod auxiliary;
mod generate;
mod local_lrc;
mod prepare;
#[cfg(test)]
mod tests;

use auxiliary::*;
use generate::*;
use local_lrc::*;
pub use prepare::valid_ttml;
use prepare::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum LyricTiming {
    Word,
    Line,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ParsedLyricWord {
    pub start_time: u32,
    pub end_time: u32,
    pub word: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ParsedLyricLine {
    pub words: Vec<ParsedLyricWord>,
    pub translated_lyric: String,
    pub roman_lyric: String,
    pub start_time: u32,
    pub end_time: u32,
    #[serde(rename = "isBG")]
    pub is_bg: bool,
    pub is_duet: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ParsedLyrics {
    pub source: String,
    pub format: String,
    pub timing: LyricTiming,
    pub effective_offset_ms: i64,
    pub lines: Vec<ParsedLyricLine>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GeneratedTtml {
    pub(crate) content: String,
    pub(crate) timing: LyricTiming,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConvertStage {
    Input,
    Parse,
    Normalize,
    Generate,
    Output,
}

impl ConvertStage {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Input => "input",
            Self::Parse => "parse",
            Self::Normalize => "normalize",
            Self::Generate => "generate",
            Self::Output => "output",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ConversionError {
    pub(crate) stage: ConvertStage,
    pub(crate) detail: String,
}

impl ConversionError {
    pub(crate) fn new(stage: ConvertStage, detail: impl Into<String>) -> Self {
        Self {
            stage,
            detail: detail.into(),
        }
    }
}

impl std::fmt::Display for ConversionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.stage.as_str(), self.detail)
    }
}

impl std::error::Error for ConversionError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LyricCue {
    pub(crate) start_ms: u64,
    pub(crate) end_ms: u64,
}

pub(crate) enum PreparedLyrics {
    Rich {
        #[allow(dead_code)]
        source: String,
        #[allow(dead_code)]
        format: String,
        timing: LyricTiming,
        line_timing: bool,
        result: Box<TTMLResult>,
        raw_ttml: Option<String>,
    },
    Legacy {
        #[allow(dead_code)]
        source: String,
        #[allow(dead_code)]
        format: String,
        timing: LyricTiming,
        lines: Vec<PreparedLine>,
    },
}

impl PreparedLyrics {
    #[allow(dead_code)] // Called by `track_parsed_lyrics` / `local_track_parsed_lyrics` and unit tests.
    pub(crate) fn into_parsed_lyrics(self, effective_offset_ms: i64) -> ParsedLyrics {
        match self {
            Self::Rich {
                source,
                format,
                timing,
                result,
                ..
            } => {
                let amll = to_amll_lyrics(*result, None);
                let lines = amll.lines.into_iter().map(amll_line_to_parsed).collect();
                ParsedLyrics {
                    source,
                    format,
                    timing,
                    effective_offset_ms,
                    lines,
                }
            }
            Self::Legacy {
                source,
                format,
                timing,
                lines,
            } => {
                let lines = lines.into_iter().map(prepared_line_to_parsed).collect();
                ParsedLyrics {
                    source,
                    format,
                    timing,
                    effective_offset_ms,
                    lines,
                }
            }
        }
    }

    pub(crate) fn generate_ttml(&self) -> Result<GeneratedTtml, ConversionError> {
        let output = match self {
            Self::Rich {
                timing,
                raw_ttml: Some(content),
                ..
            } => GeneratedTtml {
                content: content.clone(),
                timing: *timing,
            },
            Self::Rich {
                timing,
                line_timing,
                result,
                raw_ttml: None,
                ..
            } => generate_rich(result, *timing, *line_timing)?,
            Self::Legacy { timing, lines, .. } => generate_legacy(lines, *timing)?,
        };
        if output.content.len() > MAX_LYRIC_BYTES {
            return Err(ConversionError::new(
                ConvertStage::Output,
                "TTML exceeds 2 MiB",
            ));
        }
        Ok(output)
    }
}

#[allow(dead_code)] // Direct entry point for structured lyric parsing and unit tests.
pub(crate) fn parse(
    lyrics: &Lyrics,
    duration_ms: u64,
    cue: Option<LyricCue>,
    effective_offset_ms: i64,
) -> Result<ParsedLyrics, ConversionError> {
    parse_prepared(lyrics, duration_ms, cue)
        .map(|prepared| prepared.into_parsed_lyrics(effective_offset_ms))
}

pub(crate) fn parse_prepared(
    lyrics: &Lyrics,
    duration_ms: u64,
    cue: Option<LyricCue>,
) -> Result<PreparedLyrics, ConversionError> {
    ensure_input_size(lyrics)?;
    let cue = cue.filter(|_| lyrics.source == "local");
    match catch_unwind(AssertUnwindSafe(|| parse_inner(lyrics, duration_ms, cue))) {
        Ok(Ok(output)) => Ok(output),
        Ok(Err(error)) => {
            diagnostics::warn(
                &format!("lyrics.parse.{}", error.stage.as_str()),
                &error.detail,
            );
            Err(error)
        }
        Err(panic) => {
            let detail = panic_message(panic);
            diagnostics::warn("lyrics.parse.panic", &detail);
            Err(ConversionError::new(ConvertStage::Parse, detail))
        }
    }
}

#[allow(dead_code)] // Compatibility wrapper for TTML conversion callers and unit tests.
pub(crate) fn convert(
    lyrics: &Lyrics,
    duration_ms: u64,
    cue: Option<LyricCue>,
) -> Result<GeneratedTtml, ConversionError> {
    let prepared = parse_prepared(lyrics, duration_ms, cue)?;
    match catch_unwind(AssertUnwindSafe(|| prepared.generate_ttml())) {
        Ok(Ok(output)) => Ok(output),
        Ok(Err(error)) => {
            diagnostics::warn(
                &format!("lyrics.convert.{}", error.stage.as_str()),
                &error.detail,
            );
            Err(error)
        }
        Err(panic) => {
            let detail = panic_message(panic);
            diagnostics::warn("lyrics.convert.panic", &detail);
            Err(ConversionError::new(ConvertStage::Generate, detail))
        }
    }
}

fn parse_inner(
    lyrics: &Lyrics,
    duration_ms: u64,
    cue: Option<LyricCue>,
) -> Result<PreparedLyrics, ConversionError> {
    match lyrics.format.as_str() {
        "ttml" => parse_ttml_prepared(lyrics, duration_ms, cue),
        "qrc" | "yrc" | "lrc" => parse_timed_prepared(lyrics, duration_ms, cue),
        format => Err(ConversionError::new(
            ConvertStage::Input,
            format!("unsupported format {format}"),
        )),
    }
}

fn parse_ttml_prepared(
    lyrics: &Lyrics,
    duration_ms: u64,
    cue: Option<LyricCue>,
) -> Result<PreparedLyrics, ConversionError> {
    if !valid_ttml(&lyrics.content) {
        return Err(ConversionError::new(
            ConvertStage::Parse,
            "invalid TTML envelope",
        ));
    }
    let mut parsed = ttml_processor::parse_ttml(&lyrics.content)
        .map_err(|error| ConversionError::new(ConvertStage::Parse, error.to_string()))?;
    if parsed.lines.is_empty() {
        return Err(ConversionError::new(
            ConvertStage::Parse,
            "TTML has no lines",
        ));
    }
    let timing = parsed
        .metadata
        .timing_mode
        .as_deref()
        .map(|mode| {
            if mode.eq_ignore_ascii_case("Line") {
                LyricTiming::Line
            } else {
                LyricTiming::Word
            }
        })
        .unwrap_or_else(|| {
            if parsed
                .lines
                .iter()
                .any(|line| line.words.as_ref().is_some_and(|words| words.len() > 1))
            {
                LyricTiming::Word
            } else {
                LyricTiming::Line
            }
        });
    if lyrics.translation.is_none() && lyrics.romanization.is_none() && cue.is_none() {
        let line_timing = timing == LyricTiming::Line && !has_word_level_rich_content(&parsed);
        return Ok(PreparedLyrics::Rich {
            source: lyrics.source.clone(),
            format: lyrics.format.clone(),
            timing,
            line_timing,
            result: Box::new(parsed),
            raw_ttml: Some(lyrics.content.clone()),
        });
    }

    let mut starts = Vec::new();
    for line in &parsed.lines {
        starts.push(u64::from(line.start_time));
        if let Some(background) = &line.background_vocal {
            starts.push(u64::from(background.start_time));
        }
    }
    let translations = parse_auxiliary(lyrics.translation.as_deref().unwrap_or_default())?;
    let romanizations = parse_auxiliary(lyrics.romanization.as_deref().unwrap_or_default())?;
    let translations = match_auxiliary(&starts, &translations);
    let romanizations = match_auxiliary(&starts, &romanizations);
    let mut target = 0usize;
    for line in &mut parsed.lines {
        merge_rich_auxiliary(
            &mut line.translations,
            &mut line.romanizations,
            translations[target].as_deref(),
            romanizations[target].as_deref(),
        );
        target += 1;
        if let Some(background) = &mut line.background_vocal {
            merge_rich_auxiliary(
                &mut background.translations,
                &mut background.romanizations,
                translations[target].as_deref(),
                romanizations[target].as_deref(),
            );
            target += 1;
        }
    }
    if let Some(cue) = cue.filter(|cue| cue.end_ms > cue.start_ms) {
        parsed.lines.retain(|line| {
            u64::from(line.start_time) >= cue.start_ms && u64::from(line.start_time) < cue.end_ms
        });
        if parsed.lines.is_empty() {
            return Err(ConversionError::new(
                ConvertStage::Normalize,
                "CUE range has no lyrics",
            ));
        }
        for line in &mut parsed.lines {
            shift_rich_range(&mut line.start_time, &mut line.end_time, cue);
            if let Some(words) = &mut line.words {
                for word in words {
                    shift_rich_range(&mut word.start_time, &mut word.end_time, cue);
                    if let Some(ruby) = &mut word.ruby {
                        for tag in ruby {
                            shift_rich_range(&mut tag.start_time, &mut tag.end_time, cue);
                        }
                    }
                }
            }
            shift_rich_sublyrics(&mut line.translations, cue);
            shift_rich_sublyrics(&mut line.romanizations, cue);
            if let Some(background) = &mut line.background_vocal {
                shift_rich_range(&mut background.start_time, &mut background.end_time, cue);
                if let Some(words) = &mut background.words {
                    for word in words {
                        shift_rich_range(&mut word.start_time, &mut word.end_time, cue);
                        if let Some(ruby) = &mut word.ruby {
                            for tag in ruby {
                                shift_rich_range(&mut tag.start_time, &mut tag.end_time, cue);
                            }
                        }
                    }
                }
                shift_rich_sublyrics(&mut background.translations, cue);
                shift_rich_sublyrics(&mut background.romanizations, cue);
            }
        }
        parsed.metadata.audio_mut().duration = Some(to_timestamp(duration_ms));
    }
    let line_timing = timing == LyricTiming::Line && !has_word_level_rich_content(&parsed);
    Ok(PreparedLyrics::Rich {
        source: lyrics.source.clone(),
        format: lyrics.format.clone(),
        timing,
        line_timing,
        result: Box::new(parsed),
        raw_ttml: None,
    })
}

fn parse_timed_prepared(
    lyrics: &Lyrics,
    duration_ms: u64,
    cue: Option<LyricCue>,
) -> Result<PreparedLyrics, ConversionError> {
    let stripped;
    let content = match lyrics.format.as_str() {
        "qrc" => &lyrics.content,
        "yrc" | "lrc" => {
            stripped = strip_netease_metadata(&lyrics.content);
            stripped.as_str()
        }
        _ => unreachable!(),
    };
    // NetEase credit lines are JSON whose brackets hold URLs and long ids, not timestamps.
    validate_source_timings(&lyrics.format, content)?;
    let mut lines: Vec<PreparedLine> = match lyrics.format.as_str() {
        "qrc" => qrc::parse_qrc(content)
            .into_iter()
            .map(LyricLineOwned::from)
            .map(PreparedLine::from)
            .collect(),
        "yrc" => yrc::parse_yrc(content)
            .into_iter()
            .map(LyricLineOwned::from)
            .map(PreparedLine::from)
            .collect(),
        "lrc" if lyrics.source == "local" => parse_local_lrc(content)
            .into_iter()
            .map(PreparedLine::from)
            .collect(),
        "lrc" => {
            let mut parsed: Vec<LyricLineOwned> = lrc::parse_lrc(content)
                .into_iter()
                .map(LyricLineOwned::from)
                .collect();
            expand_enhanced_lrc_words(&mut parsed);
            parsed.into_iter().map(PreparedLine::from).collect()
        }
        _ => unreachable!(),
    };
    lines.retain(|line| line.words.iter().any(|word| !word.text.trim().is_empty()));
    if lines.is_empty() {
        return Err(ConversionError::new(
            ConvertStage::Parse,
            "lyrics have no lines",
        ));
    }

    let starts: Vec<_> = lines.iter().map(|line| line.start_time).collect();
    let translations = parse_auxiliary(lyrics.translation.as_deref().unwrap_or_default())?;
    let romanizations = parse_auxiliary(lyrics.romanization.as_deref().unwrap_or_default())?;
    let translations = match_auxiliary(&starts, &translations);
    let romanizations = match_auxiliary(&starts, &romanizations);
    let mut normalized = normalize_lines(lines, duration_ms, lyrics.format == "lrc")?;
    for (index, line) in normalized.iter_mut().enumerate() {
        if clean_auxiliary(&line.translated_lyric).trim().is_empty() {
            line.translated_lyric =
                clean_auxiliary(translations[index].as_deref().unwrap_or_default()).to_owned();
        }
        if clean_auxiliary(&line.roman_lyric).trim().is_empty() {
            line.roman_lyric =
                clean_auxiliary(romanizations[index].as_deref().unwrap_or_default()).to_owned();
        }
    }
    apply_prepared_cue(&mut normalized, cue)?;
    let timing = if lyrics.format == "lrc" {
        LyricTiming::Line
    } else {
        LyricTiming::Word
    };
    Ok(PreparedLyrics::Legacy {
        source: lyrics.source.clone(),
        format: lyrics.format.clone(),
        timing,
        lines: normalized,
    })
}

#[allow(dead_code)]
fn amll_line_to_parsed(line: AmllLyricLine) -> ParsedLyricLine {
    let roman_lyric = if line.roman_lyric.is_empty() {
        line.words
            .iter()
            .filter_map(|word| word.roman_word.as_deref())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    } else {
        line.roman_lyric
    };
    ParsedLyricLine {
        words: line
            .words
            .into_iter()
            .map(|word| ParsedLyricWord {
                start_time: word.start_time,
                end_time: word.end_time,
                word: word.word.to_string(),
            })
            .collect(),
        translated_lyric: line.translated_lyric,
        roman_lyric,
        start_time: line.start_time,
        end_time: line.end_time,
        is_bg: line.is_bg,
        is_duet: line.is_duet,
    }
}

#[allow(dead_code)]
fn prepared_line_to_parsed(line: PreparedLine) -> ParsedLyricLine {
    ParsedLyricLine {
        words: line
            .words
            .into_iter()
            .map(|word| ParsedLyricWord {
                start_time: to_timestamp(word.start_time),
                end_time: to_timestamp(word.end_time),
                word: word.text,
            })
            .collect(),
        translated_lyric: line.translated_lyric,
        roman_lyric: line.roman_lyric,
        start_time: to_timestamp(line.start_time),
        end_time: to_timestamp(line.end_time),
        is_bg: line.is_bg,
        is_duet: line.is_duet,
    }
}

fn normalize_lines(
    lines: Vec<PreparedLine>,
    duration_ms: u64,
    final_to_max: bool,
) -> Result<Vec<PreparedLine>, ConversionError> {
    let mut result = lines;
    result.sort_by_key(|line| line.start_time);
    result.retain(|line| line.words.iter().any(|word| !word.text.trim().is_empty()));
    if result.is_empty() {
        return Err(ConversionError::new(
            ConvertStage::Normalize,
            "lyrics have no text",
        ));
    }
    let mut next_distinct = vec![None; result.len()];
    let mut greater_start = None;
    for index in (0..result.len()).rev() {
        let start = result[index].start_time;
        if greater_start.is_some_and(|time| time > start) {
            next_distinct[index] = greater_start;
        }
        if greater_start.is_none_or(|time| start < time) {
            greater_start = Some(start);
        }
    }
    for (index, line) in result.iter_mut().enumerate() {
        let start = line
            .words
            .first()
            .map_or(line.start_time, |word| word.start_time);
        let end = if line.end_time > start {
            line.end_time
        } else {
            next_distinct[index].unwrap_or_else(|| {
                if final_to_max {
                    MAX_TIMESTAMP_MS
                } else {
                    duration_ms.max(start.saturating_add(FALLBACK_LINE_DURATION_MS))
                }
            })
        }
        .min(MAX_TIMESTAMP_MS);
        if end < start {
            return Err(ConversionError::new(
                ConvertStage::Normalize,
                "line timeline is reversed",
            ));
        }
        let line_end = line
            .words
            .iter()
            .map(|word| word.start_time)
            .max()
            .unwrap_or(start)
            .max(end)
            .min(MAX_TIMESTAMP_MS);
        line.start_time = start;
        line.end_time = line_end;
        for word_index in 0..line.words.len() {
            let word_start = line.words[word_index].start_time;
            let next_start = line.words.get(word_index + 1).map(|word| word.start_time);
            let word_end = if line.words[word_index].end_time > word_start {
                line.words[word_index].end_time
            } else {
                line_end
            };
            let end = match next_start {
                Some(next) if next >= word_start && word_end > next => next,
                _ => word_end,
            };
            line.words[word_index].end_time = end.max(word_start).min(MAX_TIMESTAMP_MS);
        }
    }
    Ok(result)
}
