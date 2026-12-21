# 移动端触屏体验适配计划

> 状态：**已实施（Phase 0–6 及 YouTube 式跟手抽屉动画）**。实施结果与决策记录见 [ADR 0010](adr/0010-mobile-navigation.md)。
> 说明文档：参见 [移动端设置抽屉接力与实现文档](mobile-drawer-handoff.md)。
> 范围：Android WebView（`app/src-tauri/gen/android` + React 前端），不含 iOS。
> 编写依据：对 `app/src`、`app/src-tauri/android`、`app/src-tauri/gen/android` 的代码走查（证据见第 1 节），以及 `motion@14.9.0` / `@base-ui/react` / `tauri@2.12` 的实装 API 核对。

---

## 0.5 实施结果：主标签分页改用原生 Scroll Snap（与本计划第 4.5 节的偏差）

本计划原定用 **JS 手势 + `transform` 轨道**（`mobile-pager.tsx` + `useSwipeGesture`）。实际实施中这条路被否决，改为**原生 CSS scroll-snap**，原因来自真机反馈：

| 用户反馈                                                             | 根因                                                             | 结论                                  |
| -------------------------------------------------------------------- | ---------------------------------------------------------------- | ------------------------------------- |
| "滑动的太长了，不方便，我要求滑动一小段就快速反应"                   | JS 手势必须等抬手才判定阈值，拖动过程完全不跟手                  | 交给合成器：滑动一小段即可原生吸附    |
| "滑动的时候动画很生硬没有过渡"                                       | `transform` 每帧由 JS 写入，掉帧时位移跳变；且切页时整页重新挂载 | 浏览器合成器自带 fling 物理与吸附动画 |
| "用起来不是很丝滑，你是怎么实现左右划识别的，有没有更原生更好的方案" | JS 识别器与 WebView 的原生滚动争抢同一手势                       | 不做识别器，直接用原生滚动            |

**最终方案（方案 A）**：

```
app/src/features/mobile/tab-pager.tsx      # 原生 scroll-snap 分页器
app/src/features/mobile/tab-root-slot.tsx  # 单个标签根的内容（与旧渲染链解耦）
app/src/styles/tab-pager.css              # scroll-snap / touch-action 覆盖
app/src/features/workspace/music-navigation.tsx
                                          # ScopedMusicPage：把 page 冻结到标签根
```

要点：

1. **合成器负责手势**。`.tab-pager` 用 `scroll-snap-type: x mandatory` + `overflow-x: auto` + `overscroll-behavior-x: contain`，滑动手势、fling 惯性、越界回弹、吸附全部是浏览器原生行为，JS 不再逐帧写 `transform`。
2. **保活相邻页**。当前页与左右各一页保持挂载（`windowFor(index, count)`），其余槽位渲染空占位（`flex: 0 0 100%`）以保持吸附几何。切换标签不再重新挂载页面。
3. **`ScopedMusicPage` 解决"串台"**。三个标签根都读全局 `useMusicNavigation().page`，并排挂载会读到同一个 `page` 而串台。该组件把 `page.view` 冻结到本标签根、`collection` 置空，`navigate/back/forward` 仍是全局的。
4. **查询参数按标签记忆**。`query` 承载标签内状态（发现的"每日推荐/方块"子标签、本地库的搜索词）。全局历史只有一条 query，因此分页器用 `tabQueries` 按标签记住它，滑走再滑回来会恢复。
5. **`touch-action` 必须覆盖**。`android.css` 给 `#music-content` 及其后代设了 `touch-action: pan-y`，会**直接禁止横向分页**。`tab-pager.css`（在 `globals.css` 中 import 于 `android.css` 之后）以更高特异性把分页器及其后代改回 `pan-x pan-y`。
6. **右滑唤出设置栏改用触摸事件**。Android WebView 把 `scrollLeft` 钳制在 `[0, max]`，越界时**不会**出现负值，所以"右滑越界"无法从 scroll 事件判断。改为在分页器上监听 `touchstart/touchmove/touchend`：仅当处于最左页（`scrollLeft <= 1`）且右移超过 32px、横向位移显著大于纵向时，才请求打开设置抽屉。
7. **底部标签栏移除"搜索"**。搜索改由顶栏右上角按钮独占（`android-titlebar.tsx`），底栏只保留 音乐库 / 发现 / 本地。

**删除的实现**：`app/src/features/mobile/use-mobile-tab-swipe.ts` 与配套的 16 个 JS 手势测试。

**未在真机验证的部分**：以上行为均通过单测（`app/tests/mobile-tab-pager.test.mjs`、`app/tests/mobile-scoped-page.test.mjs`）覆盖逻辑，但 **Android WebView 上的实际手感、`touch-action` 生效情况与 fling 惯性需要真机回归**。

---

## 0.6 实施结果：YouTube 式抽屉跟手动画与背景缩放后退

为了响应用户"拖出设置栏的时候要做成像youtube那样的抽屉动画"的需求，在 `v1.0.0` 中全面实现了跟手抽屉与背景缩放后退动画：

1. **共享 Progress 统一驱动**：底层基于 `settings-drawer.ts` 将 `0..1` 的浮点数进度发布至 `:root` 的 `--nons-drawer-progress` CSS 自定义属性以及 `[data-drawer-active]` / `[data-drawer-dragging]` 属性，单帧拖拽仅更新一个 style 变量，无 React 渲染开销。
2. **背景缩放与右移后退（YouTube Indent 效果）**：新增 `app/src/styles/drawer.css`，在 Android 平台下抽屉拉出时，`.app-shell` 实时缩放至 `scale(0.94)`、右移 `24px`，并获得圆角与柔和阴影，拖拽中通过 `data-drawer-dragging='true'` 禁用过渡实现 1:1 跟手，松手后通过 260ms 缓动平滑吸附。
3. **消除样式冲突**：完全移除 `use-settings-sheet-swipe.ts` 中直接写入 inline style `transform` 和 `transition` 的逻辑，抽屉面板位置统一由 `styles/settings.css` 中的 `translate3d(calc((var(--nons-drawer-progress, 0) - 1) * 100%), 0, 0)` 驱动。
4. **分页器与抽屉双向手势闭环**：
   - 最左侧页（`scrollLeft <= 1`）向右滑动超过 32px 即开始实时跟手，松手根据进度（>=0.5）或滑动速度（>=0.25px/ms）吸附至全开（1）或退回（0 并 dismiss）。
   - 抽屉面板内向左滑动触发逆向进度计算，跟手收回，并在松手时依据阈值吸附完成退出。
   - 齿轮按钮点击、X 关闭按钮、Android 返回键等程序化开关路径均触发平滑动画过渡。
5. **测试覆盖**：新增 `mobile-drawer-style.test.mjs`，更新 `mobile-settings-sheet-swipe.test.mjs`、`mobile-settings-sheet-portal.test.mjs`、`mobile-tab-pager.test.mjs`、`mobile-settings-sheet-effect.test.mjs`，全套 103 条移动端测试与 725 条应用全量单测全绿。

