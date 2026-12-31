//! Session files share the plugin's bounded rotation; expired sessions are removed at startup.
use std::{
    fs, io,
    path::Path,
    sync::LazyLock,
    time::{Duration, SystemTime},
};
use time::OffsetDateTime;

static OWNED: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"^(?:[0-9]{4}-[0-9]{2}-[0-9]{2}_[0-9]{2}-[0-9]{2}-[0-9]{2}-[0-9]+(?:-[0-9]+)?(?:_[0-9_-]+)?|nons(?:_[0-9_-]+)?)\.log(?:\.bak)?$").unwrap()
});

fn owned_files(directory: &Path) -> crate::model::AppResult<Vec<std::path::PathBuf>> {
    Ok(
        crate::infrastructure::other_cache::resource_files(directory, false)?
            .into_iter()
            .filter(|path| {
                path.file_name()
                    .is_some_and(|name| OWNED.is_match(&name.to_string_lossy()))
            })
            .collect(),
    )
}

pub(super) fn cache_status(
    directory: &Path,
) -> crate::model::AppResult<crate::infrastructure::other_cache::Usage> {
    crate::infrastructure::other_cache::file_usage(&owned_files(directory)?)
}

#[derive(serde::Serialize, specta::Type, Debug, Clone, PartialEq, Eq)]
#[serde(rename = "LogFileEntry", rename_all = "camelCase")]
pub(crate) struct LogFileEntry {
    pub(crate) name: String,
    pub(crate) size_bytes: u64,
    pub(crate) modified_ms: Option<i64>,
    pub(crate) active: bool,
}

fn canonical_active(active: Option<&Path>) -> crate::model::AppResult<Option<std::path::PathBuf>> {
    match active.map(Path::canonicalize).transpose() {
        Ok(active) => Ok(active),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

pub(super) fn list_files(
    directory: &Path,
    active: Option<&Path>,
) -> crate::model::AppResult<Vec<LogFileEntry>> {
    let active = canonical_active(active)?;
    let mut entries = Vec::new();
    for file in owned_files(directory)? {
        let Some(name) = file
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
        else {
            continue;
        };
        let metadata = match fs::symlink_metadata(&file) {
            Ok(metadata)
                if metadata.is_file()
                    && !crate::infrastructure::other_cache::is_link(&metadata) =>
            {
                metadata
            }
            Ok(_) => continue,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.to_string()),
        };
        let modified_ms = metadata.modified().ok().and_then(|time| {
            time.duration_since(SystemTime::UNIX_EPOCH)
                .ok()
                .and_then(|duration| i64::try_from(duration.as_millis()).ok())
        });
        entries.push(LogFileEntry {
            name,
            size_bytes: metadata.len(),
            modified_ms,
            active: active.as_ref().is_some_and(|active| active == &file),
        });
    }
    entries.sort_by(|a, b| {
        b.active
            .cmp(&a.active)
            .then_with(|| b.modified_ms.cmp(&a.modified_ms))
            .then_with(|| b.name.cmp(&a.name))
    });
    Ok(entries)
}

pub(super) fn resolve_owned_file(
    directory: &Path,
    name: &str,
) -> crate::model::AppResult<std::path::PathBuf> {
    if name.is_empty()
        || name.contains(['/', '\\'])
        || name == "."
        || name == ".."
        || !OWNED.is_match(name)
    {
        return Err("无效的日志文件名".into());
    }
    let root = directory
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let candidate = root.join(name);
    let metadata = match fs::symlink_metadata(&candidate) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err("日志文件不存在".into());
        }
        Err(error) => return Err(error.to_string()),
    };
    if crate::infrastructure::other_cache::is_link(&metadata) || !metadata.is_file() {
        return Err("日志文件不可用".into());
    }
    crate::infrastructure::other_cache::checked_resource(&root, &candidate)?;
    let target = candidate
        .canonicalize()
        .map_err(|error| error.to_string())?;
    if !target.starts_with(&root) {
        return Err("日志文件超出日志目录".into());
    }
    Ok(target)
}

