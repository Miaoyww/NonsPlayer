# GitHub Release CI

发布流程由 [.github/workflows/publish.yml](../.github/workflows/publish.yml) 定义：推送 `v<主版本>.<次版本>.<补丁版本>` 标签后并行构建 Windows x64/ARM64、macOS ARM64/x64、Android ARM64 APK 和 Linux x64/ARM64 安装包，上传 Actions Artifact，再发布到 GitHub Release 与 Cloudflare R2。分支 push 由 [.github/workflows/ci.yml](../.github/workflows/ci.yml) 运行前端、原生库和发布脚本测试；发布流程不重复执行这些测试。Windows 测试签名由独立的 [.github/workflows/signpath-test.yml](../.github/workflows/signpath-test.yml) 定义，可在 GitHub Actions 中手动触发，构建 Windows 主程序并使用 SignPath `test-signing` 策略签名，成功后提供带测试签名的 `Nons.exe` Actions Artifact；该流程不创建 GitHub Release。插件 SDK 发布由独立的 [.github/workflows/publish-plugin-sdk.yml](../.github/workflows/publish-plugin-sdk.yml) 定义，支持版本标签自动运行，也可在 GitHub Actions 中手动触发；手动运行会发布 `packages/plugin-sdk/package.json` 当前版本。Windows x64/ARM64 安装版与 Linux x64/ARM64 AppImage 通过 Tauri updater 插件更新，Windows 便携版仅提示并打开压缩包下载地址，Linux deb 与 macOS DMG 仅发布附件并需手动安装，macOS 暂不提供应用内自动更新；Android ARM64 APK 随更新清单发布 updater 签名，由应用内检查、下载并交给系统安装器安装。

## 发布前准备

