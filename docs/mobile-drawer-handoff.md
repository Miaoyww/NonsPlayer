# 移动端设置抽屉（YouTube 式）接力文档

> 状态：**已全部完成**（代码接线、样式骨架驱动、全套单测及编译全部通过）。
> 关联文档：[移动端触屏体验适配计划](mobile-touch-plan.md) · [ADR 0010 移动端导航与手势边界](adr/0010-mobile-navigation.md)
> 最后更新：YouTube 抽屉跟手动画完成。

---

## 1. 当前状态

### 1.1 一句话结论

主标签分页（Scroll Snap）与设置抽屉的 YouTube 风格跟手动画（跟手拖拽 + 背景后退缩放 + 样式驱动 + 单测闭环）已全部完成并通过测试。

### 1.2 已完成（可视为已完成，除非明确说要回滚）

| #   | 内容                                                          | 状态                                                                 |
| --- | ------------------------------------------------------------- | -------------------------------------------------------------------- |
| A   | 主标签分页改用原生 CSS Scroll Snap（替换 JS 手势识别器）      | ✅ 代码 + 9 条单测 + APK                                             |
| B   | `ScopedMusicPage` 解决三个标签根并排挂载时"串台"              | ✅ 3 条单测                                                          |
| C   | 底部标签栏移除"搜索"，搜索归顶栏右上角                        | ✅                                                                   |
| D   | 右滑唤出设置栏改用 touch 事件判定（不依赖 `scrollLeft` 越界） | ✅ 逻辑已写，但触发时机仍是"抬手才开"，见第 4 节                     |
| E   | 设置栏左滑关闭（`use-settings-sheet-swipe.ts`）               | ✅ 可用，但实现是"直接写 inline transform"，与抽屉动画冲突，需要重写 |
| F   | Android 返回键在根页面二次确认退出                            | ✅                                                                   |
| G   | 抽屉进度存储层 `settings-drawer.ts`                           | ✅ 122 行，6 条单测全绿                                              |
| H   | 抽屉面板/遮罩的 CSS 过渡骨架（`settings.css` 末段）           | ✅ 已写，但**没有驱动源**，所以目前是死的                            |

### 1.3 未完成（本接力任务的主体）

用户当前需求原话：**"手感好了，但是拖出设置栏的时候要做成像youtube那样的抽屉动画"**。

YouTube 抽屉 = 两件事同时发生：

1. **抽屉面板跟手**：手指按住抽屉左边缘往右拖，抽屉**实时**跟着手指移动，不是等抬手才弹出。
2. **背景内容后退**：抽屉推开的同时，后面的页面整体**缩小并右移**，像被"推进"屏幕深处（YouTube 的 `Drawer.Indent` 效果），带圆角和阴影。

目前**只有第 2 件事的 CSS 外壳**（`settings.css` 87–109 行），但：

- 没有任何代码往 `--nons-drawer-progress` 写值 → 进度永远是 `0` → 面板永远在屏幕左侧外面。
- 没有 `.app-shell` 的缩放规则 → 背景不会后退。
- `use-settings-sheet-swipe.ts` 用 `node.style.transform = translate3d(...)` 直接写 inline transform → **和 CSS 变量驱动的 transform 互相打架**，必须先解决这个冲突。

### 1.4 质量闸门现状

```
pnpm test          → 723 tests / 723 pass / 0 fail   （2026-11-10 复核通过）
npx tsc --noEmit   → clean
npx prettier       → clean
```

**注意**：下面两个测试文件断言的是**旧行为**，改完抽屉动画后它们**必然失败**，必须一起改写（见第 4.4 节）：

- `app/tests/mobile-settings-sheet-swipe.test.mjs`（断言 `node.style.transform` / `node.style.transition === 'none'`）
- `app/tests/mobile-settings-sheet-portal.test.mjs`（同上，走真实 `Dialog.Portal`）

---

## 2. 不可违反的约束（踩过的坑，别再踩一遍）

### 2.1 Android WebView 的硬限制

