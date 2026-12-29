use super::{database::Database, music::SongService};
use crate::{
    model::AppResult,
    player::{Command, Player},
};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use tauri::Emitter;

#[derive(Clone)]
pub struct Context {
    pub id: String,
    pub name: String,
    pub generation: u64,
    pub permissions: HashSet<String>,
    pub file_roots: Vec<String>,
    pub ipc_channels: Vec<String>,
    pub process_programs: Vec<String>,
    pub plugin_dir: std::path::PathBuf,
    pub http: Arc<super::http::Http>,
    pub transfers: Arc<super::transfers::Transfers>,
    pub processes: Arc<super::processes::Processes>,
    pub ipc: Arc<super::ipc::Ipc>,
    pub audio_analysis: Arc<super::audio_analysis::AudioAnalysis>,
    pub dialogs: Arc<super::dialogs::Dialogs>,
    pub windows: Arc<super::windows::Windows>,
    pub window_exports: std::collections::BTreeMap<String, String>,
    pub active: Arc<AtomicBool>,
    pub cancel: tokio_util::sync::CancellationToken,
    pub database: Arc<Database>,
    pub configurations: Arc<super::configuration::Configurations>,
    pub files: Arc<super::files::Files>,
    pub songs: Arc<SongService>,
    pub player: Arc<Player>,
    pub waveforms: Arc<crate::playback::waveform::WaveformService>,
    pub loudness: Arc<crate::playback::loudness::LoudnessService>,
    pub lyrics: Arc<crate::lyrics::LyricService>,
    pub lyrics_state: Arc<super::playback_events::LyricsState>,
    pub app: tauri::AppHandle,
    pub event_budget: Arc<std::sync::Mutex<(Instant, usize)>>,
    pub diagnostic_budget: Arc<std::sync::Mutex<(Instant, usize)>>,
    pub cache_budget: Arc<std::sync::Mutex<(Instant, usize)>>,
    pub diagnostics: Arc<super::diagnostics::PluginDiagnostics>,
}
impl Context {
    async fn file_location(&self, args: Value) -> AppResult<Value> {
        let context = self.clone();
        tauri::async_runtime::spawn_blocking(move || {
            context.files.call_with_access(
                &context.id,
                context.generation,
                "files.resolve",
                &args,
                &context.active,
                context.file_roots.iter().any(|r| r == "*"),
            )
        })
        .await
        .inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("plugins.files.resolve.worker_join", error);
        })
        .map_err(|_| "文件路径解析失败")?
    }
    pub fn deactivate(&self) {
        self.active.store(false, Ordering::SeqCst);
        self.cancel.cancel();
    }
    pub fn check(&self, permission: Option<&str>) -> AppResult<()> {
        if !self.active.load(Ordering::SeqCst) {
            return Err("插件已卸载或禁用".into());
        }
        if permission.is_some_and(|p| !self.permissions.contains(p)) {
            return Err("插件缺少所需权限".into());
        }
        Ok(())
    }
    pub async fn call(&self, operation: &str, args: &str) -> AppResult<String> {
        let args: Value = serde_json::from_str(args)
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("plugins.call.parse_arguments", error);
            })
            .map_err(|_| "插件参数必须为 JSON")?;
        let result = match operation {
            op if op.starts_with("process.") => {
                self.check(Some("process:spawn"))?;
                self.processes.call(self, operation, &args).await?
            }
            op if op.starts_with("ipc.") => {
                self.check(Some("ipc:connect"))?;
                self.ipc.call(self, operation, &args).await?
            }
            op if op.starts_with("audio.") => {
                self.check(Some("audio:analyze"))?;
                self.audio_analysis.call(self, operation, &args).await?
            }
            "runtime.info" => {
                self.check(None)?;
                json!({
                    "platform": std::env::consts::OS,
                    "arch": std::env::consts::ARCH,
                    "pid": std::process::id(),
                })
            }
            "ui.toast" => self.dialogs.toast(self, &args)?,
            "ui.dialog" => self.dialogs.dialog(self, &args).await?,
            "ui.open-url" => self.dialogs.open_url(self, &args)?,
            op if op.starts_with("windows.") => {
                self.check(Some("window:manage"))?;
                self.windows.call(self, operation, &args).await?
            }
            "diagnostic.report" => {
                self.check(None)?;
                super::diagnostics::report(
                    &self.id,
                    &self.diagnostic_budget,
                    &self.diagnostics,
                    args,
                )?;
                Value::Null
            }
            "files.pick-audio" => super::audio_files::pick(self, &args).await?,
            "accounts.credential-read" => {
                self.check(Some("account:credentials"))?;
                self.songs.account_credentials(&args).await?
            }
            "clipboard.read-text" => {
                self.check(Some("clipboard:read"))?;
                let app = self.app.clone();
                let text =
                    tauri::async_runtime::spawn_blocking(move || super::clipboard::read_text(&app))
                        .await
                        .map_err(|e| e.to_string())??;
                self.check(Some("clipboard:read"))?;
                Value::String(text)
            }
            "http.request" => self.http.request(&args, &self.cancel).await?,
            op if op.starts_with("secrets.") => {
                self.check(Some("secrets"))?;
                let id = self.id.clone();
                let op = op.to_string();
                let active = self.active.clone();
                let database = self.database.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    if !active.load(Ordering::SeqCst) {
                        return Err("插件已停用".into());
                    }
                    super::secrets::call(&id, &op, &args, &database, &active)
                })
                .await
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn(
                        "plugins.secrets.call.worker_join",
                        error,
                    );
                })
                .map_err(|_| "凭据操作失败")??
            }
            "transfers.start" | "transfers.get" | "transfers.cancel" | "transfers.pause"
            | "transfers.resume" => self.transfers.call(self.clone(), operation, &args)?,
            "config.get" | "config.update" | "config.reset" => {
                self.check(Some("config"))?;
                let snapshot = if operation == "config.get" {
                    self.configurations.snapshot(&self.id)?
                } else {
                    let revision = args
                        .get("revision")
                        .and_then(Value::as_u64)
                        .ok_or("缺少配置修订号")?;
                    let patch = if operation == "config.update" {
                        Some(
                            args.get("patch")
                                .and_then(Value::as_object)
                                .ok_or("配置修改必须为对象")?
                                .clone(),
                        )
                    } else {
                        None
                    };
                    let keys = args
                        .get("keys")
                        .map(|v| {
                            serde_json::from_value(v.clone())
                                .inspect_err(|error| {
                                    crate::infrastructure::diagnostics::warn(
                                        "plugin.configuration.keys_decode",
                                        error,
                                    );
                                })
                                .map_err(|_| "配置键列表无效")
                        })
                        .transpose()?;
                    self.configurations
                        .change(&self.id, revision, patch, keys)?
                };
                serde_json::to_value(snapshot).map_err(|e| e.to_string())?
            }
            op if op.starts_with("files.") => {
                self.check(None)?;
                if matches!(
                    op,
                    "files.read" | "files.write" | "files.close" | "files.truncate" | "files.roots"
                ) {
                    if !self.permissions.contains("files:data")
                        && !self.permissions.contains("files:selected")
                    {
                        return Err("插件缺少文件权限".into());
                    }
                } else {
                    self.check(Some(
                        if args.get("root").and_then(Value::as_str) == Some("data") {
                            "files:data"
                        } else {
                            "files:selected"
                        },
                    ))?;
                }
                if op == "files.play" {
                    self.check(Some("player:control"))?;
                    let location = self.file_location(args.clone()).await?;
                    let mut track: crate::model::Track =
                        serde_json::from_value(args.get("track").ok_or("缺少歌曲信息")?.clone())
                            .inspect_err(|error| {
                                crate::infrastructure::diagnostics::warn(
                                    "plugins.files.play.parse_track",
                                    error,
                                );
                            })
                            .map_err(|_| "歌曲信息无效")?;
                    let path = location["path"]
                        .as_str()
                        .ok_or("文件路径不可用")?
                        .to_string();
                    use sha2::{Digest, Sha256};
                    track.key = format!("local:{:x}", Sha256::digest(path.as_bytes()));
                    track.source = crate::model::TrackSource::Local {
                        path,
                        netease_id: None,
                        cue: None,
                    };
                    self.check(Some("player:control"))?;
                    self.player.send(Command::Queue(vec![track], 0))?;
                    Value::Null
                } else if op == "files.open-directory" {
                    let location = self
                        .file_location(json!({"root":args.get("root"),"path":if args.get("root").and_then(Value::as_str) == Some("*") { args.get("path").and_then(Value::as_str).ok_or("任意目录访问须提供绝对路径")? } else { "" }}))
                        .await?;
                    self.check(None)?;
                    tauri_plugin_opener::OpenerExt::opener(&self.app)
                        .open_path(location["path"].as_str().ok_or("目录不可用")?, None::<&str>)
                        .map_err(|e| e.to_string())?;
                    Value::Null
                } else if op == "files.roots" {
                    let mut roots = Vec::new();
                    if self.permissions.contains("files:data") {
                        roots.push(serde_json::json!({"id":"data","writable":true}));
                    }
                    if self.file_roots.iter().any(|r| r == "*") {
                        roots.push(json!({"id":"*","writable":true}));
                    }
                    if self.permissions.contains("files:selected") {
                        roots.extend(
                            self.files
                                .grants(&self.id)?
                                .into_iter()
                                .map(|g| serde_json::json!({"id":g.id,"writable":g.writable})),
                        );
                    }
                    serde_json::to_value(roots).map_err(|e| e.to_string())?
                } else {
                    let files = self.files.clone();
                    let id = self.id.clone();
                    let generation = self.generation;
                    let active = self.active.clone();
                    let operation = op.to_string();
                    let unrestricted = self.file_roots.iter().any(|r| r == "*");
                    tauri::async_runtime::spawn_blocking(move || {
                        files.call_with_access(
                            &id,
                            generation,
                            &operation,
                            &args,
                            &active,
                            unrestricted,
                        )
                    })
                    .await
                    .map_err(|e| e.to_string())??
                }
            }
            "music.sources" => {
                self.check(Some("music:metadata"))?;
                serde_json::to_value(
                    self.songs
                        .music
                        .adapters
                        .descriptors()
                        .map_err(|e| e.to_string())?,
                )
                .map_err(|e| e.to_string())?
            }
            "cache.invalidate" => {
                self.check(Some("music:metadata"))?;
                {
                    let mut budget = self
                        .cache_budget
                        .lock()
                        .inspect_err(|error| {
                            crate::infrastructure::diagnostics::warn(
                                "plugins.cache.invalidate.lock_budget",
                                error,
                            );
                        })
                        .map_err(|_| "缓存失效限制不可用")?;
                    if budget.0.elapsed() >= Duration::from_secs(1) {
                        *budget = (Instant::now(), 0);
                    }
                    if budget.1 >= 8 {
                        return Err("缓存失效请求过于频繁".into());
                    }
                    budget.1 += 1;
                }
                let Some(paths) =
                    crate::music::events::parse_cache_invalidation_paths(args.get("paths"))
                        .map_err(|_| "缓存失效路径无效")?
                else {
                    return Ok("null".into());
                };
                if let Some(raw_source) = args.get("source").filter(|v| !v.is_null()) {
                    let source: crate::music::identity::SourceId =
                        serde_json::from_value(raw_source.clone())
                            .inspect_err(|error| {
                                crate::infrastructure::diagnostics::warn(
                                    "plugins.cache.invalidate.parse_source",
                                    error,
                                );
                            })
                            .map_err(|_| "音乐来源无效")?;
                    if source.as_str() == "local" {
                        return Err("不允许失效本地曲库缓存".into());
                    }
                    self.songs
                        .music
                        .adapters
                        .stamp(&source)
                        .map_err(|e| e.to_string())?;
                    self.songs
                        .music
                        .adapters
                        .invalidate_source_cache(source, paths);
                } else {
                    self.songs.invalidate();
                }
                Value::Null
            }
            "music.read-track" => {
                self.check(Some("music:metadata"))?;
                let reference: crate::music::identity::EntityRef =
                    serde_json::from_value(args.get("reference").ok_or("缺少曲目引用")?.clone())
                        .inspect_err(|error| {
                            crate::infrastructure::diagnostics::warn(
                                "plugins.music.read_track.parse_reference",
                                error,
                            );
                        })
                        .map_err(|_| "曲目引用无效")?;
                serde_json::to_value(self.songs.read_track(&reference).await?)
                    .map_err(|e| e.to_string())?
            }
            "music.query" | "music.write" => {
                let source: crate::music::identity::SourceId =
                    serde_json::from_value(args.get("source").ok_or("缺少音乐来源")?.clone())
                        .inspect_err(|error| {
                            crate::infrastructure::diagnostics::warn(
                                "plugins.music.query.parse_source",
                                error,
                            );
                        })
                        .map_err(|_| "音乐来源无效")?;
                let request: crate::music::business::BusinessRequest =
                    serde_json::from_value(args.get("request").ok_or("缺少音乐请求")?.clone())
                        .inspect_err(|error| {
                            crate::infrastructure::diagnostics::warn(
                                "plugins.music.query.parse_request",
                                error,
                            );
                        })
                        .map_err(|_| "音乐请求无效")?;
                self.check(Some(if request.is_write() {
                    "music:write"
                } else if request.requires_account() {
                    "music:library"
                } else {
                    "music:metadata"
                }))?;
                if request.is_write() != (operation == "music.write") {
                    return Err("音乐操作类型无效".into());
                }
                let response = self
                    .songs
                    .music
                    .query(
                        &source,
                        &request,
                        args.get("refresh")
                            .and_then(serde_json::Value::as_bool)
                            .unwrap_or(false),
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                self.check(None)?;
                if request.is_write() {
                    crate::music::events::emit_write(&self.app, &source, &request);
                }
                serde_json::to_value(response).map_err(|e| e.to_string())?
            }
            "events.emit" => {
                self.check(None)?;
                let name = text(&args, "event")?;
                if name.len() > 64
                    || name.is_empty()
                    || !name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                {
                    return Err("事件名称无效".into());
                }
                let mut budget = self
                    .event_budget
                    .lock()
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn(
                            "plugins.events.emit.lock_budget",
                            error,
                        );
                    })
                    .map_err(|_| "事件限制不可用")?;
                if budget.0.elapsed() >= Duration::from_secs(1) {
                    *budget = (Instant::now(), 0);
                }
                budget.1 += 1;
                if budget.1 > 32 {
                    return Err("插件事件发送过于频繁".into());
                }
                self.app.emit("plugin-event", json!({"pluginId":self.id,"generation":self.generation,"namespace":format!("plugin:{}:{name}",self.id),"event":name,"payload":args.get("payload").unwrap_or(&Value::Null)})).map_err(|e| e.to_string())?;
                Value::Null
            }
            "storage.get" | "storage.set" | "storage.delete" => {
                self.check(Some("storage"))?;
                let key = text(&args, "key")?;
                match operation {
                    "storage.get" => self
                        .database
                        .get(&self.id, key)?
                        .map(|s| serde_json::from_str(&s).map_err(|e| e.to_string()))
                        .transpose()?
                        .unwrap_or(Value::Null),
                    "storage.set" => {
                        self.database.set(
                            &self.id,
                            key,
                            &serde_json::to_string(args.get("value").ok_or("缺少存储值")?)
                                .map_err(|e| e.to_string())?,
                        )?;
                        Value::Null
                    }
                    _ => {
                        self.database.delete(&self.id, key)?;
                        Value::Null
                    }
                }
            }
            "player.read" => {
                self.check(Some("player:read"))?;
                let bootstrap = self.player.bootstrap()?;
                player_read_payload(&bootstrap)?
            }
            "player.queue" => {
                self.check(Some("player:read"))?;
                let (offset, limit, include_shuffle_order) = parse_queue_args(&args)?;
                let bootstrap = self.player.bootstrap()?;
                player_queue_payload(&bootstrap, offset, limit, include_shuffle_order)?
            }
            "player.devices" => {
                self.check(Some("player:read"))?;
                let current = self.player.bootstrap()?.state.device_id;
                let devices = self.player.output_devices_async().await?;
                self.check(Some("player:read"))?;
                json!({
                    "deviceId": current,
                    "devices": devices,
                })
            }
            "player.set-device" => {
                self.check(Some("player:control"))?;
                let device_id = match args.get("deviceId") {
                    None | Some(Value::Null) => None,
                    Some(Value::String(id)) => {
                        if id.is_empty() || id.len() > 512 {
                            return Err("输出设备标识无效".into());
                        }
                        Some(id.clone())
                    }
                    Some(_) => return Err("输出设备标识必须为字符串或 null".into()),
                };
                self.player.set_device_async(device_id.clone()).await?;
                self.check(Some("player:control"))?;
                json!({ "deviceId": self.player.bootstrap()?.state.device_id })
            }
            "player.set-options" => {
                self.check(Some("player:control"))?;
                let current = self.player.snapshot()?.playback_options;
                let next = apply_playback_options_patch(current, &args)?;
                self.player.set_options_async(next).await?;
                self.check(Some("player:control"))?;
                serde_json::to_value(next).map_err(|e| e.to_string())?
            }
            "player.dsp" => {
                self.check(Some("player:read"))?;
                let options = self.player.dsp_options()?;
                json!({
                    "options": options,
                    "graphicEq10FreqsHz": crate::playback::native_audio::dsp::GRAPHIC_EQ_10_FREQS_HZ,
                    "graphicEq10Q": crate::playback::native_audio::dsp::GRAPHIC_EQ_10_Q,
                })
            }
            "player.set-dsp" => {
                self.check(Some("player:control"))?;
                let options: crate::playback::native_audio::dsp::AudioDspOptions =
                    serde_json::from_value(args.clone()).map_err(|_| "音频 DSP 参数无效")?;
                let saved = self.player.set_dsp_options_async(options).await?;
                self.check(Some("player:control"))?;
                serde_json::to_value(saved).map_err(|e| e.to_string())?
            }
            "player.loudness" => {
                self.check(Some("player:read"))?;
                let bootstrap = self.player.bootstrap()?;
                let track = match args.get("key") {
                    None | Some(Value::Null) => bootstrap
                        .state
                        .index
                        .and_then(|i| bootstrap.queue.queue.get(i))
                        .cloned(),
                    Some(Value::String(k)) if !k.trim().is_empty() && k.len() <= 512 => {
                        let found = bootstrap.queue.queue.iter().find(|t| t.key == *k).cloned();
                        if found.is_none() {
                            return Err("只能读取当前播放队列中曲目的响度信息".into());
                        }
                        found
                    }
                    Some(_) => return Err("曲目标识无效".into()),
                };
                let result = match track {
                    Some(track) => {
                        self.loudness
                            .resolve_and_measure(track, None, self.cancel.clone())
                            .await?
                    }
                    None => crate::playback::loudness::LoudnessMetadata::unavailable(String::new()),
                };
                self.check(Some("player:read"))?;
                serde_json::to_value(result).map_err(|e| e.to_string())?
            }
            "player.transition" => {
                self.check(Some("player:read"))?;
                let plan = self.player.transition_plan()?;
                serde_json::to_value(plan).map_err(|e| e.to_string())?
            }
            "player.set-transition" => {
                self.check(Some("player:control"))?;
                let plan: crate::playback::native_audio::dsp::TransitionPlan =
                    serde_json::from_value(args.clone()).map_err(|_| "过渡计划参数无效")?;
                let applied = self.player.set_transition_plan_async(plan).await?;
                self.check(Some("player:control"))?;
                serde_json::to_value(applied).map_err(|e| e.to_string())?
            }
            "player.clear-transition" => {
                self.check(Some("player:control"))?;
                self.player.clear_transition_plan_async().await?;
                Value::Null
            }
            "player.waveform" => {
                self.check(Some("player:read"))?;
                let quality = match args.get("quality") {
                    None | Some(Value::Null) => None,
                    Some(Value::String(q)) if !q.trim().is_empty() && q.len() <= 64 => {
                        Some(q.clone())
                    }
                    Some(_) => return Err("音质参数无效".into()),
                };
                let bootstrap = self.player.bootstrap()?;
                let requested_key = match args.get("key") {
                    None | Some(Value::Null) => bootstrap
                        .state
                        .index
                        .and_then(|i| bootstrap.queue.queue.get(i))
                        .map(|t| t.key.clone()),
                    Some(Value::String(k)) if !k.trim().is_empty() && k.len() <= 512 => {
                        if !bootstrap.queue.queue.iter().any(|t| t.key == *k) {
                            return Err("只能读取当前播放队列中曲目的波形".into());
                        }
                        Some(k.clone())
                    }
                    Some(_) => return Err("曲目标识无效".into()),
                };
                let result = match requested_key {
                    Some(key) => {
                        self.waveforms
                            .peaks_scoped(key, quality, self.cancel.clone())
                            .await?
                    }
                    None => crate::playback::waveform::WaveformResult {
                        key: String::new(),
                        status: crate::playback::waveform::WaveformStatus::Unavailable,
                        peaks: Vec::new(),
                    },
                };
                self.check(Some("player:read"))?;
                serde_json::to_value(result).map_err(|e| e.to_string())?
            }
            "player.lyrics" => {
                self.check(Some("lyrics:read"))?;
                let snapshot = self
                    .lyrics_state
                    .read_current(&self.player, &self.lyrics)
                    .await?;
                serde_json::to_value(snapshot).map_err(|e| e.to_string())?
            }
            "music.play-track" => {
                self.check(Some("player:control"))?;
                self.check(Some("music:metadata"))?;
                let next = match text(&args, "mode")? {
                    "now" => false,
                    "next" => true,
                    _ => return Err("不支持的播放方式".into()),
                };
                let reference =
                    serde_json::from_value(args.get("reference").ok_or("缺少曲目引用")?.clone())
                        .inspect_err(|error| {
                            crate::infrastructure::diagnostics::warn(
                                "plugins.player.enqueue.parse_reference",
                                error,
                            );
                        })
                        .map_err(|_| "曲目引用无效")?;
                let track =
                    crate::model::Track::from_music(self.songs.read_track(&reference).await?)
                        .map_err(|e| e.to_string())?;
                self.check(Some("player:control"))?;
                self.player.send(if next {
                    Command::PlayNext(vec![track])
                } else {
                    Command::Queue(vec![track], 0)
                })?;
                Value::Null
            }
            "music.play-queue" => {
                self.check(Some("player:control"))?;
                self.check(Some("music:metadata"))?;
                let (references, start_index, next) = parse_play_queue_args(&args)?;
                let mut tracks = Vec::with_capacity(references.len());
                for reference in references {
                    let music_track = self.songs.read_track(&reference).await?;
                    tracks.push(
                        crate::model::Track::from_music(music_track).map_err(|e| e.to_string())?,
                    );
                    self.check(Some("player:control"))?;
                }
                self.player.send(if next {
                    Command::PlayNext(tracks)
                } else {
                    Command::Queue(tracks, start_index)
                })?;
                Value::Null
            }
            "player.control" => {
                self.check(Some("player:control"))?;
                let bootstrap = self.player.bootstrap()?;
                let command = parse_player_control_command(&args, &bootstrap)?;
                self.player
                    .send_external_typed(command)
                    .await
                    .map_err(String::from)?;
                Value::Null
            }
            _ => return Err("未知 Host Capability".into()),
        };
        self.check(None)?;
        let result = serde_json::to_string(&result).map_err(|e| e.to_string())?;
        Ok(result)
    }
}

