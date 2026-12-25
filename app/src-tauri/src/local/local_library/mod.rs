use crate::{
    local::artist_avatar::ArtistAvatarStatus,
    model::{AppResult, MusicCredit, Track, TrackSource},
    storage::Store,
    Backend,
};
use anyhow::Context;
use lofty::prelude::*;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tauri::{Emitter, State};
use tauri_plugin_opener::OpenerExt;

mod duplicates;
mod entities;
mod index;
mod information;
mod playlists;
mod preferences;
#[cfg(test)]
mod tests;

pub use duplicates::*;
pub use entities::*;
pub use index::*;
pub use information::*;
pub use playlists::*;
pub use preferences::*;

fn emit_library_change(app: &tauri::AppHandle) {
    let _ = (app.emit(
        "local-library-updated",
        serde_json::json!({"scanning":false}),
    ))
    .inspect_err(|error| {
        crate::infrastructure::diagnostics::warn("local.library.changed.emit", error);
    });
}
