//! Shared streaming HTTP downloader writing to `.part` files with fallback URL
//! rotation, size/content validation, cancellation cleanup, and atomic commit.

use crate::infrastructure::http::{self, Http};
use reqwest::header::{self, HeaderName, HeaderValue};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

const MAX_HEADERS: usize = 32;
const HEAD_BYTES: usize = 16;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);

/// RAII guard that removes an uncommitted `.part` file when dropped (including on task abort).
pub(crate) struct PartFileGuard(Option<PathBuf>);

impl PartFileGuard {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self(Some(path))
    }

    /// Disarms the guard after the `.part` file has been committed or explicitly removed.
    pub(crate) fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for PartFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            if let Err(error) = std::fs::remove_file(&path) {
                if error.kind() != std::io::ErrorKind::NotFound {
                    crate::infrastructure::diagnostics::warn("transfer.part_cleanup", error);
                }
            }
        }
    }
}

/// Configuration for a single `.part` HTTP streaming download.
pub(crate) struct DownloadOptions<'a> {
    pub headers: &'a [(String, String)],
    pub max_bytes: u64,
    pub connect_timeout: Duration,
    pub chunk_timeout: Duration,
    pub max_network_wait: Option<Duration>,
    pub follow_redirects: bool,
    pub require_exact_length: bool,
    pub cancel: Option<&'a CancellationToken>,
    pub allow: Option<&'a (dyn Fn() -> bool + Send + Sync)>,
    pub log_target: &'static str,
}

/// Metadata collected while streaming a download to disk.
#[derive(Clone, Debug)]
pub(crate) struct DownloadStats {
    pub bytes: u64,
    pub total: Option<u64>,
    pub content_type: String,
    pub final_url: url::Url,
    pub head: Vec<u8>,
}

/// Error classification used to decide whether fallback URLs should be attempted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TransferError {
    Cancelled,
    Retryable(String),
    Fatal(String),
}

impl TransferError {
    pub(crate) fn message(self) -> String {
        match self {
            Self::Cancelled => "下载已取消".to_owned(),
            Self::Retryable(message) | Self::Fatal(message) => message,
        }
    }
}

