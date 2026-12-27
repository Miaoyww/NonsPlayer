use super::entities::{entity_detail, entity_page, entity_tracks};
use super::playlists::{
    add_playlist_track, create_playlist, delete_playlist, remove_playlist_track, rename_playlist,
    reorder_playlist,
};
use super::*;
fn track(key: &str, artist: &str, cover: &str) -> Track {
    Track {
        key: key.into(),
        title: key.into(),
        aliases: vec![],
        artist: artist.into(),
        artists: vec![],
        album: "同名专辑".into(),
        duration_ms: 1000,
        cover: cover.into(),
        source: TrackSource::Local {
            path: key.into(),
            netease_id: None,
            cue: None,
        },
    }
}
#[test]
fn first_artist_cover_survives_reimport_reindex_and_restart() {
    let dir = crate::test_support::TestDir::new();
    let path = dir.0.join("library.sqlite");
    let store = Store::open(&path).unwrap();
    store
        .save_tracks(&[
            track("local:first", "A / B", "first.jpg"),
            track("local:second", "A", "second.jpg"),
        ])
        .unwrap();
    store
        .save_tracks(&[track("local:first", "A / B", "changed.jpg")])
        .unwrap();
    drop(store);
    let store = Store::open(&path).unwrap();
    let artist = entity_detail(&store, "artist".into(), "A".into()).unwrap();
    assert_eq!(artist.cover, "first.jpg");
    assert_eq!(artist.track_count, 2);
    store
        .configure_local_preferences(&LocalPreferences {
            artist_separators: vec![],
        })
        .unwrap();
    assert_eq!(
        entity_detail(&store, "artist".into(), "A".into())
            .unwrap()
            .track_count,
        1
    );
    assert_eq!(
        entity_detail(&store, "artist".into(), "A / B".into())
            .unwrap()
            .track_count,
        1
    );
}
#[test]
fn album_title_merges_artists_and_track_links_resolve_the_album() {
    let dir = crate::test_support::TestDir::new();
    let store = Store::open(&dir.0.join("library.sqlite")).unwrap();
    for (key, artist, album_artist, number) in [
        ("local:b", "Guest", "Band", 2),
        ("local:a", "Singer", "Band", 1),
        ("local:c", "Singer", "Other", 1),
    ] {
        store
            .save_local_information(
                key,
                &LocalInformation {
                    album_artist: Some(album_artist.into()),
                    track_number: Some(number),
                    ..Default::default()
                },
            )
            .unwrap();
        store.save_tracks(&[track(key, artist, "cover")]).unwrap();
    }
    store.refresh_local_albums().unwrap();
    let albums = entity_page(&store, "album".into(), "同名".into(), 0).unwrap();
    assert_eq!(albums.items.len(), 1);
    assert_eq!(albums.items[0].id, "同名专辑");
    assert_eq!(albums.items[0].subtitle, "Band / Other");
    let songs = entity_tracks(&store, "album".into(), "local:b".into(), "".into(), 0).unwrap();
    assert_eq!(
        songs
            .items
            .iter()
            .map(|t| t.key.as_str())
            .collect::<Vec<_>>(),
        vec!["local:a", "local:c", "local:b"]
    );
}
#[test]
fn album_titles_remain_raw_and_missing_album_artists_fall_back_to_singers() {
    let dir = crate::test_support::TestDir::new();
    let store = Store::open(&dir.0.join("library.sqlite")).unwrap();
    let mut tracks = vec![track("local:z", "B / A", ""), track("local:a", "A / C", "")];
    for (index, album) in [" Album", "Album", "album", "Album ", "local:literal"]
        .into_iter()
        .enumerate()
    {
        let mut song = track(&format!("local:{index}"), "Singer", "");
        song.album = album.into();
        tracks.push(song);
    }
    store.save_tracks(&tracks).unwrap();
    store.refresh_local_albums().unwrap();
    let album = entity_detail(&store, "album".into(), "同名专辑".into()).unwrap();
    assert_eq!(album.track_count, 2);
    assert_eq!(album.subtitle, "A / C / B");
    assert_eq!(
        entity_page(&store, "album".into(), "".into(), 0)
            .unwrap()
            .items
            .len(),
        6
    );
    assert_eq!(
        entity_detail(&store, "album".into(), "local:literal".into())
            .unwrap()
            .id,
        "local:literal"
    );
}

