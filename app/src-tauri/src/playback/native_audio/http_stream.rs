//! Shared-client, async-prefetched HTTP audio source with a bounded sliding-window buffer.
//!
//! - Reuses the host `Http` clients (and connection pools) instead of spawning a Tokio runtime
//!   and `reqwest::Client` per track.
//! - Honors explicit `use_system_proxy` policy per stream.
//! - Buffers up to `PREFETCH_MAX_BYTES` ahead and retains `BACK_BUFFER_BYTES` behind the cursor so
//!   short seeks and FFmpeg's `AVSEEK_SIZE` (`End(0)` -> `Start(cur)`) never drop the connection.
//! - Records the exact upstream failure in `StreamErrorSlot` so callers never have to guess from
//!   FFmpeg's generic `EIO (-5)`.

use crate::infrastructure::http::Http;
use futures_util::StreamExt;
use reqwest::{header, StatusCode, Url};
use std::{
    collections::VecDeque,
    io::{self, Read, Seek, SeekFrom},
    sync::{Arc, Condvar, Mutex, OnceLock},
    time::Duration,
};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

pub(super) const PREFETCH_MAX_BYTES: usize = 4 * 1024 * 1024;
const BACK_BUFFER_BYTES: usize = 512 * 1024;
const SHORT_FORWARD_WAIT_BYTES: u64 = 64 * 1024;
const MAX_REDIRECTS: usize = 10;
const RECV_TIMEOUT: Duration = Duration::from_secs(10);
const RECONNECT_DELAYS_MS: [u64; 5] = [200, 500, 1000, 2000, 4000];
const USER_AGENT: &str = "Lavf/62.12.101";

#[derive(Clone, Debug)]
pub(super) struct StreamError {
    pub message: String,
    pub retryable: bool,
}

#[derive(Clone, Default)]
pub(super) struct StreamErrorSlot {
    inner: Arc<Mutex<Option<StreamError>>>,
}

impl StreamErrorSlot {
    pub(super) fn set(&self, message: String, retryable: bool) {
        if let Ok(mut slot) = self.inner.lock() {
            if slot.is_none() {
                *slot = Some(StreamError { message, retryable });
            }
        }
    }

    pub(super) fn clear(&self) {
        if let Ok(mut slot) = self.inner.lock() {
            slot.take();
        }
    }

    pub(super) fn take(&self) -> Option<StreamError> {
        self.inner.lock().ok().and_then(|mut slot| slot.take())
    }
}

#[derive(Clone)]
pub(crate) struct HttpStreamContext {
    pub http: Arc<Http>,
    pub runtime: tokio::runtime::Handle,
    pub use_system_proxy: bool,
}

impl HttpStreamContext {
    pub(super) fn new(http: Arc<Http>, use_system_proxy: bool) -> Self {
        let runtime = tokio::runtime::Handle::try_current()
            .unwrap_or_else(|_| shared_runtime().handle().clone());
        Self {
            http,
            runtime,
            use_system_proxy,
        }
    }

    #[cfg(test)]
    pub(super) fn fallback(use_system_proxy: bool) -> Self {
        static FALLBACK_HTTP: OnceLock<Arc<Http>> = OnceLock::new();
        let http = FALLBACK_HTTP
            .get_or_init(|| {
                Arc::new(Http::new().unwrap_or_else(|_| {
                    Http::for_test(
                        crate::infrastructure::http::client_builder()
                            .build()
                            .expect("fallback HTTP client"),
                    )
                }))
            })
            .clone();
        Self::new(http, use_system_proxy)
    }
}

fn shared_runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("nons-audio-http")
            .enable_all()
            .build()
            .expect("audio HTTP runtime")
    })
}

struct SharedState {
    data: VecDeque<u8>,
    buf_start: u64,
    buf_end: u64,
    read_pos: u64,
    stream_end: u64,
    eof: bool,
    failed: Option<StreamError>,
    epoch: u64,
    closed: bool,
}

