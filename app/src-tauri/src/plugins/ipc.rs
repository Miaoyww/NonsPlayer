//! Controlled cross-platform local IPC channels (Windows Named Pipes / Unix Domain Sockets),
//! owned by a functional-plugin generation and restricted to manifest-declared channel patterns.
use super::capability::Context;
use crate::model::AppResult;
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    sync::{atomic::Ordering, Arc},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadHalf, WriteHalf},
    sync::Mutex,
};
use tokio_util::sync::CancellationToken;

const PER_PLUGIN: usize = 4;
const GLOBAL: usize = 16;
const MAX_CHUNK_BYTES: usize = 64 * 1024;
const DEFAULT_READ_BYTES: usize = 16 * 1024;
const DEFAULT_READ_TIMEOUT_MS: u64 = 5_000;
const MAX_READ_TIMEOUT_MS: u64 = 60_000;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

/// Matches a pattern where `*` matches zero or more characters except `/`.
pub(crate) fn glob_match_segment(pattern: &str, text: &str) -> bool {
    let p: Vec<u8> = pattern.bytes().collect();
    let t: Vec<u8> = text.bytes().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_p, mut star_t) = (None::<usize>, 0usize);
    while ti < t.len() {
        if pi < p.len() && p[pi] == b'*' {
            star_p = Some(pi);
            star_t = ti;
            pi += 1;
        } else if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if let Some(sp) = star_p {
            if t[star_t] == b'/' {
                return false;
            }
            star_t += 1;
            ti = star_t;
            pi = sp + 1;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

/// Validates a manifest `ipcChannels` allowlist entry.
pub(crate) fn valid_channel_pattern(pattern: &str) -> bool {
    if pattern.is_empty()
        || pattern.len() > 256
        || !pattern
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/' | b'*'))
    {
        return false;
    }
    !pattern
        .split('/')
        .any(|segment| segment.is_empty() || segment == "." || segment == "..")
}

/// Validates a concrete local IPC channel name passed to `ipc.connect`.
fn valid_channel_name_for_platform(name: &str, is_windows: bool) -> bool {
    if name.is_empty()
        || name.len() > 256
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/'))
    {
        return false;
    }
    if is_windows && name.contains('/') {
        return false;
    }
    !name
        .split('/')
        .any(|segment| segment.is_empty() || segment == "." || segment == "..")
}

/// Checks whether a concrete channel name is permitted by the manifest allowlist.
pub(crate) fn channel_allowed(name: &str, allowed: &[String]) -> bool {
    channel_allowed_for_platform(name, allowed, cfg!(windows))
}

fn channel_allowed_for_platform(name: &str, allowed: &[String], is_windows: bool) -> bool {
    if !valid_channel_name_for_platform(name, is_windows) {
        return false;
    }
    allowed
        .iter()
        .any(|pattern| valid_channel_pattern(pattern) && glob_match_segment(pattern, name))
}

#[cfg(unix)]
fn ipc_dirs() -> Vec<std::path::PathBuf> {
    let mut dirs = Vec::new();
    for key in ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"] {
        if let Ok(value) = std::env::var(key) {
            if !value.is_empty() {
                let path = std::path::PathBuf::from(value);
                if !dirs.contains(&path) {
                    dirs.push(path);
                }
            }
        }
    }
    let tmp = std::path::PathBuf::from("/tmp");
    if !dirs.contains(&tmp) {
        dirs.push(tmp);
    }
    dirs
}

trait AsyncIpcStream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> AsyncIpcStream for T {}

type BoxedStream = Box<dyn AsyncIpcStream>;

struct Connection {
    plugin: String,
    generation: u64,
    cancel: CancellationToken,
    reader: Mutex<ReadHalf<BoxedStream>>,
    writer: Mutex<WriteHalf<BoxedStream>>,
}

impl Connection {
    fn new(plugin: String, generation: u64, stream: BoxedStream) -> Self {
        let (reader, writer) = tokio::io::split(stream);
        Self {
            plugin,
            generation,
            cancel: CancellationToken::new(),
            reader: Mutex::new(reader),
            writer: Mutex::new(writer),
        }
    }
    fn close(&self) {
        self.cancel.cancel();
    }
}

#[derive(Default)]
pub struct Ipc {
    connections: std::sync::Mutex<BTreeMap<u64, Arc<Connection>>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConnectArgs {
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ReadArgs {
    id: u64,
    max_bytes: Option<usize>,
    timeout_ms: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteArgs {
    id: u64,
    data: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CloseArgs {
    id: u64,
}

#[cfg(windows)]
async fn dial_channel(name: &str) -> AppResult<BoxedStream> {
    use tokio::net::windows::named_pipe::ClientOptions;
    const ERROR_PIPE_BUSY: i32 = 231;
    let path = format!(r"\\.\pipe\{name}");
    let deadline = tokio::time::Instant::now() + CONNECT_TIMEOUT;
    loop {
        match ClientOptions::new().open(&path) {
            Ok(client) => return Ok(Box::new(client)),
            Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                if tokio::time::Instant::now() >= deadline {
                    return Err(format!("连接本地通道超时：{error}"));
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(error) => return Err(format!("连接本地通道失败：{error}")),
        }
    }
}

#[cfg(all(unix, not(target_os = "android")))]
async fn dial_channel(name: &str) -> AppResult<BoxedStream> {
    use std::os::unix::fs::FileTypeExt;
    let mut last_error = format!("未找到本地通道：{name}");
    for dir in ipc_dirs() {
        let candidate = dir.join(name);
        let Ok(metadata) = std::fs::metadata(&candidate) else {
            continue;
        };
        if !metadata.file_type().is_socket() {
            continue;
        }
        match tokio::time::timeout(CONNECT_TIMEOUT, tokio::net::UnixStream::connect(&candidate))
            .await
        {
            Ok(Ok(stream)) => return Ok(Box::new(stream)),
            Ok(Err(error)) => last_error = format!("连接本地通道失败：{error}"),
            Err(_) => last_error = format!("连接本地通道超时：{name}"),
        }
    }
    Err(last_error)
}

#[cfg(target_os = "android")]
async fn dial_channel(_name: &str) -> AppResult<BoxedStream> {
    Err("Android 不支持插件本地通道".into())
}

impl Ipc {
    pub async fn call(&self, context: &Context, operation: &str, args: &Value) -> AppResult<Value> {
        context.check(Some("ipc:connect"))?;
        match operation {
            "ipc.connect" => self.connect(context, args).await,
            "ipc.read" => self.read(context, args).await,
            "ipc.write" => self.write(context, args).await,
            "ipc.close" => self.close(context, args),
            _ => Err("未知本地通道操作".into()),
        }
    }

    async fn connect(&self, context: &Context, args: &Value) -> AppResult<Value> {
        let request: ConnectArgs = serde_json::from_value(args.clone())
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("plugins.ipc.connect.parse", error);
            })
            .map_err(|_| "本地通道连接参数无效")?;
        if !channel_allowed(&request.name, &context.ipc_channels) {
            return Err("本地通道不在插件白名单内".into());
        }
        {
            let guard = self
                .connections
                .lock()
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("plugins.ipc.connect.lock", error);
                })
                .map_err(|_| "本地通道管理器不可用")?;
            if guard.len() >= GLOBAL
                || guard
                    .values()
                    .filter(|conn| conn.plugin == context.id)
                    .count()
                    >= PER_PLUGIN
            {
                return Err("本地通道连接数已达上限，请先关闭旧连接".into());
            }
        }
        let stream = tokio::select! {
            _ = context.cancel.cancelled() => return Err("插件已停用".into()),
            result = dial_channel(&request.name) => result?,
        };
        if !context.active.load(Ordering::SeqCst) {
            return Err("插件已停用".into());
        }
        let mut guard = self
            .connections
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("plugins.ipc.connect.insert_lock", error);
            })
            .map_err(|_| "本地通道管理器不可用")?;
        if !context.active.load(Ordering::SeqCst) {
            return Err("插件已停用".into());
        }
        if guard.len() >= GLOBAL
            || guard
                .values()
                .filter(|conn| conn.plugin == context.id)
                .count()
                >= PER_PLUGIN
        {
            return Err("本地通道连接数已达上限，请先关闭旧连接".into());
        }
        let mut id = fastrand::u64(1..(1u64 << 53));
        while guard.contains_key(&id) {
            id = fastrand::u64(1..(1u64 << 53));
        }
        guard.insert(
            id,
            Arc::new(Connection::new(
                context.id.clone(),
                context.generation,
                stream,
            )),
        );
        Ok(json!({ "id": id }))
    }

    fn lookup(&self, context: &Context, id: u64) -> AppResult<Arc<Connection>> {
        let guard = self
            .connections
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("plugins.ipc.lookup.lock", error);
            })
            .map_err(|_| "本地通道管理器不可用")?;
        guard
            .get(&id)
            .filter(|conn| conn.plugin == context.id && conn.generation == context.generation)
            .cloned()
            .ok_or_else(|| "本地通道连接不存在或已关闭".into())
    }

    async fn read(&self, context: &Context, args: &Value) -> AppResult<Value> {
        let request: ReadArgs = serde_json::from_value(args.clone())
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("plugins.ipc.read.parse", error);
            })
            .map_err(|_| "本地通道读取参数无效")?;
        let max_bytes = request.max_bytes.unwrap_or(DEFAULT_READ_BYTES);
        if max_bytes == 0 || max_bytes > MAX_CHUNK_BYTES {
            return Err("本地通道单次读取长度须在 1 至 65536 字节之间".into());
        }
        let timeout_ms = request.timeout_ms.unwrap_or(DEFAULT_READ_TIMEOUT_MS);
        if timeout_ms == 0 || timeout_ms > MAX_READ_TIMEOUT_MS {
            return Err("本地通道读取超时须在 1 至 60000 毫秒之间".into());
        }
        let connection = self.lookup(context, request.id)?;
        let mut reader = tokio::select! {
            _ = context.cancel.cancelled() => return Err("插件已停用".into()),
            _ = connection.cancel.cancelled() => return Err("本地通道连接已关闭".into()),
            guard = connection.reader.lock() => guard,
        };
        let mut buffer = vec![0u8; max_bytes];
        let result = tokio::select! {
            _ = context.cancel.cancelled() => return Err("插件已停用".into()),
            _ = connection.cancel.cancelled() => return Err("本地通道连接已关闭".into()),
            timed = tokio::time::timeout(Duration::from_millis(timeout_ms), reader.read(&mut buffer)) => {
                match timed {
                    Ok(Ok(count)) => Ok(count),
                    Ok(Err(error)) => {
                        crate::infrastructure::diagnostics::warn("plugins.ipc.read.io", &error);
                        Err(format!("本地通道读取失败：{error}"))
                    }
                    Err(_) => Err("本地通道读取超时".into()),
                }
            }
        }?;
        Ok(json!({
            "data": STANDARD.encode(&buffer[..result]),
            "eof": result == 0,
        }))
    }

    async fn write(&self, context: &Context, args: &Value) -> AppResult<Value> {
        let request: WriteArgs = serde_json::from_value(args.clone())
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("plugins.ipc.write.parse", error);
            })
            .map_err(|_| "本地通道写入参数无效")?;
        if request.data.len() > MAX_CHUNK_BYTES.div_ceil(3) * 4 {
            return Err("本地通道单次写入超过 64KiB".into());
        }
        let bytes = STANDARD
            .decode(&request.data)
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("plugins.ipc.write.decode", error);
            })
            .map_err(|_| "本地通道写入数据须为 base64")?;
        if bytes.len() > MAX_CHUNK_BYTES {
            return Err("本地通道单次写入超过 64KiB".into());
        }
        let connection = self.lookup(context, request.id)?;
        let mut writer = tokio::select! {
            _ = context.cancel.cancelled() => return Err("插件已停用".into()),
            _ = connection.cancel.cancelled() => return Err("本地通道连接已关闭".into()),
            guard = connection.writer.lock() => guard,
        };
        tokio::select! {
            _ = context.cancel.cancelled() => return Err("插件已停用".into()),
            _ = connection.cancel.cancelled() => return Err("本地通道连接已关闭".into()),
            result = async {
                writer.write_all(&bytes).await?;
                writer.flush().await
            } => {
                result.map_err(|error| {
                    crate::infrastructure::diagnostics::warn("plugins.ipc.write.io", &error);
                    format!("本地通道写入失败：{error}")
                })?;
            }
        }
        Ok(json!({ "bytes": bytes.len() }))
    }

    fn close(&self, context: &Context, args: &Value) -> AppResult<Value> {
        let request: CloseArgs = serde_json::from_value(args.clone())
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("plugins.ipc.close.parse", error);
            })
            .map_err(|_| "本地通道关闭参数无效")?;
        let mut guard = self
            .connections
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("plugins.ipc.close.lock", error);
            })
            .map_err(|_| "本地通道管理器不可用")?;
        let owned = guard
            .get(&request.id)
            .is_some_and(|conn| conn.plugin == context.id && conn.generation == context.generation);
        if !owned {
            return Err("本地通道连接不存在或已关闭".into());
        }
        if let Some(conn) = guard.remove(&request.id) {
            conn.close();
        }
        Ok(Value::Null)
    }

    pub fn revoke(&self, plugin: &str, generation: u64) {
        if let Ok(mut guard) = self.connections.lock() {
            let mut removed = Vec::new();
            guard.retain(|_, conn| {
                if conn.plugin == plugin && conn.generation == generation {
                    removed.push(conn.clone());
                    false
                } else {
                    true
                }
            });
            drop(guard);
            for conn in removed {
                conn.close();
            }
        }
    }

    pub fn shutdown(&self) {
        if let Ok(mut guard) = self.connections.lock() {
            let drained: Vec<_> = guard.values().cloned().collect();
            guard.clear();
            drop(guard);
            for conn in drained {
                conn.close();
            }
        }
    }
}

