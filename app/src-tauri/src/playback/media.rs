#[cfg(windows)]
use crate::model::PlaybackStatus;
use crate::{
    model::{AppResult, PlayerSnapshot},
    player::Command,
};
use std::sync::mpsc::SyncSender;

#[derive(Clone)]
pub(crate) struct MediaCover {
    pub runtime: crate::infrastructure::covers::CoverRuntime,
    pub app: tauri::AppHandle,
}

#[cfg(target_os = "linux")]
mod linux;

#[cfg(windows)]
pub struct MediaControls {
    requests: Option<SyncSender<SmtcRequest>>,
    worker: Option<std::thread::JoinHandle<()>>,
    cover: Option<MediaCover>,
    resolved_covers: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, String>>>,
    pending_covers: std::sync::Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
}

#[cfg(windows)]
enum SmtcRequest {
    Snapshot(SmtcSnapshot, SyncSender<AppResult<()>>),
    Cover { key: String, cover: String },
}

#[cfg(windows)]
struct SmtcSnapshot {
    status: PlaybackStatus,
    can_next: bool,
    can_previous: bool,
    track: Option<SmtcTrack>,
    duration_ms: u64,
    position_ms: u64,
}

#[cfg(windows)]
struct SmtcTrack {
    key: String,
    title: String,
    artist: String,
    album: String,
    cover: String,
}

#[cfg(windows)]
struct SmtcInner {
    controls: windows::Media::SystemMediaTransportControls,
    button_token: i64,
    seek_token: i64,
    last_key: Option<String>,
    last_cover: Option<String>,
}

