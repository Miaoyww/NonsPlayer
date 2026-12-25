#[test]
fn account_index_uses_current_namespace_without_reading_old_records() {
    use crate::music::accounts::AccountRecordStore;
    let store = super::Store::initialize(rusqlite::Connection::open_in_memory().unwrap()).unwrap();
    store.set_setting("musicAccountsV1", "obsolete").unwrap();
    assert!(store.load().unwrap().is_none());
    let current = r#"{"records":[],"selected":[],"pendingDeletions":[]}"#;
    store.save(current).unwrap();
    assert_eq!(store.load().unwrap().as_deref(), Some(current));
    assert_eq!(
        store.setting("musicAccountsV1").unwrap().as_deref(),
        Some("obsolete")
    );
}
use super::*;

#[test]
fn legacy_playlist_members_survive_the_playlist_schema_upgrade() {
    use crate::model::{Track, TrackSource};
    let connection = Connection::open_in_memory().unwrap();
    let track = Track {
        key: "local:a".into(),
        title: "A".into(),
        aliases: vec![],
        artist: "".into(),
        artists: vec![],
        album: "".into(),
        duration_ms: 1000,
        cover: "".into(),
        source: TrackSource::Local {
            path: "a.mp3".into(),
            netease_id: None,
            cue: None,
        },
    };
    let value = serde_json::to_string(&track).unwrap();
    connection
        .execute_batch(
            "CREATE TABLE tracks (key TEXT PRIMARY KEY, source TEXT NOT NULL, title TEXT NOT NULL, artist TEXT NOT NULL, value TEXT NOT NULL);
             CREATE TABLE local_playlist_tracks (playlist_id INTEGER NOT NULL, key TEXT NOT NULL, position INTEGER NOT NULL, PRIMARY KEY(playlist_id,key));",
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO tracks(key,source,title,artist,value) VALUES(?1,'local','A','',?2)",
            params![track.key, value],
        )
        .unwrap();
    connection
        .execute_batch(
            "INSERT INTO local_playlist_tracks(playlist_id,key,position) VALUES(1,'local:a',0);
             INSERT INTO local_playlist_tracks(playlist_id,key,position) VALUES(1,'local:removed',1);",
        )
        .unwrap();
    let store = Store::initialize(connection).unwrap();
    let db = store.0.lock().unwrap();
    let rows = db
        .prepare("SELECT key,value,manual,remote,excluded FROM local_playlist_tracks ORDER BY key")
        .unwrap()
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, bool>(2)?,
                row.get::<_, bool>(3)?,
                row.get::<_, bool>(4)?,
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(
        rows,
        vec![("local:a".to_string(), value, true, false, false)]
    );
}

#[test]
fn download_links_replace_the_previous_file_and_survive_as_store_data() {
    let store = Store::initialize(Connection::open_in_memory().unwrap()).unwrap();
    assert!(store.download_local("netease/track/1").unwrap().is_none());
    store
        .link_download("netease/track/1", r"C:\music\first.flac", Some("lossless"))
        .unwrap();
    let first = store.download_local("netease/track/1").unwrap().unwrap();
    assert_eq!(first.path, r"C:\music\first.flac");
    assert_eq!(first.quality.as_deref(), Some("lossless"));
    store
        .link_download("netease/track/1", r"C:\music\second.mp3", Some("higher"))
        .unwrap();
    let second = store.download_local("netease/track/1").unwrap().unwrap();
    assert_eq!(second.path, r"C:\music\second.mp3");
    assert_eq!(second.quality.as_deref(), Some("higher"));
}

#[test]
fn absence_expiry_and_permanent_results_are_distinct() {
    let store = Store::initialize(Connection::open_in_memory().unwrap()).unwrap();
    let scope = LyricCacheScope::Persistent;
    assert!(store.cached_lyrics(scope, "amll:1").unwrap().is_none());
    store
        .cache_lyrics(
            scope,
            "amll:1",
            None,
            Some(now_seconds() + 86400),
            1024 * 1024,
        )
        .unwrap();
    let miss = store.cached_lyrics(scope, "amll:1").unwrap().unwrap();
    assert!(miss.fresh && miss.value.is_none());
    let lyrics = Lyrics {
        match_score: None,
        source: "amll".into(),
        format: "ttml".into(),
        content: "example".into(),
        translation: None,
        romanization: None,
    };
    store
        .cache_lyrics(
            scope,
            "amll:2",
            Some(&lyrics),
            Some(now_seconds() - 1),
            1024 * 1024,
        )
        .unwrap();
    let stale = store.cached_lyrics(scope, "amll:2").unwrap().unwrap();
    assert!(!stale.fresh && stale.value.is_some());
    store
        .cache_lyrics(scope, "amll:3", Some(&lyrics), None, 1024 * 1024)
        .unwrap();
    let permanent = store.cached_lyrics(scope, "amll:3").unwrap().unwrap();
    assert!(permanent.fresh && permanent.value.is_some());
    let session = LyricCacheScope::Session;
    store
        .cache_lyrics(session, "amll:4", Some(&lyrics), None, 1024 * 1024)
        .unwrap();
    assert!(store.cached_lyrics(session, "amll:4").unwrap().is_some());
}
#[test]
fn listening_statistics_accumulate_seconds_days_and_plays() {
    use crate::model::TrackSource;
    let store = Store::initialize(Connection::open_in_memory().unwrap()).unwrap();
    let track = Track {
        key: "local:a".into(),
        title: "A".into(),
        aliases: vec![],
        artist: "".into(),
        artists: vec![],
        album: "".into(),
        duration_ms: 1000,
        cover: "".into(),
        source: TrackSource::Local {
            path: "a.mp3".into(),
            netease_id: None,
            cue: None,
        },
    };
    let at = 1_700_000_000;
    assert!(store.record_playback("first", &track, at).unwrap());
    assert!(!store.record_playback("first", &track, at).unwrap());
    store.add_listening_seconds(at, 90).unwrap();
    store.add_listening_seconds(at, 30).unwrap();
    let statistics = store.listening_statistics().unwrap();
    assert_eq!(statistics.seconds, 120);
    assert_eq!(statistics.days, 1);
    assert_eq!(statistics.plays, 1);
}

#[test]
fn large_lyrics_are_rejected_before_writing() {
    let store = Store::initialize(Connection::open_in_memory().unwrap()).unwrap();
    let lyrics = Lyrics {
        match_score: None,
        source: "amll".into(),
        format: "ttml".into(),
        content: "a".repeat(MAX_LYRIC_BYTES),
        translation: None,
        romanization: None,
    };
    assert!(store
        .cache_lyrics(
            LyricCacheScope::Persistent,
            "amll:1",
            Some(&lyrics),
            None,
            1024 * 1024
        )
        .is_err());
    assert!(store
        .cached_lyrics(LyricCacheScope::Persistent, "amll:1")
        .unwrap()
        .is_none());
}
