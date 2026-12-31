//! Independent, rebuildable resources. Library assets and user data are never traversed.
use crate::model::AppResult;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tauri::State;
#[cfg(not(target_os = "android"))]
use tauri_plugin_opener::OpenerExt;

#[derive(Default, Serialize, specta::Type)]
#[serde(rename = "OtherCacheUsage", rename_all = "camelCase")]
pub(crate) struct Usage {
    pub(crate) used_bytes: u64,
    pub(crate) entries: u64,
}

#[derive(Serialize, specta::Type)]
#[serde(rename = "OtherCacheStatus", rename_all = "camelCase")]
pub(crate) struct Status {
    covers: Usage,
    collections: Usage,
    metadata: Usage,
    waveforms: Usage,
    loudness: Usage,
    compiled: Usage,
    logs: Usage,
}

#[derive(Deserialize, specta::Type)]
#[serde(rename = "OtherCacheKind", rename_all = "camelCase")]
pub(crate) enum Kind {
    Covers,
    Collections,
    Metadata,
    Waveforms,
    Loudness,
    Compiled,
    Logs,
}

fn logs_directory(app: &tauri::AppHandle) -> AppResult<PathBuf> {
    super::directories::log_directory(app)
}

#[tauri::command]
pub(crate) async fn list_log_files(
    app: tauri::AppHandle,
) -> AppResult<Vec<super::diagnostics::LogFileEntry>> {
    let directory = logs_directory(&app)?;
    tauri::async_runtime::spawn_blocking(move || super::diagnostics::list_files(&directory))
        .await
        .map_err(|error| error.to_string())?
}

#[cfg(windows)]
fn clipboard_file_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        raw.into_owned()
    }
}

#[cfg(all(not(target_os = "android"), not(windows)))]
fn clipboard_file_path(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

#[tauri::command]
pub(crate) async fn copy_log_file(app: tauri::AppHandle, name: String) -> AppResult<()> {
    #[cfg(target_os = "android")]
    {
        let _ = (app, name);
        return Err("Android 不支持直接复制日志文件".into());
    }
    #[cfg(not(target_os = "android"))]
    {
        let directory = logs_directory(&app)?;
        tauri::async_runtime::spawn_blocking(move || -> AppResult<()> {
            let path = super::diagnostics::resolve_owned_file(&directory, &name)?;
            let target = clipboard_file_path(&path);
            #[cfg(windows)]
            {
                let _clip = clipboard_win::Clipboard::new_attempts(10)
                    .map_err(|error| format!("访问剪贴板失败：{error}"))?;
                clipboard_win::raw::set_file_list_with(&[target], clipboard_win::options::DoClear)
                    .map_err(|error| format!("复制日志文件失败：{error}"))?;
            }
            #[cfg(not(windows))]
            {
                use clipboard_rs::Clipboard;
                let context = clipboard_rs::ClipboardContext::new()
                    .map_err(|error| format!("访问剪贴板失败：{error}"))?;
                context
                    .set_files(vec![target])
                    .map_err(|error| format!("复制日志文件失败：{error}"))?;
            }
            Ok(())
        })
        .await
        .map_err(|error| error.to_string())?
    }
}

#[tauri::command]
pub(crate) async fn open_logs_folder(app: tauri::AppHandle) -> AppResult<()> {
    #[cfg(target_os = "android")]
    {
        let _ = app;
        return Err("Android 不支持直接打开日志目录".into());
    }
    #[cfg(not(target_os = "android"))]
    {
        let directory = logs_directory(&app)?;
        tauri::async_runtime::spawn_blocking(move || {
            std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
            app.opener()
                .open_path(directory.to_string_lossy(), None::<&str>)
                .map_err(|error| error.to_string())
        })
        .await
        .map_err(|error| error.to_string())?
    }
}

#[tauri::command]
pub(crate) async fn other_cache_status(
    app: tauri::AppHandle,
    backend: State<'_, crate::Backend>,
    plugins: State<'_, std::sync::Arc<crate::plugins::PluginManager>>,
) -> AppResult<Status> {
    let covers = backend.online_covers.status().await?;
    let collections = match &backend.music.collections {
        Some(collections) => collections
            .cache_status()
            .await
            .map_err(|error| error.to_string())?,
        None => Usage::default(),
    };
    let metadata = plugins.music_cache_status().await?;
    let waveforms_service = backend.waveforms.clone();
    let loudness_service = backend.loudness.clone();
    let directory = logs_directory(&app)?;
    let (waveforms, loudness, compiled, logs) =
        tauri::async_runtime::spawn_blocking(move || -> AppResult<_> {
            Ok((
                waveforms_service.usage()?,
                loudness_service.usage()?,
                super::wasm_runtime::compilation_cache_status()?,
                super::diagnostics::cache_status(&directory)?,
            ))
        })
        .await
        .map_err(|error| error.to_string())??;
    Ok(Status {
        covers,
        collections,
        metadata,
        waveforms,
        loudness,
        compiled,
        logs,
    })
}

#[tauri::command]
pub(crate) async fn clear_other_cache(
    kind: Kind,
    app: tauri::AppHandle,
    backend: State<'_, crate::Backend>,
    plugins: State<'_, std::sync::Arc<crate::plugins::PluginManager>>,
) -> AppResult<()> {
    match kind {
        Kind::Covers => {
            backend.online_covers.clear().await?;
            backend.music.adapters.clear_cover_handles();
        }
        Kind::Collections => {
            if let Some(collections) = &backend.music.collections {
                collections
                    .clear_cache()
                    .await
                    .map_err(|error| error.to_string())?;
            }
        }
        Kind::Metadata => plugins.clear_music_cache().await,
        Kind::Waveforms => {
            let waveforms = backend.waveforms.clone();
            tauri::async_runtime::spawn_blocking(move || waveforms.clear_cache())
                .await
                .map_err(|error| error.to_string())??;
        }
        Kind::Loudness => {
            let loudness = backend.loudness.clone();
            tauri::async_runtime::spawn_blocking(move || loudness.clear_cache())
                .await
                .map_err(|error| error.to_string())??;
        }
        Kind::Compiled => {
            tauri::async_runtime::spawn_blocking(super::wasm_runtime::clear_compilation_cache)
                .await
                .map_err(|error| error.to_string())??;
        }
        Kind::Logs => {
            let directory = logs_directory(&app)?;
            tauri::async_runtime::spawn_blocking(move || {
                super::diagnostics::clear_cache(&directory)
            })
            .await
            .map_err(|error| error.to_string())??;
        }
    }
    Ok(())
}

pub(super) fn is_link(metadata: &std::fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

// Walk only a host-selected resource directory, never links or reparse points.
pub(crate) fn resource_files(directory: &Path, recursive: bool) -> AppResult<Vec<PathBuf>> {
    let metadata = match std::fs::symlink_metadata(directory) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(error) => return Err(error.to_string()),
    };
    if is_link(&metadata) || !metadata.is_dir() {
        return Err("缓存目录不可用或包含目录链接".into());
    }
    let root = directory
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let mut files = Vec::new();
    let walk = walkdir::WalkDir::new(&root)
        .min_depth(1)
        .max_depth(if recursive { usize::MAX } else { 1 })
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            std::fs::symlink_metadata(entry.path())
                .map(|metadata| !is_link(&metadata))
                .unwrap_or(true)
        });
    for entry in walk {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error)
                if error
                    .io_error()
                    .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
            {
                continue
            }
            Err(error) => return Err(error.to_string()),
        };
        if !entry.file_type().is_file() {
            continue;
        }
        checked_resource(&root, entry.path())?;
        files.push(entry.into_path());
    }
    Ok(files)
}