const MAX_PLUGIN_QUEUE_PAGE: usize = 500;
const DEFAULT_PLUGIN_QUEUE_PAGE: usize = 200;
const MAX_PLUGIN_PLAY_QUEUE: usize = 200;
const MAX_PLUGIN_SHUFFLE_ORDER_DEFAULT: usize = 500;

fn public_up_next(bootstrap: &crate::playback::publication::PlayerBootstrap) -> Option<Value> {
    let index = bootstrap.state.index?;
    let queue_len = bootstrap.queue.queue.len();
    if index >= queue_len {
        return None;
    }
    let next_index = if bootstrap.state.shuffle {
        let slot = bootstrap
            .queue
            .shuffle_order
            .iter()
            .position(|i| *i == index)?;
        crate::model::following_index(
            Some(slot),
            bootstrap.queue.shuffle_order.len(),
            crate::model::RepeatMode::All,
        )
        .and_then(|s| bootstrap.queue.shuffle_order.get(s).copied())
    } else {
        crate::model::following_index(Some(index), queue_len, bootstrap.state.repeat_mode)
    }?;
    bootstrap
        .queue
        .queue
        .get(next_index)
        .map(crate::playback::tracking::PublicTrack::from_track)
        .and_then(|t| serde_json::to_value(t).ok())
}

