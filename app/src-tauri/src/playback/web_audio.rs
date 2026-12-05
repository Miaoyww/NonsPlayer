//! Browser execution endpoint. Only the current opaque URL is exposed to the main WebView.
//! Audio bodies stream with backpressure; no audio bytes enter IPC or a whole-file buffer.
use crate::model::{AppResult, ResolvedTrack};
use axum::{
    body::Body,
    extract::{Request, State},
    http::{header, StatusCode},
    response::Response,
    Router,
};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, RwLock};
#[cfg(target_os = "android")]
use tauri::Emitter;

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Control {
    pub serial: u64,
    pub source: Option<String>,
    pub seek_id: u64,
    pub position_ms: u64,
    pub start_ms: u64,
    pub end_ms: Option<u64>,
    pub playing: bool,
    pub volume: f64,
    pub fades: bool,
    pub crossfade_ms: u32,
    pub device_id: Option<String>,
    pub next: Option<NextSource>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NextSource {
    pub source: String,
    pub start_ms: u64,
    pub end_ms: Option<u64>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Feedback {
    pub serial: u64,
    pub sequence: u64,
    pub kind: FeedbackKind,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub error: Option<String>,
    #[serde(default)]
    pub retryable: bool,
    pub next_source: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum FeedbackKind {
    Playing,
    Paused,
    Buffering,
    Progress,
    Ended,
    Error,
    Stopped,
    Transition,
    TransitionEnd,
    PreloadError,
    DeviceDefault,
    #[cfg(not(target_os = "android"))]
    DeviceError,
}

struct Source {
    token: String,
    generation: u64,
    resolved: ResolvedTrack,
    resource: super::engine::Resource,
    cancelled: tokio::sync::watch::Sender<bool>,
}
impl Source {
    fn authorized(&self) -> bool {
        match &self.resolved.track.source {
            crate::model::TrackSource::Local { path, .. } => {
                crate::local::source::authorized(std::path::Path::new(path)).is_ok()
            }
            _ => true,
        }
    }
    #[cfg(not(target_os = "android"))]
    fn lease_error(&self) -> Option<String> {
        self.resource
            .as_ref()
            .and_then(|resource| resource.check(self.generation).err())
            .map(|error| error.to_string())
    }
    fn lease_age_ms(&self) -> u64 {
        self.resource
            .as_ref()
            .map_or(0, |resource| resource.age_ms())
    }
    fn lease_remaining_ms(&self) -> u64 {
        self.resource
            .as_ref()
            .map_or(0, |resource| resource.valid_for_ms())
    }
}
#[derive(Clone)]
struct StreamState {
    source: Arc<RwLock<Option<Arc<Source>>>>,
    secondary: Arc<RwLock<Option<Arc<Source>>>>,
    client: reqwest::Client,
    requests: Arc<tokio::sync::Semaphore>,
    authority: String,
}

const UPSTREAM_CHUNK_BYTES: u64 = 1024 * 1024;
const UPSTREAM_INITIAL_BYTES: u64 = 128 * 1024;
const UPSTREAM_CHUNK_MAX_RETRIES: usize = 2;

struct StreamAudit {
    status: u16,
    host: String,
    range: String,
    content_type: String,
    content_range: String,
    expected_bytes: Option<u64>,
    proxy: &'static str,
    lease_age_ms: u64,
    lease_remaining_ms: u64,
}

pub struct WebAudio {
    #[cfg(any(target_os = "android", test))]
    control: Control,
    streams: StreamState,
    server: tauri::async_runtime::JoinHandle<()>,
    #[cfg(any(target_os = "android", test))]
    pub last_sequence: u64,
    #[cfg(target_os = "android")]
    retired_until: Option<std::time::Instant>,
}

impl WebAudio {
    pub fn new() -> AppResult<Self> {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let authority = listener
            .local_addr()
            .map_err(|e| e.to_string())?
            .to_string();
        let streams = StreamState {
            source: Default::default(),
            secondary: Default::default(),
            client: reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(12))
                .read_timeout(std::time::Duration::from_secs(20))
                .pool_max_idle_per_host(1)
                .pool_idle_timeout(std::time::Duration::from_secs(30))
                .build()
                .map_err(|_| "无法初始化浏览器音频传输")?,
            requests: Arc::new(tokio::sync::Semaphore::new(4)),
            authority,
        };
        let router = Router::new().fallback(stream).with_state(streams.clone());
        let server = tauri::async_runtime::spawn(async move {
            match tokio::net::TcpListener::from_std(listener) {
                Ok(listener) => {
                    if let Err(error) = axum::serve(listener, router).await {
                        log::warn!(target: "nons::audio", "音频流服务停止：{error}");
                    }
                }
                Err(error) => log::warn!(target: "nons::audio", "音频流服务不可用：{error}"),
            }
        });
        Ok(Self {
            #[cfg(any(target_os = "android", test))]
            control: Default::default(),
            streams,
            server,
            #[cfg(any(target_os = "android", test))]
            last_sequence: 0,
            #[cfg(target_os = "android")]
            retired_until: None,
        })
    }

    #[cfg(target_os = "android")]
    pub fn control(&self) -> Control {
        self.control.clone()
    }

    #[cfg(target_os = "android")]
    pub fn emit(&mut self, app: &tauri::AppHandle) -> AppResult<()> {
        self.control.serial += 1;
        self.last_sequence = 0;
        app.emit_to("main", "web-audio-control", &self.control)
            .map_err(|e| e.to_string())
    }

    #[cfg(target_os = "android")]
    pub fn configure(&mut self, state: &crate::model::PlayerSnapshot) -> AppResult<bool> {
        self.control.fades = state.playback_options.fades;
        self.control.crossfade_ms = if state.playback_options.crossfade {
            state.playback_options.crossfade_duration_ms
        } else {
            0
        };
        self.control.device_id = state.device_id.clone();
        Ok(false)
    }

    pub(super) fn clear_secondary(&mut self) -> AppResult<()> {
        if let Some(source) = self
            .streams
            .secondary
            .write()
            .map_err(|_| "音频资源状态不可用")?
            .take()
        {
            let _ = source.cancelled.send(true);
        }
        #[cfg(target_os = "android")]
        {
            self.control.next = None;
            self.retired_until = None;
        }
        Ok(())
    }

    pub(crate) fn install_source(
        &mut self,
        resolved: ResolvedTrack,
        resource: super::engine::Resource,
        secondary: bool,
        generation: u64,
    ) -> AppResult<String> {
        let token = uuid::Uuid::new_v4().to_string();
        let uri = format!("http://{}/{}", self.streams.authority, token);
        let (cancelled, _) = tokio::sync::watch::channel(false);
        let slot = if secondary {
            &self.streams.secondary
        } else {
            &self.streams.source
        };
        if let Some(previous) = slot
            .write()
            .map_err(|_| "音频资源状态不可用")?
            .replace(Arc::new(Source {
                token,
                generation,
                resolved,
                resource,
                cancelled,
            }))
        {
            let _ = previous.cancelled.send(true);
        }
        Ok(uri)
    }

    pub(super) fn promote_source(&mut self) -> AppResult<()> {
        let mut current = self
            .streams
            .source
            .write()
            .map_err(|_| "音频资源状态不可用")?;
        let mut next = self
            .streams
            .secondary
            .write()
            .map_err(|_| "音频资源状态不可用")?;
        std::mem::swap(&mut *current, &mut *next);
        Ok(())
    }

    pub(super) fn clear_current(&mut self) -> AppResult<()> {
        if let Some(source) = self
            .streams
            .source
            .write()
            .map_err(|_| "音频资源状态不可用")?
            .take()
        {
            let _ = source.cancelled.send(true);
        }
        Ok(())
    }

    #[cfg(target_os = "android")]
    pub fn cancel_preload(&mut self, app: &tauri::AppHandle) -> AppResult<()> {
        self.clear_secondary()?;
        self.emit(app)
    }

    #[cfg(target_os = "android")]
    pub fn prepare(
        &mut self,
        app: &tauri::AppHandle,
        resolved: ResolvedTrack,
        resource: super::engine::Resource,
        generation: u64,
    ) -> AppResult<()> {
        if let Some(resource) = &resource {
            resource
                .check(generation)
                .map_err(|error| error.to_string())?;
        }
        self.clear_secondary()?;
        let token = uuid::Uuid::new_v4().to_string();
        self.control.next = Some(NextSource {
            source: format!("http://{}/{}", self.streams.authority, token),
            start_ms: resolved.track.cue().map_or(0, |c| c.start_ms),
            end_ms: resolved.track.cue().map(|c| c.end_ms),
        });
        let (cancelled, _) = tokio::sync::watch::channel(false);
        *self
            .streams
            .secondary
            .write()
            .map_err(|_| "音频资源状态不可用")? = Some(Arc::new(Source {
            token,
            generation,
            resolved,
            resource,
            cancelled,
        }));
        self.emit(app)
    }

    #[cfg(target_os = "android")]
    pub fn promote(&mut self, app: &tauri::AppHandle, position_ms: u64) -> AppResult<()> {
        let next = self.control.next.take().ok_or("下一首音频尚未准备")?;
        let mut current = self
            .streams
            .source
            .write()
            .map_err(|_| "音频资源状态不可用")?;
        let mut secondary = self
            .streams
            .secondary
            .write()
            .map_err(|_| "音频资源状态不可用")?;
        std::mem::swap(&mut *current, &mut *secondary);
        drop(current);
        drop(secondary);
        self.control.source = Some(next.source);
        self.control.start_ms = next.start_ms;
        self.control.end_ms = next.end_ms;
        self.control.position_ms = position_ms;
        self.control.seek_id += 1;
        self.retired_until = Some(
            std::time::Instant::now()
                + std::time::Duration::from_millis(u64::from(self.control.crossfade_ms) + 1000),
        );
        self.emit(app)
    }

    #[cfg(target_os = "android")]
    pub fn retire(&mut self) -> AppResult<()> {
        if self.retired_until.is_some() {
            self.clear_secondary()?;
        }
        Ok(())
    }

    #[cfg(target_os = "android")]
    pub fn ready_to_prepare(&mut self) -> bool {
        if self
            .retired_until
            .is_some_and(|end| std::time::Instant::now() >= end)
        {
            let _ = self.clear_secondary();
        }
        self.retired_until.is_none() && self.control.next.is_none()
    }

    #[cfg(target_os = "android")]
    pub fn stop(&mut self, app: &tauri::AppHandle) -> AppResult<()> {
        self.clear_secondary()?;
        if let Some(source) = self
            .streams
            .source
            .write()
            .map_err(|_| "音频资源状态不可用")?
            .take()
        {
            let _ = source.cancelled.send(true);
        }
        self.control.source = None;
        self.control.playing = false;
        self.emit(app)
    }

    #[cfg(target_os = "android")]
    pub fn load(
        &mut self,
        app: &tauri::AppHandle,
        resolved: ResolvedTrack,
        resource: super::engine::Resource,
        generation: u64,
        position_ms: u64,
        playing: bool,
        volume: f64,
    ) -> AppResult<()> {
        if let Some(resource) = &resource {
            resource
                .check(generation)
                .map_err(|error| error.to_string())?;
        }
        self.clear_secondary()?;
        if let Some(previous) = self
            .streams
            .source
            .write()
            .map_err(|_| "音频资源状态不可用")?
            .take()
        {
            let _ = previous.cancelled.send(true);
        }
        let token = uuid::Uuid::new_v4().to_string();
        let cue = resolved.track.cue();
        self.control.start_ms = cue.map_or(0, |c| c.start_ms);
        self.control.end_ms = cue.map(|c| c.end_ms);
        self.control.source = Some(format!("http://{}/{}", self.streams.authority, token));
        self.control.position_ms = position_ms;
        self.control.seek_id += 1;
        self.control.playing = playing;
        self.control.volume = volume;
        let (cancelled, _) = tokio::sync::watch::channel(false);
        *self
            .streams
            .source
            .write()
            .map_err(|_| "音频资源状态不可用")? = Some(Arc::new(Source {
            token,
            generation,
            resolved,
            resource,
            cancelled,
        }));
        self.emit(app)
    }

    #[cfg(target_os = "android")]
    pub fn intent(
        &mut self,
        app: &tauri::AppHandle,
        playing: bool,
        volume: f64,
        seek: Option<u64>,
    ) -> AppResult<()> {
        self.control.playing = playing;
        self.control.volume = volume;
        if let Some(position) = seek {
            self.control.position_ms = position;
            self.control.seek_id += 1;
        }
        self.emit(app)
    }

    #[cfg(any(target_os = "android", test))]
    pub fn accepts(&mut self, feedback: &Feedback) -> bool {
        if feedback.serial != self.control.serial || feedback.sequence <= self.last_sequence {
            return false;
        }
        self.last_sequence = feedback.sequence;
        true
    }
}

impl Drop for WebAudio {
    fn drop(&mut self) {
        let _ = self.clear_secondary();
        if let Ok(source) = self.streams.source.read() {
            if let Some(source) = source.as_ref() {
                let _ = source.cancelled.send(true);
            }
        }
        self.server.abort();
    }
}

async fn stream(
    State(state): State<StreamState>,
    request: Request,
) -> Result<Response, StatusCode> {
    // Exact Host prevents DNS rebinding. An unguessable per-track path grants only
    // the active audio resource, never a caller-supplied path, URL or account header.
    if request
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        != Some(&state.authority)
    {
        return Err(StatusCode::FORBIDDEN);
    }
    if !matches!(
        *request.method(),
        axum::http::Method::GET | axum::http::Method::HEAD
    ) {
        return Err(StatusCode::METHOD_NOT_ALLOWED);
    }
    let source = state
        .source
        .read()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .clone();
    let source = source
        .filter(|s| request.uri().path().strip_prefix('/') == Some(s.token.as_str()))
        .or_else(|| {
            state
                .secondary
                .read()
                .ok()?
                .clone()
                .filter(|s| request.uri().path().strip_prefix('/') == Some(s.token.as_str()))
        })
        .ok_or(StatusCode::NOT_FOUND)?;
    if !source.authorized() {
        return Err(StatusCode::GONE);
    }
    #[cfg(not(target_os = "android"))]
    if let Some(error) = source.lease_error() {
        log::warn!(
            target: "nons::audio",
            "operation=audio_stream.lease_rejected status=410 lease_age_ms={} lease_remaining_ms=0 reason={}",
            source.lease_age_ms(),
            error
        );
        return Err(StatusCode::GONE);
    }
    let lease_age_ms = source.lease_age_ms();
    let lease_remaining_ms = source.lease_remaining_ms();
    let permit = state
        .requests
        .clone()
        .try_acquire_owned()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let mut cancelled = source.cancelled.subscribe();
    let uri = url::Url::parse(&source.resolved.uri).map_err(|_| StatusCode::BAD_GATEWAY)?;
    let requested_range = requested_range(request.headers().get(header::RANGE));
    let mut audit = None;
    let mut response = if uri.scheme() == "file" {
        let path = uri.to_file_path().map_err(|_| StatusCode::BAD_GATEWAY)?;
        tower_http::services::ServeFile::new(path)
            .try_call(request)
            .await
            .map_err(|_| StatusCode::NOT_FOUND)?
            .map(Body::new)
    } else if uri.scheme() == "nons-saf" {
        let crate::model::TrackSource::Local { path, .. } = &source.resolved.track.source else {
            return Err(StatusCode::BAD_GATEWAY);
        };
        if !crate::local::source::is_document(path) {
            return Err(StatusCode::BAD_GATEWAY);
        }
        let path = std::path::PathBuf::from(path);
        let open_path = path.clone();
        let file =
            tauri::async_runtime::spawn_blocking(move || crate::local::source::open(open_path))
                .await
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
                .map_err(|_| StatusCode::NOT_FOUND)?;
        super::local_stream::response(file, request.headers(), request.method(), &path).await?
    } else if matches!(uri.scheme(), "http" | "https") {
        let mut urls = vec![source.resolved.uri.as_str()];
        if let Some(resource) = &source.resource {
            urls.extend(
                resource
                    .urls()
                    .into_iter()
                    .filter(|url| *url != source.resolved.uri.as_str()),
            );
        }
        let owned_urls: Vec<String> = urls.into_iter().map(str::to_owned).collect();
        let chunked_target = (!cfg!(target_os = "android")
            && request.method() == axum::http::Method::GET)
            .then_some(requested_range)
            .flatten()
            .filter(|(start, end)| {
                end.is_none_or(|end| end.saturating_sub(*start) >= UPSTREAM_CHUNK_BYTES)
            });
        let initial_range = if let Some((start, end)) = chunked_target {
            let first_end = start
                .saturating_add(UPSTREAM_INITIAL_BYTES - 1)
                .min(end.unwrap_or(u64::MAX));
            header::HeaderValue::from_str(&format!("bytes={start}-{first_end}")).ok()
        } else {
            request.headers().get(header::RANGE).cloned()
        };
        let if_range = request.headers().get(header::IF_RANGE).cloned();
        let (upstream, selected_url) = fetch_upstream(
            &state.client,
            &owned_urls,
            source.resource.as_ref(),
            request.method(),
            initial_range.as_ref(),
            if_range.as_ref(),
            &mut cancelled,
        )
        .await?;
        let upstream_url = upstream.url().clone();
        let parsed_chunk = match chunked_target {
            Some((start, end)) if upstream.status() == StatusCode::PARTIAL_CONTENT => {
                let Some((actual_start, actual_end, total)) = response_range(&upstream) else {
                    log::warn!(target: "nons::audio", "operation=audio_stream.chunk_range_invalid offset={start}");
                    return Err(StatusCode::BAD_GATEWAY);
                };
                let end = end.unwrap_or(total - 1).min(total - 1);
                let initial_end = end.min(start.saturating_add(UPSTREAM_INITIAL_BYTES - 1));
                if actual_start == start && actual_end == initial_end {
                    Some((start, end, total))
                } else if actual_start == start && actual_end == end {
                    None
                } else {
                    log::warn!(target: "nons::audio", "operation=audio_stream.chunk_range_mismatch offset={start} actual_start={actual_start} actual_end={actual_end}");
                    return Err(StatusCode::BAD_GATEWAY);
                }
            }
            _ => None,
        };
        let ignored_range = (upstream.status() == StatusCode::OK && if_range.is_none())
            .then_some(requested_range)
            .flatten()
            .and_then(|(start, end)| {
                let total = upstream
                    .headers()
                    .get(header::CONTENT_RANGE)
                    .and_then(|value| value.to_str().ok())
                    .and_then(|value| value.rsplit_once('/'))
                    .and_then(|(_, total)| total.parse::<u64>().ok())
                    .or_else(|| {
                        upstream
                            .headers()
                            .get(header::CONTENT_LENGTH)
                            .and_then(|value| value.to_str().ok())
                            .and_then(|value| value.parse().ok())
                    })?;
                Some((
                    start,
                    end.unwrap_or(total.saturating_sub(1))
                        .min(total.saturating_sub(1)),
                    total,
                ))
            });
        let satisfiable = ignored_range.filter(|(start, _, total)| start < total);
        let status = if satisfiable.is_some() {
            StatusCode::PARTIAL_CONTENT
        } else if ignored_range.is_some() {
            StatusCode::RANGE_NOT_SATISFIABLE
        } else {
            upstream.status()
        };
        let mut response = Response::builder().status(status);
        for name in [
            header::CONTENT_TYPE,
            header::CONTENT_LENGTH,
            header::CONTENT_RANGE,
            header::ACCEPT_RANGES,
        ] {
            if let Some(value) = upstream.headers().get(&name) {
                if parsed_chunk.is_some() && name == header::ACCEPT_RANGES {
                    continue;
                }
                if (ignored_range.is_some() || parsed_chunk.is_some())
                    && matches!(name, header::CONTENT_LENGTH | header::CONTENT_RANGE)
                {
                    continue;
                }
                response = response.header(name, value);
            }
        }
        if let Some((start, end, total)) = parsed_chunk {
            response = response
                .header(header::ACCEPT_RANGES, "bytes")
                .header(
                    header::CONTENT_RANGE,
                    format!("bytes {start}-{end}/{total}"),
                )
                .header(header::CONTENT_LENGTH, end - start + 1);
        }
        if let Some((start, end, total)) = ignored_range {
            log::debug!(target: "nons::audio", "operation=audio_stream.range_restore status=200 start={start} end={end} total={total}");
            response = if status == StatusCode::RANGE_NOT_SATISFIABLE {
                response.header(header::CONTENT_RANGE, format!("bytes */{total}"))
            } else {
                response
                    .header(header::ACCEPT_RANGES, "bytes")
                    .header(
                        header::CONTENT_RANGE,
                        format!("bytes {start}-{end}/{total}"),
                    )
                    .header(header::CONTENT_LENGTH, end - start + 1)
            };
        }
        let body = if let Some((start, end, _)) = satisfiable {
            let stream = futures_util::stream::unfold(
                (upstream.bytes_stream(), start, end - start + 1),
                |(mut upstream, mut skip, mut take)| async move {
                    loop {
                        if take == 0 {
                            return None;
                        }
                        match upstream.next().await? {
                            Ok(chunk) => {
                                let length = chunk.len() as u64;
                                if skip >= length {
                                    skip -= length;
                                    continue;
                                }
                                let chunk = chunk.slice(skip as usize..);
                                skip = 0;
                                let count = chunk.len().min(take as usize);
                                take -= count as u64;
                                return Some((
                                    Ok::<_, reqwest::Error>(chunk.slice(..count)),
                                    (upstream, skip, take),
                                ));
                            }
                            Err(error) => return Some((Err(error), (upstream, skip, take))),
                        }
                    }
                },
            );
            Body::from_stream(stream)
        } else if let Some((start, final_end, total)) = parsed_chunk {
            let validator = representation_validator(&upstream);
            let chunks = ChunkedStream {
                client: state.client.clone(),
                urls: [owned_urls[selected_url].clone()],
                source: source.clone(),
                cancelled: source.cancelled.subscribe(),
                if_range,
                validator,
                host: upstream_url.host_str().unwrap_or("-").to_owned(),
                first: Some(upstream),
                offset: start,
                final_end,
                total,
            };
            Body::from_stream(futures_util::stream::try_unfold(
                chunks,
                ChunkedStream::next,
            ))
        } else {
            Body::from_stream(upstream.bytes_stream())
        };
        let response = response.body(body).map_err(|_| StatusCode::BAD_GATEWAY)?;
        let header = |name: header::HeaderName| {
            response
                .headers()
                .get(&name)
                .and_then(|value| value.to_str().ok())
                .unwrap_or("-")
                .to_owned()
        };
        let value = StreamAudit {
            status: response.status().as_u16(),
            host: upstream_url.host_str().unwrap_or("-").to_owned(),
            range: request
                .headers()
                .get(header::RANGE)
                .and_then(|value| value.to_str().ok())
                .unwrap_or("-")
                .to_owned(),
            content_type: header(header::CONTENT_TYPE),
            content_range: header(header::CONTENT_RANGE),
            expected_bytes: (request.method() != axum::http::Method::HEAD)
                .then(|| header(header::CONTENT_LENGTH).parse::<u64>().ok())
                .flatten(),
            proxy: if crate::infrastructure::http::uses_system_proxy(&upstream_url) {
                "system"
            } else {
                "direct"
            },
            lease_age_ms,
            lease_remaining_ms,
        };
        log::info!(
            target: "nons::audio",
            "operation=audio_stream.upstream status={} host={} range={} content_type={} content_range={} expected_bytes={} proxy={} lease_age_ms={} lease_remaining_ms={}",
            value.status,
            value.host,
            value.range,
            value.content_type,
            value.content_range,
            value.expected_bytes.map_or_else(|| "-".to_owned(), |bytes| bytes.to_string()),
            value.proxy,
            value.lease_age_ms,
            value.lease_remaining_ms,
        );
        audit = Some(value);
        response
    } else {
        return Err(StatusCode::BAD_GATEWAY);
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    response
        .headers_mut()
        .insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*".parse().unwrap());
    let (parts, body) = response.into_parts();
    // Hold both the permit and decoded-file ownership for the body lifetime.
    let stream = futures_util::stream::unfold(
        (
            body.into_data_stream(),
            cancelled,
            permit,
            source,
            audit,
            0_u64,
        ),
        |(mut body, mut cancelled, permit, source, audit, mut delivered)| async move {
            if *cancelled.borrow() || !source.authorized() {
                if let Some(audit) = &audit {
                    log::info!(
                        target: "nons::audio",
                        "operation=audio_stream.body_stop status={} host={} delivered_bytes={} expected_bytes={}",
                        audit.status,
                        audit.host,
                        delivered,
                        audit.expected_bytes.map_or_else(|| "-".to_owned(), |bytes| bytes.to_string()),
                    );
                }
                return None;
            }
            tokio::select! {
                _ = cancelled.changed() => {
                    if let Some(audit) = &audit {
                        log::info!(
                            target: "nons::audio",
                            "operation=audio_stream.body_cancelled status={} host={} delivered_bytes={} expected_bytes={}",
                            audit.status,
                            audit.host,
                            delivered,
                            audit.expected_bytes.map_or_else(|| "-".to_owned(), |bytes| bytes.to_string()),
                        );
                    }
                    None
                }
                item = body.next() => match item {
                    Some(Ok(chunk)) => {
                        delivered = delivered.saturating_add(chunk.len() as u64);
                        Some((Ok(chunk), (body, cancelled, permit, source, audit, delivered)))
                    }
                    Some(Err(error)) => {
                        if let Some(audit) = &audit {
                            log::warn!(
                                target: "nons::audio",
                                "operation=audio_stream.body_error status={} host={} delivered_bytes={} expected_bytes={} reason={}",
                                audit.status,
                                audit.host,
                                delivered,
                                audit.expected_bytes.map_or_else(|| "-".to_owned(), |bytes| bytes.to_string()),
                                crate::infrastructure::diagnostics::field(&error.to_string()),
                            );
                        }
                        Some((Err(error), (body, cancelled, permit, source, audit, delivered)))
                    }
                    None => {
                        if let Some(audit) = &audit {
                            let complete = audit.expected_bytes.is_none_or(|expected| expected == delivered);
                            if complete {
                                log::info!(
                                    target: "nons::audio",
                                    "operation=audio_stream.body_end status={} host={} delivered_bytes={} expected_bytes={}",
                                    audit.status,
                                    audit.host,
                                    delivered,
                                    audit.expected_bytes.map_or_else(|| "-".to_owned(), |bytes| bytes.to_string()),
                                );
                            } else {
                                log::warn!(
                                    target: "nons::audio",
                                    "operation=audio_stream.body_incomplete status={} host={} delivered_bytes={} expected_bytes={}",
                                    audit.status,
                                    audit.host,
                                    delivered,
                                    audit.expected_bytes.map_or_else(|| "-".to_owned(), |bytes| bytes.to_string()),
                                );
                            }
                        }
                        None
                    }
                },
            }
        },
    );
    Ok(Response::from_parts(parts, Body::from_stream(stream)))
}

async fn fetch_upstream(
    client: &reqwest::Client,
    urls: &[String],
    resource: Option<&Arc<crate::music::manager::ResourceTicket>>,
    method: &axum::http::Method,
    range: Option<&header::HeaderValue>,
    if_range: Option<&header::HeaderValue>,
    cancelled: &mut tokio::sync::watch::Receiver<bool>,
) -> Result<(reqwest::Response, usize), StatusCode> {
    for (index, url) in urls.iter().enumerate() {
        let uri = url::Url::parse(url).map_err(|_| StatusCode::BAD_GATEWAY)?;
        let mut upstream = client
            .request(method.clone(), uri)
            .header(header::ACCEPT_ENCODING, "identity");
        if let Some(resource) = resource {
            for (name, value) in resource.headers() {
                if let (Ok(name), Ok(value)) = (
                    header::HeaderName::try_from(name),
                    header::HeaderValue::try_from(value),
                ) {
                    upstream = upstream.header(name, value);
                }
            }
        }
        if let Some(value) = range {
            upstream = upstream.header(header::RANGE, value);
        }
        if let Some(value) = if_range {
            upstream = upstream.header(header::IF_RANGE, value);
        }
        let response = tokio::select! {
            _ = cancelled.changed() => return Err(StatusCode::GONE),
            result = upstream.send() => match result {
                Ok(response) => response,
                Err(error) => {
                    crate::infrastructure::diagnostics::warn_error(
                        "audio_stream.upstream_request",
                        &error.without_url(),
                    );
                    if index + 1 < urls.len() {
                        continue;
                    }
                    return Err(StatusCode::BAD_GATEWAY);
                }
            },
        };
        if can_retry(response.status()) && index + 1 < urls.len() {
            log::debug!(
                target: "nons::audio",
                "operation=audio_stream.retry index={index} status={}",
                response.status()
            );
            continue;
        }
        return Ok((response, index));
    }
    Err(StatusCode::BAD_GATEWAY)
}

struct ChunkedStream {
    client: reqwest::Client,
    urls: [String; 1],
    source: Arc<Source>,
    cancelled: tokio::sync::watch::Receiver<bool>,
    if_range: Option<header::HeaderValue>,
    validator: Option<(header::HeaderName, header::HeaderValue)>,
    host: String,
    first: Option<reqwest::Response>,
    offset: u64,
    final_end: u64,
    total: u64,
}

impl ChunkedStream {
    async fn next(mut self) -> std::io::Result<Option<(axum::body::Bytes, Self)>> {
        if self.offset > self.final_end {
            return Ok(None);
        }
        let start = self.offset;
        let limit = if self.first.is_some() {
            UPSTREAM_INITIAL_BYTES
        } else {
            UPSTREAM_CHUNK_BYTES
        };
        let end = self.final_end.min(start.saturating_add(limit - 1));
        let range = header::HeaderValue::from_str(&format!("bytes={start}-{end}"))
            .map_err(std::io::Error::other)?;
        for attempt in 0..=UPSTREAM_CHUNK_MAX_RETRIES {
            if *self.cancelled.borrow() || !self.source.authorized() {
                return Ok(None);
            }
            #[cfg(not(target_os = "android"))]
            if let Some(error) = self.source.lease_error() {
                log::warn!(
                    target: "nons::audio",
                    "operation=audio_stream.lease_rejected status=410 lease_age_ms={} lease_remaining_ms=0 reason={}",
                    self.source.lease_age_ms(),
                    error
                );
                return Err(std::io::Error::other(error));
            }
            let response = match self.first.take() {
                Some(response) => Ok(response),
                None => fetch_upstream(
                    &self.client,
                    &self.urls,
                    self.source.resource.as_ref(),
                    &axum::http::Method::GET,
                    Some(&range),
                    self.if_range
                        .as_ref()
                        .or(self.validator.as_ref().map(|(_, value)| value)),
                    &mut self.cancelled,
                )
                .await
                .map(|(response, _)| response),
            };
            let (error, retryable) = match response {
                Ok(response) if response.status() == StatusCode::PARTIAL_CONTENT => {
                    if response_range(&response) != Some((start, end, self.total))
                        || self.validator.as_ref().is_some_and(|(name, value)| {
                            response.headers().get(name) != Some(value)
                        })
                    {
                        return Err(std::io::Error::other("上游音频分块范围或资源标识已变化"));
                    }
                    let body = tokio::select! {
                        _ = self.cancelled.changed() => return Ok(None),
                        body = read_chunk(response, (end - start + 1) as usize) => body,
                    };
                    match body {
                        Ok(bytes) => {
                            self.offset = end + 1;
                            return Ok(Some((bytes, self)));
                        }
                        Err(error) => (error, true),
                    }
                }
                Ok(response) => {
                    let status = response.status();
                    (
                        std::io::Error::other(format!("HTTP error status: {}", status.as_u16())),
                        matches!(status.as_u16(), 408 | 429 | 500..=599),
                    )
                }
                Err(StatusCode::GONE) => return Ok(None),
                Err(status) => (
                    std::io::Error::other(format!("HTTP error status: {}", status.as_u16())),
                    true,
                ),
            };
            log::warn!(
                target: "nons::audio",
                "operation=audio_stream.chunk_error host={} offset={start} end={end} attempt={} reason={}",
                self.host,
                attempt + 1,
                crate::infrastructure::diagnostics::field(&error.to_string()),
            );
            if !retryable || attempt == UPSTREAM_CHUNK_MAX_RETRIES {
                return Err(error);
            }
            tokio::select! {
                _ = self.cancelled.changed() => return Ok(None),
                _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => {}
            }
        }
        unreachable!()
    }
}

async fn read_chunk(
    mut response: reqwest::Response,
    length: usize,
) -> std::io::Result<axum::body::Bytes> {
    let mut bytes = Vec::with_capacity(length);
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| std::io::Error::other(error.without_url()))?
    {
        if chunk.len() > length - bytes.len() {
            return Err(std::io::Error::other("上游音频分块超过声明长度"));
        }
        bytes.extend_from_slice(&chunk);
    }
    if bytes.len() != length {
        return Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            format!("上游音频分块只收到 {}/{length} 字节", bytes.len()),
        ));
    }
    Ok(bytes.into())
}