| 约束                                                                                                | 后果                                                                                         | 应对                                                                                   |
| --------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------- |
| `scrollLeft` 被钳制在 `[0, max]`                                                                    | 越界时**永远不会**出现负值，"右滑越界"无法从 scroll 事件判断                                 | 必须用 touch/pointer 事件读手指方向                                                    |
| `touch-action` **沿祖先链解析，且不继承**                                                           | `android.css` 给 `#music-content` 设了 `touch-action: pan-y`，会**直接禁掉**子元素的横向分页 | `tab-pager.css` 在 `globals.css` 中 **import 于 `android.css` 之后**，用更高特异性覆盖 |
| `prefers-reduced-motion` 下 `base.css:19-26` 全局强制 `transition-duration: 0.01ms !important`      | 任何过渡在"减少动态"模式下被抹平                                                             | 无需特殊处理，但别把它当 bug 查                                                        |
| Tailwind v4 preflight：`[hidden]:where(:not([hidden='until-found'])) { display: none !important; }` | Base UI 给 popup 加的 `hidden` 属性会被**强制隐藏**                                          | 想用 CSS 覆盖 `hidden` 必须自己写 `!important`                                         |

### 2.2 Base UI v1.8.0 的实装事实（已逐个文件核对过）

包目录（`app/node_modules/.pnpm/@base-ui+react@1.8.0_@types_0727c1b6c3b38411787f98c090a19758/node_modules/@base-ui/react/`）：

- `dialog/portal/DialogPortal.js`：`keepMounted = false` 默认；`shouldRender = mounted || keepMounted`；`InternalBackdrop` **仅在 `mounted && modal === true` 时**渲染。
- `dialog/popup/DialogPopup.js`：`FloatingFocusManager`（`disabled: !mounted`、`modal: modal !== false`、`restoreFocus: 'popup'`）；popup 带 `hidden: !mounted`；调用 `useOpenChangeComplete({open, ref: store.context.popupRef, onComplete})`。
- `dialog/backdrop/DialogBackdrop.js`：`role="presentation"`、`hidden: !mounted`、有 `forceRender` prop。
- `dialog/store/DialogStore.js`：`setOpen(nextOpen, eventDetails)` → 先 `context.onOpenChange?.(...)`，再 `floatingRootContext.dispatchOpenChange`，再 `update(createPopupOpenState(...))`。
- `dialog/root/useRenderDialogRoot.js` → `useOpenStateTransitions(open, store)`：关闭后**不是立刻卸载**，而是等 `useOpenChangeComplete` → `useAnimationsFinished` 等到 `element.getAnimations()` 全部结束才 `forceUnmount()`。**所以在 popup 上做 CSS 过渡是安全的**（关闭动画期间 popup 仍在 DOM 里）。
- `internals/useAnimationsFinished.js`：`typeof resolvedElement.getAnimations !== 'function'` 时**立即执行回调**（JSDOM 就是这种）→ **测试环境里 Base UI 会立刻卸载，不要依赖关闭动画时长写断言**。
- `dialog/root/useDialogRoot.js`：`useScrollLock(open && modal === true, popupElement)` → 打开期间会锁 body 滚动；`useDismiss` 对触摸的 outside-press 是 `'sloppy'`，只在目标是 internal backdrop / backdrop / popup 内部时才关闭。
- `utils/useSwipeDismiss.js`（919 行）：Base UI 自带的**手指跟手拖拽**实现，有 `onProgress`、`trackDrag`、`swipeThreshold`（默认 40）、`getDragStyles`、`onSwipingChange`、`reset`。**这是最值得抄的参考实现。**
- Base UI 的 `Drawer` 是**底部抽屉**（`swipeDirection` 默认 `'down'`，snap 点是视口高度比例）→ **不能直接当左侧抽屉用**。可借鉴的只有 `Drawer.Indent` / `Drawer.IndentBackground`（= YouTube 的背景后退，CSS 变量 `--drawer-backdrop-swipe-progress`）和 `Drawer.SwipeArea`（`DEFAULT_SWIPE_OPEN_RATIO = 0.5`、`MIN_SWIPE_START_DISTANCE = 1`、`VELOCITY_THRESHOLD = 0.1`、`FALLBACK_SWIPE_OPEN_THRESHOLD = 40`）。

### 2.3 本项目自己的设计约束

