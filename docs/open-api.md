# 桌面开放 API

桌面开放服务供外部应用读取播放状态、队列、歌词与封面，并控制 Nons 的播放。接口按 OpenAPI 3.2.1 的结构组织：服务信息定义服务器与认证，标签划分操作，操作声明参数、请求体与响应，数据模型集中描述可复用对象。WebSocket 事件通道不在 OpenAPI 的 HTTP 操作范围内，单独描述。

服务默认关闭，在“设置 → 网络与服务”启用；默认端口为 `46321`，默认仅本机访问，开启“允许局域网访问”后局域网设备也可通过本机地址访问。服务不使用账号、令牌、配对或客户端身份验证。HTTP 查询与控制使用同一监听地址，WebSocket 用于事件订阅。服务只在桌面端提供，生命周期独立于主窗口的 WebView。

## 服务信息

| 项目           | 值                                |
| -------------- | --------------------------------- |
| title          | Nons Desktop Open API             |
| version        | `1`                               |
| 服务器         | `http://127.0.0.1:{port}`         |
| WebSocket      | `ws://127.0.0.1:{port}/v1/events` |
| 认证           | 无                                |
| 默认端口       | `46321`                           |
| 协议版本       | `1`，见 `GET /v1/health`          |
| 默认监听范围   | 仅本机                            |
| 局域网监听范围 | 启用后监听 IPv4 网卡              |

服务器地址使用 `port` 变量，取值范围为 `1–65535`，默认值为 `46321`。请求的 `Host` 必须对应实际监听地址；缺少有效 `Host` 时返回 `400 invalid_request`，地址不受信时返回 `404 not_found`。

## 通用约定

- 所有 JSON 字段使用 camelCase，文本使用 UTF-8。
- 时间与时长均为整数毫秒；音量与随机、循环等状态字段由各操作的数据模型定义。
- `trackId` 是 64 位十六进制不透明标识，从播放或队列响应中取得。客户端不得解析其内容，也不得提交本地路径、音频 URL 或上游请求头。
- 错误响应统一为 `{"code":"...","message":"..."}`。`code` 稳定，`message` 面向人且可能变化；客户端按 HTTP 状态码与 `code` 处理，不依赖文案。
- 服务无认证。HTTP 允许任意来源的跨源请求，允许 `GET`、`POST`、`OPTIONS`，并暴露 `ETag`、`X-Nons-Profile-Version`、`X-Nons-Effective-Offset-Ms`、`X-Nons-Lyric-Source`。
- 协议版本由路径 `/v1` 与 `GET /v1/health` 的 `protocolVersion` 共同表达；服务能力由 `capabilities` 声明。
- HTTP 控制请求按送达顺序进入播放核心；播放结果、音源解析与缓冲进度以状态快照和事件为准。

## 标签与操作

| 标签     | 操作                             |
| -------- | -------------------------------- |
| System   | `getHealth`、`getDocs`           |
| Playback | `getPlayer`、`sendPlayerCommand` |
| Queue    | `getQueue`                       |
| Assets   | `getLyrics`、`getCover`          |
| Events   | `subscribeEvents`                |

| 方法 | 路径                  | operationId         | summary                  |
| ---- | --------------------- | ------------------- | ------------------------ |
| GET  | `/v1/health`          | `getHealth`         | 读取应用版本、协议与能力 |
| GET  | `/v1/player`          | `getPlayer`         | 读取当前播放快照         |
| GET  | `/v1/queue`           | `getQueue`          | 读取播放队列与随机顺序   |
| POST | `/v1/player/commands` | `sendPlayerCommand` | 发送播放控制命令         |
| GET  | `/v1/lyrics`          | `getLyrics`         | 读取完整 TTML 歌词       |
| GET  | `/v1/cover`           | `getCover`          | 读取封面图片             |
| GET  | `/v1/events`          | `subscribeEvents`   | 建立 WebSocket 事件连接  |
| GET  | `/v1/docs`            | `getDocs`           | 读取本协议文档           |

除各操作列出的状态外，所有 HTTP 操作都可能因 Host 校验、HTTP 并发限制或处理超时返回 `400 invalid_request`、`404 not_found`、`429 busy` 或 `504 timeout`。所有错误响应正文均为 `Error`。

## 接口

### getHealth

`GET /v1/health`

读取应用版本、协议版本与服务能力。该接口不读取播放状态，可用于启动探测与能力协商。

- tags：`System`
- 参数：无
- 请求体：无
- 200：`Health`