fn representation_validator(
    response: &reqwest::Response,
) -> Option<(header::HeaderName, header::HeaderValue)> {
    let headers = response.headers();
    if let Some(etag) = headers
        .get(header::ETAG)
        .filter(|value| value.as_bytes().starts_with(b"\""))
    {
        Some((header::ETAG, etag.clone()))
    } else {
        headers
            .get(header::LAST_MODIFIED)
            .map(|value| (header::LAST_MODIFIED, value.clone()))
    }
}

fn response_range(response: &reqwest::Response) -> Option<(u64, u64, u64)> {
    response
        .headers()
        .get(header::CONTENT_RANGE)?
        .to_str()
        .ok()
        .and_then(parse_content_range)
}

fn parse_content_range(value: &str) -> Option<(u64, u64, u64)> {
    let rest = value.strip_prefix("bytes ")?;
    let (range, total) = rest.split_once('/')?;
    let (start, end) = range.split_once('-')?;
    let start = start.parse().ok()?;
    let end = end.parse().ok()?;
    let total = total.parse().ok()?;
    (start <= end && end < total).then_some((start, end, total))
}

fn requested_range(value: Option<&header::HeaderValue>) -> Option<(u64, Option<u64>)> {
    let value = value?.to_str().ok()?.strip_prefix("bytes=")?;
    if value.contains(',') {
        return None;
    }
    let (start, end) = value.split_once('-')?;
    let start = start.parse().ok()?;
    let end = if end.is_empty() {
        None
    } else {
        let end = end.parse().ok()?;
        if end < start {
            return None;
        }
        Some(end)
    };
    Some((start, end))
}