pub(super) fn player_read_payload(
    bootstrap: &crate::playback::publication::PlayerBootstrap,
) -> AppResult<Value> {
    let state = &bootstrap.state;
    let current = state
        .index
        .and_then(|i| bootstrap.queue.queue.get(i))
        .map(crate::playback::tracking::PublicTrack::from_track);
    let up_next = public_up_next(bootstrap);
    Ok(json!({
        "sequence": state.sequence,
        "queueRevision": state.queue_revision,
        "revision": state.revision,
        "status": state.status,
        "index": state.index,
        "queueLength": bootstrap.queue.queue.len(),
        "positionMs": bootstrap.progress.value.position_ms,
        "durationMs": bootstrap.progress.value.duration_ms,
        "volume": state.volume,
        "shuffle": state.shuffle,
        "repeatMode": state.repeat_mode,
        "actualQuality": state.actual_quality,
        "playbackMode": state.playback_mode,
        "deviceId": state.device_id,
        "playbackOptions": state.playback_options,
        "error": state.error.as_ref().map(|_| "playback_error"),
        "track": current,
        "upNext": up_next,
    }))
}

pub(super) fn queue_changed_payload(
    bootstrap: &crate::playback::publication::PlayerBootstrap,
) -> Value {
    json!({
        "sequence": bootstrap.queue.sequence,
        "queueRevision": bootstrap.queue.queue_revision,
        "queueLength": bootstrap.queue.queue.len(),
        "index": bootstrap.state.index,
        "shuffle": bootstrap.state.shuffle,
        "repeatMode": bootstrap.state.repeat_mode,
        "upNext": public_up_next(bootstrap),
    })
}

