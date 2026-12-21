# 移动端导航与手势边界

状态：已接受。适用于 Android WebView 前端（`app/src`），不改变桌面端行为。

## 背景

Android 试用版复用同一套桌面 React 界面。在触屏上暴露出三类问题：

1. 底部导航只是"跳转按钮"，没有页面级手势，左右滑动没有任何反应；
2. 导航是单条历史栈，根页面按返回键时索引被 `clamp` 在 0，**什么都不发生**；
3. 设置入口只挂在音乐库页，其余标签页没有任何入口（`AndroidTitlebar` 曾是一个空 `header`）。

同时，触屏的语义前提与鼠标不同：单击就是"按下"，没有悬停，长按会同时触发菜单与 `click`。

## 决策

### 1. 系统返回是唯一的"返回"来源

JS **不实现**左边缘滑动返回。`targetSdk=37` 下预测性返回走 `OnBackInvokedDispatcher`，左右各约 24dp 属于 `mandatorySystemGestures`，WebView 应用拿不到那一段的 `pointermove`；重复接管只会双触发。

所有返回语义继续走既有的可取消 DOM 事件 `nons-android-back`（`use-android-back.ts`）。层级固定为：

```
抽屉/菜单 → 歌词页 → 全屏播放器 → 子页面 → 标签根 → 退出应用（二次确认）
```

`back()` 返回 `boolean`：`false` 表示当前标签已在根页面，此时才请求退出。退出使用 `@tauri-apps/api/app` 的 `exit`，**需要 `core:app:allow-exit` 权限**（不在 `core:app:default` 内）。

### 2. 横向分页只覆盖三个标签根

音乐库 / 发现 / 本地 之间可左右滑动切页；子页面、设置、队列与插件页**不参与**，因为它们各自管理滚动，无法统一 `touch-action`。

> **修订（2026-11-10）**：原为四个标签（音乐库 / 发现 / **搜索** / 本地）。**搜索已从底栏移除**，改由顶栏右上角按钮独占（`android-titlebar.tsx`）。底栏只保留 音乐库 / 发现 / 本地，搜索是一个由顶栏进入的临时页面，不再是一个标签根——因此 `mobileTabOf('search')` 返回 `undefined`，搜索页会保留上一个标签的高亮。

分页**不循环**：首尾标签越界只做阻尼回弹。这与 Material / YouTube 一致，避免"从本地滑回音乐库"的意外跳转。

有一处例外：在**第一个标签（音乐库）上向右划**（手指从左往右）时没有上一页可达，这个手势改为**唤出设置栏**。它是明确的边界动作，不改变分页顺序。

开关状态放在 `features/settings/shell/settings-sheet-state.ts`，用**单调递增的请求号**而非布尔 `open`——设置栏可能被左划、X 按钮或系统返回键关闭，布尔值会卡在 `true` 导致下一次右划被 `useSyncExternalStore` 忽略。

**计数器带来的坑**：请求号一旦 >0 就永不归零，所以它**不能当作"是否打开了"的布尔标志**。`SettingsDialog` 必须记住"上次已处理的请求号"，只在计数器**真的变化**时 `setOpen(true)`；`onOpenPage` 是 `AndroidTitlebar` 里的内联箭头函数、每次渲染引用都变，若把它放进依赖数组、或只判断 `sheetRequest !== 0`，则任何无关重渲染（包括普通切页引发的 `navigate`）都会重新弹出设置栏——表现就是"不管往哪滑都会打开设置"。回归测试用真实 React 挂载驱动 `onOpenChange`，覆盖"打开 → 用户关闭 → 无关重渲染后仍保持关闭"。

**Portal 挂载时序（同类坑）**：`Dialog.Portal` 的 popup 是在比父组件 `open` 翻转**更晚的 commit** 里挂载的。读取普通 `useRef` 的 effect、依赖数组写成 `[ref, enabled]`，第一次跑时看到 `null`，之后永不再跑 —— 监听器一次都没绑上，真机上设置栏左划完全关不掉。修法一致：**state 支撑的 callback ref**，节点真正到达时触发 effect 重跑。设置栏里几乎全是可点的卡片按钮，所以 `pointerdown` 不能再按 `closest('button')` 提前放弃；改为只在**横向轴锁定后**才认领手势，并用捕获阶段的一次性 click 抑制避免滑动误触发卡片。关闭不再写 inline `translate3d(-100%)`（会覆盖 Base UI 的 `data-[ending-style]` 退出动画），直接调 `setOpen(false)`。

### 2b. 主标签分页用原生 Scroll Snap，而不是 JS 手势