---

## 0. 结论先行

移动端现在的问题不是"少了几个手势"，而是三层缺失叠加：

1. **没有页面级手势层**：`app/src` 内零 `drag=` / `onDragEnd` / 手势 helper，左右滑动在 WebView 里什么都做不了；播放器只能点按钮关闭，封面与歌词只能靠点击切换。
2. **导航模型是桌面的**：单条历史栈 + 底部标签只是"跳转按钮"，没有"标签分页"概念；返回在根页面被 `clamp` 到 0，**按返回键不会退出应用**。
3. **触屏基本功缺失**：列表单击等于"双击"语义（一次点击替换整个队列）、长按菜单松手还会触发播放、设置入口只在音乐库一页存在（`AndroidTitlebar` 是个**空 header**）、大量 32–36px 命中区、hover-only 控件、全局 `contextmenu.preventDefault()` 把输入框的原生粘贴也一起掐掉。

因此计划拆成 **6 个阶段**：先修 P0 阻断项与触控基线（Phase 0），再建手势原语（Phase 1），然后依次落地「主标签分页 → 播放器手势 → 顶栏与设置抽屉 → 触控细节」（Phase 2–5），最后做验证与真机回归（Phase 6）。每阶段可独立合并、独立回滚。

预估总工作量 **12–13 人日**（不含真机排期），其中 Phase 0/1 约 2.5 人日，能在一天内显著改善"能不能用"的观感。

---

## 1. 现状与证据

### 1.1 P0：阻断基本触控使用

| #    | 现象（手指上会发生什么）                                                                                        | 证据                                                                                                                                                                                                                                                    | 影响                      |
| ---- | --------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------- |
| P0-1 | 在最外层页面按系统返回键**没有任何反应**，退不出应用                                                            | `app/src/features/workspace/music-navigation.tsx:135-139`（`move()` 把 index `clamp` 在 `[0, len-1]`）；`app/src/features/workspace/use-android-back.ts:23-25`（`nowPlaying ? closePlayer() : back()`，没有"根页面"分支）                               | 用户感知为"卡死/退不出去" |
| P0-2 | 歌曲列表里**单击一行 = 执行"双击播放"语义**；默认设置下走 `append_queue({play:true})`，**当前队列被这一首替换** | `app/src/components/music/track-list.tsx:652-661`（`if (mobile) doubleClickPlay(playIndex)`）；`app/src/features/playback/track/track-double-click.ts:8-16`                                                                                             | 最常用的操作会丢失队列    |
| P0-3 | 长按行弹出歌曲菜单，**松手后菜单还开着，同时触发 P0-2**                                                         | `@base-ui/react/context-menu/trigger/ContextMenuTrigger.js:117-137` 的 `handleTouchStart`（500ms 定时器，只 `stopPropagation()`，不取消后续 `click`）；`handleLongPress` 直接 `setOpen(true)` 且**不派发 `contextmenu`**；配合 `track-list.tsx:652-661` | 菜单与播放同时发生        |
| P0-4 | **设置栏只能在"音乐库"页唤出**；发现/本地/搜索/工具页没有任何入口                                               | `app/src/features/workspace/android-titlebar.tsx:3-7`（`primaryPage` 时只渲染空 `<header aria-hidden>`）；`SettingsDialog` 仅在 `titlebar.tsx`（Android 不渲染）、`mobile-music-library.tsx:434` 出现                                                   | 用户说的"无法唤出设置栏"  |
| P0-5 | 播放队列页**无法移除单曲**：队列页没有 `onAppend` 列，也没有行尾"更多"按钮，只能长按菜单——而长按又被 P0-3 污染  | `app/src/features/queue/queue-page.tsx:62-64`（只传 `onRemove`）；`track-list.tsx:799-812`（`onAppend` 才出现行尾按钮）                                                                                                                                 | 队列管理在手机上不可用    |
| P0-6 | 批量选择用原生 `<input type="checkbox">`，约 13×13px，无扩大命中区                                              | `track-list.tsx:675-693`                                                                                                                                                                                                                                | 聚合歌单批量操作点不中    |

### 1.2 P1：明显不符合触屏直觉

| 现象                                                                          | 证据                                                                                                                                                                                                                        | 目标                                         |
| ----------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------- |
| 封面"播放"遮罩只在 `:hover`/`:focus-within` 出现                              | `app/src/styles/track-list.css:100-120`（`.track-cover-play` + `.track-row:hover`）；`app/src/styles/queue.css:129,137` 同理。`library.css:618-622` 与 `library.css:648-653` 已有 `@media (hover: none)` 的正确写法，可照抄 | 触屏常显或改为整行点击                       |
| 播放条播放键/队列键 36×36，菜单项 `min-height:36px`，排序表头 36px            | `app/src/styles/playback.css:1076-1111`；`app/src/styles/track-list.css:175-185,288-298,317-322`；`app/src/components/ui/button.tsx` 的 `icon-sm=32px` 在移动端被大量使用                                                   | ≥44×44（Material 建议 48）                   |
| 全仓库没有 `-webkit-tap-highlight-color`，行内也没有 `user-select:none`       | 仅 `track-list.css:359` 有 `touch-action:none`（桌面列宽手柄）                                                                                                                                                              | 消除点击灰块与长按选字抢手势                 |
| 全局 `contextmenu.preventDefault()` 会连同输入框的原生选择/粘贴工具条一起屏蔽 | `app/src/main.tsx` 的 `window.addEventListener('contextmenu', ...)`                                                                                                                                                         | 仅在非文本输入区拦截                         |
| 弹窗 `fixed top-1/2`，键盘弹起时下半部分被输入法盖住                          | `app/src/components/ui/dialog.tsx:51`；`index.html:6` 视口缺 `interactive-widget=resizes-content`；`AndroidWindowLayout.kt:22-24` 在 SDK≥30 用 `SOFT_INPUT_ADJUST_NOTHING`                                                  | 键盘弹出时上移/压缩                          |
| "双击播放行为/范围"在 Android 仍展示，但它正是 P0-2 的开关                    | `app/src/features/settings/pages/playback.tsx:207-240`；`app/src/features/settings/shell/settings-search-index.ts:69-70`（`desktopOnly` 未含这两项）                                                                        | 移动端改文案或改为"单击播放行为"，或直接隐藏 |
| 歌词页整块 `onClickCapture` 强制回封面，且歌词行点击跳转被禁用                | `app/src/features/playback/mobile/mobile-fullscreen-player.tsx:99-103`；`app/src/features/lyrics/lyric-renderer.tsx:145-152`（`if (!isTauri()                                                                               |                                              | isAndroid()) return`） | 改为滑动切页 + 点击行 seek |
| 收藏失败原因/音质等只写进 `title`                                             | `track-list.tsx:720,753,806`；`song-actions.tsx:260`                                                                                                                                                                        | 改可见文本或 `aria-live`                     |
| 移动端艺人名被降级为 `<span>`，艺人页不可达                                   | `app/src/components/music/music-links.tsx:146-148`（`{mobile ? <span>{name}</span> : <button …>}`）                                                                                                                         | 保留导航 + 48px 行内命中区                   |