fn parse_queue_args(args: &Value) -> AppResult<(usize, usize, Option<bool>)> {
    let offset = match args.get("offset") {
        None | Some(Value::Null) => 0,
        Some(v) => v
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or("offset 必须为非负整数")?,
    };
    let limit = match args.get("limit") {
        None | Some(Value::Null) => DEFAULT_PLUGIN_QUEUE_PAGE,
        Some(v) => v
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or("limit 必须为正整数")?,
    };
    if limit == 0 || limit > MAX_PLUGIN_QUEUE_PAGE {
        return Err(format!("limit 必须介于 1 和 {MAX_PLUGIN_QUEUE_PAGE}"));
    }
    let include_shuffle_order = match args.get("includeShuffleOrder") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err("includeShuffleOrder 必须为布尔值".into()),
    };
    Ok((offset, limit, include_shuffle_order))
}

fn player_queue_payload(
    bootstrap: &crate::playback::publication::PlayerBootstrap,
    offset: usize,
    limit: usize,
    include_shuffle_order: Option<bool>,
) -> AppResult<Value> {
    let total = bootstrap.queue.queue.len();
    let start = offset.min(total);
    let end = start.saturating_add(limit).min(total);
    let items: Vec<_> = bootstrap.queue.queue[start..end]
        .iter()
        .map(crate::playback::tracking::PublicTrack::from_track)
        .collect();
    let next_offset = (end < total).then_some(end);
    let emit_shuffle_order =
        include_shuffle_order.unwrap_or(total <= MAX_PLUGIN_SHUFFLE_ORDER_DEFAULT);
    let shuffle_order = emit_shuffle_order.then(|| bootstrap.queue.shuffle_order.as_ref().clone());
    Ok(json!({
        "sequence": bootstrap.queue.sequence,
        "queueRevision": bootstrap.queue.queue_revision,
        "index": bootstrap.state.index,
        "total": total,
        "offset": start,
        "limit": limit,
        "nextOffset": next_offset,
        "shuffle": bootstrap.state.shuffle,
        "repeatMode": bootstrap.state.repeat_mode,
        "shuffleOrder": shuffle_order,
        "upNext": public_up_next(bootstrap),
        "items": items,
    }))
}