/// Streams a single URL into `part_path`, fsyncing before returning and cleaning up on failure.
pub(crate) async fn download_to_part(
    http: &Http,
    url: &str,
    part_path: &Path,
    options: &DownloadOptions<'_>,
    mut on_progress: impl FnMut(u64, Option<u64>) + Send,
) -> Result<DownloadStats, TransferError> {
    if is_cancelled(options.cancel) {
        return Err(TransferError::Cancelled);
    }
    if options.allow.is_some_and(|check| !check()) {
        return Err(TransferError::Fatal("下载资源授权已失效".into()));
    }
    if options.headers.len() > MAX_HEADERS {
        return Err(TransferError::Fatal("下载请求头过多".into()));
    }
    let parsed = http::checked_url(url).map_err(TransferError::Fatal)?;
    let client = http.client_with_redirects(&parsed, options.follow_redirects);
    let mut request = client
        .get(parsed)
        .header(header::ACCEPT_ENCODING, "identity")
        .timeout(Duration::from_secs(24 * 60 * 60));
    for (name, value) in options.headers {
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| TransferError::Fatal("下载请求头无效".into()))?;
        if matches!(
            name.as_str(),
            "host" | "content-length" | "transfer-encoding" | "connection"
        ) {
            continue;
        }
        let value = HeaderValue::from_str(value)
            .map_err(|_| TransferError::Fatal("下载请求头无效".into()))?;
        request = request.header(name, value);
    }

    let send_future = tokio::time::timeout(options.connect_timeout, request.send());
    let mut response = wait_with_cancel(send_future, options.cancel)
        .await?
        .map_err(|_| TransferError::Retryable("连接下载资源超时".into()))?
        .map_err(|error| {
            crate::infrastructure::diagnostics::warn(options.log_target, &error);
            TransferError::Retryable("连接下载资源失败".into())
        })?;

    if !response.status().is_success() {
        let status = response.status();
        let message = format!("下载服务器返回 HTTP {}", status.as_u16());
        return Err(if is_retryable_status(status) {
            TransferError::Retryable(message)
        } else {
            TransferError::Fatal(message)
        });
    }

    let total = response.content_length();
    if total.is_some_and(|length| length > options.max_bytes) {
        return Err(TransferError::Fatal("下载资源超过容量上限".into()));
    }
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let final_url = response.url().clone();

    let mut guard = PartFileGuard::new(part_path.to_path_buf());
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(part_path)
        .await
        .map_err(|error| TransferError::Fatal(format!("无法创建下载文件：{error}")))?;

    let mut bytes = 0u64;
    let mut head = Vec::with_capacity(HEAD_BYTES);
    let mut network_wait = Duration::ZERO;
    let mut last_progress = Instant::now();

    loop {
        if is_cancelled(options.cancel) {
            return Err(TransferError::Cancelled);
        }
        let started = Instant::now();
        let chunk_future = tokio::time::timeout(options.chunk_timeout, response.chunk());
        let chunk = wait_with_cancel(chunk_future, options.cancel)
            .await?
            .map_err(|_| TransferError::Retryable("读取下载内容超时".into()))?
            .map_err(|error| {
                crate::infrastructure::diagnostics::warn(options.log_target, &error);
                TransferError::Retryable("读取下载内容失败".into())
            })?;
        network_wait += started.elapsed();
        if options
            .max_network_wait
            .is_some_and(|limit| network_wait > limit)
        {
            return Err(TransferError::Retryable("下载网络等待超时".into()));
        }
        let Some(chunk) = chunk else {
            break;
        };
        if head.len() < HEAD_BYTES {
            let take = (HEAD_BYTES - head.len()).min(chunk.len());
            head.extend_from_slice(&chunk[..take]);
        }
        bytes = bytes.saturating_add(chunk.len() as u64);
        if bytes > options.max_bytes {
            return Err(TransferError::Fatal("下载资源超过容量上限".into()));
        }
        file.write_all(&chunk)
            .await
            .map_err(|error| TransferError::Fatal(format!("写入下载文件失败：{error}")))?;
        if last_progress.elapsed() >= PROGRESS_INTERVAL {
            last_progress = Instant::now();
            on_progress(bytes, total);
        }
    }

    file.flush()
        .await
        .map_err(|error| TransferError::Fatal(format!("保存下载文件失败：{error}")))?;
    file.sync_all()
        .await
        .map_err(|error| TransferError::Fatal(format!("保存下载文件失败：{error}")))?;
    drop(file);

    if bytes == 0
        || (options.require_exact_length && total.is_some_and(|expected| expected != bytes))
    {
        return Err(TransferError::Retryable("下载内容不完整".into()));
    }

    on_progress(bytes, total);
    guard.disarm();
    Ok(DownloadStats {
        bytes,
        total,
        content_type,
        final_url,
        head,
    })
}

/// Downloads the first valid URL in `urls` (primary followed by fallbacks) into `part_path`.
///
/// The caller owns committing or removing `part_path` once `Ok` is returned; on `Err` the
/// partial file has already been deleted.
pub(crate) async fn download_with_fallback(
    http: &Http,
    urls: &[&str],
    part_path: &Path,
    options: &DownloadOptions<'_>,
    mut on_progress: impl FnMut(u64, Option<u64>) + Send,
    validate: impl Fn(&DownloadStats) -> bool + Send,
) -> Result<DownloadStats, TransferError> {
    if urls.is_empty() {
        return Err(TransferError::Fatal("没有可用的下载地址".into()));
    }
    let mut last_error = None;
    for (index, url) in urls.iter().enumerate() {
        let stats = match download_to_part(http, url, part_path, options, &mut on_progress).await {
            Ok(stats) => stats,
            Err(TransferError::Cancelled) => return Err(TransferError::Cancelled),
            Err(TransferError::Fatal(message)) => {
                // Fatal errors that are specific to one mirror (like bad content length) stop here.
                return Err(TransferError::Fatal(message));
            }
            Err(TransferError::Retryable(message)) => {
                if index + 1 < urls.len() {
                    last_error = Some(TransferError::Retryable(message));
                    continue;
                }
                return Err(TransferError::Retryable(message));
            }
        };
        if validate(&stats) {
            return Ok(stats);
        }
        let _ = tokio::fs::remove_file(part_path).await;
        last_error = Some(TransferError::Retryable("下载内容不是有效资源".into()));
    }
    Err(last_error.unwrap_or_else(|| TransferError::Fatal("下载失败".into())))
}

