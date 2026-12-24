use crate::model::AppResult;
use std::path::Path;

pub(crate) fn install(path: &Path) -> AppResult<()> {
    super::HANDLE
        .get()
        .ok_or("Android 更新能力未初始化")?
        .run_mobile_plugin::<serde_json::Value>(
            "updateInstall",
            serde_json::json!({ "path": path.to_string_lossy() }),
        )
        .map(|_| ())
        .map_err(|error| error.to_string())
}