```json
{
  "version": "1.12.5",
  "protocolVersion": 1,
  "capabilities": [
    "player.read",
    "player.control",
    "queue.read",
    "lyrics.ttml",
    "cover.read",
    "events",
    "docs"
  ]
}
```

### getPlayer

`GET /v1/player`

读取当前播放快照，包括播放状态、当前曲目、进度、音量、随机与循环模式、播放代次和队列版本。

- tags：`Playback`
- 参数：无
- 请求体：无
- 200：`Player`
- 503：`unavailable`，播放状态暂时不可用

```json
{
  "sequence": 42,
  "queueRevision": 7,
  "revision": 3,
  "status": "playing",
  "index": 0,
  "queueLength": 12,
  "current": {
    "trackId": "8f14e45fceea167a5a36dedd4bea2543f4b0d8f37d5a6a5a4f8f0f0e3f8b7c11",
    "title": "Example",
    "artists": ["Artist"],
    "album": "Album",
    "durationMs": 213000,
    "source": "netease",
    "reference": {
      "source": "netease",
      "kind": "track",
      "id": "123456"
    },
    "coverUrl": "/v1/cover?trackId=8f14e45fceea167a5a36dedd4bea2543f4b0d8f37d5a6a5a4f8f0f0e3f8b7c11"
  },
  "positionMs": 61500,
  "durationMs": 213000,
  "volume": 0.8,
  "shuffle": false,
  "repeatMode": "off",
  "actualQuality": "320k",
  "playbackMode": "stream",
  "error": null
}
```

### getQueue

`GET /v1/queue`

读取只读播放队列与随机播放顺序。队列内容不通过开放 API 修改。

- tags：`Queue`
- 参数：无
- 请求体：无
- 200：`Queue`
- 503：`unavailable`，播放状态暂时不可用

队列的 `queueRevision` 与 `Player.queueRevision` 指向同一版本；随机与循环、队列跳转命令必须携带最近一次读取到的版本。

### sendPlayerCommand

`POST /v1/player/commands`

向播放核心发送一条控制命令。请求正文按 `action` 区分，成功返回 `202`。

- tags：`Playback`
- `Content-Type`：`application/json`
- 请求体：必填，`PlayerCommand`
- 202：`Accepted`
- 400：`invalid_request`
- 404：`not_found`
- 409：`stale_queue`
- 429：`busy`
- 503：`unavailable`
- 504：`timeout`

| 字段            | 类型        | 适用 action                 | 说明                                                   |
| --------------- | ----------- | --------------------------- | ------------------------------------------------------ |
| `action`        | string      | 全部                        | 命令类型                                               |
| `positionMs`    | integer ≥ 0 | `seek`                      | 目标播放位置，整数毫秒                                 |
| `volume`        | number      | `volume`                    | 0–1 的有限数值                                         |
| `queueRevision` | integer ≥ 0 | `shuffle`、`repeat`、`jump` | 客户端已知的队列版本；版本过期时返回 `409 stale_queue` |
| `shuffle`       | boolean     | `shuffle`                   | 将随机模式设为指定值                                   |
| `repeatMode`    | string      | `repeat`                    | `off`、`all` 或 `one`                                  |
| `trackId`       | string      | `jump`                      | 队列中的目标曲目，64 位十六进制                        |

| action                                                  | 请求正文示例                                               |
| ------------------------------------------------------- | ---------------------------------------------------------- |
| `resume`、`pause`、`toggle`、`stop`、`next`、`previous` | `{"action":"pause"}`                                       |
| `seek`                                                  | `{"action":"seek","positionMs":90000}`                     |
| `volume`                                                | `{"action":"volume","volume":0.6}`                         |
| `shuffle`                                               | `{"action":"shuffle","queueRevision":7,"shuffle":true}`    |
| `repeat`                                                | `{"action":"repeat","queueRevision":7,"repeatMode":"all"}` |
| `jump`                                                  | `{"action":"jump","queueRevision":7,"trackId":"…"}`        |

随机与循环沿用播放器的互斥规则：启用随机会关闭循环，启用循环会关闭随机。`jump` 只接受当前队列中的曲目；`trackId` 无效返回 `400`，曲目不在队列中返回 `404`。

命令由播放 Actor 串行处理。成功返回 `202 {"accepted":true}` 表示播放核心已处理命令，音源解析、缓冲与实际播放结果继续以状态查询和事件为准。网络中断后不要自动重发 `next`、`previous` 或 `toggle`，应先读取最新状态。

### getLyrics

`GET /v1/lyrics?trackId={trackId}`

读取当前队列中指定曲目的完整 TTML 歌词。