### 1.3 P2：打磨项

- 主滚动区/横向 tab 条缺 `overscroll-behavior: contain`，易出现滚动链与回弹 glow（仅 `library.css:806` 有）。
- 全局吞 `Tab` 键（`main.tsx`）使外接键盘/无障碍无法在对话框内切换焦点。
- 底部导航 `.mobile-navigation` 是 `position:absolute; bottom:0` 且 `overflow-x:auto`（`android.css:80-98`），插件 tab 多时会横向滚动——与新增的"滑动切页"存在**同轴冲突**，必须在手势层显式排除。

### 1.4 已确认可复用的基础设施

- **统一返回通道已存在**：`use-android-back.ts` 把原生 `onBackButtonPress` 转成**可取消** DOM 事件 `nons-android-back`；`lyrics-view`/`settings-dialog`/列表搜索已在监听。新手势应复用，不要另建一套。
- **系统手势区已发布到 CSS**：`AndroidWindowLayout.kt:44,56-63` 使用 `BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE`，并把 `mandatorySystemGestures()` 写入 `--nons-safe-area-*`。左/右边缘约 24dp 属于系统，**JS 拿不到那一段的 pointermove**。
- **播放器已是有方向的 motion 组件**：`lyrics-view.tsx:562-588` 已有 `y: '100%'` 的进出场变体，可直接接 `drag="y"`。
- **测试设施齐备**：`app/tests/*.test.mjs` 用 `ts.transpileModule` + `runInNewContext` 做纯逻辑/JSX 树断言（见 `android-back.test.mjs`、`mobile-fullscreen-player.test.mjs`），`app/tests/browser/*` 是 Playwright。

---

## 2. 设计原则

1. **返回只认一个来源**：系统返回手势/返回键是唯一的"返回"。JS **不实现左边缘滑动返回**——那一段属于系统，重复接管会双触发，且与预测性返回冲突。
2. **手势只做页面级动作**，不做数据破坏性操作（不做滑动删除队列、不做滑动收藏）。
3. **每个手势必须有可见替代入口**（按钮/菜单），保证无障碍与外接键盘可用；手势是加速器，不是唯一路径。
4. **轴锁定优先于阈值**：位移 >10px 时先判定主轴（`|dx| > 1.2|dy|` 为横），判错则整段手势作废，绝不半途改轴。
5. **逐帧不进 React**：`pointermove` 只写 `element.style.transform`（ref），抬手后用 WAAPI 动画归位/切页；React 状态只在"开始/结束/索引变化"时更新。
6. **与系统手势区共存**：所有边缘相关判定以 `--nons-safe-area-left/right` 为起点，不用 `clientX < 20` 这种硬编码。
7. **尊重 `prefers-reduced-motion`**：`useReducedMotion()` 为真时，切页/关闭用 0ms 直接跳变（`App.tsx` 已有 `MotionConfig reducedMotion="user"`）。
8. **不牺牲桌面**：所有新代码用 `isAndroid()` 分支或独立组件，桌面渲染路径与 DOM 结构保持不变。

---

## 3. 目标交互规格（Gesture Map）

| 场景                                     | 手势                      | 行为                                                         | 触发阈值                              | 可见替代入口            |
| ---------------------------------------- | ------------------------- | ------------------------------------------------------------ | ------------------------------------- | ----------------------- |
| 主标签页（音乐库/发现/搜索/本地）        | 左右滑                    | 切到**相邻可用**标签，**不循环**；越界时位移阻尼 0.35 并回弹 | `                                     | dx                      | ≥ 64px` 或（` | vx       | ≥ 0.3px/ms`且` | dx  | ≥ 24px`）；且 ` | dx  | > 1.2 | dy  | `   | 底部导航按钮 |
| 主标签页                                 | 点击底部导航              | 切换标签，保留该标签自己的页面栈与滚动位置                   | —                                     | —                       |
| 底部导航条 / 音乐库分类条                | 横向滑动                  | **只滚动自身**，不切页                                       | —                                     | —                       |
| 全屏播放器                               | 下滑                      | 关闭播放器，跟手位移 + 背景淡出                              | `offset.y ≥ 120px` 或 `vy ≥ 0.5px/ms` | 左上角 ⌄ 按钮、系统返回 |
| 全屏播放器                               | 左右滑（封面/歌词舞台区） | 封面 ⇄ 歌词 两页切换                                         | 同切页阈值                            | 点封面 / 点歌词回封面   |
| 全屏播放器                               | 点歌词行                  | seek 到该行                                                  | —                                     | 进度条                  |
| 设置抽屉                                 | 顶栏按钮                  | 从左侧滑出抽屉（`Sheet`），含账号、设置分类、工具、关于      | —                                     | —                       |
| 设置抽屉                                 | 系统返回 / 点遮罩 / 左滑  | 关闭抽屉                                                     | 左滑 `                                | dx                      | ≥ 35%` 宽     | 关闭按钮 |
| 任意子页（专辑/歌单/艺人/队列/设置详情） | 系统返回                  | 弹栈；栈空则回所属标签根；标签根再按则**退出**               | —                                     | 页面左上角 ‹ 按钮       |
| 歌曲列表行                               | 点击                      | **播放该行（用当前列表作为队列）**                           | —                                     | —                       |
| 歌曲列表行                               | 长按 500ms                | 打开歌曲菜单；**松手不再触发播放**                           | —                                     | 行尾"…"按钮（新增）     |
| 歌曲列表行                               | 点行尾"…"                 | 打开歌曲菜单                                                 | —                                     | —                       |

**明确不做**（写进本文以免反复讨论）：

- 不做 JS 左边缘滑动返回（交给系统）。
- 不做插件页与"工具"页的横向分页（插件页面自行管理滚动，无法保证 `touch-action` 一致）。
- 不做下拉刷新、不做滑动删除队列（误触成本高，且有替代入口）。
- 不做 iOS 适配、不做横屏专用布局（只保证不破版）。

---

## 4. 架构与新增模块

```
app/src/features/mobile/
├── mobile-tabs.ts              # 标签顺序/可用性/标题，供 nav bar、pager、app bar 共用
├── use-swipe-gesture.ts        # 指针手势原语：轴锁定 + 阈值 + 速度 + 边界阻尼
├── mobile-pager.tsx            # 四标签水平分页容器（含 keep-alive、懒挂载）
├── mobile-app-bar.tsx          # 主页面常驻顶栏（标题 + 搜索 + 设置）
└── mobile-settings-drawer.tsx  # 设置抽屉（复用 ui/sheet + SettingsHome）
```

> 触控基线 CSS **不新建文件**，统一追加到既有的 `app/src/styles/android.css`（该文件已是 `:root[data-platform='android']` 的唯一样式入口，见 `globals.css` 的 import 顺序）。`features/playback/mobile/mobile-fullscreen-player.css` 与 `mobile-fullscreen-player.tsx` 保持"组件 + 就近 CSS"的既有惯例。