struct Inner {
    state: Mutex<SharedState>,
    data_cv: Condvar,
    space_notify: Notify,
    error_slot: StreamErrorSlot,
}

impl Inner {
    fn new(content_length: u64, stream_end: u64, error_slot: StreamErrorSlot) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(SharedState {
                data: VecDeque::with_capacity(64 * 1024),
                buf_start: 0,
                buf_end: 0,
                read_pos: 0,
                stream_end: stream_end.min(content_length),
                eof: false,
                failed: None,
                epoch: 0,
                closed: false,
            }),
            data_cv: Condvar::new(),
            space_notify: Notify::new(),
            error_slot,
        })
    }

    fn wake_reader(&self) {
        self.data_cv.notify_all();
    }

    fn wake_producer(&self) {
        self.space_notify.notify_one();
    }
}

struct RequestConfig {
    url: String,
    headers: header::HeaderMap,
    allow_request: Arc<dyn Fn() -> bool + Send + Sync>,
    context: HttpStreamContext,
}

pub(super) struct BufferedHttpAudioSource {
    config: Arc<RequestConfig>,
    content_length: u64,
    current_pos: u64,
    inner: Arc<Inner>,
    stop_token: CancellationToken,
    producer_cancel: CancellationToken,
}

impl Drop for BufferedHttpAudioSource {
    fn drop(&mut self) {
        self.producer_cancel.cancel();
        if let Ok(mut state) = self.inner.state.lock() {
            state.closed = true;
            state.epoch = state.epoch.wrapping_add(1);
        }
        self.inner.wake_producer();
        self.inner.wake_reader();
    }
}

impl BufferedHttpAudioSource {
    pub(super) fn open(
        url: &str,
        headers: &[(String, String)],
        stop_token: CancellationToken,
        allow_request: impl Fn() -> bool + Send + Sync + 'static,
        context: HttpStreamContext,
        error_slot: StreamErrorSlot,
    ) -> Result<Self, StreamError> {
        let parsed_headers = parse_headers(headers)?;
        let config = Arc::new(RequestConfig {
            url: url.to_owned(),
            headers: parsed_headers,
            allow_request: Arc::new(allow_request),
            context,
        });

        let producer_cancel = CancellationToken::new();
        let probe_cancel = producer_cancel.clone();
        let probe_stop = stop_token.clone();
        let probe_config = config.clone();
        let (content_length, stream_end, response) =
            config.context.runtime.block_on(async move {
                tokio::select! {
                    biased;
                    () = probe_stop.cancelled() => Err(StreamError {
                        message: "已取消".into(),
                        retryable: false,
                    }),
                    () = probe_cancel.cancelled() => Err(StreamError {
                        message: "已取消".into(),
                        retryable: false,
                    }),
                    result = probe_stream(&probe_config, 0) => result,
                }
            })?;

        let inner = Inner::new(content_length, stream_end, error_slot);
        spawn_producer(
            config.clone(),
            inner.clone(),
            0,
            content_length,
            Some((response, stream_end)),
            0,
            producer_cancel.clone(),
            stop_token.clone(),
        );

        Ok(Self {
            config,
            content_length,
            current_pos: 0,
            inner,
            stop_token,
            producer_cancel,
        })
    }

    fn restart_producer(&mut self, offset: u64) {
        self.producer_cancel.cancel();
        self.producer_cancel = CancellationToken::new();
        self.inner.error_slot.clear();
        let epoch = {
            let Ok(mut state) = self.inner.state.lock() else {
                return;
            };
            state.epoch = state.epoch.wrapping_add(1);
            state.data.clear();
            state.buf_start = offset;
            state.buf_end = offset;
            state.read_pos = offset;
            state.stream_end = self.content_length;
            state.eof = offset >= self.content_length;
            state.failed = None;
            state.epoch
        };
        self.inner.wake_producer();
        if offset >= self.content_length {
            return;
        }
        spawn_producer(
            self.config.clone(),
            self.inner.clone(),
            offset,
            self.content_length,
            None,
            epoch,
            self.producer_cancel.clone(),
            self.stop_token.clone(),
        );
    }

