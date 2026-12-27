#[cfg(windows)]
use crate::model::PlaybackStatus;
use crate::{
    model::{AppResult, PlayerSnapshot},
    player::Command,
};
#[cfg(windows)]
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex,
};
#[cfg(windows)]
use tauri::Manager;
use tokio::sync::mpsc::Sender;

#[cfg(windows)]
const PREVIOUS: u32 = 1;
#[cfg(windows)]
const TOGGLE: u32 = 2;
#[cfg(windows)]
const NEXT: u32 = 3;

#[cfg(windows)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct Palette {
    previous: &'static str,
    next: &'static str,
    play: &'static str,
    pause: &'static str,
}

#[cfg(windows)]
impl Palette {
    const DARK: Self = Self {
        previous: "icons/taskbar/previous-white.ico",
        next: "icons/taskbar/next-white.ico",
        play: "icons/taskbar/play-white.ico",
        pause: "icons/taskbar/pause-white.ico",
    };
    const LIGHT: Self = Self {
        previous: "icons/taskbar/previous-black.ico",
        next: "icons/taskbar/next-black.ico",
        play: "icons/taskbar/play-black.ico",
        pause: "icons/taskbar/pause-black.ico",
    };

    const fn for_theme(theme: tauri::Theme) -> Self {
        match theme {
            tauri::Theme::Light => Self::LIGHT,
            _ => Self::DARK,
        }
    }
}

#[cfg(windows)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct State {
    playing: bool,
    previous: bool,
    next: bool,
    active: bool,
}

#[cfg(windows)]
pub struct ThumbarControls {
    window: tauri::WebviewWindow,
    palette: Palette,
    last: Option<State>,
    last_progress: Option<tauri_plugin_thumbar::Progress>,
    cover: Option<(String, String)>,
    cover_generation: Arc<AtomicU64>,
    cover_lock: Arc<Mutex<()>>,
    cover_runtime: crate::infrastructure::covers::CoverRuntime,
}