#[cfg(windows)]
impl MediaControls {
    pub fn new(
        hwnd: isize,
        sender: SyncSender<Command>,
        cover: Option<MediaCover>,
    ) -> AppResult<Self> {
        let (init_tx, init_rx) = std::sync::mpsc::sync_channel::<AppResult<()>>(1);
        let (req_tx, req_rx) = std::sync::mpsc::sync_channel::<SmtcRequest>(1);
        let worker = std::thread::Builder::new()
            .name("nons-smtc".into())
            .spawn(move || {
                use windows::Win32::System::Com::{
                    CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED,
                };
                let coinit = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                if let Err(error) = coinit.ok() {
                    let _ = init_tx.send(Err(format!("CoInitializeEx: {error}")));
                    return;
                }
                let mut inner = match SmtcInner::new(hwnd, sender) {
                    Ok(inner) => {
                        let _ = init_tx.send(Ok(()));
                        inner
                    }
                    Err(error) => {
                        let _ = init_tx.send(Err(error));
                        unsafe { CoUninitialize() };
                        return;
                    }
                };
                while let Ok(request) = req_rx.recv() {
                    match request {
                        SmtcRequest::Snapshot(state, reply) => {
                            let _ = reply.send(inner.update(&state));
                        }
                        SmtcRequest::Cover { key, cover } => {
                            if let Err(error) = inner.update_cover(&key, &cover) {
                                crate::infrastructure::diagnostics::warn(
                                    "smtc.cover.update",
                                    error,
                                );
                            }
                        }
                    }
                }
                drop(inner);
                unsafe { CoUninitialize() };
            })
            .map_err(|error| format!("启动系统媒体控制线程失败：{error}"))?;
        match init_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                requests: Some(req_tx),
                worker: Some(worker),
                cover,
                resolved_covers: std::sync::Arc::new(std::sync::Mutex::new(
                    std::collections::HashMap::new(),
                )),
                pending_covers: std::sync::Arc::new(std::sync::Mutex::new(
                    std::collections::HashSet::new(),
                )),
            }),
            Ok(Err(error)) => {
                let _ = worker.join();
                Err(error)
            }
            Err(_) => {
                let _ = worker.join();
                Err("系统媒体控制线程意外退出".into())
            }
        }
    }

    pub fn update(&mut self, state: &PlayerSnapshot) -> AppResult<()> {
        let Some(requests) = self.requests.clone() else {
            return Err("系统媒体控制已停止".into());
        };
        let (reply_tx, reply_rx) = std::sync::mpsc::sync_channel(1);
        let mut pending_fetch: Option<(String, String)> = None;
        let track = state.current().map(|track| {
            let mut cover = track
                .cover
                .url(nons_music_adapter_sdk::cover::CoverSize::Exlarge)
                .to_owned();
            if nons_music_adapter_sdk::cover::is_host_cover_url(&cover) {
                let cached = self
                    .resolved_covers
                    .lock()
                    .ok()
                    .and_then(|covers| covers.get(&cover).cloned());
                if let Some(path) = cached {
                    cover = path;
                } else {
                    let url = cover.clone();
                    let should_fetch = self
                        .pending_covers
                        .lock()
                        .map(|mut pending| pending.insert(url.clone()))
                        .unwrap_or(false);
                    if should_fetch {
                        pending_fetch = Some((track.key.clone(), url));
                    }
                    cover.clear();
                }
            }
            SmtcTrack {
                key: track.key.clone(),
                title: track.title.clone(),
                artist: track.artist.clone(),
                album: track.album.clone(),
                cover,
            }
        });
        let snapshot = SmtcSnapshot {
            status: state.status,
            can_next: state.following(true).is_some(),
            can_previous: state.previous().is_some(),
            track,
            duration_ms: state.duration_ms,
            position_ms: state.position_ms,
        };
        requests
            .send(SmtcRequest::Snapshot(snapshot, reply_tx))
            .map_err(|_| "系统媒体控制线程已断开".to_string())?;
        reply_rx
            .recv()
            .map_err(|_| "系统媒体控制线程未响应".to_string())??;
        if let Some((key, url)) = pending_fetch {
            if let Some(cover) = self.cover.clone() {
                let requests = requests.clone();
                let resolved = self.resolved_covers.clone();
                let pending = self.pending_covers.clone();
                tauri::async_runtime::spawn(async move {
                    let result = cover.runtime.fetch(url.clone(), &cover.app).await;
                    if let Ok(path) = &result {
                        if let Ok(mut covers) = resolved.lock() {
                            covers.insert(url.clone(), path.clone());
                        }
                    }
                    if let Ok(mut pending) = pending.lock() {
                        pending.remove(&url);
                    }
                    if let Ok(path) = result {
                        if requests
                            .try_send(SmtcRequest::Cover { key, cover: path })
                            .is_err()
                        {
                            crate::infrastructure::diagnostics::warn(
                                "smtc.cover.send",
                                "系统媒体控制线程已断开",
                            );
                        }
                    }
                });
            } else if let Ok(mut pending) = self.pending_covers.lock() {
                pending.remove(&url);
            }
        }
        Ok(())
    }
}