    fn trim_back_buffer(state: &mut SharedState) {
        let keep_from = state.read_pos.saturating_sub(BACK_BUFFER_BYTES as u64);
        if keep_from <= state.buf_start {
            return;
        }
        let drop_bytes = (keep_from - state.buf_start).min(state.data.len() as u64) as usize;
        if drop_bytes > 0 {
            state.data.drain(..drop_bytes);
            state.buf_start += drop_bytes as u64;
        }
    }
}

impl Read for BufferedHttpAudioSource {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.current_pos >= self.content_length || buf.is_empty() {
            return Ok(0);
        }

        loop {
            if self.stop_token.is_cancelled() {
                self.inner.error_slot.set("已取消".into(), false);
                return Err(io::Error::new(io::ErrorKind::Interrupted, "Cancelled"));
            }

            let restart_at = {
                let mut state = self
                    .inner
                    .state
                    .lock()
                    .map_err(|_| io::Error::other("audio stream lock poisoned"))?;
                if self.current_pos < state.buf_start
                    || self.current_pos > state.buf_end.saturating_add(SHORT_FORWARD_WAIT_BYTES)
                {
                    Some(self.current_pos)
                } else if self.current_pos < state.buf_end {
                    let offset = (self.current_pos - state.buf_start) as usize;
                    let available = state.data.len().saturating_sub(offset);
                    if available > 0 {
                        let to_copy = available.min(buf.len());
                        let (first, second) = state.data.as_slices();
                        if offset < first.len() {
                            let n1 = (first.len() - offset).min(to_copy);
                            buf[..n1].copy_from_slice(&first[offset..offset + n1]);
                            let n2 = to_copy - n1;
                            if n2 > 0 {
                                buf[n1..n1 + n2].copy_from_slice(&second[..n2]);
                            }
                        } else {
                            let s_off = offset - first.len();
                            buf[..to_copy].copy_from_slice(&second[s_off..s_off + to_copy]);
                        }
                        self.current_pos += to_copy as u64;
                        state.read_pos = self.current_pos;
                        Self::trim_back_buffer(&mut state);
                        let should_wake = state.data.len() < PREFETCH_MAX_BYTES;
                        drop(state);
                        if should_wake {
                            self.inner.wake_producer();
                        }
                        return Ok(to_copy);
                    }
                    None
                } else if let Some(error) = state.failed.clone() {
                    self.inner
                        .error_slot
                        .set(error.message.clone(), error.retryable);
                    return Err(io::Error::other(error.message));
                } else if state.eof {
                    return Ok(0);
                } else {
                    None
                }
            };

            if let Some(offset) = restart_at {
                self.restart_producer(offset);
                continue;
            }

            let mut state = self
                .inner
                .state
                .lock()
                .map_err(|_| io::Error::other("audio stream lock poisoned"))?;
            loop {
                if self.stop_token.is_cancelled() {
                    self.inner.error_slot.set("已取消".into(), false);
                    return Err(io::Error::new(io::ErrorKind::Interrupted, "Cancelled"));
                }
                if self.current_pos < state.buf_start
                    || self.current_pos > state.buf_end.saturating_add(SHORT_FORWARD_WAIT_BYTES)
                    || self.current_pos < state.buf_end
                    || state.failed.is_some()
                    || state.eof
                    || state.closed
                {
                    break;
                }
                let (next, _) = self
                    .inner
                    .data_cv
                    .wait_timeout(state, Duration::from_millis(50))
                    .map_err(|_| io::Error::other("audio stream condvar poisoned"))?;
                state = next;
            }
        }
    }
}