- tags：`Assets`
- 参数：`trackId`（query，必填，64 位十六进制）
- 请求头：`If-None-Match`（可选，已有歌词正文的 `ETag`）
- 200：`application/ttml+xml; charset=utf-8`，正文为 TTML 文档
- 304：正文未变化，无响应体
- 400：`invalid_request`
- 404：`not_found`
- 409：`stale_track`
- 429：`busy`
- 503：`unavailable`
- 504：`timeout`

| 响应头                       | 类型    | 说明                                   |
| ---------------------------- | ------- | -------------------------------------- |
| `ETag`                       | string  | 歌词正文的缓存校验值，不随偏移设置改变 |
| `X-Nons-Effective-Offset-Ms` | integer | 全局偏移与单曲偏移之和，可为负值       |
| `X-Nons-Lyric-Source`        | string  | 实际使用的歌词来源                     |
| `X-Nons-Profile-Version`     | string  | TTML 生成配置版本                      |
| `Cache-Control`              | string  | `private, no-cache`                    |

客户端可以携带 `If-None-Match` 复用已有正文；收到 `304` 时仍读取最新的偏移响应头。歌词更新事件只通知失效，客户端按需重新请求完整文档。

#### TTML 约定

歌词正文采用 AMLL 兼容的 TTML 约定。一份文档承载原文、逐行或逐词时间、已有翻译和音译；翻译使用 `ttm:role="x-translation"`，音译使用 `ttm:role="x-roman"`，缺少对应内容时不生成辅助文本。

QRC、YRC、LRC 由 Nons 解析并合并独立译注，再输出 TTML。普通 LRC 保持逐行精度。原生 TTML 在无需转换时保留正文；本地 CUE 歌词按分轨范围转换为当前曲目的时间轴。

歌词正文不叠加全局或单曲偏移：显示时使用“音频位置减去有效偏移”，点击定位使用“行时间加上有效偏移”，最终跳转位置不小于零。

### getCover

`GET /v1/cover?trackId={trackId}`

读取当前队列中指定曲目的封面原图。封面沿用既有封面缓存与来源设置。

- tags：`Assets`
- 参数：`trackId`（query，必填，64 位十六进制）
- 请求体：无
- 200：`image/jpeg`、`image/png`、`image/gif`、`image/webp`、`image/bmp` 或其他 `image/*`
- 400：`invalid_request`
- 404：`not_found`
- 429：`busy`
- 503：`unavailable`
- 504：`timeout`

响应带 `Cache-Control: private, max-age=3600` 与 `X-Content-Type-Options: nosniff`。曲目没有封面或封面不可用时返回 `404`；封面超过 16 MiB 时返回 `503`。

### subscribeEvents

`GET /v1/events`

建立 WebSocket 连接以订阅播放、队列、进度与歌词失效事件。该路径只接受 WebSocket 升级请求；控制仍使用 HTTP。

- tags：`Events`
- 参数：无
- 请求体：无
- 101：`Switching Protocols`
- 503：`too_many_connections`

WebSocket 地址为 `ws://127.0.0.1:{port}/v1/events`。连接数达到上限时，升级前返回 `503`。事件消息见“事件通道”。

### getDocs

`GET /v1/docs`

返回本协议文档。

- tags：`System`
- 参数：无
- 请求体：无
- 200：`text/plain; charset=utf-8`

## 数据模型

### Health

| 字段              | 类型     | 可空 | 说明                     |
| ----------------- | -------- | ---- | ------------------------ |
| `version`         | string   | 否   | 应用版本                 |
| `protocolVersion` | integer  | 否   | 开放协议版本，当前为 `1` |
| `capabilities`    | string[] | 否   | 能力列表；元素见下方枚举 |

`capabilities` 的元素为 `player.read`、`player.control`、`queue.read`、`lyrics.ttml`、`cover.read`、`events`、`docs`。

### Player

| 字段            | 类型             | 可空 | 说明                                      |
| --------------- | ---------------- | ---- | ----------------------------------------- |
| `sequence`      | integer          | 否   | 发布批次序号                              |
| `queueRevision` | integer          | 否   | 队列版本                                  |
| `revision`      | integer          | 否   | 播放代次                                  |
| `status`        | `PlaybackStatus` | 否   | 播放状态                                  |
| `index`         | integer          | 是   | 当前曲目在队列中的零基索引                |
| `queueLength`   | integer          | 否   | 队列长度                                  |
| `current`       | `TrackSummary`   | 是   | 当前曲目；无当前曲目时为 `null`           |
| `positionMs`    | integer          | 否   | 当前播放位置，整数毫秒                    |
| `durationMs`    | integer          | 否   | 当前曲目总时长，整数毫秒                  |
| `volume`        | number           | 否   | 音量，0–1                                 |
| `shuffle`       | boolean          | 否   | 是否启用随机                              |
| `repeatMode`    | `RepeatMode`     | 否   | 循环模式                                  |
| `actualQuality` | string           | 是   | 实际播放质量                              |
| `playbackMode`  | `PlaybackMode`   | 是   | 本地或流式播放                            |
| `error`         | string           | 是   | 播放错误标记；有错误时为 `playback_error` |