fn apply_playback_options_patch(
    mut current: crate::model::PlaybackOptions,
    args: &Value,
) -> AppResult<crate::model::PlaybackOptions> {
    let object = args.as_object().ok_or("播放选项参数必须为对象")?;
    for (key, value) in object {
        match key.as_str() {
            "fades" => {
                current.fades = value.as_bool().ok_or("播放选项 fades 必须为布尔值")?;
            }
            "crossfade" => {
                current.crossfade = value.as_bool().ok_or("播放选项 crossfade 必须为布尔值")?;
            }
            "crossfadeMs" => {
                let ms = value
                    .as_u64()
                    .and_then(|v| u32::try_from(v).ok())
                    .ok_or("播放选项 crossfadeMs 必须为非负整数")?;
                if ms > crate::playback::native_audio::dsp::MAX_CROSSFADE_MS {
                    return Err(format!(
                        "crossfadeMs 不能超过 {}",
                        crate::playback::native_audio::dsp::MAX_CROSSFADE_MS
                    ));
                }
                current.crossfade_ms = ms;
            }
            "crossfadeCurve" => {
                let curve: crate::playback::native_audio::dsp::CrossfadeCurve =
                    serde_json::from_value(value.clone())
                        .map_err(|_| "crossfadeCurve 无效，应为 linear / equalPower / sCurve")?;
                current.crossfade_curve = curve;
            }
            "taskbarCover" => {
                current.taskbar_cover = value
                    .as_bool()
                    .ok_or("播放选项 taskbarCover 必须为布尔值")?;
            }
            "autoplay" => {
                current.autoplay = value.as_bool().ok_or("播放选项 autoplay 必须为布尔值")?;
            }
            "streamUseSystemProxy" => {
                current.stream_use_system_proxy = value
                    .as_bool()
                    .ok_or("播放选项 streamUseSystemProxy 必须为布尔值")?;
            }
            _ => return Err(format!("不支持的播放选项：{key}")),
        }
    }
    Ok(current)
}

