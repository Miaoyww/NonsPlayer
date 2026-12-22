//! A portable marker selects executable-relative storage before any WebView is created.
use crate::model::AppResult;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use tauri::Manager;

static PORTABLE_DATA: OnceLock<Option<PathBuf>> = OnceLock::new();

#[cfg(any(windows, test))]
fn portable_data(executable: &Path) -> std::io::Result<Option<PathBuf>> {
    let directory = executable
        .parent()
        .ok_or_else(|| std::io::Error::other("程序目录不可用"))?;
    match std::fs::metadata(directory.join("portable.flag")) {
        Ok(marker) if marker.is_file() => Ok(Some(directory.join("data"))),
        Ok(_) => Err(std::io::Error::other("portable.flag 必须是文件")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) fn initialize() -> std::io::Result<()> {
    #[cfg(windows)]
    let data = match crate::performance::root() {
        Some(root) => Some(root.join("data")),
        None => portable_data(&std::env::current_exe()?)?,
    };
    #[cfg(not(windows))]
    let data: Option<PathBuf> = None;
    if let Some(data) = &data {
        for child in ["cache", "temp", "credentials", "webview"] {
            std::fs::create_dir_all(data.join(child))?;
        }
        // Fail explicitly on a read-only program directory, without falling back to AppData.
        tempfile::NamedTempFile::new_in(data)?;
    }
    PORTABLE_DATA
        .set(data)
        .inspect_err(|_| {
            crate::infrastructure::diagnostics::warn(
                "directories.initialize",
                "data directory was already initialized",
            );
        })
        .map_err(|_| std::io::Error::other("数据目录已初始化"))
}

pub(crate) fn portable() -> Option<&'static Path> {
    PORTABLE_DATA.get().and_then(Option::as_deref)
}

pub(crate) fn temporary() -> PathBuf {
    if let Some(data) = portable() {
        return data.join("temp");
    }
    #[cfg(target_os = "linux")]
    {
        return absolute_env("XDG_RUNTIME_DIR")
            .map(|path| path.join("Nons"))
            .and_then(create_directory)
            .or_else(|| {
                absolute_env("XDG_CACHE_HOME")
                    .map(|path| path.join("Nons").join("tmp"))
                    .and_then(create_directory)
            })
            .unwrap_or_else(std::env::temp_dir);
    }
    #[cfg(not(target_os = "linux"))]
    {
        std::env::temp_dir()
    }
}

pub(crate) fn log_directory<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> AppResult<PathBuf> {
    if let Some(data) = portable() {
        return Ok(data.join("logs"));
    }
    #[cfg(target_os = "linux")]
    {
        let state = absolute_env("XDG_STATE_HOME").or_else(|| {
            app.path()
                .home_dir()
                .ok()
                .map(|home| home.join(".local/state"))
        });
        if let Some(path) =
            state.and_then(|state| create_directory(state.join("Nons").join("logs")))
        {
            return Ok(path);
        }
    }
    app.path().app_log_dir().map_err(|error| error.to_string())
}

pub(crate) fn download_directory<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    fallback: &Path,
) -> PathBuf {
    #[cfg(target_os = "android")]
    {
        let _ = app;
        return fallback.join("downloads");
    }
    #[cfg(not(target_os = "android"))]
    app.path()
        .audio_dir()
        .ok()
        .map(|path| path.join("Nons"))
        .and_then(create_directory)
        .or_else(|| {
            app.path()
                .home_dir()
                .ok()
                .map(|path| path.join("Music").join("Nons"))
                .and_then(create_directory)
        })
        .unwrap_or_else(|| fallback.join("downloads"))
}

pub(crate) fn download_temporary_directory(data: &Path, cache: &Path) -> PathBuf {
    #[cfg(target_os = "linux")]
    {
        if let Some(path) = absolute_env("XDG_RUNTIME_DIR")
            .map(|path| path.join("Nons").join("downloads"))
            .and_then(create_directory)
        {
            return path;
        }
        return create_directory(cache.join("tmp").join("downloads"))
            .or_else(|| create_directory(data.join("temp").join("downloads")))
            .unwrap_or_else(|| data.join("temp").join("downloads"));
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = cache;
        data.join("temp").join("downloads")
    }
}

#[cfg(target_os = "linux")]
fn absolute_env(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

fn create_directory(path: PathBuf) -> Option<PathBuf> {
    std::fs::create_dir_all(&path).ok().map(|()| path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marker_selects_program_directory_only() {
        let folder = tempfile::tempdir().unwrap();
        let executable = folder.path().join("Nons.exe");
        assert_eq!(portable_data(&executable).unwrap(), None);
        std::fs::write(folder.path().join("portable.flag"), b"").unwrap();
        assert_eq!(
            portable_data(&executable).unwrap(),
            Some(folder.path().join("data"))
        );
    }

    #[test]
    fn invalid_marker_does_not_fall_back() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::create_dir(folder.path().join("portable.flag")).unwrap();
        assert!(portable_data(&folder.path().join("Nons.exe")).is_err());
    }
}