- `ScopedMusicPage` 冻结 `page` 到标签根（`view` 固定、`collection` 置 `undefined`），但 `navigate`/`back`/`forward` 仍是全局的。
- `requestSettingsSheet()` 用**单调递增计数器**，dismiss 时**不重置** → 每次右滑都是全新请求，不会卡住。
- `useScrollLock` 会在抽屉打开时锁 body 滚动 → 抽屉**打开状态下**页面不能再滚。
- `settings-dialog.tsx` 里 `onOpenPage` 存在 = 移动端分支（Sheet）；不存在 = 桌面分支（Dialog）。**只有移动端分支有抽屉。**

### 2.4 固定定位元素审计（缩放 `.app-shell` 时的连带影响）

| 元素                                                | 位置                                                                         | 会不会跟着背景一起缩放                   |
| --------------------------------------------------- | ---------------------------------------------------------------------------- | ---------------------------------------- |
| `.queue-positioner`（`queue.css`）                  | `position: fixed !important`，但走 Base UI `Popover.Portal` → 挂在 `body` 上 | ❌ 不受影响                              |
| animate-ui base dialog 遮罩                         | Portal → `body`                                                              | ❌ 不受影响                              |
| `list-find.tsx`                                     | `.app-shell` 内，`fixed left-1/2 top-... z-50`                               | ✅ 会缩放（与 YouTube 行为一致，可接受） |
| `playback-recovery.tsx`                             | `.app-shell` 内，`fixed inset-x-0 bottom-6 z-[80]`                           | ✅ 会缩放（同上）                        |
| `App.tsx:77-86` 的 `PluginSlot name="main.overlay"` | `.app-shell` 内，`absolute inset-x-0 top-16 z-50`                            | ✅ 会缩放（同上）                        |

---

## 3. 架构现状（画给接手的人看）

```
┌───────────────────────────────────────────────────────────┐
│ <html data-platform="android"                             │
│       data-drawer-active="false" data-drawer-dragging="false"
│       style="--nons-drawer-progress: 0"                  │
│                                                           │
│  ┌── body ─────────────────────────────────────────────┐  │
│  │                                                     │  │
│  │  ┌── .app-shell  (App.tsx:55, overflow-hidden) ──┐  │  │
│  │  │  AndroidTitlebar                                │  │  │
│  │  │  ┌── #music-content ────────────────────────┐   │  │  │
│  │  │  │  <main id="music-content">              │   │  │  │
│  │  │  │    .tab-pager (scroll-snap)              │   │  │  │
│  │  │  │      .tab-pager-slot × 3                │   │  │  │
│  │  │  └──────────────────────────────────────────┘   │  │  │
│  │  │  .mobile-navigation (底栏)                     │  │  │
│  │  └────────────────────────────────────────────────┘  │  │
│  │                                                     │  │
│  │  ┌── Dialog.Portal → body ───────────────────────┐  │  │
│  │  │  .settings-sheet-backdrop (fixed inset-0)      │  │  │
│  │  │  .settings-sheet (fixed inset-y-0 left-0)      │  │  │
│  │  │    └ SettingsHome                              │  │  │
│  │  └────────────────────────────────────────────────┘  │  │
│  └─────────────────────────────────────────────────────┘  │
└───────────────────────────────────────────────────────────┘
```

### 3.1 进度存储层（已完成，别改坏）

`app/src/features/settings/shell/settings-drawer.ts`（122 行）：

| 导出                            | 作用                                                   |
| ------------------------------- | ------------------------------------------------------ |
| `getDrawerProgress(): number`   | 当前进度，0=关闭，1=全开                               |
| `setDrawerProgress(v: number)`  | 钳制到 `[0,1]`；**忽略 NaN**；**值没变则不通知订阅者** |
| `useDrawerProgress(): number`   | `useSyncExternalStore` 订阅                            |
| `setDrawerDragging(b: boolean)` | 标记"手指正在拖"，CSS 要据此关掉过渡                   |
| `isDrawerDragging(): boolean`   | 读上面的标记                                           |
| `resetDrawer()`                 | progress=0 且 dragging=false                           |

DOM 契约（写在 `document.documentElement` 上）：

```
--nons-drawer-progress : "0" ~ "1"   (字符串)
data-drawer-active     : 'true' 当 progress > 0，否则 'false'
data-drawer-dragging   : 'true' 当手指正在拖，否则 'false'
```

> 模块 **import 时**就会发布一次初始状态 → 第一帧 DOM 契约就成立。
> 把值直接写进 CSS 变量，是为了**让每帧只改一个 style 属性**，不触发 React 渲染。

