# @nonsplayer/music-adapter-sdk

Nons 音乐适配器（原生 QuickJS / WASM）开发包：TypeScript 类型定义、QuickJS 运行时辅助库、统一适配器 Manifest JSON Schema、`nons-adapter` 构建与校验 CLI，以及无原生依赖的沙箱测试 Harness。

## 安装

```bash
pnpm add -D @nonsplayer/music-adapter-sdk
```

## 快速开始

```bash
# 创建独立音源（resourceProvider）项目
npx nons-adapter create my-provider --kind provider --name "我的音源"

# 创建完整平台适配器（descriptor）项目
npx nons-adapter create my-platform --kind source --name "我的平台"

# 构建单文件 dist/adapter.js 并打包 ZIP
cd my-provider && pnpm install && pnpm build

# 单独校验 Manifest 与打包目录（支持 WASM 与 QuickJS 入口）
npx nons-adapter validate dist/manifest.json --root dist
```

## 宿主 QuickJS 预置能力

宿主内嵌 QuickJS-NG（`rquickjs`）执行器，为所有 QuickJS 适配器预置：

- 标准全局 API：`fetch`、`Headers`、`Request`、`Response`、`URL`、`URLSearchParams`、`TextEncoder`、`TextDecoder`、`AbortController`、`AbortSignal`、`atob`、`btoa`、`queueMicrotask`、`performance.now`、`crypto.getRandomValues`、`crypto.randomUUID`、`setTimeout`/`clearTimeout`/`setInterval`/`clearInterval`、`console`（no-op）。
- `globalThis.nonsHost`：`httpRequest`、`websocketOpen`/`websocketSend`/`websocketClose`/`nextEvent`、`credentialRead`/`credentialInvalidate`/`credentialReplace`/`credentialPublish`、`stateGet`/`stateSet`、`randomBytes`、`monotonicMs`、`utf8Encode`/`utf8Decode`、`sleep`、`call(operation, args)`。
- `diagnostic.report` 同时支持结构化 `{ level?: 'info' | 'warn' | 'error', operation, ok?, message? }`（可直接使用 `reportDiagnosticEvent` 辅助函数）与既有 `{ stage, class, code }` 格式，宿主统一脱敏并限流写入该适配器的诊断日志（严禁携带凭据、Cookie、URL、响应正文或账号/设备标识）。
- 结构化错误：所有 `nonsHost` 异常均附带稳定 `.code`（`timeout`、`cancelled`、`network`、`permissionDenied`、`rateLimited`、`staleContext`、`invalidData`、`internal` 等）与 `.message`。
- 不提供 Node 专属 `Buffer`、`process`、`fs` 或 `crypto.subtle`；时钟与 64 KiB 安全随机数默认开放，`permissions.system` 为可选兼容字段。

## 测试 Harness

`@nonsplayer/music-adapter-sdk/testing` 提供 `createAdapterTestHost` 与 `loadAdapterInSandbox`，可在 Node 环境下模拟 `nonsHost`、校验状态配额（16 键 / 单值 8 KiB / 总量 64 KiB），并在屏蔽 `Buffer`/`process`/`require` 的 `vm.Context` 沙箱中验证打包后的 `dist/adapter.js`。
