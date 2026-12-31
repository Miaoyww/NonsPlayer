# 音乐适配器契约

本文记录 [ADR 0006](adr/0006-music-provider-adapters.md) 的当前契约与实现边界。

在线音源统一经 `MusicService → AdapterManager → MusicAdapter` 路由。网易云由独立原生 crate `nons-adapter-netease` 随宿主编译链接（源码位于 `Miaoyww/nsa-netease` 仓库）；第三方适配器以 WASM Component 形式在桌面端通过 ZIP／目录导入或商店安装，带权限确认、升级回滚和卸载。Android 不提供导入，也不在运行时替换内置网易云适配器。

历史曲目、队列、账号凭据、封面和插件任务的迁移兼容已删除。在线队列只接受完整 `MusicTrack` 与标准引用 key，封面只保存语义尺寸对象；账号索引使用 `musicAccountsV2`，不读取旧索引或 `netease-session`。旧格式数据允许失效，不做转换，用户需要重新登录、重新读取在线内容或重新扫描本地文件。探测工具通过 `NONS_PROBE_COOKIE` 显式提供凭据，不访问应用旧账号存储。

## 宿主平台职责

音乐业务经统一 MusicService / AdapterManager 路由；`plugins/music.rs` 提供通用歌曲服务和受控账号访问。旧网易云 IPC、数字歌曲 SDK、`useNetease`、`music/compatibility.rs` 及宿主迁移模块均不再提供。

`packages/music-adapter-sdk/src/queue.rs` 定义当前本地和在线队列，`metadata.rs` 投影本地元数据并验证在线身份。AccountManager 统一保存各来源的账号与不透明凭据，保留正常凭据更新回滚和账号删除墓碑重试。

`netease/mod.rs` 仅向独立歌词服务重导出平台客户端；歌词查询、匹配、解密与在线来源回退仍是明确设计。本地 NCM 解析和本地歌词关联属于当前功能。

## 公开分享链接

`SourceDescriptor.shareLinkTemplates` 可按 `track / playlist / album / artist` 声明公开 HTTP(S) 链接模板，每项包含一个 `{id}` 占位符，长度最多 2048 字节，禁止以实体 ID 改写主机；允许用户名／密码。宿主按实体真实来源选择模板，URL 编码不透明 ID；平台域名和路径只由适配器声明。未声明、来源停用或本地实体不展示链接操作，本地歌词关联不作为分享身份。旧来源描述缺少该字段时按空模板处理；沿用来源状态读取与 `adapters-changed` 失效，不新增查询或资源缓存。

## 语义封面规格

所有提供在线封面的适配器必须返回 `CoverImage = { original, small, normal, large, exlarge }`，各字段为公开 HTTP(S) 地址，不含账号凭据。`small / normal / large / exlarge` 是场景档位，具体像素和缩放协议由适配器决定；可参考 128 / 256 / 512 / 1024 px，但尺寸不是契约校验条件。曲目、收藏实体与账号头像使用同一模型。无封面可返回空字符串；非空在线字符串仅兼容历史保存数据，新的适配器结果必须完整声明四档与原图。

适配器返回的封面地址可位于任意 HTTP(S) 主机和端口，不再受主机清单约束。宿主在存在已启用来源时读取封面并可跟随重定向。读取前和交付前复核实例状态，WebUI 缓存命中也通过实时 `runtime_cover_access` 复核，不绑定账号代次。

本地封面不生成缩略图，本地文件路径不作为公共封面 URL。

## 标识与曲目

`EntityRef = { source, kind, id }`，`kind` 为 `track / playlist / album / artist`。`source` 是平台的稳定标识，与包 ID、版本和安装目录无关；`netease` 永久留给网易云，`local` 留给宿主本地曲库，不注册为在线适配器。来源标识为 1–64 字节、以小写字母开头的小写 ASCII 字母、数字和连字符。同一来源同一时间只能注册一个活跃提供者；重复注册拒绝，不按安装顺序覆盖。

可选 `Mv` 能力通过独立方法搜索和解析 MV，不改变普通曲目、搜索与播放资源契约。MV 候选仍使用 `kind: track` 的 `EntityRef` 承载适配器内不透明视频 ID；宿主按来源和候选 ID 保存关联，不能把 MV 引用当作队列曲目。

`id` 是 1–1024 字节的不透明 UTF-8 字符串，拒绝全空白与控制字符。通用音乐业务不转换数字、不裁剪、不改变大小写、不拆分分隔符；`01` 与 `1`、`A` 与 `a` 是不同 ID。`EntityRef::key()` 将来源、实体类别、ID 编码为 JSON 元组，避免拼接分隔符产生碰撞。平台适配器与独立歌词来源在各自协议边界内解释所需 ID。

