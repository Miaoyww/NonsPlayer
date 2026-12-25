use super::*;

impl crate::music::accounts::AccountRecordStore for Store {
    fn load(&self) -> crate::music::MusicResult<Option<String>> {
        self.setting("musicAccountsV2")
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.accounts.load", error);
            })
            .map_err(|_| crate::music::ErrorCode::Internal.into())
    }
    fn save(&self, json: &str) -> crate::music::MusicResult<()> {
        self.set_setting("musicAccountsV2", json)
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.accounts.save", error);
            })
            .map_err(|_| crate::music::ErrorCode::Internal.into())
    }
}