#[cfg(windows)]
impl ThumbarControls {
    /// Windows only lets a window add thumbnail toolbar buttons once, so the
    /// complete list is installed here and later changes go through `update`.
    pub fn new(
        window: &tauri::WebviewWindow,
        sender: Sender<Command>,
        cover_runtime: crate::infrastructure::covers::CoverRuntime,
    ) -> AppResult<Self> {
        use tauri_plugin_thumbar::{Button, ButtonHandler, ThumbarExt};
        let palette = Palette::for_theme(window.theme().unwrap_or(tauri::Theme::Dark));
        let handler: ButtonHandler = Box::new(move |_, id| {
            let command = match id {
                PREVIOUS => Command::Previous,
                TOGGLE => Command::Toggle,
                NEXT => Command::Next,
                _ => return,
            };
            let _ = sender.try_send(command).inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("thumbar.command", error);
            });
        });
        window
            .app_handle()
            .thumbar()
            .initialize(
                window,
                vec![
                    Button::new(PREVIOUS, palette.previous)
                        .tooltip("上一首")
                        .enabled(false),
                    Button::new(TOGGLE, palette.play)
                        .tooltip("播放")
                        .enabled(false),
                    Button::new(NEXT, palette.next)
                        .tooltip("下一首")
                        .enabled(false),
                ],
                Some(handler),
            )
            .map_err(|error| format!("thumbar.initialize: {error}"))?;
        Ok(Self {
            window: window.clone(),
            palette,
            last: None,
            last_progress: None,
            cover: None,
            cover_generation: Arc::new(AtomicU64::new(0)),
            cover_lock: Arc::new(Mutex::new(())),
            cover_runtime,
        })
    }

    pub fn update(&mut self, state: &PlayerSnapshot) -> AppResult<()> {
        use tauri_plugin_thumbar::ButtonUpdate;
        self.sync_cover(state);
        self.sync_progress(state)?;
        let next = State {
            playing: state.status == PlaybackStatus::Playing,
            previous: state.previous().is_some(),
            next: state.following(true).is_some(),
            active: state.current().is_some(),
        };
        if self.last.as_ref() == Some(&next) {
            return Ok(());
        }
        self.apply(ButtonUpdate::new(PREVIOUS).enabled(next.previous))?;
        self.apply(ButtonUpdate::new(NEXT).enabled(next.next))?;
        self.apply(self.toggle_update(next.playing).enabled(next.active))?;
        self.last = Some(next);
        Ok(())
    }

    pub fn set_theme(&mut self, theme: tauri::Theme) -> AppResult<()> {
        use tauri_plugin_thumbar::ButtonUpdate;
        let palette = Palette::for_theme(theme);
        if self.palette == palette {
            return Ok(());
        }
        self.palette = palette;
        self.apply(ButtonUpdate::new(PREVIOUS).icon(palette.previous))?;
        self.apply(ButtonUpdate::new(NEXT).icon(palette.next))?;
        self.apply(self.toggle_update(self.last.is_some_and(|state| state.playing)))
    }

    fn sync_cover(&mut self, state: &PlayerSnapshot) {
        let current = cover_for(state);
        if self.cover == current {
            return;
        }
        self.cover = current.clone();
        let generation = self.cover_generation.fetch_add(1, Ordering::SeqCst) + 1;
        let Some((key, source)) = current else {
            self.apply_cover(generation, None);
            return;
        };
        if source.is_empty() {
            self.apply_cover(generation, None);
            return;
        }
        if !source.starts_with("http://")
            && !source.starts_with("https://")
            && !nons_music_adapter_sdk::cover::is_host_cover_url(&source)
        {
            self.apply_cover(
                generation,
                Some(tauri_plugin_thumbar::Cover::from_path(source)),
            );
            return;
        }
        let window = self.window.clone();
        let cover_generation = self.cover_generation.clone();
        let cover_lock = self.cover_lock.clone();
        let cover_runtime = self.cover_runtime.clone();
        tauri::async_runtime::spawn(async move {
            let app = window.app_handle().clone();
            let path = match cover_runtime.fetch(source, &app).await {
                Ok(path) => path,
                Err(error) => {
                    crate::infrastructure::diagnostics::warn(
                        "thumbar.cover.fetch",
                        format!(
                            "{error} track_key={}",
                            crate::infrastructure::diagnostics::field(&key)
                        ),
                    );
                    apply_cover(&window, &cover_lock, &cover_generation, generation, None);
                    return;
                }
            };
            apply_cover(
                &window,
                &cover_lock,
                &cover_generation,
                generation,
                Some(tauri_plugin_thumbar::Cover::from_path(path)),
            );
        });
    }

    fn sync_progress(&mut self, state: &PlayerSnapshot) -> AppResult<()> {
        let progress = progress_for(state);
        if self.last_progress == progress {
            return Ok(());
        }
        use tauri_plugin_thumbar::ThumbarExt;
        self.window
            .app_handle()
            .thumbar()
            .set_progress(&self.window, progress)
            .map_err(|error| format!("thumbar.set_progress: {error}"))?;
        self.last_progress = progress;
        Ok(())
    }

    fn apply_cover(&self, generation: u64, cover: Option<tauri_plugin_thumbar::Cover>) {
        apply_cover(
            &self.window,
            &self.cover_lock,
            &self.cover_generation,
            generation,
            cover,
        );
    }

    fn toggle_update(&self, playing: bool) -> tauri_plugin_thumbar::ButtonUpdate {
        use tauri_plugin_thumbar::ButtonUpdate;
        if playing {
            ButtonUpdate::new(TOGGLE)
                .icon(self.palette.pause)
                .tooltip("暂停")
        } else {
            ButtonUpdate::new(TOGGLE)
                .icon(self.palette.play)
                .tooltip("播放")
        }
    }

    fn apply(&self, update: tauri_plugin_thumbar::ButtonUpdate) -> AppResult<()> {
        use tauri_plugin_thumbar::ThumbarExt;
        self.window
            .app_handle()
            .thumbar()
            .update(&self.window, update)
            .map_err(|error| format!("thumbar.update: {error}"))
    }
}

#[cfg(windows)]
fn cover_for(state: &PlayerSnapshot) -> Option<(String, String)> {
    if !state.playback_options.taskbar_cover {
        return None;
    }
    state.current().map(|track| {
        (
            track.key.clone(),
            track
                .cover
                .url(nons_music_adapter_sdk::cover::CoverSize::Exlarge)
                .to_owned(),
        )
    })
}

#[cfg(windows)]
fn progress_for(state: &PlayerSnapshot) -> Option<tauri_plugin_thumbar::Progress> {
    use tauri_plugin_thumbar::Progress;
    state.current()?;
    if state.duration_ms == 0 {
        return None;
    }
    let percent = (state.position_ms.saturating_mul(100) / state.duration_ms).min(100) as u8;
    Some(match state.status {
        PlaybackStatus::Playing => Progress::normal(percent),
        PlaybackStatus::Paused => Progress::paused(percent),
        PlaybackStatus::Loading | PlaybackStatus::Buffering => Progress::indeterminate(),
        PlaybackStatus::Error => Progress::error(percent),
        PlaybackStatus::Stopped => return None,
    })
}