/// Commits `part_path` to `target_path`, falling back to copy + fsync + unlink across devices.
pub(crate) async fn atomic_commit(
    part_path: &Path,
    target_path: &Path,
    overwrite: bool,
) -> std::io::Result<()> {
    if overwrite {
        let _ = tokio::fs::remove_file(target_path).await;
    } else if tokio::fs::try_exists(target_path).await.unwrap_or(false) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "目标文件已存在",
        ));
    }
    match tokio::fs::rename(part_path, target_path).await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::CrossesDevices => {
            copy_across_devices(part_path, target_path, overwrite).await
        }
        Err(error) => Err(error),
    }
}

/// Cross-device copy helper that fsyncs the destination before removing `source`.
pub(crate) async fn copy_across_devices(
    source: &Path,
    target: &Path,
    overwrite: bool,
) -> std::io::Result<()> {
    let mut reader = tokio::fs::File::open(source).await?;
    let mut open = tokio::fs::OpenOptions::new();
    open.write(true);
    if overwrite {
        open.create(true).truncate(true);
    } else {
        open.create_new(true);
    }
    let mut writer = open.open(target).await?;
    let copied = async {
        tokio::io::copy(&mut reader, &mut writer).await?;
        writer.flush().await?;
        writer.sync_all().await
    }
    .await;
    if let Err(error) = copied {
        drop(writer);
        if let Err(cleanup) = tokio::fs::remove_file(target).await {
            crate::infrastructure::diagnostics::warn("transfer.commit.cleanup", cleanup);
        }
        return Err(error);
    }
    drop(writer);
    if let Err(error) = tokio::fs::remove_file(source).await {
        crate::infrastructure::diagnostics::warn("transfer.commit.source", error);
    }
    Ok(())
}

/// Removes leftover `.part` files in `directory` whose filename matches `prefix`.
pub(crate) fn cleanup_part_files(directory: &Path, prefix: Option<&str>) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let text = name.to_string_lossy();
        let matches_prefix = prefix.is_none_or(|p| text.starts_with(p));
        let is_part = entry
            .path()
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("part"));
        if matches_prefix && is_part {
            if let Err(error) = std::fs::remove_file(entry.path()) {
                if error.kind() != std::io::ErrorKind::NotFound {
                    crate::infrastructure::diagnostics::warn("transfer.cleanup", error);
                }
            }
        }
    }
}

fn is_retryable_status(status: reqwest::StatusCode) -> bool {
    matches!(status.as_u16(), 403 | 404 | 408 | 410 | 429 | 500..=599)
}

fn is_cancelled(cancel: Option<&CancellationToken>) -> bool {
    cancel.is_some_and(CancellationToken::is_cancelled)
}