impl Seek for BufferedHttpAudioSource {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let target_pos = match pos {
            SeekFrom::Start(offset) => offset,
            SeekFrom::Current(offset) => {
                let next = i128::from(self.current_pos) + i128::from(offset);
                if next < 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "Cannot seek to a negative position",
                    ));
                }
                next.min(i128::from(u64::MAX)) as u64
            }
            SeekFrom::End(offset) => {
                let next = i128::from(self.content_length) + i128::from(offset);
                if next < 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "Cannot seek to a negative position",
                    ));
                }
                next.min(i128::from(u64::MAX)) as u64
            }
        };
        // Lazy seek: never drop the active HTTP stream here. If FFmpeg asks for AVSEEK_SIZE
        // (End(0) followed immediately by Start(cur)), the producer keeps streaming undisturbed.
        self.current_pos = target_pos;
        Ok(target_pos)
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_producer(
    config: Arc<RequestConfig>,
    inner: Arc<Inner>,
    start_offset: u64,
    content_length: u64,
    initial: Option<(reqwest::Response, u64)>,
    epoch: u64,
    producer_cancel: CancellationToken,
    stop_token: CancellationToken,
) {
    let runtime = config.context.runtime.clone();
    runtime.spawn(async move {
        let mut current_pos = start_offset;
        let mut initial = initial;
        let mut reconnect_attempt = 0usize;

        loop {
            if producer_cancel.is_cancelled() || stop_token.is_cancelled() {
                break;
            }
            if current_pos >= content_length {
                finish_eof(&inner, epoch);
                break;
            }

            let (response, stream_end) = match initial.take() {
                Some(pair) => pair,
                None => {
                    let result = tokio::select! {
                        biased;
                        () = producer_cancel.cancelled() => break,
                        () = stop_token.cancelled() => break,
                        res = probe_stream(&config, current_pos) => res,
                    };
                    match result {
                        Ok((total, end, resp)) => {
                            if total != content_length {
                                fail_stream(
                                    &inner,
                                    epoch,
                                    StreamError {
                                        message: format!(
                                            "HTTP Content-Range length mismatch: expected {content_length}, got {total}"
                                        ),
                                        retryable: true,
                                    },
                                );
                                break;
                            }
                            (resp, end)
                        }
                        Err(error) => {
                            if !error.retryable || reconnect_attempt >= RECONNECT_DELAYS_MS.len() {
                                fail_stream(&inner, epoch, error);
                                break;
                            }
                            let delay = Duration::from_millis(RECONNECT_DELAYS_MS[reconnect_attempt]);
                            reconnect_attempt += 1;
                            tokio::select! {
                                biased;
                                () = producer_cancel.cancelled() => break,
                                () = stop_token.cancelled() => break,
                                () = tokio::time::sleep(delay) => continue,
                            }
                        }
                    }
                }
            };

            if let Ok(mut state) = inner.state.lock() {
                if state.epoch != epoch || state.closed {
                    break;
                }
                state.stream_end = stream_end.min(content_length);
            }

            let mut bytes_stream = response.bytes_stream();
            let mut stream_failed: Option<StreamError> = None;

            loop {
                // Enforce bounded memory backpressure without blocking a Tokio worker thread.
                let full = match inner.state.lock() {
                    Ok(state) => {
                        if state.epoch != epoch || state.closed {
                            return;
                        }
                        state.data.len() >= PREFETCH_MAX_BYTES
                    }
                    Err(_) => return,
                };
                if full {
                    tokio::select! {
                        biased;
                        () = producer_cancel.cancelled() => return,
                        () = stop_token.cancelled() => return,
                        () = inner.space_notify.notified() => continue,
                    }
                }

                let next = tokio::select! {
                    biased;
                    () = producer_cancel.cancelled() => return,
                    () = stop_token.cancelled() => return,
                    chunk = tokio::time::timeout(RECV_TIMEOUT, bytes_stream.next()) => chunk,
                };

                match next {
                    Ok(Some(Ok(bytes))) => {
                        if bytes.is_empty() {
                            continue;
                        }
                        reconnect_attempt = 0;
                        let Ok(mut state) = inner.state.lock() else {
                            return;
                        };
                        if state.epoch != epoch || state.closed {
                            return;
                        }
                        let max_allowed = stream_end
                            .min(content_length)
                            .saturating_sub(current_pos)
                            as usize;
                        let take = bytes.len().min(max_allowed);
                        if take > 0 {
                            state.data.extend(&bytes[..take]);
                            state.buf_end += take as u64;
                            current_pos += take as u64;
                        }
                        drop(state);
                        inner.wake_reader();
                        if current_pos >= stream_end.min(content_length) {
                            break;
                        }
                    }
                    Ok(Some(Err(error))) => {
                        stream_failed = Some(safe_transport(error));
                        break;
                    }
                    Ok(None) => {
                        if current_pos < stream_end.min(content_length) {
                            stream_failed = Some(StreamError {
                                message: format!(
                                    "stream ended prematurely at {current_pos}/{content_length}"
                                ),
                                retryable: true,
                            });
                        }
                        break;
                    }
                    Err(_) => {
                        stream_failed = Some(StreamError {
                            message: "stream read timeout".into(),
                            retryable: true,
                        });
                        break;
                    }
                }
            }

            if current_pos >= content_length {
                finish_eof(&inner, epoch);
                break;
            }
            if let Some(error) = stream_failed {
                if !error.retryable || reconnect_attempt >= RECONNECT_DELAYS_MS.len() {
                    fail_stream(&inner, epoch, error);
                    break;
                }
                let delay = Duration::from_millis(RECONNECT_DELAYS_MS[reconnect_attempt]);
                reconnect_attempt += 1;
                tokio::select! {
                    biased;
                    () = producer_cancel.cancelled() => break,
                    () = stop_token.cancelled() => break,
                    () = tokio::time::sleep(delay) => continue,
                }
            }
        }
    });
}