### Queue

| 字段            | 类型             | 可空 | 说明                                               |
| --------------- | ---------------- | ---- | -------------------------------------------------- |
| `sequence`      | integer          | 否   | 发布批次序号                                       |
| `queueRevision` | integer          | 否   | 队列版本                                           |
| `items`         | `TrackSummary[]` | 否   | 队列曲目                                           |
| `shuffleOrder`  | integer[]        | 否   | 随机模式开启时为队列索引的播放顺序；关闭时为空数组 |

### TrackSummary

| 字段         | 类型             | 可空 | 说明                              |
| ------------ | ---------------- | ---- | --------------------------------- |
| `trackId`    | string           | 否   | 64 位十六进制不透明标识           |
| `title`      | string           | 否   | 曲目标题                          |
| `artists`    | string[]         | 否   | 艺术家名称                        |
| `album`      | string           | 否   | 专辑名称                          |
| `durationMs` | integer          | 否   | 曲目时长，整数毫秒                |
| `source`     | string           | 否   | 实际音乐来源标识                  |
| `reference`  | `TrackReference` | 否   | 来源实体引用                      |
| `coverUrl`   | string           | 是   | 相对封面地址；没有封面时为 `null` |

### TrackReference

| 字段     | 类型   | 可空 | 说明                                     |
| -------- | ------ | ---- | ---------------------------------------- |
| `source` | string | 否   | 来源标识                                 |
| `kind`   | string | 否   | `track`、`playlist`、`album` 或 `artist` |
| `id`     | string | 是   | 来源实体标识；本地曲目为 `null`          |

### PlayerCommand

`PlayerCommand` 是以 `action` 为判别字段的联合类型，字段见 `sendPlayerCommand`。`action` 为 `resume`、`pause`、`toggle`、`stop`、`next`、`previous`、`seek`、`volume`、`shuffle`、`repeat` 或 `jump`。

### Accepted

| 字段       | 类型    | 可空 | 说明                          |
| ---------- | ------- | ---- | ----------------------------- |
| `accepted` | boolean | 否   | 播放核心已处理命令时为 `true` |

### State

| 字段            | 类型             | 可空 | 说明                                      |
| --------------- | ---------------- | ---- | ----------------------------------------- |
| `sequence`      | integer          | 否   | 发布批次序号                              |
| `queueRevision` | integer          | 否   | 队列版本                                  |
| `revision`      | integer          | 否   | 播放代次                                  |
| `status`        | `PlaybackStatus` | 否   | 播放状态                                  |
| `index`         | integer          | 是   | 当前曲目在队列中的零基索引                |
| `volume`        | number           | 否   | 音量，0–1                                 |
| `shuffle`       | boolean          | 否   | 是否启用随机                              |
| `repeatMode`    | `RepeatMode`     | 否   | 循环模式                                  |
| `actualQuality` | string           | 是   | 实际播放质量                              |
| `playbackMode`  | `PlaybackMode`   | 是   | 本地或流式播放                            |
| `error`         | string           | 是   | 播放错误标记；有错误时为 `playback_error` |

### Progress

| 字段         | 类型             | 可空 | 说明               |
| ------------ | ---------------- | ---- | ------------------ |
| `sequence`   | integer          | 否   | 发布批次序号       |
| `revision`   | integer          | 否   | 播放代次           |
| `positionMs` | integer          | 否   | 播放位置，整数毫秒 |
| `durationMs` | integer          | 否   | 曲目时长，整数毫秒 |
| `status`     | `PlaybackStatus` | 否   | 播放状态           |

### Error

| 字段      | 类型   | 可空 | 说明                             |
| --------- | ------ | ---- | -------------------------------- |
| `code`    | string | 否   | 稳定的机器可读错误码             |
| `message` | string | 否   | 面向人的错误说明，可能随版本调整 |

### PlaybackStatus

`stopped`、`loading`、`playing`、`paused`、`buffering`、`error`。

### RepeatMode

`off`、`all`、`one`。

### PlaybackMode

`local`、`stream`。

## 序号与版本

`sequence`、`revision` 与 `queueRevision` 分别表达发布批次、播放代次和队列版本。