fn parse_play_queue_args(
    args: &Value,
) -> AppResult<(Vec<crate::music::identity::EntityRef>, usize, bool)> {
    let references: Vec<crate::music::identity::EntityRef> =
        serde_json::from_value(args.get("references").ok_or("缺少曲目引用列表")?.clone())
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn(
                    "plugins.player.play_queue.parse_references",
                    error,
                );
            })
            .map_err(|_| "曲目引用列表无效")?;
    if references.is_empty() || references.len() > MAX_PLUGIN_PLAY_QUEUE {
        return Err(format!("曲目数量必须介于 1 和 {MAX_PLUGIN_PLAY_QUEUE}"));
    }
    let next = match args
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("replace")
    {
        "replace" => false,
        "next" => true,
        _ => return Err("不支持的播放队列模式".into()),
    };
    let start_index = match args.get("startIndex") {
        None | Some(Value::Null) => 0,
        Some(v) => v
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or("startIndex 必须为非负整数")?,
    };
    if !next && start_index >= references.len() {
        return Err("startIndex 超出曲目列表范围".into());
    }
    Ok((references, start_index, next))
}

fn parse_player_control_command(
    args: &Value,
    bootstrap: &crate::playback::publication::PlayerBootstrap,
) -> AppResult<Command> {
    match text(args, "action")? {
        "pause" => Ok(Command::Pause),
        "resume" => Ok(Command::Resume),
        "toggle" => Ok(Command::Toggle),
        "next" => Ok(Command::Next),
        "previous" => Ok(Command::Previous),
        "stop" => Ok(Command::Stop),
        "seek" => {
            let position_ms = args
                .get("positionMs")
                .and_then(Value::as_u64)
                .ok_or("缺少有效的 positionMs")?;
            Ok(Command::Seek(position_ms))
        }
        "volume" => {
            let volume = args
                .get("volume")
                .and_then(Value::as_f64)
                .ok_or("缺少有效的 volume")?;
            if !volume.is_finite() || !(0.0..=1.0).contains(&volume) {
                return Err("volume 必须介于 0 和 1".into());
            }
            Ok(Command::Volume(volume))
        }
        "shuffle" => {
            let queue_revision = args
                .get("queueRevision")
                .and_then(Value::as_u64)
                .ok_or("缺少有效的 queueRevision")?;
            let value = args
                .get("shuffle")
                .and_then(Value::as_bool)
                .ok_or("缺少有效的 shuffle")?;
            Ok(Command::SetShuffle {
                queue_revision,
                value,
            })
        }
        "repeat" => {
            let queue_revision = args
                .get("queueRevision")
                .and_then(Value::as_u64)
                .ok_or("缺少有效的 queueRevision")?;
            let mode: crate::model::RepeatMode =
                serde_json::from_value(args.get("repeatMode").ok_or("缺少 repeatMode")?.clone())
                    .map_err(|_| "repeatMode 无效，应为 off / all / one")?;
            Ok(Command::SetRepeat {
                queue_revision,
                mode,
            })
        }
        "jump" => {
            let queue_revision = args
                .get("queueRevision")
                .and_then(Value::as_u64)
                .ok_or("缺少有效的 queueRevision")?;
            if queue_revision != bootstrap.queue.queue_revision {
                return Err("播放队列已变化，请重新同步".into());
            }
            let key = if let Some(key) = args.get("key").and_then(Value::as_str) {
                key.to_owned()
            } else if let Some(index) = args
                .get("index")
                .and_then(Value::as_u64)
                .and_then(|n| usize::try_from(n).ok())
            {
                bootstrap
                    .queue
                    .queue
                    .get(index)
                    .map(|t| t.key.clone())
                    .ok_or("歌曲索引超出播放队列范围")?
            } else {
                return Err("jump 必须提供 key 或 index".into());
            };
            Ok(Command::JumpTrack {
                queue_revision,
                key,
            })
        }
        "remove" => {
            let queue_revision = args
                .get("queueRevision")
                .and_then(Value::as_u64)
                .ok_or("缺少有效的 queueRevision")?;
            if queue_revision != bootstrap.queue.queue_revision {
                return Err("播放队列已变化，请重新同步".into());
            }
            let index = args
                .get("index")
                .and_then(Value::as_u64)
                .and_then(|n| usize::try_from(n).ok())
                .ok_or("缺少有效的 index")?;
            let key = text(args, "key")?;
            let matched = bootstrap
                .queue
                .queue
                .get(index)
                .is_some_and(|t| t.key == key);
            if !matched {
                return Err("歌曲不在指定队列位置".into());
            }
            Ok(Command::Remove(index, key.to_owned()))
        }
        "clear" => {
            let queue_revision = args
                .get("queueRevision")
                .and_then(Value::as_u64)
                .ok_or("缺少有效的 queueRevision")?;
            if queue_revision != bootstrap.queue.queue_revision {
                return Err("播放队列已变化，请重新同步".into());
            }
            Ok(Command::Clear)
        }
        _ => Err("不支持的播放动作".into()),
    }
}

