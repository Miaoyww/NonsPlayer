# QuickJS 适配器与插件后端规范

Nons 宿主内置原生 QuickJS-NG（`rquickjs`）执行器（`app/src-tauri/src/infrastructure/js_runtime.rs`），支持以单文件 JavaScript 运行**外部音乐适配器**（完整平台与独立音源）以及**桌面功能插件后端**。它与 WASM Component 共用 `initialize` / `shutdown` / `call` 生命周期、同一 `HostHandler` 能力边界与权限门禁，不开放文件系统、进程、环境变量或裸套接字。

## 入口文件与打包格式

- **音乐适配器**：包根目录或 `dist/` 下的 `adapter.js`（完整查找顺序：`adapter.component.wasm` → `dist/adapter.component.wasm` → `adapter.js` → `dist/adapter.js`；若同时存在 `.wasm` 与 `.js`，优先加载 `.wasm`）。
- **桌面功能插件后端**：`manifest.json` 的 `backend` 字段可声明包内相对路径的 `.wasm` 或 `.js`（需 `engines.pluginApi` 与 `engines.uiApi` 兼容 `3.5.0`）。
- **脚本格式**：宿主通过 `eval` 加载单个非 ESM 脚本（不提供运行时 `import`/`export` 或多文件 `require`）。推荐使用 TypeScript / ESM 编写源码，再由 `@nonsplayer/music-adapter-sdk`（`nons-adapter build`）或 `@nonsplayer/plugin-sdk`（`nons-plugin build`）打包为 ES2022 兼容的单文件 IIFE 脚本并挂到 `module.exports`。
- **包大小上限**：整体压缩包与解压总量上限均为 64 MiB、最多 1024 个文件，不允许符号链接；`manifest.json` 上限 64 KiB。`.js` 与 `.wasm` 后端均不设单独 8 MiB 入口限制（8 MiB 仅约束功能插件前端 `.mjs` 与资源文件）。

## 导出协议

官方统一导出格式为 CommonJS `module.exports`（宿主兼容保留 `globalThis.nonsAdapter` 与 `globalThis.call` 回退）：

```js
module.exports = {
  initialize() {}, // 可选，同步或返回 Promise
  shutdown() {}, // 可选，同步或返回 Promise
  async call(method, rawArgs) {
    // rawArgs 为 JSON 字符串；返回值可为 JSON 字符串或普通 JS 对象（宿主自动 JSON.stringify）
    return { status: 'ok', data: null }
  }
}
```

- 音乐适配器 `call` 必须返回 `{ status: "ok", data }` 或 `{ status: "error", data: { code, retryAfterMs } }` 封套。
- 功能插件 `call` 返回合法 JSON 值（对象/数组/原始值或 JSON 字符串）。

## 预置标准全局 API

宿主在加载任何 QuickJS 脚本前自动预置以下标准 Web / WinterCG 轻量核心子集（适配器与功能插件共用）：

| 全局符号                                                        | 说明                                                                                                                                                                                                                                                      |
| --------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `module` / `exports`                                            | CommonJS 导出对象                                                                                                                                                                                                                                         |
| `console`                                                       | 静默 no-op（`log`/`info`/`warn`/`error`/`debug`）；诊断日志统一走限流的 `nonsHost.call('diagnostic.report', ...)`                                                                                                                                         |
| `TextEncoder` / `TextDecoder`                                   | UTF-8 编解码，底层由 Rust 原生执行                                                                                                                                                                                                                        |
| `setTimeout` / `clearTimeout` / `setInterval` / `clearInterval` | 基于 Tokio 的可取消定时器（单次定时上限 24 小时）                                                                                                                                                                                                         |
| `queueMicrotask`                                                | 微任务调度                                                                                                                                                                                                                                                |
| `atob` / `btoa`                                                 | 标准 Base64 / Latin-1 编解码                                                                                                                                                                                                                              |
| `URL` / `URLSearchParams`                                       | 相对/绝对 URL 解析、查询参数读写、`URL.canParse` / `URL.parse`                                                                                                                                                                                            |
| `AbortController` / `AbortSignal`                               | 支持 `addEventListener`/`removeEventListener`/`throwIfAborted`/`AbortSignal.abort`/`AbortSignal.timeout`/`AbortSignal.any`                                                                                                                                |
| `performance.now()`                                             | 单调递增毫秒时钟（默认开放，无需权限声明）                                                                                                                                                                                                                |
| `crypto.getRandomValues()` / `crypto.randomUUID()`              | 安全随机数（单次上限 64 KiB）与 UUID v4（默认开放，无需权限声明）                                                                                                                                                                                         |
| `Headers` / `Request` / `Response` / `fetch`                    | 轻量标准子集：支持 `Headers.prototype.getSetCookie()`、全量缓冲 `text()`/`json()`/`arrayBuffer()`/`bytes()`/`clone()` 与 `AbortSignal` 取消（取消抛 `AbortError`，`.code = 'cancelled'`）；底层统一走 `nonsHost.httpRequest`，不支持流式 `ReadableStream` |
| `NonsHostError`                                                 | 宿主能力失败抛出的结构化错误基类，含 `.code` 与 `.message`                                                                                                                                                                                                |