#[test]
fn index_version_rebuild_removes_compound_ids_and_preserves_music_history_and_playlists() {
    let dir = crate::test_support::TestDir::new();
    let path = dir.0.join("library.sqlite");
    let store = Store::open(&path).unwrap();
    let song = track("local:a", "A", "");
    store.save_tracks(std::slice::from_ref(&song)).unwrap();
    store.record_playback("instance", &song, 10).unwrap();
    let playlist = create_playlist(&store, "保留歌单".into()).unwrap();
    add_playlist_track(&store, playlist.clone(), song.key.clone()).unwrap();
    {
        let db = store.write_conn().lock().unwrap();
        db.execute(
            "UPDATE settings SET value='1' WHERE key='localIndexVersion'",
            [],
        )
        .unwrap();
        db.execute("INSERT INTO local_entities(kind,id,name,cover,subtitle) VALUES('album','[旧专辑,旧艺术家]','旧专辑','','')", []).unwrap();
        db.execute(
            "INSERT INTO local_members(key,kind,id) VALUES('local:a','album','[旧专辑,旧艺术家]')",
            [],
        )
        .unwrap();
    }
    drop(store);
    let store = Store::open(&path).unwrap();
    assert_eq!(
        entity_page(&store, "album".into(), "".into(), 0)
            .unwrap()
            .items
            .len(),
        1
    );
    assert_eq!(
        entity_detail(&store, "album".into(), "同名专辑".into())
            .unwrap()
            .track_count,
        1
    );
    assert!(store.track("local:a").is_ok());
    assert_eq!(store.playback_count().unwrap(), 1);
    assert_eq!(
        entity_tracks(&store, "playlist".into(), playlist, "".into(), 0)
            .unwrap()
            .items[0]
            .key,
        "local:a"
    );
    let db = store.write_conn().lock().unwrap();
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM local_members WHERE id='[旧专辑,旧艺术家]'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}

#[test]
fn index_version_rebuild_discards_legacy_cover_tracks_instead_of_failing_startup() {
    let dir = crate::test_support::TestDir::new();
    let path = dir.0.join("library.sqlite");
    let store = Store::open(&path).unwrap();
    store.save_tracks(&[track("local:valid", "A", "")]).unwrap();
    {
        let db = store.write_conn().lock().unwrap();
        let legacy = serde_json::json!({
            "key": "local:legacy",
            "title": "旧格式歌曲",
            "aliases": [],
            "artist": "A",
            "artists": [],
            "album": "旧专辑",
            "durationMs": 1000,
            "cover": "old-cover.jpg",
            "source": {
                "kind": "local",
                "path": "C:/music/legacy.mp3",
                "neteaseId": null
            }
        });
        db.execute(
            "INSERT INTO tracks(key,source,title,artist,value) VALUES(?1,'local',?2,?3,?4)",
            rusqlite::params!["local:legacy", "旧格式歌曲", "A", legacy.to_string()],
        )
        .unwrap();
        db.execute(
            "UPDATE settings SET value='1' WHERE key='localIndexVersion'",
            [],
        )
        .unwrap();
    }
    drop(store);

    crate::infrastructure::diagnostics::test_log::start();
    let store = Store::open(&path).unwrap();
    let records = crate::infrastructure::diagnostics::test_log::take();
    let record = records
        .iter()
        .find(|record| record.contains("local.index.drop_invalid_track"))
        .expect("discarding an invalid track must preserve its decoding failure");
    assert!(record.contains("本地曲目索引解码失败 key=local:legacy"));
    assert!(record.contains("CoverImage"));
    assert!(record.contains("backtrace="));
    assert!(record.contains("local_library"));
    assert!(!record.contains("disabled backtrace"));
    assert!(store.track("local:valid").is_ok());
    assert!(store.track("local:legacy").is_err());
    let db = store.write_conn().lock().unwrap();
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM tracks WHERE key='local:legacy'",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    assert_eq!(
        db.query_row(
            "SELECT value FROM settings WHERE key='localIndexVersion'",
            [],
            |row| row.get::<_, String>(0)
        )
        .unwrap(),
        "2"
    );
}