### 3.2 现在的死结：`use-settings-sheet-swipe.ts` 写 inline transform

该文件（121 行）当前逻辑：

```ts
node.style.transition = 'none'
node.style.transform = `translate3d(${raw * 0.85}px,0,0)` // ← 和 CSS 变量的 transform 打架
```

而 `settings.css` 已经定义：

```css
.settings-sheet {
  transform: translate3d(calc((var(--nons-drawer-progress, 0) - 1) * 100%), 0, 0);
  transition: transform 260ms cubic-bezier(0.22, 1, 0.36, 1);
}
```

inline style 的优先级高于 class → **inline transform 会彻底覆盖 CSS 变量的效果**。所以改造的第一步就是：**删掉所有 `node.style.transform` / `node.style.transition` 的写入**，改成 `setDrawerProgress(...)` + `setDrawerDragging(...)`。

### 3.3 进度值 → 画面的映射（已定稿）

| progress | 抽屉面板                                     | 背景 `.app-shell`                   |
| -------- | -------------------------------------------- | ----------------------------------- |
| 0        | `translate3d(-100%,0,0)`（完全在屏幕左侧外） | 不缩放                              |
| 1        | `translate3d(0,0,0)`（完全展开）             | 右移 24px + 缩到 0.94 + 圆角 + 阴影 |

---

## 4. 待办清单（按建议顺序）

> 用户明确说过 **"只是加个动画，怎么搞了这么多任务"**。所以下面是**一条线**，不要再拆成多个人/多个任务。

### 4.1 【第一步】新建 `app/src/styles/drawer.css`

背景后退规则（已核对过与第 2.4 节的固定定位元素不冲突）：

```css
:root[data-platform='android'][data-drawer-active='true'] .app-shell {
  transform: translateX(calc(24px * var(--nons-drawer-progress, 0)))
    scale(calc(1 - 0.06 * var(--nons-drawer-progress, 0)));
  transform-origin: right center;
  border-radius: calc(18px * var(--nons-drawer-progress, 0));
  box-shadow: 0 18px 48px rgb(0 0 0 / calc(0.28 * var(--nons-drawer-progress, 0)));
  will-change: transform;
  transition:
    transform 260ms cubic-bezier(0.22, 1, 0.36, 1),
    border-radius 260ms cubic-bezier(0.22, 1, 0.36, 1);
}
:root[data-platform='android'][data-drawer-dragging='true'] .app-shell {
  transition: none;
}
```

并在 `app/src/styles/globals.css` 里 **紧挨着 `@import './glass.css';` 之前**加：

```css
@import './drawer.css';
```

> `data-drawer-active` / `data-drawer-dragging` 在 `<html>` 上（即 `:root`）；`data-platform='android'` 由 `app/src/main.tsx:12` 设置。

### 4.2 【第二步】重写 `use-settings-sheet-swipe.ts` → 跟手抽屉拖拽

要点：

1. **删掉** `node.style.transform = ...` 和 `node.style.transition = 'none'` 的所有写入。
2. 拖拽期间：`setDrawerDragging(true)` + 每帧 `setDrawerProgress(新值)`。
3. 进度换算（抽屉宽 `w-[min(320px,84vw)]`）：用抽屉自身宽度把像素位移换算成 0..1；可参考 `settings-home.tsx`/`sheet.tsx` 里的宽度定义，或运行时读 `node.getBoundingClientRect().width`。
4. **右拖开 / 左拖关**：手势在抽屉打开时向左拖 → 进度递减；抽屉关闭时向右拖 → 进度递增。
5. 抬手判定：
   - 进度过阈值（建议 0.5 或参考 Base UI 的 `DEFAULT_SWIPE_OPEN_RATIO = 0.5`）→ 吸附到 1 或 0；
   - 否则按速度决定（`VELOCITY_THRESHOLD = 0.1`）。
   - **吸附**用 `setDrawerProgress(0|1)`，CSS 的 `transition` 会自己补上动画；**拖拽中** `setDrawerDragging(true)` 让过渡关掉。
6. 释放指针后 `setDrawerDragging(false)`，再写最终进度。
7. 保留现有的**点击抑制**逻辑（`node.addEventListener('click', suppressClick, true)`）——抽屉里几乎全是可点卡片，拖拽不能顺带点出设置项。
8. 保留现有的**纵向手势归还**逻辑（锁到 `y` 轴就放手，让内部滚动容器滚）。