初版用自建 JS 手势识别器（`use-mobile-tab-swipe.ts`）逐帧写 `transform`。真机反馈连续否定了它：

- "滑动的太长了，不方便，我要求滑动一小段就快速反应" —— JS 识别器必须等抬手才判定阈值，拖动过程完全不跟手；
- "滑动的时候动画很生硬没有过渡" —— `transform` 每帧由 JS 写入，掉帧即跳变；
- "用起来不是很丝滑，有没有更原生更好的方案" —— JS 识别器与 WebView 原生滚动争抢同一手势。

**决策：把分页交给浏览器合成器。** `.tab-pager` 使用 `scroll-snap-type: x mandatory` + `overflow-x: auto` + `overscroll-behavior-x: contain`，滑动、fling 惯性、越界回弹、吸附全部原生，JS 只做「路由 → 滚动位置」与「滚动位置 → 路由」的双向映射。旧的 `use-mobile-tab-swipe.ts` 及其 16 个 JS 手势测试被删除。

**保活策略**：当前页与左右各一页保持挂载，其余槽位渲染空占位（`flex: 0 0 100%`）以保持吸附几何。切换标签不再重新挂载页面。

**`ScopedMusicPage`（解决"串台"）**：三个标签根都读全局 `useMusicNavigation().page`，并排挂载会读到同一个 `page` 而串台（例如 `MobileMusicLibrary` 在每个槽位都以为自己正在显示一个歌单）。`ScopedMusicPage` 把 `page.view` 冻结到本标签根、`collection` 置空，而 `navigate/back/forward` 仍是全局的——点开专辑仍然推入全局历史，分页器随之让位给详情页。

**`query` 按标签记忆**：`query` 承载标签内状态（发现的"每日推荐/方块"子标签、本地库的搜索词）。全局历史只有一条 query，所以分页器用 `tabQueries` 按标签记住它，滑走再滑回来会恢复；`ScopedMusicPage` 只在全局 page 仍属于本标签时才沿用全局 query，避免串台。

**`touch-action` 必须显式覆盖**：`android.css` 给 `#music-content` 及其后代设了 `touch-action: pan-y`，这会**直接禁止横向分页**。`tab-pager.css`（在 `globals.css` 中 import 于 `android.css` 之后）以更高特异性把分页器及其后代改回 `pan-x pan-y`。规范按祖先链求交集，所以覆盖必须写到分页器内部的滚动容器上（`.music-library` 等），只覆盖分页器本身不够。

**右滑唤出设置栏改用触摸事件**：Android WebView 把 `scrollLeft` 钳制在 `[0, max]`，越界时**不会**出现负值，因此"右滑越界"无法从 scroll 事件判断（初版用 `scrollLeft < -24` 的分支在真机上永不触发）。改为在分页器上监听 `touchstart/touchmove/touchend`：仅当处于最左页（`scrollLeft <= 1`）且右移超过 32px、横向位移显著大于纵向（`|dx| > 1.2|dy|`）时，才请求打开设置抽屉；短促的轻扫与纵向滑动都不触发。

**对齐守卫**：程序化滚动（`scrollToIndex`）期间会临时屏蔽"滚动 → 路由"的回环，但这个屏蔽不能是固定时长——否则用户紧接着的一次滑动会被吞掉。实现上记录对齐目标偏移，一旦滚动位置偏离目标超过半页宽，就判定手指已接管并立即解除守卫。

### 3. 手势识别自建，不用 motion 的 `drag`

`motion@14.9.0` 的方向锁**先判 y**（10px 阈值），斜滑会被锁成纵向；其 move/up 监听为 `passive: true`，无法 `preventDefault`，只能依赖 `touch-action`。因此：

- 判定逻辑放在纯函数 `features/mobile/swipe.ts`（可单测），React 外壳在 `use-swipe-gesture.ts`；
- 阈值：轴锁定 6px、横向需 `|dx| > 1.2|dy|`、**提交距离 32px、快速滑动 16px + 0.25px/ms**（初版 64/24/0.3 滑起来像长距离拖拽，真机反馈后收紧为一小段即响应）；
- 轴锁定失败即整段手势作废，绝不中途换轴；
- 逐帧只写 `element.style.transform`，不进 React 状态；
- `pointercancel` 一律按取消回弹，不触发动作。

> **现状**：这套原语现在只服务于**设置栏的左划关闭**。主标签分页已改为原生 scroll-snap（见 2b），不再使用它。