### 4.1 `mobile-tabs.ts`

```ts
export type MobileTabId = 'library' | 'discover' | 'search' | 'local'
export interface MobileTab {
  id: MobileTabId
  label: string
  supported: boolean
}
// 与 music-nav-buttons.tsx 的 isSelected/supported 逻辑合并，避免两处漂移
export function useMobileTabs(): { tabs: MobileTab[]; active: MobileTabId }
export function mobileTabOf(view: MusicView): MobileTabId | undefined
```

> 现状 `app/src/features/workspace/music-nav-buttons.tsx:13-18,38-43` 已有一份 `mobilePages` 与 `supported` 判定；分页器必须复用同一份，否则"导航能点、滑动跳过"会不一致。

### 4.2 `use-swipe-gesture.ts`（手势原语）

不依赖 `motion` 的 `drag`（其实装行为见风险 R2：方向锁先判 y、监听为 passive 无法 `preventDefault`），改用 Pointer Events + `touch-action` + WAAPI：

```ts
export interface SwipeOptions {
  axis: 'x' | 'y'
  threshold: number // px
  velocity: number // px/ms
  resistance?: number // 越界阻尼，默认 0.35
  ignore?: string // 选择器：命中则整段手势放弃
  onStart?: () => void
  onMove?: (offset: number, el: HTMLElement) => void // 只写 style，不 setState
  onEnd?: (result: { offset: number; velocity: number; axis: 'x' | 'y' | null }) => void
}
export function useSwipeGesture<T extends HTMLElement>(options: SwipeOptions) {
  return { ref, cancel }
}
```

判定规则（写进单测）：

1. `pointerdown`：`pointerType === 'mouse'` 直接忽略；`event.target.closest(ignore)` 命中则忽略；记录 `t0/x0/y0`。
2. `pointermove`：累计 `dx/dy`；`|dx|+|dy| < 8px` 时不动；首次超过 8px 时锁定轴（`|dx| > 1.2|dy|` → x），锁错立即 `cancel()`。
3. 锁定后每帧只调用 `onMove`，由调用方写 `el.style.transform`。
4. `pointerup`：`v = offset / (now - t0)`；`|offset| ≥ threshold || (|v| ≥ velocity && |offset| ≥ threshold * 0.375)` → 触发；否则回弹。
5. `pointercancel`（WebView 把手势交给系统/父级滚动）→ 一律按"取消"回弹，**不触发动作**。

### 4.3 导航模型：按标签分栈

现状 `music-navigation.tsx` 是单栈（`entries/index`），底部标签只是 `navigate()`。分页需要"每个标签保留自己的栈"，否则滑到发现页后返回会回到上一个标签而不是发现页自身。

**目标数据结构**：

```ts
type TabHistory = { entries: Page[]; index: number; nextEntryKey: number }
type NavigationState = {
  activeTab: MobileTabId
  tabs: Record<MobileTabId, TabHistory>
}
```

**API 变更**（`useMusicNavigation()` 返回值，保持向后兼容）：

| 成员                          | 变化     | 说明                                                                                          |
| ----------------------------- | -------- | --------------------------------------------------------------------------------------------- |
| `page`                        | 不变     | = `tabs[activeTab].entries[index]`，桌面行为等价                                              |
| `navigate()`                  | 不变     | 写入**当前标签**的栈                                                                          |
| `back()`                      | 语义扩展 | 当前栈 >0 则弹栈；否则若当前标签 ≠ library 则回 library 根；否则返回 `false` 表示"已无处可退" |
| `canBack`                     | 修正     | 同上口径（根标签根页面为 `false`）                                                            |
| `activeTab` / `switchTab(id)` | 新增     | 切换标签**不写历史**，保留各标签栈                                                            |
| `pageFor(tabId)`              | 新增     | 供未激活的 pane 渲染自己的页面快照                                                            |

> 桌面端只有 `library` 一个标签参与，`switchTab` 不被调用，行为完全不变。用现有 `app/tests/music-navigation.test.mjs` 兜底。

### 4.4 页面渲染的作用域问题（必须处理）

`MusicWorkspace` 现在用**同一个** `page` 决定渲染哪个页面（`music-workspace.tsx:378-581`）。分页保活后，未激活 pane 若继续读全局 `page`，会被激活页的 `page` 覆盖。

方案：

1. 把 `music-workspace.tsx:365-582` 的视图分发抽成 `features/workspace/music-page-router.tsx` 的 `<MusicPageRouter page={Page} />`（**纯搬移，不改行为**，先单独提交 + 桌面回归）。
2. `MusicPager` 为每个 pane 包一层 `<TabNavigationScope tabId>`，让 pane 内的 `useMusicNavigation().page` 返回 `pageFor(tabId)`，`navigate()` 写入该 tab（虽然只有激活 pane 会交互，但保持语义正确）。

### 4.5 `MobilePager` 结构

```tsx
<div className="mobile-pager" data-active-tab={active}>
  <div className="mobile-pager-track" ref={trackRef}>
    {/* translateX(-index*100%) */}
    {tabs.map((tab) =>
      visited.has(tab.id) ? (
        <section className="mobile-pager-pane" data-tab={tab.id} aria-hidden={tab.id !== active}>
          <TabNavigationScope tabId={tab.id}>
            <MusicPageRouter page={pageFor(tab.id)} />
          </TabNavigationScope>
        </section>
      ) : null
    )}
  </div>
</div>
```

- `visited`：首次进入才挂载（避免启动时同时拉 4 个页面），之后保活。
- 未激活 pane：`visibility: hidden` + `inert`（保留 DOM 与滚动位置，但不参与命中与朗读）。
- 轨道位移：`transform: translate3d(calc(-1 * var(--pager-index) * 100%), 0, 0)`；拖动期间由 ref 直接改，抬手后 WAAPI 过渡 240ms `cubic-bezier(0.22,1,0.36,1)`。
- 边界：`index === 0` 向左拖 / `index === len-1` 向右拖时 `offset *= 0.35`。
- **不循环**（避免"从本地滑回音乐库"的意外跳转）。

### 4.6 全屏播放器手势

`MobileFullscreenPlayer` 当前是"封面页 / 歌词页"两态（`mobile-fullscreen-player.tsx:36,45`）。改造为两页横向 pager + 整页下滑关闭：

| 区域                                                 | 手势                       | 实现                                                                                                                                                  |
| ---------------------------------------------------- | -------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------- |
| 顶部 header slot（`.mobile-fullscreen-header-slot`） | 下滑关闭                   | `dragControls.start(e)`，`drag="y"`、`dragListener={false}`、`dragConstraints={{top:0}}`、`dragElastic={{top:0,bottom:0.45}}`、`dragMomentum={false}` |
| 封面舞台（`.mobile-fullscreen-stage`）               | 横向切页；纵向下滑关闭     | 用 `useSwipeGesture` 做轴锁定，横 → pager，纵 → 交给 `dragControls`                                                                                   |
| 歌词区（`.mobile-fullscreen-lyrics`）                | 横向切回封面；纵向滚动歌词 | 同上，但**不**触发关闭（避免与歌词滚动打架）                                                                                                          |
| 底部控制区                                           | 无手势                     | 不参与任何 swipe，保证进度条/按钮正常                                                                                                                 |