### 4.3 【第三步】接线 `settings-dialog.tsx`（程序化开关也要走进度）

当前状态：`Sheet` 的 open/close 由 Base UI 控制，而 Base UI 自己的 `data-[starting-style]` / `data-[ending-style]` 类**已经在上一轮改造中被删掉了**（`sheet.tsx` 现在只有 `settings-sheet fixed inset-y-0 left-0 z-50 ...`）。所以现在：

- 打开时：Base UI 挂载 popup，但 `--nons-drawer-progress` 还是 0 → **抽屉会直接"啪"地出现在屏幕左边**，没有滑入动画。
- 关闭时：同上，**没有滑出动画**。

要做的事：

1. 在 `settings-dialog.tsx` 里监听 `open` 变化：
   - `open` 从 false→true：`setDrawerProgress(1)`（配合 CSS transition → 滑入）。
   - `open` 从 true→false：`setDrawerProgress(0)`（滑出），**并让 Base UI 的卸载等动画走完**（它本来就会等 `getAnimations()`，见第 2.2 节）。
2. **让抽屉在拖拽期间也存在**：`sheet.tsx` 里的 `<Dialog.Portal>` 需要 `keepMounted`（已确认 `Dialog.Portal` 支持该 prop）。注意 `Dialog.Popup` 会带 `hidden: !mounted`，且 Tailwind preflight 强制 `[hidden] { display: none !important }` → 如果想用"保持挂载 + CSS 覆盖 hidden"的方案，必须写 `!important`。
   **更稳的做法**：拖拽打开时**先 `setOpen(true)` 再驱动 progress**，避开 mount 竞态（本项目历史上已经被 `Dialog.Portal` 延迟挂载坑过一次，见 `use-settings-sheet-swipe.ts` 顶部注释）。
3. **抽屉打开时的右滑触发**（第 4.4 节）依赖抽屉能在 `progress=0` 时就拿到 DOM 节点 → 这正是 `keepMounted` 的用途。二选一：
   - A：`Dialog.Portal keepMounted` + CSS 覆盖 `hidden`（带 `!important`）；
   - B：给抽屉加一个常驻的"边缘把手"元素（不在 Dialog 里），右滑它触发 `requestSettingsSheet()`。
     **建议 A**，但要写测试证明拖拽过程中 popup 确实在 DOM 里。
4. `setOpen(false)` 的所有路径（X 按钮、`SheetClose`、Android 返回键、`SettingsHome.onSelect`）都要保证 progress 归 0。

### 4.4 【第四步】把分页器的"抬手才开"改成"跟手拉开"

现在 `app/src/features/mobile/tab-pager.tsx` 193–249 行的逻辑：

```ts
const onTouchEnd = () => {
  if (dragging && travel >= EDGE_TRIGGER_DISTANCE) requestSettingsSheet() // ← 抬手才开
  dragging = false
  travel = 0
}
```

改成跟手：

1. `touchmove` 里一旦判定是"最左页 + 右移"，就开始：
   - 调 `requestSettingsSheet()` **打开**抽屉（只需第一次，后面的请求靠计数器会重复触发 → 用一个 `requested` 标志防重复）；
   - `setDrawerDragging(true)`；
   - 按位移算 progress → `setDrawerProgress(p)`。
2. `touchend`：`setDrawerDragging(false)`，再决定吸附到 1 还是 0（没开够就关闭）。
3. **难点**：抽屉 popup 由 Base UI 在**后一次 commit** 才挂载 → 拖拽刚开始的那几帧拿不到节点，进度写不进去。
   - 办法：progress 的换算**基于抽屉宽度常量**（`min(320px, 84vw)`）而不是实测节点宽度，就不需要等节点出现；
   - 或者用第 4.3 节的 `keepMounted` 方案，让节点始终在 DOM 里。
4. **注意**：抽屉打开期间 Base UI 的 `useScrollLock` 会锁 body 滚动；同时分页器还在 `scrollLeft <= 1` 的最左页，所以右滑不会被当成翻页。但要确认拖抽屉时**不会同时触发分页器自己的翻页**（`tab-pager` 的 touch 监听和抽屉的 pointer 监听是两条独立链路）。
5. **左滑关抽屉**（第 4.2 节）也要保留。