fn can_retry(status: StatusCode) -> bool {
    matches!(status.as_u16(), 403 | 404 | 408 | 410 | 429 | 500..=599)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolved(uri: String, file: Option<Arc<tempfile::NamedTempFile>>) -> ResolvedTrack {
        ResolvedTrack {
            uri,
            decoded_audio: file,
            quality: None,
            track: crate::model::Track {
                key: "local:test".into(),
                title: "test".into(),
                aliases: vec![],
                artist: String::new(),
                artists: vec![],
                album: String::new(),
                duration_ms: 0,
                cover: String::new().into(),
                source: crate::model::TrackSource::Local {
                    path: "test".into(),
                    netease_id: None,
                    cue: None,
                },
            },
        }
    }

    fn online_resolved(uri: String) -> ResolvedTrack {
        let mut value = resolved(uri, None);
        value.track.source = crate::model::TrackSource::Online {
            track: Box::new(nons_music_adapter_sdk::identity::MusicTrack {
                reference: nons_music_adapter_sdk::identity::EntityRef {
                    source: "test".to_owned().try_into().unwrap(),
                    kind: nons_music_adapter_sdk::identity::EntityKind::Track,
                    id: "1".to_owned().try_into().unwrap(),
                },
                title: "test".into(),
                aliases: vec![],
                artist: "test".into(),
                artists: vec![],
                album: String::new(),
                album_reference: None,
                duration_ms: 0,
                cover: Default::default(),
                associations: vec![],
                lyric_identifiers: vec![],
                unavailable_reason: None,
            }),
        };
        value
    }

    #[tokio::test]
    async fn opaque_stream_serves_local_ranges_and_rejects_revoked_handles() {
        let audio = WebAudio::new().unwrap();
        let file = Arc::new(tempfile::NamedTempFile::new().unwrap());
        std::fs::write(file.path(), b"0123456789").unwrap();
        let (cancelled, _) = tokio::sync::watch::channel(false);
        *audio.streams.source.write().unwrap() = Some(Arc::new(Source {
            token: "only-current".into(),
            generation: 0,
            resolved: resolved(
                url::Url::from_file_path(file.path()).unwrap().into(),
                Some(file),
            ),
            resource: None,
            cancelled,
        }));
        let client = reqwest::Client::new();
        let url = format!("http://{}/only-current", audio.streams.authority);
        let response = client
            .get(&url)
            .header("Range", "bytes=2-5")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(response.headers()["content-range"], "bytes 2-5/10");
        assert_eq!(response.headers()["cache-control"], "no-store");
        assert_eq!(response.bytes().await.unwrap().as_ref(), b"2345");
        let response = client
            .get(&url)
            .header("Host", "evil.example")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        *audio.streams.source.write().unwrap() = None;
        assert_eq!(
            client.get(&url).send().await.unwrap().status(),
            StatusCode::NOT_FOUND
        );
    }

    #[test]
    fn feedback_rejects_previous_intents_and_out_of_order_reports() {
        let mut audio = WebAudio::new().unwrap();
        audio.control.serial = 4;
        let mut feedback = Feedback {
            serial: 3,
            sequence: 100,
            kind: FeedbackKind::Ended,
            position_ms: 0,
            duration_ms: 0,
            error: None,
            retryable: false,
            next_source: None,
        };
        assert!(!audio.accepts(&feedback));
        feedback.serial = 4;
        feedback.sequence = 2;
        assert!(audio.accepts(&feedback));
        assert!(!audio.accepts(&feedback));
        feedback.sequence = 1;
        assert!(!audio.accepts(&feedback));
    }

    #[tokio::test]
    async fn cancelling_preload_revokes_only_the_secondary_resource() {
        let mut audio = WebAudio::new().unwrap();
        let file = Arc::new(tempfile::NamedTempFile::new().unwrap());
        std::fs::write(file.path(), b"audio").unwrap();
        let uri = url::Url::from_file_path(file.path()).unwrap().to_string();
        for (slot, token) in [
            (&audio.streams.source, "current"),
            (&audio.streams.secondary, "next"),
        ] {
            let (cancelled, _) = tokio::sync::watch::channel(false);
            *slot.write().unwrap() = Some(Arc::new(Source {
                token: token.into(),
                generation: 0,
                resolved: resolved(uri.clone(), Some(file.clone())),
                resource: None,
                cancelled,
            }));
        }
        audio.clear_secondary().unwrap();
        for (token, available) in [("current", true), ("next", false)] {
            let request = Request::builder()
                .uri(format!("/{token}"))
                .header(header::HOST, &audio.streams.authority)
                .body(Body::empty())
                .unwrap();
            let response = stream(State(audio.streams.clone()), request).await;
            if available {
                let response = response.unwrap();
                assert_eq!(response.status(), StatusCode::OK);
                assert_eq!(response.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");
            } else {
                assert_eq!(response.err(), Some(StatusCode::NOT_FOUND));
            }
        }
    }

    #[tokio::test]
    async fn expired_online_lease_is_rejected_before_upstream() {
        let audio = WebAudio::new().unwrap();
        let (cancelled, _) = tokio::sync::watch::channel(false);
        *audio.streams.source.write().unwrap() = Some(Arc::new(Source {
            token: "expired".into(),
            generation: 0,
            resolved: online_resolved("http://127.0.0.1:9/expired".into()),
            resource: Some(
                crate::music::manager::ResourceTicket::for_audio_test_expired(
                    "http://127.0.0.1:9/expired".into(),
                ),
            ),
            cancelled,
        }));
        let request = Request::builder()
            .uri("/expired")
            .header(header::HOST, &audio.streams.authority)
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            stream(State(audio.streams.clone()), request).await.err(),
            Some(StatusCode::GONE)
        );
    }

    #[tokio::test]
    async fn online_stream_forwards_ranges_without_disclosing_the_upstream_location() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let upstream = tauri::async_runtime::spawn(async move {
            axum::serve(
                listener,
                Router::new().fallback(|request: Request| async move {
                    assert_eq!(request.headers()["range"], "bytes=4-7");
                    assert_eq!(request.headers()["accept-encoding"], "identity");
                    Response::builder()
                        .status(206)
                        .header("content-range", "bytes 4-7/10")
                        .header("content-type", "audio/mpeg")
                        .header("content-length", "4")
                        .header("location", "https://private.example/resource?secret=hidden")
                        .body(Body::from("4567"))
                        .unwrap()
                }),
            )
            .await
            .unwrap();
        });
        let audio = WebAudio::new().unwrap();
        let (cancelled, _) = tokio::sync::watch::channel(false);
        *audio.streams.source.write().unwrap() = Some(Arc::new(Source {
            token: "online".into(),
            generation: 0,
            resolved: resolved(format!("http://{address}/private?secret=hidden"), None),
            resource: None,
            cancelled,
        }));
        let response = reqwest::Client::new()
            .get(format!("http://{}/online", audio.streams.authority))
            .header("Range", "bytes=4-7")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(response.headers()["content-range"], "bytes 4-7/10");
        assert!(response.headers().get("location").is_none());
        assert_eq!(response.bytes().await.unwrap().as_ref(), b"4567");
        upstream.abort();
    }

    #[tokio::test]
    async fn online_stream_chunks_open_ended_range_and_recovers_mid_stream_error() {
        let total = (UPSTREAM_CHUNK_BYTES as usize) * 2 + 12345;
        let payload = Arc::new(
            (0..total)
                .map(|index| (index % 251) as u8)
                .collect::<Vec<_>>(),
        );
        let ranges = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let fail_second_once = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server_payload = payload.clone();
        let server_ranges = ranges.clone();
        let server_fail = fail_second_once.clone();
        let upstream = tauri::async_runtime::spawn(async move {
            axum::serve(
                listener,
                Router::new().fallback(move |request: Request| {
                    let payload = server_payload.clone();
                    let ranges = server_ranges.clone();
                    let fail_second_once = server_fail.clone();
                    async move {
                        let header_str = request
                            .headers()
                            .get(header::RANGE)
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("")
                            .to_owned();
                        ranges.lock().unwrap().push(header_str.clone());
                        let (start, end) =
                            requested_range(request.headers().get(header::RANGE)).unwrap();
                        let end = end
                            .unwrap_or(payload.len() as u64 - 1)
                            .min(payload.len() as u64 - 1);
                        let slice = payload[start as usize..=end as usize].to_vec();
                        if start == UPSTREAM_INITIAL_BYTES
                            && fail_second_once.swap(false, std::sync::atomic::Ordering::AcqRel)
                        {
                            return Response::builder()
                                .status(206)
                                .header(
                                    "content-range",
                                    format!("bytes {start}-{end}/{}", payload.len()),
                                )
                                .header("content-type", "audio/flac")
                                .body(Body::from(slice[..1024].to_vec()))
                                .unwrap();
                        }
                        Response::builder()
                            .status(206)
                            .header(
                                "content-range",
                                format!("bytes {start}-{end}/{}", payload.len()),
                            )
                            .header("content-type", "audio/flac")
                            .header("content-length", slice.len().to_string())
                            .body(Body::from(slice))
                            .unwrap()
                    }
                }),
            )
            .await
            .unwrap();
        });
        let audio = WebAudio::new().unwrap();
        let (cancelled, _) = tokio::sync::watch::channel(false);
        *audio.streams.source.write().unwrap() = Some(Arc::new(Source {
            token: "chunked".into(),
            generation: 0,
            resolved: resolved(format!("http://{address}/track.flac"), None),
            resource: None,
            cancelled,
        }));
        let response = reqwest::Client::new()
            .get(format!("http://{}/chunked", audio.streams.authority))
            .header("Range", "bytes=0-")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            response.headers()["content-range"],
            format!("bytes 0-{}/{total}", total - 1)
        );
        assert_eq!(response.headers()["content-length"], total.to_string());
        let received = response.bytes().await.unwrap();
        assert_eq!(received.as_ref(), payload.as_slice());
        let recorded = ranges.lock().unwrap().clone();
        let first_end = UPSTREAM_INITIAL_BYTES - 1;
        let second_end = first_end + UPSTREAM_CHUNK_BYTES;
        let second_range = format!("bytes={UPSTREAM_INITIAL_BYTES}-{second_end}");
        assert_eq!(recorded[0], format!("bytes=0-{first_end}"));
        assert_eq!(recorded[1..3], [second_range.clone(), second_range]);
        upstream.abort();
    }

    #[tokio::test]
    async fn online_stream_restores_ranges_ignored_by_the_upstream() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let upstream = tauri::async_runtime::spawn(async move {
            axum::serve(
                listener,
                Router::new().fallback(|_: Request| async {
                    Response::builder()
                        .status(200)
                        .header("content-type", "audio/mpeg")
                        .header("content-length", "10")
                        .body(Body::from("0123456789"))
                        .unwrap()
                }),
            )
            .await
            .unwrap();
        });
        let audio = WebAudio::new().unwrap();
        let (cancelled, _) = tokio::sync::watch::channel(false);
        *audio.streams.source.write().unwrap() = Some(Arc::new(Source {
            token: "range".into(),
            generation: 0,
            resolved: resolved(format!("http://{address}/full"), None),
            resource: None,
            cancelled,
        }));
        for (range, expected_range, expected_body) in [
            ("bytes=0-2", "bytes 0-2/10", "012"),
            ("bytes=4-7", "bytes 4-7/10", "4567"),
        ] {
            let response = reqwest::Client::new()
                .get(format!("http://{}/range", audio.streams.authority))
                .header("Range", range)
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
            assert_eq!(response.headers()["content-range"], expected_range);
            assert_eq!(
                response.bytes().await.unwrap().as_ref(),
                expected_body.as_bytes()
            );
        }
        upstream.abort();
    }

    #[tokio::test]
    async fn online_stream_retries_a_backup_when_the_primary_is_unavailable() {
        let primary = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let primary_url = format!("http://{}/primary", primary.local_addr().unwrap());
        let primary = tauri::async_runtime::spawn(async move {
            axum::serve(
                primary,
                Router::new().fallback(|| async { StatusCode::FORBIDDEN }),
            )
            .await
            .unwrap();
        });
        let backup = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let backup_url = format!("http://{}/backup", backup.local_addr().unwrap());
        let backup = tauri::async_runtime::spawn(async move {
            axum::serve(
                backup,
                Router::new().fallback(|request: Request| async move {
                    assert_eq!(request.headers()["range"], "bytes=4-7");
                    Response::builder()
                        .status(206)
                        .header("content-range", "bytes 4-7/10")
                        .header("content-length", "4")
                        .body(Body::from("4567"))
                        .unwrap()
                }),
            )
            .await
            .unwrap();
        });
        let audio = WebAudio::new().unwrap();
        let (cancelled, _) = tokio::sync::watch::channel(false);
        *audio.streams.source.write().unwrap() = Some(Arc::new(Source {
            token: "fallback".into(),
            generation: 0,
            resolved: resolved(primary_url.clone(), None),
            resource: Some(
                crate::music::manager::ResourceTicket::for_audio_test_fallback(
                    primary_url,
                    vec![backup_url],
                ),
            ),
            cancelled,
        }));
        let response = reqwest::Client::new()
            .get(format!("http://{}/fallback", audio.streams.authority))
            .header("Range", "bytes=4-7")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(response.headers()["content-range"], "bytes 4-7/10");
        assert_eq!(response.bytes().await.unwrap().as_ref(), b"4567");
        primary.abort();
        backup.abort();
    }
}
