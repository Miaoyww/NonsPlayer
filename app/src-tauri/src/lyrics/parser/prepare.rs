use super::*;

pub(super) fn apply_prepared_cue(
    lines: &mut Vec<PreparedLine>,
    cue: Option<LyricCue>,
) -> Result<(), ConversionError> {
    let Some(cue) = cue.filter(|cue| cue.end_ms > cue.start_ms) else {
        return Ok(());
    };
    lines.retain(|line| line.start_time >= cue.start_ms && line.start_time < cue.end_ms);
    if lines.is_empty() {
        return Err(ConversionError::new(
            ConvertStage::Normalize,
            "CUE range has no lyrics",
        ));
    }
    for line in lines {
        line.start_time -= cue.start_ms;
        line.end_time = line.end_time.min(cue.end_ms) - cue.start_ms;
        for word in &mut line.words {
            word.start_time = word.start_time.clamp(cue.start_ms, cue.end_ms) - cue.start_ms;
            word.end_time = word.end_time.clamp(cue.start_ms, cue.end_ms) - cue.start_ms;
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PreparedWord {
    pub(crate) text: String,
    pub(crate) start_time: u64,
    pub(crate) end_time: u64,
}

impl From<amll_lyric::LyricWordOwned> for PreparedWord {
    fn from(word: amll_lyric::LyricWordOwned) -> Self {
        Self {
            text: word.word,
            start_time: word.start_time,
            end_time: word.end_time,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PreparedLine {
    pub(crate) words: Vec<PreparedWord>,
    pub(crate) translated_lyric: String,
    pub(crate) roman_lyric: String,
    pub(crate) is_bg: bool,
    pub(crate) is_duet: bool,
    pub(crate) start_time: u64,
    pub(crate) end_time: u64,
}

impl From<LyricLineOwned> for PreparedLine {
    fn from(line: LyricLineOwned) -> Self {
        Self {
            words: line.words.into_iter().map(PreparedWord::from).collect(),
            translated_lyric: line.translated_lyric,
            roman_lyric: line.roman_lyric,
            is_bg: line.is_bg,
            is_duet: line.is_duet,
            start_time: line.start_time,
            end_time: line.end_time,
        }
    }
}

pub(super) fn ensure_input_size(lyrics: &Lyrics) -> Result<(), ConversionError> {
    let size = [
        Some(lyrics.content.as_str()),
        lyrics.translation.as_deref(),
        lyrics.romanization.as_deref(),
    ]
    .into_iter()
    .flatten()
    .try_fold(0usize, |total, value| total.checked_add(value.len()));
    match size {
        Some(size) if size <= MAX_LYRIC_BYTES => Ok(()),
        Some(_) | None => Err(ConversionError::new(
            ConvertStage::Input,
            "lyrics exceed 2 MiB",
        )),
    }
}

pub(super) fn validate_source_timings(format: &str, content: &str) -> Result<(), ConversionError> {
    if format == "lrc" {
        for line in content.lines() {
            let mut rest = line;
            while let Some(open) = rest.find('[') {
                rest = &rest[open + 1..];
                let Some(close) = rest.find(']') else {
                    break;
                };
                let timestamp = &rest[..close];
                rest = &rest[close + 1..];
                if !timestamp.contains(':') {
                    continue;
                }
                if timestamp
                    .bytes()
                    .filter(|byte| byte.is_ascii_digit())
                    .count()
                    > 15
                {
                    return Err(ConversionError::new(
                        ConvertStage::Input,
                        "LRC timestamp exceeds integer range",
                    ));
                }
                let Some(time) = parse_lrc_timestamp(timestamp) else {
                    continue;
                };
                if time > MAX_TIMESTAMP_MS {
                    return Err(ConversionError::new(
                        ConvertStage::Input,
                        "LRC timestamp exceeds supported range",
                    ));
                }
            }
        }
        return Ok(());
    }
    if !matches!(format, "qrc" | "yrc") {
        return Ok(());
    }
    for (line_index, line) in content.lines().enumerate() {
        for (open, close) in [('[', ']'), ('(', ')')] {
            let mut rest = line;
            while let Some(start) = rest.find(open) {
                rest = &rest[start + 1..];
                let Some(end) = rest.find(close) else {
                    break;
                };
                let value = &rest[..end];
                rest = &rest[end + 1..];
                let Some((timestamp, duration)) = value.split_once(',') else {
                    continue;
                };
                if matches!(open, '[')
                    || format == "yrc"
                    || timestamp.bytes().all(|b| b.is_ascii_digit())
                {
                    let timestamp = parse_digits(timestamp)?;
                    let duration = parse_digits(duration.split(',').next().unwrap_or_default())?;
                    if timestamp > MAX_TIMESTAMP_MS
                        || duration > MAX_TIMESTAMP_MS
                        || timestamp
                            .checked_add(duration)
                            .is_none_or(|end| end > MAX_TIMESTAMP_MS)
                    {
                        return Err(ConversionError::new(
                            ConvertStage::Input,
                            format!("{format} timestamp overflows at line {}", line_index + 1),
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

pub(super) fn parse_digits(value: &str) -> Result<u64, ConversionError> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(ConversionError::new(
            ConvertStage::Input,
            "timestamp is not numeric",
        ));
    }
    value
        .parse()
        .map_err(|_| ConversionError::new(ConvertStage::Input, "timestamp exceeds integer range"))
}

pub(super) fn parse_lrc_timestamp(value: &str) -> Option<u64> {
    let (minutes, rest) = value.split_once(':')?;
    let (seconds, fraction) = rest.split_once('.').or_else(|| rest.split_once(':'))?;
    if fraction.is_empty() || fraction.len() > 3 {
        return None;
    }
    let minutes = minutes.parse::<u64>().ok()?;
    let seconds = seconds.parse::<u64>().ok()?;
    let digits = fraction.len();
    let mut fraction = fraction.parse::<u64>().ok()?;
    fraction *= 10u64.pow(3 - digits as u32);
    minutes
        .checked_mul(60_000)?
        .checked_add(seconds.checked_mul(1_000)?)?
        .checked_add(fraction)
}

/// Validates the TTML XML envelope (size, no DOCTYPE, root `<tt>`, `<body>`,
/// balanced nesting, and `MAX_XML_DEPTH`) in a single `quick_xml` pass.
pub fn valid_ttml(content: &str) -> bool {
    if content.len() > MAX_LYRIC_BYTES || content.contains("<!DOCTYPE") {
        return false;
    }
    let mut reader = Reader::from_str(content);
    let mut root = false;
    let mut body = false;
    let mut depth = 0usize;
    let mut closed = false;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                if closed {
                    return false;
                }
                if !root {
                    if e.local_name().as_ref() != b"tt" {
                        return false;
                    }
                    root = true;
                }
                if e.local_name().as_ref() == b"body" {
                    body = true;
                }
                depth += 1;
                if depth > MAX_XML_DEPTH {
                    return false;
                }
            }
            Ok(Event::Empty(e)) => {
                if closed || !root {
                    return false;
                }
                if e.local_name().as_ref() == b"body" {
                    body = true;
                }
            }
            Ok(Event::End(_)) => {
                if depth == 0 {
                    return false;
                }
                depth -= 1;
                if depth == 0 {
                    closed = true;
                }
            }
            Ok(Event::DocType(_)) => return false,
            Err(error) => {
                diagnostics::warn("lyrics.validate_ttml", error);
                return false;
            }
            Ok(Event::Eof) => return root && body && closed && depth == 0,
            _ => {}
        }
    }
}

pub(super) fn panic_message(panic: Box<dyn std::any::Any + Send>) -> String {
    if let Some(message) = panic.downcast_ref::<&str>() {
        (*message).to_owned()
    } else if let Some(message) = panic.downcast_ref::<String>() {
        message.clone()
    } else {
        "lyrics parser panicked".into()
    }
}