async fn wait_with_cancel<T>(
    future: impl std::future::Future<Output = T>,
    cancel: Option<&CancellationToken>,
) -> Result<T, TransferError> {
    let Some(cancel) = cancel else {
        return Ok(future.await);
    };
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(TransferError::Cancelled),
        output = future => Ok(output),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::StatusCode, response::Response, routing::get, Router};
    use std::sync::atomic::{AtomicBool, Ordering};

    fn test_http() -> Http {
        Http::for_test(
            crate::infrastructure::http::client_builder()
                .build()
                .unwrap(),
        )
    }

    fn base_options<'a>(
        headers: &'a [(String, String)],
        cancel: Option<&'a CancellationToken>,
    ) -> DownloadOptions<'a> {
        DownloadOptions {
            headers,
            max_bytes: 1024 * 1024,
            connect_timeout: Duration::from_secs(5),
            chunk_timeout: Duration::from_secs(5),
            max_network_wait: None,
            follow_redirects: true,
            require_exact_length: true,
            cancel,
            allow: None,
            log_target: "transfer.test",
        }
    }

    #[tokio::test]
    async fn fallback_uses_backup_url_after_retryable_failure_and_invalid_body() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                Router::new()
                    .route(
                        "/fail",
                        get(|| async {
                            Response::builder()
                                .status(StatusCode::FORBIDDEN)
                                .body(Body::empty())
                                .unwrap()
                        }),
                    )
                    .route(
                        "/html",
                        get(|| async {
                            Response::builder()
                                .header("content-type", "text/html")
                                .body(Body::from("<html>nope</html>"))
                                .unwrap()
                        }),
                    )
                    .route(
                        "/ok",
                        get(|| async {
                            Response::builder()
                                .header("content-type", "audio/flac")
                                .body(Body::from("fLaC-payload"))
                                .unwrap()
                        }),
                    ),
            )
            .await
            .unwrap();
        });

        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("audio.part");
        let urls = [
            format!("http://{addr}/fail"),
            format!("http://{addr}/html"),
            format!("http://{addr}/ok"),
        ];
        let url_refs: Vec<&str> = urls.iter().map(String::as_str).collect();
        let stats = download_with_fallback(
            &test_http(),
            &url_refs,
            &part,
            &base_options(&[], None),
            |_, _| {},
            |stats| stats.head.starts_with(b"fLaC"),
        )
        .await
        .unwrap();

        assert_eq!(stats.bytes, 12);
        assert_eq!(stats.content_type, "audio/flac");
        assert_eq!(tokio::fs::read(&part).await.unwrap(), b"fLaC-payload");

        let final_path = dir.path().join("audio.flac");
        atomic_commit(&part, &final_path, false).await.unwrap();
        assert!(!part.exists());
        assert_eq!(tokio::fs::read(&final_path).await.unwrap(), b"fLaC-payload");
        server.abort();
    }

    #[tokio::test]
    async fn cancellation_and_size_limit_remove_partial_file() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                Router::new()
                    .route("/big", get(|| async { vec![b'x'; 2048] }))
                    .route(
                        "/hang",
                        get(|| async { std::future::pending::<Vec<u8>>().await }),
                    ),
            )
            .await
            .unwrap();
        });

        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("big.part");
        let mut opts = base_options(&[], None);
        opts.max_bytes = 512;
        assert!(matches!(
            download_to_part(
                &test_http(),
                &format!("http://{addr}/big"),
                &part,
                &opts,
                |_, _| {}
            )
            .await,
            Err(TransferError::Fatal(_))
        ));
        assert!(!part.exists());

        let cancel = CancellationToken::new();
        let cancel_trigger = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            cancel_trigger.cancel();
        });
        let hang_part = dir.path().join("hang.part");
        let hang_opts = base_options(&[], Some(&cancel));
        assert!(matches!(
            download_to_part(
                &test_http(),
                &format!("http://{addr}/hang"),
                &hang_part,
                &hang_opts,
                |_, _| {}
            )
            .await,
            Err(TransferError::Cancelled)
        ));
        assert!(!hang_part.exists());

        let allow = AtomicBool::new(false);
        let check = || allow.load(Ordering::Acquire);
        let mut denied_opts = base_options(&[], None);
        denied_opts.allow = Some(&check);
        assert!(matches!(
            download_to_part(
                &test_http(),
                &format!("http://{addr}/big"),
                &part,
                &denied_opts,
                |_, _| {}
            )
            .await,
            Err(TransferError::Fatal(_))
        ));
        assert!(!part.exists());
        server.abort();
    }

    #[tokio::test]
    async fn part_file_guard_cleans_up_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("orphan.part");
        tokio::fs::write(&part, b"partial").await.unwrap();
        {
            let _guard = PartFileGuard::new(part.clone());
        }
        assert!(!part.exists());

        tokio::fs::write(&part, b"keep").await.unwrap();
        {
            let mut guard = PartFileGuard::new(part.clone());
            guard.disarm();
        }
        assert!(part.exists());
    }
}