**监听器绑定（踩过的坑）**：节点通过 React callback ref 传入，而 ref 在首轮 effect **之后**才赋值。若 effect 依赖写成 `[]`，首轮读到的节点为 `null` 便直接返回，监听器**永远绑不上**，表现就是"左右划完全没反应"。因此 `use-swipe-gesture.ts` 把节点存进 `useState`、effect 依赖写成 `[element, enabled]`：`enabled`（进入／退出标签根页面、开关播放器等场景）变化时也必须重新绑定。测试必须用真实 React + DOM 挂载驱动指针事件；只手工调用回调的假工厂抓不到这类绑定缺失。

`touch-action: pan-y` 是横向手势能生效的前提。规范按"从触摸目标到其滚动容器"的祖先链求交集，而 `.music-library`（`overflow-y: auto`）本身就是滚动容器、链在它这里截止，外层 `#music-content` 的规则不会参与计算；所以要用后代选择器把 `pan-y` 也写到滚动容器上，否则 WebView 把手势判给纵向滚动并取消我们的 `pointermove`。工作区桌面滚动条（`workspace.css` 在 `@supports` 里设 10px）在 Android 上同样要用带 ID 的高特异性规则隐藏。

### 4. 单击等于"播放这一行"

移动端点击歌曲行用当前可见列表作队列播放；"双击播放"语义（`append_queue`）只保留桌面。原因是单击走 `append_queue({play:true})` 会替换整个队列，这是最常用操作上的数据破坏。

长按菜单通过 `ContextMenu.Root` 的 `onOpenChange` 在**时间窗**（400ms）内抑制松手后的 `click`。不用布尔标志，因为标志会把用户随后的一次合法点击吞掉。

因为手指没有可靠的长按入口，移动端每行新增常显的"…"菜单按钮（`SongMenuButton`），与长按菜单共用同一套菜单项（`SongMenuItems`）。

### 5. 顶栏常驻

`AndroidTitlebar` 在三个标签根页面渲染标题、搜索与设置入口；子页面继续由 `MobilePageHeader`（自带返回）负责。搜索**只**由顶栏右上角按钮进入，底栏不再有搜索标签，保证入口唯一。音乐库内原有的重复搜索/设置按钮已移除。

### 6. 设置抽屉用共享 progress 变量驱动，不用 Base UI Drawer

Android 设置抽屉要做到 YouTube 式效果——**抽屉面板跟手移动**，同时**背景内容缩小右移后退**——这需要一处能同时被"拖拽"和"程序化开关"两条路径写入的动画状态。

选型：

- **不用 Base UI 的 `Drawer`**。它的 `swipeDirection` 默认 `'down'`，snap 点是视口高度比例，是**底部抽屉**，不是左侧抽屉。
- **手写 progress 存储层**（`app/src/features/settings/shell/settings-drawer.ts`）。整个动画由**一个数**驱动：`progress`，0 = 完全关闭，1 = 完全展开。它以 CSS 变量 `--nons-drawer-progress` 发布到 `:root`，另有两个 data 属性 `data-drawer-active` / `data-drawer-dragging`。
- **每帧只改一个 style 属性**。进度直接写进 CSS 变量，拖拽时**不触发 React 渲染**；React 侧只在真的需要该数值时才用 `useDrawerProgress()` 订阅，而订阅也只在数值变化时才通知。
- **抽屉的 CSS 过渡与背景的后退动画读同一个变量**，两者天然同步，不会出现"抽屉到了、背景还没退"的错位。
- **拖拽期间用 `data-drawer-dragging='true'` 关掉过渡**，让面板 1:1 跟手；松手后恢复过渡，由浏览器补上吸附动画。

状态：**已完成**。进度存储层、`drawer.css` 背景后退缩放样式、`use-settings-sheet-swipe` 手势进度驱动、`tab-pager` 最左页右滑跟手与双向吸附、以及 `settings-dialog` 程序化过渡与 dismiss 机制全部接通，并有完整单元测试覆盖（103 条移动端单测全绿）。接力说明见 [移动端设置抽屉接力文档](../mobile-drawer-handoff.md)。

## 后果

- 桌面渲染路径不变：所有新组件通过 `isAndroid()` 分支或独立模块接入。
- 设置与队列等非标签页通过 `useRef` 记住来源标签，底栏高亮与返回目标都不会跳回音乐库。
- 主标签分页由浏览器合成器驱动，JS 只做路由映射；代价是**无法**自定义吸附动画曲线，也无法在越界时做自定义阻尼（改为由 `overscroll-behavior-x: contain` 提供原生回弹）。
- 未做：下拉刷新、滑动删除队列、插件页分页、iOS 适配。
- 真机项（系统手势区、键盘、性能、scroll-snap 实际手感）仍需按 `docs/mobile-touch-plan.md` 第 6.3 节回归。**Scroll Snap 方案尚未经过真机验证。**
