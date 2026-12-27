use crate::{model::AppResult, storage::Store};

#[derive(Default)]
pub(super) struct CoverState {
    pub signature: String,
    pub embedded: Vec<String>,
}

impl Store {
    pub(super) fn local_cover_state(&self, key: &str) -> AppResult<Option<CoverState>> {
        self.local_cover_state_raw(key)?
            .map(|(signature, embedded)| {
                let embedded = serde_json::from_str(&embedded)
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn(
                            "local.cover_state.read_decode",
                            error,
                        );
                    })
                    .unwrap_or_default();
                Ok(CoverState {
                    signature,
                    embedded,
                })
            })
            .transpose()
    }

    pub(super) fn save_local_cover_state(&self, key: &str, state: &CoverState) -> AppResult<()> {
        let embedded = serde_json::to_string(&state.embedded).map_err(|e| e.to_string())?;
        self.save_local_cover_state_raw(key, &state.signature, &embedded)
    }
}