关闭判定：`info.offset.y > 120 || info.velocity.y > 0.5` → `onClose()`；否则 `dragMomentum={false}` 让 motion 在 `constraints(0)` 上自然回弹。

同时删除 `mobile-fullscreen-player.tsx:99-103` 的整块 `onClickCapture → showOverview()`，改为只监听空白区；并放开 `lyric-renderer.tsx:145-152` 在 Android 的 seek（歌词行点击保留 seek，长按出复制菜单）。

### 4.7 顶栏与设置抽屉

```
┌───────────────────────────────────────────┐
│ [菜单] 音乐库                     [搜索]  │  ← MobileAppBar（48dp + safe-area-top）
├───────────────────────────────────────────┤
│                                           │
│   （pager 内容）                          │
│                                           │
├───────────────────────────────────────────┤
│ [音乐库] [发现] [搜索] [本地] [插件…]     │  ← MobileNavigation（已有）
│  ╭─────────────────────────────╮          │
│  │ 播放条（已有）               │          │
│  ╰─────────────────────────────╯          │
└───────────────────────────────────────────┘
```

- 用 `MobileAppBar` **替换** `android-titlebar.tsx` 的空 header（`App.tsx:64-66` 的挂载点不变，组件内部改名/重写）。
- 仅在 `primaryPage` 且非播放器时显示；子页继续由 `MobilePageHeader`（已有返回 + 标题 + 列表搜索）负责，避免双顶栏。
- 右侧动作：`搜索`（当前 tab ≠ search 时）+ `设置`（打开抽屉）+ 账号头像（点击进 `accounts`）。
- **移除** `mobile-music-library.tsx:420-450` 里重复的搜索/设置按钮，只保留标题与账号卡片，保证入口唯一。
- 抽屉：`components/ui/sheet.tsx`（Base UI Dialog，已带焦点陷阱与遮罩），内容复用 `SettingsHome`；选中后关闭并 `navigate('settings', section)`；系统返回已由 `settings-dialog.tsx:119-127` 的 `nons-android-back` 监听关闭。
- 拖拽关闭放到 Phase 5 的可选项（见 R4）。

### 4.8 根页面退出

```ts
// use-android-back.ts
if (request.defaultPrevented) return
const { nowPlaying, closePlayer, back, canBack } = current.current
if (nowPlaying) closePlayer()
else if (canBack) back()
else void closeApp() // 新增：app/src/lib/app-exit.ts
```

`closeApp()` 内部：

```ts
import { exit } from '@tauri-apps/api/app'
let lastBack = 0
export async function closeApp() {
  const now = Date.now()
  if (now - lastBack > 2000) {
    lastBack = now
    // 复用现有提示通道（无 toast 依赖）：由调用方传入 onNotice，显示 2 秒
    return '再按一次返回键退出'
  }
  await exit(0)
}
```

> **能力声明（必须做）**：`exit` 命令需要 `core:app:allow-exit`，它**不在** `core:app:default` 里（已核对 `app/src-tauri/gen/schemas/acl-manifests.json`）。需在 `app/src-tauri/capabilities/android.json` 的 `permissions` 中显式加入。缺权限时 `exit()` 会抛错并被 `reportCaughtError` 吞掉，表现为"按了没反应"。
>
> "再按一次退出"是 Android 惯例，也避免误触退出。是否需要保留前台播放服务需真机验证（见 R3）。替代方案：Rust 侧已有 `app.exit(0)`（`app/src-tauri/src/performance.rs:160`），若 JS 侧权限路线受阻，可加一个受控 `#[tauri::command]` 包一层。

---

## 5. 分阶段实施

### Phase 0 — 触控基线与 P0 修复（1.5 人日）

**目标**：不引入任何手势，先把"点了会出错"的地方修掉，建立后续手势可用的 CSS 基线。

**改动文件**

| 文件                                                                        | 改动                                                                                                                   |
| --------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------- |
| `app/src/styles/android.css`                                                | 新增基线块（见下）                                                                                                     |
| `app/src/components/music/track-list.tsx`                                   | 移动端行点击 → `onPlay(playIndex, visibleTracks)`；长按后抑制一次 click；行尾新增"…"菜单按钮；checkbox 命中区扩到 48px |
| `app/src/components/music/song-actions.tsx`                                 | `ContextMenu.Root` 增加 `onOpenChange` 透出（供上层抑制误触）                                                          |
| `app/src/features/queue/queue-page.tsx`                                     | 传 `onAppend` 等价的行尾菜单入口（或给 `TrackList` 加 `showRowMenu`）                                                  |
| `app/src/features/workspace/use-android-back.ts`                            | 根页面退出分支                                                                                                         |
| `app/src/lib/app-exit.ts`（新）                                             | `closeApp()` + 二次确认提示                                                                                            |
| `app/src-tauri/capabilities/android.json`                                   | 新增 `core:app:allow-exit` 权限                                                                                        |
| `app/src/main.tsx`                                                          | `contextmenu` 改为输入框放行                                                                                           |
| `app/src/features/settings/pages/playback.tsx` + `settings-search-index.ts` | 移动端隐藏/改写"双击播放"两项                                                                                          |
| `index.html`                                                                | viewport 增加 `interactive-widget=resizes-content`                                                                     |

**CSS 基线**

```css
:root[data-platform='android'] {
  -webkit-tap-highlight-color: transparent;
  -webkit-touch-callout: none;
}
:root[data-platform='android'] :is(button, [role='button'], .track-row, .library-cover-card) {
  -webkit-user-select: none;
  user-select: none;
  touch-action: manipulation; /* 禁用双击缩放，保留单击 */
}
:root[data-platform='android'] :is(#music-content > .relative.overflow-auto, .music-library) {
  overscroll-behavior-y: contain;
}
```

**行点击与长按抑制（关键实现）**

已核对 `@base-ui/react/context-menu/trigger/ContextMenuTrigger.js`：

- `handleTouchStart` 起 500ms 定时器，`handleLongPress(x, y, event)` 直接 `actionsRef.current?.setOpen(true, …)`；
- 触摸长按路径**不派发** `contextmenu` DOM 事件（`event.type` 为 `touchstart`），因此**不能用 `onContextMenu` 做抑制**；
- 抬手后的原生 `click` 照常派发到行上。

正确做法：在 `SongContextMenu` 里把 `ContextMenu.Root` 的 `onOpenChange` 暴露出去，由 `TrackList` 记录时间戳抑制随后的一次点击。

```tsx
// song-actions.tsx
<ContextMenu.Root onOpenChange={(open) => { if (open) onMenuOpen?.() }}>
```