#[cfg(windows)]
impl Drop for MediaControls {
    fn drop(&mut self) {
        self.requests.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(windows)]
impl SmtcInner {
    fn new(hwnd: isize, sender: SyncSender<Command>) -> AppResult<Self> {
        use windows::{
            core::factory,
            Foundation::TypedEventHandler,
            Media::{
                PlaybackPositionChangeRequestedEventArgs, SystemMediaTransportControls,
                SystemMediaTransportControlsButton,
                SystemMediaTransportControlsButtonPressedEventArgs,
            },
            Win32::{Foundation::HWND, System::WinRT::ISystemMediaTransportControlsInterop},
        };
        let interop: ISystemMediaTransportControlsInterop =
            factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()
                .map_err(|e| format!("factory: {e}"))?;
        let controls: SystemMediaTransportControls =
            unsafe { interop.GetForWindow(HWND(hwnd as *mut _)) }
                .map_err(|e| format!("GetForWindow: {e}"))?;
        controls
            .SetIsEnabled(true)
            .map_err(|e| format!("SetIsEnabled: {e}"))?;
        controls
            .SetIsPlayEnabled(true)
            .map_err(|e| format!("SetIsPlayEnabled: {e}"))?;
        controls
            .SetIsPauseEnabled(true)
            .map_err(|e| format!("SetIsPauseEnabled: {e}"))?;
        controls
            .SetIsStopEnabled(true)
            .map_err(|e| format!("SetIsStopEnabled: {e}"))?;
        let button_sender = sender.clone();
        let button_token = controls
            .ButtonPressed(&TypedEventHandler::<
                SystemMediaTransportControls,
                SystemMediaTransportControlsButtonPressedEventArgs,
            >::new(move |_, args| {
                if let Some(args) = args.as_ref() {
                    let command = match args.Button().inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn("smtc.button", error)
                    })? {
                        SystemMediaTransportControlsButton::Play => Some(Command::Resume),
                        SystemMediaTransportControlsButton::Pause => Some(Command::Pause),
                        SystemMediaTransportControlsButton::Stop => Some(Command::Stop),
                        SystemMediaTransportControlsButton::Next => Some(Command::Next),
                        SystemMediaTransportControlsButton::Previous => Some(Command::Previous),
                        _ => None,
                    };
                    if let Some(command) = command {
                        let _ = (button_sender.try_send(command)).inspect_err(|error| {
                            crate::infrastructure::diagnostics::warn(
                                "button_sender.try_send",
                                error,
                            );
                        });
                    }
                }
                Ok(())
            }))
            .map_err(|e| format!("ButtonPressed: {e}"))?;
        let seek_token = controls
            .PlaybackPositionChangeRequested(&TypedEventHandler::<
                SystemMediaTransportControls,
                PlaybackPositionChangeRequestedEventArgs,
            >::new(move |_, args| {
                if let Some(args) = args.as_ref() {
                    let ms = args
                        .RequestedPlaybackPosition()
                        .inspect_err(|error| {
                            crate::infrastructure::diagnostics::warn("smtc.seek", error)
                        })?
                        .Duration
                        .max(0) as u64
                        / 10_000;
                    let _ = (sender.try_send(Command::Seek(ms))).inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn("sender.try_send", error);
                    });
                }
                Ok(())
            }))
            .map_err(|e| format!("PlaybackPositionChangeRequested: {e}"))?;
        Ok(Self {
            controls,
            button_token,
            seek_token,
            last_key: None,
            last_cover: None,
        })
    }

    fn update(&mut self, state: &SmtcSnapshot) -> AppResult<()> {
        use windows::{
            core::HSTRING,
            Foundation::TimeSpan,
            Media::{
                MediaPlaybackStatus, MediaPlaybackType,
                SystemMediaTransportControlsTimelineProperties,
            },
        };
        let controls = &self.controls;
        let status = match state.status {
            PlaybackStatus::Playing => MediaPlaybackStatus::Playing,
            PlaybackStatus::Paused => MediaPlaybackStatus::Paused,
            PlaybackStatus::Loading | PlaybackStatus::Buffering => MediaPlaybackStatus::Changing,
            _ => MediaPlaybackStatus::Stopped,
        };
        controls
            .SetPlaybackStatus(status)
            .map_err(|e| format!("SetPlaybackStatus: {e}"))?;
        controls
            .SetIsNextEnabled(state.can_next)
            .map_err(|e| format!("SetIsNextEnabled: {e}"))?;
        controls
            .SetIsPreviousEnabled(state.can_previous)
            .map_err(|e| format!("SetIsPreviousEnabled: {e}"))?;
        if let Some(track) = &state.track {
            if self.last_key.as_deref() != Some(&track.key)
                || self.last_cover.as_deref() != Some(track.cover.as_str())
            {
                let updater = controls
                    .DisplayUpdater()
                    .map_err(|e| format!("DisplayUpdater: {e}"))?;
                updater.ClearAll().map_err(|e| format!("ClearAll: {e}"))?;
                updater
                    .SetType(MediaPlaybackType::Music)
                    .map_err(|e| format!("SetType: {e}"))?;
                let music = updater
                    .MusicProperties()
                    .map_err(|e| format!("MusicProperties: {e}"))?;
                music
                    .SetTitle(&HSTRING::from(&track.title))
                    .map_err(|e| format!("SetTitle: {e}"))?;
                music
                    .SetArtist(&HSTRING::from(&track.artist))
                    .map_err(|e| format!("SetArtist: {e}"))?;
                music
                    .SetAlbumTitle(&HSTRING::from(&track.album))
                    .map_err(|e| format!("SetAlbumTitle: {e}"))?;
                // A missing cover is valid metadata, not a file with an empty path.
                if let Some(thumbnail) = thumbnail(&track.cover)? {
                    updater
                        .SetThumbnail(&thumbnail)
                        .map_err(|e| format!("SetThumbnail: {e}"))?;
                } else {
                    log::info!(target: "nons::media", "operation=thumbnail outcome=absent track_key={}", track.key);
                }
                updater.Update().map_err(|e| format!("Update: {e}"))?;
                self.last_key = Some(track.key.clone());
                self.last_cover = Some(track.cover.clone());
            }
        } else if self.last_key.take().is_some() {
            let updater = controls
                .DisplayUpdater()
                .map_err(|e| format!("DisplayUpdater: {e}"))?;
            updater.ClearAll().map_err(|e| format!("ClearAll: {e}"))?;
            updater.Update().map_err(|e| format!("Update: {e}"))?;
            self.last_cover = None;
        }
        let timeline = SystemMediaTransportControlsTimelineProperties::new()
            .map_err(|e| format!("SystemMediaTransportControlsTimelineProperties::new: {e}"))?;
        let span = |ms: u64| TimeSpan {
            Duration: ms.min(i64::MAX as u64 / 10_000) as i64 * 10_000,
        };
        timeline
            .SetStartTime(span(0))
            .map_err(|e| format!("SetStartTime: {e}"))?;
        timeline
            .SetEndTime(span(state.duration_ms))
            .map_err(|e| format!("SetEndTime: {e}"))?;
        timeline
            .SetMinSeekTime(span(0))
            .map_err(|e| format!("SetMinSeekTime: {e}"))?;
        timeline
            .SetMaxSeekTime(span(state.duration_ms))
            .map_err(|e| format!("SetMaxSeekTime: {e}"))?;
        timeline
            .SetPosition(span(state.position_ms.min(state.duration_ms)))
            .map_err(|e| format!("SetPosition: {e}"))?;
        controls
            .UpdateTimelineProperties(&timeline)
            .map_err(|e| format!("UpdateTimelineProperties: {e}"))
    }

    fn update_cover(&mut self, key: &str, cover: &str) -> AppResult<()> {
        if self.last_key.as_deref() != Some(key) || self.last_cover.as_deref() == Some(cover) {
            return Ok(());
        }
        let updater = self
            .controls
            .DisplayUpdater()
            .map_err(|e| format!("DisplayUpdater: {e}"))?;
        if let Some(thumbnail) = thumbnail(cover)? {
            updater
                .SetThumbnail(&thumbnail)
                .map_err(|e| format!("SetThumbnail: {e}"))?;
            updater.Update().map_err(|e| format!("Update: {e}"))?;
            self.last_cover = Some(cover.to_owned());
        }
        Ok(())
    }
}

