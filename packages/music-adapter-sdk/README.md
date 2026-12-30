# 音乐适配器后端契约

`nons-music-adapter-sdk` 2.0.0 提供共享的来源与曲目、能力、业务与账号请求、错误、取消、分页、资源和后端 trait。宿主和默认网易云包使用同一组类型，宿主 `music` 模块只重新导出契约。

`ProviderAccounts` 是宿主为受信任原生后端绑定的单来源桥，提供当前会话、受限凭据读取和账号失效通知；不暴露存储或其他来源的账号管理。它与 `AccountAccess` 一样不是普通功能插件的公开权限。实现方每次读取必须复核来源、账号和实例代次，并将持久凭据处理放在有界阻塞任务中。`ProviderDiagnostics` 为原生适配器提供脱敏且限流的非敏感诊断上报桥，对应外部 WASM/JS 适配器的 `diagnostic.report` 宿主操作。

`queue` 定义当前播放队列和歌词 DTO，在线项只使用 `TrackSource::Online` 与完整 `MusicTrack`，本地项保留宿主管理的路径与歌词绑定。`lyric` 定义可选歌词匹配主体，只作为宿主查询与评分输入，不改变曲目身份。`Track::from_music` 对所有来源使用统一引用元组 key。`metadata` 负责队列元数据投影与身份验证，不读取或转换历史格式。旧网易云 DTO、旧 key、字符串封面和账号迁移均已移除；旧格式记录允许失效，不提供升级转换。

`settings` 定义适配器可声明的非敏感生成式设置，不包含密码、文件或目录控件。`connection` 定义可选连接方式：表单、二维码挑战、进度以及账号记录和不透明凭据的后端返回。旧 `account` 登录类型保持不变；适配器按需实现 `connection_methods`、`connection` 与 `configure`，未声明时宿主不改变原流程。

`SourceDescriptor` 与 `ResourceProviderDescriptor` 不含主机清单。封面、资源地址和账号头像只校验 HTTP(S) 与有效主机，允许任意主机、端口和 URL 凭证，不设 URL 长度上限；`checked_url` 不接收主机集合。当前契约版本为 3，兼容版本 2，crate 版本为 2.0.0。

共享契约没有平台 SDK、播放引擎、Tauri、账号存储或插件管理器依赖。当前契约版本为 `3`，宿主继续接受未使用封面引用的版本 `2` 适配器。详细接口与限制见 [音乐适配器文档](../../docs/music-adapters.md)。