#[test]
fn invalid_saved_local_preferences_fall_back_to_defaults() {
    let dir = crate::test_support::TestDir::new();
    let store = Store::open(&dir.0.join("library.sqlite")).unwrap();
    store.set_setting("localPreferences", "{invalid").unwrap();
    let db = store.write_conn().lock().unwrap();
    assert_eq!(
        options_from_db(&db).unwrap().artist_separators,
        LocalPreferences::default().artist_separators
    );
}

#[test]
fn invalid_embedded_cover_state_is_discarded_during_album_refresh() {
    let dir = crate::test_support::TestDir::new();
    let store = Store::open(&dir.0.join("library.sqlite")).unwrap();
    let cover = dir.0.join("covers").join("missing.png");
    let song = track("local:broken-cover-state", "A", &cover.to_string_lossy());
    store.save_tracks(&[song]).unwrap();
    store
        .write_conn()
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO local_cover_state(key,signature,embedded) VALUES(?1,'','{invalid')",
            ["local:broken-cover-state"],
        )
        .unwrap();
    store.refresh_local_albums().unwrap();
    assert_eq!(
        store
            .write_conn()
            .lock()
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM local_cover_state WHERE key=?1",
                ["local:broken-cover-state"],
                |row| row.get::<_, i64>(0),
            )
            .unwrap(),
        0
    );
}

#[test]
fn album_cover_uses_stable_member_order_after_reimport() {
    let dir = crate::test_support::TestDir::new();
    let covers = dir.0.join("covers");
    std::fs::create_dir_all(&covers).unwrap();
    let store = Store::open(&dir.0.join("library.sqlite")).unwrap();
    let mut tracks = Vec::new();
    for (key, number, red) in [("local:b", 2, 20), ("local:a", 1, 10)] {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(1, 1, image::Rgb([red, 0, 0])))
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        let cover = super::super::cover_art::asset(bytes.get_ref(), &covers).unwrap();
        let song = track(key, "A", &cover);
        store
            .save_local_information(
                key,
                &LocalInformation {
                    track_number: Some(number),
                    ..Default::default()
                },
            )
            .unwrap();
        store
            .write_conn()
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO local_cover_state(key,signature,embedded) VALUES(?1,'',?2)",
                params![key, serde_json::to_string(&vec![cover]).unwrap()],
            )
            .unwrap();
        tracks.push(song);
    }
    store.save_tracks(&tracks).unwrap();
    store.refresh_local_albums().unwrap();
    let expected = tracks[1].cover.to_string();
    assert_eq!(
        entity_detail(&store, "album".into(), "同名专辑".into())
            .unwrap()
            .cover,
        expected
    );
    tracks.reverse();
    store.save_tracks(&tracks).unwrap();
    store.refresh_local_albums().unwrap();
    assert_eq!(
        entity_detail(&store, "album".into(), "同名专辑".into())
            .unwrap()
            .cover,
        expected
    );
}

#[test]
fn album_members_keep_disc_track_title_key_order() {
    let dir = crate::test_support::TestDir::new();
    let store = Store::open(&dir.0.join("library.sqlite")).unwrap();
    for (key, disc, number, title) in [
        ("local:d", 2, 1, "A"),
        ("local:c", 1, 2, "A"),
        ("local:b", 1, 1, "B"),
        ("local:a", 1, 1, "A"),
    ] {
        store
            .save_local_information(
                key,
                &LocalInformation {
                    disc_number: Some(disc),
                    track_number: Some(number),
                    ..Default::default()
                },
            )
            .unwrap();
        let mut song = track(key, "A", "");
        song.title = title.into();
        store.save_tracks(&[song]).unwrap();
    }
    store.refresh_local_albums().unwrap();
    let page = entity_tracks(&store, "album".into(), "同名专辑".into(), "".into(), 0).unwrap();
    assert_eq!(
        page.items
            .iter()
            .map(|song| song.key.as_str())
            .collect::<Vec<_>>(),
        vec!["local:a", "local:b", "local:c", "local:d"]
    );
}

