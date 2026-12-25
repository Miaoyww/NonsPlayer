use std::{
    cmp::Reverse,
    collections::{BTreeMap, BinaryHeap},
    panic::{catch_unwind, AssertUnwindSafe},
};

use amll_lyric::{lrc, qrc, yrc, LyricLineOwned};
use quick_xml::{events::Event, Reader};
use serde::Deserialize;
use ttml_processor::{
    amll::{to_ttml_result, AmllLyricLine, AmllLyricResult, AmllLyricWord},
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
use prepare::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LyricTiming {
    Word,
    Line,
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
    fn new(stage: ConvertStage, detail: impl Into<String>) -> Self {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LyricCue {
    pub(crate) start_ms: u64,
    pub(crate) end_ms: u64,
}

pub(crate) fn convert(
    lyrics: &Lyrics,
    duration_ms: u64,
    cue: Option<LyricCue>,
) -> Result<GeneratedTtml, ConversionError> {
    ensure_input_size(lyrics)?;
    let cue = cue.filter(|_| lyrics.source == "local");
    match catch_unwind(AssertUnwindSafe(|| convert_inner(lyrics, duration_ms, cue))) {
        Ok(Ok(output)) => {
            if output.content.len() > MAX_LYRIC_BYTES {
                return Err(ConversionError::new(
                    ConvertStage::Output,
                    "TTML exceeds 2 MiB",
                ));
            }
            Ok(output)
        }
        Ok(Err(error)) => {
            diagnostics::warn(
                &format!("open_api.lyrics.convert.{}", error.stage.as_str()),
                &error.detail,
            );
            Err(error)
        }
        Err(panic) => {
            let detail = panic_message(panic);
            diagnostics::warn("open_api.lyrics.convert.panic", &detail);
            Err(ConversionError::new(ConvertStage::Parse, detail))
        }
    }
}

fn convert_inner(
    lyrics: &Lyrics,
    duration_ms: u64,
    cue: Option<LyricCue>,
) -> Result<GeneratedTtml, ConversionError> {
    match lyrics.format.as_str() {
        "ttml" => convert_ttml(lyrics, duration_ms, cue),
        "qrc" | "yrc" | "lrc" => convert_timed(lyrics, duration_ms, cue),
        format => Err(ConversionError::new(
            ConvertStage::Input,
            format!("unsupported format {format}"),
        )),
    }
}

fn convert_ttml(
    lyrics: &Lyrics,
    duration_ms: u64,
    cue: Option<LyricCue>,
) -> Result<GeneratedTtml, ConversionError> {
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
        return Ok(GeneratedTtml {
            content: lyrics.content.clone(),
            timing,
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
    generate_rich(&parsed, timing, line_timing)
}

fn convert_timed(
    lyrics: &Lyrics,
    duration_ms: u64,
    cue: Option<LyricCue>,
) -> Result<GeneratedTtml, ConversionError> {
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
        "lrc" => lrc::parse_lrc(content)
            .into_iter()
            .map(LyricLineOwned::from)
            .map(PreparedLine::from)
            .collect(),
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
    generate_legacy(&normalized, timing)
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
