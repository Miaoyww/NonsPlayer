# 独立音源适配器

2026-10-15 实现。沿用 ADR 0008 的曲目平台／资源提供器分离，以及 ADR 0009 的统一 WASM Component 与通用 Host。音源由 AdapterManager 独立注册，不重复注册 `netease`／`qqmusic`，不进入账号或工作区来源列表。

## 契约与生命周期

2026-10-16：两类适配器描述符均支持可选 `description`（非空白、最多 1024 个 Unicode 字符），在统一适配器列表展示并参与搜索。`platforms` 对两类适配器表达相同含义：能够按哪些原始平台的曲目引用提供音频。完整平台适配器也可声明其他平台，并实现同一 `music.resolve-resource` 取址方法；宿主以通用 ResourceProvider 包装其能力，共用备用调度、手动选择及资源校验。完整平台适配器保留自己的账号上下文与并发预算，原平台账号／实例与提供者账号／实例任一变化都使旧请求与资源租约失效。平台业务注册与纯音源注册仍然独立，搜索仍按已声明、已实现的搜索接口运行，`platforms` 不授予跨平台搜索。

Rust 契约位于 `packages/music-adapter-sdk/src/provider.rs`。`ResourceProviderDescriptor` 包含独立 `id`、显示名称、契约版本、支持解析的 `platforms` 和支持搜索的 `searchPlatforms`。搜索平台必须是解析平台的子集；本地音乐不参与在线音源解析。

Component 与原生 QuickJS 适配器（`adapter.component.wasm` 或 `adapter.js`，位于包根或 `dist/`）共用现有 initialize／shutdown／call transport；独立音源导出以下方法：

| 方法                        | 输入                                                           | 输出                                   |
| --------------------------- | -------------------------------------------------------------- | -------------------------------------- |
| `music.resource-descriptor` | `null`                                                         | `ResourceProviderDescriptor`           |
| `music.resolve-resource`    | `{request: ResourceRequest, session, adapterGeneration}`       | `{metadata, url, headers}`，仅后端消费 |
| `music.search-resources`    | `{request: ResourceSearchRequest, session, adapterGeneration}` | `{items: MusicTrack[], nextCursor}`    |

返回沿用 `{status:"ok",data}`／`{status:"error",data:MusicError}`。`session` 是 Host 绑定的音源执行身份，不是被解析歌曲的平台账号；歌曲真实平台在 `request.track.reference.source`。资源请求包含完整通用曲目元数据、首选音质和是否允许降级；如音源声明了非敏感 `settings`，宿主会在请求参数中一并传递 `configuration`，不向音源交付原平台账号凭据。

随包描述使用 `resourceProvider` 与 `permissions`，和完整平台包的 `descriptor` 互斥。`manifest.json` 可声明顶层 `version`（SemVer），供插件目录校验 tag 与包内容；宿主只校验格式，不使用该值。独立音源可使用默认启用的 HTTP、WebSocket、系统时间与 64 KiB 安全随机数（`permissions.system` 为可选兼容字段，新包可省略），可声明非敏感 `settings`（复用统一设置页、`adapterPreferencesV1:<id>` 与修订校验）并申请 `permissions.state`（复用 `musicAdapterStateV1:<id>` 及原有容量限制），但仍不授予账号凭据权限（`permissions.credentials`）。JS/TS 适配器可通过 `@nonsplayer/music-adapter-sdk`（`nons-adapter create|build|validate`）脚手架、单文件打包并校验 Manifest，运行时规范见 [QuickJS 适配器与插件后端规范](quickjs-runtime.md)。网络等待与正文大小默认不设限制，由调用方按需约束。外部任意包安装和原始洛雪脚本导入不在本次实现范围。实例加载中／加载失败在适配器设置中分别显示；失败不阻止其它有效包加载。

每个音源最多 4 个搜索、2 个解析并发，最多注册 16 个；沿用适配器 Component 执行器与 transport 规则。启停设置保存为 `resourceProviderEnabledV1:<id>`，停用推进实例代次；在途请求和预加载资源检查音源实例及可用平台的账号／实例代次，取消或失效不再发起后续尝试。

## 播放选择

自动模式先请求曲目平台；获取、校验失败后，按音源 ID 的稳定顺序逐个尝试支持该平台且已启用的适配器（包含纯音源与声明了目标平台的完整适配器）。自身平台与跨平台解析都经过同一 ResourceProvider 调度与校验流程。每项最多尝试一次，整组总期限 24 秒，单项解析仍最多 12 秒；取消、账号或实例失效终止整个旧请求。平台停用保留既有停用语义，不借备用音源绕过。此处覆盖资源解析与交付前校验；已经交付给音频管线之后的解码、输出设备或传输中断不自动重新选源。

选择某个音源后先尝试该音源，失败再尝试官方及其它音源。选“官方”表示官方优先，仍保留获取失败后的回退；选“自动选择”清除当前条目的手动选择。音质降级遵守已有设置，试听和未知完整性的资源不能声明为完整播放。

全屏播放器“歌曲来源”提供同平台音源选择，以及搜索并手动选择其它平台歌曲。后者只替换当前队列条目的音频，保留原曲目身份、队列位置和收藏对象；展示实际音频的提供器、平台、标题和歌手，用户自行核对版本、专辑与时长。不会按歌名自动替换为另一平台歌曲。

选择仅保存在播放 Actor 内存，按队列条目 key 保存；替换／清空队列、移除条目及 FM 历史淘汰时清理。重启不恢复。切换保留当前进度；迟到的查询、选择及预加载不能覆盖新的播放代次。普通播放和无缝交接均更新播放归属；预加载下一首时不提前改变当前歌曲的归属。

开始尝试其它音源、成功变更、最终获取失败分别以状态提示明确表达；“歌曲来源”中可随时查看当前尝试或使用的提供器。URL、请求头和 API 密钥不进入队列或前端归属数据。

## 搜索与缓存

有搜索能力的已启用独立音源进入现有单曲聚合搜索及来源选择弹窗，每个平台独立分页、错误和重试。歌手／专辑／歌单分类不调用音源搜索。返回项必须包含真实平台和稳定 ID；搜索通道标识与曲目身份分开，不将音源 ID 写成音乐平台。

搜索游标绑定音源、实例代次、平台、关键词和页大小，变更后旧游标失效；结果有数量、正文大小上限，界面复用虚拟歌曲列表和滚动续载。音源返回未知时长时，优先复用已知曲库元数据；播放前通过原平台通用曲目接口补齐所选歌曲，不对整页结果逐首发起网络查询。聚合分组按真实平台计数，同一身份的晚到完整元数据可补齐先到的简略结果。音源搜索目前不加入查询缓存，关闭／变更查询后拒绝迟到结果；封面复用既有受控缓存，可位于任意 HTTP(S) 地址。临时播放 URL 不写普通缓存，预加载资源沿用正式播放的资源租约，最长 30 分钟。

GD 音乐台适配器仅提供按已有平台歌曲 ID 的替换音源解析，`searchPlatforms` 为空，不参与聚合搜索或“歌曲来源”搜索；直接调用其搜索方法也会返回 `unsupported` 且不发起网络请求，避免批量搜索耗尽上游额度。其它音源的通用搜索契约保持可用。具体能力和验收限制以该适配器独立仓库的说明为准。