#[cfg(windows)]
fn thumbnail(
    cover: &str,
) -> AppResult<Option<windows::Storage::Streams::RandomAccessStreamReference>> {
    use windows::{core::HSTRING, Foundation::Uri, Storage::Streams::RandomAccessStreamReference};
    if cover.is_empty() {
        return Ok(None);
    }
    let thumbnail = if cover.starts_with("https://") || cover.starts_with("http://") {
        let uri = Uri::CreateUri(&HSTRING::from(cover)).map_err(|e| format!("CreateUri: {e}"))?;
        RandomAccessStreamReference::CreateFromUri(&uri)
            .map_err(|e| format!("CreateFromUri: {e}"))?
    } else {
        let file = windows::Storage::StorageFile::GetFileFromPathAsync(&HSTRING::from(cover))
            .map_err(|e| format!("GetFileFromPathAsync: {e}"))?
            .join()
            .map_err(|e| format!("GetFileFromPathAsync.await: {e}"))?;
        RandomAccessStreamReference::CreateFromFile(&file)
            .map_err(|e| format!("CreateFromFile: {e}"))?
    };
    Ok(Some(thumbnail))
}

#[cfg(all(test, windows))]
mod tests {
    use super::{thumbnail, MediaControls};

    #[test]
    fn missing_cover_is_valid_metadata() {
        assert!(thumbnail("").unwrap().is_none());
    }