- 同一发布批次可以包含多个事件，进度也可以合并；序号缺口不能直接判断为失步。
- 事件中的 `sequence` 小于或等于连接快照序号时，属于建立快照前的事件，应忽略。
- 播放代次变化表示切歌或重新开始；旧代次的进度不能覆盖当前曲目。
- 队列版本变化表示队列内容或顺序发生变化；过期版本的控制请求返回 `409 stale_queue`。

连接断开或收到明确的失步通知后重新连接并同步快照，不要假设事件可以跨连接补齐。

## 事件通道

WebSocket 地址为 `ws://127.0.0.1:{port}/v1/events`。连接成功后依次接收初始事件：

1. `ready`
2. `player.queue`
3. `player.state`
4. `player.progress`

消息统一包含 `type` 字段，其余字段平铺在消息对象中。

| type                 | 载荷                        | 说明                                                  |
| -------------------- | --------------------------- | ----------------------------------------------------- |
| `ready`              | `{"serverTime": integer}`   | 连接已建立，`serverTime` 为服务端毫秒时间             |
| `player.queue`       | `Queue`                     | 队列快照或队列变化                                    |
| `player.state`       | `State`                     | 播放状态变化；`index` 指向同一 `queueRevision` 的队列 |
| `player.progress`    | `Progress`                  | 播放进度；同一批次内可以合并                          |
| `lyrics.invalidated` | `{"trackId": string\|null}` | 歌词失效；`trackId` 为 `null` 时重新读取当前曲目      |
| `events.lagged`      | `{"resync": true}`          | 客户端处理过慢，连接随后关闭，需要重新连接并同步快照  |

事件中的 `player.queue` 包含 `items` 与 `shuffleOrder`。切歌后以新的 `trackId` 读取歌词；不要根据歌曲名称判断是否为同一曲目。

服务端每 30 秒发送 Ping；连续两个周期未收到 Pong 后以 `1001` 关闭连接。慢客户端收到 `events.lagged` 后连接以 `1013` 关闭；快照不可用时以 `1011` 关闭。WebSocket 只订阅事件，客户端发送的消息不用于控制。

```javascript
const socket = new WebSocket('ws://127.0.0.1:46321/v1/events')
socket.onmessage = ({ data }) => {
  const event = JSON.parse(data)
  console.log(event.type, event)
}
```

## 错误码

除 `200`、`202`、`304`、`101` 外，HTTP 错误响应正文均为 `Error`。

| HTTP | code                   | 含义                               |
| ---- | ---------------------- | ---------------------------------- |
| 400  | `invalid_request`      | 参数、请求正文或命令无法执行       |
| 404  | `not_found`            | 曲目、歌词、封面或 Host 不可用     |
| 409  | `stale_queue`          | 队列版本已变化，需要重新读取队列   |
| 409  | `stale_track`          | 歌词生成期间当前曲目已变化         |
| 429  | `busy`                 | 播放器、歌词转换或封面请求暂时繁忙 |
| 500  | `internal`             | 服务内部错误                       |
| 503  | `unavailable`          | 播放状态、歌词或封面暂时不可用     |
| 503  | `too_many_connections` | 事件连接数达到上限                 |
| 504  | `timeout`              | 请求处理超时                       |

## 运行限制

| 项目           | 限制   | 超出时行为                 |
| -------------- | ------ | -------------------------- |
| HTTP 并发      | 32     | `429 busy`                 |
| 单请求处理     | 30 秒  | `504 timeout`              |
| 事件连接       | 16     | `503 too_many_connections` |
| 歌词转换并发   | 2      | 等待 5 秒后 `429 busy`     |
| 歌词生成总时长 | 30 秒  | `503 unavailable`          |
| 封面获取并发   | 8      | 等待 3 秒后 `429 busy`     |
| 封面大小       | 16 MiB | `503 unavailable`          |

## 客户端示例

```javascript
const base = 'http://127.0.0.1:46321'
const player = await fetch(`${base}/v1/player`).then((response) => response.json())
console.log(player.current, player.positionMs, player.status)

await fetch(`${base}/v1/player/commands`, {
  method: 'POST',
  headers: { 'Content-Type': 'application/json' },
  body: JSON.stringify({ action: 'pause' })
})
```

```javascript
if (player.current) {
  const response = await fetch(
    `${base}/v1/lyrics?trackId=${encodeURIComponent(player.current.trackId)}`
  )
  if (response.ok) {
    const offsetMs = Number(response.headers.get('X-Nons-Effective-Offset-Ms'))
    const ttml = await response.text()
    console.log({ offsetMs, ttml })
  }
}
```
