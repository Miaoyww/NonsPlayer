use super::*;

impl Store {
    pub fn cover_handle_by_lookup(
        &self,
        key: &str,
    ) -> AppResult<Option<(String, CoverHandleRecord)>> {
        self.write("storage.cover_handle.lock", |db| {
            let record = db
                .query_row(
                    "SELECT token,lookup_key,source,account,session_generation,reference
                     FROM cover_handles WHERE lookup_key=?1",
                    [key],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            CoverHandleRecord {
                                lookup_key: row.get(1)?,
                                source: row.get(2)?,
                                account: row.get(3)?,
                                session_generation: row.get(4)?,
                                reference: row.get(5)?,
                            },
                        ))
                    },
                )
                .optional()
                .map_err(|error| {
                    crate::infrastructure::diagnostics::warn("storage.cover_handle.lookup", &error);
                    error.to_string()
                })?;
            if record.is_some() {
                db.execute(
                    "UPDATE cover_handles SET accessed=?2 WHERE lookup_key=?1",
                    params![key, now_seconds()],
                )
                .map_err(|error| {
                    crate::infrastructure::diagnostics::warn("storage.cover_handle.touch", &error);
                    error.to_string()
                })?;
            }
            Ok(record)
        })
    }

    pub fn cover_handle_by_token(&self, token: &str) -> AppResult<Option<CoverHandleRecord>> {
        self.write("storage.cover_handle.lock", |db| {
            let record = db
                .query_row(
                    "SELECT lookup_key,source,account,session_generation,reference
                     FROM cover_handles WHERE token=?1",
                    [token],
                    |row| {
                        Ok(CoverHandleRecord {
                            lookup_key: row.get(0)?,
                            source: row.get(1)?,
                            account: row.get(2)?,
                            session_generation: row.get(3)?,
                            reference: row.get(4)?,
                        })
                    },
                )
                .optional()
                .map_err(|error| {
                    crate::infrastructure::diagnostics::warn(
                        "storage.cover_handle.resolve",
                        &error,
                    );
                    error.to_string()
                })?;
            if record.is_some() {
                db.execute(
                    "UPDATE cover_handles SET accessed=?2 WHERE token=?1",
                    params![token, now_seconds()],
                )
                .map_err(|error| {
                    crate::infrastructure::diagnostics::warn("storage.cover_handle.touch", &error);
                    error.to_string()
                })?;
            }
            Ok(record)
        })
    }

    pub fn store_cover_handle(&self, token: &str, record: &CoverHandleRecord) -> AppResult<()> {
        const MAX_COVER_HANDLES: i64 = 32_768;
        self.write("storage.cover_handle.lock", |db| {
            db.execute(
                "INSERT OR IGNORE INTO cover_handles
                 (token,lookup_key,source,account,session_generation,reference,accessed)
                 VALUES(?1,?2,?3,?4,?5,?6,?7)",
                params![
                    token,
                    record.lookup_key,
                    record.source,
                    record.account,
                    record.session_generation,
                    record.reference,
                    now_seconds()
                ],
            )
            .map_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.cover_handle.insert", &error);
                error.to_string()
            })?;
            db.execute(
                "DELETE FROM cover_handles WHERE token IN (
                     SELECT token FROM cover_handles ORDER BY accessed ASC
                     LIMIT MAX(0,(SELECT COUNT(*) FROM cover_handles)-?1)
                 )",
                [MAX_COVER_HANDLES],
            )
            .map_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.cover_handle.trim", &error);
                error.to_string()
            })?;
            Ok(())
        })
    }
}
