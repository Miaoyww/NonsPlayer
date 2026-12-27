use super::*;
use std::collections::BTreeMap;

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
    assert_eq!(store.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
    let db = store.write_conn().lock().unwrap();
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

#[test]
fn wal_read_pool_serves_reads_while_write_lock_is_held() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wal-pool.sqlite3");
    let store = std::sync::Arc::new(Store::open(&path).unwrap());
    store.set_setting("theme", "dark").unwrap();

    // Hold the write lock explicitly; reads must still succeed through the WAL ReadPool.
    let _write_guard = store.write_conn().lock().unwrap();
    let handles: Vec<_> = (0..6)
        .map(|_| {
            let store = store.clone();
            std::thread::spawn(move || store.setting("theme").unwrap())
        })
        .collect();
    for handle in handles {
        assert_eq!(handle.join().unwrap().as_deref(), Some("dark"));
    }
}

#[test]
fn unversioned_db_migrates_mv_links_and_rejects_future_schema_versions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy-mv.sqlite3");
    {
        let connection = Connection::open(&path).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 INSERT INTO settings(key,value) VALUES('quality','lossless');
                 CREATE TABLE mv_links (track_key TEXT PRIMARY KEY, source TEXT NOT NULL, mv_id TEXT NOT NULL, title TEXT NOT NULL, offset_ms INTEGER NOT NULL DEFAULT 0, updated_at INTEGER NOT NULL);
                 CREATE TABLE local_mv_links (track_key TEXT PRIMARY KEY, path TEXT NOT NULL, offset_ms INTEGER NOT NULL DEFAULT 0, updated_at INTEGER NOT NULL);
                 INSERT INTO mv_links(track_key,source,mv_id,title,offset_ms,updated_at) VALUES('t:adapter','bilibili','BV123','Adapter MV',250,100);
                 INSERT INTO mv_links(track_key,source,mv_id,title,offset_ms,updated_at) VALUES('t:both','bilibili','BV999','Priority MV',100,100);
                 INSERT INTO local_mv_links(track_key,path,offset_ms,updated_at) VALUES('t:both','C:/ignored.mp4',-50,90);
                 INSERT INTO local_mv_links(track_key,path,offset_ms,updated_at) VALUES('t:local','C:/local.mp4',-120,200);",
            )
            .unwrap();
    }

    let store = Store::open(&path).unwrap();
    assert_eq!(store.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
    assert_eq!(
        store.setting("quality").unwrap().as_deref(),
        Some("lossless")
    );
    assert_eq!(
        store.track_mv_link("t:adapter").unwrap(),
        Some(TrackMvLink::Adapter {
            source: "bilibili".into(),
            mv_id: "BV123".into(),
            title: "Adapter MV".into(),
            offset_ms: 250,
        })
    );
    assert_eq!(
        store.track_mv_link("t:both").unwrap(),
        Some(TrackMvLink::Adapter {
            source: "bilibili".into(),
            mv_id: "BV999".into(),
            title: "Priority MV".into(),
            offset_ms: 100,
        })
    );
    assert_eq!(
        store.track_mv_link("t:local").unwrap(),
        Some(TrackMvLink::Local {
            path: "C:/local.mp4".into(),
            offset_ms: -120,
        })
    );
    drop(store);

    // Re-opening at CURRENT_SCHEMA_VERSION preserves data cleanly.
    let reopened = Store::open(&path).unwrap();
    assert_eq!(reopened.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
    assert!(reopened.track_mv_link("t:local").unwrap().is_some());
    drop(reopened);

    // A future schema version must fail closed instead of silently mutating.
    {
        let connection = Connection::open(&path).unwrap();
        connection
            .pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION + 1)
            .unwrap();
    }
    assert!(Store::open(&path).is_err());
}

#[test]
fn settings_batch_patch_and_non_clobbering_legacy_import_work() {
    let store = Store::initialize(Connection::open_in_memory().unwrap()).unwrap();
    store.set_setting("theme", "dark").unwrap();

    let legacy = BTreeMap::from([
        ("theme".into(), "light".into()),
        ("density".into(), "compact".into()),
    ]);
    assert_eq!(store.settings_import_legacy(&legacy).unwrap(), 1);
    let snapshot = store.settings_snapshot().unwrap();
    assert_eq!(snapshot.get("theme").map(String::as_str), Some("dark"));
    assert_eq!(snapshot.get("density").map(String::as_str), Some("compact"));

    let patch = BTreeMap::from([
        ("theme".into(), Some("system".into())),
        ("density".into(), None),
    ]);
    store.settings_patch(&patch).unwrap();
    let updated = store.settings_snapshot().unwrap();
    assert_eq!(updated.get("theme").map(String::as_str), Some("system"));
    assert!(!updated.contains_key("density"));
}

