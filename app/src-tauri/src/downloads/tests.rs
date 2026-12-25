use super::*;

fn track(id: &str, artist: &str, title: &str) -> Track {
    serde_json::from_value(serde_json::json!({
        "key": format!("netease/track/{id}"),
        "title": title,
        "artist": artist,
        "album": "",
        "durationMs": 1000,
        "cover": {
            "original": "",
            "small": "",
            "normal": "",
            "large": "",
            "exlarge": ""
        },
        "source": {
            "kind": "online",
            "track": {
                "reference": {"source": "netease", "kind": "track", "id": id},
                "title": title,
                "aliases": [],
                "artist": artist,
                "artists": [],
                "album": "",
                "albumReference": null,
                "durationMs": 1000,
                "cover": {
                    "original": "",
                    "small": "",
                    "normal": "",
                    "large": "",
                    "exlarge": ""
                },
                "associations": []
            }
        }
    }))
    .unwrap()
}

fn task(id: u64, key: &str, state: DownloadState) -> DownloadTask {
    DownloadTask {
        id,
        track: track(&id.to_string(), "Artist", key),
        state,
        quality: DEFAULT_QUALITY.into(),
        filename_format: DEFAULT_FILENAME_FORMAT.into(),
        actual_quality: None,
        bytes: 0,
        total: None,
        path: None,
        error: None,
        warning: None,
        completed_at: None,
    }
}

#[test]
fn finished_history_is_pruned_before_active_tasks() {
    let mut tasks = vec![
        task(1, "old-done", DownloadState::Completed),
        task(2, "waiting", DownloadState::Waiting),
        task(3, "old-failed", DownloadState::Failed),
        task(4, "running", DownloadState::Running),
        task(5, "new-done", DownloadState::Completed),
    ];

    prune_finished(&mut tasks, 1);

    assert_eq!(
        tasks
            .iter()
            .map(|task| task.track.title.as_str())
            .collect::<Vec<_>>(),
        ["waiting", "running", "new-done"]
    );
}

#[test]
fn enqueue_results_use_camel_case_skip_reasons() {
    let value = serde_json::to_value(DownloadEnqueueResult {
        track_key: "netease:1".into(),
        task: None,
        reason: Some(DownloadSkipReason::AlreadyQueued),
        error: None,
    })
    .unwrap();

    assert_eq!(value["trackKey"], "netease:1");
    assert_eq!(value["reason"], "alreadyQueued");
}

#[test]
fn download_urls_allow_credentials_ports_and_private_hosts() {
    for input in [
        "https://user:secret@example.com/a",
        "http://example.com:8080/a",
        "https://127.0.0.1/a",
        "http://localhost/a",
    ] {
        assert!(download_url(input).is_ok(), "{input}");
    }
    assert!(download_url("file:///tmp/a").is_err());
}

#[test]
fn download_names_follow_the_selected_format_and_separate_artists_with_commas() {
    let value = track("12", "Singer / Other", "Title:*?");
    assert_eq!(
        filename(&value, DEFAULT_FILENAME_FORMAT),
        "Title___ - Singer, Other"
    );
    assert_eq!(filename(&value, "title"), "Title___");
    assert_eq!(filename(&value, "artist-title"), "Singer, Other - Title___");
    assert_eq!(sanitize("CON"), "_CON");
    assert_eq!(sanitize("LPT1"), "_LPT1");
}

#[test]
fn download_paths_resolve_relative_files() {
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("song.flac");
    std::fs::write(&file, b"fLaC").unwrap();
    assert_eq!(
        download_path(directory.path(), Some("song.flac")).unwrap(),
        file
    );
    assert_eq!(
        download_path(directory.path(), Some(file.to_str().unwrap())).unwrap(),
        file
    );
    assert!(download_path(directory.path(), None).is_err());
}

#[test]
fn saved_absolute_directory_takes_precedence() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(&root.path().join("settings.sqlite3")).unwrap();
    let default = root.path().join("default");
    let configured = root.path().join("custom");
    store
        .set_setting(DIRECTORY_KEY, configured.to_str().unwrap())
        .unwrap();

    let directory = configured_directory(&store, &default).unwrap();

    assert_eq!(directory, configured.canonicalize().unwrap());
    assert!(configured.is_dir());
    assert!(!default.exists());
}

#[test]
fn invalid_saved_directory_falls_back_to_default() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(&root.path().join("settings.sqlite3")).unwrap();
    let default = root.path().join("default");
    let file = root.path().join("not-a-directory");
    std::fs::write(&file, b"x").unwrap();
    store
        .set_setting(DIRECTORY_KEY, file.to_str().unwrap())
        .unwrap();

    let directory = configured_directory(&store, &default).unwrap();

    assert_eq!(directory, default.canonicalize().unwrap());
    assert!(default.is_dir());
}

#[tokio::test]
async fn cross_device_copy_publishes_bytes_and_removes_source() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("download.part");
    let target = directory.path().join("song.flac");
    std::fs::write(&source, b"fLaC").unwrap();

    copy_across_devices(&source, &target).await.unwrap();

    assert_eq!(std::fs::read(target).unwrap(), b"fLaC");
    assert!(!source.exists());
}

#[tokio::test]
async fn cross_device_copy_does_not_replace_existing_target() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("download.part");
    let target = directory.path().join("song.flac");
    std::fs::write(&source, b"new").unwrap();
    std::fs::write(&target, b"old").unwrap();

    assert!(copy_across_devices(&source, &target).await.is_err());

    assert_eq!(std::fs::read(target).unwrap(), b"old");
    assert_eq!(std::fs::read(source).unwrap(), b"new");
}

#[tokio::test]
async fn audio_headers_reject_non_audio_and_detect_containers() {
    let directory = tempfile::tempdir().unwrap();
    let flac = directory.path().join("song.part");
    tokio::fs::write(&flac, b"fLaC\0\0\0\0").await.unwrap();
    assert_eq!(audio_format(&flac).await.unwrap(), "flac");
    let html = directory.path().join("bad.part");
    tokio::fs::write(&html, b"<html>login</html>")
        .await
        .unwrap();
    assert!(audio_format(&html).await.is_err());
}
