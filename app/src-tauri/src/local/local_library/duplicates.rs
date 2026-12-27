use super::*;

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LocalDuplicateGroup {
    pub title: String,
    pub artist: String,
    pub keep_path: String,
    pub duplicate_count: usize,
    pub removable_bytes: u64,
    pub has_saf: bool,
}

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LocalDuplicateReport {
    pub group_count: usize,
    pub duplicate_count: usize,
    pub removable_bytes: u64,
    pub skipped_saf: usize,
    pub groups: Vec<LocalDuplicateGroup>,
}

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LocalDedupeSummary {
    pub removed: usize,
    pub freed_bytes: u64,
    pub skipped_saf: usize,
}

struct DedupeEntry {
    key: String,
    path: String,
    title: String,
    artist: String,
    exists: bool,
    size: u64,
    linked: bool,
    has_netease_id: bool,
    is_saf: bool,
}

fn collect_duplicate_plans(store: &Store) -> AppResult<(Vec<Vec<DedupeEntry>>, usize)> {
    let items = store.local_tracks_for_dedupe()?;
    let mut groups: std::collections::BTreeMap<(String, String), Vec<DedupeEntry>> =
        std::collections::BTreeMap::new();
    for (key, track, linked) in items {
        let (path, has_netease_id) = match track.source {
            TrackSource::Local {
                path,
                netease_id,
                cue: None,
            } => (path, netease_id.is_some()),
            _ => continue,
        };
        let norm_title = track.title.trim().to_lowercase();
        if norm_title.is_empty() {
            continue;
        }
        let norm_artist = track.artist.trim().to_lowercase();
        let is_saf = crate::local::source::is_document(&path);
        let meta = crate::local::source::metadata(&path)
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("local.dedupe.metadata", error);
            })
            .ok();
        let exists = meta.as_ref().is_some_and(|m| m.is_file());
        let size = meta.map(|m| m.len()).unwrap_or(0);
        groups
            .entry((norm_title, norm_artist))
            .or_default()
            .push(DedupeEntry {
                key,
                path,
                title: track.title,
                artist: track.artist,
                exists,
                size,
                linked,
                has_netease_id,
                is_saf,
            });
    }
    let mut duplicates = Vec::new();
    let mut skipped_saf = 0;
    for mut entries in groups.into_values() {
        if entries.len() < 2 {
            continue;
        }
        entries.sort_by(|a, b| {
            b.exists
                .cmp(&a.exists)
                .then(b.linked.cmp(&a.linked))
                .then(b.has_netease_id.cmp(&a.has_netease_id))
                .then(b.size.cmp(&a.size))
                .then(a.path.len().cmp(&b.path.len()))
                .then(a.path.cmp(&b.path))
        });
        for entry in entries.iter().skip(1) {
            if entry.is_saf {
                skipped_saf += 1;
            }
        }
        duplicates.push(entries);
    }
    Ok((duplicates, skipped_saf))
}

#[tauri::command]
pub fn check_local_duplicates(backend: State<'_, Backend>) -> AppResult<LocalDuplicateReport> {
    let (plans, skipped_saf) = collect_duplicate_plans(&backend.store)?;
    let mut duplicate_count = 0usize;
    let mut removable_bytes = 0u64;
    let mut groups = Vec::with_capacity(plans.len());
    for entries in plans {
        let keep = &entries[0];
        let mut group_removable = 0u64;
        let mut group_dups = 0usize;
        let mut has_saf = false;
        for entry in entries.iter().skip(1) {
            group_dups += 1;
            if entry.is_saf {
                has_saf = true;
            } else if entry.exists {
                group_removable = group_removable.saturating_add(entry.size);
            }
        }
        duplicate_count += group_dups;
        removable_bytes = removable_bytes.saturating_add(group_removable);
        groups.push(LocalDuplicateGroup {
            title: keep.title.clone(),
            artist: keep.artist.clone(),
            keep_path: keep.path.clone(),
            duplicate_count: group_dups,
            removable_bytes: group_removable,
            has_saf,
        });
    }
    Ok(LocalDuplicateReport {
        group_count: groups.len(),
        duplicate_count,
        removable_bytes,
        skipped_saf,
        groups,
    })
}

#[tauri::command]
pub fn dedupe_local_tracks(
    app: tauri::AppHandle,
    backend: State<'_, Backend>,
) -> AppResult<LocalDedupeSummary> {
    let (plans, skipped_saf) = collect_duplicate_plans(&backend.store)?;
    let mut removed = 0usize;
    let mut freed_bytes = 0u64;
    for entries in plans {
        for entry in entries.into_iter().skip(1) {
            if entry.is_saf {
                continue;
            }
            if entry.exists {
                if let Err(error) = std::fs::remove_file(&entry.path) {
                    if error.kind() != std::io::ErrorKind::NotFound {
                        crate::infrastructure::diagnostics::warn(
                            "local.dedupe.remove_file",
                            &error,
                        );
                        continue;
                    }
                }
                freed_bytes = freed_bytes.saturating_add(entry.size);
            }
            match backend.store.delete_local_track(&entry.key) {
                Ok(_) => removed += 1,
                Err(error) => {
                    crate::infrastructure::diagnostics::warn("local.dedupe.delete_db", &error);
                }
            }
        }
    }
    if removed > 0 {
        emit_library_change(&app);
    }
    Ok(LocalDedupeSummary {
        removed,
        freed_bytes,
        skipped_saf,
    })
}

#[tauri::command]
pub fn delete_local_track(
    key: String,
    app: tauri::AppHandle,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    let track = backend.store.track(&key)?;
    let path = match track.source {
        TrackSource::Local {
            path, cue: None, ..
        } => path,
        TrackSource::Local { cue: Some(_), .. } => {
            return Err("CUE 分轨暂不支持单独删除文件".into());
        }
        _ => return Err("只能删除本地歌曲".into()),
    };
    if crate::local::source::is_document(&path) {
        return Err("暂不支持直接删除外部授权目录中的文件，请在文件管理器中删除".into());
    }
    if let Err(error) = std::fs::remove_file(&path) {
        if error.kind() != std::io::ErrorKind::NotFound {
            return Err(format!("删除本地文件失败：{error}"));
        }
    }
    backend.store.delete_local_track(&key)?;
    emit_library_change(&app);
    Ok(())
}
