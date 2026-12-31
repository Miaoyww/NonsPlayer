use super::*;
use crate::model::{Track, TrackSource};
use std::io::Write;

fn wave(rate: u32, channels: u16, frames: usize) -> Arc<tempfile::NamedTempFile> {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    let size = (frames * channels as usize * 2) as u32;
    file.write_all(b"RIFF").unwrap();
    file.write_all(&(size + 36).to_le_bytes()).unwrap();
    file.write_all(b"WAVEfmt \x10\0\0\0\x01\0").unwrap();
    file.write_all(&channels.to_le_bytes()).unwrap();
    file.write_all(&rate.to_le_bytes()).unwrap();
    file.write_all(&(rate * u32::from(channels) * 2).to_le_bytes())
        .unwrap();
    file.write_all(&(channels * 2).to_le_bytes()).unwrap();
    file.write_all(&16u16.to_le_bytes()).unwrap();
    file.write_all(b"data").unwrap();
    file.write_all(&size.to_le_bytes()).unwrap();
    for frame in 0..frames {
        let value = (frame as i16).wrapping_mul(7);
        for _ in 0..channels {
            file.write_all(&value.to_le_bytes()).unwrap();
        }
    }
    file.flush().unwrap();
    Arc::new(file)
}

fn resolved(file: Arc<tempfile::NamedTempFile>) -> ResolvedTrack {
    ResolvedTrack {
        uri: url::Url::from_file_path(file.path()).unwrap().into(),
        decoded_audio: Some(file.clone()),
        quality: None,
        track: Track {
            key: "test".into(),
            title: "test".into(),
            aliases: vec![],
            artist: String::new(),
            artists: vec![],
            album: String::new(),
            duration_ms: 0,
            cover: String::new().into(),
            source: TrackSource::Local {
                path: file.path().to_string_lossy().into_owned(),
                netease_id: None,
                cue: None,
            },
        },
    }
}

fn online(uri: String) -> ResolvedTrack {
    ResolvedTrack {
        uri,
        decoded_audio: None,
        quality: None,
        track: Track {
            key: "test".into(),
            title: "test".into(),
            aliases: vec![],
            artist: "test".into(),
            artists: vec![],
            album: String::new(),
            duration_ms: 500,
            cover: String::new().into(),
            source: TrackSource::Online {
                track: Box::new(nons_music_adapter_sdk::identity::MusicTrack {
                    reference: nons_music_adapter_sdk::identity::EntityRef {
                        source: "test".to_owned().try_into().unwrap(),
                        kind: nons_music_adapter_sdk::identity::EntityKind::Track,
                        id: "1".to_owned().try_into().unwrap(),
                    },
                    title: "test".into(),
                    aliases: vec![],
                    artist: "test".into(),
                    artists: vec![],
                    album: String::new(),
                    album_reference: None,
                    duration_ms: 500,
                    cover: Default::default(),
                    associations: vec![],
                    lyric_identifiers: vec![],
                    unavailable_reason: None,
                }),
            },
        },
    }
}

fn decode_all(resolved: ResolvedTrack, rate: u32, channels: usize, position: u64) -> Vec<f32> {
    let decoder = Decoder::spawn(resolved, rate, channels, position).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut samples = Vec::new();
    loop {
        let done = decoder.buffer.done.load(Ordering::Acquire);
        if let Some(chunk) = decoder.buffer.samples.pop() {
            samples.extend_from_slice(&chunk.samples);
            decoder.buffer.recycle(chunk);
        } else if done {
            break;
        } else {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(Instant::now() < deadline, "decoder stalled");
    }
    assert!(
        !decoder.buffer.failed.load(Ordering::Acquire),
        "{:?}",
        decoder.buffer.error.lock().unwrap()
    );
    samples
}

fn voice(
    id: u64,
    rate: u32,
    channels: usize,
    duration_ms: u64,
    start_ms: u64,
    value: f32,
    frames: usize,
) -> Voice {
    let buffer = buffer::Buffer::new(rate, channels, duration_ms, start_ms);
    for slice in vec![value; frames * channels].chunks(buffer::CHUNK_FRAMES * channels) {
        let mut chunk = buffer.take_chunk().unwrap();
        chunk.epoch = 0;
        chunk.base_ms = start_ms;
        chunk.samples.extend_from_slice(slice);
        buffer.samples.push(chunk).unwrap();
    }
    buffer.done.store(true, Ordering::Release);
    Voice::new(id, buffer, start_ms, start_ms)
}

#[test]
fn decoder_failure_is_preserved_for_playback_feedback() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(b"not an audio file").unwrap();
    file.flush().unwrap();
    let decoder = Decoder::spawn(resolved(Arc::new(file)), 48000, 2, 0).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !decoder.buffer.done.load(Ordering::Acquire) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(
        decoder.buffer.done.load(Ordering::Acquire),
        "decoder stalled"
    );
    assert!(decoder.buffer.failed.load(Ordering::Acquire));
    assert!(decoder
        .buffer
        .error
        .lock()
        .unwrap()
        .as_deref()
        .is_some_and(|error| error.contains("解析音频失败")));
}