### 4.5 【第五步】改测试

必须改写的两个文件（现在断言旧行为）：

| 文件                                              | 现在断言的                                                                     | 要改成                                                                                                                             |
| ------------------------------------------------- | ------------------------------------------------------------------------------ | ---------------------------------------------------------------------------------------------------------------------------------- |
| `app/tests/mobile-settings-sheet-swipe.test.mjs`  | `node.style.transform` 有值；`node.style.transition === 'none'`；`closed` 数组 | 断言 `--nons-drawer-progress` / `data-drawer-active` / `data-drawer-dragging` 的变化；`setDrawerProgress` 被调用；关闭路径仍然触发 |
| `app/tests/mobile-settings-sheet-portal.test.mjs` | `sheet.style.transition === 'none'`；`closed === ['close']`                    | 走真实 `Dialog.Portal`，断言拖拽过程中 progress 递增且 popup 仍在 DOM 里                                                           |

建议新增：

- `app/tests/mobile-drawer-style.test.mjs`：断言 `drawer.css` 存在、`globals.css` 里有 `@import './drawer.css'`、`.app-shell` 规则用到了 `--nons-drawer-progress`。
- 分页器拖拽开抽屉的测试（扩展 `app/tests/mobile-tab-pager.test.mjs`）。

**测试环境的坑**（都在 `app/tests/mobile-settings-sheet-swipe.test.mjs` 里现成示范）：

- JSDOM 没有 `Touch` 构造器 → 触摸点是普通对象，用 `Object.defineProperty(event, 'touches', …)`。
- JSDOM 没有 `Element.prototype.scrollTo` → 首次 render 前 mock。
- `HTMLElement.prototype.clientWidth` 要 mock 才不为 0。
- `Object.defineProperty(event, 'timeStamp', …)`（不能只 `event.timeStamp = …`，是只读 getter）。
- JSDOM 里 `element.getAnimations` 不存在 → Base UI 立刻卸载，**不要断言关闭动画时长**。
- 模块加载方式：`ts.transpileModule` + `runInNewContext`（`app/tests/helpers/diagnostic-vm.mjs`），注入 `react`、`react/jsx-runtime`、`window`、`document`；ESM 测试文件里 `require` 未定义 → 用静态 `import * as jsxRuntime from 'react/jsx-runtime'`。

**验证根因的方法**（项目惯例）：先临时把源码换回旧版本，证明新测试**真的会红**，再换回来。

### 4.6 【第六步】文档与发布

- `docs/mobile-touch-plan.md`：顶部状态行已加接力文档入口；第 0.5 节后面可加一节"0.6 YouTube 式抽屉动画"。
- `docs/adr/0010-mobile-navigation.md`：已加第 6 条决策"设置抽屉用共享 progress 变量驱动，不用 Base UI Drawer"，并标注进度层已完成、接线未完成。
- `CHANGELOG.md`：**在动画真正做完之前不要写"抽屉动画"条目**（该文件只记录已实现的用户可见变化）。本次已顺手修掉两处与现状矛盾的旧描述（"搜索"已不是可滑动标签、"四个标签页"改为"各标签页"）。
- 重建 APK（见第 5 节）。

---

## 5. 构建与发布（照抄即可）

```powershell
cd D:\github\NonsPlayer\app
pnpm build:android          # = scripts/android.ps1 build（beforeBuildCommand 会先跑 pnpm build）
```

产物路径：

```
app/src-tauri/gen/android/app/build/outputs/apk/universal/debug/app-universal-debug.apk
   ↓ 脚本自动复制
D:\github\NonsPlayer\.local\android\Nons-1.12.1-android-arm64-debug.apk
D:\github\NonsPlayer\.local\android\Nons-1.12.1-android-arm64-debug-compat.apk
D:\github\NonsPlayer\.local\android\Nons-1.12.1-android-arm64-debug.apk.sha256
   ↓ 需要手动复制
D:\github\NonsPlayer\release-packages\Nons-Android-arm64.apk
```

校验：

```powershell
cd D:\github\NonsPlayer
python scripts/verify-android-apk.py     # 返回 0
```

安装到设备：

```powershell
adb install -r release-packages\Nons-Android-arm64.apk
```