fn finish_eof(inner: &Inner, epoch: u64) {
    if let Ok(mut state) = inner.state.lock() {
        if state.epoch == epoch && !state.closed {
            state.eof = true;
        }
    }
    inner.wake_reader();
}

fn fail_stream(inner: &Inner, epoch: u64, error: StreamError) {
    inner.error_slot.set(error.message.clone(), error.retryable);
    if let Ok(mut state) = inner.state.lock() {
        if state.epoch == epoch && !state.closed {
            state.failed = Some(error);
        }
    }
    inner.wake_reader();
}

fn parse_headers(headers: &[(String, String)]) -> Result<header::HeaderMap, StreamError> {
    let mut parsed = header::HeaderMap::new();
    for (name, value) in headers {
        let name = header::HeaderName::from_bytes(name.as_bytes()).map_err(|_| StreamError {
            message: "Invalid HTTP header name".into(),
            retryable: false,
        })?;
        if matches!(
            name.as_str(),
            "host"
                | "range"
                | "if-range"
                | "accept-encoding"
                | "connection"
                | "content-length"
                | "transfer-encoding"
                | "proxy-authorization"
                | "proxy-connection"
                | "upgrade"
                | "keep-alive"
                | "te"
                | "trailer"
        ) {
            return Err(StreamError {
                message: "Reserved HTTP header".into(),
                retryable: false,
            });
        }
        let mut value = header::HeaderValue::from_str(value).map_err(|_| StreamError {
            message: "Invalid HTTP header value".into(),
            retryable: false,
        })?;
        value.set_sensitive(true);
        parsed.append(name, value);
    }
    Ok(parsed)
}

