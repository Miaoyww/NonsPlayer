use super::*;

pub(super) fn permission_label(kind: Kind, permission: &str) -> String {
    if permission == "http" {
        return "网络请求：可访问任意 HTTP(S) 地址".into();
    }
    if permission == "websocket" {
        return "WebSocket 长连接：可访问任意地址".into();
    }
    if let Some(root) = permission.strip_prefix("files:") {
        if !matches!(root, "data" | "selected") {
            return format!("外部目录授权范围：{root}");
        }
    }
    match permission {
        "clipboard:read" => "读取剪贴板文本及监听变化",
        "secrets" => "管理插件自己的系统凭据",
        "account:credentials" => "敏感权限：读取音乐平台账户凭证",
        "music:metadata" => "读取音乐来源的公开音乐信息",
        "music:library" => "读取当前账号的音乐库、收藏和听歌记录",
        "music:write" => "敏感权限：更改当前账号的收藏、歌单和推荐",
        "player:read" => "读取播放状态",
        "player:control" => "控制播放",
        "lyrics:read" => "读取当前播放曲目的歌词及变化事件",
        "process:spawn" => "敏感权限：启动白名单内的本机程序并管理其输入输出",
        "ipc:connect" => "连接白名单内的本机应用通道（IPC）",
        "window:manage" => "创建和管理插件独立窗口（含置顶、透明和鼠标穿透）",
        "storage" => "保存独立插件数据",
        "ui" => "运行受信任的界面代码",
        "config" => "管理独立插件配置",
        "files:data" => "读写插件专属数据目录",
        "files:selected" => "申请访问用户选择的外部目录",
        "system" if kind == Kind::Adapter => "访问宿主系统能力",
        "state" if kind == Kind::Adapter => "保存适配器专属状态",
        "credentials" if kind == Kind::Adapter => "敏感权限：读取当前平台账号凭据",
        _ => return format!("扩展权限：{permission}"),
    }
    .into()
}
pub(super) fn plugin_review_warnings(manifest: &crate::plugins::manifest::Manifest) -> Vec<String> {
    let mut warnings = Vec::new();
    if manifest.frontend.is_some()
        || manifest
            .permissions
            .iter()
            .any(|permission| permission == "ui")
    {
        warnings.push("前端与播放器共享界面环境，可执行代码；WASM权限不构成前端沙箱".into());
    }
    if manifest.file_roots.iter().any(|root| root == "*") {
        warnings.push(
            "敏感权限：外部目录授权范围为 *，获得授权后可读写、修改和删除其中任意文件".into(),
        );
    }
    if !manifest.ipc_channels.is_empty() {
        warnings.push(format!(
            "本地通道白名单：{}",
            manifest.ipc_channels.join("、")
        ));
    }
    if !manifest.process_programs.is_empty() {
        if manifest.process_programs.iter().any(|p| p == "*") {
            warnings.push("敏感权限：程序执行白名单包含 *，获得授权后可启动任意本机程序".into());
        } else {
            warnings.push(format!(
                "敏感权限：允许启动的本机程序白名单为 {}",
                manifest.process_programs.join("、")
            ));
        }
    }
    warnings
}
pub(super) fn require_desktop_installation() -> AppResult<()> {
    #[cfg(target_os = "android")]
    return Err("请在桌面应用中安装扩展".into());
    #[cfg(not(target_os = "android"))]
    Ok(())
}

pub(super) async fn finish_installation(
    task: impl std::future::Future<Output = AppResult<()>> + Send + 'static,
) -> AppResult<()> {
    // Dropping the IPC waiter must not cancel publication or release its temporary package.
    tauri::async_runtime::spawn(task).await.map_err(|error| {
        crate::infrastructure::diagnostics::warn("extension_store.install_task", error);
        "安装任务异常结束".to_owned()
    })?
}