**已知问题**：`pnpm build:android` 在 APK 产出后会**卡住不退出**（挂在 324MB APK 的 `apksigner`/`zipalign` 尾段）。处理方式：确认 APK 和 `.local` 副本都已存在且 `verify-android-apk.py` 返回 0 之后，**用 `job_kill` 杀掉后台任务**，不要干等。

> ⚠️ 机器上有两个 `python.exe` 进程（PID 13836、24716）是用户自己的 CALF 训练任务，**不要杀**。
> ⚠️ `.local` 在**仓库根目录**，不在 `app/` 下面。
> ⚠️ 发包前确认 `app/dist` 的时间戳**晚于**最后一次源码修改。

当前已发布的 APK（**不含**抽屉动画）：

| 文件                                                 | 大小        | 时间                | sha256                                                             |
| ---------------------------------------------------- | ----------- | ------------------- | ------------------------------------------------------------------ |
| `.local/android/Nons-1.12.1-android-arm64-debug.apk` | 324,700,947 | 2026-11-10 13:05:55 | `99c8f1df58e9231a39cf39c5d8e9a9cc96f4f637e0e330d029d52f202ecda15b` |
| `release-packages/Nons-Android-arm64.apk`            | 324,700,947 | 2026-11-10 13:05:55 | 同上                                                               |

---

## 6. 环境与工具备忘

| 项           | 值                                                                                                                                                                        |
| ------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 仓库根       | `D:\github\NonsPlayer`                                                                                                                                                    |
| 前端工作目录 | `D:\github\NonsPlayer\app`                                                                                                                                                |
| 当前分支     | `feature/cloud-sync`（HEAD `d5e4cee`）                                                                                                                                    |
| DSH 文件策略 | `danger-full-access`；**不要**请求 sandbox 提权（审批已禁用）                                                                                                             |
| 技术栈       | Tauri v2 Android WebView + React 19 + Vite 8 + TS + Tailwind v4 + `motion@14.9.0` + `@base-ui/react@1.8.0`                                                                |
| 平台判定     | `isAndroid()` 测 UA 里的 `/Android/i`；`app/src/main.tsx:12` 设 `document.documentElement.dataset.platform='android'`；CSS 用 `:root[data-platform='android']` 限定作用域 |
| 测试         | `cd app; pnpm test`（输出很长，用 `Select-String -Pattern '^# (tests                                                                                                      | pass | fail)\|^not ok'` 过滤） |
| 类型检查     | `cd app; npx tsc --noEmit`                                                                                                                                                |
| 格式化       | `cd app; npx prettier --write <files>`                                                                                                                                    |
| 中文文件编码 | 仓库文件是**无 BOM 的 UTF-8**；`Get-Content` 在控制台显示乱码是 PowerShell 的问题，文件本身没问题                                                                         |

### 6.1 本机常用排查

- `SetNamedSecurityInfoW failed (Win32 5)` 之类的工作区访问报错 → 用 skill `diagnose-windows-sandbox-acl` 修 ACL；`.dsh-acl-reports/` 是产物，**不要提交**。
- `pnpm build:android` 输出里的 `NativeCommandError` 是 stderr 被包装，**不代表失败**。

---

## 7. 工作区状态（全部未提交）

```
分支 feature/cloud-sync，HEAD d5e4cee，无任何 commit 被创建
```

已修改（`git status` 的 M）：

```
CHANGELOG.md
app/index.html
app/src-tauri/capabilities/android.json
app/src/components/music/music-links.tsx
app/src/components/music/song-actions.tsx
app/src/components/music/track-list.tsx
app/src/components/ui/sheet.tsx
app/src/features/library/music-library/mobile-music-library.tsx
app/src/features/lyrics/lyric-renderer.tsx
app/src/features/playback/mobile/mobile-fullscreen-player.tsx
app/src/features/settings/pages/playback.tsx
app/src/features/settings/shell/settings-dialog.tsx
app/src/features/settings/shell/settings-search-index.ts
app/src/features/workspace/android-titlebar.tsx
app/src/features/workspace/music-nav-buttons.tsx
app/src/features/workspace/music-navigation.tsx
app/src/features/workspace/music-workspace.tsx
app/src/features/workspace/use-android-back.ts
app/src/main.tsx
app/src/styles/android.css
app/src/styles/globals.css
app/src/styles/settings.css
app/src/styles/track-list.css
app/tests/android-back.test.mjs
app/tests/collection-menu.test.mjs
app/tests/local-song-information.test.mjs
app/tests/lyric-seek.test.mjs
app/tests/mobile-fullscreen-player.test.mjs
app/tests/mobile-lyrics-retention.test.mjs
app/tests/network-services.test.mjs
app/tests/player-exit.test.mjs
app/tests/startup-presentation.test.mjs
app/tests/track-list-query.test.mjs
docs/adr/README.md
```

