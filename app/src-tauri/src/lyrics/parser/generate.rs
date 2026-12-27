use super::*;

pub(super) fn generate_legacy(
    lines: &[PreparedLine],
    timing: LyricTiming,
) -> Result<GeneratedTtml, ConversionError> {
    let amll = AmllLyricResult {
        metadata: Vec::new(),
        lines: lines
            .iter()
            .map(|line| {
                let mut words = Vec::with_capacity(line.words.len());
                for word in &line.words {
                    let (text, ends_with_space) = split_one_trailing_space(word.text.clone());
                    words.push(AmllLyricWord {
                        word: if ends_with_space {
                            format!("{text} ").into()
                        } else {
                            text.into()
                        },
                        start_time: to_timestamp(word.start_time),
                        end_time: to_timestamp(word.end_time),
                        ..Default::default()
                    });
                }
                AmllLyricLine {
                    words,
                    translated_lyric: line.translated_lyric.clone(),
                    roman_lyric: line.roman_lyric.clone(),
                    is_bg: line.is_bg,
                    is_duet: line.is_duet,
                    start_time: to_timestamp(line.start_time),
                    end_time: to_timestamp(line.end_time),
                }
            })
            .collect(),
    };
    generate(&amll, timing)
}

pub(super) fn generate(
    lines: &AmllLyricResult,
    timing: LyricTiming,
) -> Result<GeneratedTtml, ConversionError> {
    let line_timing = timing == LyricTiming::Line;
    let mut result = to_ttml_result(lines.clone(), None);
    result.metadata.timing_mode = Some(if line_timing { "Line" } else { "Word" }.into());
    generate_result(&result, timing, timing == LyricTiming::Line)
}

pub(super) fn generate_rich(
    lines: &TTMLResult,
    timing: LyricTiming,
    line_timing: bool,
) -> Result<GeneratedTtml, ConversionError> {
    generate_result(lines, timing, line_timing)
}

pub(super) fn generate_result(
    result: &TTMLResult,
    timing: LyricTiming,
    line_timing: bool,
) -> Result<GeneratedTtml, ConversionError> {
    let output = generate_ttml(
        result,
        &GeneratorConfig {
            use_apple_format_rules: false,
            format: false,
            line_timing,
        },
    )
    .map_err(|error| ConversionError::new(ConvertStage::Generate, error.to_string()))?;
    Ok(GeneratedTtml {
        content: output,
        timing,
    })
}

pub(super) fn merge_rich_auxiliary(
    translations: &mut Option<Vec<ttml_processor::model::SubLyricContent>>,
    romanizations: &mut Option<Vec<ttml_processor::model::SubLyricContent>>,
    translation: Option<&str>,
    romanization: Option<&str>,
) {
    if translations.as_ref().is_none_or(|values| {
        values
            .iter()
            .all(|value| clean_auxiliary(&value.text).trim().is_empty())
    }) {
        *translations = translation.map(|text| vec![rich_auxiliary(text)]);
    }
    if romanizations.as_ref().is_none_or(|values| {
        values
            .iter()
            .all(|value| clean_auxiliary(&value.text).trim().is_empty())
    }) {
        *romanizations = romanization.map(|text| vec![rich_auxiliary(text)]);
    }
}

pub(super) fn rich_auxiliary(text: &str) -> ttml_processor::model::SubLyricContent {
    ttml_processor::model::SubLyricContent {
        text: clean_auxiliary(text).to_owned(),
        ..Default::default()
    }
}

pub(super) fn shift_rich_range(start: &mut u32, end: &mut u32, cue: LyricCue) {
    let start_ms = u64::from(*start);
    let end_ms = u64::from(*end);
    *start = to_timestamp(start_ms.clamp(cue.start_ms, cue.end_ms) - cue.start_ms);
    *end = to_timestamp(end_ms.clamp(cue.start_ms, cue.end_ms) - cue.start_ms);
}

pub(super) fn shift_rich_sublyrics(
    values: &mut Option<Vec<ttml_processor::model::SubLyricContent>>,
    cue: LyricCue,
) {
    let Some(values) = values else {
        return;
    };
    for value in values {
        if let Some(words) = &mut value.words {
            for word in words {
                shift_rich_range(&mut word.start_time, &mut word.end_time, cue);
                if let Some(ruby) = &mut word.ruby {
                    for tag in ruby {
                        shift_rich_range(&mut tag.start_time, &mut tag.end_time, cue);
                    }
                }
            }
        }
    }
}

pub(super) fn has_word_level_rich_content(result: &TTMLResult) -> bool {
    fn sublyrics_have_words(values: &Option<Vec<ttml_processor::model::SubLyricContent>>) -> bool {
        values.as_ref().is_some_and(|values| {
            values
                .iter()
                .any(|value| value.words.as_ref().is_some_and(|words| !words.is_empty()))
        })
    }
    result.lines.iter().any(|line| {
        line.words
            .as_ref()
            .is_some_and(|words| words.len() > 1 || words.iter().any(|word| word.ruby.is_some()))
            || line.background_vocal.is_some()
            || sublyrics_have_words(&line.translations)
            || sublyrics_have_words(&line.romanizations)
    })
}
