# WASM 适配器执行与组合模块

当前外部音乐适配器与功能插件共用 `infrastructure/wasm_runtime.rs` 执行器，分别由各自管理器提供 Host 上下文。执行配置不按调用类型、音乐平台、源码语言或包名区分。

## 执行限制

执行器不设资源配额：不限制 Component 文件大小、Store 线性内存总量、memory 数量、instances／tables／table 元素、fuel、实例化／初始化／每次 call 期限，以及 JSON 参数／响应大小。

仍保留的只有让出调度：Engine 开启 epoch interruption，每 10 毫秒递增 epoch，Store 使用 `epoch_deadline_async_yield_and_update(1)`，使 guest 计算周期性回到异步执行器。它不计数、不拒绝任何工作；没有它，一个死循环会永久占住调用线程。epoch 线程只持有 Engine 弱引用，最后一个实例释放后退出。

- 并发与准入：编译进程级最多 2 个阻塞任务；每个外部适配器查询 4，播放解析使用独立调度；登录挑战最多 4 个、存活 180 秒并占用查询额度；最多同时加载 4 个带后端插件（WASM 与 QuickJS 共享该上限）。
- 热实例复用池：所有外部适配器（完整平台适配器与独立音源，涵盖 WASM Component 与原生 QuickJS）在普通调用路径按 `(session, adapter_generation)` 复用有界空闲实例池（单源最多保留 4 个空闲实例，空闲 300 秒自动回收）。每次调用通过可切换 `HostHandler` 绑定当次请求上下文，调用结束或取消时立即解绑并停用；仅在正常 `Ok` 返回、未 faulted、未取消、未超时、无遗留打开 WebSocket 且会话／代次未变化、后台任务排空（QuickJS 最多等待 50 毫秒排空已取消定时器／异步任务）时归还池中，配置变更、停用、重载或卸载立即清空。
- 原生 QuickJS 执行器（`infrastructure/js_runtime.rs`）：外部适配器（`adapter.js` 或 `dist/adapter.js`）与桌面功能插件（`manifest.backend` 为 `.js`）均由宿主内嵌 `rquickjs`（QuickJS-NG）加载，沿用 `initialize`/`shutdown`/`call` 契约并通过 `globalThis.nonsHost` 桥接 `HostHandler` 能力；预置标准 Web/WinterCG 核心子集（含 `fetch`、`Headers`/`Request`/`Response`、`URL`/`URLSearchParams`、`AbortController`/`AbortSignal`、`atob`/`btoa`、`queueMicrotask`、`TextEncoder`/`TextDecoder`、`performance.now`、`crypto.getRandomValues`/`randomUUID` 与 Tokio 定时器）与结构化 `NonsHostError.code`，设 2 MiB 调用栈上限与取消中断钩子，不开放文件系统、进程、环境变量、裸套接字或 `Buffer`。详细规范见 [QuickJS 适配器与插件后端规范](quickjs-runtime.md)。
- 业务期限：单曲、业务／播放解析与登录等待由管理器绑定，`RequestContext` 负责取消；运行时没有独立的强制中断。
- Host 能力：目标主机、IP、端口和 URL 凭证不限；HTTP、WebSocket、时钟与 64 KiB 安全随机数默认可用、无需 Manifest 权限声明（`permissions.system` 仅作旧包兼容保留，不参与门禁或授权指纹）。HTTP 与 WebSocket 的正文、帧和消息大小默认不限，调用方按需限制；HTTP、连接和事件等待由调用方设置期限，0 表示不设期限；WASI random 与 QuickJS `randomBytes` 沿用 64KiB 单次上限。
- 安装与卸载：插件安装包限 1024 文件、64MiB 解压总量，UI 入口与资源单文件 8MiB；插件卸载以 1 秒包装 `shutdown`。

代价：单个 guest 可以分配到整机可用内存，也可能长时间占用执行；一次调用可能永不返回，只能通过停用插件、取消账号或结束进程恢复。trap、非法 JSON 与 faulted 标记仍会隔离受影响的 Store，后续请求从干净实例开始。

## Rust 密码组件

- Rust 适配器的密码运算直接使用成熟的 RustCrypto crate，仓库不再提供独立的 JS/WASM 密码组合模块。

组合后的 Component 对宿主继续提供现有 initialize/shutdown/call，内部密码接口不再是外部导入。语言运行时及所有子模块共享同一 Store 与执行路径，不再计入任何配额。安全随机数、HTTP、计时器与 WebSocket 仍需要分别验证并按受控通用能力提供，密码模块不代表这些能力已经完成。

当前仓库不注册具体平台适配器；QQ 等平台适配器在各自独立仓库构建。密码模块测试不能说明某个平台适配器已经可用。

## 验证范围

验证依赖版本为 Windows x64、Rust 1.95.0、Wasmtime 46.0.1（`wasmtime` 与 `wasmtime-wasi` p2 受控子集）。CI 覆盖共享执行器、外部适配器、账号、缓存、播放与插件回归；执行器测试覆盖 trap、非法 JSON、故障后实例恢复、随包 Rust 适配器实例化以及不再计量指令数与内存分配。

本仓库验证不替代 macOS/Linux 原生构建、真实音频播放、真实平台账号、WebView 释放或 Release 性能验收；共享 HTTP、安全随机数、时钟、计时器与 WebSocket 由各平台适配器按需使用。
