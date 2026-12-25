use super::*;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Case {
    name: String,
    lyrics: Lyrics,
    duration_ms: u64,
    cue: Option<Cue>,
    expected: Vec<ExpectedLine>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Cue {
    start_ms: u64,
    end_ms: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExpectedLine {
    start_time: u32,
    end_time: u32,
    text: String,
    translation: String,
    romanization: String,
    words: Vec<ExpectedWord>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExpectedWord {
    text: String,
    start_time: u32,
    end_time: u32,
}

fn fixtures() -> Vec<Case> {
    serde_json::from_str(include_str!(
        "../../../../tests/fixtures/open-api-lyrics.json"
    ))
    .unwrap()
}

fn lyrics(content: &str, format: &str, source: &str) -> Lyrics {
    Lyrics {
        match_score: None,
        source: source.into(),
        format: format.into(),
        content: content.into(),
        translation: None,
        romanization: None,
    }
}

fn assert_matches_fixture(case: Case) -> (String, String) {
    let name = case.name.clone();
    let cue = case.cue.map(|cue| LyricCue {
        start_ms: cue.start_ms,
        end_ms: cue.end_ms,
    });
    let output = convert(&case.lyrics, case.duration_ms, cue).unwrap();
    let parsed = ttml_processor::parse_ttml(&output.content).unwrap();
    assert_eq!(parsed.lines.len(), case.expected.len(), "{}", case.name);
    for (line, expected) in parsed.lines.iter().zip(&case.expected) {
        assert_eq!(line.start_time, expected.start_time, "{}", case.name);
        assert_eq!(line.end_time, expected.end_time, "{}", case.name);
        assert_eq!(line.text, expected.text, "{}", case.name);
        assert_eq!(
            line.translations
                .as_ref()
                .and_then(|values| values.first())
                .map_or("", |value| value.text.as_str()),
            expected.translation,
            "{}",
            case.name
        );
        assert_eq!(
            line.romanizations
                .as_ref()
                .and_then(|values| values.first())
                .map_or("", |value| value.text.as_str()),
            expected.romanization,
            "{}",
            case.name
        );
        let actual_words: Vec<_> = line.words.as_ref().map_or_else(
            || vec![(line.text.clone(), line.start_time, line.end_time)],
            |words| {
                words
                    .iter()
                    .map(|word| {
                        (
                            if word.ends_with_space == Some(true) {
                                format!("{} ", word.text)
                            } else {
                                word.text.to_string()
                            },
                            word.start_time,
                            word.end_time,
                        )
                    })
                    .collect()
            },
        );
        assert_eq!(
            actual_words,
            expected
                .words
                .iter()
                .map(|word| (word.text.clone(), word.start_time, word.end_time))
                .collect::<Vec<_>>(),
            "{}",
            case.name
        );
    }
    (name, output.content)
}

#[test]
fn conversion_matches_shared_ts_fixtures() {
    let output: Vec<_> = fixtures().into_iter().map(assert_matches_fixture).collect();
    if let Ok(path) = std::env::var("NONS_TTML_FIXTURE_OUTPUT") {
        let values: Vec<_> = output
            .into_iter()
            .map(|(name, content)| serde_json::json!({ "name": name, "content": content }))
            .collect();
        std::fs::write(path, serde_json::to_vec_pretty(&values).unwrap()).unwrap();
    }
}

#[test]
fn exact_and_nearest_auxiliary_matching_is_bounded_and_deterministic() {
    let starts = [1000, 1400, 2000, 3000];
    let entries = [
        AuxiliaryLine {
            start: 1100,
            text: "甲".into(),
        },
        AuxiliaryLine {
            start: 1400,
            text: "//".into(),
        },
        AuxiliaryLine {
            start: 2500,
            text: "丙".into(),
        },
        AuxiliaryLine {
            start: 3501,
            text: "丁".into(),
        },
    ];
    let matched = match_auxiliary(&starts, &entries);
    assert_eq!(
        matched,
        vec![
            Some("甲".into()),
            Some("//".into()),
            Some("丙".into()),
            None
        ]
    );
}

#[test]
fn auxiliary_tolerance_is_inclusive_at_exactly_500ms() {
    let starts = [1000];
    assert_eq!(
        match_auxiliary(
            &starts,
            &[AuxiliaryLine {
                start: 500,
                text: "edge".into()
            }]
        ),
        vec![Some("edge".into())]
    );
    assert_eq!(
        match_auxiliary(
            &starts,
            &[AuxiliaryLine {
                start: 499,
                text: "outside".into()
            }]
        ),
        vec![None]
    );
}

#[test]
fn qrc_single_word_keeps_word_timing_and_lrc_uses_line_timing() {
    let output = convert(
        &lyrics("[1000,800]word(1000,800)", "qrc", "qq"),
        10_000,
        None,
    )
    .unwrap();
    assert_eq!(output.timing, LyricTiming::Word);
    let parsed = ttml_processor::parse_ttml(&output.content).unwrap();
    assert!(parsed.lines[0].words.is_some());
    assert_eq!(parsed.metadata.timing_mode.as_deref(), Some("Word"));
    let line = convert(&lyrics("[00:01.00]line", "lrc", "qq"), 10_000, None).unwrap();
    assert_eq!(line.timing, LyricTiming::Line);
}

#[test]
fn netease_credit_lines_are_not_timestamps() {
    let credit = r#"{"t":0,"c":[{"tx":"作词: "},{"tx":"歌手","li":"http://p1.music.126.net/gIzja58gpq750oSvkvoAow==/109951173977380392.jpg","or":"orpheus://nm/artist/home?id=129104667&type=artist"}]}"#;
    for (content, format) in [
        (
            format!("{credit}\n[00:18.18]第一句\n[00:25.71]第二句"),
            "lrc",
        ),
        (format!("{credit}\n[18180,2000](18180,2000,0)第一句"), "yrc"),
    ] {
        let output = convert(&lyrics(&content, format, "netease"), 60_000, None).unwrap();
        let parsed = ttml_processor::parse_ttml(&output.content).unwrap();
        assert!(!output.content.contains("orpheus"), "{format}");
        assert_eq!(parsed.lines[0].start_time, 18_180, "{format}");
    }
}

#[test]
fn cue_does_not_shift_online_lyrics() {
    let output = convert(
        &lyrics(
            "[1000,1000]A(1000,1000)\n[3000,1000]B(3000,1000)",
            "qrc",
            "qq",
        ),
        10_000,
        Some(LyricCue {
            start_ms: 2_000,
            end_ms: 8_000,
        }),
    )
    .unwrap();
    let parsed = ttml_processor::parse_ttml(&output.content).unwrap();
    assert_eq!(
        parsed
            .lines
            .iter()
            .map(|line| line.start_time)
            .collect::<Vec<_>>(),
        vec![1000, 3000]
    );
}

#[test]
fn spaces_and_xml_entities_round_trip() {
    let mut source = lyrics("[1000,1000]A & (1000,400)<B>(1400,600)", "qrc", "qq");
    source.translation = Some("[00:01.00]A &amp; <B>".into());
    let output = convert(&source, 10_000, None).unwrap();
    let parsed = ttml_processor::parse_ttml(&output.content).unwrap();
    assert_eq!(parsed.lines[0].text, "A & <B>");
    assert_eq!(
        parsed.lines[0].translations.as_ref().unwrap()[0].text,
        "A &amp; <B>"
    );
    let words = parsed.lines[0].words.as_ref().unwrap();
    assert_eq!(words[0].text, "A &");
    assert_eq!(words[0].ends_with_space, Some(true));
}

#[test]
fn native_ttml_is_returned_unchanged_with_extensions() {
    let source = lyrics(
        r#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:itunes="http://music.apple.com/lyric-ttml-internal" xmlns:ttm="http://www.w3.org/ns/ttml#metadata"><body><div begin="1.000" end="2.000"><p begin="1.000" end="2.000" itunes:key="L1"><span begin="1.000" end="1.500">Hello </span><span begin="1.500" end="2.000">世界</span><span ttm:role="x-translation">你好</span></p></div></body></tt>"#,
        "ttml",
        "local",
    );
    let output = convert(&source, 10_000, None).unwrap();
    assert_eq!(output.content, source.content);
    assert_eq!(output.timing, LyricTiming::Word);
}

#[test]
fn oversized_input_and_output_are_rejected() {
    let mut source = lyrics("[00:01.00]A", "lrc", "qq");
    source.content = "x".repeat(MAX_LYRIC_BYTES + 1);
    assert_eq!(
        convert(&source, 10_000, None).unwrap_err().stage,
        ConvertStage::Input
    );
}

#[test]
fn overflowing_timestamps_are_rejected_before_parser_arithmetic() {
    let qrc = lyrics(
        "[999999999999999999999,1]A(999999999999999999999,1)",
        "qrc",
        "qq",
    );
    assert_eq!(
        convert(&qrc, 10_000, None).unwrap_err().stage,
        ConvertStage::Input
    );
    let lrc = lyrics("[999999999999999999999:00.000]A", "lrc", "qq");
    assert_eq!(
        convert(&lrc, 10_000, None).unwrap_err().stage,
        ConvertStage::Input
    );
}

#[test]
fn auxiliary_translation_and_romanization_overflow_is_rejected_before_parse() {
    let primary = "[1000,1000]A(1000,1000)";
    let mut translated = lyrics(primary, "qrc", "qq");
    translated.translation = Some("[999999999999999999999,1]X(999999999999999999999,1)".into());
    assert_eq!(
        convert(&translated, 10_000, None).unwrap_err().stage,
        ConvertStage::Input
    );

    let mut romanized = lyrics(primary, "qrc", "qq");
    romanized.romanization = Some("[999999999999999999999,1]X(999999999999999999999,1)".into());
    assert_eq!(
        convert(&romanized, 10_000, None).unwrap_err().stage,
        ConvertStage::Input
    );
}

#[test]
fn doctype_and_excessive_xml_depth_are_rejected() {
    let doctype = lyrics(
        r#"<!DOCTYPE tt SYSTEM "external"><tt xmlns="http://www.w3.org/ns/ttml"><body><div><p begin="1.000" end="2.000">A</p></div></body></tt>"#,
        "ttml",
        "amll",
    );
    assert_eq!(
        convert(&doctype, 10_000, None).unwrap_err().stage,
        ConvertStage::Parse
    );
    let nested = format!(
        r#"<tt xmlns="http://www.w3.org/ns/ttml"><body>{}<p begin="1.000" end="2.000">A</p>{}</body></tt>"#,
        "<div>".repeat(260),
        "</div>".repeat(260)
    );
    let deep = lyrics(&nested, "ttml", "amll");
    assert_eq!(
        convert(&deep, 10_000, None).unwrap_err().stage,
        ConvertStage::Parse
    );
}

#[test]
fn cue_shifts_rich_translation_words_and_keeps_background_vocals() {
    let source = lyrics(
        r#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:itunes="http://music.apple.com/lyric-ttml-internal" xmlns:ttm="http://www.w3.org/ns/ttml#metadata" itunes:timing="Line"><head><metadata><iTunesMetadata xmlns="http://music.apple.com/lyric-ttml-internal"><translations><translation type="replacement" xml:lang="zh-Hans"><text for="L1"><span begin="1.700" end="1.900">译文</span></text></translation></translations></iTunesMetadata></metadata></head><body><div><p begin="1.500" end="2.500" itunes:key="L1"><span begin="1.500" end="2.000">原文</span><span begin="2.000" end="2.500" ttm:role="x-bg">背景</span></p></div></body></tt>"#,
        "ttml",
        "local",
    );
    let output = convert(
        &source,
        10_000,
        Some(LyricCue {
            start_ms: 1_000,
            end_ms: 3_000,
        }),
    )
    .unwrap();
    let parsed = ttml_processor::parse_ttml(&output.content).unwrap();
    let line = &parsed.lines[0];
    assert_eq!(line.start_time, 500);
    assert!(line.background_vocal.is_some());
    let translation = &line.translations.as_ref().unwrap()[0];
    assert_eq!(translation.text, "译文");
    let word = &translation.words.as_ref().unwrap()[0];
    assert_eq!(word.start_time, 700);
    assert_eq!(word.end_time, 900);
}