1. 将本次用户可见变化、安装提示与已知限制写入 CHANGELOG 的 `## [Unreleased]`；脚本发布时在该标题下插入版本条目并沿用这些内容。
2. 随包适配器与主程序兼容；外部插件和适配器自身版本及 SDK/API 版本独立维护，不必与应用同步。
3. Tauri 前端依赖（`app/package.json` 与 `pnpm-lock.yaml`）与 `app/src-tauri/Cargo.lock` 中对应 Rust crate 的 major.minor 保持一致；`scripts/check-tauri-versions.mjs` 会在 CI、发布脚本与 `tauri build` 前校验。
4. 完成安装、账号、实际音频设备与依赖许可等发布前验收。无物理输出的解码与混音测试不替代实机安装和听音验证。
5. 确认工作区干净后运行[一键发布脚本](#一键发布脚本)：脚本同步版本文件、生成头图、插入 CHANGELOG 版本标题与概述，并提交、推送分支和标签。

不删除或移动已发布标签。失败后可在 GitHub Actions 中重新运行该标签的 workflow。

## 一键发布脚本

`node scripts/release-version.mjs <版本号>` 自动完成发布准备与推送：

- 校验工作区干净、`@tauri-apps/*` 前端包与 `Cargo.lock` 对应 Rust crate 的 major.minor 一致、版本号不低于当前版本、标签在本地和远程都不存在。
- 生成 `docs/release-assets/header.svg` 与 `header.png`，并同步 `editor.html` 中的版本号、副标题、平台、发布类型与截图布局；副标题、发布类型与截图布局默认沿用当前头图（可通过 `--layout double|single|single-lyric` 切换双图或单图），平台默认使用 `Windows、Linux、macOS、Android`，也可交互覆盖。
- 同步 `app/package.json`、`app/src-tauri/tauri.conf.json`、`Cargo.toml` 与 `Cargo.lock` 的版本。
- 在 CHANGELOG 的 `## [Unreleased]` 下插入 `## [版本] - 日期`、头图链接和版本概述；该版本正文沿用 Unreleased 已有内容，发布前仍需在 Unreleased 中写好本次用户可见变化、安装提示与已知限制。
- 格式化发布文件，运行 `scripts/release.py notes` 校验版本与发布说明，提交 `chore(release): 发布 <版本>`，再推送分支和 `v<版本>` 标签。

```powershell
node scripts/release-version.mjs 1.10.0 --subtitle "插件与窗口体验更新" --platform "Windows、Linux、macOS、Android" --release-kind "稳定性更新" --layout double
node scripts/release-version.mjs 1.10.0 --layout single --dry-run
```

`--dry-run` 只生成临时预览 PNG 并打印改动范围，不写入仓库、不提交；`--yes` 跳过确认并对缺失项使用默认值或建议概述，适合完整参数的非交互运行。

## Release Notes 格式

后续版本沿用 [CHANGELOG 中的 v1.0.0 发布说明](../CHANGELOG.md#100)作为格式与语气范例。

- 版本条目使用 `## [版本]`，可附实际发布日期；正文最前面放本次版本头图，再用一段中文概述本次版本重点、支持平台与分发形式。
- 每次发布都包含头图，沿用 [发布头图素材与编辑器](release-assets/README.md)的纯白极简布局：左上角使用项目图标，左侧显示带 `v` 前缀的版本号、发布文案与平台，右侧错位叠放真实运行截图。更新版本号、发布类型与截图，使其对应本次发布；后续版本的发布类型按实际填写。
- 当前分支只保留 `docs/release-assets/header.png` 和可编辑源 `docs/release-assets/header.svg`，每次发布覆盖这两个文件；不要再新增版本化头图文件。对应 CHANGELOG 条目开头使用 Markdown 图片语法，替代文本包含产品名和版本号，地址使用 `https://raw.githubusercontent.com/Miaoyww/Nons/v<版本>/docs/release-assets/header.png`，确保提取后的 Release Notes 仍能显示对应版本的头图。已有版本的 `header-<版本>.png` 链接保持不变。
- 正文固定按以下四个部分组织，沿用顺序：新功能（Features）、问题修复（Bug Fixes）、安装（Install）、其他（Other）。只保留本次有内容的章节。
- 新功能记录用户可见的新能力与行为变化；问题修复只记录上一个已发布版本中已存在的问题，不记录本次开发过程中新引入并修复的问题；安装记录平台、安装包、更新方式与运行依赖；其他记录用户需要知道的已知限制、兼容性说明或注意事项，不记录内部发布验收待办。
- 各章节使用 `### 中文标题` 与简洁项目列表。条目说明用户能做什么、行为如何变化或修复了什么问题；将同一功能的零散记录合并，避免重复。
- 后续版本以相对上一版本的已实现变化为主体；安装说明与其他注意事项按本次发布的实际情况更新。明确区分主程序与独立安装的插件、适配器，涉及操作时写出设置或入口名称。
- 发布前将 Unreleased 中属于本次发布的内容移入对应版本，保留 Unreleased 供后续开发使用。性能结论以实测记录为依据，不把内部验收待办写入 Release Notes。

## CI 执行内容

- 发布构建与 push CI 固定 Rust 1.95.0、Node 24、pnpm 10 与 Python 3.12；push CI 额外固定 cargo-component 0.21.1。push CI 在 Windows x64、Windows ARM64（`windows-11-arm`）、Ubuntu、Ubuntu ARM64（`ubuntu-24.04-arm`）与 macOS runner 上运行，发布构建在各自平台 runner 上运行；Windows ARM64 在 `windows-11-arm` 上原生构建；前端安装和 Rust 构建使用锁文件。
- 独立的 SDK workflow 在 Ubuntu 上安装 `packages/plugin-sdk` 锁文件依赖、运行测试，并在 npm 上不存在当前版本时发布 `@nonsplayer/plugin-sdk`；它同时支持版本标签自动运行和 `workflow_dispatch` 手动运行。
- 校验标签与四处应用版本一致，必须存在非空的对应发布说明；不使用 Unreleased 代替。
- push CI 在 Windows 上运行版本校验、`pnpm --dir app test`、`cargo clippy --manifest-path app/src-tauri/Cargo.toml --all-targets --locked -- -D clippy::disallowed_methods` 与 `cargo nextest run --manifest-path app/src-tauri/Cargo.toml --lib --locked --profile ci`，在 Ubuntu 上运行 `python -m unittest discover -s scripts/tests`，在 macOS、Windows ARM64 与 Linux ARM64 上构建前端并运行 `cargo clippy --manifest-path app/src-tauri/Cargo.toml --all-targets --locked -- -D clippy::disallowed_methods` 验证原生编译；原生库测试前以 `cargo install cargo-component --version 0.21.1 --locked` 安装 fixture 构建工具，再运行 `pnpm --dir app plugins:fixtures` 构建实际 WASM fixture。发布流程的 Windows job 保留格式检查，不重复运行测试。
- 桌面构建设置 `FFMPEG_MODE=bundled`，使用 `ffmpeg_audio 0.4.0`／`ffmpeg_audio_sys 0.2.0` 静态编译 FFmpeg，输出由 `CPAL 0.18.2` 负责；不要求用户安装 FFmpeg 共享库。两项 FFmpeg crate 均为 GPL-3.0-only，与项目 GPL-3.0 许可兼容。
- Windows（x64 与 ARM64）／Android 发布构建与 push CI 的原生库测试都设置 `LIBCLANG_PATH=C:\Program Files\LLVM\bin`，并在构建或测试前检查该目录中的 `libclang.dll`；FFmpeg 的 bindgen 绑定生成需要 LLVM/libclang，本机开发也需设置对应路径。
- Linux job 在既有 Tauri 系统依赖之外准备 `libasound2-dev`、`libdbus-1-dev`、`libpipewire-0.3-dev`、`libpulse-dev`、`pkg-config`、`clang`、`libclang-dev`，分别供 CPAL 的 ALSA、实时 D-Bus、PipeWire、PulseAudio 支持及绑定生成使用；macOS 使用 runner 自带 Xcode 工具链的 clang 与 libclang。
- Linux job 使用与 Windows 相同的 `TAURI_SIGNING_PRIVATE_KEY` 生成 AppImage updater 签名；缺少私钥会阻止发布。
- macOS job 在 `macos-latest` 上以 matrix 构建 `aarch64-apple-darwin` 与 `x86_64-apple-darwin` 两个 target 的 `.app` 与 DMG，Intel 包在 Apple Silicon runner 上交叉编译；构建前校验 `TAURI_SIGNING_PRIVATE_KEY` 存在，并用它为 `.app.tar.gz` 生成 updater 签名；安装包未做 Apple 代码签名与公证；DMG 上传后由 `actions/attest-build-provenance` 生成构建来源证明，job 需 `id-token: write` 与 `attestations: write` 权限。
- Android job 在 Windows 上使用 JDK 21 与 `python scripts/bootstrap-android.py --accept-licenses` 准备 SDK 和 NDK，通过 `pnpm --dir app build:android:release` 构建并校验 ARM64 Release APK；`ANDROID_KEY_ALIAS`、`ANDROID_KEY_PASSWORD`、`ANDROID_KEY_BASE64` 在 runner 临时目录还原 upload keystore，结束后删除 keystore 与 `keystore.properties`；同一步使用 `TAURI_SIGNING_PRIVATE_KEY` 为 APK 生成 updater 签名（`<APK>.sig`）。
- 音乐适配器在各自独立仓库维护和发布，不纳入主程序发布构建；Windows/macOS/Linux/Android job 只构建主程序与仓库内测试 fixture。
- 通过应用打包入口分别生成 x64 与 ARM64 的 MSI 和 NSIS EXE，桌面音频使用 bundled 静态 FFmpeg 与 CPAL 共享输出；macOS 分别生成 ARM64 与 x64 的 `.app`、DMG 与 `.app.tar.gz` updater 签名；Linux x64 与 ARM64 各自同一次构建生成 AppImage、AppImage 签名与 deb；Android 内嵌前端并随核心编译网易云原生适配器，第三方适配器不随 APK 提供。
- 从同一次构建的主程序与 Windows 资源映射分别生成 x64 的 `Nons_<版本>_windows_x64_portable.zip` 与 ARM64 的 `Nons_<版本>_windows_arm64_portable.zip`，包含 Tauri 资源（任务栏图标）、使用说明与匹配的 `Nons.pdb` 调试符号，沿用安装包的许可文件打包策略，不包含构建缓存。安装包同样携带匹配符号，请保留以支持错误日志中的函数名与代码行号。完整解压后运行 `Nons.exe`，无需安装应用，但系统必须已有 Microsoft Edge WebView2 Runtime。
- 前端播放测试覆盖桌面与 Android 统一连接原生播放状态、桌面设备选择、Android 跟随系统默认输出，以及媒体控制、进度反馈和交叉淡入淡出；原生库测试覆盖 FFmpeg 解码、定位、重采样、PCM 缓冲与混音。Windows 本机实际输出链路已在零音量下验证，但听音、设备拔插恢复和格式矩阵仍需实机验收，macOS 原生构建由发布流程产出，macOS/Linux 基本播放与实机验收尚未完成。
- Windows x64 收集当前版本的 MSI、EXE 与便携 ZIP，生成 `SHA256SUMS.txt`；Windows ARM64 收集当前版本的 ARM64 MSI、EXE、便携 ZIP 与 updater 签名，生成 `SHA256SUMS-windows-arm64.txt`（Artifact 为 `nons-windows-arm64`）；Android 收集 Release APK、APK updater 签名与 `SHA256SUMS-android.txt`；Linux x64 收集 AppImage、AppImage 签名、deb 与 `SHA256SUMS-linux.txt`；Linux ARM64 收集 AppImage、AppImage 签名、deb 与 `SHA256SUMS-linux-arm64.txt`（Artifact 为 `nons-linux-arm64`）；macOS 按架构收集 DMG、`Nons_<版本>_<架构>.app.tar.gz` 与 updater 签名到 `SHA256SUMS-mac-<架构>.txt`（架构为 `aarch64` 或 `x64`，Artifact 为 `nons-macos-arm64` 与 `nons-macos-x64`）。Artifact 保留 14 天，发布任务下载后再次校验哈希。缺少 Windows 便携 ZIP、Android APK 或 updater 签名、任一 Linux 包或 AppImage 签名、macOS DMG 或 updater 签名时阻止发布。
- 新 Release 先创建为草稿，上传所有附件后公开；重跑时更新说明并覆盖同名附件，已有公开 Release 保持公开。

## 权限与配置

仓库需要启用 GitHub Actions，允许 workflow 使用 `GITHUB_TOKEN` 写入 Release。构建 job 仅有 `contents: read`，发布 job 才有 `contents: write`。需配置以下 Secrets 和 Variables：

| 类型     | 名称                                 | 用途                                                                             |
| -------- | ------------------------------------ | -------------------------------------------------------------------------------- |
| Secret   | `TAURI_SIGNING_PRIVATE_KEY`          | Windows、macOS、Linux 与 Android updater 私钥正文，与 tauri.conf.json 的公钥对应 |
| Secret   | `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | 私钥密码；无密码密钥可留空                                                       |
| Secret   | `ANDROID_KEY_ALIAS`                  | Android upload keystore 的别名                                                   |
| Secret   | `ANDROID_KEY_PASSWORD`               | Android upload keystore 密码                                                     |
| Secret   | `ANDROID_KEY_BASE64`                 | Android upload keystore 的 Base64 内容                                           |
| Secret   | `NPM_TOKEN`                          | 发布 `@nonsplayer/plugin-sdk`；本地版本已发布时跳过该步骤                        |
| Secret   | `NONS_TELEMETRY_INGEST_KEY`          | nons-api 上报密钥，构建时嵌入 Rust；不能使用统计读取密钥                         |
| Secret   | `NONS_TELEMETRY_STATS_KEY`           | 读取发布构建统计快照；仅在构建步骤使用，不进入产物                               |
| Secret   | `SIGNPATH_KEY`                       | SignPath `test-signing` 测试签名请求的 API Token                                 |
| Secret   | `R2_ACCESS_KEY_ID`                   | 允许写入 veto 桶的 R2 S3 凭据 ID                                                 |
| Secret   | `R2_SECRET_ACCESS_KEY`               | 对应 R2 S3 凭据密钥                                                              |
| Variable | `R2_ACCOUNT_ID`                      | R2 所属 Cloudflare 账户 ID                                                       |

私钥保存在仓库外并备份，不写入 Git；公钥随应用提交。缺少签名密钥会使发布构建失败。CI 应同时配置上报密钥，客户端开发构建与 plugin-probe 不上报；本地发布构建需自行提供同名环境变量。

## 双源自动更新

- R2 固定使用 `veto` 桶中的 `nons/releases/` 前缀，与 `veto/releases/` 隔离；域名 `https://download.miaoyww.top`。版本产物位于 `nons/releases/v<版本>/`，更新清单位于 `nons/releases/latest.json`。
- GitHub 的 `latest.json` 使用 GitHub Release 附件地址，R2 清单使用同一版本的 R2 地址；两份清单的版本、发布时间与签名一致。Windows x64 与 ARM64 使用各自 NSIS EXE 更新（`windows-x86_64` 与 `windows-aarch64`），MSI 和 EXE 都保留独立签名附件；Linux x64 与 ARM64 AppImage 使用 `linux-x86_64-appimage` 与 `linux-aarch64-appimage` 条目和 AppImage 签名更新；Android ARM64 使用 `android-aarch64` 条目和 APK 的 updater 签名更新；macOS 尚未加入更新清单。Tauri 插件直接安装原始安装包，未启用 ZIP 更新包支持。
- GitHub 附件上传并公开后，再上传 R2 版本产物，全部成功后最后写入 R2 清单；版本文件设置长期缓存，最新清单设置 `no-cache`。上传仅写入 Nons 前缀，不修改 Veto 数据。R2 上传失败会使 CI 失败，GitHub 已发布内容仍可用。
- 发布客户端启动 10 秒后检查一次；关于页可手动检查。单次清单请求超时 8 秒，R2 失败再检查 GitHub；R2 正常返回无新版时结束。下载失败或签名错误时独立查询 GitHub，只有版本一致才下载备用包，并重新使用应用公钥验证签名，避免静默换成其他版本。
- 下载最长 15 分钟、上限 512MiB。桌面由 Tauri 插件下载并在内存中保存包，完成后转存临时文件并释放该缓冲；Android 将响应流式写入应用缓存目录的临时文件，写完后再读取文件校验签名。仅保留一个待安装包，安装前或正常退出时清理临时文件，未实现跨启动断点续传。安装再次验证签名，只有用户点击“重启并安装”后才停止播放、保存状态并启动安装器；Windows updater 直接退出，由安装器重新启动应用，Linux AppImage 写入后由应用重新启动；Android 在允许“安装未知应用”后拉起系统安装器，由系统替换应用并重新启动进程，未授权时保留已下载包并可重试。
- 便携版不调用安装器，先探测 R2 压缩包地址，失败时打开 GitHub 对应版本；用户退出应用后解压新版并保留 `data/`。Linux deb 与 macOS 尚未开放自动安装更新。
- 旧版本未包含 updater，第一次切换到支持更新的版本仍需手动安装。真实跨版本升级、安装器交互及线上双源故障回退须在签名版本发布后验证，单元测试和编译不替代这些验收。

## 匿名遥测

生产地址为 `https://nons-api.miaoyww.top/v1/event`，契约见相邻 `nons-api` 仓库 README。默认开启，可在设置 → 通用 → 匿名使用统计关闭；设置与首次随机生成的 UUID v4 安装标识保存在现有 SQLite settings 表，便携版使用其独立 data 目录。安装标识能关联多次启动，不代表自然人数，不来自账号或硬件。

每个发布进程生成一次启动快照；组件数组暂时固定为空并保留旧接口字段。启动时间、事件 UUID、安装 ID、版本和平台在重试中保持不变；不采集账号、歌曲、文件路径、硬件标识、IP 或 User-Agent 字段。网络基础设施仍会处理请求源地址。正文最多 64KiB，累计播放数只上传该安装的本地累计值。

单次请求超时 8 秒，不跟随重定向；仅对网络失败、429 和 5xx 进行重试。关闭开关会取消当前等待／在途请求并阻止后续上报；本地播放历史仍继续记录，重新开启后从累计快照补报。开发和探针进程不贡献统计，日志不记录请求正文、安装标识和密钥。

关于页的累计使用人次和累计播放歌曲数在发布构建前从 `GET /v1/summary` 固定注入，并显示统计快照日期；发布版运行时不请求接口，未注入快照时显示“暂无统计数据”。发布顺序为：先迁移并部署 API，再配置 `NONS_TELEMETRY_STATS_KEY`，最后运行客户端发布构建。

本地开发可在 `app/.env.local` 配置 `NONS_TELEMETRY_STATS_KEY`（该文件被 `*.local` 忽略，不会提交）。`pnpm --dir app dev` 启动时 Vite 读取密钥并请求 `GET /v1/summary`，关于页通过仅开发环境提供的 `/__dev/telemetry-summary` 获取快照；密钥只保留在开发服务器进程，不进入前端产物。未配置或请求失败时显示构建期快照或“暂无统计数据”。

Windows MSI/NSIS 安装包没有配置 Authenticode 代码签名；CI 的 `TAURI_SIGNING_PRIVATE_KEY` 只用于 Tauri updater，不会签署安装包。macOS 安装包没有配置 Apple Developer 代码签名与公证，`TAURI_SIGNING_PRIVATE_KEY` 只生成 `.app.tar.gz` 的 Tauri updater 签名；首次打开需在系统“隐私与安全性”设置中放行。Android Release 附件使用固定 upload keystore 签名，但 Google Play 上架、Play App Signing 与 AAB 发布仍待配置；APK 的 Tauri updater minisign 签名仅用于应用内更新校验，不替代 upload keystore 签名。Linux AppImage 的 Tauri updater minisign 签名已生成，但 AppImage 与 deb 没有配置发行包 GPG/deb 签名；AppImage 的可选 GPG 签名也未启用。Linux 与 Android 发布附带的 SHA-256 校验和用于检查文件完整性，不提供独立于发布渠道的签名身份。

## 本地检查发布元数据

```powershell
python scripts/release.py notes v1.0.0 .local/release-notes.md
python -m unittest discover -s scripts/tests
# 完成 pnpm --dir app build:release 后：
python scripts/release.py portable v1.0.0 app/src-tauri/target/release/bundle/portable
python scripts/release.py files v1.0.0 .local/release-files
# 完成 pnpm --dir app build:release:arm64 后（Windows ARM64）：
python scripts/release.py portable v1.0.0 app/src-tauri/target/aarch64-pc-windows-msvc/release/bundle/portable --arch arm64 --target aarch64-pc-windows-msvc
python scripts/release.py files v1.0.0 .local/windows-arm64-release-files --arch arm64 --target aarch64-pc-windows-msvc
# 收集 Android APK：
python scripts/release.py android-files v1.0.0 .local/android-release-files
python scripts/release.py linux-files v1.0.0 .local/linux-release-files
# 收集 Linux ARM64 包：
python scripts/release.py linux-files v1.0.0 .local/linux-arm64-release-files --arch arm64
# 完成 pnpm --dir app build:mac 后（macOS）：
python scripts/release.py mac-files v1.0.0 .local/macos-release-files
```

收集目录必须为空，防止把上次版本的文件一起上传。整个 CI 在 GitHub runner 上执行成功后，才能确认托管环境的构建与发布通过。

便携 ZIP 不覆盖同名文件，重新打包前需先移走已有 ZIP。便携包包含 `portable.flag`，启动时以 EXE 所在目录为基准，设置、账号、曲库、插件及其数据统一保存在 `data/`，封面、歌词与音频运行时缓存位于 `data/cache/`，WebView 数据位于 `data/webview/`，临时解码音频位于 `data/temp/`。账号与插件凭据以文件保存到 `data/credentials/`，便于随目录移动，需妥善保管。便携版与安装版独立，旧 AppData 数据和系统凭据不会自动迁移；请完整移动目录并保留标记。程序目录不可写时启动报错，不回退到 AppData；安装版继续使用系统用户目录和凭据库。