fn text<'a>(value: &'a Value, key: &str) -> AppResult<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("缺少参数 {key}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::{PlaybackOptions, PlaybackStatus, Progress, RepeatMode, Track, TrackSource},
        playback::publication::{PlayerBootstrap, PlayerProgress, PlayerQueue, PlayerState},
    };

    fn sample_bootstrap() -> PlayerBootstrap {
        let track = |idx: usize| Track {
            key: format!("local:track-{idx}"),
            title: format!("Track {idx}"),
            aliases: vec![],
            artists: vec![],
            artist: format!("Artist {idx}"),
            album: "Album".into(),
            duration_ms: 180_000,
            cover: nons_music_adapter_sdk::cover::CoverImage::default(),
            source: TrackSource::Local {
                path: format!("C:/secret/track-{idx}.flac"),
                netease_id: None,
                cue: None,
            },
        };
        PlayerBootstrap {
            state: PlayerState {
                sequence: 0,
                queue_revision: 0,
                revision: 0,
                playback_options: PlaybackOptions::default(),
                private_fm_session: None,
                shuffle: false,
                repeat_mode: RepeatMode::Off,
                index: Some(0),
                status: PlaybackStatus::Playing,
                volume: 0.7,
                device_id: None,
                output_status: Default::default(),
                actual_quality: None,
                playback_source: None,
                playback_mode: None,
                local_playback_available: false,
                local_playback_quality: None,
                error: Some("internal path leaked".into()),
                media_error: None,
            },
            queue: PlayerQueue {
                sequence: 0,
                queue_revision: 0,
                queue: vec![track(0), track(1), track(2)].into(),
                shuffle_order: Arc::default(),
            },
            progress: PlayerProgress {
                sequence: 0,
                value: Progress {
                    revision: 0,
                    position_ms: 12_345,
                    duration_ms: 180_000,
                    status: PlaybackStatus::Playing,
                },
            },
        }
    }

    #[test]
    fn player_read_and_queue_strip_local_paths_and_errors() {
        let bootstrap = sample_bootstrap();
        let read = player_read_payload(&bootstrap).expect("read payload");
        let serialized = read.to_string();
        assert!(!serialized.contains("C:/secret"));
        assert!(!serialized.contains("internal path leaked"));
        assert_eq!(read["error"], "playback_error");
        assert_eq!(read["queueLength"], 3);
        assert_eq!(read["upNext"]["key"], "local:track-1");
        assert_eq!(read["playbackOptions"]["crossfade"], false);

        let queue = player_queue_payload(&bootstrap, 1, 1, None).expect("queue payload");
        assert_eq!(queue["total"], 3);
        assert_eq!(queue["offset"], 1);
        assert_eq!(queue["nextOffset"], 2);
        assert_eq!(queue["items"].as_array().unwrap().len(), 1);
        assert_eq!(queue["items"][0]["key"], "local:track-1");
        assert!(!queue.to_string().contains("C:/secret"));
    }

    #[test]
    fn player_control_validates_volume_and_queue_revision() {
        let bootstrap = sample_bootstrap();
        assert!(parse_player_control_command(
            &json!({ "action": "volume", "volume": 1.2 }),
            &bootstrap
        )
        .is_err());
        assert!(parse_player_control_command(
            &json!({ "action": "volume", "volume": 0.5 }),
            &bootstrap
        )
        .is_ok());
        assert!(parse_player_control_command(
            &json!({ "action": "seek", "positionMs": 5000 }),
            &bootstrap
        )
        .is_ok());
        assert!(parse_player_control_command(
            &json!({ "action": "jump", "queueRevision": 99, "index": 1 }),
            &bootstrap
        )
        .is_err());
        assert!(parse_player_control_command(
            &json!({ "action": "jump", "queueRevision": 0, "index": 1 }),
            &bootstrap
        )
        .is_ok());
        assert!(parse_player_control_command(
            &json!({ "action": "remove", "queueRevision": 0, "index": 0, "key": "local:wrong" }),
            &bootstrap
        )
        .is_err());
        assert!(parse_player_control_command(
            &json!({ "action": "repeat", "queueRevision": 0, "repeatMode": "all" }),
            &bootstrap
        )
        .is_ok());
    }

    #[test]
    fn playback_options_patch_rejects_unknown_fields() {
        let current = PlaybackOptions::default();
        let next =
            apply_playback_options_patch(current, &json!({ "crossfade": true, "autoplay": true }))
                .expect("valid patch");
        assert!(next.crossfade);
        assert!(next.autoplay);
        assert!(!next.fades);
        assert!(apply_playback_options_patch(current, &json!({ "unknown": true })).is_err());
    }

    #[test]
    fn queue_args_enforce_page_bounds() {
        assert!(parse_queue_args(&json!({ "limit": 0 })).is_err());
        assert!(parse_queue_args(&json!({ "limit": MAX_PLUGIN_QUEUE_PAGE + 1 })).is_err());
        assert_eq!(
            parse_queue_args(&json!({ "offset": 10, "limit": 50, "includeShuffleOrder": true }))
                .expect("valid args"),
            (10, 50, Some(true))
        );
    }

    #[test]
    fn play_queue_args_enforce_bounds_and_start_index() {
        assert!(parse_play_queue_args(&json!({ "references": [] })).is_err());
        assert!(parse_play_queue_args(&json!({
            "references": [{ "source": "netease", "kind": "track", "id": "1" }],
            "startIndex": 1
        }))
        .is_err());
        let (refs, start, next) = parse_play_queue_args(&json!({
            "references": [{ "source": "netease", "kind": "track", "id": "1" }],
            "mode": "next"
        }))
        .expect("valid play-queue args");
        assert_eq!(refs.len(), 1);
        assert_eq!(start, 0);
        assert!(next);
    }

    #[test]
    fn queue_changed_payload_is_lightweight_and_tracks_repeat_mode() {
        let mut bootstrap = sample_bootstrap();
        bootstrap.state.index = Some(2);
        bootstrap.state.repeat_mode = RepeatMode::All;
        let payload = queue_changed_payload(&bootstrap);
        assert_eq!(payload["queueLength"], 3);
        assert_eq!(payload["upNext"]["key"], "local:track-0");
        assert!(payload.get("items").is_none());
    }
}
