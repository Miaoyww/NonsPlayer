use super::{extension_store, ipc, nons_account, state::Backend, telemetry, updates};
#[cfg(desktop)]
use crate::platform::{autostart, desktop, main_webview, notifications};
use crate::{
    local_folders,
    lyrics::{self, lyric_cache},
    player::Player,
    plugins, storage,
};
use std::{path::PathBuf, sync::Arc};
use tauri::Manager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    crate::infrastructure::diagnostics::enable_backtraces();
    crate::infrastructure::http::ensure_crypto_provider();
    crate::performance::start_clock();
    #[cfg(windows)]
    if std::env::args().any(|arg| arg == "--remove-autostart") {
        if let Err(error) = autostart::cleanup() {
            eprintln!("清理开机自启失败：{error}");
            std::process::exit(1);
        }
        return;
    }
    #[cfg(not(feature = "plugin-probe"))]
    #[cfg_attr(not(desktop), allow(unused_mut))]
    let mut context = tauri::generate_context!();
    #[cfg(feature = "plugin-probe")]
    let mut context = {
        let mut context = tauri::generate_context!();
        context.config_mut().app.windows[0].visible = false;
        context
    };
    if let Err(error) = crate::infrastructure::directories::initialize() {
        eprintln!("初始化程序数据目录失败：{error}");
        std::process::exit(1);
    }
    #[cfg(windows)]
    for window in &mut context.config_mut().app.windows {
        if window.label == "main" {
            let args = window
                .additional_browser_args
                .as_deref()
                .unwrap_or("--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection");
            // Native SMTC owns system controls; Chromium must not publish a second session.
            let args = if args.contains("--disable-features=") {
                args.replacen(
                    "--disable-features=",
                    "--disable-features=HardwareMediaKeyHandling,",
                    1,
                )
            } else {
                format!("{args} --disable-features=HardwareMediaKeyHandling")
            };
            // Playback also starts from native SMTC while the page is hidden.
            window.additional_browser_args =
                Some(format!("{args} --autoplay-policy=no-user-gesture-required"));
        }
    }
    #[cfg(desktop)]
    if autostart::launched_by_autostart() {
        for window in &mut context.config_mut().app.windows {
            if window.label == "main" {
                window.visible = false;
            }
        }
    }
    #[cfg(desktop)]
    for window in &mut context.config_mut().app.windows {
        // Desktop windows are created in setup() after SQLite opens so initial UI settings
        // are injected before the first JS module executes.
        window.create = false;
    }
    let specta = ipc::specta_builder();
    let invoke_handler = specta.invoke_handler();
    let builder = tauri::Builder::default().plugin(tauri_plugin_updater::Builder::new().build());
    #[cfg(desktop)]
    let builder = if crate::performance::root().is_some() {
        builder
    } else {
        builder.plugin(desktop::single_instance())
    };
    #[cfg(desktop)]
    let builder = builder
        .plugin(
            tauri_plugin_autostart::Builder::new()
                .app_name(autostart::ENTRY_NAME)
                .arg(autostart::LAUNCH_ARG)
                .build(),
        )
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(main_webview::background_shortcut)
                .build(),
        )
        .on_window_event(desktop::on_window_event);
    #[cfg(windows)]
    let builder = builder.plugin(tauri_plugin_thumbar::init());
    #[cfg(target_os = "android")]
    let builder = builder
        .plugin(crate::platform::android::init())
        .plugin(tauri_plugin_android_fs::init());
    let app = builder
        .register_uri_scheme_protocol("plugin", plugins::protocol)
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            specta.mount_events(app)?;
            crate::infrastructure::diagnostics::initialize(app.handle());
            #[cfg(desktop)]
            if let Err(error) = autostart::refresh_registration(app.handle()) {
                crate::infrastructure::diagnostics::warn("autostart.refresh_registration", error);
            }
            #[cfg(not(feature = "plugin-probe"))]
            let data = match crate::infrastructure::directories::portable() {
                Some(data) => data.to_path_buf(),
                None => app.path().app_data_dir()?,
            };
            let cache_directory = match crate::infrastructure::directories::portable() {
                Some(data) => data.join("cache"),
                None => app.path().app_cache_dir()?,
            };
            let log_directory = crate::infrastructure::directories::log_directory(app.handle())?;
            #[cfg(feature = "plugin-probe")]
            let data = plugins::probe::directory();
            std::fs::create_dir_all(&data)?;
            log::info!(
                target: "nons::lifecycle",
                "application_started version={} logs={}",
                env!("CARGO_PKG_VERSION"),
                log_directory.display()
            );
            std::panic::set_hook(Box::new(move |info| {
                crate::infrastructure::diagnostics::panic(info);
            }));
            std::fs::create_dir_all(&cache_directory)?;
            crate::wasm_runtime::configure_compilation_cache(&cache_directory);
            let covers = cache_directory.join("covers");
            std::fs::create_dir_all(&covers)?;
            app.asset_protocol_scope().allow_directory(&covers, true)?;
            let avatars = cache_directory.join("avatars");
            std::fs::create_dir_all(&avatars)?;
            app.asset_protocol_scope().allow_directory(&avatars, true)?;
            let online_covers = cache_directory.join("online-covers-v1");
            std::fs::create_dir_all(&online_covers)?;
            app.asset_protocol_scope()
                .allow_directory(&online_covers, true)?;
            let mvs = data.join("mvs");
            std::fs::create_dir_all(&mvs)?;
            app.asset_protocol_scope().allow_directory(&mvs, true)?;
            let online_covers = Arc::new(crate::infrastructure::covers::CoverCache::new(
                online_covers,
            ));
            let fallback = covers.join("default.png");
            if !fallback.exists() {
                std::fs::write(&fallback, include_bytes!("../../icons/128x128.png"))?;
            }
            let store = Arc::new(storage::Store::open(&data.join("nons.sqlite3"))?);
            if crate::performance::root().is_some() {
                store.set_setting("anonymousTelemetryEnabled", "false")?;
                store.set_setting("updateAutoCheck", "false")?;
                store.set_setting(
                    "lyricSources",
                    r#"{"localSource":"local","amll":false,"qq":false}"#,
                )?;
            }
            #[cfg(desktop)]
            {
                let init_script = storage::initial_settings_script(
                    &store,
                    storage::SettingsInjectionScope::App,
                    crate::performance::root().is_some(),
                );
                for config in &app.config().app.windows {
                    let mut builder = tauri::WebviewWindowBuilder::from_config(app, config)?
                        .initialization_script(&init_script);
                    #[cfg(windows)]
                    if let Some(data) = crate::infrastructure::directories::portable() {
                        builder = builder.data_directory(data.join("webview"));
                    }
                    builder.build()?;
                }
            }
            #[cfg(desktop)]
            if autostart::launched_by_autostart() {
                let silent = autostart::silent_startup_enabled(&store).unwrap_or_else(|error| {
                    crate::infrastructure::diagnostics::warn(
                        "autostart.silent_startup.startup_read",
                        error,
                    );
                    false
                });
                if !silent {
                    let window = app.get_window("main").ok_or("主窗口不可用")?;
                    window.show().map_err(|e| e.to_string())?;
                    window.set_focus().map_err(|e| e.to_string())?;
                }
            }
            let telemetry = telemetry::Telemetry::new(store.clone())?;
            app.manage(telemetry.clone());
            let launch_time = time::OffsetDateTime::now_utc()
                .format(&time::format_description::well_known::Rfc3339)?;
            let accounts = Arc::new(crate::music::accounts::AccountManager::new(
                store.clone(),
                Arc::new(crate::music::accounts::SystemCredentials),
            )?);
            let account_events = app.handle().clone();
            accounts.on_change(Arc::new(move |source| {
                use tauri::Emitter;
                let _ =
                    (account_events.emit("music-account-changed", source)).inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn("account_events.emit", error);
                    });
            }));
            let (mut music, netease) =
                crate::music::bundled::service_with_state(accounts, store.clone())?;
            let collections =
                crate::music::collections::Collections::new(store.clone(), music.adapters.clone());
            let collection_events = app.handle().clone();
            collections.on_change(Arc::new(move |entity| {
                use tauri::Emitter;
                let _ = collection_events
                    .emit("music-collection-updated", entity)
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn("collection.notify", error)
                    });
            }));
            music.collections = Some(collections);
            let music = Arc::new(music);
            app.manage(Arc::new(crate::music::settings::AdapterSettings::new(
                store.clone(),
                music.adapters.clone(),
            )?));
            app.manage(Arc::new(
                crate::music::source_preferences::SourceSettings::new(
                    store.clone(),
                    music.adapters.clone(),
                )?,
            ));
            let http = Arc::new(crate::infrastructure::http::Http::new()?);
            let cache = Arc::new(lyric_cache::LyricCache::new(store.clone())?);
            let lyrics = Arc::new(lyrics::LyricService::new(
                store.clone(),
                netease.clone(),
                music.adapters.clone(),
                cache.clone(),
                http.clone(),
            )?);
            let folders = local_folders::LocalFolders::new(
                store.clone(),
                covers.clone(),
                fallback.to_string_lossy().to_string(),
                app.handle().clone(),
            )?;
            #[cfg(windows)]
            let hwnd = app
                .get_webview_window("main")
                .ok_or("主窗口不可用")?
                .hwnd()?
                .0 as isize;
            #[cfg(not(windows))]
            let hwnd = 0;
            let cover_client = crate::infrastructure::http::client_builder()
                .timeout(std::time::Duration::from_secs(8))
                .redirect(reqwest::redirect::Policy::none())
                .build()?;
            let cover_requests = Arc::new(tokio::sync::Semaphore::new(8));
            let cover_runtime = crate::infrastructure::covers::CoverRuntime::new(
                music.adapters.clone(),
                cover_client.clone(),
                cover_requests.clone(),
                online_covers.clone(),
            );
            let song_cache = Arc::new(crate::playback::song_cache::SongCache::new(
                store.clone(),
                cache_directory.join("songs"),
                http.clone(),
            )?);
            let waveforms = Arc::new(crate::playback::waveform::WaveformService::new(
                store.clone(),
                song_cache.clone(),
            ));
            let loudness = Arc::new(crate::playback::loudness::LoudnessService::new(
                store.clone(),
                song_cache.clone(),
            ));
            let player = Arc::new(Player::start(
                app.handle().clone(),
                store.clone(),
                http.clone(),
                music.clone(),
                song_cache.clone(),
                loudness.clone(),
                hwnd,
                cover_runtime.clone(),
            )?);
            let startup_player = player.clone();
            let window_focused = Arc::new(std::sync::atomic::AtomicBool::new(true));
            app.manage(window_focused.clone());
            let (playback_tracking, plugin_playback_events) =
                crate::playback::tracking::PlaybackTracking::start(
                    &player,
                    music.adapters.clone(),
                    window_focused,
                    cfg!(not(target_os = "android")),
                );
            app.manage(playback_tracking);
            let audio_analysis = Arc::new(plugins::AudioAnalysis::new(
                store.clone(),
                song_cache.clone(),
                music.clone(),
                http.clone(),
            ));
            let plugin_manager = plugins::PluginManager::new(
                app.handle().clone(),
                &data,
                music.clone(),
                player.clone(),
                waveforms.clone(),
                loudness.clone(),
                audio_analysis,
                lyrics.clone(),
                http.clone(),
                cfg!(all(debug_assertions, desktop))
                    .then(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("bundled-plugins")),
            )?;
            if let Some(stream) = plugin_playback_events {
                plugin_manager.attach_playback_events(stream);
            }
            if cfg!(not(target_os = "android")) {
                plugin_manager.attach_queue_events(player.subscribe_events());
            }
            {
                let app_handle = app.handle().clone();
                let collections = music.collections.clone();
                let plugins_for_cache = plugin_manager.clone();
                music
                    .adapters
                    .set_cache_invalidator(Arc::new(move |source, paths| {
                        crate::music::events::emit_cache_invalidation(
                            &app_handle,
                            &source,
                            paths.clone(),
                        );
                        let plugins_ref = plugins_for_cache.clone();
                        let collections_ref = collections.clone();
                        tauri::async_runtime::spawn(async move {
                            plugins_ref.clear_music_cache().await;
                            if let Some(collections) = collections_ref {
                                let full_playlists = paths.is_empty()
                                    || paths.iter().any(|p| {
                                        matches!(p.as_str(), "playlist" | "library" | "favorites")
                                    });
                                if full_playlists {
                                    let _ = collections
                                        .invalidate_source(source)
                                        .await
                                        .inspect_err(|error| {
                                            crate::infrastructure::diagnostics::warn(
                                                "cache_invalidate.collections.source",
                                                error,
                                            );
                                        });
                                } else {
                                    for path in &paths {
                                        if let Some(id) = path.strip_prefix("playlist/") {
                                            let _ = collections
                                                .invalidate_entity(source.clone(), id)
                                                .await
                                                .inspect_err(|error| {
                                                    crate::infrastructure::diagnostics::warn(
                                                        "cache_invalidate.collections.entity",
                                                        error,
                                                    );
                                                });
                                        }
                                    }
                                }
                            }
                        });
                    }));
            }
            app.manage(plugin_manager.clone());
            let adapter_installer = crate::music::adapter_install::AdapterInstaller::new(
                data.join("adapters"),
                music.clone(),
                store.clone(),
                http.clone(),
            )?;
            app.manage(adapter_installer.clone());
            let component_directory = cfg!(all(debug_assertions, desktop))
                .then(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("bundled-adapters"));
            let component_music = music.clone();
            let extension_store = extension_store::ExtensionStore::new(
                store.clone(),
                plugin_manager.clone(),
                adapter_installer.clone(),
                player.clone(),
                http.clone(),
                component_directory.clone(),
            );
            extension_store.start_cleanup();
            extension_store.start_auto_update(app.handle().clone());
            app.manage(extension_store);
            let component_packages = component_directory
                .as_deref()
                .map(|directory| {
                    crate::music::bundled::prepare_components(directory, &music.adapters)
                })
                .unwrap_or_else(|| Ok(Vec::new()));
            let component_store = store.clone();
            let component_http = http.clone();
            let component_settings = app
                .state::<Arc<crate::music::settings::AdapterSettings>>()
                .inner()
                .clone();
            let component_app = app.handle().clone();
            let installed_adapters = adapter_installer.clone();
            let adapters_startup = tauri::async_runtime::spawn(async move {
                use tauri::Emitter;
                let result = match component_packages {
                    Ok(packages) => {
                        crate::music::bundled::load_components(
                            packages,
                            &component_music,
                            component_store,
                            component_http,
                            &component_settings,
                        )
                        .await
                    }
                    Err(error) => Err(error),
                };
                if let Err(error) = result {
                    let directory = component_directory.as_deref().map_or_else(
                        || "<disabled>".to_owned(),
                        |path| path.display().to_string(),
                    );
                    log::error!(
                        target: "nons::adapter",
                        "load_components_failed directory={} reason={error}",
                        directory
                    );
                    let _ =
                        (component_app.emit("adapter-load-failed", error)).inspect_err(|error| {
                            crate::infrastructure::diagnostics::warn("component_app.emit", error);
                        });
                }
                installed_adapters.startup().await;
                let _ = (component_app.emit("adapters-changed", ())).inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("component_app.emit", error);
                });
            });
            #[cfg(feature = "plugin-probe")]
            plugins::probe::start(plugin_manager.clone());
            let download_directory =
                crate::infrastructure::directories::download_directory(app.handle(), &data);
            let downloads = crate::downloads::Downloads::new(
                app.handle().clone(),
                store.clone(),
                music.clone(),
                http.clone(),
                cover_runtime,
                folders.clone(),
                download_directory,
                crate::infrastructure::directories::download_temporary_directory(
                    &data,
                    &cache_directory,
                ),
            )?;
            let downloads_startup = downloads.clone();
            let mv_proxy = crate::mv::MvProxy::new()?;
            let saved_mvs = crate::mv::SavedMvs::new(
                store.clone(),
                http.clone(),
                mvs,
                Some(app.handle().clone()),
            )?;
            let plugins_startup = tauri::async_runtime::spawn(async move {
                plugin_manager.startup().await;
            });
            app.manage(Backend {
                aggregate: Arc::new(crate::aggregate::SyncJobs::default()),
                store,
                http: http.clone(),
                music,
                lyrics,
                player,
                covers,
                avatars,
                cover_rebuild: Arc::default(),
                artist_avatars: Arc::default(),
                fallback_cover: fallback.to_string_lossy().to_string(),
                cache,
                folders,
                downloads,
                cover_client,
                cover_requests,
                online_covers,
                song_cache,
                waveforms,
                loudness,
                mv_proxy,
                saved_mvs,
                recognition: Arc::new(crate::recognition::RecognitionService::new(http)),
            });
            nons_account::setup(app)?;
            #[cfg(desktop)]
            let open_api = {
                let backend = app.state::<Backend>();
                Arc::new(crate::open_api::Manager::new(
                    app.handle().clone(),
                    &backend,
                ))
            };
            #[cfg(desktop)]
            {
                app.manage(open_api.clone());
                tauri::async_runtime::spawn(async move {
                    open_api.restore().await;
                });
            }
            let telemetry_app = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let (adapters, plugins) = tokio::join!(adapters_startup, plugins_startup);
                if let Err(error) = adapters {
                    crate::infrastructure::diagnostics::warn("adapters.startup.join", error);
                }
                if let Err(error) = plugins {
                    crate::infrastructure::diagnostics::warn("plugins.startup.join", error);
                }
                downloads_startup.start();
                crate::performance::startup_ready();
                if let Err(error) = startup_player.autoplay_on_startup() {
                    crate::infrastructure::diagnostics::warn("playback.autoplay.startup", error);
                }
                telemetry.report(telemetry_app, launch_time).await;
            });
            let updates =
                updates::Updates::new(updates::auto_check_enabled(&app.state::<Backend>().store)?);
            app.manage(updates.clone());
            let update_app = app.handle().clone();
            if !cfg!(debug_assertions) && !cfg!(feature = "plugin-probe") {
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(10)).await;
                    let _ = (updates.check_on_startup(&update_app).await).inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn("updates.check_on_startup", error);
                    });
                });
            }
            #[cfg(desktop)]
            {
                desktop::setup(app)?;
                main_webview::setup(app)?;
                notifications::setup(app.handle());
            }
            Ok(())
        })
        .invoke_handler(invoke_handler)
        .build(context)
        .expect("无法启动 NonsPlayer");
    app.run(|app, event| {
        #[cfg(target_os = "android")]
        if matches!(event, tauri::RunEvent::Resumed) {
            if let Some(backend) = app.try_state::<Backend>() {
                backend.folders.rescan();
            }
        }
        if matches!(event, tauri::RunEvent::Exit) {
            #[cfg(desktop)]
            {
                let manager = app.state::<Arc<crate::open_api::Manager>>().inner().clone();
                tauri::async_runtime::block_on(manager.stop());
            }
            #[cfg(desktop)]
            if let Some(window) = app.get_window("main") {
                desktop::save_main_window_size(&window);
            }
            app.state::<Arc<extension_store::ExtensionStore>>()
                .cleanup();
            app.state::<Arc<updates::Updates>>().cleanup();
            #[cfg(desktop)]
            main_webview::stop(app);
            app.state::<Arc<plugins::PluginManager>>().stop();
            app.state::<Arc<crate::playback::tracking::PlaybackTracking>>()
                .shutdown();
            app.state::<Backend>().player.shutdown();
        }
    });
}
