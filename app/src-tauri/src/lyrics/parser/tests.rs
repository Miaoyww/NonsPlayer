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
    let structured = parse(&case.lyrics, case.duration_ms, cue, -200).unwrap();
    assert_eq!(structured.lines.len(), case.expected.len(), "{}", case.name);
    assert_eq!(structured.effective_offset_ms, -200);
    for (line, expected) in structured.lines.iter().zip(&case.expected) {
        assert_eq!(line.start_time, expected.start_time, "{}", case.name);
        assert_eq!(line.end_time, expected.end_time, "{}", case.name);
        let text: String = line.words.iter().map(|word| word.word.as_str()).collect();
        assert_eq!(text, expected.text, "{}", case.name);
        assert_eq!(line.translated_lyric, expected.translation, "{}", case.name);
        assert_eq!(line.roman_lyric, expected.romanization, "{}", case.name);
        let actual_words: Vec<_> = line
            .words
            .iter()
            .map(|word| (word.word.clone(), word.start_time, word.end_time))
            .collect();
        let expected_words: Vec<_> = expected
            .words
            .iter()
            .map(|word| (word.text.clone(), word.start_time, word.end_time))
            .collect();
        assert_eq!(actual_words, expected_words, "{}", case.name);
    }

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
fn conversion_and_structured_parse_match_shared_ts_fixtures() {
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
fn parsed_lyric_line_json_shape_matches_amll_core() {
    let source = lyrics("[1000,1000]Hello (1000,400)world(1400,600)", "qrc", "qq");
    let parsed = parse(&source, 10_000, None, -200).unwrap();
    let json = serde_json::to_value(&parsed).unwrap();
    assert_eq!(json["source"], "qq");
    assert_eq!(json["format"], "qrc");
    assert_eq!(json["timing"], "word");
    assert_eq!(json["effectiveOffsetMs"], -200);
    let line = &json["lines"][0];
    assert_eq!(line["startTime"], 1000);
    assert_eq!(line["endTime"], 2000);
    assert_eq!(line["isBG"], false);
    assert_eq!(line["isDuet"], false);
    assert_eq!(line["translatedLyric"], "");
    assert_eq!(line["romanLyric"], "");
    assert_eq!(
        line["words"],
        serde_json::json!([
            { "startTime": 1000, "endTime": 1400, "word": "Hello " },
            { "startTime": 1400, "endTime": 2000, "word": "world" }
        ])
    );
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
fn bounded_matching_agrees_with_exhaustive_nearest_pair_ordering() {
    let mut seed: u32 = 12345;
    let mut next = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        seed
    };
    for _ in 0..500 {
        let starts: Vec<u64> = (0..(next() % 15))
            .map(|_| u64::from((next() % 20) * 100))
            .collect();
        let entries: Vec<AuxiliaryLine> = (0..(next() % 15))
            .map(|i| AuxiliaryLine {
                start: u64::from((next() % 20) * 100),
                text: i.to_string(),
            })
            .collect();
        let mut pairs = Vec::new();
        for (line, &start) in starts.iter().enumerate() {
            for (entry, item) in entries.iter().enumerate() {
                let distance = start.abs_diff(item.start);
                if distance <= AUXILIARY_TOLERANCE_MS {
                    pairs.push((distance, line, entry));
                }
            }
        }
        pairs.sort();
        let mut expected = vec![None; starts.len()];
        let mut used = vec![false; entries.len()];
        for (_, line, entry) in pairs {
            if expected[line].is_none() && !used[entry] {
                expected[line] = Some(entries[entry].text.clone());
                used[entry] = true;
            }
        }
        assert_eq!(match_auxiliary(&starts, &entries), expected);
    }
}

#[test]
fn large_equal_time_groups_preserve_order_without_a_pair_matrix() {
    let entries: Vec<AuxiliaryLine> = (0..20_000)
        .map(|i| AuxiliaryLine {
            start: 1000,
            text: i.to_string(),
        })
        .collect();
    let starts = vec![1000; 20_001];
    let result = match_auxiliary(&starts, &entries);
    assert_eq!(result[0].as_deref(), Some("0"));
    assert_eq!(result[19_999].as_deref(), Some("19999"));
    assert_eq!(result[20_000], None);
}

#[test]
fn slash_placeholders_and_dense_credits_match_ts_behavior() {
    let mut source = lyrics(
        "[00:01.00]Produced by: Example\n[00:03.00]A // B",
        "lrc",
        "qq",
    );
    source.translation = Some("[00:01.00] // \n[00:03.00]译文 // 内容".into());
    source.romanization = Some("[00:01.00]//\n[00:03.00]words / words".into());
    let parsed = parse(&source, 4000, None, 0).unwrap();
    assert_eq!(parsed.lines[0].translated_lyric, "");
    assert_eq!(parsed.lines[0].roman_lyric, "");
    assert_eq!(parsed.lines[1].translated_lyric, "译文 // 内容");
    assert_eq!(parsed.lines[1].words[0].word, "A // B");
    assert_eq!(parsed.lines[1].roman_lyric, "words / words");

    let times = [23910, 23920, 23921, 23924, 23928, 23930, 29880];
    let content = times
        .iter()
        .enumerate()
        .map(|(index, time)| format!("[{time},100]Line {index}({time},100)"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut credits = lyrics(&content, "qrc", "qq");
    credits.translation = Some(
        "[00:23.910]//\n[00:23.920]//\n[00:23.920]//\n[00:23.920]//\n[00:23.920]//\n[00:23.930]译文一\n[00:29.880]译文二"
            .into(),
    );
    let parsed = parse(&credits, 31_000, None, 0).unwrap();
    let translations: Vec<_> = parsed
        .lines
        .iter()
        .map(|line| line.translated_lyric.as_str())
        .collect();
    assert_eq!(translations, vec!["", "", "", "", "", "译文一", "译文二"]);
}

#[test]
fn overlapping_qrc_word_timings_stop_at_next_word_start() {
    let source = lyrics(
        "[195732,6503]「(195732,231)愛(195963,448)し(196411,456)た(196867,464)い(197331,425)」(197756,4479)と(197756,512)祈(198564,384)り(198948,559)な(199507,713)が(200220,257)ら(200477,1758)",
        "qrc",
        "qq",
    );
    let parsed = parse(&source, 210_000, None, 0).unwrap();
    let words: Vec<_> = parsed.lines[0]
        .words
        .iter()
        .map(|w| (w.word.as_str(), w.start_time, w.end_time))
        .collect();
    assert_eq!(
        words,
        vec![
            ("「", 195732, 195963),
            ("愛", 195963, 196411),
            ("し", 196411, 196867),
            ("た", 196867, 197331),
            ("い", 197331, 197756),
            ("」", 197756, 197756),
            ("と", 197756, 198268),
            ("祈", 198564, 198948),
            ("り", 198948, 199507),
            ("な", 199507, 200220),
            ("が", 200220, 200477),
            ("ら", 200477, 202235),
        ]
    );
}

#[test]
fn local_lrc_covers_all_three_styles_slashes_and_online_duplicates() {
    let inline = parse(
        &lyrics(
            "[00:10.00]First line / 第一句\n[00:15.00]Second line／第二句",
            "lrc",
            "local",
        ),
        30_000,
        None,
        0,
    )
    .unwrap();
    assert_eq!(inline.lines[0].translated_lyric, "第一句");
    assert_eq!(inline.lines[1].translated_lyric, "第二句");

    let interleaved = parse(
        &lyrics(
            "[00:10.00]First line\n[00:10.00]第一句\n[00:15.00]Second line",
            "lrc",
            "local",
        ),
        30_000,
        None,
        0,
    )
    .unwrap();
    assert_eq!(interleaved.lines.len(), 2);
    assert_eq!(interleaved.lines[0].translated_lyric, "第一句");
    assert_eq!(interleaved.lines[1].translated_lyric, "");

    let block = parse(
        &lyrics(
            "[00:10.00]First line\n[00:15.00]Second line\n\n[00:10.00]第一句\n[00:15.00]第二句",
            "lrc",
            "local",
        ),
        30_000,
        None,
        0,
    )
    .unwrap();
    assert_eq!(block.lines.len(), 2);
    assert_eq!(block.lines[0].translated_lyric, "第一句");
    assert_eq!(block.lines[1].translated_lyric, "第二句");

    let no_split = parse(
        &lyrics("[00:10.00]AC/DC\n[00:15.00]Rock and roll", "lrc", "local"),
        30_000,
        None,
        0,
    )
    .unwrap();
    assert_eq!(no_split.lines[0].words[0].word, "AC/DC");
    assert_eq!(no_split.lines[0].translated_lyric, "");

    let enhanced = parse(
        &lyrics(
            "[00:10.00]<00:10.00>Hello <00:10.50>world<00:11.00> / 你好世界",
            "lrc",
            "local",
        ),
        30_000,
        None,
        0,
    )
    .unwrap();
    assert_eq!(enhanced.lines[0].translated_lyric, "你好世界");
    assert_eq!(enhanced.lines[0].words.len(), 2);
    assert_eq!(enhanced.lines[0].words[0].word, "Hello ");
    assert_eq!(enhanced.lines[0].words[0].start_time, 10_000);
    assert_eq!(enhanced.lines[0].words[0].end_time, 10_500);
    assert_eq!(enhanced.lines[0].words[1].word, "world");
    assert_eq!(enhanced.lines[0].words[1].start_time, 10_500);
    assert_eq!(enhanced.lines[0].words[1].end_time, 11_000);

    let repaired = parse(
        &lyrics(
            "[03:03.678]<03:03.679>a<03:03.679>b<03:03.679>c<03:03.679>d<03:03.679>e\n[03:03.678]{\"t\":184882,\"c\":[{\"tx\":\"平面设计Graphic Design: \"},{\"tx\":\"候e\"}]}\n[03:05.000]next",
            "lrc",
            "netease",
        ),
        200_000,
        None,
        0,
    )
    .unwrap();
    for line in &repaired.lines {
        assert!(line.end_time >= line.start_time);
        for word in &line.words {
            assert!(word.end_time >= word.start_time);
        }
    }
    assert_eq!(repaired.lines[0].end_time, 185_000);
    assert_eq!(repaired.lines[0].words[4].end_time, 185_000);

    let online_dup = parse(
        &lyrics("[00:10.00]First line\n[00:10.00]第一句", "lrc", "netease"),
        30_000,
        None,
        0,
    )
    .unwrap();
    assert_eq!(online_dup.lines.len(), 2);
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
fn netease_metadata_lines_are_stripped_and_parse_errors_are_logged() {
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

    let plain_json = parse(
        &lyrics("[00:01.000]{\"foo\":\"bar\"}", "lrc", "netease"),
        10_000,
        None,
        0,
    )
    .unwrap();
    assert_eq!(plain_json.lines[0].words[0].word, "{\"foo\":\"bar\"}");

    crate::infrastructure::diagnostics::test_log::start();
    assert!(!is_netease_metadata("[00:01.000]{not-json"));
    let logs = crate::infrastructure::diagnostics::test_log::take();
    assert!(logs
        .iter()
        .any(|record| record.contains("lyrics.netease_metadata.parse")));
}

#[test]
fn empty_and_malformed_lyrics_return_parse_errors() {
    assert_eq!(
        parse(&lyrics("", "lrc", "qq"), 10_000, None, 0)
            .unwrap_err()
            .stage,
        ConvertStage::Parse
    );
    assert_eq!(
        parse(&lyrics("<html>error</html>", "qrc", "qq"), 10_000, None, 0)
            .unwrap_err()
            .stage,
        ConvertStage::Parse
    );
    assert_eq!(
        parse(
            &lyrics("[1000,1000]no word timestamps", "qrc", "qq"),
            10_000,
            None,
            0
        )
        .unwrap_err()
        .stage,
        ConvertStage::Parse
    );
    assert_eq!(
        parse(&lyrics("[00:01.00]A", "unknown", "qq"), 10_000, None, 0)
            .unwrap_err()
            .stage,
        ConvertStage::Input
    );
}

#[test]
fn cue_does_not_shift_online_lyrics_and_rejects_empty_local_window() {
    let cue = Some(LyricCue {
        start_ms: 2_000,
        end_ms: 8_000,
    });
    let output = convert(
        &lyrics(
            "[1000,1000]A(1000,1000)\n[3000,1000]B(3000,1000)",
            "qrc",
            "qq",
        ),
        10_000,
        cue,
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

    let local = lyrics(
        "[00:01.00]before\n[00:03.00]inside\n[00:05.00]next track",
        "lrc",
        "local",
    );
    let err = parse(
        &local,
        1_000,
        Some(LyricCue {
            start_ms: 6_000,
            end_ms: 7_000,
        }),
        0,
    )
    .unwrap_err();
    assert_eq!(err.stage, ConvertStage::Normalize);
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
fn native_ttml_is_returned_unchanged_with_extensions_and_parses_to_lines() {
    let source = lyrics(
        r#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:itunes="http://music.apple.com/lyric-ttml-internal" xmlns:ttm="http://www.w3.org/ns/ttml#metadata"><body><div begin="1.000" end="2.000"><p begin="1.000" end="2.000" itunes:key="L1"><span begin="1.000" end="1.500">Hello </span><span begin="1.500" end="2.000">世界</span><span ttm:role="x-translation">你好</span></p></div></body></tt>"#,
        "ttml",
        "local",
    );
    let output = convert(&source, 10_000, None).unwrap();
    assert_eq!(output.content, source.content);
    assert_eq!(output.timing, LyricTiming::Word);

    let parsed = parse(&source, 10_000, None, 100).unwrap();
    assert_eq!(parsed.timing, LyricTiming::Word);
    assert_eq!(parsed.effective_offset_ms, 100);
    assert_eq!(parsed.lines[0].words.len(), 2);
    assert_eq!(parsed.lines[0].words[0].word, "Hello ");
    assert_eq!(parsed.lines[0].words[1].word, "世界");
    assert_eq!(parsed.lines[0].translated_lyric, "你好");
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
    assert!(!valid_ttml("<html><body>Unavailable</body></html>"));
    assert!(!valid_ttml("<tt><body>"));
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
    assert!(valid_ttml(
        "<tt xmlns='http://www.w3.org/ns/ttml'><body/></tt>"
    ));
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

    let structured = parse(
        &source,
        10_000,
        Some(LyricCue {
            start_ms: 1_000,
            end_ms: 3_000,
        }),
        0,
    )
    .unwrap();
    assert_eq!(structured.lines.len(), 2);
    assert!(!structured.lines[0].is_bg);
    assert!(structured.lines[1].is_bg);
    assert_eq!(structured.lines[0].start_time, 500);
    assert_eq!(structured.lines[0].translated_lyric, "译文");
}