#[cfg(windows)]
fn apply_cover(
    window: &tauri::WebviewWindow,
    lock: &Arc<Mutex<()>>,
    generation: &Arc<AtomicU64>,
    expected: u64,
    cover: Option<tauri_plugin_thumbar::Cover>,
) {
    use tauri_plugin_thumbar::ThumbarExt;
    let window = window.clone();
    let lock = lock.clone();
    let generation = generation.clone();
    drop(tauri::async_runtime::spawn_blocking(move || {
        let Ok(_guard) = lock.lock() else {
            return;
        };
        if generation.load(Ordering::SeqCst) != expected {
            return;
        }
        if let Err(error) = window.app_handle().thumbar().set_cover(&window, cover) {
            crate::infrastructure::diagnostics::warn("thumbar.cover", error);
        }
    }));
}

#[cfg(not(windows))]
pub struct ThumbarControls;

#[cfg(not(windows))]
impl ThumbarControls {
    pub fn new(
        _: &tauri::WebviewWindow,
        _: Sender<Command>,
        _: crate::infrastructure::covers::CoverRuntime,
    ) -> AppResult<Self> {
        Ok(Self)
    }

    pub fn update(&mut self, _: &PlayerSnapshot) -> AppResult<()> {
        Ok(())
    }

    pub fn set_theme(&mut self, _: tauri::Theme) -> AppResult<()> {
        Ok(())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::model::Track;

    fn snapshot(status: PlaybackStatus, position_ms: u64, duration_ms: u64) -> PlayerSnapshot {
        PlayerSnapshot {
            status,
            position_ms,
            duration_ms,
            index: Some(0),
            queue: vec![
                Track::from_music(nons_music_adapter_sdk::identity::MusicTrack {
                    title: "歌曲".into(),
                    aliases: vec![],
                    artist: "歌手".into(),
                    artists: vec![],
                    album: "专辑".into(),
                    album_reference: None,
                    duration_ms,
                    cover: String::new().into(),
                    reference: nons_music_adapter_sdk::identity::EntityRef {
                        source: "netease".to_string().try_into().unwrap(),
                        kind: nons_music_adapter_sdk::identity::EntityKind::Track,
                        id: "1".to_string().try_into().unwrap(),
                    },
                    associations: vec![],
                    lyric_identifiers: vec![],
                    unavailable_reason: None,
                })
                .unwrap(),
            ]
            .into(),
            ..Default::default()
        }
    }

    #[test]
    fn progress_is_hidden_without_a_track_or_duration() {
        assert_eq!(progress_for(&PlayerSnapshot::default()), None);
        assert_eq!(
            progress_for(&snapshot(PlaybackStatus::Playing, 10_000, 0)),
            None
        );
        assert_eq!(
            progress_for(&snapshot(PlaybackStatus::Stopped, 10_000, 180_000)),
            None
        );
    }

    #[test]
    fn cover_requires_the_enabled_setting_and_a_track() {
        let mut state = snapshot(PlaybackStatus::Playing, 0, 180_000);
        assert_eq!(cover_for(&state), None);

        state.playback_options.taskbar_cover = true;
        assert_eq!(
            cover_for(&state),
            Some((state.queue[0].key.clone(), String::new()))
        );

        state.index = None;
        assert_eq!(cover_for(&state), None);
    }

    #[test]
    fn progress_maps_status_and_percent() {
        use tauri_plugin_thumbar::{Progress, ProgressState};

        assert_eq!(
            progress_for(&snapshot(PlaybackStatus::Playing, 45_000, 180_000)),
            Some(Progress::normal(25))
        );
        assert_eq!(
            progress_for(&snapshot(PlaybackStatus::Paused, 45_000, 180_000)),
            Some(Progress::paused(25))
        );
        assert_eq!(
            progress_for(&snapshot(PlaybackStatus::Buffering, 45_000, 180_000)),
            Some(Progress::indeterminate())
        );
        assert_eq!(
            progress_for(&snapshot(PlaybackStatus::Error, 45_000, 180_000)),
            Some(Progress::error(25))
        );
        assert_eq!(
            progress_for(&snapshot(PlaybackStatus::Playing, 180_000, 180_000))
                .unwrap()
                .state,
            ProgressState::Normal
        );
        assert_eq!(
            progress_for(&snapshot(PlaybackStatus::Playing, 200_000, 180_000))
                .unwrap()
                .percent,
            Some(100)
        );
    }
}