    #[test]
    fn invalid_cover_preserves_windows_api_and_hresult() {
        use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap() };
        let directory = tempfile::tempdir().unwrap();
        let missing = directory.path().join("missing-cover.png");
        let error = thumbnail(missing.to_str().unwrap()).unwrap_err();
        assert!(error.starts_with("GetFileFromPathAsync"), "{error}");
        assert!(error.contains("0x80070002"), "{error}");
        unsafe { CoUninitialize() };
    }

    #[test]
    fn smtc_worker_does_not_conflict_with_sta_caller() {
        use windows::Win32::System::Com::{
            CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED,
        };
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let (sender, _) = std::sync::mpsc::sync_channel(1);
        let result = MediaControls::new(0, sender, None);
        unsafe { CoUninitialize() };
        if let Err(error) = result {
            assert!(
                !error.starts_with("CoInitializeEx"),
                "SMTC worker should isolate MTA from STA caller: {error}"
            );
        }
    }
}

#[cfg(windows)]
impl Drop for SmtcInner {
    fn drop(&mut self) {
        let _ = (self.controls.RemoveButtonPressed(self.button_token)).inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("smtc.shutdown.unsubscribe_buttons", error);
        });
        let _ = (self
            .controls
            .RemovePlaybackPositionChangeRequested(self.seek_token))
        .inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("smtc.shutdown.unsubscribe_seek", error);
        });
        let _ = (self.controls.SetIsEnabled(false)).inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("smtc.shutdown.disable", error);
        });
    }
}

#[cfg(all(not(windows), not(target_os = "android"), not(target_os = "linux")))]
pub struct MediaControls;
#[cfg(all(not(windows), not(target_os = "android"), not(target_os = "linux")))]
impl MediaControls {
    pub fn new(_: isize, _: SyncSender<Command>, _: Option<MediaCover>) -> AppResult<Self> {
        Ok(Self)
    }
    pub fn update(&mut self, _: &PlayerSnapshot) -> AppResult<()> {
        Ok(())
    }
}

#[cfg(target_os = "linux")]
pub use linux::MediaControls;

#[cfg(target_os = "android")]
pub struct MediaControls {
    last: Option<crate::platform::android::playback::Snapshot>,
    last_update: std::time::Instant,
}
#[cfg(target_os = "android")]
impl MediaControls {
    pub fn new(_: isize, sender: SyncSender<Command>, _: Option<MediaCover>) -> AppResult<Self> {
        crate::platform::android::playback::initialize(sender)?;
        Ok(Self {
            last: None,
            last_update: std::time::Instant::now(),
        })
    }
    pub fn update(&mut self, state: &PlayerSnapshot) -> AppResult<()> {
        let next = crate::platform::android::playback::Snapshot::from_player(state);
        let mut same = next.clone();
        if let Some(last) = &self.last {
            same.position_ms = last.position_ms;
            same.sequence = last.sequence;
        }
        let changed = self.last.as_ref() != Some(&same);
        // State changes/seek corrections are immediate; steady progress crosses JNI at most once/sec.
        let seek = self.last.as_ref().is_some_and(|last| {
            let predicted = last.position_ms
                + if last.status == "playing" {
                    self.last_update.elapsed().as_millis() as u64
                } else {
                    0
                };
            predicted.abs_diff(next.position_ms) > 750
        });
        if changed
            || seek
            || (next.status == "playing"
                && self.last_update.elapsed() >= std::time::Duration::from_secs(1))
        {
            crate::platform::android::playback::update(&next)?;
            if !next.cover.is_empty()
                && self
                    .last
                    .as_ref()
                    .is_none_or(|last| last.key != next.key || last.cover != next.cover)
            {
                crate::platform::android::playback::artwork(next.key.clone(), next.cover.clone());
            }
            self.last = Some(next);
            self.last_update = std::time::Instant::now();
        }
        Ok(())
    }
}
#[cfg(target_os = "android")]
impl Drop for MediaControls {
    fn drop(&mut self) {
        crate::platform::android::playback::shutdown();
    }
}
