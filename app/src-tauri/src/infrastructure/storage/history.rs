use super::*;

impl Store {
    pub fn record_playback(
        &self,
        instance_id: &str,
        track: &Track,
        started_at: i64,
    ) -> AppResult<bool> {
        self.write("storage.record_playback.lock", |db| {
            let tx = db.transaction().map_err(|e| e.to_string())?;
            let inserted = tx
                .execute(
                    "INSERT OR IGNORE INTO playback_history(instance_id,track_key,source,title,artist,album,started_at) VALUES(?1,?2,?3,?4,?5,?6,?7)",
                    params![
                        instance_id,
                        track.key,
                        track.source_id(),
                        track.title,
                        track.artist,
                        track.album,
                        started_at
                    ],
                )
                .map_err(|e| e.to_string())?;
            if inserted > 0 {
                tx.execute(
                    "UPDATE playback_totals SET play_count=play_count+1 WHERE id=1",
                    [],
                )
                .map_err(|e| e.to_string())?;
                tx.execute(
                    "INSERT OR IGNORE INTO listening_days(day, seconds) VALUES(date(?1,'unixepoch','localtime'), 0)",
                    params![started_at],
                )
                .map_err(|e| e.to_string())?;
            }
            tx.commit().map_err(|e| e.to_string())?;
            Ok(inserted > 0)
        })
    }

    pub fn add_listening_seconds(&self, at: i64, seconds: i64) -> AppResult<()> {
        if seconds <= 0 {
            return Ok(());
        }
        self.write("storage.add_listening_seconds.lock", |db| {
            db.execute(
                "INSERT INTO listening_days(day, seconds) VALUES(date(?1,'unixepoch','localtime'), ?2)
                 ON CONFLICT(day) DO UPDATE SET seconds = seconds + excluded.seconds",
                params![at, seconds],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        })
    }

    pub fn listening_statistics(&self) -> AppResult<ListeningStatistics> {
        self.read("storage.listening_statistics.lock", |db| {
            let (seconds, days) = db
                .query_row(
                    "SELECT COALESCE(SUM(seconds), 0), COUNT(*) FROM listening_days",
                    [],
                    |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
                )
                .map_err(|e| e.to_string())?;
            let plays = db
                .query_row(
                    "SELECT play_count FROM playback_totals WHERE id=1",
                    [],
                    |row| row.get(0),
                )
                .map_err(|e| e.to_string())?;
            Ok(ListeningStatistics {
                seconds,
                days,
                plays,
            })
        })
    }

    pub fn playback_count(&self) -> AppResult<i64> {
        self.read("storage.playback_count.lock", |db| {
            db.query_row(
                "SELECT play_count FROM playback_totals WHERE id=1",
                [],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())
        })
    }

    pub fn save_player(&self, state: &PlayerSnapshot) -> AppResult<()> {
        self.set_setting(
            "player",
            &serde_json::to_string(state).map_err(|e| e.to_string())?,
        )
    }
}