```tsx
// track-list.tsx
const suppressClickUntil = useRef(0)
<tr
  onClick={(e) => {
    if ((e.target as HTMLElement).closest('button, a, input, [role="button"]')) return
    if (performance.now() < suppressClickUntil.current) return   // 长按后 400ms 内的 click 丢弃
    setSelectedKey(rowKey)
    if (mobile) onPlay(playIndex, visibleTracks)                 // 移动端：单击即播放整表
  }}
  // …
/>
// 在 SongContextMenu 的 onMenuOpen 中：suppressClickUntil.current = performance.now() + 400
```

> 用时间窗而非布尔标志：布尔标志会在用户长按菜单后点到别处时，把**下一次合法点击**吞掉。

**验收标准**

- [ ] 手机上一行一次点击即从当前列表播放，队列不被替换（真机 + 单测）。
- [ ] 长按 500ms 出菜单，松手不播放、不切歌。
- [ ] 队列页可通过行尾按钮移除任意单曲。
- [ ] 在音乐库根页面连按两次返回键可退出到桌面（第二次生效）。
- [ ] 输入框长按出现"粘贴"（`main.tsx` 的 `contextmenu` 仅对文本输入放行）。
- [ ] 歌曲列表不再出现点击灰块与长按选字。

**测试**：新增 `app/tests/mobile-row-touch.test.mjs`（JSX 树断言行 `onClick` 分支）；扩展 `app/tests/android-back.test.mjs` 覆盖"根页面 → closeApp"。

**风险/回滚**：行点击语义变更影响所有移动端列表，用 `data-platform='android'` 严格限定；单个 commit 可 revert。

---

### Phase 1 — 手势原语（1 人日）

**目标**：一个可单测、可复用的手势 hook，后续所有滑动都基于它。

**改动文件**：`app/src/features/mobile/use-swipe-gesture.ts`（新）、`app/tests/mobile-swipe-gesture.test.mjs`（新）。

**实现要点**

- 只依赖 Pointer Events，不依赖 `motion` 的 drag。
- 轴锁定 / 阈值 / 速度 / 阻尼 / `ignore` 选择器全部走 options。
- 暴露 `cancel()` 供父组件（如抽屉打开时）中断手势。
- 移动端才启用：内部 `if (!isAndroid()) return`（可在浏览器测试里用注入的 platform 覆盖）。
- **不注册 `touchstart`**，避免与 Base UI 长按、`ManualLyricPlayer` 的 `touchmove` 抢事件。

**验收标准**

- [ ] 单测覆盖：轴向锁定、阈值边界（63/64px）、速度触发、越界阻尼、`pointercancel` 回弹、`ignore` 命中放弃。
- [ ] 在任意纵向滚动列表中横向滑动，页面不误切、列表仍能正常滚动（Playwright 触摸测试）。

---

### Phase 2 — 主标签分页（3 人日）★核心

**目标**：左右滑动在 音乐库/发现/搜索/本地 之间切换，且各标签保留自己的页面栈与滚动位置。

**步骤（建议 4 个独立 commit）**

1. **纯重构**：抽出 `features/workspace/music-page-router.tsx`，`MusicWorkspace` 只负责布局与横切关注点（播放条、错误提示、长按菜单 Provider）。桌面 DOM/行为不变；跑全量 `pnpm --dir app test`。
2. **导航模型**：`music-navigation.tsx` 改为按标签分栈，新增 `activeTab/switchTab/pageFor`，`back()` 返回 `boolean`。更新 `app/tests/music-navigation.test.mjs`。
3. **分页容器**：`mobile-pager.tsx` + `TabNavigationScope`，接入 `useSwipeGesture`；底部导航改调 `switchTab` 并同步高亮。
4. **联动细节**：滑到"搜索"标签不自动聚焦输入框；`page.view === 'settings'` 等非标签页时 pager 不可滑（`touch-action` 关闭 + `inert`）；`data-active-tab` 供 CSS 使用。

**关键代码草图**

```tsx
const { tabs, active } = useMobileTabs()
const order = tabs.filter((t) => t.supported).map((t) => t.id)
const index = Math.max(0, order.indexOf(active))
const { ref } = useSwipeGesture<HTMLDivElement>({
  axis: 'x',
  threshold: 64,
  velocity: 0.3,
  ignore: '[data-swipe-ignore], input, textarea, [role="slider"], .mobile-navigation',
  onMove: (offset) => {
    const atEdge = (index === 0 && offset > 0) || (index === order.length - 1 && offset < 0)
    trackRef.current!.style.transform = `translate3d(calc(${-index * 100}% + ${atEdge ? offset * 0.35 : offset}px), 0, 0)`
  },
  onEnd: ({ offset, velocity }) => {
    const next = offset < 0 ? index + 1 : index - 1
    const commit = Math.abs(offset) >= 64 || Math.abs(velocity) >= 0.3
    settle(commit && order[next] ? next : index)
  }
})
```

**验收标准**

- [ ] 四个标签间左右滑可切换，动画跟手、抬手 240ms 内归位。
- [ ] 第一个标签再往右滑、最后一个再往左滑：仅阻尼回弹，不跳转、不循环。
- [ ] 切换标签后再返回，**原标签的滚动位置与子页面（如某张专辑）保持不变**。
- [ ] 在歌单列表内横向滑动不会切页（列表本身没有横向滚动，横向手势仍应生效——需按 `data-swipe-ignore` 精确排除，而非整块列表）。
- [ ] 底部导航条自身横向滚动时不会切页。
- [ ] 桌面端 diff 为 0 行为变化。

**性能预算**：拖动期间 React 不 re-render（可用 React DevTools Profiler 或 `PerformanceProbe` 验证）；切换动画 ≥55fps；四个 pane 全部挂载后内存增量 < 80MB（真机 `dumpsys meminfo`）。

**风险**：4 个页面同时保活会显著增加订阅数量（每个页面都有自己的 `usePlayer`/查询）。缓解：懒挂载 + 只保活"访问过"的标签；若内存超预算，退化为"仅保活当前 ± 1 标签"，并在切走时记录滚动位置用于恢复（见 R1）。

---

### Phase 3 — 全屏播放器手势（2 人日）

**目标**：下滑关闭播放器、左右滑切换 封面/歌词。

**步骤**

1. **3a 下滑关闭**：在 `MobileFullscreenPlayer` 内部持有 `useDragControls()`，header slot 的 `onPointerDown` 调 `start()`；`lyrics-view.tsx:562-588` 的 `motion.section` 接收 `drag={mobile ? 'y' : false}` 等 props（桌面传 `false`，DOM 不变）。
2. **3b 封面/歌词横向 pager**：把现有"封面舞台 + 歌词层"改成两页轨道；`useMobileLyricsPage()` 的 `showLyricsPage/showOverview` 继续作为唯一状态源，手势只调用它们。
3. **3c 轴锁定合并**：舞台区同时支持"横切页、竖关闭"，用 `useSwipeGesture` 判定轴后分别派发。

**验收标准**