async fn probe_stream(
    config: &RequestConfig,
    offset: u64,
) -> Result<(u64, u64, reqwest::Response), StreamError> {
    let mut url = Url::parse(&config.url).map_err(|_| StreamError {
        message: "Invalid HTTP audio URL".into(),
        retryable: false,
    })?;
    let mut forward_headers = true;
    let range = format!("bytes={offset}-");
    let response = 'redirects: {
        for hop in 0..=MAX_REDIRECTS {
            if !(config.allow_request)() {
                return Err(StreamError {
                    message: "HTTP error status: 410".into(),
                    retryable: true,
                });
            }
            if !matches!(url.scheme(), "http" | "https") {
                return Err(StreamError {
                    message: "Invalid HTTP audio URL scheme".into(),
                    retryable: false,
                });
            }
            let client = config
                .context
                .http
                .stream_client(&url, config.context.use_system_proxy);
            let mut request = client
                .get(url.clone())
                .header(header::RANGE, range.as_str())
                .header(header::ACCEPT_ENCODING, "identity");
            if !forward_headers || !config.headers.contains_key(header::USER_AGENT) {
                request = request.header(header::USER_AGENT, USER_AGENT);
            }
            if forward_headers {
                request = request.headers(config.headers.clone());
            }
            let response = tokio::time::timeout(RECV_TIMEOUT, request.send())
                .await
                .map_err(|_| StreamError {
                    message: "HTTP request timeout".into(),
                    retryable: true,
                })?
                .map_err(safe_transport)?;
            if !matches!(
                response.status(),
                StatusCode::MOVED_PERMANENTLY
                    | StatusCode::FOUND
                    | StatusCode::SEE_OTHER
                    | StatusCode::TEMPORARY_REDIRECT
                    | StatusCode::PERMANENT_REDIRECT
            ) {
                break 'redirects response;
            }
            if hop == MAX_REDIRECTS {
                return Err(StreamError {
                    message: "Too many HTTP redirects".into(),
                    retryable: false,
                });
            }
            let location = response
                .headers()
                .get(header::LOCATION)
                .and_then(|value| value.to_str().ok())
                .ok_or_else(|| StreamError {
                    message: "Invalid HTTP redirect location".into(),
                    retryable: false,
                })?;
            let target = url.join(location).map_err(|_| StreamError {
                message: "Invalid HTTP redirect URL".into(),
                retryable: false,
            })?;
            forward_headers &= url.origin() == target.origin();
            url = target;
        }
        unreachable!("redirect loop returns or breaks");
    };

    let status = response.status();
    if status != StatusCode::PARTIAL_CONTENT {
        if status == StatusCode::OK {
            return Err(StreamError {
                message: "server does not support range requests".into(),
                retryable: true,
            });
        }
        let code = status.as_u16();
        let retryable = matches!(code, 403 | 408 | 410 | 429) || status.is_server_error();
        return Err(StreamError {
            message: format!("HTTP error status: {code}"),
            retryable,
        });
    }

    let range_header = response
        .headers()
        .get(header::CONTENT_RANGE)
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| StreamError {
            message: "Invalid Content-Range header".into(),
            retryable: true,
        })?;
    let (start, end, total) = parse_content_range(range_header).ok_or_else(|| StreamError {
        message: "Malformed Content-Range header".into(),
        retryable: true,
    })?;
    if start != offset || end >= total {
        return Err(StreamError {
            message: format!("Invalid Content-Range bounds: {start}-{end}/{total}"),
            retryable: true,
        });
    }

    Ok((total, end + 1, response))
}

fn parse_content_range(value: &str) -> Option<(u64, u64, u64)> {
    let (unit, rest) = value.trim().split_once(' ')?;
    if unit != "bytes" {
        return None;
    }
    let (range, total) = rest.split_once('/')?;
    let (start, end) = range.split_once('-')?;
    let start = start.parse::<u64>().ok()?;
    let end = end.parse::<u64>().ok()?;
    let total = total.parse::<u64>().ok()?;
    (start <= end && total > 0).then_some((start, end, total))
}

fn safe_transport(error: reqwest::Error) -> StreamError {
    let message = if error.is_timeout() {
        "transport error: HTTP request timeout"
    } else if error.is_connect() {
        "transport error: HTTP connection failed"
    } else {
        "transport error: HTTP request failed"
    };
    StreamError {
        message: message.into(),
        retryable: true,
    }
}