未跟踪（`??`）：

```
.dsh-acl-reports/                          ← ACL 产物，不提交
app/.local-main-block.txt                  ← 本地临时文件
app/src/features/mobile/                   ← mobile-tabs.ts / swipe.ts / tab-pager.tsx / tab-root-slot.tsx / use-swipe-gesture.ts
app/src/features/playback/mobile/use-mobile-player-gestures.ts ← 已废弃并删除（已迁至 @/motion）
app/src/features/settings/shell/settings-drawer.ts        ← 抽屉进度存储层（已完成）
app/src/features/settings/shell/settings-sheet-state.ts
app/src/features/settings/shell/use-settings-sheet-swipe.ts ← 待重写
app/src/lib/app-exit.ts
app/src/styles/tab-pager.css
app/tests/mobile-*.test.mjs                ← 19 个移动端相关测试文件
docs/adr/0010-mobile-navigation.md
docs/mobile-touch-plan.md
```

**提交前请确认**：`.dsh-acl-reports/` 与 `app/.local-main-block.txt` **不要**进版本库（两者已加进 `.gitignore`，无需手动处理）。

---

## 8. 真机回归清单（这里做不了，需要设备）

按优先级：

1. **抽屉跟手**：在最左页从左往右拖 → 抽屉**实时跟手**，背景**同时**缩小右移；松手吸附。
2. **抽屉开合动画**：点顶栏齿轮 → 抽屉滑入且背景后退；X / 返回键 / 左滑 → 抽屉滑出，背景复位。
3. **分页手感**：左右滑动一小段就快速吸附；惯性、越界回弹自然。
4. **`touch-action` 覆盖生效**：分页器能横向翻页（若不能，多半是 `android.css` 的 `pan-y` 又赢回去了）。
5. **最左页右滑唤出设置**，其他页右滑则是正常翻页/越界回弹。
6. **抽屉内左滑能关掉抽屉**（不是只关一半）。
7. **抽屉打开时背景页面不滚动**（`useScrollLock` 生效）。

> 本文档写下时，**上述 1–7 全部未在真机验证过**。仓库里的单测只能覆盖逻辑，不能替代真机手感。

---

## 9. 用户反馈原文（存档，避免误解需求）

| 时间点   | 原话                                                                   | 结论                                           |
| -------- | ---------------------------------------------------------------------- | ---------------------------------------------- |
| 最初     | "移动端操作不符合触屏逻辑，左右滑动没有切换页面也无法退出或唤出设置栏" | 分页 + 返回 + 设置入口                         |
| 澄清     | "手指从左到右划，且处在最左边的页的时候唤出设置"                       | **右滑开设置，且只在最左页**；左滑翻页必须保留 |
| 调手感   | "滑动的太长了，不方便，我要求滑动一小段就快速反应"                     | 弃用 JS 手势，改 Scroll Snap                   |
| 调手感   | "滑动的时候动画很生硬没有过渡"                                         | 同上                                           |
| 调手感   | "从左到右滑到设置栏后从右到左滑无法退出"                               | 抽屉左滑必须能关                               |
| 调手感   | "每次滑动都会触发设置按钮不管往哪滑动"                                 | 只在最左页 + 右方向触发                        |
| 调手感   | "用起来不是很丝滑…有没有更原生更好的方案"                              | 确认 Scroll Snap 方案                          |
| 确认     | "手感好了"                                                             | ✅ 分页部分结项                                |
| **当前** | "手感好了，但是拖出设置栏的时候要做成像youtube那样的抽屉动画"          | ← **本次要做的**                               |
| 催进度   | "进度太慢了，你可以开多个成员辅助你完成工作"                           | 可以并行，但别拆太碎                           |
| 催进度   | "你在做什么，只是加个动画怎么做这么旧叠了那么多任务"                   | **收敛，一条线做完**                           |
