use super::*;

pub(super) async fn shrink_cover(bytes: Vec<u8>) -> Option<Vec<u8>> {
    tauri::async_runtime::spawn_blocking(move || {
        let image = image::load_from_memory(&bytes).ok()?;
        let resized = image.thumbnail(4096, 4096);
        let mut output = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut output, 90)
            .encode_image(&resized)
            .ok()?;
        Some(output)
    })
    .await
    .ok()?
}

pub(super) async fn write_tags_file(
    path: &Path,
    title: &str,
    artist: &str,
    album: &str,
    cover: Option<Vec<u8>>,
) -> AppResult<()> {
    let path = path.to_path_buf();
    let title = title.to_owned();
    let artist = artist.to_owned();
    let album = album.to_owned();
    tauri::async_runtime::spawn_blocking(move || {
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .map_err(|error| format!("无法打开下载文件：{error}"))?;
        tag_editor::write_download_tags(&mut file, &title, &artist, &album, cover.as_deref())
    })
    .await
    .map_err(|error| error.to_string())?
}

pub(super) fn online_source(track: &Track) -> AppResult<SourceId> {
    match &track.source {
        TrackSource::Online { track } => Ok(track.reference.source.clone()),
        TrackSource::Local { .. } => Err("只能下载在线歌曲".into()),
    }
}

pub(super) fn download_url(input: &str) -> AppResult<url::Url> {
    if input.len() > 2048 {
        return Err("下载地址超过 2048 字节".into());
    }
    let url = url::Url::parse(input).map_err(|_| "下载地址无效")?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err("下载地址无效".into());
    }
    Ok(url)
}

pub(super) async fn audio_format(path: &Path) -> AppResult<&'static str> {
    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(|error| format!("无法读取下载文件：{error}"))?;
    let mut head = [0u8; 16];
    let count = file
        .read(&mut head)
        .await
        .map_err(|error| format!("无法读取下载文件：{error}"))?;
    let head = &head[..count];
    if head.starts_with(b"fLaC") {
        return Ok("flac");
    }
    if head.starts_with(b"ID3")
        || (head.len() >= 2 && head[0] == 0xff && head[1] & 0xe0 == 0xe0 && head[1] & 6 != 0)
    {
        return Ok("mp3");
    }
    if head.len() >= 8 && &head[4..8] == b"ftyp" {
        return Ok("m4a");
    }
    if head.starts_with(b"OggS") {
        return Ok("ogg");
    }
    if head.starts_with(b"RIFF") && head.len() >= 12 && &head[8..12] == b"WAVE" {
        return Ok("wav");
    }
    Err("下载资源不是受支持的音频文件".into())
}

pub(super) fn download_path(directory: &Path, value: Option<&str>) -> AppResult<PathBuf> {
    let value = value
        .filter(|value| !value.is_empty())
        .ok_or("下载完成后才能定位文件。")?;
    let path = Path::new(value);
    Ok(if path.is_absolute() {
        path.to_path_buf()
    } else {
        directory.join(path)
    })
}

pub(super) fn configured_directory(store: &Store, default: &Path) -> AppResult<PathBuf> {
    let configured = store
        .setting(DIRECTORY_KEY)?
        .filter(|value| !value.trim().is_empty())
        .map(PathBuf::from);
    if let Some(configured) = configured {
        if configured.is_absolute() {
            match normalize_directory(&configured) {
                Ok(directory) => return Ok(directory),
                Err(error) => crate::infrastructure::diagnostics::warn(
                    "downloads.directory.restore",
                    format!("{}: {error}", configured.display()),
                ),
            }
        } else {
            crate::infrastructure::diagnostics::warn(
                "downloads.directory.restore",
                format!("relative path: {}", configured.display()),
            );
        }
    }
    normalize_directory(default).map_err(|error| format!("无法创建默认下载目录：{error}"))
}

pub(super) fn normalize_directory(path: &Path) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(path)?;
    path.canonicalize()
}

pub(super) fn display_path(path: &Path) -> String {
    path.to_string_lossy()
        .trim_start_matches(r"\\?\")
        .to_string()
}

pub(super) async fn move_file(source: &Path, target: &Path) -> std::io::Result<()> {
    match tokio::fs::rename(source, target).await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::CrossesDevices => {
            copy_across_devices(source, target).await
        }
        Err(error) => Err(error),
    }
}

pub(super) async fn copy_across_devices(source: &Path, target: &Path) -> std::io::Result<()> {
    let mut reader = tokio::fs::File::open(source).await?;
    let mut writer = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)
        .await?;
    let copied = async {
        tokio::io::copy(&mut reader, &mut writer).await?;
        writer.flush().await?;
        writer.sync_all().await
    }
    .await;
    if let Err(error) = copied {
        drop(writer);
        if let Err(cleanup) = tokio::fs::remove_file(target).await {
            crate::infrastructure::diagnostics::warn("downloads.publish.cleanup", cleanup);
        }
        return Err(error);
    }
    drop(writer);
    if let Err(error) = tokio::fs::remove_file(source).await {
        crate::infrastructure::diagnostics::warn("downloads.publish.source", error);
    }
    Ok(())
}

pub(super) fn filename(track: &Track, format: &str) -> String {
    let title = if track.title.trim().is_empty() {
        "歌曲"
    } else {
        track.title.as_str()
    };
    let artist = artist_filename(track);
    let name = match format {
        "title" => title.to_owned(),
        "artist-title" if !artist.is_empty() => format!("{artist} - {title}"),
        _ if !artist.is_empty() => format!("{title} - {artist}"),
        _ => title.to_owned(),
    };
    sanitize(&name)
}

pub(super) fn artist_filename(track: &Track) -> String {
    let names: Vec<&str> = track
        .artists
        .iter()
        .map(|artist| artist.name.trim())
        .filter(|name| !name.is_empty())
        .collect();
    if !names.is_empty() {
        return names.join(", ");
    }
    track
        .artist
        .split(['/', '、', ';'])
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) fn sanitize(value: &str) -> String {
    let mut value: String = value
        .chars()
        .map(|character| {
            if character.is_control() || r#"<>:"/\|?*"#.contains(character) {
                '_'
            } else {
                character
            }
        })
        .take(80)
        .collect();
    value = value.trim_end_matches(['.', ' ']).to_owned();
    if value.is_empty() {
        return "歌曲".into();
    }
    let upper = value.to_ascii_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"]
        .into_iter()
        .chain((1..=9).map(|_| "COM"))
        .chain((1..=9).map(|_| "LPT"))
        .any(|prefix| {
            upper == prefix
                || upper
                    .strip_prefix(prefix)
                    .is_some_and(|rest| rest.len() == 1 && rest.as_bytes()[0].is_ascii_digit())
        });
    if reserved {
        format!("_{value}")
    } else {
        value
    }
}

pub(super) fn cleanup_temporary_files(directory: &Path) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with(".nons-download-") {
            let _ = std::fs::remove_file(entry.path()).inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("downloads.cleanup", error);
            });
        }
    }
}
