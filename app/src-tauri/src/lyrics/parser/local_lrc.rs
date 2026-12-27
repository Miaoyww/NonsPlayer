use super::*;

pub(super) fn strip_netease_metadata(content: &str) -> String {
    content
        .lines()
        .filter(|line| !is_netease_metadata(line))
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn is_netease_metadata(line: &str) -> bool {
    let mut rest = line;
    loop {
        rest = rest.trim_start();
        if let Some(value) = rest.strip_prefix('[') {
            let Some(close) = value.find(']') else {
                return false;
            };
            rest = &value[close + 1..];
        } else {
            break;
        }
    }
    if !rest.starts_with('{') {
        return false;
    }
    #[derive(Deserialize)]
    struct Metadata {
        c: Vec<MetadataItem>,
    }
    #[derive(Deserialize)]
    struct MetadataItem {
        tx: Option<String>,
    }
    match serde_json::from_str::<Metadata>(rest) {
        Ok(metadata) => metadata.c.iter().any(|item| item.tx.is_some()),
        Err(error) => {
            diagnostics::warn("lyrics.netease_metadata.parse", error);
            false
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct InlineTranslation {
    pub(super) original_end: usize,
    pub(super) translation: String,
}

pub(super) fn parse_local_lrc(content: &str) -> Vec<LyricLineOwned> {
    let mut lines: Vec<_> = lrc::parse_lrc(content)
        .into_iter()
        .map(LyricLineOwned::from)
        .collect();
    if lines.is_empty() {
        return lines;
    }
    expand_enhanced_lrc_words(&mut lines);
    if apply_inline_translations(&mut lines) {
        return lines;
    }
    group_same_time_translations(lines)
}

/// Expands enhanced LRC inline `<mm:ss.xx>` word timestamps (unsupported by `amll-lyric` 0.3).
pub(super) fn expand_enhanced_lrc_words(lines: &mut [LyricLineOwned]) -> bool {
    let mut expanded_any = false;
    for line in lines.iter_mut() {
        if line.words.len() != 1 {
            continue;
        }
        let raw = &line.words[0].word;
        if !raw.contains('<') {
            continue;
        }
        let line_start = line.start_time;
        let line_end = line.end_time;
        let mut segments: Vec<(u64, String)> = Vec::new();
        let mut cursor = 0usize;
        let mut current_start = line_start;
        let mut found_tag = false;
        while let Some(rel_open) = raw[cursor..].find('<') {
            let open = cursor + rel_open;
            let after_open = open + 1;
            let Some(rel_close) = raw[after_open..].find('>') else {
                break;
            };
            let close = after_open + rel_close;
            let candidate = &raw[after_open..close];
            if let Some(time) = parse_lrc_timestamp(candidate).filter(|&t| t <= MAX_TIMESTAMP_MS) {
                let prefix = &raw[cursor..open];
                if found_tag || !prefix.is_empty() {
                    segments.push((current_start, prefix.to_owned()));
                }
                current_start = time;
                found_tag = true;
                cursor = close + 1;
            } else {
                cursor = after_open;
            }
        }
        if !found_tag {
            continue;
        }
        let tail = &raw[cursor..];
        if !tail.is_empty() {
            segments.push((current_start, tail.to_owned()));
        }
        if segments.is_empty() {
            continue;
        }
        let mut words = Vec::with_capacity(segments.len());
        for (index, (start_time, word)) in segments.iter().enumerate() {
            let next_start = segments.get(index + 1).map_or(line_end, |(next, _)| *next);
            let end_time = if next_start >= *start_time {
                next_start
            } else {
                *start_time
            };
            if !word.is_empty() {
                words.push(amll_lyric::LyricWordOwned {
                    word: word.clone(),
                    start_time: *start_time,
                    end_time,
                });
            }
        }
        if !words.is_empty() {
            line.start_time = words[0].start_time;
            line.words = words;
            expanded_any = true;
        }
    }
    expanded_any
}

pub(super) fn apply_inline_translations(lines: &mut [LyricLineOwned]) -> bool {
    let matches: Vec<_> = lines
        .iter()
        .map(|line| split_inline_translation(&line_text(line)))
        .collect();
    let count = matches.iter().flatten().count();
    let detected = if lines.len() <= 2 {
        count == lines.len()
    } else {
        count >= 2 && (count * 4 >= lines.len() || count >= 6)
    };
    if !detected {
        return false;
    }
    for (line, translation) in lines.iter_mut().zip(matches) {
        if let Some(translation) = translation {
            line.words = without_translation(line, translation.original_end);
            line.translated_lyric = translation.translation;
        }
    }
    true
}

pub(super) fn split_inline_translation(value: &str) -> Option<InlineTranslation> {
    let chars: Vec<_> = value.char_indices().collect();
    for (position, (index, character)) in chars.iter().copied().enumerate() {
        if !matches!(character, '/' | '／') {
            continue;
        }
        let previous_is_space = value[..index]
            .chars()
            .next_back()
            .is_some_and(char::is_whitespace);
        let next = chars.get(position + 1).copied();
        let (next_index, next_is_space) = next
            .map(|(next_index, next_character)| (next_index, next_character.is_whitespace()))
            .unwrap_or((value.len(), false));
        let repeated_slash = character == '/' && next.is_some_and(|(_, next)| next == '/');
        if !(repeated_slash || previous_is_space && next_is_space) {
            continue;
        }
        let mut translation_start = next_index;
        if repeated_slash {
            translation_start += 1;
        }
        let translation = value[translation_start..].trim();
        if !value[..index].trim().is_empty() && !translation.is_empty() {
            return Some(InlineTranslation {
                original_end: index,
                translation: translation.to_owned(),
            });
        }
    }

    let (index, _) = chars
        .iter()
        .copied()
        .find(|(_, character)| matches!(character, '/' | '／'))?;
    let original = value[..index].trim();
    let translation = value[index + value[index..].chars().next()?.len_utf8()..].trim();
    if original.is_empty()
        || translation.is_empty()
        || !(contains_cjk(original) || contains_cjk(translation))
    {
        return None;
    }
    Some(InlineTranslation {
        original_end: index,
        translation: translation.to_owned(),
    })
}

pub(super) fn contains_cjk(value: &str) -> bool {
    value.chars().any(|character| {
        matches!(
            character as u32,
            0x1100..=0x11ff
                | 0x3040..=0x31ff
                | 0x3400..=0x4dbf
                | 0x4e00..=0x9fff
                | 0xac00..=0xd7af
        )
    })
}

pub(super) fn without_translation(
    line: &LyricLineOwned,
    end: usize,
) -> Vec<amll_lyric::LyricWordOwned> {
    let mut result = Vec::new();
    let mut offset = 0usize;
    for word in &line.words {
        if offset >= end {
            break;
        }
        let remaining = end - offset;
        if word.word.len() <= remaining {
            result.push(word.clone());
        } else {
            let safe_end = word
                .word
                .floor_char_boundary(remaining.min(word.word.len()));
            let kept = word.word[..safe_end].trim_end();
            if !kept.is_empty() {
                let mut word = word.clone();
                word.word = kept.to_owned();
                word.end_time = word.start_time;
                result.push(word);
            }
            break;
        }
        offset += word.word.len();
    }
    if result.is_empty() {
        line.words.clone()
    } else {
        result
    }
}

pub(super) fn group_same_time_translations(lines: Vec<LyricLineOwned>) -> Vec<LyricLineOwned> {
    let mut groups = BTreeMap::<u64, Vec<LyricLineOwned>>::new();
    for line in lines {
        groups.entry(line.start_time).or_default().push(line);
    }
    let found = groups.values().any(|group| {
        let original = line_text(&group[0]).trim().to_owned();
        group.len() > 1
            && group
                .iter()
                .skip(1)
                .any(|line| line_text(line).trim() != original)
    });
    if !found {
        return groups.into_values().flatten().collect();
    }
    groups
        .into_values()
        .filter_map(|group| {
            let mut group = group.into_iter();
            let mut original = group.next()?;
            let base = line_text(&original).trim().to_owned();
            let translation = group
                .map(|line| line_text(&line).trim().to_owned())
                .filter(|line| !line.is_empty() && line != &base)
                .collect::<Vec<_>>()
                .join(" / ");
            if !translation.is_empty() {
                original.translated_lyric = translation;
            }
            Some(original)
        })
        .collect()
}

pub(super) fn line_text(line: &LyricLineOwned) -> String {
    line.words.iter().map(|word| word.word.as_str()).collect()
}

pub(super) fn split_one_trailing_space(mut text: String) -> (String, bool) {
    if text.ends_with(' ') {
        text.pop();
        (text, true)
    } else {
        (text, false)
    }
}

pub(super) fn to_timestamp(value: u64) -> u32 {
    u32::try_from(value.min(u64::from(u32::MAX))).unwrap_or(u32::MAX)
}
