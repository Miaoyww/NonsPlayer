use super::store::*;
use crate::{
    model::{Track, TrackSource},
    storage::Store,
    test_support::TestDir,
};
fn song(id: u64) -> Track {
    Track::from_music(serde_json::from_value(serde_json::json!({"reference":{"source":"netease","kind":"track","id":id.to_string()},"title":format!("歌曲{id}"),"artist":"歌手","aliases":[],"artists":[],"album":"专辑","durationMs":1000,"cover":{"original":"","small":"","normal":"","large":"","exlarge":""},"associations":[]})).unwrap()).unwrap()
}
fn link() -> Link {
    Link {
        reference: serde_json::from_value(
            serde_json::json!({"source":"netease","kind":"playlist","id":"100"}),
        )
        .unwrap(),
        account: serde_json::from_value(serde_json::json!({"source":"netease","id":"42"})).unwrap(),
        last_success: 0,
        last_attempt: 0,
        error: None,
    }
}
fn keys(store: &Store, id: &str) -> Vec<String> {
    queue(store, id)
        .unwrap()
        .0
        .into_iter()
        .map(|t| t.key)
        .collect()
}
#[test]
fn cloud_sync_sanitizes_local_paths_and_restores_portable_tracks() {
    let first_dir = TestDir::new();
    let first = Store::open(&first_dir.0.join("first.sqlite")).unwrap();
    let online = song(1);
    let mut local = song(2);
    local.key = "local:cloud-test".into();
    local.cover = "C:/private/cover.jpg".into();
    local.source = TrackSource::Local {
        path: "C:/private/song.flac".into(),
        netease_id: Some(7),
        cue: Some(nons_music_adapter_sdk::queue::CueTrack {
            sheet_path: "C:/private/sheet.cue".into(),
            track_number: 1,
            start_ms: 0,
            end_ms: 1000,
        }),
    };
    first.save_tracks(&[online.clone(), local.clone()]).unwrap();
    let id = write(
        &first,
        &Write::Create {
            name: "云同步".into(),
            keys: vec![online.key.clone(), local.key.clone()],
        },
    )
    .unwrap();
    let (_, snapshot) = sync_snapshot(&first).unwrap();
    let mut private_ref = song(3);
    private_ref.cover = nons_music_adapter_sdk::cover::CoverImage::reference(
        "https://user:secret@example.test/private-cover.png",
    );
    let crate::model::TrackSource::Online {
        track: ref mut inner,
    } = private_ref.source
    else {
        unreachable!()
    };
    inner.cover = private_ref.cover.clone();
    first.save_tracks(&[private_ref.clone()]).unwrap();
    let ref_playlist_id = write(
        &first,
        &Write::Create {
            name: "封面引用测试".into(),
            keys: vec![private_ref.key.clone()],
        },
    )
    .unwrap();
    let covers = playlist_covers(&first, &ref_playlist_id).unwrap();
    assert_eq!(covers.len(), 1);
    assert_eq!(covers[0].0.as_deref(), Some("netease"));
    assert_eq!(
        covers[0].1.as_reference(),
        Some("https://user:secret@example.test/private-cover.png")
    );
    let (_, ref_snapshot) = sync_snapshot(&first).unwrap();
    let synced_ref_track = &ref_snapshot
        .iter()
        .find(|p| p.name == "封面引用测试")
        .unwrap()
        .tracks[0];
    assert!(synced_ref_track["cover"].get("reference").is_none());
    assert_eq!(synced_ref_track["cover"]["original"], "");
    assert_eq!(synced_ref_track["source"]["track"]["cover"]["original"], "");
    let modified_at = sync_snapshot(&first).unwrap().0;
    assert!(modified_at > 0);
    let cloud_tracks = &snapshot[0].tracks;
    assert_eq!(cloud_tracks.len(), 2);
    let local_json = &cloud_tracks[1];
    assert_eq!(local_json["source"]["path"], "");
    assert!(local_json["source"].get("cue").is_none());
    assert_eq!(local_json["cover"]["original"], "");

    let second_dir = TestDir::new();
    let second = Store::open(&second_dir.0.join("second.sqlite")).unwrap();
    apply_sync_snapshot(&second, 123456, &snapshot).unwrap();
    let restored = playlists(&second).unwrap();
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].name, "云同步");
    assert_eq!(restored[0].track_count, 1);
    assert_eq!(keys(&second, &restored[0].id), vec![online.key.clone()]);
    let state: (i64, i64) = second
        .write_conn()
        .lock()
        .unwrap()
        .query_row(
            "SELECT playlists_modified_at,synced_playlists_at FROM account_sync_state WHERE id=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(state, (123456, 123456));
    let first_count: i64 = first
        .write_conn()
        .lock()
        .unwrap()
        .query_row(
            "SELECT COUNT(*) FROM local_playlist_tracks WHERE playlist_id=?1",
            [&id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(first_count, 2);
}

#[test]
fn cloud_sync_preserves_source_link_and_remote_members() {
    let first_dir = TestDir::new();
    let first = Store::open(&first_dir.0.join("first.sqlite")).unwrap();
    let derived = song(1);
    let TrackSource::Online {
        track: mut identity,
    } = song(2).source
    else {
        unreachable!()
    };
    identity.reference.source = "qqmusic".to_owned().try_into().unwrap();
    let manual = Track::from_music(*identity).unwrap();
    first
        .save_tracks(&[derived.clone(), manual.clone()])
        .unwrap();
    let id = apply(
        &first,
        None,
        &link(),
        "派生",
        std::slice::from_ref(&derived),
    )
    .unwrap();
    write(
        &first,
        &Write::Add {
            id: id.clone(),
            keys: vec![manual.key.clone()],
        },
    )
    .unwrap();

    let (_, snapshot) = sync_snapshot(&first).unwrap();
    assert_eq!(
        snapshot[0]
            .link
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap()
            .reference,
        link().reference
    );
    let remote_of = |key: &str| {
        snapshot[0]
            .tracks
            .iter()
            .find(|track| track["key"] == key)
            .and_then(|track| track.get("remote"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
    };
    assert!(remote_of(&derived.key));
    assert!(!remote_of(&manual.key));

    let second_dir = TestDir::new();
    let second = Store::open(&second_dir.0.join("second.sqlite")).unwrap();
    apply_sync_snapshot(&second, 123456, &snapshot).unwrap();
    let restored = playlists(&second).unwrap();
    let restored_id = &restored[0].id;
    assert_eq!(
        playlist(&second, restored_id)
            .unwrap()
            .link
            .unwrap()
            .reference,
        link().reference
    );
    let members = tracks(&second, restored_id, 0, false).unwrap().items;
    assert!(
        members
            .iter()
            .find(|member| member.track.key == derived.key)
            .unwrap()
            .remote
    );
    assert!(
        !members
            .iter()
            .find(|member| member.track.key == manual.key)
            .unwrap()
            .remote
    );
}

#[test]
fn cloud_sync_backfills_missing_link_and_remote_from_local_state() {
    let first_dir = TestDir::new();
    let first = Store::open(&first_dir.0.join("first.sqlite")).unwrap();
    let derived = song(1);
    let TrackSource::Online {
        track: mut identity,
    } = song(2).source
    else {
        unreachable!()
    };
    identity.reference.source = "qqmusic".to_owned().try_into().unwrap();
    let manual = Track::from_music(*identity).unwrap();
    first
        .save_tracks(&[derived.clone(), manual.clone()])
        .unwrap();
    let id = apply(
        &first,
        None,
        &link(),
        "派生",
        std::slice::from_ref(&derived),
    )
    .unwrap();
    write(
        &first,
        &Write::Add {
            id,
            keys: vec![manual.key.clone()],
        },
    )
    .unwrap();
    let (_, snapshot) = sync_snapshot(&first).unwrap();

    let second_dir = TestDir::new();
    let second = Store::open(&second_dir.0.join("second.sqlite")).unwrap();
    apply_sync_snapshot(&second, 123456, &snapshot).unwrap();
    let restored = playlists(&second).unwrap();
    let restored_id = restored[0].id.clone();

    let mut legacy_value = serde_json::to_value(&snapshot[0]).unwrap();
    legacy_value.as_object_mut().unwrap().remove("link");
    for value in legacy_value["tracks"].as_array_mut().unwrap() {
        value.as_object_mut().unwrap().remove("remote");
    }
    let legacy: SyncPlaylist = serde_json::from_value(legacy_value).unwrap();
    assert!(legacy.link.is_none());
    apply_sync_snapshot(&second, 222222, std::slice::from_ref(&legacy)).unwrap();
    assert_eq!(
        playlist(&second, &restored_id)
            .unwrap()
            .link
            .unwrap()
            .reference,
        link().reference
    );
    let members = tracks(&second, &restored_id, 0, false).unwrap().items;
    assert!(
        members
            .iter()
            .find(|member| member.track.key == derived.key)
            .unwrap()
            .remote
    );
    assert!(
        !members
            .iter()
            .find(|member| member.track.key == manual.key)
            .unwrap()
            .remote
    );
    let state: (i64, i64) = second
        .write_conn()
        .lock()
        .unwrap()
        .query_row(
            "SELECT playlists_modified_at,synced_playlists_at FROM account_sync_state WHERE id=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert!(state.0 > state.1);

    let mut detached_value = serde_json::to_value(&snapshot[0]).unwrap();
    detached_value["link"] = serde_json::Value::Null;
    let detached: SyncPlaylist = serde_json::from_value(detached_value).unwrap();
    assert!(matches!(detached.link, Some(None)));
    apply_sync_snapshot(&second, 333333, std::slice::from_ref(&detached)).unwrap();
    assert!(playlist(&second, &restored_id).unwrap().link.is_none());
    assert!(serde_json::to_value(&detached)
        .unwrap()
        .as_object()
        .unwrap()
        .get("link")
        .is_some_and(serde_json::Value::is_null));
}

#[test]
fn upgrade_marks_linked_playlists_for_snapshot_backfill_once() {
    let dir = TestDir::new();
    let path = dir.0.join("upgrade.sqlite");
    let store = Store::open(&path).unwrap();
    apply(&store, None, &link(), "派生", &[song(1)]).unwrap();
    {
        let db = store.write_conn().lock().unwrap();
        db.execute(
            "DELETE FROM settings WHERE key='aggregateSyncSnapshotFormat'",
            [],
        )
        .unwrap();
        db.execute(
            "UPDATE account_sync_state SET playlists_modified_at=1000,synced_playlists_at=1000 WHERE id=1",
            [],
        )
        .unwrap();
    }
    drop(store);
    let store = Store::open(&path).unwrap();
    let (modified, synced): (i64, i64) = store
        .write_conn()
        .lock()
        .unwrap()
        .query_row(
            "SELECT playlists_modified_at,synced_playlists_at FROM account_sync_state WHERE id=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert!(modified > synced);
    {
        let db = store.write_conn().lock().unwrap();
        db.execute(
            "UPDATE account_sync_state SET playlists_modified_at=2000,synced_playlists_at=2000 WHERE id=1",
            [],
        )
        .unwrap();
    }
    drop(store);
    let store = Store::open(&path).unwrap();
    let (modified, synced): (i64, i64) = store
        .write_conn()
        .lock()
        .unwrap()
        .query_row(
            "SELECT playlists_modified_at,synced_playlists_at FROM account_sync_state WHERE id=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!((modified, synced), (2000, 2000));
}

#[test]
fn cloud_sync_canonicalizes_legacy_track_fields() {
    let dir = TestDir::new();
    let store = Store::open(&dir.0.join("legacy.sqlite")).unwrap();
    let legacy = serde_json::json!({
        "key": "netease:legacy",
        "title": "旧曲目",
        "aliases": [],
        "artist": "歌手",
        "artists": [{ "id": "7", "name": "歌手" }],
        "album": "专辑",
        "albumId": "legacy-album",
        "durationMs": 1000,
        "cover": { "original": "", "small": "", "normal": "", "large": "", "exlarge": "" },
        "source": {
            "kind": "online",
            "track": {
                "reference": { "source": "netease", "kind": "track", "id": "legacy" },
                "title": "旧曲目",
                "aliases": [],
                "artist": "歌手",
                "artists": [],
                "album": "专辑",
                "albumReference": null,
                "durationMs": 1000,
                "cover": { "original": "", "small": "", "normal": "", "large": "", "exlarge": "" },
                "associations": []
            }
        }
    });
    {
        let db = store.write_conn().lock().unwrap();
        db.execute(
            "INSERT INTO local_playlists(id,name,playlist_type,sync_id) VALUES(1,'旧歌单','aggregate','legacy-sync-id-123456')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO local_playlist_tracks(playlist_id,key,position,manual,remote,excluded,value) VALUES(1,'netease:legacy',0,1,0,0,?1)",
            [legacy.to_string()],
        )
        .unwrap();
    }
    let (_, snapshot) = sync_snapshot(&store).unwrap();
    let track = &snapshot[0].tracks[0];
    assert!(track.get("albumId").is_none());
    assert!(track["artists"][0].get("id").is_none());
}
#[test]
fn membership_detects_visible_members_and_ignores_excluded_tracks() {
    let dir = TestDir::new();
    let store = Store::open(&dir.0.join("library.sqlite")).unwrap();
    let first = song(1);
    let second = song(2);
    store.save_tracks(&[first.clone(), second.clone()]).unwrap();
    let id = write(
        &store,
        &Write::Create {
            name: "Membership".into(),
            keys: vec![first.key.clone()],
        },
    )
    .unwrap();
    write(
        &store,
        &Write::Add {
            id: id.clone(),
            keys: vec![second.key.clone()],
        },
    )
    .unwrap();
    let requested = vec![first.key.clone(), second.key.clone(), song(3).key];
    assert_eq!(
        contains(&store, &id, &requested).unwrap(),
        vec![true, true, false]
    );
    store
        .write_conn()
        .lock()
        .unwrap()
        .execute(
            "UPDATE local_playlist_tracks SET excluded=1 WHERE playlist_id=?1 AND key=?2",
            [id.as_str(), second.key.as_str()],
        )
        .unwrap();
    assert_eq!(
        contains(&store, &id, &requested).unwrap(),
        vec![true, false, false]
    );
    assert!(contains(&store, "missing", &requested).is_err());
}
#[test]
fn retained_local_metadata_survives_library_removal_and_restart() {
    let dir = TestDir::new();
    let path = dir.0.join("library.sqlite");
    let store = Store::open(&path).unwrap();
    let mut a = song(1);
    a.key = "local:a".into();
    a.source = TrackSource::Local {
        path: "missing.mp3".into(),
        netease_id: None,
        cue: None,
    };
    store.save_tracks(&[a.clone()]).unwrap();
    let id = write(
        &store,
        &Write::Create {
            name: "Playlist".into(),
            keys: vec![a.key.clone()],
        },
    )
    .unwrap();
    store
        .write_conn()
        .lock()
        .unwrap()
        .execute_batch(
            "DELETE FROM tracks WHERE key='local:a';DELETE FROM local_origins WHERE key='local:a';",
        )
        .unwrap();
    let rows = tracks(&store, &id, 0, false).unwrap();
    assert_eq!(rows.items[0].track.title, a.title);
    assert!(rows.items[0].unavailable.is_some());
    drop(store);
    let store = Store::open(&path).unwrap();
    assert_eq!(playlist(&store, &id).unwrap().track_count, 1);
}
#[test]
fn sync_always_follows_original_members_and_preserves_only_other_sources() {
    let dir = TestDir::new();
    let path = dir.0.join("db");
    let store = Store::open(&path).unwrap();
    let l = link();
    let id = apply(&store, None, &l, "原名", &[song(1), song(2), song(3)]).unwrap();
    let mut extra = song(8);
    extra.key = "local:extra".into();
    extra.source = TrackSource::Local {
        path: "extra.mp3".into(),
        netease_id: None,
        cue: None,
    };
    store.save_tracks(&[extra.clone(), song(9)]).unwrap();
    write(
        &store,
        &Write::Add {
            id: id.clone(),
            keys: vec![extra.key.clone(), song(9).key],
        },
    )
    .unwrap();
    write(
        &store,
        &Write::Reorder {
            id: id.clone(),
            keys: vec![
                song(3).key,
                song(2).key,
                song(1).key,
                extra.key.clone(),
                song(9).key,
            ],
        },
    )
    .unwrap();
    drop(store);
    let store = Store::open(&path).unwrap();
    assert_eq!(playlist(&store, &id).unwrap().track_count, 5);
    apply(
        &store,
        Some(&id),
        &l,
        "远端改名",
        &[song(1), song(3), song(4)],
    )
    .unwrap();
    // Local unavailable extra remains in members even though playback skips it.
    let rows = tracks(&store, &id, 0, false).unwrap();
    assert_eq!(
        rows.items
            .iter()
            .map(|m| m.track.key.clone())
            .collect::<Vec<_>>(),
        vec![song(4).key, song(3).key, song(1).key, extra.key.clone()]
    );
    assert_eq!(playlist(&store, &id).unwrap().name, "远端改名");
    apply(&store, Some(&id), &l, "空的原歌单", &[]).unwrap();
    assert_eq!(playlist(&store, &id).unwrap().track_count, 1);
    write(
        &store,
        &Write::Remove {
            id: id.clone(),
            keys: vec![extra.key],
        },
    )
    .unwrap();
    assert_eq!(playlist(&store, &id).unwrap().track_count, 0);
    apply(&store, Some(&id), &l, "恢复", &[song(1)]).unwrap();
    write(&store, &Write::Unlink { id: id.clone() }).unwrap();
    assert!(apply(&store, Some(&id), &l, "迟到", &[song(5)]).is_err());
    write(
        &store,
        &Write::Remove {
            id: id.clone(),
            keys: vec![song(1).key],
        },
    )
    .unwrap();
    write(
        &store,
        &Write::Rename {
            id: id.clone(),
            name: "独立".into(),
        },
    )
    .unwrap();
    write(&store, &Write::Delete { id }).unwrap();
    assert!(store.track(&song(1).key).is_ok());
}
#[test]
fn local_removal_of_original_member_is_preserved_through_sync() {
    let dir = TestDir::new();
    let store = Store::open(&dir.0.join("db")).unwrap();
    let l = link();
    let id = apply(&store, None, &l, "原名", &[song(1), song(2), song(3)]).unwrap();
    write(
        &store,
        &Write::Remove {
            id: id.clone(),
            keys: vec![song(2).key],
        },
    )
    .unwrap();
    assert_eq!(playlist(&store, &id).unwrap().track_count, 2);
    assert_eq!(keys(&store, &id), vec![song(1).key, song(3).key]);
    assert_eq!(contains(&store, &id, &[song(2).key]).unwrap(), vec![false]);
    apply(&store, Some(&id), &l, "原名", &[song(1), song(2), song(3)]).unwrap();
    assert_eq!(playlist(&store, &id).unwrap().track_count, 2);
    assert_eq!(keys(&store, &id), vec![song(1).key, song(3).key]);
    apply(&store, Some(&id), &l, "原名", &[song(1), song(3)]).unwrap();
    assert_eq!(playlist(&store, &id).unwrap().track_count, 2);
    apply(&store, Some(&id), &l, "原名", &[song(1), song(2), song(3)]).unwrap();
    assert_eq!(playlist(&store, &id).unwrap().track_count, 3);
    assert!(keys(&store, &id).contains(&song(2).key));
}
#[test]
fn batch_add_and_sync_capacity_fail_atomically_and_cross_platform_ids_remain_distinct() {
    let dir = TestDir::new();
    let store = Store::open(&dir.0.join("db")).unwrap();
    store.save_tracks(&[song(1)]).unwrap();
    let id = write(
        &store,
        &Write::Create {
            name: "集合".into(),
            keys: vec![song(1).key],
        },
    )
    .unwrap();
    assert!(write(
        &store,
        &Write::Add {
            id: id.clone(),
            keys: vec![song(1).key, "missing".into()]
        }
    )
    .is_err());
    assert_eq!(keys(&store, &id), vec![song(1).key]);
    assert!(write(
        &store,
        &Write::Create {
            name: "失败".into(),
            keys: vec!["missing".into()]
        }
    )
    .is_err());
    assert_eq!(playlists(&store).unwrap().len(), 1);
    let start = std::time::Instant::now();
    let large = (1..=10000).map(song).collect::<Vec<_>>();
    let id2 = apply(&store, None, &link(), "一万首", &large).unwrap();
    let load = std::time::Instant::now();
    let (queue, skipped) = queue(&store, &id2).unwrap();
    assert_eq!(queue.len(), 10000);
    assert_eq!(skipped, 0);
    eprintln!(
        "aggregate benchmark debug windows: save10000={:?} read10000={:?}",
        load - start,
        load.elapsed()
    );
    assert!(apply(
        &store,
        Some(&id2),
        &link(),
        "超限",
        &(1..=10001).map(song).collect::<Vec<_>>()
    )
    .is_err());
    assert_eq!(playlist(&store, &id2).unwrap().name, "一万首");
    store.save_tracks(&[song(10001)]).unwrap();
    assert!(write(
        &store,
        &Write::Add {
            id: id2.clone(),
            keys: vec![song(10001).key]
        }
    )
    .is_err());
    assert_eq!(playlist(&store, &id2).unwrap().track_count, 10000);
    // Identity is the actual source + ID; local and online values never collapse by title.
    let mut local = song(1);
    local.key = "local:1".into();
    local.source = TrackSource::Local {
        path: "same.mp3".into(),
        netease_id: None,
        cue: None,
    };
    store.save_tracks(&[local.clone()]).unwrap();
    write(
        &store,
        &Write::Add {
            id: id.clone(),
            keys: vec![local.key.clone(), song(1).key],
        },
    )
    .unwrap();
    assert_eq!(playlist(&store, &id).unwrap().track_count, 2);
    assert!(write(
        &store,
        &Write::Reorder {
            id: id.clone(),
            keys: vec![song(1).key]
        }
    )
    .is_err());
}

#[test]
fn invalidated_commit_rolls_back_first_derivation_and_existing_changes() {
    use std::cell::Cell;
    let dir = TestDir::new();
    let store = Store::open(&dir.0.join("db")).unwrap();
    let calls = Cell::new(0);
    let result = apply_checked(&store, None, &link(), "迟到", &[song(1)], || {
        calls.set(calls.get() + 1);
        if calls.get() >= 3 {
            Err("已取消".into())
        } else {
            Ok(())
        }
    });
    assert!(result.is_err());
    assert!(playlists(&store).unwrap().is_empty());
    let id = apply(&store, None, &link(), "保留", &[song(1)]).unwrap();
    let calls = Cell::new(0);
    assert!(apply_checked(
        &store,
        Some(&id),
        &link(),
        "不应改名",
        &[song(2)],
        || {
            calls.set(calls.get() + 1);
            if calls.get() >= 3 {
                Err("账号已变化".into())
            } else {
                Ok(())
            }
        }
    )
    .is_err());
    assert_eq!(keys(&store, &id), vec![song(1).key]);
    assert_eq!(playlist(&store, &id).unwrap().name, "保留");
}

#[test]
fn playlists_limit_is_atomic_and_actual_online_sources_do_not_merge() {
    let dir = TestDir::new();
    let store = Store::open(&dir.0.join("db")).unwrap();
    let mut tracks = vec![song(1)];
    let TrackSource::Online { track: mut other } = song(1).source else {
        unreachable!()
    };
    other.reference.source = "qqmusic".to_owned().try_into().unwrap();
    tracks.push(Track::from_music(*other).unwrap());
    store.save_tracks(&tracks).unwrap();
    let id = write(
        &store,
        &Write::Create {
            name: "双平台".into(),
            keys: tracks.iter().map(|t| t.key.clone()).collect(),
        },
    )
    .unwrap();
    assert_eq!(keys(&store, &id).len(), 2);
    for _ in 1..200 {
        write(
            &store,
            &Write::Create {
                name: "歌单".into(),
                keys: vec![],
            },
        )
        .unwrap();
    }
    assert!(write(
        &store,
        &Write::Create {
            name: "超限".into(),
            keys: vec![]
        }
    )
    .is_err());
    assert!(apply(&store, None, &link(), "超限派生", &[song(2)]).is_err());
    assert_eq!(playlists(&store).unwrap().len(), 200);
}

#[test]
fn added_members_prepend_in_batch_order_without_repositioning_duplicates() {
    let dir = TestDir::new();
    let path = dir.0.join("db");
    let store = Store::open(&path).unwrap();
    let songs = (1..=7).map(song).collect::<Vec<_>>();
    store.save_tracks(&songs).unwrap();
    let id = write(
        &store,
        &Write::Create {
            name: "顺序".into(),
            keys: vec![song(1).key, song(2).key],
        },
    )
    .unwrap();
    write(
        &store,
        &Write::Add {
            id: id.clone(),
            keys: vec![song(3).key, song(4).key, song(3).key, song(1).key],
        },
    )
    .unwrap();
    let expected = vec![song(3).key, song(4).key, song(1).key, song(2).key];
    assert_eq!(keys(&store, &id), expected);
    assert!(write(
        &store,
        &Write::Add {
            id: id.clone(),
            keys: vec![song(5).key, "missing".into()]
        }
    )
    .is_err());
    assert_eq!(keys(&store, &id), expected);
    drop(store);
    let store = Store::open(&path).unwrap();
    assert_eq!(keys(&store, &id), expected);
    write(
        &store,
        &Write::Add {
            id: id.clone(),
            keys: vec![song(5).key],
        },
    )
    .unwrap();
    assert_eq!(keys(&store, &id)[0], song(5).key);
    // Linked playlists use the same insertion path after platform uploads.
    let linked = apply(&store, None, &link(), "派生", &[song(1), song(2)]).unwrap();
    write(
        &store,
        &Write::Add {
            id: linked.clone(),
            keys: vec![song(6).key, song(7).key],
        },
    )
    .unwrap();
    assert_eq!(
        keys(&store, &linked),
        vec![song(6).key, song(7).key, song(1).key, song(2).key]
    );
    apply(
        &store,
        Some(&linked),
        &link(),
        "派生",
        &[song(1), song(2), song(6), song(7)],
    )
    .unwrap();
    assert_eq!(
        keys(&store, &linked),
        vec![song(6).key, song(7).key, song(1).key, song(2).key]
    );
}

#[test]
fn synced_members_prepend_in_source_order_and_keep_existing_local_order() {
    let dir = TestDir::new();
    let path = dir.0.join("db");
    let store = Store::open(&path).unwrap();
    let id = apply(
        &store,
        None,
        &link(),
        "同步顺序",
        &[song(1), song(2), song(3)],
    )
    .unwrap();
    assert_eq!(
        keys(&store, &id),
        vec![song(1).key, song(2).key, song(3).key]
    );
    write(
        &store,
        &Write::Reorder {
            id: id.clone(),
            keys: vec![song(3).key, song(1).key, song(2).key],
        },
    )
    .unwrap();
    let incoming = [song(1), song(4), song(2), song(5), song(4), song(3)];
    apply(&store, Some(&id), &link(), "同步顺序", &incoming).unwrap();
    let expected = vec![
        song(4).key,
        song(5).key,
        song(3).key,
        song(1).key,
        song(2).key,
    ];
    assert_eq!(keys(&store, &id), expected);
    apply(&store, Some(&id), &link(), "同步顺序", &incoming).unwrap();
    assert_eq!(keys(&store, &id), expected);
    drop(store);
    let store = Store::open(&path).unwrap();
    assert_eq!(keys(&store, &id), expected);
    apply(
        &store,
        Some(&id),
        &link(),
        "同步顺序",
        &[song(6), song(1), song(4), song(2), song(5), song(3)],
    )
    .unwrap();
    assert_eq!(
        keys(&store, &id),
        vec![
            song(6).key,
            song(4).key,
            song(5).key,
            song(3).key,
            song(1).key,
            song(2).key
        ]
    );
}
