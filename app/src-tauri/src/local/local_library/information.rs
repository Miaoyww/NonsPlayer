use super::*;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalInformation {
    pub track_number: Option<u32>,
    pub disc_number: Option<u32>,
    pub bitrate: Option<u32>,
    pub sample_rate: Option<u32>,
    pub bit_depth: Option<u8>,
    pub channels: Option<u8>,
    pub album_artist: Option<String>,
    pub file_size: u64,
    pub format: String,
}
pub fn read_information(path: &str) -> AppResult<LocalInformation> {
    let (file, _, _) = super::super::encoded_audio::read_tags(path)?;
    Ok(information(&file, path))
}
pub fn information(file: &lofty::file::TaggedFile, path: &str) -> LocalInformation {
    let tag = file.primary_tag().or_else(|| file.first_tag());
    let properties = file.properties();
    LocalInformation {
        track_number: tag.and_then(|t| t.track()),
        disc_number: tag.and_then(|t| t.disk()),
        bitrate: properties.audio_bitrate(),
        sample_rate: properties.sample_rate(),
        bit_depth: properties.bit_depth(),
        channels: properties.channels(),
        album_artist: tag
            .and_then(|t| t.get_string(ItemKey::AlbumArtist))
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string),
        file_size: super::super::source::metadata(path)
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("local.information.metadata", error);
            })
            .map(|m| m.len())
            .unwrap_or(0),
        format: std::path::Path::new(path)
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_uppercase(),
    }
}

impl Store {
    pub fn local_information(&self, key: &str) -> AppResult<LocalInformation> {
        let value: String = self
            .write_conn()
            .lock()
            .map_err(|_| "曲库锁不可用")?
            .query_row(
                "SELECT value FROM local_metadata WHERE key=?1",
                [key],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?;
        serde_json::from_str(&value).map_err(|e| e.to_string())
    }

    pub fn has_local_information(&self, key: &str) -> AppResult<bool> {
        self.write_conn()
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("local.metadata.exists.db_lock", error);
            })
            .map_err(|_| "曲库锁不可用")?
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM local_metadata WHERE key=?1)",
                [key],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())
    }
    pub fn save_local_information(&self, key: &str, value: &LocalInformation) -> AppResult<()> {
        self.write_conn().lock().inspect_err(|error| { crate::infrastructure::diagnostics::warn("local.metadata.save.db_lock", error); }).map_err(|_| "曲库锁不可用")?.execute("INSERT INTO local_metadata(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value", params![key, serde_json::to_string(value).map_err(|e| e.to_string())?]).map_err(|e| e.to_string())?;
        Ok(())
    }
}

#[tauri::command]
pub async fn local_track_information(
    key: String,
    backend: State<'_, Backend>,
) -> AppResult<LocalInformation> {
    let track = backend.store.track(&key)?;
    let TrackSource::Local { path, cue, .. } = track.source else {
        return Err("不是本地歌曲".into());
    };
    let album_artist = if cue.is_some() {
        backend.store.local_information(&key)?.album_artist
    } else {
        None
    };
    tauri::async_runtime::spawn_blocking(move || {
        let mut information = read_information(&path)?;
        if let Some(cue) = cue {
            information.track_number = Some(cue.track_number);
            information.album_artist = album_artist;
        }
        Ok(information)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkedLocalInformation {
    path: String,
    title: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    #[serde(flatten)]
    information: LocalInformation,
}

fn linked_local_information(store: &Store, key: &str) -> AppResult<Option<LinkedLocalInformation>> {
    let Some(link) = store.download_local(key)? else {
        return Ok(None);
    };
    match super::super::source::metadata(&link.path) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => {
            log::warn!(target: "nons::local", "linked_information.not_file key={key}");
            return Ok(None);
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            crate::infrastructure::diagnostics::warn("local.linked_information.missing", &error);
            return Ok(None);
        }
        Err(error) => return Err(error.to_string()),
    }
    let (file, _, _) = super::super::encoded_audio::read_tags(&link.path)?;
    let tag = file.primary_tag().or_else(|| file.first_tag());
    let text = |key| {
        tag.and_then(|tag| tag.get_string(key))
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned)
    };
    Ok(Some(LinkedLocalInformation {
        title: text(ItemKey::TrackTitle),
        artist: text(ItemKey::TrackArtist),
        album: text(ItemKey::AlbumTitle),
        information: information(&file, &link.path),
        path: link.path,
    }))
}

#[cfg(test)]
#[path = "linked_information_tests.rs"]
mod linked_information_tests;

#[tauri::command]
pub async fn linked_local_track_information(
    key: String,
    backend: State<'_, Backend>,
) -> AppResult<Option<LinkedLocalInformation>> {
    let store = backend.store.clone();
    tauri::async_runtime::spawn_blocking(move || linked_local_information(&store, &key))
        .await
        .map_err(|error| {
            crate::infrastructure::diagnostics::warn("local.linked_information.join", &error);
            error.to_string()
        })?
        .inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("local.linked_information.read", error);
        })
}