pub(crate) fn checked_resource(directory: &Path, file: &Path) -> AppResult<()> {
    let metadata = match std::fs::symlink_metadata(file) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.to_string()),
    };
    if is_link(&metadata) || !metadata.is_file() {
        return Err("缓存文件不是普通文件".into());
    }
    let root = directory
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let target = match file.canonicalize() {
        Ok(target) => target,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.to_string()),
    };
    if !target.starts_with(root) {
        return Err("缓存文件超出专属目录".into());
    }
    Ok(())
}

pub(crate) fn file_usage(files: &[PathBuf]) -> AppResult<Usage> {
    let mut usage = Usage::default();
    for file in files {
        match std::fs::symlink_metadata(file) {
            Ok(metadata) if metadata.is_file() && !is_link(&metadata) => {
                usage.used_bytes = usage.used_bytes.saturating_add(metadata.len());
                usage.entries += 1;
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(usage)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resource_scan_keeps_other_directories_and_rejects_outside_files() {
        let root = tempfile::tempdir().unwrap();
        let cache = root.path().join("cache");
        std::fs::create_dir(&cache).unwrap();
        std::fs::write(cache.join("compiled"), [1, 2, 3]).unwrap();
        let outside = root.path().join("music.flac");
        std::fs::write(&outside, [4, 5]).unwrap();
        let files = resource_files(&cache, true).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(file_usage(&files).unwrap().used_bytes, 3);
        assert!(checked_resource(&cache, &outside).is_err());
        assert!(outside.exists());
    }

    #[cfg(unix)]
    #[test]
    fn resource_scan_never_follows_links() {
        let root = tempfile::tempdir().unwrap();
        let cache = root.path().join("cache");
        std::fs::create_dir(&cache).unwrap();
        let outside = root.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("music"), [1]).unwrap();
        std::os::unix::fs::symlink(&outside, cache.join("link")).unwrap();
        assert!(resource_files(&cache, true).unwrap().is_empty());
        assert!(resource_files(&cache.join("link"), true).is_err());
    }
}