宿主**不预置** Node 专属 `Buffer`、`process`、`fs`、`require` 或 `crypto.subtle`；需要兼容旧 Node/上游脚本的适配器自行在包内携带轻量垫片。内部定时器与导出解析钩子完全封装在宿主闭包与不可变隐藏槽位中，不暴露在 `nonsHost` 或可枚举全局对象上。

## `globalThis.nonsHost` 能力接口

| 方法                                                 | 适用范围                                         | 说明                                                                                                                                                                                                                                                                  |
| ---------------------------------------------------- | ------------------------------------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `nonsHost.sleep(ms)`                                 | 适配器 + 插件                                    | 可取消的异步等待；取消时抛出 `NonsHostError('cancelled', ...)`                                                                                                                                                                                                        |
| `nonsHost.utf8Encode(str)` / `utf8Decode(bytes)`     | 适配器 + 插件                                    | 原生 UTF-8 字节转换                                                                                                                                                                                                                                                   |
| `nonsHost.randomBytes(len)`                          | 适配器 + 插件                                    | 安全随机字节（上限 65536 字节），默认开放                                                                                                                                                                                                                             |
| `nonsHost.monotonicMs()`                             | 适配器 + 插件                                    | 单调递增毫秒时间，默认开放                                                                                                                                                                                                                                            |
| `nonsHost.call(operation, args?)`                    | 适配器 + 插件                                    | 调用高层 Host 能力；`args` 兼容 JSON 字符串或普通 JS 对象，返回 JSON 字符串                                                                                                                                                                                           |
| `nonsHost.httpRequest(req)`                          | 适配器 + 插件                                    | 二进制 HTTP 请求 `{ url, method?, headers?, body?, followRedirects?, timeoutMs?, requestId?, maxBytes?, truncate? }` → `{ status, url, headers: [name, value][], body: Uint8Array, truncated: boolean }`；`truncate: true` 时读满 `maxBytes` 即断开连接并返回已读前缀 |
| `nonsHost.httpCancel(requestId)`                     | 适配器 + 插件                                    | 立即中止对应 `requestId` 的在途 `httpRequest` 底层请求（`fetch` 配合 `AbortSignal` 时自动接线）                                                                                                                                                                       |
| `nonsHost.websocketOpen/Send/Close/nextEvent`        | 仅适配器                                         | 通用二进制 WebSocket（与 `packages/adapter-host/wit/host.wit` 一致）                                                                                                                                                                                                  |
| `nonsHost.credentialRead/Invalidate/Replace/Publish` | 仅完整平台适配器（需 `permissions.credentials`） | 当前会话不透明凭据访问与登录交付                                                                                                                                                                                                                                      |
| `nonsHost.stateGet/stateSet`                         | 仅适配器（需 `permissions.state`）               | 非凭据专属状态存储（每源最多 16 键、单值 8 KiB、总量 64 KiB）                                                                                                                                                                                                         |

## 结构化错误码（`NonsHostError.code`）

所有 `nonsHost` 调用失败均抛出 `NonsHostError`（`instanceof Error === true`），同时提供人类可读的 `.message` 与稳定的机器可读 `.code`：

