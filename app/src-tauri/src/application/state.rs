use crate::{
    local_folders,
    lyrics::{self, lyric_cache},
    player::Player,
    storage,
};
use std::{path::PathBuf, sync::Arc};

pub(crate) struct Backend {
    pub(crate) aggregate: Arc<crate::aggregate::SyncJobs>,
    pub(crate) store: Arc<storage::Store>,
    #[allow(dead_code)]
    pub(crate) http: Arc<crate::infrastructure::http::Http>,
    pub(crate) music: Arc<crate::music::service::MusicService>,
    pub(crate) lyrics: Arc<lyrics::LyricService>,
    pub(crate) player: Arc<Player>,
    pub(crate) covers: PathBuf,
    pub(crate) avatars: PathBuf,
    pub(crate) cover_rebuild: Arc<crate::local::cover_rebuild::RebuildJob>,
    pub(crate) artist_avatars: Arc<crate::local::artist_avatar::ArtistAvatarJob>,
    pub(crate) fallback_cover: String,
    pub(crate) cache: Arc<lyric_cache::LyricCache>,
    pub(crate) folders: Arc<local_folders::LocalFolders>,
    pub(crate) downloads: Arc<crate::downloads::Downloads>,
    pub(crate) cover_client: reqwest::Client,
    pub(crate) cover_requests: Arc<tokio::sync::Semaphore>,
    pub(crate) online_covers: Arc<crate::infrastructure::covers::CoverCache>,
    pub(crate) song_cache: Arc<crate::playback::song_cache::SongCache>,
    pub(crate) waveforms: Arc<crate::playback::waveform::WaveformService>,
    pub(crate) loudness: Arc<crate::playback::loudness::LoudnessService>,
    pub(crate) mv_proxy: crate::mv::MvProxy,
    pub(crate) saved_mvs: Arc<crate::mv::SavedMvs>,
    pub(crate) recognition: Arc<crate::recognition::RecognitionService>,
}