`MusicTrack` 包含曲目引用、标题、别名、显示歌手、结构化歌手引用、专辑及其引用、时长、封面和 `associations`。歌手/专辑引用保持曲目来源，跨来源曲目匹配写入 `associations`，不替换身份。本地路径不属于公共曲目；由宿主维护 `LocalBinding`。本地网易云歌词绑定保留为关联，本地歌手和专辑不能因绑定被误认成网易云实体。`MusicTrack::validate` 检查请求身份、实体类别、来源与 64KiB 序列化上限；Host 网络传输不另设默认正文上限。

## 基础接口与能力组

外部适配器 Manifest 的 `permissions` 使用 `state`、`credentials`；HTTP、WebSocket、时钟与 64 KiB 安全随机数默认可用且无需授权（`permissions.system` 为旧包可选兼容字段，不参与门禁、界面展示或授权指纹），Manifest 不含目标主机字段。目标不限主机、IP、端口或 URL 凭证，网络等待与正文大小默认不限，由调用方按需约束。来源和音源描述符不含封面主机字段；授权指纹与权限变化只处理上述稳定权限、文件范围和窗口声明。

### 同平台歌词定位标识

曲目可附带可选 `lyricIdentifiers: [{kind,id}]`，缺省为空，最多 8 项。`kind` 是 1–64 字节的小写字母、数字和连字符命名空间，以小写字母开头；`id` 沿用不透明 ID 的校验规则。所有标识隐含属于 `reference.source`，不接受另报平台，不替换曲目引用，也不写入跨平台 `associations`。网易云提供 `song-id`；QQ 提供可取得的 `song-id` 与 `song-mid`，不能用音频 media_mid 代替。

歌词服务认识的 AMLL 平台为 `netease`、`qqmusic`、`applemusic`、`spotify`，分别消费 `song-id`、`song-id / song-mid`、`song-id`、`track-id`。旧曲目字段缺省时可使用明确的主引用 ID：网易云数字 ID，QQ 的 `00` 开头 songmid 或历史 `id:<数字>`，Apple Music 数字 ID 与 Spotify track ID。无法识别则保留元数据搜索，不要求适配器搜索其他平台对应关系。新增字段兼容当前契约版本，旧宿主可忽略；SDK 类型与 TypeScript 公开 DTO 同步更新。