- `timeout`：HTTP / WebSocket 或宿主操作超时
- `cancelled`：请求取消、实例停用或 `AbortSignal` 触发
- `network`：DNS、TCP/TLS、HTTP 或 WebSocket 网络错误
- `permissionDenied`：缺少所需权限、白名单不匹配或禁止访问
- `rateLimited`：触发限流或并发/频率上限
- `staleContext`：账号代次、适配器实例代次或插件加载代次已失效
- `invalidData`：参数、URL、请求头、JSON 或大小不合法
- `unauthenticated` / `notFound` / `regionRestricted` / `unsupported` / `sourceUnavailable` / `internal`

## 生命周期模式

| 维度           | 音乐适配器（默认 `Pooled` 请求池模式）                                                                    | 音乐适配器（可选 `lifecycle: "persistent"` 并发常驻模式）                                                                                        | 功能插件后端（`Persistent` 常驻模式）                                                                                                                                                 |
| -------------- | --------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 实例生命周期   | 按 `(session, adapter_generation)` 复用有界热池（单源空闲上限 4、TTL 300 秒）；登录挑战使用独立有界长会话 | 仅 JS 适配器生效（WASM 声明后仍按 `Pooled` 执行）：按 `(session, adapter_generation)` 维护单个并发常驻实例，配置变更／停用／卸载／账号切换时销毁 | 启用时加载并执行 `initialize()`，停用/卸载时执行 `shutdown()`（1 秒超时）                                                                                                             |
| 并发模型       | 每次调用借出独立池实例                                                                                    | 单事件循环任务通过 `ctx.spawn` 共享调度器，`search` 与 `resolve` 等异步调用互不阻塞                                                              | 串行或由后台 Tokio 驱动跨 `call()` 定时器                                                                                                                                             |
| 定时器行为     | 每次 `call()` 返回后自动取消残留定时器，并在 50 ms 内排空后台任务，否则丢弃实例                           | 定时器跨 `call()` 存活，实例销毁或故障时统一取消                                                                                                 | `setTimeout` / `setInterval` 跨 `call()` 存活并由后台 Tokio 驱动执行，仅在卸载、`shutdown()` 或故障时统一取消                                                                         |
| 错误与故障隔离 | 任何未捕获异常或非法 JSON 均标记 `faulted` 并丢弃当前池实例                                               | `Reply::Error` 与普通业务异常**不销毁实例**；仅致命运行时错误（栈溢出／内存耗尽／中断）或事件循环终止才标记 `faulted` 并重建                     | 普通抛出的 `Error` / Promise rejection 视为业务错误返回调用方，**不标记 `faulted`、不卸载插件**；仅非法 JSON、栈溢出（2 MiB 栈上限）、取消中断或运行时崩溃才标记 `faulted` 并撤销实例 |
| 并发与实例配额 | 遵循适配器并发调度（查询 4、播放解析独立调度）                                                            | 每个常驻 JS 适配器 1 个活跃实例                                                                                                                  | 与 WASM 后端共享「最多同时加载 4 个带后端插件」上限                                                                                                                                   |

## 权限与商店分发

- **适配器权限**：时钟与安全随机数默认开放；`permissions.system` 为已弃用的可选兼容字段，新包可省略，界面与授权指纹仅关注 `state` 与 `credentials`。
- **商店索引**：QuickJS 与 WASM 预构建适配器共用 `distribution: "component"`。

## SDK 与测试工具

- **音乐适配器**：`@nonsplayer/music-adapter-sdk`（`packages/music-adapter-js-sdk`），提供完整 TS 类型、`defineMusicAdapter`/`defineResourceProvider` 辅助函数、统一适配器 Manifest JSON Schema、`nons-adapter create|build|validate` CLI 及 `@nonsplayer/music-adapter-sdk/testing` 沙箱测试 Harness。
- **功能插件后端**：`@nonsplayer/plugin-sdk`（`3.5.0`），通过 `@nonsplayer/plugin-sdk/backend` 提供后端类型与 `definePluginBackend`/`callHost` 辅助函数，通过 `nons-plugin create --backend js` 与 `nons-plugin build` 支持单文件打包，通过 `@nonsplayer/plugin-sdk/testing` 提供常驻沙箱测试 Harness。