- [ ] 从封面顶部下滑 120px 松手，播放器关闭；不足阈值回弹，且不误触发系统通知栏。
- [ ] 左右滑在封面与歌词间切换，跟手 1:1，松手吸附；点按仍可用。
- [ ] 歌词页内上下滚动歌词**不会**关闭播放器。
- [ ] 拖动进度条、点按钮不会触发任何页面手势。
- [ ] `prefers-reduced-motion` 下无动画直接切换。
- [ ] 系统返回在"歌词页 → 封面 → 关闭播放器"的层级上逐层生效（现有 `use-mobile-lyrics-page.ts:9-18` 已实现，回归验证）。

**测试**：扩展 `app/tests/mobile-fullscreen-player.test.mjs`（断言 `data-mobile-view` 切换与 `onClose` 调用次数）；`app/tests/browser/mobile-player-gesture.test.mjs` 用 CDP 派发 touch 序列。

---

### Phase 4 — 顶栏与设置抽屉（1.5 人日）

**目标**：任何主页面都能一键唤出设置；设置结构在手机上可读。

**步骤**

1. `mobile-app-bar.tsx`（替换 `android-titlebar.tsx` 的空实现），接入 `App.tsx:64-66`。
2. `mobile-settings-drawer.tsx`：`Sheet` + `SettingsHome` + 账号行 + 工具入口。
3. 删除 `mobile-music-library.tsx:420-450` 的重复按钮（保留标题、账号卡片）。
4. `android.css` 增加 `.mobile-app-bar` 尺寸/安全区；`MobilePageHeader` 与 AppBar 高度统一到 `--mobile-topbar-height`。

**验收标准**

- [ ] 音乐库/发现/搜索/本地四页均可在顶栏点开设置抽屉。
- [ ] 抽屉内选"播放设置"→ 关闭抽屉 → 进入设置详情页，返回回到原标签。
- [ ] 系统返回可关闭抽屉（不退出应用、不切换页面）。
- [ ] 顶栏不遮挡内容；`--nons-safe-area-top` 生效（刘海/挖孔机不压字）。
- [ ] 播放器打开时顶栏隐藏（与现状一致）。
- [ ] 桌面端不渲染该组件。

---

### Phase 5 — 触控细节打磨（2 人日）

| 项                   | 文件                                          | 做法                                                                                                                                               |
| -------------------- | --------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------- |
| 命中区 ≥44px         | `android.css`                                 | `:root[data-platform='android'] :is(button[data-slot='button'], [role='menuitem'], .mobile-navigation-item) { min-height: 44px; min-width: 44px }` |
| 播放条按钮 36→44     | `playback.css:1076-1111`                      | 加内边距扩大命中区，视觉尺寸不变                                                                                                                   |
| hover-only 遮罩常显  | `track-list.css:108,116`、`queue.css:129,137` | 照抄 `library.css:619,650` 的 `@media (hover: none)`                                                                                               |
| 菜单项高度           | `track-list.css:175-185`                      | `min-height: 44px`                                                                                                                                 |
| 键盘遮挡             | `components/ui/dialog.tsx`                    | `visualViewport` resize 时给弹窗加 `translateY` 或改 `max-height`                                                                                  |
| 可见错误提示         | `track-list.tsx:720,753,806`                  | 用既有 `ErrorNotice`/`onNotice` 通道，而非 `title`                                                                                                 |
| 艺人链接             | `music-links.tsx:146-148`                     | 移动端保留 `navigate`，命中区 44px                                                                                                                 |
| 抽屉左滑关闭（可选） | `mobile-settings-drawer.tsx`                  | `useSwipeGesture axis:'x'`，>35% 宽关闭；Base UI 退出动画期间清 inline transform（见 R4）                                                          |

**验收标准**

- [ ] 所有可点元素在 360×800 视口下命中区 ≥44×44（用 Playwright 遍历 `button`/`[role=button]` 断言 `getBoundingClientRect`）。
- [ ] 手机输入法弹起时，对话框内输入框与主按钮仍可见。
- [ ] 无 `title` 承载的唯一信息。

---

### Phase 6 — 验证与发布（1.5 人日）

1. 全量 `pnpm --dir app test`、`pnpm --dir app build`（`tsc` 必须通过）。
2. `pnpm --dir app test:layout`（Playwright；需要 `hasTouch` 的新用例）。
3. `pnpm --dir app build:android` 出 APK，按 `docs/android.md` 的 `adb reverse` 流程真机验收。
4. 真机矩阵与回归清单见第 6 节。
5. 补 `docs/adr/0010-mobile-navigation.md` 记录"按标签分栈 + 不循环分页 + 系统返回唯一来源"三条决策。
6. 更新 `CHANGELOG.md`（移动端条目）。

---

## 6. 测试计划

### 6.1 单测（沿用现有 harness 风格）

| 文件                                                | 覆盖                                                               |
| --------------------------------------------------- | ------------------------------------------------------------------ |
| `app/tests/mobile-swipe-gesture.test.mjs`           | 轴锁定、阈值 63/64、速度 0.3、阻尼 0.35、`pointercancel`、`ignore` |
| `app/tests/music-navigation.test.mjs`（改）         | 按标签分栈、`switchTab` 不写历史、`back()` 三级回退与返回值        |
| `app/tests/mobile-pager.test.mjs`                   | 标签顺序、跳过不支持标签、边界不循环、懒挂载 `visited`             |
| `app/tests/mobile-row-touch.test.mjs`               | 行单击 → `onPlay`；长按后 click 被吞                               |
| `app/tests/android-back.test.mjs`（改）             | 抽屉 > 歌词页 > 播放器 > 子页 > 标签根 > 退出 的优先级             |
| `app/tests/mobile-fullscreen-player.test.mjs`（改） | 下滑关闭一次、横滑切页、点击仍可用                                 |

### 6.2 浏览器/触摸测试（Playwright）

新建 `app/tests/browser/mobile-gestures.test.mjs` + `.html/.tsx`，参考 `app/tests/browser/slider-layout.test.mjs` 的挂载方式，使用 CDP 派发真实触摸：

```js
const cdp = await context.newCDPSession(page)
await cdp.send('Input.dispatchTouchEvent', {
  type: 'touchStart',
  touchPoints: [{ x: 300, y: 400 }]
})
// touchMove … ×N（每帧 16ms）
await cdp.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] })
```

必须覆盖：

1. 横向滑动触发切页；纵向滑动只滚动不切页。
2. 斜向 45° 手势按轴锁定规则处理（不得"两件事都做"）。
3. 拖动结束后不会误触发 `click`（在该位置放一个计数按钮）。
4. 滑到边界有阻尼且不跳转。
5. 在底部导航/进度条上滑动不切页。
6. `prefers-reduced-motion: reduce` 下无过渡。

### 6.3 真机回归清单（发布前）

