# 音乐适配器契约与迁移记录

当前实现（2026-10-24）：已删除历史曲目、队列、账号凭据、封面和插件任务的迁移兼容。在线队列只接受完整 `MusicTrack` 与标准引用 key，封面只保存语义尺寸对象；账号索引使用 `musicAccountsV2`，不读取旧索引或 `netease-session`。旧格式数据允许失效，不做转换，用户需要重新登录、重新读取在线内容或重新扫描本地文件。探测工具通过 `NONS_PROBE_COOKIE` 显式提供凭据，不访问应用旧账号存储。

以下阶段记录保留当时的决策与验证背景，其中兼容接口、旧模块和迁移承诺不再代表当前实现。

本文记录 [ADR 0006](adr/0006-music-provider-adapters.md) 的契约、已完成接线与后续注意事项。当前实现包括统一契约、独立适配器注册表、业务与账号迁移、外部 WASM Host、默认网易云原生源码包拆分、适配器设置，以及桌面端外部包导入、权限确认、升级回滚和卸载。历史曲库／队列存储仍保留旧格式；Android 导入与网易云 WASM 化未实现。

2026-10-12：ADR 0007 阶段一开始接线。来源角色配置独立于账号和适配器启停；实际队列及曲目表新增 `online` 兼容项，保存完整统一曲目和真实来源，旧网易云／本地记录不重写。统一详情导航、游标与菜单 DTO 可保留其他平台身份；尚无真实第二平台及聚合搜索。范围与验证见 [实现记录](implementation.md#当前与补充来源基础接线adr-0007-阶段一2026-10-12)。

2026-10-14：后续外部适配器共用多语言 WASM 契约，通用 Host 的建设范围与完成条件见 [ADR 0009](adr/0009-language-neutral-wasm-host.md)。当前外部桥按请求创建 Store，Host 网络等待与正文大小默认不限、由调用方显式设置；下文阶段记录继续描述当时验证结果。

## 宿主平台职责

音乐业务经统一 MusicService / AdapterManager 路由；`plugins/music.rs` 提供通用歌曲服务和受控账号访问。旧网易云 IPC、数字歌曲 SDK、`useNetease`、`music/compatibility.rs` 及宿主迁移模块均不再提供。

`packages/music-adapter-sdk/src/queue.rs` 定义当前本地和在线队列，`metadata.rs` 投影本地元数据并验证在线身份。AccountManager 统一保存各来源的账号与不透明凭据，保留正常凭据更新回滚和账号删除墓碑重试，不再含单平台迁移逻辑。

`netease/mod.rs` 仅向独立歌词服务重导出平台客户端；歌词查询、匹配、解密与在线来源回退仍是明确设计。本地 NCM 解析和本地歌词关联属于当前功能。可选描述字段、来源自身资源能力和 UI 的直接 URL／路径输入仍是现行接口语义。

## 公开分享链接

`SourceDescriptor.shareLinkTemplates` 可按 `track / playlist / album / artist` 声明公开 HTTP(S) 链接模板，每项包含一个 `{id}` 占位符，长度最多 2048 字节，禁止以实体 ID 改写主机；允许用户名／密码。宿主按实体真实来源选择模板，URL 编码不透明 ID；平台域名和路径只由适配器声明。未声明、来源停用或本地实体不展示链接操作，本地歌词关联不作为分享身份。旧来源描述缺少该字段时按空模板处理；沿用来源状态读取与 `adapters-changed` 失效，不新增查询或资源缓存。

## 语义封面规格

所有提供在线封面的适配器必须返回 `CoverImage = { original, small, normal, large, exlarge }`，各字段为公开 HTTP(S) 地址，不含账号凭据。`small / normal / large / exlarge` 是场景档位，具体像素和缩放协议由适配器决定；可参考 128 / 256 / 512 / 1024 px，但尺寸不是契约校验条件。曲目、收藏实体与账号头像使用同一模型。无封面可返回空字符串；非空在线字符串仅兼容历史保存数据，新的适配器结果必须完整声明四档与原图。

适配器返回的封面地址可位于任意 HTTP(S) 主机和端口，不再受主机清单约束。宿主在存在已启用来源时读取封面并可跟随重定向。读取前和交付前复核实例状态，WebUI 缓存命中也通过实时 `runtime_cover_access` 复核，不绑定账号代次。

旧曲库／队列与本地文件路径仍可作为字符串读取；本地封面不生成缩略图。旧功能插件的歌曲、播放状态及收藏上下文继续交付原始地址字符串，新的音乐接口使用结构化模型。

## 标识与曲目

`EntityRef = { source, kind, id }`，`kind` 为 `track / playlist / album / artist`。`source` 是平台的稳定标识，与包 ID、版本和安装目录无关；`netease` 永久留给网易云，`local` 留给宿主本地曲库，不注册为在线适配器。来源标识为 1–64 字节、以小写字母开头的小写 ASCII 字母、数字和连字符。同一来源同一时间只能注册一个活跃提供者；重复注册拒绝，不按安装顺序覆盖。

可选 `Mv` 能力通过独立方法搜索和解析 MV，不改变普通曲目、搜索与播放资源契约。MV 候选仍使用 `kind: track` 的 `EntityRef` 承载适配器内不透明视频 ID；宿主按来源和候选 ID 保存关联，不能把 MV 引用当作队列曲目。

`id` 是 1–1024 字节的不透明 UTF-8 字符串，拒绝全空白与控制字符。通用音乐业务不转换数字、不裁剪、不改变大小写、不拆分分隔符；`01` 与 `1`、`A` 与 `a` 是不同 ID。`EntityRef::key()` 将来源、实体类别、ID 编码为 JSON 元组，避免拼接分隔符产生碰撞。平台适配器与独立歌词来源在各自协议边界内解释所需 ID。

`MusicTrack` 包含曲目引用、标题、别名、显示歌手、结构化歌手引用、专辑及其引用、时长、封面和 `associations`。歌手/专辑引用保持曲目来源，跨来源曲目匹配写入 `associations`，不替换身份。本地路径不属于公共曲目；由宿主维护 `LocalBinding`。本地网易云歌词绑定保留为关联，本地歌手和专辑不能因绑定被误认成网易云实体。`MusicTrack::validate` 检查请求身份、实体类别、来源与 64KiB 序列化上限；Host 网络传输不另设默认正文上限。

## 基础接口与能力组

外部适配器 Manifest 的 `permissions` 使用 `system`、`state`、`credentials`；HTTP 与 WebSocket 默认可用且无需授权，Manifest 不含目标主机字段。目标不限主机、IP、端口或 URL 凭证，网络等待与正文大小默认不限，由调用方按需约束。来源和音源描述符不含封面主机字段；授权指纹与权限变化只处理上述稳定权限、文件范围和窗口声明。

### 同平台歌词定位标识

曲目可附带可选 `lyricIdentifiers: [{kind,id}]`，缺省为空，最多 8 项。`kind` 是 1–64 字节的小写字母、数字和连字符命名空间，以小写字母开头；`id` 沿用不透明 ID 的校验规则。所有标识隐含属于 `reference.source`，不接受另报平台，不替换曲目引用，也不写入跨平台 `associations`。网易云提供 `song-id`；QQ 提供可取得的 `song-id` 与 `song-mid`，不能用音频 media_mid 代替。

歌词服务认识的 AMLL 平台为 `netease`、`qqmusic`、`applemusic`、`spotify`，分别消费 `song-id`、`song-id / song-mid`、`song-id`、`track-id`。旧曲目字段缺省时可使用明确的主引用 ID：网易云数字 ID，QQ 的 `00` 开头 songmid 或历史 `id:<数字>`，Apple Music 数字 ID 与 Spotify track ID。无法识别则保留元数据搜索，不要求适配器搜索其他平台对应关系。新增字段兼容当前契约版本，旧宿主可忽略；SDK 类型与 TypeScript 公开 DTO 同步更新。

平台取词、评分、缓存和回退仍归独立歌词服务；本字段不表示适配器实现了 `Lyrics` 能力方法。配置和缓存失效见[缓存约定](cache-and-local.md#运行时缓存的接入)。

### 歌词匹配主体

描述符可声明可选 `lyricMatch` 能力，供平台把视频标题等容器元数据转换为真正的歌曲匹配输入。能力方法为 `music.lyric-match`，输入完整 `MusicTrack`，返回 `LyricMatchSubject { title, artists?, album?, durationMs? }`：`title` 必填且最多 256 字符，歌手最多 8 项、每项最多 128 字符，专辑最多 256 字符，`durationMs` 缺省表示沿用曲目时长。主体只用于查询和评分，不替换曲目引用、标题、歌手或关联。

宿主仅在曲目在线且适配器声明能力时调用，设 2.5 秒预算；未声明、失败、超时或返回空标题均回退到曲目原始元数据。返回主体缺少歌手或专辑时，对应评分权重不参与并重新归一化，避免部分能力来源因容器元数据被固定扣分。主体参与歌词缓存摘要，变化后旧匹配自动失效。哔哩哔哩使用视频播放器信息中的 BGM 曲名作为主体标题；取不到 BGM 信息时回退视频标题。

适配器描述符支持可选 `description`，内容须为非空白文本、最多 1024 个 Unicode 字符；旧描述符省略时兼容读取，管理页面展示并加入本地搜索。功能插件已有的 `description` 规则保持不变。

2026-10-16：完整平台适配器与音源适配器共用 `platforms` 声明可提供音频的原始曲目平台。完整适配器省略时兼容自身平台；自身平台的必选解析能力始终保留。跨平台音源能力通过 `MusicAdapter::resolve_resource(ResourceRequest, RequestContext)` 实现，默认仅转发自身平台的 `resolve_playback`。外部完整适配器为其他平台取址时导出 `music.resolve-resource`，输入和音源适配器相同，收到原曲完整元数据及自身账号上下文；不得借用目标平台凭据。声明仅授权宿主调度，实现仍须提供相应协议，不能将网易云 ID 直接当作 QQ ID。

宿主将完整适配器的跨平台解析能力与音源适配器归一到同一 ResourceProvider 调度流程。原平台优先，失败后按适配器 ID 稳定排序逐个尝试，手动选择可优先；不增加自动歌曲匹配。平台业务注册与纯音源注册继续独立；共用能力和调度不把纯音源注册成虚构的账号平台。当前网易云与 QQ 只声明自身平台，GD 声明网易云。跨平台完整适配器的调度使用合成实现验证，不表示 QQ 已具备网易云取址协议。

曲目可携带可选的 `unavailableReason`（统一错误码）；缺省表示尚未确认不可用。该字段随在线曲目元数据保存，界面保留位置和名称并标记不可用，不将一条不可用曲目升级为整个歌单失败。该字段不改变曲目引用，也不代替播放时的资源和权限复核。QQ 适配器优先使用 MID；缺失时以数字歌曲 ID 请求详情补全，确认仍无法取得 MID 的条目保留平台数字 ID 的不透明引用 `id:<数字>`。

后端 `MusicAdapter` 的必选方法：

```text
descriptor() -> SourceDescriptor
read_track(EntityRef, RequestContext) -> MusicTrack
resolve_playback(ResolveRequest, RequestContext) -> PlaybackResource
```

返回异步 `Send` future，不依赖 WebUI 挂载，不在音频线程运行。`SourceDescriptor` 声明版本与可选能力组：搜索、浏览、账号、用户曲库、媒体库、收藏、歌单写入、推荐、私人 FM、歌词、歌词匹配和下载。可选组的方法随业务迁移确定；声明能力并不表示阶段一已实现该业务。当前契约版本为 3，宿主继续接受仅使用公开封面 URL 的版本 2 适配器；当前拒绝其它未知版本，不套用功能插件的 `pluginApi` 版本。外部包 Manifest、WIT/ABI 及升级协商留到阶段四，内部和外部将共用语义与契约测试。

`OperationAvailability` 单独表达当前账号/曲目是否可执行及不可用错误码。缺少能力返回 `unsupported`；支持收藏但未登录返回 `unauthenticated`，不能把“平台支持”当作“当前可以操作”。平台特有能力作为后续可选扩展，不扩大基础接口。

分页使用 `PageRequest { cursor, limit }` 和 `Page { items, nextCursor }`。第一页 `cursor = null`，末页 `nextCursor = null`；平台 offset/page/token 由适配器解释。游标最多 4096 字节，与实体 ID 分开。`limit` 为 1–100，返回数量不得大于请求数量；业务响应不另设总序列化字节上限。调用方按来源、查询、账号和实例绑定游标，切换查询后丢弃旧页；这些约束不会更改现有 UI 的 30/50 条分页。

## 错误、会话与取消

`MusicError` 只交付稳定 `code` 与可选 `retryAfterMs`：未登录、不存在、权限不足、地区限制、限流、网络失败、能力不支持、来源不可用、取消、超时、过期上下文、无效数据和内部错误。宿主按错误码提供中文说明，不把原始平台响应直接交付用户或普通插件。诊断需要单独过滤敏感信息；契约刻意没有自由文本诊断字段。

### 适配器设置

适配器包可在 `manifest.json` 声明 `settings`，为整个来源提供非敏感偏好。设置定义沿用功能插件的生成式字段结构，仅允许文本、数字、开关、选择、多选和颜色控件；密码、文件和目录控件不属于适配器设置。设置声明和默认值合计不超过 64KiB，字段最多 64 个。

适配器包必须在顶层声明至少一位 `authors`，最多 8 位，每项包含非空 `name`（最多 128 个 Unicode 字符）和可选 HTTP(S) `link`；同时必须声明公开的 HTTP(S) `repository` 作为代码仓库地址。缺少作者或仓库地址的适配器包不能安装或加载；随包适配器同样遵守。`repository` 独立于作者列表，用于卡片上的“代码仓库”入口；旧包已在作者项中提供 GitHub 链接时仅作为展示回退。展示元数据不参与权限授权。

宿主从适配器卡片的设置按钮进入独立设置页，并像插件配置页一样提供返回入口、分组字段和默认值恢复；设置项统一使用宿主 `SettingsCard`。已登录且声明设置的适配器也会在“连接你的音乐”页面直接显示同一组设置项，未声明设置的适配器保留已登录提示。修改后立即保存。每个来源的设置带单调修订号，保存前核对当前修订号和全部字段校验规则；持久化或应用失败时保留原运行值。设置保存在设备设置 `adapterPreferencesV1:<source>`，停用或重新加载不删除。适配器加载、重载及修改后通过 `MusicAdapter::configure` 获得生效值；外部 Component 的参数在这些值非空时附带顶层 `configuration` 对象，未声明设置的旧包参数不变。

设置只表达来源自身的非敏感偏好。服务器地址、账号、密码、令牌和连接测试属于连接流程，不使用该字段；缓存、预加载等宿主策略也不由适配器设置声明。

### 通用连接表单

适配器包可通过 `connectionMethods` 声明连接方式，同时声明 `account` 能力并实现可选 `connection` 方法。旧 `account` 登录接口保持不变；不声明连接方式的适配器继续使用原二维码流程。

连接请求为 `begin`、`submit` 和 `poll`。返回内容为二维码 `challenge`、结构化 `form` 或带状态码的 `progress`。表单支持文本、网址、密码和选择字段，一次最多 16 项；提交值最多 16 项，单值上限 4096 字节。宿主只把表单渲染为通用控件，不执行适配器提供的页面脚本。

挑战绑定来源、账号、适配器实例代次和 180 秒期限；账号或实例变化、取消及停用使旧提交和轮询失效。提交或轮询返回下一张表单、二维码时沿用原挑战键，不能换键续期。连接成功后适配器只交付公开账号记录与不透明凭据，前者由账号管理器保存并成为当前账号，后者写入统一凭据存储。`progress` 803 必须同时交付凭据，其他进度不得交付凭据。

外部适配器通过 `music.connection` 接收请求，调用参数与普通适配器请求一致。声明设置时参数才包含 `configuration`；旧包无需实现该导出。桌面账号区域在适配器存在连接方式时自动选用该流程，二维码账号卡保持不变。

`SessionContext` 包含来源、可空账号 ID 和账号代次。匿名请求也绑定来源及代次。`RequestContext` 增加适配器实例代次、单调时钟 deadline 和共享取消标记。管理器从调用身份构造上下文，不能接受插件自报来源或代次作为授权。请求开始、缓存命中、返回结果、成功写操作通知和预加载发布时都要复核上下文；账号切换、退出、删除、刷新成功及会话失效推进账号代次，停用/重载推进适配器代次。

阶段一的 `check` 是可复用校验函数，尚未接入运行时。阶段二管理器还必须在等待期间主动执行超时和取消；不能依赖适配器主动轮询。适配器停用后拒绝新查询、取消未完成工作、撤销资源和凭证访问；已经交给播放核心且无需适配器继续服务的资源可继续播放。队列保留身份，在来源恢复后重新解析。

## 播放资源与缓存

`ResolveRequest` 包含曲目引用、平台定义的首选音质字符串及允许降级开关。`PlaybackResource` 分开保存公共 `ResourceMetadata` 和后端 `ResourceAccess::Http`。元数据包含实际音质、完整/试听范围与可空绝对 Unix 毫秒有效期；试听明确携带开始和结束毫秒，默认完整播放请求通过 `require_full` 拒绝试听。未知音质命名不跨平台作字符串排序；具体降级顺序由适配器实现。

URL 与请求头只供受控后端消费，不可序列化；`HttpAccess` 的 Debug 整体隐藏。资源交付播放核心前由宿主校验协议、URL 与头部合法性并建立有界句柄表；桌面原生读取器跟随重定向时，自定义请求头只发送给同源目标，不给跨源目标。`ResourceHandle` 只是身份，单独持有它不授予访问权；`ResourceLease` 同时绑定会话、实例和播放代次、单调时钟最大存活期限。未知平台有效期仍须有宿主期限；已过期、账号变更或重载后的资源重新解析。普通插件与持久化队列不获得 URL、请求头、资源句柄或凭据。

网络正文大小和等待时间由 Host 与适配器按需约束；业务请求另有 16KiB 序列化上限。播放继续使用宿主资源租约和有限存活句柄，普通读取与播放解析分开调度；设置期限、并发和资源句柄数量时不把 DTO 字节上限当作网络或进程内存额度。

`CacheScope` 按来源、账号、账号代次、实例代次、操作和规范化业务参数隔离。参数不含凭据或临时播放地址；账号匿名与登录分开。`CacheAdvice` 仅建议最大新鲜时间，容量/TTL 由宿主裁剪。成功写入用 `WriteImpact` 描述受影响操作和实体；宿主在当前上下文下失效结果及旧在途写回，失败不清空已有结果。缓存命中也检查来源是否启用，不能绕过管理器。

现有 `nativeCall`、`runtime-cache.ts`、Rust 歌曲缓存及统一歌词服务继续使用，阶段一不新建缓存。迁移读取/写命令时同步改 [缓存与本地音乐](cache-and-local.md) 的键和失效表；歌词来源与音频来源独立，不为了新增适配器改写歌词回退策略。

## 三类管理器与账号边界

| 模块                             | 独立持有与负责                                                                                  | 不负责                                                       |
| -------------------------------- | ----------------------------------------------------------------------------------------------- | ------------------------------------------------------------ |
| AdapterManager（阶段二已接内置） | 来源注册表、包发现/安装、版本校验、加载/启停/重载、实例代次、能力调度、取消、资源撤销、运行故障 | 平台登录协议、账号凭据持久化、功能插件注册表、音频解码       |
| AccountManager（阶段三起实现）   | 来源与账号记录、当前选择、系统凭据保存、会话代次、实例范围授权、退出/删除本地清理与状态通知     | 二维码/密码/OAuth 步骤、凭据字段解释、平台刷新与远端退出协议 |
| PluginManager（已有）            | 功能插件安装、授权、运行注册表、贡献与生命周期                                                  | 适配器注册与加载、平台账号持久化                             |

安装/包校验/配置等基础设施可复用，注册表和状态分别持有；不可让 PluginManager 加载适配器再转交。平台协议留在适配器，通用音乐服务负责业务路由；本地目录、索引和权限仍在宿主。

`AccountRef` 是来源与不透明账号 ID，`AccountRecord` 仅含公开信息。适配器登录完成后交付记录和 `OpaqueCredential`（1–64KiB 二进制数据），由 AccountManager 保存；凭据没有序列化/克隆派生，Debug 隐藏内容，但不宣称内存零化或恶意代码隔离。`AccountAccess` 是后端读取/刷新替换的边界，每次调用验证来源、账号、账号代次和活跃实例；阶段一只有 trait，尚无存储实现与跨来源访问验证。

停用不删除账号或凭据；账号退出先隔离旧会话，本地清理与适配器远端退出分别报告。删除保存账号清理该账号记录和系统凭据，不等同于停用来源。普通配置、插件 storage/secrets、文件和浏览器存储不得另存平台凭据。现有显式授权的 `account:credentials` 继续作为敏感兼容入口，不能作为新通用接口前提。原始凭据仍只能交给受信任适配器；此契约不是阻止恶意代码复制/外发凭据的沙箱。

## 历史数据迁移规则

阶段一的 `migration.rs` 提供**只读、无 IO 的转换函数**：`legacy_track`、`legacy_queue`、`legacy_account`。不执行启动迁移，不写数据库，不访问系统凭据库。存量 `Track`、`PlayerSnapshot`、前端 `player.ts` 和公开功能插件 SDK 保持当前格式；统一类型不提前替换旧存储。后续迁移实现必须遵循以下规则。

| 历史位置                                                                                        | 转换与保留规则                                                                                                                                                                                                        |
| ----------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| SQLite `tracks.value` 的 `kind: netease` 与数字 ID                                              | 按 source 的 ID 转为十进制字符串 `netease/track/<id>`，不从 key 或歌名猜 ID；结构化歌手/专辑同样加来源。保留旧 key → 新引用映射，超出 JS 安全整数的 Rust ID 转换不丢精度。                                            |
| `kind: local`、`local:<path-hash>`                                                              | 来源为 `local`，ID 使用原哈希，不重新按平台路径规则计算；原路径和封面资产放在 host-only `LocalBinding`。`neteaseId` 仅转为关联；公共本地曲目封面留空，由宿主根据绑定交付受控封面。                                    |
| `local_origins`、`local_file_stats`、`local_metadata`、`local_members`、`local_playlist_tracks` | 通过同一旧 key 映射在同一事务中更新关联，保留目录来源、文件统计、元数据、歌单顺序；不重扫、不改原始文件。真正迁移这些表留到统一存储切换。                                                                             |
| `settings.player`                                                                               | 转换为 `SavedQueue` 版本 1，保留顺序、重复项、当前索引、随机顺序、音量和设备；复用旧随机状态修复规则。运行状态、position、revision、错误、实际音质与 FM 会话不恢复；重启后停止，播放时重新解析资源。                  |
| 系统凭据 `NonsPlayer / netease-session`                                                         | 当前是单一 Cookie，没有持久账号列表。阶段三由网易云适配器读取/校验登录信息，再把公开 `userId` 转为字符串账号 ID，凭据字节原样交给 AccountManager。网络失败/无法确认身份则保留原条目为待迁移，不虚构账号，不清空登录。 |

`legacy_track` 上限 64KiB，`legacy_queue` 上限 8MiB/1000 首；损坏 JSON、未知来源、无效必要 ID、空本地路径或越界队列索引返回 `invalidData`，不静默过滤队列项。`legacy_account` 只转换已确认的公开 profile，不解析 Cookie。不透明凭据是后续存储归属迁移，不能作为普通 SQLite 设置写入。

持久化切换时先读取并完整转换、校验，再在 SQLite 单一事务内更新曲目、引用关系、队列和 schema 版本，失败回滚并保留旧数据。相同新身份可合并曲库记录，但不能去重播放队列或改变歌单顺序；封面绑定必须一起保存，不能仅保存 `MusicTrack` 后丢失本地封面。迁移标志随事务提交，重启不重复迁移。

系统凭据库与 SQLite 不能组成原子事务：先按来源/账号写新凭据并验证可读，再提交记录与迁移完成标志，最后删除旧条目。中断后通过标志与目标凭据复核恢复，目标已有凭据时不覆盖较新账号状态；删除失败保留可重试状态。尚未确定账号身份时不提交完成标志；日志和迁移备份不得记录原始凭据。此流程需阶段三存储与故障注入测试后才能启用。

## 本轮修改与继续开发注意事项

- 新代码集中在 Rust `music/` 功能目录，`lib.rs` 只导出契约模块；未新增第三方依赖，未改现有播放、账号、缓存与功能插件行为，因此本轮不添加用户可见 CHANGELOG 条目。
- 契约测试覆盖不透明 ID 与反序列化拒绝、能力/账号限制区分、取消/超时/来源及账号/实例代次、分页数量/大小、资源有效期/播放代次/试听、敏感 Debug 隐藏、旧在线与本地曲目、混合重复队列及账号转换、缓存作用域。测试通过只证明这些函数的语义，不能证明尚未接线的管理器授权或运行预算。
- 阶段二先实现 AdapterManager 并注册内置网易云，复用现有 Rust Client；迁移 `song` 和在线 `resolve` 的调用方。本地 NCM 解码继续归宿主，与网易云平台类分离，保留混合队列与无缝预加载回归。账号仍在旧实现期间，通过受控桥接产生会话代次，不在适配器普通存储另存 Cookie。
- 阶段三再实现 AccountManager、存储迁移和各业务能力，公开统一客户端与 TypeScript DTO；更新 `netease.*` 兼容入口说明。阶段四通过测试适配器验证真正的调度/越权拒绝/停用恢复与外部 ABI，再拆包。
- 本轮验证环境与结果见 [实现记录](implementation.md)。未测性能，不把序列化上限当作进程内存预算；macOS/Linux 构建与基本播放仍需对应环境验收。

序列化实现使用既有 Serde，通过 Context7 核对官方 [容器属性](https://serde.rs/container-attrs.html)：字符串新类型使用 `try_from = "String"`，让反序列化经过与构造一致的校验；实体与资源枚举沿用 tagged representation，没有引入自制序列化框架。

## 阶段二修改记录与注意事项（2026-10-10）

### 已接入调用链

- `music/manager.rs` 实现独立来源注册表、版本／重复来源校验、内部启停／重载与请求执行；注册表和生命周期不经过 PluginManager。`music/netease.rs` 实现内置适配器与启动接线；`MusicService` 接收统一管理器，播放 Actor 不依赖 `Netease`。平台响应和数字 ID 仅在网易云适配器／兼容边界解释。
- 插件单曲缓存继续由现有 `plugins/netease.rs` 持有，查询改经 `MusicService → AdapterManager → MusicAdapter.read_track`，没有新建第二份歌曲缓存。缓存命中和写回核对来源启用、会话代次、实例代次以及原清理代次；旧账号和重载前结果不能回填。原 `netease.get-song` 与兼容别名 `music.get-song` 保持公开形状和权限；原始凭证接口仍是独立的显式授权兼容能力。
- 当前在线曲目与下一首预加载都经统一 `resolve_playback`，音质降级、试听与有效期转换为统一资源语义。宿主只接受完整且未过期资源，再校验访问描述并登记后端资源所有权。解析结果进入有界播放命令队列时再次核对；无缝 streaming 回调只执行轻量有效性检查并设置已准备 URI，不查询网络／数据库。暂停过久造成准备资源失效时，播放 Actor 丢弃准备并按原重试预算重新解析。
- 本地文件／NCM URI 准备迁入 `local/playback_resource.rs`，仍使用原双任务解码预算、临时文件复用与释放策略；本地不会因歌词关联 ID 路由到在线适配器。歌词、队列持久化和 WebUI 数据形状保持现有实现。

### 当前预算与访问限制

| 项目             | 阶段二限制                                                                                                         |
| ---------------- | ------------------------------------------------------------------------------------------------------------------ |
| 单曲读取         | 每来源最多 4 个并行调用，默认不设期限；满载时等待许可，读取遇到 `rateLimited` 时按 500／1000／2000ms 重试三次      |
| 播放解析         | 不占读取许可，默认不设期限；沿用当前歌曲与下一首任务取消                                                           |
| 等待中的失效检查 | 管理器每 10ms 检查来源／会话／实例及取消标记；调用方设置期限时同步执行。10ms 是调度间隔，不是实测响应承诺          |
| 元数据与原始响应 | 公开单曲最多 64KiB；Host 原始响应默认不限大小与等待时间。网易云原生客户端另有业务 16MiB、单曲／播放 2MiB 内部限制  |
| 后端资源登记     | 最多 16 项存活所有权；弱引用在新资源登记时回收，句柄不开放 IPC；当前和预加载消费者持有不可序列化 token             |
| 交付有效期       | 平台绝对有效期与宿主 60 秒上限取较短者；请求 deadline 不决定准备资源期限。有效期未知也最多准备 60 秒               |
| HTTP 访问        | 只接受 HTTP(S)，URL 长度默认不限，拒绝 fragment；请求头可非空，不静默丢弃                                          |
| 重定向与音频预算 | 宿主 HTTP 默认跟随重定向，适配器可关闭。音频继续使用既有缓冲、读取期限及有限范围恢复；不预下载整首、不新建音频缓存 |

播放资源地址只要求 HTTP(S) 和有效主机，允许任意端口与 URL 凭证。普通适配器 HTTP 请求与播放资源使用相同的目标规则，没有固定主机清单。

目前 URI-only 音频管线仅支持内置网易云返回的无附加请求头资源。要求凭据头的外部适配器必须先补受控传输接线和对应测试，不能把头或带凭据 URL 交付 WebUI／功能插件。`HttpAccess`、资源 token 和 `ResolvedTrack` 的 Debug 隐藏访问数据；临时 URL 不写入持久队列。已经交给播放核心、无需适配器继续服务的资源可播至结束；停用后新读取和未交付预加载被拒绝，账号与队列不删除。

`vendor/ncm-api-rs` 保留此前固定上游 commit `133b65bfe482e41ebccf018870d3fce07bf58eb3` 的源码与许可证，只补读取前大小限制、可配置上限、稳定过大响应错误和重定向策略；没有自建网易云协议／加密实现。普通客户端与用于基础音乐调用的克隆共享原连接池。升级须核对 [补丁记录](../adapters/netease/vendor/ncm-api-rs/PATCHES.md)，重跑有界响应及宿主回归；不要改 Cargo 为未补丁的上游版本后继续宣称网络上限有效。上限是有效载荷限制，不是 JSON 展开、HTTP/TLS 或进程内存测量。

### 后续阶段注意事项

- 阶段二会话桥接只表达既有单会话的代次，`account = null` 不代表凭据一定为空，也不虚构持久账号 ID。扫码成功、退出、确认无 profile 以及适配器收到未登录错误推进代次；网络失败不当作已退出。阶段三用 AccountManager 的真实来源／账号上下文替换桥接，再启用凭据与数据库迁移。
- 内部启停／重载可验证撤销与恢复；桌面端安装管理器负责包发现、导入、权限指纹、外部实例替换和用户管理入口，升级加载失败会恢复旧包，卸载默认保留账号与专属状态。内置描述符暂不声明尚未迁移的可选能力组；不要把现有网易云搜索／写接口误当成统一 trait 已有方法。
- 旧数字队列和 TypeScript DTO 暂时保留，兼容转换有明确网易云边界；统一管理器和 trait 接受非数字 ID。阶段三公开统一客户端时再清理兼容 DTO，阶段四以测试适配器验证多来源分页、账号与外部执行预算；本轮测试适配器只用于验证已经接线的基础生命周期。
- 继续沿用 `nativeCall` 查询缓存、Rust 单曲缓存和独立歌词服务；新增业务读取／写入时按缓存影响表接入，不能缓存临时播放地址。没有账号／曲库 schema 迁移，也没有改变歌词来源顺序。
- 本机验证结果见 [实现记录](implementation.md)。Windows fakesink 与本地测试不能替代 macOS/Linux 构建、真实账号所有音质、扬声器或 Release 内存／首声延迟实测。

Tokio 的 future 丢弃／期限语义经 Context7 核对；ncm-api-rs 的响应限制查询未命中文档，改查上述固定版本官方源码，确认原客户端整包读取后补丁。HTTP 读取与重定向复用 Reqwest API，没有新建网络框架。

## 阶段三修改记录与注意事项（2026-10-10）

### 业务归属与修改清单

- `music/business.rs` 定义统一业务与账号展示 DTO，`manager.rs` 负责校验、能力／账号判断、请求预算、会话隔离、游标和写入代次。适配器可选 `business`／`account` 方法默认返回 `unsupported`。`netease_business.rs` 复用既有固定版本平台客户端，完成平台转换；没有自建网易云协议或加密库。内置来源声明 Search、Browse、Account、UserLibrary、Favorites、PlaylistWrite、Recommendations、PrivateFm 八个能力组。
- 统一读取覆盖搜索／建议、实体详情、歌单／专辑曲目、艺术家歌曲／专辑、歌曲补充信息、曲库预览、收藏列表／喜欢、历史、推荐歌单／分类／私人雷达与推荐／FM 曲目。写入覆盖喜欢、歌单新建／编辑／删除、添加／移除歌曲及 FM 不喜欢。错误仅交付稳定 `MusicError`，平台原始响应不进入通用 DTO。
- `music/compatibility.rs` 是宿主旧数字 DTO／offset 的迁移桥，所有在线业务都经统一管理器；`application/mod.rs` 不再直接调用平台业务。现有页面、播放快照、TrackSource 和 SQLite 曲库／队列仍保留旧形状；这不表示已完成统一存储迁移。旧“播放整个收藏”桥按页读取、最多 1000 首、整体期限 12 秒，保持顺序和重复项。
- `music/accounts.rs` 及 `accounts/tests.rs` 管理公开记录、当前选择、代次、系统凭据和恢复；`storage.rs` 只保存公开 JSON。`netease/mod.rs` 的平台客户端只读受控会话快照，二维码轮询返回待确认凭据，账号管理器才持久化。`account/` 界面新增保存账号选择／删除及添加账号，退出显示本地和远端结果；异步结果按账号变更事件隔离。
- `features/music/client.ts` 与 `packages/plugin-sdk/music.d.ts` 提供宿主客户端和公开类型；插件 `useMusicSource` 与后端 `music.sources/read-track/query/write` 提供通用能力。`plugins/netease.rs` 复用原 128 条歌曲缓存，以 EntityRef 为身份并复核账号／实例／写代次；没有新增歌曲缓存。灵动岛后端改用 `music.read-track`。

### 账号持久化、恢复和边界

公开索引在现有 SQLite settings 的 `musicAccountsV1`：记录、每来源当前选择、旧凭据迁移标志和待删除墓碑，账号记录与删除墓碑各最多 100 条；连续物理删除失败使墓碑达到上限时，拒绝新增删除并保留待处理账号，避免写出无法恢复的索引。凭据只存于系统 keyring 的 `NonsPlayer / music-account-v1-<SHA256(AccountRef JSON)>`，使用二进制 secret API；不写 SQLite、插件 storage、前端缓存或日志。它是存储命名空间，不能作为插件持有的访问授权。

旧 `NonsPlayer / netease-session` 用 password API 读取后转换为 UTF-8 Cookie 字节，避免 Windows 旧密码 UTF-16 与新 binary secret 混读。只有适配器通过 profile 确认真实 userId 才迁移；网络错误不提交身份或完成标志。顺序是写新 secret、读回验证、提交公开索引与标志、删除旧 secret。写入／读回／公开提交失败保留旧条目；中断后发现已有目标时不覆盖较新凭据，完成标志存在时重启重试旧条目删除。重新登录同一账号若公开提交失败，恢复原 secret。

账号删除先提交墓碑并撤销选择，再清理 secret；清理失败不会在重启时恢复被删除账号，启动重试。退出先准备旧会话的远端操作，再清理本地、推进代次，最后执行远端请求；返回 `LogoutReport { localCleared, localError, remoteError }`。`localCleared=true` 表示宿主已隔离本地账号，系统凭据物理删除仍可能失败并由 localError 提示。删除保存账号不会发送平台退出请求；停用来源也不退出或删除账号。确认会话失效撤销当前选择但保留保存记录，允许重新选择／登录。

适配器只获得绑定 RequestContext 的 AccountAccess，读取／刷新验证来源、账号、代次、实例与期限，刷新成功推进会话代次。账号变更发出 `music-account-changed`，现有喜欢状态、FM 与查询缓存丢弃旧结果。二维码 challenge 最多保留 4 个、180 秒过期，轮询同时核对生成时会话和实例；重新选择账号后旧二维码不能提交登录。当前 AccountRequest/Presentation 是内置二维码展示契约；不同平台的密码／浏览器授权展示和外部访问令牌仍需阶段四设计验证。

### 接口与兼容迁移

宿主 IPC：`music_sources`、`music_context`、`music_read_track`、`music_query`、`music_write`、`music_account`、`music_accounts`、`music_select_account`、`music_remove_account`。查询与写入分开，主 WebView 沿用既有受信任边界。宿主 `musicClient` 查询在缓存前后复核来源作用域；普通插件没有账号管理或原始凭据权限。

插件接口（详见 [插件文档](plugins.md#统一音乐客户端adr-0006-阶段三)）：

| 能力               | 权限                                                    | 参数／返回                                                       |
| ------------------ | ------------------------------------------------------- | ---------------------------------------------------------------- |
| `music.sources`    | `music:metadata`                                        | 来源描述列表                                                     |
| `music.read-track` | `music:metadata`                                        | `{ reference: EntityRef }` → `MusicTrack`                        |
| `music.query`      | 公开读取 `music:metadata`；账号相关读取 `music:library` | `{ source, request: MusicReadRequest }` → tagged `MusicResponse` |
| `music.write`      | `music:write`                                           | `{ source, request: MusicWriteRequest }` → 写入影响范围          |

`useMusicSource()` 对应 `sources/getTrack/query/write`。引用 ID 是字符串，调用方不得 parseInt 或跨来源替换引用；nextCursor 原样回传，同一查询保持参数和 limit，账号、实例或写入代次变化后从首页开始。结果为 `{type,data}`，读取响应没有 write，写响应没有曲目数据。来源缺少能力时返回 unsupported，当前缺少账号时返回 unauthenticated。

`useNetease().getSong(id)`、`netease.get-song` 以及 `music.get-song` 保留旧数字 ID／DTO 形状，已标记 deprecated，内部转统一单曲接口。`netease.account-credentials` 仅保留显式 `account:credentials` 的敏感兼容访问，不作为新的音乐查询或写入前提。新通用能力不得添加到 `netease.*`。历史队列迁移需要后续独立、原子数据库事务与本地绑定迁移，不能仅替换前端 Track 类型。

### 预算、缓存与后续验证

| 项目           | 当前限制                                                                                                                                                                                       |
| -------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 普通单曲读取   | 每来源 4 个并行，默认不设期限                                                                                                                                                                  |
| 业务读取／写入 | 与单曲读取共用每来源 4 个并行并等待许可；读取遇到 rateLimited 按 500／1000／2000ms 重试，写入不自动重放                                                                                        |
| 账号协议       | 每来源串行，最多 4 个调用（含执行中）等待，默认不设期限                                                                                                                                        |
| 系统凭据任务   | 账号管理最多 4 个阻塞任务；内置适配器查询 credential 预算 4、播放单独保留 2；许可在阻塞闭包中持有                                                                                              |
| 请求／响应     | Host 网络大小与期限默认不限；业务请求序列化上限 16KiB；业务响应按页数与身份校验，不设总字节上限；网易云原生客户端另限制业务原始响应 16MiB、单曲／播放原始响应 2MiB；账号展示 64KiB；单曲 64KiB |
| 分页／聚合     | 契约每页 1–100；内置分类搜索／艺人专辑／收藏列表／推荐歌单固定 30、歌曲搜索最多 50；游标 4096 字节；推荐批次 100、历史和艺人曲目按页截取；旧整收藏桥最多 1000                                  |

系统凭据 API 与 SQLite 为同步 I/O，spawn_blocking 已运行任务不能被强行中止，许可不会随被丢弃的 future 释放。凭据提交前再检查上下文，旧任务不能发布新选择；正在执行的 OS I/O 仍可能超出调用方设置的异步期限。阶段四仍需真实外部执行与不同平台 keyring 验证；现有原生只读探测工具仍使用旧 Cookie，迁移后不代表有已保存账号支持，真实登录验收应使用宿主。

`music_query/read_track` 加入现有 nativeCall 查询缓存，键带来源、会话／实例和写代次；旧在线缓存命中前后也查询 music_context，来源停用或重载不能绕过后端检查。写成功推进来源写代次，旧在途读取拒绝，并发出携带具体操作、来源、歌曲或歌单引用的 `music-write`；前端与统一客户端按该引用失效相关读取，收藏不清理搜索等无关查询，失败不触发成功写入通知。账号及来源结构性变化继续清理相关查询缓存；公开封面与独立歌词缓存仍遵循原策略。上下文复核增加本地 IPC；未测命中延迟，不将设计预算当作实测性能。

所有上限只是请求、序列化和任务数量限制，不等于 HTTP/TLS、JSON 展开或进程内存上限。未新增依赖。Windows 单元、DOM、WASM 宿主与生产构建记录见 [实现记录](implementation.md#统一音乐适配器adr-0006-阶段三2026-10-10)；真实账号登录、远端写入／退出、macOS/Linux 编译和基本播放、外部 ABI、多来源 UI、不同登录方式与 Release 性能仍需后续验收。桌面端外部包安装已经接线，应用商店和 Android 导入仍未开放；内置受信任访问不等于防恶意适配器沙箱。

### 阶段三后续修复：大歌单预览原始响应预算（2026-10-10）

网易云的完整歌单体响应可能远大于单曲详情，因此原生适配器按用途分离响应限制：业务客户端最多 16MiB，单曲与播放解析客户端最多 2MiB，并在传输读取和解码后校验。超过对应限制返回 `invalidData`。业务结果本身不设统一序列化总额度，由分页数量、DTO、来源和实体身份校验约束；大歌单在宿主提取分页预览前不会被统一响应预算误判。外部 Component 使用 Host 原始字节传输，不套用这两个原生客户端限制。

## 阶段四修改记录与注意事项（2026-10-10）

### 修改清单与接线范围

- `music/external.rs` 实现外部后端加载、描述符一致性检查、音乐 JSON ABI 转换，与功能插件共用同一执行器配置。`ExternalAdapter::load(path, expected)` 成功后，后端调用 `AdapterManager::register(adapter, sessionProvider)`；来源由宿主传入的预期描述符和 guest 自报描述符共同核对，不能按功能插件 manifest 自动注册。
- `plugins/music-fixture/backend/` 是独立 Cargo Component 项目，使用公开 WIT，不导入宿主 crate。来源 `fixture-radio`，必选单曲／资源解析以及可选 Search／Browse；没有账号能力。fixture 不随包安装，不发起网络请求，资源 URL 是测试数据，不能据此宣称已经完成真实第二平台接入。
- `infrastructure/wasm_runtime.rs` 提取共享 Component 执行器，开放 crate 内部的 HostHandler／from_component；`plugins/runtime.rs` 只绑定功能插件 Context，外部适配器按来源绑定独立 Host，不引用插件运行模块。五个既有音乐探测 example 同步引入共享模块，避免独立编译依赖完整插件系统。三个管理器没有合并，没有向功能插件公开新适配器管理权限。共享加载路径直接读取整个 Component，不设文件大小上限。
- `pnpm --dir app plugins:fixtures` 同时构建原运行 fixture 与音乐 fixture；format／format:check 加入音乐 fixture。独立 Cargo.lock 提交，生成 bindings 和 target 沿用忽略规则。没有新增宿主依赖、缓存、IPC 或产品入口，本轮无用户可见 CHANGELOG 条目。

### 受限外部 ABI v2

Component transport 复用 `plugins/wit/plugin.wit` 的 `nons:plugin@1.0.0`：initialize、call、shutdown 的签名不变；新适配器的 `SourceDescriptor.contractVersion = 3`，与功能插件版本协商分开，宿主仍可加载版本 2 适配器。外部桥只调用下表方法：

| method                 | args                                 | 成功 data                                 |
| ---------------------- | ------------------------------------ | ----------------------------------------- |
| music.descriptor       | null                                 | SourceDescriptor，必须与宿主预期完全相同  |
| music.read-track       | 请求封套，request 为 EntityRef       | MusicTrack                                |
| music.business         | 请求封套，request 为 BusinessRequest | BusinessResponse，继续使用 type/data      |
| music.resolve-playback | 请求封套，request 为 ResolveRequest  | 后端 WireResource：metadata、url、headers |
| music.resolve-cover    | 请求封套，request 为 CoverRequest    | 后端 CoverResource：url、headers          |

请求封套为 `{ request, session: { source, account, generation }, adapterGeneration }`，不包含凭据、文件路径或宿主 deadline。会话不是 guest 可自行选择的权限；管理器构造并在执行期间及发布时核对它。成功封套为 `{ "status": "ok", "data": ... }`，业务失败为 `{ "status": "error", "data": { "code": "notFound", "retryAfterMs": null } }`。transport 字符串错误或 trap 转为稳定 internal，不交付 guest 原始错误文本；无效 JSON、无效封套或 DTO 错误返回 invalidData。响应 JSON 不设固定字节上限。

TrackPage 的 JSON 是展平的 `{ items, nextCursor, total, description }`，没有额外 page 属性。外部 fixture 的真实反序列化回归发现并修正了此处形状误用。平台游标原样交给 guest，宿主对外包装查询／账号／实例／写代次作用域；测试确认首批 `广播:α/first`、continuation `continuation:β/page` 和最后一页 `广播:β/last`，不是每次返回同一页。

WireResource 仅在后端反序列化；域模型 PlaybackResource／HttpAccess 没有增加 Serialize，Debug 隐藏 URL 和请求头。返回后统一管理器照常拒绝过期、试听和当前音频管线不支持的请求头；域模型不会为了通过 fixture 静默丢弃头。临时 URL 不进入 nativeCall、插件 DTO、查询缓存或队列。

### 执行限制与生命周期

2026-11-03 起执行器不再设资源配额，`Budget`、`MemoryLimits` 与 `StoreLimits` 已删除。当前实际约束：

| 项目       | 现状                                                                                                 |
| ---------- | ---------------------------------------------------------------------------------------------------- |
| 编译／读取 | 进程级最多 2 个阻塞任务；文件不设大小上限；许可在阻塞闭包持有                                        |
| 运行并发   | 每外部适配器读取最多 4 并等待许可；播放解析不占读取许可                                              |
| Store      | 每次调用新建，共享已编译 Component；不限制线性内存、memory 数量、instances、tables 或表元素          |
| CPU        | 不设 fuel；Engine 每 10 毫秒递增 epoch，使 guest 计算回到异步执行器，不计数也不拒绝                  |
| 时间       | 运行时和管理器默认不设期限；调用方可在 `RequestContext` 设置期限，管理器每 10ms 复核失效             |
| JSON       | 请求业务 DTO 最多 16KiB；响应不设固定字节上限，但必须是合法封套和 DTO，否则按 invalidData 处理       |
| Host 能力  | HTTP／WebSocket 默认可用；system、state、credentials 按 Manifest 授权；system 另开放受控时钟与随机数 |

请求取消、停用或账号／实例变化会丢弃整个执行 future 及其 Store，不将中断后的 Store 交给下一请求。guest trap 等只影响该请求的 Store，后续请求从干净实例恢复；来源注册和账号选择不会因此删除。descriptor 加载发生在注册前，平台调用阶段由 AdapterManager 统一期限约束；阻塞读取／编译不能被异步 future 强行终止，仍由上述编译许可控制数量，没有宣称硬实时编译期限。

外部桥暂不保存 guest 状态，initialize 每次调用执行，shutdown 不作为持久化或资源清理前提。需要长驻登录状态的适配器不能直接套用此生命周期；应设计显式后端 challenge／账号存储接口，不得把凭据或会话放入 guest 临时全局变量后依赖下次调用。新增 Host Capability 时必须绑定宿主 RequestContext，不能相信 guest 自报来源或账号。资源 URL 仍由既有宿主音频管线读取，后端执行不进入 streaming thread。

执行器不再设进程总预算，也不再有 Store 线性内存合计上限：多个并发 Store 的实际占用取决于各 guest 分配，目前没有测量。独立实例化换取取消／账号隔离，但增加调用成本；单个 guest 可以耗尽机器内存或长期占用执行，恢复只能停用插件、取消账号或结束进程。未测 Release 首声延迟与内存，不能用此 fixture 的小数据代表真实平台性能。

### 回归与阶段五注意事项

真实外部 Component 回归覆盖非数字／Unicode ID、两页 token、缺少 Favorites 能力、账号代次使旧游标失效、跨来源响应拒绝、账号读取 Host 越权拒绝、过期／试听／带头资源拒绝、停用／恢复／重载、敏感 Debug、查询满载时播放保留容量、取消后许可释放、trap／非法 JSON／大响应与下一请求恢复、版本／身份不符、编译超载及非法文件拒绝。原 TestAdapter 与 AccountManager 测试继续覆盖在途停用与账号／实例取消、缓存作用域、原始凭据越权拒绝、停用保留保存账号、删除墓碑与旧提交隔离；没有操作开发机真实账号。

当前仍需补：应用商店和 Android 导入；显式网络期限、大响应与播放保留预算的验收；绑定 AccountAccess 的凭据读取／刷新和登录完成／退出 ABI；有界 challenge 与不同登录展示；长驻执行或明确无状态协议的成本测量。当前 loader 明确拒绝未接线的能力声明，不能把尚未接线的账号、曲库、收藏等能力先写进描述符。复用功能插件 HTTP 基础设施时也不能赋予整个 Context 或其账号兼容能力。

历史 TrackSource、持久曲库／队列和播放器兼容 DTO 仍保留旧形状；本轮验证统一后端契约，未让任意外部来源在现有数字页面／混合队列 UI 中直接播放。后续接入须单独做原子数据迁移与通用播放入口，继续核对本地绑定、歌词关联、账号／缓存失效。真实外部音频、WebView 释放后播放、跨平台构建／基本播放和真实平台不同登录流程仍需对应环境验收。

Wasmtime 的 epoch interruption 与 `epoch_deadline_async_yield_and_update` 经 Context7 核对官方 Rust API；取消后不恢复任何额度，被丢弃的 Store 直接释放。实际宿主固定版本继续为 46.0.1，没有新增执行框架。验收结果见 [实现记录](implementation.md)。

## 阶段五修改记录与注意事项（2026-10-10）

### 修改清单与当前归属

- `packages/music-adapter-sdk/` 是无宿主依赖的后端契约 crate；迁入原有 account/adapter/business/identity/resource 定义、错误以及必要的历史 Track/Lyrics DTO 与纯曲目转换。宿主 `music/mod.rs` 重新导出相同类型，契约版本保持 1；播放器快照、队列事务与账号持久化仍留在宿主。
- `adapters/netease/` 是默认随包提供的独立原生适配器源码 crate，拥有 `NeteaseAdapter`、业务/账号转换、平台客户端、搜索/详情/曲库与固定补丁版 ncm-api-rs。`vendor/ncm-api-rs` 从宿主整体迁入包内，协议、许可证、补丁、读取上限及上游 commit 不变。宿主 Cargo 移除直接 ncm-api-rs、cookie、qrcode 依赖；cookie/qrcode 随平台包归属移动。没有新增第三方协议、HTTP 框架、账号存储或播放引擎。
- `music/bundled.rs` 只组装默认包、AdapterManager 与单来源账号桥；适配器不再持有具体 AccountManager。`ProviderAccounts` 绑定来源，读取前后检查会话/实例，账号请求结果仍经统一账号管理提交。系统凭据继续只在宿主保存；不是把 AccountManager、SQLite 或 keyring 源码复制进适配器。
- `music/service.rs` 只处理统一资源与本地播放；旧数字 DTO/offset 转换明确归入 `music/compatibility.rs`。宿主 `netease/mod.rs` 仅保留包 DTO/歌词客户端导入及旧凭据只读探测入口，不包含平台协议实现。独立歌词服务继续复用包内平台客户端，不因音频来源拆包改变歌词来源/缓存。
- PluginManager 与 SongService 移除 Netease 客户端依赖。`netease.account-credentials` 的敏感兼容能力仍需已有 `account:credentials` 授权，通过 AccountManager 的有界阻塞任务实时读取，返回前核对账号和适配器实例；不缓存，不作为通用音乐接口前提。
- `music/settings.rs` 与 `features/settings/pages/adapters.tsx` 接入独立管理入口，设置导航使用 `lucide-react` 的 Blocks；复用 SettingsCard、Button、Switch、设置弹窗滚动 shell 和主题 tokens，显示能力与启停状态，提供刷新及重载。没有混入功能插件的注册表、授权、配置或贡献管理。
- 五个在线只读 example 更新包/契约入口，移除无关宿主模块包含；format/format:check 同时覆盖两个新 crate。适配器独立 Cargo.lock 沿用宿主已锁定版本，没有顺带升级依赖。两个 README 记录构建、职责与执行方式。

### 原生源码包与外部 ABI 的区别

当前默认网易云包是 Rust 原生库，随应用编译和链接。独立源码/依赖/测试可以单独维护，稳定业务接口仍由 AdapterManager 调度；它不是可拖入安装的 WASM/ZIP，不提供运行时原生库替换或卸载。升级包需重新构建应用。第三方平台可通过桌面端 Component 包安装并绑定通用 Host；阶段四 fixture 的基础全拒绝 Host 继续用于最小权限回归。

选择此方式保留现有成熟 SDK、共享连接池和登录协议，避免以受限测试桥冒充完整平台运行时。原生代码必须受信任；它不在 Wasmtime 的 Store 隔离内，Host 通用网络额度也不覆盖其内部连接，不宣称凭据无法被恶意原生代码复制。阶段四“拆包前须补”的外部能力门槛适用于迁入 WASM 执行器的路线；本阶段没有越过这些门槛向第三方开放权限。

### 设置、缓存与生命周期

| IPC                   | 参数               | 返回/行为                            |
| --------------------- | ------------------ | ------------------------------------ |
| `adapter_list`        | 无                 | `{descriptor,enabled}[]`，含停用来源 |
| `adapter_set_enabled` | `{source,enabled}` | 保存设备偏好后推进启停代次           |
| `adapter_reload`      | `{source}`         | 仅启用来源可重载，推进实例代次       |

以上管理调用通过既有 nativeCall 执行，不加入查询缓存。`musicAdapterEnabledV1:<source>` 存在宿主 SQLite settings，默认启用，启动组装之后恢复；未知来源拒绝，不产生无效设置，数据库保存失败不改变运行启停。设置变更串行，涉及磁盘的操作进入阻塞任务；关闭弹窗后丢弃旧 UI 响应，订阅清理后不会回写。

成功启停/重载发出 `adapters-changed` 和 `music-changed`；当前窗口同时显式清理 nativeCall 查询缓存。缓存命中前后仍核对 music_context，插件 Rust 歌曲缓存实时核对实例，旧代次请求与预加载拒绝发布。状态通知不等于删除账号或队列；停用保留保存账号、选择、混合队列和本地歌词绑定，恢复可重新解析。已交付核心的独立 URL 可播放到结束，下一次解析若来源停用会报不可用。

原生重载只更新管理器实例代次，并非重新 dlopen/释放原生库；共享 HTTP 连接池继续复用。查询/播放并发仍为 4/2，账号阻塞任务仍为 4；业务序列化与平台客户端专属响应限制沿用前文。这里只记录设计与回归，不把数量限制当作 Release 延迟或进程内存实测。管理操作不会清除歌词磁盘缓存、原始本地文件或平台保存账号。

### 验证与维护注意事项

回归覆盖设备启停重启恢复、停用拒绝重载、未知来源拒绝、写盘失败保留运行状态、账号桥跨来源/旧实例/停用拒绝、恢复凭据及保存记录保留；DOM 回归覆盖保存完成前不改变开关、失败提示、重复操作禁用、缓存失效、过期列表响应与卸载后响应丢弃。独立网易云包保留全部 22 项平台转换与有界大歌单响应回归；统一宿主契约、WASM fixture 和混合队列回归继续执行。

后续新增原生包必须由宿主显式组装并绑定专用 ProviderAccounts，不能复用网易云的原始凭据桥；新增通用业务不得导入平台客户端或扩展旧数字 DTO。迁入外部 WASM 时先实现/验证网络、账号与包权限，不将 native crate 的完整能力直接写入现有受限外部描述符。历史数据库原子迁移、真实第二平台、不同登录展示、跨平台编译/基本播放、真实登录/远端写入/WebView 回收后播放和 Release 性能仍需对应实现与环境验收。实际命令与结果见 [实现记录](implementation.md#统一音乐适配器adr-0006-阶段五2026-10-10)。

### 只读收藏状态

可选能力 `favoritesRead` 通过 `favoritesPage { page: { cursor, limit } }` 返回 `{ type: "favoritesPage", data: { items: EntityRef[], nextCursor } }`，仅接受同来源的歌曲引用，要求账号且属于 `music:library` 读取。每页遵守 limit（1–100）和既有返回大小限制；游标原样回传。宿主对返回游标添加来源、账号和实例绑定，续页前解包校验。宿主逐页读取，切换账号后丢弃旧结果，完成后统一更新红心状态；重复游标、超过 4000 页或 100000 项按错误处理。

既有 `favorites` 能力及 `favorites`／`setFavorite` 操作保持原语义。`favoritesRead` 不赋予写权限，界面展示已喜欢状态并禁用喜欢／取消喜欢按钮，菜单不提供对应写操作。QQ 本轮仅接读取。

### 媒体库提供者

可选能力 `mediaLibrary` 表示适配器向宿主"媒体库"页面提供服务器音乐资料库，独立于流媒体平台的当前来源和"我的音乐库"。此类适配器同时声明 `account` 时，宿主只展示已连接账号对应的提供者；连接和账号操作不切换流媒体当前来源，搜索能力仍可参与聚合搜索与播放。

媒体库提供者通过 `libraryCollections { kind, filter, page }` 返回专辑、艺人和歌单分页，通过 `libraryTracks { page }` 返回全部歌曲分页；两者接受 `userLibrary` 或 `mediaLibrary` 能力授权。`favoritesRead` 提供者可通过 `favoritesTracks { page }` 返回带完整元数据的喜欢／星标歌曲分页（响应类型 `tracks`），用于媒体库的"喜欢"标签；`favoritesPage` 继续只返回歌曲引用用于全局收藏状态。所有操作遵守账号归属、游标绑定、分页上限和缓存失效规则，`setFavorite` 写入同时失效 `favoritesTracks` 查询。

### 适配器封面

轨道、专辑、艺人和歌单的 `cover` 可以是公网 URL 变体，也可以是 `{ "reference": "..." }` 形式的不透明适配器封面引用。适配器通过可选 `music.resolve-cover` 方法接收 `{ reference, size }`，由自身 client 注入平台认证后返回宿主内部使用的 `{ url, headers }` 请求描述；宿主校验地址与请求头后按来源、账号、引用和尺寸写入现有有界在线封面缓存。发给 WebView 的 `nons-cover://cover/<尺寸>/<随机句柄>` 不编码引用或账号，宿主通过持久映射还原来源、账号、会话和引用；平台凭据或带认证参数的地址不进入前端。重新登录后旧句柄不能继续使用，失效句柄需要从适配器重新取得元数据。所有内置适配器的歌曲与集合封面均使用该解析链路；头像和 MV 等不要求适配器认证的公网封面继续保留 URL 变体。

来源未声明 `favorites`／`favoritesRead`，但具有 `userLibrary` 和 `browse` 时，宿主从 `librarySummary.likedPlaylist.reference` 指定的歌单逐页读取 `tracks` 并提取同来源歌曲引用；不按名字猜测，不使用首页预览作为完整收藏状态。专门收藏能力请求失败不静默切换路径。QQ 不再声明 `favoritesRead`，复用喜欢歌单读取，每页由适配器限制为 25 首；系统目录 `dirId=201` 在普通歌单分页前排除，同名普通歌单保留。网易云继续通过 `likelist` 获取红心 ID，同时在摘要 `likedPlaylist` 填写带来源的特殊歌单引用，预览失败也保留该引用。摘要没有喜欢歌单且无读取错误时视为空收藏；读取中或失败不发布部分集合，列表保留重试入口。查询复用现有 `music_query` 账号作用域缓存，账号／适配器变化和收藏写入沿用既有失效机制，不另存完整喜欢歌曲详情。