pub(super) fn clear_cache(directory: &Path, active: Option<&Path>) -> crate::model::AppResult<()> {
    let active = canonical_active(active)?;
    for file in owned_files(directory)? {
        crate::infrastructure::other_cache::checked_resource(directory, &file)?;
        let result = if active.as_ref().is_some_and(|active| active == &file) {
            // Keep the logger's open file handle valid and ready for the next append.
            fs::OpenOptions::new()
                .write(true)
                .open(&file)
                .and_then(|file| file.set_len(0))
        } else {
            fs::remove_file(&file)
        };
        match result {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(())
}

pub(super) fn timestamp(now: OffsetDateTime) -> String {
    format!(
        "{} {:02}:{:02}:{:02}.{:03} {}",
        now.date(),
        now.hour(),
        now.minute(),
        now.second(),
        now.millisecond(),
        now.offset()
    )
}

pub(super) fn reserve(directory: &Path, now: OffsetDateTime, pid: u32) -> io::Result<String> {
    fs::create_dir_all(directory)?;
    let base = format!(
        "{}_{:02}-{:02}-{:02}-{pid}",
        now.date(),
        now.hour(),
        now.minute(),
        now.second()
    );
    for collision in 0.. {
        let name = if collision == 0 {
            base.clone()
        } else {
            format!("{base}-{collision}")
        };
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(directory.join(format!("{name}.log")))
        {
            Ok(_) => return Ok(name),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    unreachable!()
}

pub(super) fn prune(directory: &Path, now: SystemTime) -> io::Result<()> {
    let mut first_error = None;
    for entry in fs::read_dir(directory)? {
        let result = (|| -> io::Result<()> {
            let entry = entry?;
            if !entry.file_type()?.is_file()
                || !OWNED.is_match(&entry.file_name().to_string_lossy())
            {
                return Ok(());
            }
            if now
                .duration_since(entry.metadata()?.modified()?)
                .unwrap_or_default()
                > Duration::from_secs(7 * 24 * 60 * 60)
            {
                fs::remove_file(entry.path())?;
            }
            Ok(())
        })();
        if let Err(error) = result {
            first_error.get_or_insert(error);
        }
    }
    first_error.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clear_logs_removes_owned_history_and_current_session_can_keep_appending() {
        use std::io::Write;
        let directory = tempfile::tempdir().unwrap();
        let active = directory.path().join("2026-10-26_12-00-00-123.log");
        let history = directory.path().join("2026-10-25_12-00-00-123.log");
        let rotation = directory
            .path()
            .join("2026-10-26_12-00-00-123_2026-10-26_12-05-00.log");
        let unrelated = directory.path().join("notes.log");
        let mut writer = fs::OpenOptions::new()
            .create_new(true)
            .append(true)
            .open(&active)
            .unwrap();
        writer.write_all(b"old current").unwrap();
        fs::write(&history, "history").unwrap();
        fs::write(&rotation, "rotation").unwrap();
        fs::write(&unrelated, "notes").unwrap();
        assert_eq!(cache_status(directory.path()).unwrap().entries, 3);
        clear_cache(directory.path(), Some(&active)).unwrap();
        assert!(!history.exists());
        assert!(!rotation.exists());
        assert_eq!(fs::read(&active).unwrap().len(), 0);
        writer.write_all(b"new event").unwrap();
        writer.flush().unwrap();
        assert_eq!(fs::read_to_string(&active).unwrap(), "new event");
        assert_eq!(fs::read_to_string(&unrelated).unwrap(), "notes");
        assert_eq!(cache_status(directory.path()).unwrap().used_bytes, 9);
    }
    #[test]
    fn every_launch_reserves_a_separate_local_time_file() {
        let dir = tempfile::tempdir().unwrap();
        let utc = OffsetDateTime::from_unix_timestamp(1792217935).unwrap();
        let now = utc.to_offset(time::UtcOffset::from_hms(8, 0, 0).unwrap());
        let first = reserve(dir.path(), now, 123).unwrap();
        fs::write(dir.path().join(format!("{first}.log")), "previous session").unwrap();
        let second = reserve(dir.path(), now, 123).unwrap();
        assert_ne!(first, second);
        assert_eq!(first, "2026-10-17_14-18-55-123");
        assert_eq!(
            fs::read_to_string(dir.path().join(format!("{first}.log"))).unwrap(),
            "previous session"
        );
        assert!(timestamp(now).starts_with("2026-10-17 14:18:55.000 +08:00"));
    }
    #[test]
    fn retention_removes_only_owned_logs_older_than_seven_days() {
        let dir = tempfile::tempdir().unwrap();
        let now = SystemTime::now();
        let old = now - Duration::from_secs(8 * 86400);
        for name in [
            "2026-10-17_14-18-55-123.log",
            "2026-10-17_14-18-55-123_2026-10-17_14-19-00.log",
            "nons.log",
            "notes.log",
        ] {
            let file = fs::File::create(dir.path().join(name)).unwrap();
            file.set_modified(old).unwrap();
        }
        let recent = reserve(dir.path(), OffsetDateTime::now_utc(), 456).unwrap();
        prune(dir.path(), now).unwrap();
        assert!(dir.path().join(format!("{recent}.log")).exists());
        assert!(dir.path().join("notes.log").exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn list_files_returns_owned_metadata_sorted_with_active_first() {
        let dir = tempfile::tempdir().unwrap();
        let active = dir.path().join("2026-10-26_12-00-00-123.log");
        let newer = dir.path().join("2026-10-26_13-00-00-456.log");
        let older = dir.path().join("2026-10-25_12-00-00-123.log");
        let unrelated = dir.path().join("notes.log");
        let now = SystemTime::now();
        let f_active = fs::File::create(&active).unwrap();
        f_active.set_len(12).unwrap();
        f_active
            .set_modified(now - Duration::from_secs(60))
            .unwrap();
        let f_newer = fs::File::create(&newer).unwrap();
        f_newer.set_len(345).unwrap();
        f_newer.set_modified(now).unwrap();
        let f_older = fs::File::create(&older).unwrap();
        f_older.set_len(6).unwrap();
        f_older
            .set_modified(now - Duration::from_secs(3600))
            .unwrap();
        fs::write(&unrelated, "ignored").unwrap();

        let entries = list_files(dir.path(), Some(&active)).unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].name, "2026-10-26_12-00-00-123.log");
        assert!(entries[0].active);
        assert_eq!(entries[0].size_bytes, 12);
        assert_eq!(entries[1].name, "2026-10-26_13-00-00-456.log");
        assert!(!entries[1].active);
        assert_eq!(entries[1].size_bytes, 345);
        assert_eq!(entries[2].name, "2026-10-25_12-00-00-123.log");
        assert!(!entries[2].active);
        assert_eq!(entries[2].size_bytes, 6);
        assert!(entries.iter().all(|entry| entry.modified_ms.is_some()));
    }

    #[test]
    fn resolve_owned_file_accepts_owned_logs_and_rejects_traversal_or_unrelated() {
        let dir = tempfile::tempdir().unwrap();
        let valid = dir.path().join("2026-10-26_12-00-00-123.log");
        let unrelated = dir.path().join("notes.log");
        fs::write(&valid, "log").unwrap();
        fs::write(&unrelated, "notes").unwrap();
        assert_eq!(
            resolve_owned_file(dir.path(), "2026-10-26_12-00-00-123.log").unwrap(),
            valid.canonicalize().unwrap()
        );
        for bad in [
            "",
            ".",
            "..",
            "../2026-10-26_12-00-00-123.log",
            "sub/2026-10-26_12-00-00-123.log",
            "sub\\2026-10-26_12-00-00-123.log",
            "notes.log",
            "2099-01-01_00-00-00-1.log",
        ] {
            assert!(resolve_owned_file(dir.path(), bad).is_err(), "{bad}");
        }
    }
}
