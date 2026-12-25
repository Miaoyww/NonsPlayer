use super::*;

pub(super) async fn fetch(
    http: &Http,
    raw: &str,
    artifact: bool,
    timeout: Duration,
) -> AppResult<reqwest::Response> {
    let mut url = secure_url(raw)?;
    for hop in 0..=5 {
        if artifact {
            release_url(url.as_str(), hop > 0)?;
        }
        let response = http
            .client(&url)
            .get(url.clone())
            .timeout(timeout)
            .header(reqwest::header::ACCEPT_ENCODING, "identity")
            .send()
            .await
            .map_err(|error| network_error(error, artifact))?;
        if response.status().is_redirection() {
            let location = response
                .headers()
                .get(reqwest::header::LOCATION)
                .ok_or("下载跳转缺少目标地址")?
                .to_str()
                .map_err(|_| "下载跳转地址无效")?;
            url = url.join(location).map_err(|_| "下载跳转地址无效")?;
            continue;
        }
        if response.status() != reqwest::StatusCode::OK {
            return Err(http_error(response.status().as_u16(), artifact));
        }
        return Ok(response);
    }
    Err("下载跳转次数超过上限".into())
}
pub(super) async fn download_once(
    http: &Http,
    url: &str,
    artifact: &Artifact,
) -> AppResult<tempfile::TempPath> {
    tokio::time::timeout(DOWNLOAD_TIMEOUT, async {
        let response = fetch(http, url, true, DOWNLOAD_TIMEOUT).await?;
        download_response(response, artifact).await
    })
    .await
    .map_err(|_| "安装包下载超时，请重试".to_owned())?
}
pub(super) async fn download_artifact(
    http: &Http,
    artifact: &Artifact,
) -> AppResult<tempfile::TempPath> {
    artifact.validate()?;
    let error = match download_once(http, &artifact.url, artifact).await {
        Ok(path) => return Ok(path),
        Err(error) => error,
    };
    crate::infrastructure::diagnostics::warn("extension_store.download", &error);
    let mut last_error = error;
    for url in &artifact.fallbacks {
        match download_once(http, url, artifact).await {
            Ok(path) => {
                crate::infrastructure::diagnostics::warn(
                    "extension_store.download.github_fallback",
                    format!("{last_error}; 已改用 GitHub Release：{url}"),
                );
                return Ok(path);
            }
            Err(error) => {
                crate::infrastructure::diagnostics::warn(
                    "extension_store.download.fallback",
                    &error,
                );
                last_error = error;
            }
        }
    }
    Err(last_error)
}
pub(super) async fn download_response(
    mut response: reqwest::Response,
    artifact: &Artifact,
) -> AppResult<tempfile::TempPath> {
    artifact.validate()?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(http_error(response.status().as_u16(), true));
    }
    let expected = artifact.size()?;
    if response
        .content_length()
        .is_some_and(|size| size != expected)
    {
        return Err("安装包长度与目录声明不符".into());
    }
    let temp = blocking(|| {
        tempfile::NamedTempFile::new().map_err(|error| local_error("创建安装临时文件失败", error))
    })
    .await?;
    let (file, path) = temp.into_parts();
    let mut file = tokio::fs::File::from_std(file);
    let mut size = 0;
    let mut hash = Sha256::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| network_error(error, true))?
    {
        checked_size(&mut size, chunk.len(), expected)?;
        hash.update(&chunk);
        file.write_all(&chunk)
            .await
            .map_err(|error| local_error("写入安装临时包失败", error))?;
    }
    verify_digest(size, &hex::encode(hash.finalize()), artifact)?;
    file.flush()
        .await
        .map_err(|error| local_error("保存安装临时包失败", error))?;
    drop(file);
    Ok(path)
}
pub(super) fn http_error(status: u16, artifact: bool) -> String {
    let resource = if artifact {
        "安装包"
    } else {
        "商店索引"
    };
    format!("{resource}暂不可用（HTTP {status}）")
}

pub(super) fn network_error(error: reqwest::Error, artifact: bool) -> String {
    crate::infrastructure::diagnostics::warn("extension_store.network", &error);
    let resource = if artifact {
        "安装包"
    } else {
        "商店索引"
    };
    if error.is_timeout() {
        format!("{resource}请求超时，请重试")
    } else if error.is_connect() {
        format!("无法连接{resource}服务器，请检查网络后重试")
    } else {
        format!("{resource}下载失败，请重试")
    }
}
pub(super) fn local_error(message: &str, error: std::io::Error) -> String {
    crate::infrastructure::diagnostics::warn("extension_store.file", error);
    message.to_owned()
}
pub(super) fn checked_size(size: &mut u64, chunk: usize, expected: u64) -> AppResult<()> {
    *size = size.checked_add(chunk as u64).ok_or("安装包大小溢出")?;
    if *size > expected || *size > PACKAGE_BYTES {
        return Err("安装包超过声明大小".into());
    }
    Ok(())
}
pub(super) fn verify_digest(size: u64, digest: &str, artifact: &Artifact) -> AppResult<()> {
    if size != artifact.size()? || !digest.eq_ignore_ascii_case(&artifact.sha256) {
        return Err("安装包大小或 SHA256 校验失败".into());
    }
    Ok(())
}
pub(super) fn verify_file(path: &Path, artifact: &Artifact) -> AppResult<()> {
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|error| local_error("安装临时包不存在或不可读", error))?;
    if crate::plugins::manifest::is_link(&metadata)
        || !metadata.is_file()
        || metadata.len() != artifact.size()?
    {
        return Err("安装临时包已变化，请重新准备".into());
    }
    let mut file =
        std::fs::File::open(path).map_err(|error| local_error("安装临时包不可读", error))?;
    let mut hash = Sha256::new();
    let mut size = 0;
    let mut bytes = [0; 65536];
    loop {
        let count = file
            .read(&mut bytes)
            .map_err(|error| local_error("读取安装临时包失败", error))?;
        if count == 0 {
            break;
        }
        checked_size(&mut size, count, artifact.size()?)?;
        hash.update(&bytes[..count]);
    }
    verify_digest(size, &hex::encode(hash.finalize()), artifact)
}
pub(super) fn verify_identity(
    id: &str,
    version: &str,
    actual_id: &str,
    actual_version: &str,
) -> AppResult<()> {
    if id != actual_id || version != actual_version {
        return Err("安装包标识或版本与商店条目不符".into());
    }
    Ok(())
}

pub(super) fn verify_attribution(
    expected_repository: &str,
    expected_authors: &[AdapterAuthor],
    actual_repository: Option<&str>,
    actual_authors: &[AdapterAuthor],
) -> AppResult<()> {
    let same_repository = actual_repository
        .and_then(normalized_repository)
        .zip(normalized_repository(expected_repository))
        .is_some_and(|(actual, expected)| actual == expected);
    if !same_repository || author_names(expected_authors) != author_names(actual_authors) {
        return Err("安装包声明的代码仓库或作者与商店条目不符".into());
    }
    Ok(())
}
pub(super) async fn blocking<T: Send + 'static>(
    task: impl FnOnce() -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    tauri::async_runtime::spawn_blocking(task)
        .await
        .map_err(|e| e.to_string())?
}
