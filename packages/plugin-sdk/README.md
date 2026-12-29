# @nonsplayer/plugin-sdk

Nons 插件开发包：TypeScript 类型、WIT 契约、Manifest schema 与 `nons-plugin` 构建 CLI。

包版本独立维护；`package.json` 的 `nons.pluginApi` 与 `nons.uiApi` 声明对应的插件 API 与 UI API 版本，`nons-plugin` 用它校验 Manifest 的 `engines` 范围。

HTTP 请求、传输与 WebSocket 默认可用，Manifest 不含网络权限或目标主机字段；网络时间和正文大小默认不限，由插件按需限制。

API 3.5.0 额外开放原生 QuickJS 插件后端（`manifest.backend` 支持 `.js` 单文件脚本，与 `.wasm` 共用 `initialize`/`shutdown`/`call` 生命周期与全部宿主插件能力，并预置标准 Web API、`fetch`、常驻定时器与二进制 `nonsHost.httpRequest`），同时提供 `@nonsplayer/plugin-sdk/backend` 类型/辅助库与 `@nonsplayer/plugin-sdk/testing` 沙箱测试 Harness。

API 3.4.0 提供跨平台受控本地 IPC（`ipc:connect` + 显式 `ipcChannels` 白名单、`usePluginIpc`）、跨平台子进程（`process:spawn` + 显式 `processPrograms` 白名单、`usePluginProcesses`）、只读环境信息（`usePluginRuntime`）、全局播放与队列变化/听歌上报事件（`usePluginPlayerEvents`）、完整播放控制与只读队列/输出设备/播放选项/波形/响度/DSP/过渡计划（`usePluginPlayback`）、受控离线音频分析流（敏感权限 `audio:analyze`、`usePluginAudioAnalysis`）、当前歌词读取与变化事件（`lyrics:read`、`usePluginLyrics`）、轻量提示/确认弹窗/外链（`usePluginUi`）、主动缓存失效（`usePluginCache`）以及隐藏宿主自带歌曲右键菜单项（`contributes.songMenuHides`）。

`contributes.views` 支持 `main.overlay`、`fullscreen.player.panel` 与 `fullscreen.player.actions`。全屏面板页需声明 `label`，操作按钮可通过 `useFullscreenPlayerPanel(pageId)` 读取激活状态与显示名称，并切换到同一插件声明的面板页。每个全屏 slot 最多 8 项。

## 安装

```bash
pnpm add -D @nonsplayer/plugin-sdk react @types/react
```

React 由宿主提供，插件只依赖类型；构建时 React、JSX runtime 与 SDK 会被外部化到宿主的 `_host/` 模块。

## 命令

```bash
nons-plugin create my-plugin --name "我的插件" --backend js
nons-plugin build
nons-plugin validate dist/manifest.json --root dist
```

- `create`：从模板创建插件项目，支持 `--backend none|js|wasm`。
- `build`：TypeScript 检查、打包 `frontend/index.tsx`、构建后端（`.js` 打包 `backend/index.{ts,js}` 为单文件 QuickJS IIFE，`.wasm` 运行 `cargo component build`）、复制 Manifest／配置／资产、校验产物并生成 ZIP。
- `validate`：校验 Manifest 结构、权限、扩展引用与版本范围；`--root` 同时检查打包文件的路径、大小和链接。

## 文件

- `index.d.ts`、`music.d.ts`、`native.d.ts`：前端公开类型。
- `backend.d.ts`、`backend.mjs`：QuickJS 后端公开类型与运行时辅助函数（`definePluginBackend`、`callHost`、`emitPluginEvent`、`reportDiagnostic`）。
- `testing/index.mjs`、`testing/index.d.ts`：QuickJS 后端测试 Harness（`createPluginTestHost`、`loadPluginBackendInSandbox`）。
- `wit/plugin.wit`：WASM 后端的 `nons:plugin@1.0.0` 契约。
- `schemas/manifest.schema.json`：Manifest 编辑器 schema；宿主的 Rust 校验器仍是运行时权威。

## 开发本包

在 Nons 仓库中运行 `pnpm --dir packages/plugin-sdk install` 安装依赖。`wit/` 与 `schemas/` 由 `scripts/sync-assets.mjs` 在 `pretest`、`prepack` 时从宿主仓库复制。