- [ ] 手势导航（Android 10+ 三键/手势两种模式）下，左右边缘滑动不被应用"抢走"，系统栏仍可唤出。
- [ ] 竖屏 360×640 / 393×852 / 412×915 与横屏 800×360 下顶栏、底栏、播放条不重叠。
- [ ] 刘海/挖孔机安全区正确（`--nons-safe-area-*`）。
- [ ] 四标签来回滑动 20 次：无白屏、无重复请求、滚动位置保留。
- [ ] 播放器下滑关闭后再次打开，歌词页状态已重置（`use-mobile-lyrics-page.ts:7-9` 的 `present` 复位逻辑回归）。
- [ ] 长按歌曲行 20 次：菜单正常，且 0 次误播放。
- [ ] 队列页移除 10 首后队列与播放状态一致。
- [ ] 根页面双击返回键退出，前台播放服务行为符合预期（见 R3）。
- [ ] 弱网/离线：切换标签不因请求失败而卡死。

### 6.4 性能预算

| 指标                  | 目标                                              |
| --------------------- | ------------------------------------------------- |
| 拖动帧率              | ≥55fps（`PerformanceProbe` / `chrome://tracing`） |
| 拖动期间 React commit | 0 次（Profiler）                                  |
| 首屏挂载页面数        | 1（懒挂载生效）                                   |
| 四标签全保活内存增量  | <80MB                                             |
| 切页动画              | ≤240ms，抬手后 1 帧内开始                         |

---

## 7. 风险与开放问题

| #   | 风险                      | 说明                                                                                                                                         | 缓解                                                                                                               |
| --- | ------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------ |
| R1  | 四页面保活内存/订阅膨胀   | 每页都有 `usePlayer`、查询与虚拟列表                                                                                                         | 懒挂载；超预算退化为"当前 ±1"并记录滚动位置；Phase 2 结束时用真机 `dumpsys meminfo` 决策                           |
| R2  | 不用 motion `drag` 的理由 | `motion@14.9.0` 的方向锁**先判 y**（10px 阈值），斜滑会被锁成纵向；且其监听为 `passive:true`，无法 `preventDefault`，只能依赖 `touch-action` | 自建 `useSwipeGesture`；`touch-action` 由 CSS 保证；motion 只用于进出场与回弹                                      |
| R3  | `exit(0)` 与前台播放服务  | Android 上退出 Activity 后 `PlaybackService` 的生命周期未验证                                                                                | Phase 0 先在真机验证三种方案：`exit(0)` / `getCurrentWindow().close()` / 原生 `moveTaskToBack`，取其一并记录到 ADR |
| R4  | Base UI `Sheet` 拖拽关闭  | `SheetContent` 由 Base UI 控制进出场（CSS `translate-x-full`），inline transform 会打架                                                      | 首版只做"按钮/遮罩/返回"关闭；拖拽关闭作为 Phase 5 可选项，若实现需在 exit 动画前清 inline style                   |
| R5  | 系统手势区                | 左右各约 24dp 被系统占用，`pointermove` 拿不到                                                                                               | 所有边缘判定以 `--nons-safe-area-left/right` 起算；不做边缘手势                                                    |
| R6  | 预测性返回                | `targetSdk=37`，系统走 `OnBackInvokedDispatcher`；Tauri 已桥接                                                                               | 不自定义 `OnBackPressedCallback`；继续只消费 `nons-android-back`                                                   |
| R7  | 插件页/工具页             | 插件自带滚动与事件，无法统一 `touch-action`                                                                                                  | 分页只覆盖四个内建标签；插件页保持现状（无滑动）                                                                   |
| R8  | 行点击语义变更的用户预期  | 老用户可能习惯了"点一下加入队列"                                                                                                             | 移动端设置里保留"单击播放行为"（默认：播放整表），并在 CHANGELOG 说明                                              |

**待确认问题（需要产品/真机决策）**

1. 根页面返回：**直接退出**，还是"再按一次退出"（本计划默认后者）？退出后是否继续后台播放？
2. 标签切换是否需要"循环"？本计划默认**不循环**（Material/YouTube 均不循环）。
3. 设置抽屉里是否保留"工具"与"插件"入口？现 `SettingsHome` 已含插件/关于，工具在底栏。
4. 分页动画是否需要"相邻页跟手预览"（真 pager）还是仅"当前页跟手 + 目标页淡入"？本计划默认前者。

---

## 8. 提交切分与里程碑

| 里程碑 | 内容                            | 预估 | 可独立发布                      |
| ------ | ------------------------------- | ---- | ------------------------------- |
| M0     | Phase 0 全部（P0 + 基线）       | 1.5d | ✅ 建议先发一版，用户立刻能感知 |
| M1     | Phase 1 手势原语 + Phase 2 分页 | 4d   | ✅ 主诉求"左右滑动切页"         |
| M2     | Phase 3 播放器手势              | 2d   | ✅                              |
| M3     | Phase 4 顶栏与设置抽屉          | 1.5d | ✅ 主诉求"唤出设置栏"           |
| M4     | Phase 5 打磨 + Phase 6 验证     | 3.5d | ✅ 正式发布                     |

建议 commit 顺序（每个都可单独 revert）：

```
fix(mobile): 单击歌曲行播放当前列表并抑制长按后的误触
fix(mobile): 根页面返回键退出应用
feat(mobile): 触控基线（tap-highlight/touch-action/overscroll）
refactor(workspace): 抽出 MusicPageRouter
feat(navigation): 按标签分栈并新增 switchTab/pageFor
feat(mobile): 四标签水平分页容器
feat(mobile): 全屏播放器下滑关闭与封面/歌词滑动切换
feat(mobile): 常驻顶栏与设置抽屉
style(mobile): 命中区与 hover-only 控件触屏化
test(mobile): 手势/分页/返回层级回归
docs(adr): 0010 移动端导航与手势边界
```

**功能开关**：Phase 2 起用 `localStorage['nons-mobile-gestures'] = 'off'` 可整体关闭滑动分页（只保留按钮导航），用于线上问题快速止血；Phase 6 稳定后移除。

---

## 9. 验收总表（Definition of Done）

- [ ] 左右滑动在四个主标签间切换，跟手、有边界阻尼、不循环、不误触。
- [ ] 全屏播放器可下滑关闭，可左右滑切换封面/歌词。
- [ ] 任意主页面顶栏可唤出设置抽屉；系统返回可关闭抽屉。
- [ ] 系统返回严格逐层：抽屉 → 歌词页 → 播放器 → 子页 → 标签根 → 退出（二次确认）。
- [ ] 歌曲列表：单击播放、长按出菜单且不误播、行尾有菜单按钮。
- [ ] 所有可点元素命中区 ≥44×44；无 hover-only 唯一入口；无 `title` 承载的唯一信息。
- [ ] 纵向滚动、进度条、底部导航横滚均不被页面手势破坏。
- [ ] 桌面端行为与 DOM 无变化（diff 审查 + 全量测试通过）。
- [ ] `pnpm --dir app test`、`pnpm --dir app test:layout`、`pnpm --dir app build` 全绿。
- [ ] 真机回归清单（6.3）全部通过，并记录到 `docs/android.md`。
- [ ] ADR 0010 与 CHANGELOG 更新。