impl Drop for Ipc {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_channel_patterns_and_names_across_platforms() {
        for valid in [
            "discord-ipc-*",
            "app/com.discordapp.Discord/discord-ipc-*",
            "snap.discord/discord-ipc-*",
            ".flatpak/dev.vencord.Vesktop/xdg-run/discord-ipc-*",
            "example-lyrics",
        ] {
            assert!(valid_channel_pattern(valid), "pattern should pass: {valid}");
        }
        for invalid in [
            "",
            "/leading",
            "trailing/",
            "a//b",
            "../escape",
            "a/../b",
            "./dot",
            "bad\\slash",
            "bad:colon",
            "space here",
        ] {
            assert!(
                !valid_channel_pattern(invalid),
                "pattern should fail: {invalid}"
            );
        }

        let allowed = vec![
            "discord-ipc-*".into(),
            "snap.discord/discord-ipc-*".into(),
            "app/com.discordapp.Discord/discord-ipc-*".into(),
        ];
        assert!(channel_allowed_for_platform(
            "discord-ipc-0",
            &allowed,
            true
        ));
        assert!(!channel_allowed_for_platform(
            "snap.discord/discord-ipc-0",
            &allowed,
            true
        ));
        assert!(channel_allowed_for_platform(
            "snap.discord/discord-ipc-0",
            &allowed,
            false
        ));
        assert!(!channel_allowed_for_platform(
            "discord-ipc-0/extra",
            &allowed,
            false
        ));
        assert!(!channel_allowed_for_platform("other-pipe", &allowed, false));
        assert!(!channel_allowed_for_platform(
            "snap.discord/../discord-ipc-0",
            &allowed,
            false
        ));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_named_pipe_roundtrip_generation_scope_and_revoke() {
        use tokio::net::windows::named_pipe::ServerOptions;
        let name = format!("nons-ipc-test-{:x}", fastrand::u64(..));
        let pipe_path = format!(r"\\.\pipe\{name}");
        let mut server = ServerOptions::new()
            .first_pipe_instance(true)
            .create(&pipe_path)
            .unwrap();

        let server_task = tokio::spawn(async move {
            server.connect().await.unwrap();
            let mut buf = [0u8; 64];
            let n = server.read(&mut buf).await.unwrap();
            assert_eq!(&buf[..n], b"hello-ipc");
            server.write_all(b"world-ipc").await.unwrap();
            server.flush().await.unwrap();
            // Keep pipe open until client closes.
            let _ = server.read(&mut buf).await;
        });

        let ipc = Ipc::default();
        let stream = dial_channel(&name).await.unwrap();
        let conn = Arc::new(Connection::new("discord".into(), 1, stream));
        ipc.connections.lock().unwrap().insert(42, conn);

        let guard = ipc.connections.lock().unwrap().get(&42).unwrap().clone();
        {
            let mut writer = guard.writer.lock().await;
            writer.write_all(b"hello-ipc").await.unwrap();
            writer.flush().await.unwrap();
        }
        {
            let mut reader = guard.reader.lock().await;
            let mut buf = [0u8; 64];
            let n = reader.read(&mut buf).await.unwrap();
            assert_eq!(&buf[..n], b"world-ipc");
        }

        ipc.revoke("discord", 2);
        assert_eq!(ipc.connections.lock().unwrap().len(), 1);
        ipc.revoke("discord", 1);
        assert!(ipc.connections.lock().unwrap().is_empty());
        assert!(guard.cancel.is_cancelled());
        drop(guard);
        let _ = tokio::time::timeout(Duration::from_secs(2), server_task).await;
    }
}
