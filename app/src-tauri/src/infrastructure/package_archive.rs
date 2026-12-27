//! Shared safe archive/directory extraction, validation, and atomic move helpers
//! used by plugin and adapter installers.
use crate::model::AppResult;
use std::{
    fs,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};

pub(crate) const MAX_FILES: usize = 1024;
pub(crate) const MAX_BYTES: u64 = 64 * 1024 * 1024;

pub(crate) fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.is_symlink() || meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.is_symlink()
    }
}

pub(crate) fn safe_relative(path: &str) -> AppResult<PathBuf> {
    if path.is_empty()
        || path.len() > 512
        || path.contains(['\\', ':', '\0', '%', '?', '#'])
        || path
            .split('/')
            .any(|p| p.is_empty() || p == "." || p == ".." || p.ends_with(['.', ' ']))
        || Path::new(path)
            .components()
            .any(|p| !matches!(p, Component::Normal(_)))
    {
        return Err("包内资源路径无效".into());
    }
    Ok(PathBuf::from(path))
}

pub(crate) fn copy_directory(source: &Path, target: &Path, label: &str) -> AppResult<()> {
    let mut files = 0usize;
    let mut bytes = 0u64;
    for item in walkdir::WalkDir::new(source)
        .follow_links(false)
        .max_open(8)
    {
        let item = item.map_err(|e| e.to_string())?;
        if item.path() == source {
            continue;
        }
        let meta = fs::symlink_metadata(item.path()).map_err(|e| e.to_string())?;
        if is_link(&meta) {
            return Err(format!("{label}不允许链接"));
        }
        files += 1;
        bytes = bytes
            .checked_add(meta.len())
            .ok_or_else(|| format!("{label}过大"))?;
        if files > MAX_FILES || bytes > MAX_BYTES {
            return Err(format!("{label}超过文件数或容量上限"));
        }
        let relative = item
            .path()
            .strip_prefix(source)
            .map_err(|e| e.to_string())?
            .to_string_lossy()
            .replace('\\', "/");
        let destination = target.join(safe_relative(&relative)?);
        if meta.is_dir() {
            fs::create_dir_all(&destination).map_err(|e| e.to_string())?;
        } else if meta.is_file() {
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let mut input = fs::File::open(item.path())
                .map_err(|e| e.to_string())?
                .take(meta.len() + 1);
            let mut output = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(destination)
                .map_err(|e| e.to_string())?;
            if std::io::copy(&mut input, &mut output).map_err(|e| e.to_string())? != meta.len() {
                return Err("安装时源文件发生变化".into());
            }
        } else {
            return Err(format!("{label}包含非常规文件"));
        }
    }
    Ok(())
}

pub(crate) fn extract_zip(source: &Path, target: &Path, label: &str) -> AppResult<()> {
    let file = fs::File::open(source).map_err(|e| e.to_string())?;
    if file.metadata().map_err(|e| e.to_string())?.len() > MAX_BYTES {
        return Err("压缩包过大".into());
    }
    let mut zip = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    if zip.len() > MAX_FILES {
        return Err("压缩包文件数过多".into());
    }
    let mut total = 0u64;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
        if entry
            .unix_mode()
            .is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            return Err("压缩包不允许链接".into());
        }
        let name = entry.name().trim_end_matches('/');
        if name.is_empty() && entry.is_dir() {
            continue;
        }
        let normalized = name.replace('\\', "/");
        let destination = target.join(safe_relative(&normalized)?);
        total = total
            .checked_add(entry.size())
            .ok_or_else(|| format!("{label}过大"))?;
        if total > MAX_BYTES {
            return Err("压缩包解压容量过大".into());
        }
        if entry.is_dir() {
            fs::create_dir_all(destination).map_err(|e| e.to_string())?;
        } else {
            fs::create_dir_all(destination.parent().ok_or("文件路径无效")?)
                .map_err(|e| e.to_string())?;
            let expected = entry.size();
            let mut output = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(destination)
                .map_err(|e| e.to_string())?;
            let actual = std::io::copy(&mut (&mut entry).take(expected + 1), &mut output)
                .map_err(|e| e.to_string())?;
            if actual != expected {
                return Err("压缩包大小无效".into());
            }
            output.flush().map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Prefer atomic same-filesystem rename; fall back to bounded copy + remove only when needed.
pub(crate) fn move_directory(source: &Path, target: &Path, label: &str) -> AppResult<()> {
    if target.exists() {
        return Err(format!("目标{label}目录已存在"));
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    if fs::rename(source, target).is_ok() {
        return Ok(());
    }
    fs::create_dir_all(target).map_err(|e| e.to_string())?;
    if let Err(error) = copy_directory(source, target, label) {
        let _ = fs::remove_dir_all(target).inspect_err(|err| {
            crate::infrastructure::diagnostics::warn("package_archive.move_rollback", err);
        });
        return Err(error);
    }
    if let Err(error) = fs::remove_dir_all(source) {
        let _ = fs::remove_dir_all(target).inspect_err(|err| {
            crate::infrastructure::diagnostics::warn("package_archive.move_cleanup_rollback", err);
        });
        return Err(error.to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_traversal_and_special_relative_paths() {
        for bad in [
            "",
            "../evil",
            "/abs",
            "a\\b",
            "a:b",
            "a%2fb",
            "dir/trailing.",
            "dir/space ",
        ] {
            assert!(safe_relative(bad).is_err(), "expected error for {bad:?}");
        }
        assert_eq!(
            safe_relative("dist/adapter.component.wasm").unwrap(),
            PathBuf::from("dist/adapter.component.wasm")
        );
    }

    #[test]
    fn move_directory_moves_contents_atomically_or_via_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        let dst = dir.path().join("dst");
        fs::create_dir_all(src.join("nested")).unwrap();
        fs::write(src.join("nested/file.txt"), b"hello").unwrap();
        move_directory(&src, &dst, "测试包").unwrap();
        assert!(!src.exists());
        assert_eq!(fs::read(dst.join("nested/file.txt")).unwrap(), b"hello");
    }
}