#[test]
fn ffmpeg_preserves_short_tail_and_accurately_seeks_inside_a_frame() {
    let file = wave(48000, 2, 10_007);
    let all = decode_all(resolved(file.clone()), 48000, 2, 0);
    assert_eq!(all.len(), 20_014);
    let seeked = decode_all(resolved(file), 48000, 2, 73);
    assert_eq!(seeked, all[73 * 48 * 2..]);
}

#[test]
fn in_place_seek_reuses_decoder_stream_and_preserves_preload() {
    let file = wave(48000, 2, 48_000);
    let decoder = Decoder::spawn(resolved(file.clone()), 48000, 2, 0).unwrap();
    let next_decoder = Decoder::spawn(resolved(file), 48000, 2, 0).unwrap();
    let current_buffer = decoder.buffer.clone();
    let next_buffer = next_decoder.buffer.clone();
    let mut mixer = Mixer::new(
        Voice::new(1, current_buffer.clone(), 0, 0),
        true,
        1.0,
        false,
        0,
    );
    let rt = mixer.rt.clone();
    mixer.next = Some(Voice::new(2, next_buffer.clone(), 0, 0));
    mixer.publish_telemetry();

    let mut engine = AudioEngine::new().unwrap();
    engine.current_voice_id = Some(1);
    engine.next_voice_id = Some(2);
    engine.stream_opens = 1;
    engine.session = Some(Session {
        rt,
        output_bridge: None,
        detached_mixer: Some(mixer),
        decoders: vec![(1, decoder), (2, next_decoder)],
        rate: 48000,
        channels: 2,
        drained_at: None,
    });

    // Wait for initial EOF so we also prove seeking backward from EOF wakes the same decoder.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !current_buffer.done.load(Ordering::Acquire) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(current_buffer.done.load(Ordering::Acquire));

    engine.seek(250).unwrap();
    // Stream must NOT be recreated and preload must remain intact.
    assert_eq!(engine.stream_opens, 1);
    assert_eq!(engine.next_voice_id, Some(2));
    assert!(!next_buffer.stop.load(Ordering::Acquire));

    let session = engine.session.as_mut().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut first_seeked = None;
    while Instant::now() < deadline {
        let mut out = [0.0f32; 2];
        session.detached_mixer.as_mut().unwrap().render(&mut out);
        if session
            .detached_mixer
            .as_ref()
            .unwrap()
            .current
            .position_ms()
            >= 250
            && out[0] != 0.0
        {
            first_seeked = Some(out[0]);
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let expected = (250i16 * 48).wrapping_mul(7) as f32 / 32768.0;
    let actual = first_seeked.expect("in-place seek never produced PCM at target");
    assert!(
        (actual - expected).abs() < 0.0005,
        "actual={actual} expected={expected}"
    );
    assert!(Arc::ptr_eq(
        &session
            .detached_mixer
            .as_ref()
            .unwrap()
            .next
            .as_ref()
            .unwrap()
            .buffer,
        &next_buffer
    ));
}

#[test]
fn resampling_drains_delayed_samples_and_mono_is_remixed_to_stereo() {
    let all = decode_all(resolved(wave(44100, 1, 4410)), 48000, 2, 0);
    assert!((all.len() as i64 - 9600).abs() <= 2, "{}", all.len());
    assert!(all.chunks_exact(2).all(|frame| frame[0] == frame[1]));
}

#[test]
fn cue_seek_and_end_are_enforced_at_the_pcm_boundary() {
    let mut track = resolved(wave(48000, 2, 48_000));
    if let TrackSource::Local { cue, .. } = &mut track.track.source {
        *cue = Some(nons_music_adapter_sdk::queue::CueTrack {
            sheet_path: "test.cue".into(),
            track_number: 2,
            start_ms: 100,
            end_ms: 300,
        });
    }
    let all = decode_all(track, 48000, 2, 75);
    assert_eq!(all.len(), 125 * 48 * 2);
    assert!((all[0] - (175i16 * 48).wrapping_mul(7) as f32 / 32768.0).abs() < 0.0001);
}

#[test]
fn stalled_decoder_has_bounded_memory_and_stop_releases_full_buffer() {
    let decoder = Decoder::spawn(
        resolved(wave(48000, 2, 48_000 * (buffer::BUFFER_MS / 1000 + 1))),
        48000,
        2,
        0,
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while !decoder.buffer.samples.is_full() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(decoder.buffer.samples.is_full());
    let expected_frames = 48_000 * buffer::BUFFER_MS / 1000 + buffer::CHUNK_FRAMES;
    assert!(decoder.buffer.samples.capacity() * buffer::CHUNK_FRAMES <= expected_frames);
    let start = Instant::now();
    drop(decoder);
    assert!(start.elapsed() < Duration::from_millis(200));
}

#[test]
fn silence_during_underrun_does_not_advance_the_media_clock() {
    let current = voice(1, 1000, 2, 1000, 700, 0.5, 10);
    let mut mixer = Mixer::new(current, true, 1.0, false, 0);
    let mut output = [0.0f32; 40];
    mixer.render(&mut output);
    assert_eq!(&output[..20], &[0.5; 20]);
    assert_eq!(&output[20..], &[0.0; 20]);
    assert_eq!(mixer.current.position_ms(), 710);
    assert!(mixer.current.finished());
}

#[test]
fn pause_fade_reverses_from_current_gain_and_freezes_when_paused() {
    let mut mixer = Mixer::new(voice(1, 1000, 2, 1000, 0, 0.8, 500), true, 1.0, false, 0);
    mixer.rt.set_options(true, 0);
    mixer.rt.set_intent(false, 1.0);
    let mut down = [0.0f32; 100];
    mixer.render(&mut down);
    assert!((down[98] - 0.6).abs() < 0.001);
    mixer.rt.set_intent(true, 1.0);
    let mut up = [0.0f32; 100];
    mixer.render(&mut up);
    assert!(up[0] >= down[98] && up[0] < 0.61);
    mixer.rt.set_intent(false, 1.0);
    mixer.render(&mut [0.0f32; 400]);
    let position = mixer.current.position_ms();
    let mut silence = [1.0f32; 100];
    mixer.render(&mut silence);
    assert_eq!(silence, [0.0; 100]);
    assert_eq!(mixer.current.position_ms(), position);
}

#[test]
fn crossfade_uses_one_output_clock_and_preserves_channel_frames() {
    let mut mixer = Mixer::new(voice(1, 1000, 2, 100, 0, 0.8, 100), true, 1.0, false, 40);
    mixer.next = Some(voice(2, 1000, 2, 100, 0, 0.2, 100));
    let mut output = [0.0f32; 200];
    mixer.render(&mut output);
    assert!(mixer.transition_started && mixer.transition_finished);
    assert_eq!(mixer.current.position_ms(), 40);
    assert_eq!(mixer.outgoing.as_ref().unwrap().position_ms(), 100);
    assert!(output.chunks_exact(2).all(|frame| frame[0] == frame[1]));
    assert!((output[120] - 0.785).abs() < 0.001);
    assert!((output[198] - 0.2).abs() < 0.001);
    assert!(output
        .iter()
        .all(|sample| sample.is_finite() && *sample <= 0.8));
}

#[test]
fn crossfade_freezes_during_pause_and_does_not_jump_gain_on_starvation() {
    let mut mixer = Mixer::new(voice(1, 1000, 2, 100, 0, 0.8, 100), true, 1.0, false, 40);
    let next = voice(2, 1000, 2, 100, 0, 0.2, 10);
    next.buffer.done.store(false, Ordering::Release);
    let buffer = next.buffer.clone();
    mixer.next = Some(next);
    mixer.render(&mut [0.0f32; 140]);
    assert_eq!(mixer.current.position_ms(), 10);
    mixer.rt.set_intent(false, 1.0);
    mixer.render(&mut [0.0f32; 100]);
    assert_eq!(mixer.current.position_ms(), 10);
    mixer.rt.set_intent(true, 1.0);
    mixer.render(&mut [0.0f32; 20]);
    assert_eq!(mixer.outgoing.as_ref().unwrap().position_ms(), 70);
    let mut chunk = buffer.take_chunk().unwrap();
    chunk.epoch = 0;
    chunk.base_ms = 0;
    chunk.samples.extend_from_slice(&[0.2; 20]);
    buffer.samples.push(chunk).unwrap();
    let mut output = [0.0f32; 20];
    mixer.render(&mut output);
    assert!((output[0] - 0.635).abs() < 0.001);
    assert_eq!(mixer.current.position_ms(), 20);
}

#[test]
fn short_incoming_limits_overlap_and_early_eof_releases_the_transition() {
    let mut mixer = Mixer::new(voice(1, 1000, 2, 100, 0, 0.8, 100), true, 1.0, false, 80);
    mixer.next = Some(voice(2, 1000, 2, 20, 0, 0.2, 20));
    mixer.render(&mut [0.0f32; 158]);
    assert!(!mixer.transition_started);
    mixer.render(&mut [0.0f32; 42]);
    assert!(mixer.transition_finished);
    assert_eq!(mixer.outgoing.as_ref().unwrap().position_ms(), 100);
    assert_eq!(mixer.current.position_ms(), 20);

    let mut mixer = Mixer::new(voice(1, 1000, 2, 100, 0, 0.8, 100), true, 1.0, false, 80);
    mixer.next = Some(voice(2, 1000, 2, 100, 0, 0.2, 20));
    let mut output = [0.0f32; 200];
    mixer.render(&mut output);
    assert!(mixer.transition_finished);
    assert_eq!(mixer.outgoing.as_ref().unwrap().position_ms(), 100);
    assert!(
        output[100] > 0.0,
        "outgoing tail was discarded after incoming EOF"
    );
}

#[test]
fn play_fade_waits_for_pcm_but_pause_can_finish_during_buffering() {
    let current = voice(1, 1000, 2, 1000, 0, 0.8, 0);
    current.buffer.done.store(false, Ordering::Release);
    let buffer = current.buffer.clone();
    let mut mixer = Mixer::new(current, true, 1.0, true, 0);
    mixer.render(&mut [0.0f32; 800]);
    let mut chunk = buffer.take_chunk().unwrap();
    chunk.epoch = 0;
    chunk.base_ms = 0;
    chunk.samples.extend_from_slice(&[0.8; 20]);
    buffer.samples.push(chunk).unwrap();
    let mut output = [0.0f32; 20];
    mixer.render(&mut output);
    assert!((output[0] - 0.004).abs() < 0.0001);
    mixer.rt.set_intent(false, 1.0);
    mixer.render(&mut [0.0f32; 400]);
    assert_eq!(mixer.current.position_ms(), 10);
    buffer.done.store(true, Ordering::Release);
}

#[test]
fn cancelling_preload_preserves_a_promoted_transition_and_its_gain() {
    let mut mixer = Mixer::new(voice(1, 1000, 2, 100, 0, 0.8, 100), true, 1.0, false, 40);
    mixer.next = Some(voice(2, 1000, 2, 100, 0, 0.2, 100));
    mixer.render(&mut [0.0f32; 140]);
    let rt = mixer.rt.clone();
    let mut engine = AudioEngine::new().unwrap();
    engine.current_voice_id = Some(2);
    engine.next_voice_id = None;
    engine.session = Some(Session {
        rt,
        output_bridge: None,
        detached_mixer: Some(mixer),
        decoders: vec![],
        rate: 1000,
        channels: 2,
        drained_at: None,
    });
    engine.cancel_preload().unwrap();
    let mixer = engine
        .session
        .as_mut()
        .unwrap()
        .detached_mixer
        .as_mut()
        .unwrap();
    assert!(mixer.outgoing.is_some());
    let mut output = [0.0f32; 2];
    mixer.render(&mut output);
    assert!((output[0] - 0.635).abs() < 0.001);
}

#[test]
fn early_eof_waits_for_outgoing_and_drain_latency_accounts_for_block_size() {
    let mut mixer = Mixer::new(voice(1, 1000, 2, 100, 0, 0.8, 100), true, 1.0, false, 80);
    mixer.next = Some(voice(2, 1000, 2, 100, 0, 0.2, 10));
    mixer.render(&mut [0.0f32; 80]);
    assert!(mixer.current.finished() && !mixer.transition_finished);
    let rt = mixer.rt.clone();
    let mut engine = AudioEngine::new().unwrap();
    engine.session = Some(Session {
        rt,
        output_bridge: None,
        detached_mixer: Some(mixer),
        decoders: vec![],
        rate: 1000,
        channels: 2,
        drained_at: None,
    });
    assert_ne!(engine.poll().unwrap().kind, FeedbackKind::Ended);
    assert_eq!(
        output_drain_ms(Duration::from_millis(12), 960, 48000, 2),
        22
    );
    assert_eq!(output_drain_ms(Duration::ZERO, 2, 48000, 2), 1);
}

#[test]
fn pause_resume_does_not_falsely_trigger_output_stalled() {
    let current = voice(1, 1000, 2, 1000, 0, 0.5, 200);
    current.buffer.done.store(false, Ordering::Release);
    let mut mixer = Mixer::new(current, true, 1.0, false, 0);
    mixer.render(&mut [0.0f32; 20]);
    let rt = mixer.rt.clone();
    let mut engine = AudioEngine::new().unwrap();
    engine.playing = true;
    engine.current_voice_id = Some(1);
    engine.last_consumed = rt.current_consumed.load(Ordering::Acquire);
    engine.last_consumed_at = Instant::now() - Duration::from_secs(5);
    engine.session = Some(Session {
        rt,
        output_bridge: None,
        detached_mixer: Some(mixer),
        decoders: vec![],
        rate: 1000,
        channels: 2,
        drained_at: None,
    });
    // Pause for longer than OUTPUT_STALL_TIMEOUT, then resume before the next audio callback.
    engine.intent(false, 1.0).unwrap();
    let paused_feedback = engine.poll().unwrap();
    assert_eq!(paused_feedback.kind, FeedbackKind::Paused);
    engine.last_consumed_at = Instant::now() - Duration::from_secs(5);
    engine.intent(true, 1.0).unwrap();
    let resumed_feedback = engine.poll().unwrap();
    assert_ne!(resumed_feedback.kind, FeedbackKind::OutputStalled);
}

#[test]
fn rebuffer_hysteresis_holds_silence_until_threshold_or_eof() {
    let current = voice(1, 1000, 2, 5000, 0, 0.5, 0);
    current.buffer.done.store(false, Ordering::Release);
    let buffer = current.buffer.clone();
    let mut mixer = Mixer::new(current, true, 1.0, false, 0).with_rebuffer_ms(100);
    // Underrun enters buffering state.
    let mut out = [1.0f32; 20];
    mixer.render(&mut out);
    assert!(mixer.buffering);
    assert_eq!(out, [0.0; 20]);
    // Adding less than the 100-frame rebuffer threshold keeps holding silence.
    let mut small = buffer.take_chunk().unwrap();
    small.epoch = 0;
    small.base_ms = 0;
    small.samples.extend_from_slice(&[0.5; 100]); // 50 frames at 1000Hz stereo
    let small_len = small.samples.len() as u64;
    buffer.samples.push(small).unwrap();
    buffer.add_buffered(small_len);
    let mut held = [1.0f32; 20];
    mixer.render(&mut held);
    assert!(mixer.buffering);
    assert_eq!(held, [0.0; 20]);
    // Reaching the 100-frame threshold resumes smooth playback immediately.
    let mut more = buffer.take_chunk().unwrap();
    more.epoch = 0;
    more.base_ms = 0;
    more.samples.extend_from_slice(&[0.5; 120]); // +60 frames = 110 frames total
    let more_len = more.samples.len() as u64;
    buffer.samples.push(more).unwrap();
    buffer.add_buffered(more_len);
    let mut resumed = [0.0f32; 20];
    mixer.render(&mut resumed);
    assert!(!mixer.buffering);
    assert_eq!(resumed, [0.5; 20]);
    // Flush remaining frames at EOF even if below threshold.
    buffer.done.store(true, Ordering::Release);
}

#[test]
fn preload_reuses_decoded_pcm_and_poll_reports_transition_with_next_clock() {
    let mut engine = AudioEngine::new().unwrap();
    let first = Decoder::spawn(resolved(wave(48000, 2, 9600)), 48000, 2, 0).unwrap();
    let second = Decoder::spawn(resolved(wave(48000, 2, 9600)), 48000, 2, 0).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while (!first.buffer.done.load(Ordering::Acquire)
        || !second.buffer.done.load(Ordering::Acquire))
        && Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(
        first.buffer.done.load(Ordering::Acquire) && second.buffer.done.load(Ordering::Acquire)
    );
    let next = second.buffer.clone();
    let mut mixer = Mixer::new(
        Voice::new(1, first.buffer.clone(), 0, 0),
        true,
        1.0,
        false,
        100,
    );
    mixer.next = Some(Voice::new(2, next.clone(), 2000, 2000));
    mixer.render(&mut vec![0.0f32; 150 * 48 * 2]);
    assert!(mixer.transition_started && !mixer.transition_finished);
    let rt = mixer.rt.clone();
    engine.current_voice_id = Some(1);
    engine.next_voice_id = Some(2);
    engine.session = Some(Session {
        rt,
        output_bridge: None,
        detached_mixer: Some(mixer),
        decoders: vec![(1, first), (2, second)],
        rate: 48000,
        channels: 2,
        drained_at: None,
    });
    let feedback = engine.poll().unwrap();
    assert_eq!(feedback.kind, FeedbackKind::Transition);
    assert_eq!(feedback.next_voice_id, Some(2));
    assert_eq!(feedback.position_ms, 2050);
    assert_eq!(
        crate::audio::track_position(
            Some(&{
                let mut track = resolved(wave(48000, 2, 48)).track;
                if let TrackSource::Local { cue, .. } = &mut track.source {
                    *cue = Some(nons_music_adapter_sdk::queue::CueTrack {
                        sheet_path: "x".into(),
                        track_number: 1,
                        start_ms: 2000,
                        end_ms: 2200,
                    });
                }
                track
            }),
            feedback.position_ms
        ),
        50
    );
    assert!(Arc::ptr_eq(
        &engine
            .session
            .as_ref()
            .unwrap()
            .detached_mixer
            .as_ref()
            .unwrap()
            .current
            .buffer,
        &next
    ));
}

#[tokio::test]
async fn ffmpeg_http_uses_controlled_ranges_and_stop_cancels_a_hung_probe() {
    use axum::{
        body::Body,
        http::{Request, Response, StatusCode},
        Router,
    };
    let file = wave(48000, 2, 24_000);
    let bytes = Arc::new(std::fs::read(file.path()).unwrap());
    let requests = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let observed = requests.clone();
    let bounded = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let bounded_requests = bounded.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let upstream = tokio::spawn(async move {
        axum::serve(
            listener,
            Router::new().fallback(move |request: Request<Body>| {
                let bytes = bytes.clone();
                let requests = observed.clone();
                let bounded_requests = bounded_requests.clone();
                async move {
                    requests.fetch_add(1, Ordering::Relaxed);
                    assert_eq!(
                        request.headers().get("authorization").unwrap(),
                        "Bearer audio-fixture"
                    );
                    if request.uri().path() == "/hang" {
                        std::future::pending::<()>().await;
                    }
                    let range = request.headers().get("range").unwrap().to_str().unwrap();
                    let Some(start) = range.strip_prefix("bytes=").unwrap().strip_suffix('-')
                    else {
                        bounded_requests.fetch_add(1, Ordering::Relaxed);
                        return Response::new(Body::from(bytes.as_ref().clone()));
                    };
                    let start: usize = start.parse().unwrap();
                    let end = bytes.len() - 1;
                    Response::builder()
                        .status(StatusCode::PARTIAL_CONTENT)
                        .header(
                            "content-range",
                            format!("bytes {start}-{end}/{}", bytes.len()),
                        )
                        .header("content-length", end - start + 1)
                        .body(Body::from(bytes[start..=end].to_vec()))
                        .unwrap()
                }
            }),
        )
        .await
        .unwrap();
    });
    let source = online(format!("http://{address}/audio"));
    let ticket = crate::music::manager::ResourceTicket::for_audio_test(
        source.uri.clone(),
        vec![("Authorization".into(), "Bearer audio-fixture".into())],
    );
    let shared = tokio::task::spawn_blocking(move || {
        let decoder = Decoder::spawn_with_resource(
            source,
            48000,
            2,
            137,
            Some(ticket),
            0,
            HttpStreamContext::fallback(true),
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while !decoder.buffer.done.load(Ordering::Acquire) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(decoder.buffer.done.load(Ordering::Acquire));
        assert!(
            !decoder.buffer.failed.load(Ordering::Acquire),
            "{:?}",
            decoder.buffer.error.lock().unwrap()
        );
        let count: usize = std::iter::from_fn(|| decoder.buffer.samples.pop())
            .map(|chunk| chunk.samples.len())
            .sum();
        assert_eq!(count, (500 - 137) * 48 * 2);
        decoder.buffer.clone()
    })
    .await
    .unwrap();
    assert!(shared.done.load(Ordering::Acquire));
    assert!(requests.load(Ordering::Relaxed) > 0);
    assert_eq!(bounded.load(Ordering::Relaxed), 0);
    let decoder = Decoder::spawn_with_resource(
        online(format!("http://{address}/hang")),
        48000,
        2,
        0,
        None,
        0,
        HttpStreamContext::fallback(true),
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    let before = requests.load(Ordering::Relaxed);
    while requests.load(Ordering::Relaxed) == before && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert!(
        requests.load(Ordering::Relaxed) > before,
        "hung probe did not reach the upstream"
    );
    let start = Instant::now();
    decoder.buffer.stop();
    while !decoder.buffer.done.load(Ordering::Acquire)
        && start.elapsed() < Duration::from_millis(500)
    {
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert!(decoder.buffer.done.load(Ordering::Acquire));
    assert!(start.elapsed() < Duration::from_millis(500));
    upstream.abort();
}

#[tokio::test]
async fn expired_online_lease_fails_instead_of_streaming() {
    let uri = "http://127.0.0.1:1/audio".to_owned();
    let ticket = crate::music::manager::ResourceTicket::for_audio_test_expired(uri.clone());
    let decoder = Decoder::spawn_with_resource(
        online(uri),
        48000,
        2,
        0,
        Some(ticket),
        0,
        HttpStreamContext::fallback(true),
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while !decoder.buffer.done.load(Ordering::Acquire) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(decoder.buffer.done.load(Ordering::Acquire));
    assert!(decoder.buffer.failed.load(Ordering::Acquire));
    assert!(decoder.buffer.failure_retryable.load(Ordering::Acquire));
    let error = decoder.buffer.error.lock().unwrap().clone().unwrap();
    assert!(error.contains("410"), "{error}");
}

#[tokio::test]
async fn http_stream_handles_avseek_size_without_reconnecting() {
    use axum::{
        body::Body,
        http::{Request, Response, StatusCode},
        Router,
    };
    use std::io::{Read, Seek, SeekFrom};
    let payload: Vec<u8> = (0..128 * 1024).map(|i| (i % 251) as u8).collect();
    let payload = Arc::new(payload);
    let requests = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let seen = requests.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            Router::new().fallback(move |request: Request<Body>| {
                let payload = payload.clone();
                let seen = seen.clone();
                async move {
                    seen.fetch_add(1, Ordering::Relaxed);
                    let range = request.headers().get("range").unwrap().to_str().unwrap();
                    let start: usize = range
                        .strip_prefix("bytes=")
                        .unwrap()
                        .strip_suffix('-')
                        .unwrap()
                        .parse()
                        .unwrap();
                    let end = payload.len() - 1;
                    Response::builder()
                        .status(StatusCode::PARTIAL_CONTENT)
                        .header(
                            "content-range",
                            format!("bytes {start}-{end}/{}", payload.len()),
                        )
                        .header("content-length", end - start + 1)
                        .body(Body::from(payload[start..=end].to_vec()))
                        .unwrap()
                }
            }),
        )
        .await
        .unwrap();
    });

    let url = format!("http://{address}/track.bin");
    let count = tokio::task::spawn_blocking(move || {
        let mut source = http_stream::BufferedHttpAudioSource::open(
            &url,
            &[],
            tokio_util::sync::CancellationToken::new(),
            || true,
            HttpStreamContext::fallback(true),
            http_stream::StreamErrorSlot::default(),
        )
        .unwrap();
        let mut head = [0u8; 64];
        source.read_exact(&mut head).unwrap();
        let cur = source.stream_position().unwrap();
        // Simulate FFmpeg AVSEEK_SIZE: End(0) followed by Start(cur).
        let size = source.seek(SeekFrom::End(0)).unwrap();
        assert_eq!(size, 128 * 1024);
        assert_eq!(source.seek(SeekFrom::Start(cur)).unwrap(), cur);
        let mut next = [0u8; 64];
        source.read_exact(&mut next).unwrap();
        assert_eq!(next[0], (64 % 251) as u8);
        // Short backward seek stays inside back-buffer without reconnecting.
        source.seek(SeekFrom::Start(0)).unwrap();
        let mut replay = [0u8; 64];
        source.read_exact(&mut replay).unwrap();
        assert_eq!(replay, head);
        requests.load(Ordering::Relaxed)
    })
    .await
    .unwrap();
    assert_eq!(
        count, 1,
        "AVSEEK_SIZE and back-buffer seek must not reconnect"
    );
    server.abort();
}

#[test]
fn decode_error_is_eof_only_after_the_declared_samples_are_decoded() {
    let expected = 120_000 * 44_100 / 1000;
    assert!(!decoder::reached_declared_end(
        Some(120_000),
        0,
        44_100,
        expected - 1
    ));
    assert!(decoder::reached_declared_end(
        Some(120_000),
        0,
        44_100,
        expected
    ));
    assert!(decoder::reached_declared_end(
        Some(120_000),
        30_000,
        44_100,
        90_000 * 44_100 / 1000
    ));
    assert!(!decoder::reached_declared_end(None, 0, 44_100, u64::MAX));
    assert!(!decoder::reached_declared_end(
        Some(120_000),
        0,
        0,
        u64::MAX
    ));
}

#[test]
fn pending_decoder_activate_keeps_cancel_token_live_until_stopped() {
    let file = wave(48_000, 2, 4_800);
    let cancel = tokio_util::sync::CancellationToken::new();
    let pending = PendingDecoder::open(
        resolved(file),
        None,
        0,
        HttpStreamContext::fallback(true),
        cancel.clone(),
    )
    .unwrap();
    assert_eq!(
        pending.source_format,
        SourceAudioFormat {
            rate: 48_000,
            channels: 2,
        }
    );
    let decoder = pending.activate(48_000, 2, 0).unwrap();
    // Dropping `pending` inside `activate()` must NOT cancel the live decoder's token.
    assert!(!cancel.is_cancelled());
    assert!(!decoder.buffer.cancel.is_cancelled());
    let deadline = Instant::now() + Duration::from_secs(3);
    while !decoder.buffer.done.load(Ordering::Acquire) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(decoder.buffer.done.load(Ordering::Acquire));
    assert!(!decoder.buffer.failed.load(Ordering::Acquire));
    assert!(decoder.buffer.buffered_samples.load(Ordering::Acquire) > 0);
}

#[test]
fn output_bridge_switches_device_format_without_stopping_buffer_or_preload() {
    let current = voice(1, 48_000, 2, 2000, 0, 0.5, 48_000);
    let current_buffer = current.buffer.clone();
    let next = voice(2, 48_000, 2, 2000, 0, 0.25, 24_000);
    let next_buffer = next.buffer.clone();
    let mut mixer = Mixer::new(current, true, 1.0, false, 0);
    mixer.next = Some(next);
    let rt = mixer.rt.clone();

    let mut bridge = OutputBridge::start(mixer, 48_000, 2, 48_000, 2).unwrap();
    let pipe = bridge.pipe();

    // 1. Bypass path: 48 kHz stereo -> 48 kHz stereo
    let mut consumer = pipe.consumer(48_000, 2);
    let mut out_48k = vec![0.0_f32; 1024 * 2];
    let deadline = Instant::now() + Duration::from_secs(2);
    while out_48k.iter().all(|&s| s == 0.0) && Instant::now() < deadline {
        consumer.render_typed(&mut out_48k);
        if out_48k.iter().all(|&s| s == 0.0) {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    assert!(out_48k.iter().any(|&s| s.abs() > 0.1));
    assert!((out_48k.iter().copied().fold(0.0_f32, f32::max) - 0.5).abs() < 0.02);
    drop(consumer);

    // 2. Simulate system switching to a Bluetooth HFP device (16 kHz mono).
    pipe.set_format(16_000, 1);
    let mut consumer_16k = pipe.consumer(16_000, 1);
    let mut out_16k = vec![0.0_f32; 512];
    let deadline = Instant::now() + Duration::from_secs(2);
    while out_16k.iter().all(|&s| s == 0.0) && Instant::now() < deadline {
        consumer_16k.render_typed(&mut out_16k);
        if out_16k.iter().all(|&s| s == 0.0) {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    assert!(out_16k.iter().any(|&s| s.abs() > 0.1));
    assert!(!current_buffer.stop.load(Ordering::Acquire));
    assert!(!next_buffer.stop.load(Ordering::Acquire));
    assert_eq!(rt.next_id.load(Ordering::Acquire), 2);
    drop(consumer_16k);

    // 3. Switch again to Bluetooth A2DP (44.1 kHz stereo).
    pipe.set_format(44_100, 2);
    let mut consumer_44k = pipe.consumer(44_100, 2);
    let mut out_44k = vec![0.0_f32; 1024 * 2];
    let deadline = Instant::now() + Duration::from_secs(2);
    while out_44k.iter().all(|&s| s == 0.0) && Instant::now() < deadline {
        consumer_44k.render_typed(&mut out_44k);
        if out_44k.iter().all(|&s| s == 0.0) {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    assert!(out_44k.iter().any(|&s| s.abs() > 0.1));
    assert!(!current_buffer.stop.load(Ordering::Acquire));
    assert!(!next_buffer.stop.load(Ordering::Acquire));

    drop(consumer_44k);
    bridge.shutdown();
}

#[test]
fn output_bridge_notify_seek_flushes_stale_ring_chunks() {
    let current = voice(1, 48_000, 2, 2000, 0, 0.4, 48_000);
    let buffer = current.buffer.clone();
    let mixer = Mixer::new(current, true, 1.0, false, 0);
    let rt = mixer.rt.clone();

    let mut bridge = OutputBridge::start(mixer, 48_000, 2, 48_000, 2).unwrap();
    let pipe = bridge.pipe();
    let mut consumer = pipe.consumer(48_000, 2);

    // Wait for the output ring to fill with the initial 0.4 sample values.
    let deadline = Instant::now() + Duration::from_secs(2);
    while rt.output_ring_ms.load(Ordering::Acquire) == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(rt.output_ring_ms.load(Ordering::Acquire) > 0);

    // Seek to a new epoch carrying a distinct sample value (-0.6).
    let epoch = buffer.request_seek(500);
    buffer.drain_stale(epoch);
    let _ = rt.push_command(RtCommand::NotifySeek { target_ms: 500 });
    pipe.notify_seek();
    assert_eq!(rt.output_ring_ms.load(Ordering::Acquire), 0);

    let mut chunk = buffer.take_chunk().unwrap();
    chunk.epoch = epoch;
    chunk.base_ms = 500;
    chunk
        .samples
        .extend(std::iter::repeat_n(-0.6_f32, 1024 * 2));
    buffer.add_buffered(chunk.samples.len() as u64);
    buffer.samples.push(chunk).unwrap();
    buffer.applied_epoch.store(epoch, Ordering::Release);

    let mut out = vec![0.0_f32; 512 * 2];
    let deadline = Instant::now() + Duration::from_secs(2);
    while out.iter().all(|&s| s == 0.0) && Instant::now() < deadline {
        consumer.render_typed(&mut out);
        if out.iter().all(|&s| s == 0.0) {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    let first_nonzero = out.iter().copied().find(|&s| s != 0.0).unwrap();
    assert!(
        (first_nonzero - (-0.6)).abs() < 0.02,
        "expected flushed post-seek sample -0.6, got {first_nonzero}"
    );

    drop(consumer);
    bridge.shutdown();
}
