use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AuxiliaryLine {
    pub(super) start: u64,
    pub(super) text: String,
}

pub(super) fn parse_auxiliary(content: &str) -> Result<Vec<AuxiliaryLine>, ConversionError> {
    if content.trim().is_empty() {
        return Ok(Vec::new());
    }
    let format = if content.lines().any(looks_like_yrc) {
        "yrc"
    } else if content.lines().any(looks_like_qrc) {
        "qrc"
    } else {
        "lrc"
    };
    validate_source_timings(format, content)?;
    let lines = if format == "yrc" {
        yrc::parse_yrc(content)
            .into_iter()
            .map(LyricLineOwned::from)
            .collect::<Vec<_>>()
    } else if format == "qrc" {
        qrc::parse_qrc(content)
            .into_iter()
            .map(LyricLineOwned::from)
            .collect::<Vec<_>>()
    } else {
        lrc::parse_lrc(content)
            .into_iter()
            .map(LyricLineOwned::from)
            .collect::<Vec<_>>()
    };
    let mut result: Vec<_> = lines
        .into_iter()
        .filter_map(|line| {
            let start = line
                .words
                .first()
                .map_or(line.start_time, |word| word.start_time);
            let account = line
                .words
                .into_iter()
                .map(|word| word.word)
                .collect::<String>()
                .trim()
                .to_owned();
            (!account.is_empty()).then_some(AuxiliaryLine {
                start,
                text: account,
            })
        })
        .collect();
    result.sort_by_key(|line| line.start);
    Ok(result)
}

pub(super) fn looks_like_yrc(line: &str) -> bool {
    let Some(rest) = timed_prefix(line) else {
        return false;
    };
    rest.starts_with('(')
}

pub(super) fn looks_like_qrc(line: &str) -> bool {
    timed_prefix(line).is_some()
}

pub(super) fn timed_prefix(line: &str) -> Option<&str> {
    let rest = line.strip_prefix('[')?;
    let comma = rest.find(',')?;
    if comma == 0 || !rest[..comma].bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let rest = &rest[comma + 1..];
    let close = rest.find(']')?;
    if close == 0 || !rest[..close].bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some(&rest[close + 1..])
}