#[test]
fn frontend_settings_snapshot_and_initial_script_filter_scopes_and_escape_js() {
    let store = Store::initialize(Connection::open_in_memory().unwrap()).unwrap();
    store
        .set_setting("nons-welcome-completed-v1", "true")
        .unwrap();
    store.set_setting("nons-theme", "dark").unwrap();
    store
        .set_setting("nons-font-settings", "{\"app\":\"Inter</script>\u{2028}\"}")
        .unwrap();
    store
        .set_setting("nons-search-history", "[\"secret\"]")
        .unwrap();
    store
        .set_setting("musicAccountsV2", "{\"token\":\"private\"}")
        .unwrap();
    store.set_setting("player", "{\"queue\":[]}").unwrap();

    let frontend = store.frontend_settings_snapshot().unwrap();
    assert_eq!(
        frontend
            .get("nons-welcome-completed-v1")
            .map(String::as_str),
        Some("true")
    );
    assert_eq!(frontend.get("nons-theme").map(String::as_str), Some("dark"));
    assert!(!frontend.contains_key("musicAccountsV2"));
    assert!(!frontend.contains_key("player"));

    let app_script = initial_settings_script(&store, SettingsInjectionScope::App, true);
    assert!(app_script.contains("window.__NONS_PERFORMANCE__ = true;"));
    assert!(app_script.contains("window.__NONS_INITIAL_SETTINGS__ = "));
    assert!(app_script.contains("nons-welcome-completed-v1"));
    assert!(app_script.contains("nons-search-history"));
    assert!(!app_script.contains("musicAccountsV2"));
    assert!(!app_script.contains("</script>"));
    assert!(!app_script.contains('\u{2028}'));
    assert!(app_script.contains("\\u2028"));

    let plugin_script =
        initial_settings_script(&store, SettingsInjectionScope::PluginWindow, false);
    assert!(!plugin_script.contains("__NONS_PERFORMANCE__"));
    assert!(plugin_script.contains("nons-theme"));
    assert!(plugin_script.contains("nons-font-settings"));
    assert!(!plugin_script.contains("nons-search-history"));
    assert!(!plugin_script.contains("nons-welcome-completed-v1"));
    assert!(!plugin_script.contains("musicAccountsV2"));
}

#[test]
fn favorite_tracks_and_sync_state_crud_round_trip() {
    let store = Store::initialize(Connection::open_in_memory().unwrap()).unwrap();
    assert!(store.favorite_track_ids("netease").unwrap().is_empty());
    assert!(store.favorite_sync_state("netease").unwrap().is_none());

    store
        .replace_favorites(
            "netease",
            &["100".into(), "200".into(), "300".into()],
            1_700_000_000,
            true,
        )
        .unwrap();
    assert_eq!(
        store.favorite_track_ids("netease").unwrap(),
        vec!["100", "200", "300"]
    );
    assert!(store.is_favorite_track("netease", "200").unwrap());
    assert_eq!(
        store.favorite_sync_state("netease").unwrap(),
        Some(FavoriteSyncState {
            source: "netease".into(),
            synced_at: 1_700_000_000,
            complete: true,
        })
    );

    store.set_favorite("netease", "200", false, 0).unwrap();
    store
        .set_favorite("netease", "400", true, 1_700_000_100)
        .unwrap();
    assert!(!store.is_favorite_track("netease", "200").unwrap());
    assert!(store.is_favorite_track("netease", "400").unwrap());

    store.clear_favorites("netease").unwrap();
    assert!(store.favorite_track_ids("netease").unwrap().is_empty());
    assert!(store.favorite_sync_state("netease").unwrap().is_none());
}

#[test]
fn legacy_v2_database_without_favorites_or_track_mv_links_upgrades_to_v3() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy-v2.sqlite3");
    {
        let connection = Connection::open(&path).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 CREATE TABLE mv_links (
                     track_key TEXT PRIMARY KEY,
                     source TEXT NOT NULL,
                     mv_id TEXT NOT NULL,
                     title TEXT NOT NULL,
                     offset_ms INTEGER NOT NULL DEFAULT 0,
                     updated_at INTEGER NOT NULL
                 );
                 CREATE TABLE local_mv_links (
                     track_key TEXT PRIMARY KEY,
                     path TEXT NOT NULL,
                     offset_ms INTEGER NOT NULL DEFAULT 0,
                     updated_at INTEGER NOT NULL
                 );
                 INSERT INTO mv_links VALUES ('t:adapter', 'bilibili', 'BV777', 'Legacy MV', 50, 10);
                 INSERT INTO local_mv_links VALUES ('t:local', 'C:/legacy.mp4', -30, 20);
                 PRAGMA user_version = 2;",
            )
            .unwrap();
    }

    let store = Store::open(&path).unwrap();
    assert_eq!(store.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
    let snapshot = store.favorites_snapshot("netease").unwrap();
    assert!(snapshot.track_ids.is_empty());
    assert!(snapshot.state.is_none());
    store
        .replace_favorites("netease", &["1".into(), "2".into()], 1_700_000_000, true)
        .unwrap();
    assert_eq!(
        store.favorites_snapshot("netease").unwrap().track_ids,
        vec!["1", "2"]
    );
    assert_eq!(
        store.track_mv_link("t:adapter").unwrap(),
        Some(TrackMvLink::Adapter {
            source: "bilibili".into(),
            mv_id: "BV777".into(),
            title: "Legacy MV".into(),
            offset_ms: 50,
        })
    );
    assert_eq!(
        store.track_mv_link("t:local").unwrap(),
        Some(TrackMvLink::Local {
            path: "C:/legacy.mp4".into(),
            offset_ms: -30,
        })
    );
}