平台取词、评分、缓存和回退仍归独立歌词服务；本字段不表示适配器实现了 `Lyrics` 能力方法。配置和缓存失效见 [缓存约定](cache-and-local.md#运行时缓存的接入)。

### 适配器歌词能力（`lyrics`）

完整 `MusicAdapter` 可声明 `lyrics` 能力直接返回标准 `Lyrics`（纯音源 `ResourceProvider` 不支持该能力）。描述符可选 `lyricPlatforms`（最多 16 项）：省略或为空仅表示支持自身平台；指定 `SourceId` 列表支持对应在线平台；包含 `"*"` 表示支持任意平台（含本地曲目）。拒绝 `"local"`。外部适配器在 `manifest.json` 的 `descriptor.lyricPlatforms` 和 `music.descriptor` 返回的同名字段中必须保持一致。

能力方法为 `music.get-lyrics`（JS SDK：`getLyrics`），输入 `{ track: MusicTrack | null, subject: LyricMatchSubject }`（在线曲目同时携带 `track` 与 `subject`；本地曲目 `track` 为 `null`），返回 `Lyrics | null`。主歌词 `format` 白名单为 `ttml`、`yrc`、`qrc`、`lrc`、`eslrc`、`lys`、`lqe`；附属轨 `translation` / `romanization` 沿用 `yrc` / `qrc` / `lrc` 自动识别。总字节上限为 `MAX_LYRIC_BYTES`（2 MiB），`ttml` 额外执行 `valid_ttml` 校验；宿主强制将返回的 `Lyrics.source` 覆盖为响应适配器的 `SourceId`，防止冒充保留来源。

在线歌词自动查询顺序为：`AMLL → QQ（分数 ≥ 80 直接返回；60–79 或未命中继续）→ 曲目所属适配器 → 网易云（精确 ID / 搜索）→ 其他跨平台歌词适配器（按 source ID 字典序依次尝试）`。单次适配器调用预算 4 秒，共享整个查询的 12 秒总预算，沿用 `AdapterManager` 读取并发许可。返回 `null` 缓存 24 小时，失败/超时/校验失败退避 30 秒。缓存键包含适配器 `source`、`adapterGeneration` 与曲目指纹/`subject`，不绑定账号代次。设置「歌词 → 来源」提供总开关与每适配器开关，单曲纠错支持将匹配平台的适配器固定为该曲歌词来源。

### 歌词匹配主体

描述符可声明可选 `lyricMatch` 能力，供平台把视频标题等容器元数据转换为真正的歌曲匹配输入。能力方法为 `music.lyric-match`，输入完整 `MusicTrack`，返回 `LyricMatchSubject { title, artists?, album?, durationMs? }`：`title` 必填且最多 256 字符，歌手最多 8 项、每项最多 128 字符，专辑最多 256 字符，`durationMs` 缺省表示沿用曲目时长。主体只用于查询和评分，不替换曲目引用、标题、歌手或关联。

宿主仅在曲目在线且适配器声明能力时调用，设 2.5 秒预算；未声明、失败、超时或返回空标题均回退到曲目原始元数据。返回主体缺少歌手或专辑时，对应评分权重不参与并重新归一化，避免部分能力来源因容器元数据被固定扣分。主体参与歌词缓存摘要，变化后旧匹配自动失效。哔哩哔哩使用视频播放器信息中的 BGM 曲名作为主体标题；取不到 BGM 信息时回退视频标题。

适配器描述符支持可选 `description`，内容须为非空白文本、最多 1024 个 Unicode 字符；旧描述符省略时兼容读取，管理页面展示并加入本地搜索。功能插件已有的 `description` 规则保持不变。

完整平台适配器与音源适配器共用 `platforms` 声明可提供音频的原始曲目平台。完整适配器省略时兼容自身平台；自身平台的必选解析能力始终保留。跨平台音源能力通过 `MusicAdapter::resolve_resource(ResourceRequest, RequestContext)` 实现，默认仅转发自身平台的 `resolve_playback`。外部完整适配器为其他平台取址时导出 `music.resolve-resource`，输入和音源适配器相同，收到原曲完整元数据及自身账号上下文；不得借用目标平台凭据。声明仅授权宿主调度，实现仍须提供相应协议，不能将网易云 ID 直接当作 QQ ID。

宿主将完整适配器的跨平台解析能力与音源适配器归一到同一 ResourceProvider 调度流程。原平台优先，失败后按适配器 ID 稳定排序逐个尝试，手动选择可优先；不增加自动歌曲匹配。平台业务注册与纯音源注册继续独立；共用能力和调度不把纯音源注册成虚构的账号平台。`platforms` 只声明适配器实际能解析音频的原始平台，跨平台协议由对应适配器实现。

曲目可携带可选的 `unavailableReason`（统一错误码）；缺省表示尚未确认不可用。该字段随在线曲目元数据保存，界面保留位置和名称并标记不可用，不将一条不可用曲目升级为整个歌单失败。该字段不改变曲目引用，也不代替播放时的资源和权限复核。QQ 适配器优先使用 MID；缺失时以数字歌曲 ID 请求详情补全，确认仍无法取得 MID 的条目保留平台数字 ID 的不透明引用 `id:<数字>`。

后端 `MusicAdapter` 的必选方法：

```text
descriptor() -> SourceDescriptor
read_track(EntityRef, RequestContext) -> MusicTrack
resolve_playback(ResolveRequest, RequestContext) -> PlaybackResource
```

返回异步 `Send` future，不依赖 WebUI 挂载，不在音频线程运行。`SourceDescriptor` 声明版本与可选能力组：搜索、浏览、账号、用户曲库、媒体库、收藏、收藏读取、歌单写入、推荐、私人 FM、歌词、歌词匹配、MV、下载和播放上报（`playbackReport`）。声明能力表示适配器实现对应组；宿主仍按当前账号、实例和权限判断可用性。当前契约版本为 3，宿主继续接受仅使用公开封面 URL 的版本 2 适配器；当前拒绝其它未知版本，不套用功能插件的 `pluginApi` 版本。外部包 Manifest、WIT/ABI 与升级协商已接入，内部和外部共用语义与契约测试。

播放上报由共享的非阻塞追踪任务从播放状态广播派生，通过有界通道异步派发给 `AdapterManager::report_playback`（独立并发信号量、10 秒超时、不占用目录读取或播放解析许可、不自动重放），绝不阻塞播放 Actor 或音频线程。原生与外部适配器共用 `musicAdapterStateV1:<source>` 非凭据状态存储保存稳定设备标识等运行态数据，与账号凭据严格隔离。

`OperationAvailability` 单独表达当前账号/曲目是否可执行及不可用错误码。缺少能力返回 `unsupported`；支持收藏但未登录返回 `unauthenticated`，不能把“平台支持”当作“当前可以操作”。平台特有能力作为可选扩展，不扩大基础接口。

分页使用 `PageRequest { cursor, limit }` 和 `Page { items, nextCursor }`。第一页 `cursor = null`，末页 `nextCursor = null`；平台 offset/page/token 由适配器解释。游标最多 4096 字节，与实体 ID 分开。`limit` 为 1–100，返回数量不得大于请求数量；业务响应不另设总序列化字节上限。调用方按来源、查询、账号和实例绑定游标，切换查询后丢弃旧页；这些约束不会更改现有 UI 的 30/50 条分页。

## 错误、会话与取消

`MusicError` 只交付稳定 `code` 与可选 `retryAfterMs`：未登录、不存在、权限不足、地区限制、限流、网络失败、能力不支持、来源不可用、取消、超时、过期上下文、无效数据和内部错误。宿主按错误码提供中文说明，不把原始平台响应直接交付用户或普通插件。诊断需要单独过滤敏感信息；契约刻意没有自由文本诊断字段。

`SessionContext` 包含来源、可空账号 ID 和账号代次。匿名请求也绑定来源及代次。`RequestContext` 增加适配器实例代次、单调时钟 deadline 和共享取消标记。管理器从调用身份构造上下文，不能接受插件自报来源或代次作为授权。请求开始、缓存命中、返回结果、成功写操作通知和预加载发布时都要复核上下文；账号切换、退出、删除、刷新成功及会话失效推进账号代次，停用/重载推进适配器代次。

管理器在等待期间主动执行超时和取消，不依赖适配器主动轮询。适配器停用后拒绝新查询、取消未完成工作、撤销资源和凭证访问；已经交给播放核心且无需适配器继续服务的资源可继续播放。队列保留身份，在来源恢复后重新解析。

## 适配器设置

适配器包可在 `manifest.json` 声明 `settings`，为整个来源提供非敏感偏好。设置定义沿用功能插件的生成式字段结构，仅允许文本、数字、开关、选择、多选和颜色控件；密码、文件和目录控件不属于适配器设置。设置声明和默认值合计不超过 64KiB，字段最多 64 个。

适配器包可在顶层声明 `authors`（每项包含 `name` 与可选 `link`）与 `repository` 作为代码仓库地址，宿主不校验这两项：缺少时安装与加载不受影响，界面留空；有值时用于卡片上的作者与“代码仓库”入口。`repository` 缺失时，作者项中的 GitHub 链接作为仓库入口的展示回退。这两项属于展示元数据，不参与权限授权。

宿主从适配器卡片的设置按钮进入独立设置页，并像插件配置页一样提供返回入口、分组字段和默认值恢复；设置项统一使用宿主 `SettingsCard`。已登录且声明设置的适配器也会在“连接你的音乐”页面直接显示同一组设置项，未声明设置的适配器保留已登录提示。修改后立即保存。每个来源的设置带单调修订号，保存前核对当前修订号和全部字段校验规则；持久化或应用失败时保留原运行值。设置保存在设备设置 `adapterPreferencesV1:<source>`，停用或重新加载不删除。适配器加载、重载及修改后通过 `MusicAdapter::configure` 获得生效值；外部 Component 的参数在这些值非空时附带顶层 `configuration` 对象，未声明设置的旧包参数不变。

设置只表达来源自身的非敏感偏好。服务器地址、账号、密码、令牌和连接测试属于连接流程，不使用该字段；缓存、预加载等宿主策略也不由适配器设置声明。

## 通用连接表单

适配器包可通过 `connectionMethods` 声明连接方式，同时声明 `account` 能力并实现可选 `connection` 方法。旧 `account` 登录接口保持不变；不声明连接方式的适配器继续使用原二维码流程。

连接请求为 `begin`、`submit` 和 `poll`。返回内容为二维码 `challenge`、结构化 `form` 或带状态码的 `progress`。表单支持文本、网址、密码和选择字段，一次最多 16 项；提交值最多 16 项，单值上限 4096 字节。宿主只把表单渲染为通用控件，不执行适配器提供的页面脚本。

挑战绑定来源、账号、适配器实例代次和 180 秒期限；账号或实例变化、取消及停用使旧提交和轮询失效。提交或轮询返回下一张表单、二维码时沿用原挑战键，不能换键续期。连接成功后适配器只交付公开账号记录与不透明凭据，前者由账号管理器保存并成为当前账号，后者写入统一凭据存储。`progress` 803 必须同时交付凭据，其他进度不得交付凭据。

外部适配器通过 `music.connection` 接收请求，调用参数与普通适配器请求一致。声明设置时参数才包含 `configuration`；旧包无需实现该导出。桌面账号区域在适配器存在连接方式时自动选用该流程，二维码账号卡保持不变。

## 播放资源与缓存

`ResolveRequest` 包含曲目引用、平台定义的首选音质字符串及允许降级开关。`PlaybackResource` 分开保存公共 `ResourceMetadata` 和后端 `ResourceAccess::Http`。元数据包含实际音质、完整/试听范围与可空绝对 Unix 毫秒有效期；外部线协议（WASM／QuickJS）还可在 `metadata` 中附带可选 `loudness` 对象（`integratedLufs`、`gainDb`、`referenceLufs`、`albumGainDb`、`truePeakDb`、`peak`、`albumPeak`；提供增益值时由 `referenceLufs` 显式声明参考基准，宿主在本地标签与实测缓存缺失时将其作为兜底）。Rust 适配器通过 `resolve_playback_with_loudness`／`resolve_resource_with_loudness`／`resolve_with_loudness` 默认方法返回 `ResolvedResource`，现有 `ResourceMetadata` 保持兼容；试听明确携带开始和结束毫秒，默认完整播放请求通过 `require_full` 拒绝试听。未知音质命名不跨平台作字符串排序；具体降级顺序由适配器实现。

URL 与请求头只供受控后端消费，不可序列化；`HttpAccess` 的 Debug 整体隐藏。资源交付播放核心前由宿主校验协议、URL 与头部合法性并建立有界句柄表；桌面原生读取器跟随重定向时，自定义请求头只发送给同源目标，不给跨源目标。`ResourceHandle` 只是身份，单独持有它不授予访问权；`ResourceLease` 同时绑定会话、实例和播放代次、单调时钟最大存活期限。资源租约以适配器提供的到期时间为准，缺省和上限均为 30 分钟；已过期、账号变更或重载后的资源重新解析。普通插件与持久化队列不获得 URL、请求头、资源句柄或凭据。

网络正文大小和等待时间由 Host 与适配器按需约束；业务请求另有 16KiB 序列化上限。播放继续使用宿主资源租约和有限存活句柄，普通读取与播放解析分开调度；设置期限、并发和资源句柄数量时不把 DTO 字节上限当作网络或进程内存额度。

`CacheScope` 按来源、账号、账号代次、实例代次、操作和规范化业务参数隔离。参数不含凭据或临时播放地址；账号匿名与登录分开。`CacheAdvice` 仅建议最大新鲜时间，容量/TTL 由宿主裁剪。成功写入用 `WriteImpact` 描述受影响操作和实体；宿主在当前上下文下失效结果及旧在途写回，失败不清空已有结果。缓存命中也检查来源是否启用，不能绕过管理器。

现有 `nativeCall`、`runtime-cache.ts`、Rust 歌曲缓存及统一歌词服务继续使用；迁移读取/写命令时同步改 [缓存与本地音乐](cache-and-local.md) 的键和失效表；歌词来源与音频来源独立，不为了新增适配器改写歌词回退策略。

## 三类管理器与账号边界

| 模块           | 独立持有与负责                                                                                  | 不负责                                                       |
| -------------- | ----------------------------------------------------------------------------------------------- | ------------------------------------------------------------ |
| AdapterManager | 来源注册表、包发现/安装、版本校验、加载/启停/重载、实例代次、能力调度、取消、资源撤销、运行故障 | 平台登录协议、账号凭据持久化、功能插件注册表、音频解码       |
| AccountManager | 来源与账号记录、当前选择、系统凭据保存、会话代次、实例范围授权、退出/删除本地清理与状态通知     | 二维码/密码/OAuth 步骤、凭据字段解释、平台刷新与远端退出协议 |
| PluginManager  | 功能插件安装、授权、运行注册表、贡献与生命周期                                                  | 适配器注册与加载、平台账号持久化                             |

安装/包校验/配置等基础设施可复用，注册表和状态分别持有；不可让 PluginManager 加载适配器再转交。平台协议留在适配器，通用音乐服务负责业务路由；本地目录、索引和权限仍在宿主。

`AccountRef` 是来源与不透明账号 ID，`AccountRecord` 仅含公开信息。适配器登录完成后交付记录和 `OpaqueCredential`（1–64KiB 二进制数据），由 AccountManager 保存；凭据没有序列化/克隆派生，Debug 隐藏内容，但不宣称内存零化或恶意代码隔离。`AccountAccess` 是后端读取/刷新替换的边界，每次调用验证来源、账号、账号代次和活跃实例。

停用不删除账号或凭据；账号退出先隔离旧会话，本地清理与适配器远端退出分别报告。删除保存账号清理该账号记录和系统凭据，不等同于停用来源。普通配置、插件 storage/secrets、文件和浏览器存储不得另存平台凭据。现有显式授权的 `account:credentials` 继续作为敏感兼容入口，不能作为新通用接口前提。原始凭据仍只能交给受信任适配器；此契约不是阻止恶意代码复制/外发凭据的沙箱。

## 运行时与执行约束

| 项目             | 当前限制                                                                                                                                                                                    |
| ---------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 单曲读取         | 每来源最多 4 个并行调用，默认不设期限；满载时等待许可，读取遇到 `rateLimited` 时按 500／1000／2000ms 重试三次                                                                               |
| 业务读取／写入   | 与单曲读取共用每来源 4 个并行并等待许可；读取遇到 `rateLimited` 按同样节奏重试，写入不自动重放                                                                                              |
| 播放解析         | 不占读取许可，默认不设期限；沿用当前歌曲与下一首任务取消                                                                                                                                    |
| 账号协议         | 每来源串行，最多 4 个调用（含执行中）等待，默认不设期限                                                                                                                                     |
| 系统凭据任务     | 账号管理最多 4 个阻塞任务；内置适配器查询 credential 预算 4、播放单独保留 2；许可在阻塞闭包中持有                                                                                           |
| 编译／读取       | 进程级最多 2 个阻塞任务；文件不设大小上限；许可在阻塞闭包持有                                                                                                                               |
| 等待中的失效检查 | 管理器每 10ms 检查来源／会话／实例及取消标记；调用方设置期限时同步执行。10ms 是调度间隔，不是实测响应承诺                                                                                   |
| 元数据与原始响应 | 公开单曲最多 64KiB；Host 原始响应默认不限大小与等待时间；网易云原生客户端另有业务 16MiB、单曲／播放 2MiB 内部限制                                                                           |
| 业务序列化       | 请求最多 16KiB；响应按页数与身份校验，不设总字节上限；账号展示 64KiB                                                                                                                        |
| 分页             | 1–100；内置网易云分类搜索／艺人专辑／收藏列表／推荐歌单固定 30、歌曲搜索最多 50；游标 4096 字节；推荐批次 100，历史和艺人曲目按页截取                                                       |
| 后端资源登记     | 最多 16 项存活所有权；弱引用在新资源登记时回收，句柄不开放 IPC                                                                                                                              |
| 交付有效期       | 平台绝对有效期与宿主 30 分钟上限取较短者；请求 deadline 不决定准备资源期限。有效期未知也最多准备 30 分钟                                                                                    |
| Host 能力        | HTTP、WebSocket、受控时钟、64 KiB 安全随机数与 `cache.invalidate`（仅限自身来源、按逻辑路径失效、16 次/秒限流）默认可用；`state`、`credentials` 按 Manifest 授权（`system` 为可选兼容字段） |

所有上限只是请求、序列化和任务数量限制，不等于 HTTP/TLS、JSON 展开或进程内存上限。Windows 单元、DOM、WASM 宿主与生产构建由 CI 和本地测试覆盖；真实账号登录、远端写入／退出、macOS/Linux 编译和基本播放、不同登录方式与 Release 性能仍需对应环境验收。桌面端外部包安装与商店已接入；Android 导入不提供。内置受信任访问不等于防恶意适配器沙箱。

## 外部 ABI 与执行限制

外部 Component（`adapter.component.wasm`）与原生 QuickJS 适配器（`adapter.js`）共用 `initialize`、`call`、`shutdown` 契约，JS 运行时细节与 SDK（`@nonsplayer/music-adapter-sdk`）见 [QuickJS 适配器与插件后端规范](quickjs-runtime.md)。适配器描述符使用当前契约版本 3，宿主仍可加载版本 2 适配器；功能插件版本协商与其分开。当前外部方法：

| method                                                       | args                                                          | 成功 data                                   |
| ------------------------------------------------------------ | ------------------------------------------------------------- | ------------------------------------------- |
| `music.descriptor`                                           | null                                                          | `SourceDescriptor`，必须与宿主预期完全相同  |
| `music.resource-descriptor`                                  | null                                                          | `ResourceProviderDescriptor`                |
| `music.read-track`                                           | 请求封套，request 为 EntityRef                                | `MusicTrack`                                |
| `music.business`                                             | 请求封套，request 为 BusinessRequest                          | `BusinessResponse`，继续使用 type/data      |
| `music.resolve-playback`                                     | 请求封套，request 为 ResolveRequest                           | 后端 `WireResource`：metadata、url、headers |
| `music.resolve-resource`                                     | 请求封套，request 为 ResourceRequest                          | 后端 `WireResource`                         |
| `music.search-resources`                                     | 请求封套，request 为 ResourceSearchRequest                    | 资源音源分页结果                            |
| `music.resolve-cover`                                        | 请求封套，request 为 CoverRequest                             | 后端 `CoverResource`：url、headers          |
| `music.report-playback`                                      | 请求封套，request 为 PlaybackReportRequest                    | `null`                                      |
| `music.search-mvs`                                           | 请求封套                                                      | MV 候选列表                                 |
| `music.resolve-mv`                                           | 请求封套                                                      | MV 资源                                     |
| `music.lyric-match`                                          | 请求封套，request 为 MusicTrack                               | `LyricMatchSubject`                         |
| `music.get-lyrics`                                           | 请求封套，request 为 `{ track: MusicTrack \| null, subject }` | `Lyrics \| null`                            |
| `music.prepare-login` / `music.account` / `music.connection` | 请求封套                                                      | 登录、账号或连接展示与结果                  |
| `runtime:event`（可选，仅会话使用 WebSocket 时触发）         | 裸事件对象（无 `session` 封套）：`binary` / `closed` / `tick` | `null`                                      |

请求封套为 `{ request, session: { source, account, generation }, adapterGeneration }`，不包含凭据、文件路径或宿主 deadline。会话不是 guest 可自行选择的权限；管理器构造并在执行期间及发布时核对它。成功封套为 `{ "status": "ok", "data": ... }`，业务失败为 `{ "status": "error", "data": { "code": "notFound", "retryAfterMs": null } }`。不使用 WebSocket 的登录与连接表单会话不会收到 `runtime:event`，适配器无需实现该回调；若在打开 WebSocket 后返回 `unsupported`，宿主停止后续事件派发而不销毁会话。transport 字符串错误或 trap 转为稳定 `internal`，不交付 guest 原始错误文本；无效 JSON、无效封套或 DTO 错误返回 `invalidData`。响应 JSON 不设固定字节上限。

执行器不设资源配额，详细规则见 [WASM 适配器执行与组合模块](wasm-adapter-runtime.md)。每次调用新建 Store 并共享已编译 Component；取消、停用或账号／实例变化会丢弃整个执行 future 及其 Store。guest trap 等只影响该请求的 Store，后续请求从干净实例恢复。外部桥不保存 guest 状态，initialize 每次调用执行；新增 Host Capability 必须绑定宿主 `RequestContext`，不能相信 guest 自报来源或账号。资源 URL 仍由既有宿主音频管线读取，后端执行不进入 streaming thread。

## 原生包与外部包

当前默认网易云包是 Rust 原生库，随应用编译和链接。独立源码/依赖/测试在 `Miaoyww/nsa-netease` 仓库维护，稳定业务接口仍由 AdapterManager 调度；它不是可拖入安装的 WASM/ZIP，不提供运行时原生库替换或卸载。升级包需重新构建应用。

第三方平台通过桌面端 Component 包安装并绑定通用 Host。原生代码必须受信任；它不在 Wasmtime 的 Store 隔离内，Host 通用网络额度也不覆盖其内部连接，不宣称凭据无法被恶意原生代码复制。

## 适配器管理

| IPC                   | 参数               | 返回/行为                                           |
| --------------------- | ------------------ | --------------------------------------------------- |
| `adapter_list`        | 无                 | `{descriptor,enabled,accountExpired}[]`，含停用来源 |
| `adapter_set_enabled` | `{source,enabled}` | 保存设备偏好后推进启停代次                          |
| `adapter_reload`      | `{source}`         | 仅启用来源可重载，推进实例代次                      |

以上管理调用通过既有 nativeCall 执行，不加入查询缓存。`musicAdapterEnabledV1:<source>` 存在宿主 SQLite settings，默认启用，启动组装之后恢复；未知来源拒绝，不产生无效设置，数据库保存失败不改变运行启停。设置变更串行，涉及磁盘的操作进入阻塞任务；关闭弹窗后丢弃旧 UI 响应，订阅清理后不会回写。

`accountExpired` 表示适配器以未登录错误拒绝了当前选中账号的凭据：适配器调用返回 `unauthenticated` 时标记，账号切换、重新登录、退出、适配器重载或后续成功调用后清除；标记期间听歌识曲的来源匹配跳过该来源。

成功启停/重载发出 `adapters-changed` 和 `music-changed`；当前窗口同时显式清理 nativeCall 查询缓存。缓存命中前后仍核对 `music_context`，插件 Rust 歌曲缓存实时核对实例，旧代次请求与预加载拒绝发布。状态通知不等于删除账号或队列；停用保留保存账号、选择、混合队列和本地歌词绑定，恢复可重新解析。已交付核心的独立 URL 可播放到结束，下一次解析若来源停用会报不可用。

原生重载只更新管理器实例代次，并非重新加载原生库；共享 HTTP 连接池继续复用。查询/播放并发仍为 4/2，账号阻塞任务仍为 4；业务序列化与平台客户端专属响应限制沿用前文。管理操作不会清除歌词磁盘缓存、原始本地文件或平台保存账号。

## 只读收藏状态

可选能力 `favoritesRead` 通过 `favoritesPage { page: { cursor, limit } }` 返回 `{ type: "favoritesPage", data: { items: EntityRef[], nextCursor } }`，仅接受同来源的歌曲引用，要求账号且属于 `music:library` 读取。每页遵守 limit（1–100）和既有返回大小限制；游标原样回传。宿主对返回游标添加来源、账号和实例绑定，续页前解包校验。宿主逐页读取，切换账号后丢弃旧结果，完成后统一更新红心状态；重复游标、超过 4000 页或 100000 项按错误处理。

既有 `favorites` 能力及 `favorites`／`setFavorite` 操作保持原语义。`favoritesRead` 不赋予写权限，界面展示已喜欢状态并禁用喜欢／取消喜欢按钮，菜单不提供对应写操作。

## 媒体库提供者

可选能力 `mediaLibrary` 表示适配器向宿主“媒体库”页面提供服务器音乐资料库，独立于流媒体平台的当前来源和“我的音乐库”。此类适配器同时声明 `account` 时，宿主只展示已连接账号对应的提供者；连接和账号操作不切换流媒体当前来源，搜索能力仍可参与聚合搜索与播放。

媒体库提供者通过 `libraryCollections { kind, filter, page }` 返回专辑、艺人和歌单分页，通过 `libraryTracks { page }` 返回全部歌曲分页；两者接受 `userLibrary` 或 `mediaLibrary` 能力授权。`favoritesRead` 提供者可通过 `favoritesTracks { page }` 返回带完整元数据的喜欢／星标歌曲分页（响应类型 `tracks`），用于媒体库的“喜欢”标签；`favoritesPage` 继续只返回歌曲引用用于全局收藏状态。所有操作遵守账号归属、游标绑定、分页上限和缓存失效规则，`setFavorite` 写入同时失效 `favoritesTracks` 查询。

## 适配器封面

轨道、专辑、艺人和歌单的 `cover` 可以是公网 URL 变体，也可以是 `{ "reference": "..." }` 形式的不透明适配器封面引用。适配器通过可选 `music.resolve-cover` 方法接收 `{ reference, size }`，由自身 client 注入平台认证后返回宿主内部使用的 `{ url, headers }` 请求描述；宿主校验地址与请求头后按来源、账号、引用和尺寸写入现有有界在线封面缓存。发给 WebView 的 `nons-cover://cover/<尺寸>/<随机句柄>` 不编码引用或账号，宿主通过持久映射还原来源、账号、会话和引用；平台凭据或带认证参数的地址不进入前端。重新登录后旧句柄不能继续使用，失效句柄需要从适配器重新取得元数据。所有内置适配器的歌曲与集合封面均使用该解析链路；头像和 MV 等不要求适配器认证的公网封面继续保留 URL 变体。

来源未声明 `favorites`／`favoritesRead`，但具有 `userLibrary` 和 `browse` 时，宿主从 `librarySummary.likedPlaylist.reference` 指定的歌单逐页读取 `tracks` 并提取同来源歌曲引用；不按名字猜测，不使用首页预览作为完整收藏状态。专门收藏能力请求失败不静默切换路径。QQ 不再声明 `favoritesRead`，复用喜欢歌单读取，每页由适配器限制为 25 首；系统目录 `dirId=201` 在普通歌单分页前排除，同名普通歌单保留。网易云继续通过 `likelist` 获取红心 ID，同时在摘要 `likedPlaylist` 填写带来源的特殊歌单引用，预览失败也保留该引用。摘要没有喜欢歌单且无读取错误时视为空收藏；读取中或失败不发布部分集合，列表保留重试入口。查询复用现有 `music_query` 账号作用域缓存，账号／适配器变化和收藏写入沿用既有失效机制，不另存完整喜欢歌曲详情。