pub(super) fn clean_auxiliary(text: &str) -> &str {
    if text.trim() == "//" {
        ""
    } else {
        text
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Pair {
    pub(super) distance: u64,
    pub(super) line: usize,
    pub(super) entry: usize,
    pub(super) left: usize,
    pub(super) right: usize,
    pub(super) left_version: u32,
    pub(super) right_version: u32,
}

pub(super) struct Bucket {
    pub(super) time: u64,
    pub(super) lines: Vec<usize>,
    pub(super) entries: Vec<usize>,
    pub(super) line_cursor: usize,
    pub(super) entry_cursor: usize,
    pub(super) previous: Option<usize>,
    pub(super) next: Option<usize>,
    pub(super) active: bool,
    pub(super) version: u32,
}

pub(super) fn match_auxiliary(starts: &[u64], entries: &[AuxiliaryLine]) -> Vec<Option<String>> {
    let mut matched = vec![None; starts.len()];
    if starts.is_empty() || entries.is_empty() {
        return matched;
    }
    let mut by_time = BTreeMap::<u64, Bucket>::new();
    for (index, start) in starts.iter().copied().enumerate() {
        by_time
            .entry(start)
            .or_insert_with(empty_bucket)
            .lines
            .push(index);
    }
    for (index, entry) in entries.iter().enumerate() {
        by_time
            .entry(entry.start)
            .or_insert_with(empty_bucket)
            .entries
            .push(index);
    }
    let mut buckets: Vec<_> = by_time
        .into_iter()
        .map(|(time, mut bucket)| {
            bucket.time = time;
            bucket
        })
        .collect();
    for bucket in &mut buckets {
        while bucket.line_cursor < bucket.lines.len() && bucket.entry_cursor < bucket.entries.len()
        {
            matched[bucket.lines[bucket.line_cursor]] =
                Some(entries[bucket.entries[bucket.entry_cursor]].text.clone());
            bucket.line_cursor += 1;
            bucket.entry_cursor += 1;
        }
        bucket.active =
            bucket.line_cursor < bucket.lines.len() || bucket.entry_cursor < bucket.entries.len();
    }
    let remaining: Vec<_> = buckets
        .iter()
        .enumerate()
        .filter_map(|(index, bucket)| bucket.active.then_some(index))
        .collect();
    for (position, index) in remaining.iter().copied().enumerate() {
        buckets[index].previous = position.checked_sub(1).map(|value| remaining[value]);
        buckets[index].next = remaining.get(position + 1).copied();
    }

    let mut queue = BinaryHeap::new();
    for index in &remaining {
        add_pair(&buckets, Some(*index), buckets[*index].next, &mut queue);
    }
    while let Some(Reverse(pair)) = queue.pop() {
        let valid = {
            let left = &buckets[pair.left];
            let right = &buckets[pair.right];
            let left_line = left.lines.get(left.line_cursor).copied();
            let left_entry = left.entries.get(left.entry_cursor).copied();
            let right_line = right.lines.get(right.line_cursor).copied();
            let right_entry = right.entries.get(right.entry_cursor).copied();
            left.active
                && right.active
                && left.next == Some(pair.right)
                && left.version == pair.left_version
                && right.version == pair.right_version
                && (left_line == Some(pair.line) || left_entry == Some(pair.entry))
                && (right_line == Some(pair.line) || right_entry == Some(pair.entry))
                && (left_line == Some(pair.line)) != (right_line == Some(pair.line))
        };
        if !valid {
            continue;
        }
        matched[pair.line] = Some(entries[pair.entry].text.clone());
        let left_previous = buckets[pair.left].previous;
        let right_next = buckets[pair.right].next;
        consume(&mut buckets[pair.left]);
        consume(&mut buckets[pair.right]);
        let left_active = buckets[pair.left].active;
        let right_active = buckets[pair.right].active;
        if !left_active && !right_active {
            reconnect(&mut buckets, left_previous, right_next);
            add_pair(&buckets, left_previous, right_next, &mut queue);
        } else if left_active && right_active {
            add_pair(&buckets, left_previous, Some(pair.left), &mut queue);
            add_pair(&buckets, Some(pair.left), Some(pair.right), &mut queue);
            add_pair(&buckets, Some(pair.right), right_next, &mut queue);
        } else if left_active {
            reconnect(&mut buckets, Some(pair.left), right_next);
            add_pair(&buckets, left_previous, Some(pair.left), &mut queue);
            add_pair(&buckets, Some(pair.left), right_next, &mut queue);
        } else {
            reconnect(&mut buckets, left_previous, Some(pair.right));
            add_pair(&buckets, left_previous, Some(pair.right), &mut queue);
            add_pair(&buckets, Some(pair.right), right_next, &mut queue);
        }
    }
    matched
}

pub(super) fn empty_bucket() -> Bucket {
    Bucket {
        time: 0,
        lines: Vec::new(),
        entries: Vec::new(),
        line_cursor: 0,
        entry_cursor: 0,
        previous: None,
        next: None,
        active: true,
        version: 0,
    }
}

pub(super) fn add_pair(
    buckets: &[Bucket],
    left: Option<usize>,
    right: Option<usize>,
    queue: &mut BinaryHeap<Reverse<Pair>>,
) {
    let (Some(left), Some(right)) = (left, right) else {
        return;
    };
    let first = &buckets[left];
    let second = &buckets[right];
    if !first.active || !second.active {
        return;
    }
    let left_is_line = first.line_cursor < first.lines.len();
    let right_is_line = second.line_cursor < second.lines.len();
    if left_is_line == right_is_line {
        return;
    }
    let (line, entry) = if left_is_line {
        (left, right)
    } else {
        (right, left)
    };
    let (line_bucket, entry_bucket) = (&buckets[line], &buckets[entry]);
    let distance = first.time.abs_diff(second.time);
    if distance > AUXILIARY_TOLERANCE_MS {
        return;
    }
    queue.push(Reverse(Pair {
        distance,
        line: line_bucket.lines[line_bucket.line_cursor],
        entry: entry_bucket.entries[entry_bucket.entry_cursor],
        left,
        right,
        left_version: first.version,
        right_version: second.version,
    }));
}

pub(super) fn consume(bucket: &mut Bucket) {
    bucket.version = bucket.version.wrapping_add(1);
    if bucket.line_cursor < bucket.lines.len() {
        bucket.line_cursor += 1;
    } else {
        bucket.entry_cursor += 1;
    }
    if bucket.line_cursor == bucket.lines.len() && bucket.entry_cursor == bucket.entries.len() {
        bucket.active = false;
    }
}

pub(super) fn reconnect(buckets: &mut [Bucket], previous: Option<usize>, next: Option<usize>) {
    if let Some(previous) = previous {
        buckets[previous].next = next;
    }
    if let Some(next) = next {
        buckets[next].previous = previous;
    }
}
