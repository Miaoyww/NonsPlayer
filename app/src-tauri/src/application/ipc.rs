use super::{cover_export, extension_store, nons_account, nons_sync, telemetry, updates};
use crate::platform::{about, main_webview};
#[cfg(desktop)]
use crate::platform::{autostart, desktop, desktop_lyrics, notifications};
use crate::{fonts, local_library, plugins};

/// Typed IPC contract builder (`tauri-specta`).
pub(crate) fn specta_builder() -> tauri_specta::Builder<tauri::Wry> {
    tauri_specta::Builder::<tauri::Wry>::new()
        .dangerously_cast_bigints_to_number()
        .typ::<crate::infrastructure::error::AppError>()
        .typ::<crate::infrastructure::storage::FavoriteSyncState>()
        .typ::<crate::infrastructure::storage::FavoritesSnapshot>()
        .typ::<crate::infrastructure::storage::TrackMvLink>()
        .typ::<crate::music::adapter::SourceDescriptor>()
        .typ::<crate::music::business::BusinessRequest>()
        .typ::<crate::music::business::BusinessResponse>()
        .typ::<crate::music::connection::ConnectionRequest>()
        .typ::<crate::music::connection::ConnectionPresentation>()
        .typ::<crate::music::account::AccountRecord>()
        .typ::<crate::model::Track>()
        .typ::<crate::model::Lyrics>()
        .commands(tauri_specta::collect_commands![
            crate::infrastructure::storage::settings::settings_snapshot,
            crate::infrastructure::storage::settings::settings_patch,
            crate::infrastructure::storage::settings::settings_import_legacy,
            crate::infrastructure::storage::favorites::favorites_snapshot,
            crate::infrastructure::storage::favorites::favorites_replace,
            crate::infrastructure::storage::favorites::favorites_set_track,
            extension_store::extension_store_index,
            extension_store::extension_store_prepare,
            extension_store::extension_store_install,
            extension_store::extension_store_cancel,
            extension_store::extension_store_auto_update_get,
            extension_store::extension_store_auto_update_set,
            extension_store::extension_store_auto_update_run,
            crate::aggregate::aggregate_playlists,
            crate::aggregate::aggregate_playlist,
            crate::aggregate::aggregate_contains_tracks,
            crate::aggregate::aggregate_play,
            crate::aggregate::aggregate_tracks,
            crate::aggregate::aggregate_write,
            crate::aggregate::sync::aggregate_sync,
            crate::aggregate::sync::aggregate_sync_status,
            crate::aggregate::sync::aggregate_sync_cancel,
            telemetry::telemetry_enabled,
            telemetry::set_telemetry_enabled,
            nons_account::nons_account_session,
            nons_account::nons_auth_start,
            nons_account::nons_auth_bind_start,
            nons_account::nons_auth_set_display_provider,
            nons_sync::account_sync,
            updates::update_status,
            updates::set_update_auto_check,
            updates::update_check,
            updates::update_download,
            updates::update_install,
            updates::update_open_download,
            crate::music::provider_commands::resource_provider_list,
            crate::music::provider_commands::resource_provider_set_enabled,
            crate::music::provider_commands::resource_search,
            crate::music::provider_commands::player_select_source,
            crate::music::provider_commands::player_set_playback_mode,
            crate::music::provider_commands::player_local_playback,
            crate::infrastructure::diagnostics::diagnostic_report,
            #[cfg(target_os = "android")]
            crate::platform::android::window_layout::android_window_layout,
            #[cfg(desktop)]
            autostart::autostart_status,
            #[cfg(desktop)]
            autostart::set_autostart,
            #[cfg(desktop)]
            autostart::silent_startup,
            #[cfg(desktop)]
            autostart::set_silent_startup,
            #[cfg(desktop)]
            desktop::close_behavior,
            #[cfg(desktop)]
            desktop::set_close_behavior,
            #[cfg(desktop)]
            desktop::take_main_close_request,
            #[cfg(desktop)]
            desktop::confirm_main_close,
            #[cfg(desktop)]
            desktop_lyrics::desktop_lyrics_state,
            #[cfg(desktop)]
            desktop_lyrics::desktop_lyrics_hover_state,
            #[cfg(desktop)]
            desktop_lyrics::desktop_lyrics_set_enabled,
            #[cfg(desktop)]
            desktop_lyrics::desktop_lyrics_set_locked,
            #[cfg(desktop)]
            desktop_lyrics::desktop_lyrics_set_height,
            #[cfg(desktop)]
            desktop_lyrics::desktop_lyrics_begin_drag,
            main_webview::main_webview_ready,
            main_webview::main_sleep_shortcuts,
            #[cfg(desktop)]
            main_webview::background_webview_release_enabled,
            #[cfg(desktop)]
            main_webview::set_background_webview_release,
            #[cfg(desktop)]
            notifications::favorite_notifications_enabled,
            #[cfg(desktop)]
            notifications::set_favorite_notifications_enabled,
            #[cfg(desktop)]
            notifications::favorite_notification,
            about::open_devtools,
            crate::discovery::commands::discovery_hitokoto,
            #[cfg(feature = "plugin-probe")]
            plugins::probe::plugin_probe_report,
            plugins::plugin_list,
            plugins::plugin_open_folder,
            plugins::settings::plugin_settings,
            plugins::plugin_discover,
            plugins::plugin_install,
            plugins::plugin_package_preview,
            plugins::plugin_action,
            plugins::plugin_call,
            plugins::plugin_host_call,
            plugins::plugin_ready,
            plugins::plugin_fault,
            plugins::plugin_dialog_current,
            plugins::plugin_dialog_respond,
            plugins::plugin_diagnostics_list,
            plugins::plugin_diagnostics_clear,
            crate::downloads::downloads_add_many,
            crate::downloads::downloads_list,
            crate::downloads::downloads_cancel,
            crate::downloads::downloads_retry,
            crate::downloads::downloads_remove,
            crate::downloads::downloads_clear_finished,
            crate::downloads::downloads_reveal,
            crate::downloads::download_settings,
            crate::downloads::set_download_directory,
            crate::downloads::set_download_quality,
            crate::downloads::set_download_filename_format,
            crate::downloads::open_download_directory,
            fonts::system_fonts,
            crate::playback::commands::player_snapshot,
            crate::playback::commands::listening_statistics,
            crate::playback::commands::listening_days,
            crate::music::settings::adapter_list,
            crate::music::settings::adapter_diagnostics_list,
            crate::music::settings::adapter_diagnostics_clear,
            crate::music::settings::adapter_set_enabled,
            crate::music::settings::adapter_reload,
            crate::music::settings::adapter_preferences_snapshot,
            crate::music::settings::adapter_preferences_change,
            crate::music::adapter_install::adapter_package_preview,
            crate::music::adapter_install::adapter_install,
            crate::music::adapter_install::adapter_uninstall,
            crate::music::adapter_install::adapter_installed_list,
            crate::music::source_preferences::music_source_preferences,
            crate::music::source_preferences::music_set_source_preferences,
            crate::music::source_preferences::music_source_intent,
            crate::music::source_preferences::music_use_source,
            crate::music::commands::music_cancel_login,
            crate::music::commands::music_sources,
            crate::music::commands::music_context,
            crate::music::commands::music_query,
            crate::music::commands::music_playlist_contains,
            crate::music::commands::music_write,
            crate::music::commands::music_read_track,
            crate::music::commands::music_queue_track,
            crate::music::commands::music_queue_tracks,
            crate::music::commands::music_stored_tracks,
            crate::recognition::recognize_supported,
            crate::recognition::recognize_start,
            crate::recognition::recognize_cancel,
            crate::music::commands::music_account,
            crate::music::commands::music_connection,
            crate::music::commands::music_accounts,
            crate::music::commands::music_current_account,
            crate::music::commands::music_select_account,
            crate::music::commands::music_remove_account,
            crate::playback::commands::remove_queue_track,
            crate::playback::commands::move_queue_track,
            crate::music::commands::music_play_collection,
            crate::local::commands::local_music,
            local_library::local_entities,
            local_library::local_entity_detail,
            local_library::local_entity_tracks,
            local_library::open_local_entity_folder,
            local_library::open_local_track_folder,
            local_library::local_track_information,
            local_library::linked_local_track_information,
            crate::local::tag_editor::local_track_tags,
            crate::local::tag_editor::local_track_update_tags,
            crate::local::tag_editor::local_tag_cover_preview,
            local_library::local_preferences,
            local_library::set_local_preferences,
            local_library::create_local_playlist,
            local_library::rename_local_playlist,
            local_library::delete_local_playlist,
            local_library::add_local_playlist_track,
            local_library::remove_local_playlist_track,
            local_library::reorder_local_playlist,
            local_library::check_local_duplicates,
            local_library::dedupe_local_tracks,
            local_library::delete_local_track,
            crate::local::commands::import_music,
            crate::lyrics::commands::local_cache_status,
            crate::lyrics::commands::set_local_cache_options,
            crate::lyrics::commands::clear_local_cache,
            crate::playback::commands::song_cache_status,
            crate::playback::commands::set_song_cache_options,
            crate::playback::commands::clear_song_cache,
            crate::playback::commands::waveform_peaks,
            crate::infrastructure::other_cache::other_cache_status,
            crate::infrastructure::other_cache::clear_other_cache,
            crate::infrastructure::other_cache::list_log_files,
            crate::infrastructure::other_cache::copy_log_file,
            crate::infrastructure::other_cache::open_logs_folder,
            crate::local::commands::local_options,
            crate::local::commands::set_local_options,
            crate::local::commands::music_folders,
            crate::local::commands::add_music_folder,
            crate::local::commands::pick_music_folder,
            crate::local::commands::remove_music_folder,
            crate::local::commands::rescan_music_folders,
            crate::infrastructure::covers_commands::runtime_cover,
            crate::local::cover_repair::local_cover_repair,
            crate::local::cover_rebuild::local_cover_rebuild,
            crate::local::cover_rebuild::local_cover_rebuild_status,
            crate::local::artist_avatar::local_artist_avatars,
            crate::local::artist_avatar::local_artist_avatar_options,
            crate::local::artist_avatar::local_artist_avatar_set_delay,
            crate::local::artist_avatar::local_artist_avatar_status,
            crate::local::artist_avatar::local_artist_avatar_candidates,
            crate::local::artist_avatar::local_artist_avatar_start,
            crate::local::artist_avatar::local_artist_avatar_select,
            crate::local::artist_avatar::local_artist_avatar_restore,
            cover_export::cover_export,
            crate::infrastructure::covers_commands::runtime_cover_access,
            crate::infrastructure::covers_commands::runtime_cover_invalidate,
            crate::playback::commands::play_queue,
            crate::playback::commands::play_private_fm,
            crate::playback::commands::append_private_fm,
            crate::playback::commands::append_queue,
            crate::playback::commands::player_action,
            #[cfg(desktop)]
            crate::open_api::open_api_status,
            #[cfg(desktop)]
            crate::open_api::open_api_configure,
            #[cfg(desktop)]
            crate::open_api::settings::lyric_global_offset,
            #[cfg(desktop)]
            crate::open_api::settings::set_lyric_global_offset,
            crate::playback::commands::player_jump,
            crate::playback::commands::player_retry,
            crate::performance::performance_probe,
            crate::playback::commands::player_seek,
            crate::playback::commands::player_volume,
            crate::playback::commands::player_device,
            crate::playback::commands::player_devices,
            crate::playback::commands::set_playback_options,
            crate::playback::commands::player_loudness_mode,
            crate::playback::commands::set_player_loudness_mode,
            crate::playback::commands::player_dsp,
            crate::playback::commands::set_player_dsp,
            crate::playback::commands::set_player_dsp_bypass,
            crate::lyrics::commands::track_lyrics,
            crate::lyrics::correction::lyric_correction,
            crate::lyrics::correction::lyric_candidates,
            crate::lyrics::correction::preview_lyric_candidate,
            crate::lyrics::correction::pick_local_ttml,
            crate::lyrics::correction::preview_local_ttml,
            crate::lyrics::correction::set_lyric_correction,
            crate::lyrics::correction::set_lyric_offset,
            crate::mv::track_mv,
            crate::mv::search_track_mvs,
            crate::mv::bind_mv,
            crate::mv::resolve_track_mv,
            crate::mv::unlink_mv_binding,
            crate::mv::set_mv_offset,
            crate::mv::pick_local_mv,
            crate::mv::link_local_mv,
            crate::mv::saved::mv_save_settings,
            crate::mv::saved::set_mv_save_enabled,
            crate::mv::saved::open_mv_directory,
            crate::lyrics::commands::local_track_lyrics,
            crate::lyrics::commands::lyric_sources,
            crate::lyrics::commands::android_media_lyrics,
            crate::lyrics::commands::android_media_status,
            crate::lyrics::commands::set_lyric_sources,
            crate::lyrics::commands::bind_local_lyrics,
            crate::music::commands::music_options,
            crate::music::commands::set_music_options,
            crate::lyrics::commands::set_lyric_endpoints
        ])
        .events(tauri_specta::collect_events![
            crate::infrastructure::storage::SettingsChangedEvent,
            crate::infrastructure::storage::FavoritesChangedEvent,
        ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bindings_path() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../src/bindings.ts")
    }

    #[test]
    fn specta_builder_exports_bindings_to_typescript() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bindings.ts");
        specta_builder()
            .export(specta_typescript::Typescript::default(), &path)
            .expect("specta TypeScript export should succeed");
        let output = std::fs::read_to_string(&path).unwrap();
        assert!(output.contains("export type AppError"));
        assert!(output.contains("export type FavoriteSyncState"));
        assert!(output.contains("export type FavoritesSnapshot"));
        assert!(output.contains("export type TrackMvLink"));
        assert!(output.contains("export type MusicError"));
        assert!(output.contains("export type SourceDescriptor"));
        assert!(output.contains("settingsSnapshot"));
        assert!(output.contains("trackLyrics"));
        assert!(output.contains("moveQueueTrack"));
        assert!(output.contains("localTrackLyrics"));
        assert!(output.contains("settingsChangedEvent"));
        assert!(output.contains("favoritesChangedEvent"));
    }

    #[test]
    #[ignore = "writes app/src/bindings.ts explicitly"]
    fn write_bindings_ts() {
        let path = bindings_path();
        specta_builder()
            .export(specta_typescript::Typescript::default(), &path)
            .expect("specta TypeScript export should succeed");
    }
}