#[test]
fn music_search_includes_albums_and_pagination_does_not_drop_a_song() {
    let dir = crate::test_support::TestDir::new();
    let store = Store::open(&dir.0.join("library.sqlite")).unwrap();
    store
        .save_tracks(
            &(0..102)
                .map(|i| track(&format!("local:{i:03}"), "A", "cover"))
                .collect::<Vec<_>>(),
        )
        .unwrap();
    let first = entity_tracks(&store, "song".into(), "".into(), "同名专辑".into(), 0).unwrap();
    assert!(first.more);
    assert_eq!(first.items.len(), 100);
    let second = entity_tracks(&store, "song".into(), "".into(), "同名专辑".into(), 100).unwrap();
    assert!(!second.more);
    assert_eq!(second.items.len(), 2);
    assert_eq!(second.items[0].key, "local:100");
    let db = store.write_conn().lock().unwrap();
    db.execute("INSERT INTO local_playlists(name) VALUES('空歌单')", [])
        .unwrap();
    drop(db);
    let playlists = entity_page(&store, "playlist".into(), "".into(), 0).unwrap();
    assert_eq!(playlists.items.len(), 1);
    assert_eq!(playlists.items[0].track_count, 0);
    let empty = entity_tracks(
        &store,
        "playlist".into(),
        playlists.items[0].id.clone(),
        "".into(),
        0,
    )
    .unwrap();
    assert!(empty.items.is_empty());
}
#[test]
fn playlist_writes_prepend_new_tracks_deduplicate_and_never_delete_music() {
    let dir = crate::test_support::TestDir::new();
    let path = dir.0.join("library.sqlite");
    let store = Store::open(&path).unwrap();
    store
        .save_tracks(&[
            track("local:a", "A", "cover"),
            track("local:b", "B", "cover"),
        ])
        .unwrap();
    let id = create_playlist(&store, "收藏".into()).unwrap();
    add_playlist_track(&store, id.clone(), "local:b".into()).unwrap();
    add_playlist_track(&store, id.clone(), "local:a".into()).unwrap();
    add_playlist_track(&store, id.clone(), "local:b".into()).unwrap();
    rename_playlist(&store, id.clone(), "最喜欢".into()).unwrap();
    drop(store);
    let store = Store::open(&path).unwrap();
    assert_eq!(
        entity_detail(&store, "playlist".into(), id.clone())
            .unwrap()
            .name,
        "最喜欢"
    );
    assert_eq!(
        entity_tracks(&store, "playlist".into(), id.clone(), "".into(), 0)
            .unwrap()
            .items
            .iter()
            .map(|t| t.key.as_str())
            .collect::<Vec<_>>(),
        vec!["local:a", "local:b"]
    );
    remove_playlist_track(&store, id.clone(), "local:b".into()).unwrap();
    assert_eq!(
        entity_detail(&store, "playlist".into(), id.clone())
            .unwrap()
            .track_count,
        1
    );
    delete_playlist(&store, id).unwrap();
    assert!(entity_page(&store, "playlist".into(), "".into(), 0)
        .unwrap()
        .items
        .is_empty());
    assert!(store.track("local:a").is_ok());
    assert!(store.track("local:b").is_ok());
}
#[test]
fn local_playlist_reorder_updates_order_and_rejects_mismatched_keys() {
    let dir = crate::test_support::TestDir::new();
    let store = Store::open(&dir.0.join("library.sqlite")).unwrap();
    store
        .save_tracks(&[
            track("local:a", "A", "cover"),
            track("local:b", "B", "cover"),
            track("local:c", "C", "cover"),
        ])
        .unwrap();
    let id = create_playlist(&store, "收藏".into()).unwrap();
    for key in ["local:a", "local:b", "local:c"] {
        add_playlist_track(&store, id.clone(), key.into()).unwrap();
    }
    let reorder = |keys: Vec<&str>| {
        reorder_playlist(
            &store,
            id.clone(),
            keys.into_iter().map(String::from).collect(),
        )
    };
    reorder(vec!["local:a", "local:c", "local:b"]).unwrap();
    assert_eq!(
        entity_tracks(&store, "playlist".into(), id.clone(), "".into(), 0)
            .unwrap()
            .items
            .iter()
            .map(|t| t.key.as_str())
            .collect::<Vec<_>>(),
        vec!["local:a", "local:c", "local:b"]
    );
    assert!(reorder(vec!["local:a", "local:b"]).is_err());
    assert!(reorder(vec!["local:a", "local:b", "local:missing"]).is_err());
}
#[test]
fn separators_are_literal_and_deduplicated() {
    assert_eq!(split_artists(" A.*B.*A ", &[".*".into()]), vec!["A", "B"]);
    assert_eq!(split_artists("AC/DC", &[]), vec!["AC/DC"]);
}
#[test]
fn artist_pages_sort_names_case_insensitively_for_the_alphabet_index() {
    let dir = crate::test_support::TestDir::new();
    let store = Store::open(&dir.0.join("library.sqlite")).unwrap();
    store
        .save_tracks(&[
            track("local:zulu", "Zulu", ""),
            track("local:lower", "alpha", ""),
            track("local:beta", "Beta", ""),
        ])
        .unwrap();
    let page = entity_page(&store, "artist".into(), "".into(), 0).unwrap();
    assert_eq!(
        page.items
            .iter()
            .map(|item| item.id.as_str())
            .collect::<Vec<_>>(),
        vec!["alpha", "Beta", "Zulu"]
    );
}
#[test]
fn artist_avatar_override_is_used_by_list_and_detail_and_keeps_the_local_fallback() {
    let dir = crate::test_support::TestDir::new();
    let store = Store::open(&dir.0.join("library.sqlite")).unwrap();
    store
        .save_tracks(&[track("local:a", "Artist", "album-cover.jpg")])
        .unwrap();
    store
        .write_conn()
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO local_artist_avatars(artist_id,status,source,avatar_path,updated_at) VALUES('Artist','auto','netease','avatar.jpg',0)",
            [],
        )
        .unwrap();
    let page = entity_page(&store, "artist".into(), "".into(), 0).unwrap();
    assert_eq!(page.items[0].cover, "avatar.jpg");
    assert_eq!(page.items[0].avatar_status, Some(ArtistAvatarStatus::Auto));
    let detail = entity_detail(&store, "artist".into(), "Artist".into()).unwrap();
    assert_eq!(detail.cover, "avatar.jpg");
    store
        .write_conn()
        .lock()
        .unwrap()
        .execute(
            "UPDATE local_artist_avatars SET status='default',avatar_path=NULL WHERE artist_id='Artist'",
            [],
        )
        .unwrap();
    assert_eq!(
        entity_detail(&store, "artist".into(), "Artist".into())
            .unwrap()
            .cover,
        "album-cover.jpg"
    );
}
#[test]
fn artist_avatar_never_leaks_into_an_album_with_the_same_id() {
    let dir = crate::test_support::TestDir::new();
    let store = Store::open(&dir.0.join("library.sqlite")).unwrap();
    let mut song = track("local:a", "Same", "album-cover.jpg");
    song.album = "Same".into();
    store.save_tracks(&[song]).unwrap();
    store.refresh_local_albums().unwrap();
    store
        .write_conn()
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO local_artist_avatars(artist_id,status,source,avatar_path,updated_at) VALUES('Same','auto','netease','avatar.jpg',0)",
            [],
        )
        .unwrap();
    assert_eq!(
        entity_detail(&store, "artist".into(), "Same".into())
            .unwrap()
            .cover,
        "avatar.jpg"
    );
    assert_eq!(
        entity_detail(&store, "album".into(), "Same".into())
            .unwrap()
            .cover,
        ""
    );
}
