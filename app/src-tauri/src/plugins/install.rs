use super::manifest::{is_link, Manifest};
use crate::{infrastructure::package_archive, model::AppResult};
use std::{fs, path::Path};

pub fn install(source: &Path, staging: &Path) -> AppResult<Manifest> {
    fs::create_dir(staging).map_err(|e| e.to_string())?;
    let result = (|| {
        let meta = fs::symlink_metadata(source).map_err(|e| e.to_string())?;
        if is_link(&meta) {
            return Err("安装来源不允许链接".into());
        }
        if meta.is_dir() {
            package_archive::copy_directory(source, staging, "插件包")?;
        } else {
            package_archive::extract_zip(source, staging, "插件包")?;
        }
        Manifest::read(staging)
    })();
    if result.is_err() {
        let _ = (fs::remove_dir_all(staging)).inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("fs::remove_dir_all", error);
        });
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::{write::SimpleFileOptions, ZipWriter};
    fn archive(path: &Path, files: &[(&str, &[u8])]) {
        let mut zip = ZipWriter::new(fs::File::create(path).unwrap());
        for (name, value) in files {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(value).unwrap();
        }
        zip.finish().unwrap();
    }
    #[test]
    fn directory_and_zip_install_validate_the_same_package() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        fs::create_dir(&source).unwrap();
        let manifest = br#"{"id":"sample","name":"Sample","version":"1.0.0","frontend":"ui.mjs","permissions":["ui"],"engines":{"app":"^2.0.0","pluginApi":"^3.0.0","uiApi":"^3.0.0"}}"#;
        fs::write(source.join("manifest.json"), manifest).unwrap();
        fs::write(source.join("ui.mjs"), b"export const View=()=>null;").unwrap();
        assert_eq!(
            install(&source, &temp.path().join("copy")).unwrap().id,
            "sample"
        );
        let zip = temp.path().join("plugin.zip");
        archive(
            &zip,
            &[
                ("manifest.json", manifest),
                ("ui.mjs", b"export const View=()=>null;"),
            ],
        );
        assert_eq!(
            install(&zip, &temp.path().join("unzip")).unwrap().id,
            "sample"
        );
    }
    #[test]
    fn zip_traversal_missing_entries_and_bombs_leave_no_staging_files() {
        let temp = tempfile::tempdir().unwrap();
        let zip = temp.path().join("plugin.zip");
        let staging = temp.path().join("staging");
        archive(&zip, &[("../escape", b"bad")]);
        assert!(install(&zip, &staging).is_err());
        assert!(!temp.path().join("escape").exists());
        assert!(!staging.exists());
        archive(&zip, &[("ui.mjs", b"bad")]);
        assert!(install(&zip, &staging).is_err());
        assert!(!staging.exists());
        let oversized = vec![0; (package_archive::MAX_BYTES + 1) as usize];
        archive(&zip, &[("assets/bomb", &oversized)]);
        assert!(install(&zip, &staging).is_err());
        assert!(!staging.exists());
    }
}
