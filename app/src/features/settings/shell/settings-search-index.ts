import { isAndroid, isWindows } from '@/lib/platform'
import { getShortcutStatus, shortcutActions } from '@/features/playback/shortcuts/shortcuts'
import { getAutostartEnabled } from '@/features/settings/general/autostart-status'
import type { SettingsSection } from './settings-sections'

export interface SettingsSearchItem {
  id: string
  section: SettingsSection
  title: string
  path: string
  keywords?: string
}

type SearchGroup = {
  section: SettingsSection
  path: string
  items: [id: string, title: string, keywords?: string][]
}

const groups: SearchGroup[] = [
  {
    section: 'general',
    path: '常规 / 窗口与启动',
    items: [
      ['close-behavior', '关闭主面板时', '未定 询问 记住 最小化 托盘 退出'],
      ['background-webview-release', '后台释放 WebView', '后台 内存 释放 隐藏 最小化 插件 窗口'],
      ['autostart', '开机自启', '登录 启动'],
      ['silent-startup', '静默启动', '开机 登录 自启 隐藏 主窗口 托盘']
    ]
  },
  {
    section: 'general',
    path: '常规 / 隐私与统计',
    items: [['telemetry', '匿名使用统计', '遥测 隐私']]
  },
  {
    section: 'general',
    path: '常规 / 通知',
    items: [['favorite-notification', '收藏通知', '收藏 取消收藏 系统通知 桌面通知 封面 歌曲']]
  },
  {
    section: 'personalization',
    path: '个性化 / 外观',
    items: [
      ['theme', '界面主题', '浅色 深色 自动'],
      ['glass-effect', '毛玻璃效果', '模糊 透明 背景 GPU backdrop'],
      ['app-font', '应用字体', '字型'],
      ['interface-density', '界面密度', '紧凑式 标准式 留白 行高']
    ]
  },
  {
    section: 'personalization',
    path: '个性化 / 播放器外观',
    items: [['playback-bar', '播放栏', '折叠式 常驻式 关闭 播放器样式']]
  },
  {
    section: 'personalization',
    path: '个性化 / 任务栏',
    items: [['taskbar-cover', '任务栏封面', '缩略图 悬停 当前歌曲 封面']]
  },
  {
    section: 'playback',
    path: '播放 / 输出设备',
    items: [
      ['output-device', '输出设备', '扬声器 耳机 声卡 系统默认'],
      ['output-exclusive', 'WASAPI 独占模式', '独占 绕过 混音器 采样率 DAC 音频']
    ]
  },
  {
    section: 'playback',
    path: '播放 / 播放控制',
    items: [
      ['autoplay', '自动播放', '进入 Nons 启动 当前音乐 继续播放'],
      ['quality-preference', '音质偏好', '标准 较高 极高 无损 Hi-Res 流媒体'],
      ['quality-downgrade', '允许音质降级', '不可用'],
      ['playback-fades', '播放/暂停渐变', '淡入 淡出 过渡'],
      ['crossfade', '交叉淡入淡出', '自动切歌 重叠 过渡'],
      ['playback-loudness', '响度均衡', '音量均衡 ReplayGain LUFS 单曲 专辑']
    ]
  },
  {
    section: 'equalizer',
    path: '均衡器与音效',
    items: [
      [
        'playback-equalizer',
        '10 段图形均衡器',
        'EQ 均衡器 音效 前置增益 Preamp 预设 原声 流行 摇滚 爵士 古典 电子 人声 低音 高音 自定义'
      ],
      ['playback-limiter', '峰值限制器', 'Limiter 防爆音 削波 限制上限']
    ]
  },
  {
    section: 'playback',
    path: '播放 / 歌曲操作',
    items: [
      ['track-double-click-action', '双击播放行为', '歌曲 加入下一曲 立即播放'],
      ['track-double-click-scope', '双击播放范围', '歌曲 播放此队列 当前列表 仅播放这一首 单曲']
    ]
  },
  {
    section: 'network-services',
    path: '网络与服务 / 开放 API',
    items: [
      ['open-api-enabled', '启用开放 API', 'HTTP WebSocket 外部应用 控制 播放'],
      ['open-api-docs', '协议文档', 'API 接口 文档'],
      ['open-api-port', '监听端口', '端口 46321'],
      ['open-api-lan', '允许局域网访问', '局域网 LAN 同一网络 设备']
    ]
  },
  {
    section: 'download',
    path: '下载与缓存',
    items: [
      ['download-directory', '下载目录', '保存位置 选择位置 打开目录 本地音乐库 索引'],
      ['download-filename-format', '文件名格式', '命名 歌曲名 歌手 艺术家 分隔符'],
      ['download-quality', '下载音质', '标准 较高 极高 无损 Hi-Res'],
      ['mv-save-enabled', '保存在线 MV', 'MV 视频 离线 保存 下载'],
      ['mv-save-directory', 'MV 保存目录', 'mvs 视频 位置 打开']
    ]
  },
  {
    section: 'shortcuts',
    path: '快捷键 / 应用内快捷键',
    items: [
      ['shortcut-app-toggle', '播放/暂停音乐', 'Space 空格'],
      ['shortcut-app-search', '快捷搜索歌曲', 'Ctrl F Command 查找'],
      ['shortcut-app-fullscreen', '切换全屏', 'F 全屏播放器 Esc 退出']
    ]
  },
  {
    section: 'shortcuts',
    path: '快捷键 / 全局快捷键',
    items: [['global-shortcuts', '启用全局快捷键', '后台 组合键']]
  },
  {
    section: 'lyrics',
    path: '歌词 / 歌词显示',
    items: [
      ['lyrics-font', '歌词字体', '翻译 发音'],
      ['lyrics-font-weight', '歌词字重', '粗细 滑块 100 400 900'],
      ['lyrics-font-size', '字体大小', '缩放 字号 大小 比例'],
      ['lyrics-offset', '歌词偏移', '毫秒 提前 延迟 时间轴'],
      [
        'lyrics-background-renderer',
        '渲染器',
        'AMLL 背景 网格渐变 网格 Pixi Isolation Titanium 流沙 模糊封面 blur'
      ],
      ['lyrics-background-static', '静态模式', '静止 不动 停止流动 背景'],
      ['lyrics-background-speed', '背景流速', '流动 动态 静止 速度'],
      ['lyrics-auto-blur', '歌词自动模糊', '模糊 清晰 AMLL blur']
    ]
  },
  {
    section: 'lyrics',
    path: '歌词 / 桌面歌词',
    items: [
      ['lyrics-desktop', '启用桌面歌词', '置顶 独立窗口 鼠标穿透'],
      ['lyrics-desktop-font-size', '字体大小', '字号 缩放 比例 大小'],
      ['lyrics-desktop-font-weight', '字重', '粗细 滑块'],
      ['lyrics-desktop-double-line', '双行显示', '翻译 注音 第二行 辅助行'],
      ['lyrics-desktop-translation', '显示翻译', '译文'],
      ['lyrics-desktop-pronunciation', '显示注音', '发音 音译'],
      ['lyrics-desktop-sung-color', '已唱部分颜色', '高亮 颜色 逐字']
    ]
  },
  {
    section: 'lyrics',
    path: '歌词 / 来源',
    items: [
      ['lyrics-amll', 'AMLL DB', '歌词 逐字 TTML'],
      ['lyrics-qq', 'QQ 音乐', '歌词 匹配 网易云']
    ]
  },
  {
    section: 'local-library',
    path: '本地媒体库',
    items: [
      ['local-lyrics-source', '来源', '歌词 本地 在线 TTML LRC 内嵌 翻译 发音 _trans _roma'],
      ['local-covers', '显示本地歌曲封面', '图片 内嵌'],
      ['artist-separators', '艺术家分隔符', '歌手 拆分 标签'],
      ['music-folders', '音乐文件夹', '目录 扫描 导入'],
      ['local-cover-rebuild', '重建本地封面', '图片 专辑 提取 修复 占位图']
    ]
  },
  {
    section: 'download',
    path: '下载与缓存 / 歌曲缓存',
    items: [
      ['song-cache-enabled', '缓存在线歌曲', '播放 缓存 歌曲 磁盘'],
      ['song-cache-limit', '歌曲缓存大小上限', '容量 MB 4GB 清理 淘汰'],
      ['song-cache-cleanup', '歌曲缓存占用与清理', '清空 删除 刷新 容量']
    ]
  },
  {
    section: 'download',
    path: '下载与缓存 / 歌词缓存',
    items: [
      ['local-cache-enabled', '保存歌词缓存', '歌词 离线 缓存'],
      ['cache-limit', '歌词缓存大小上限', '容量 MB 清理'],
      ['cache-cleanup', '歌词缓存占用与清理', '清空 删除 刷新 容量']
    ]
  },
  {
    section: 'download',
    path: '下载与缓存 / 其它缓存',
    items: [
      ['other-cache-covers', '在线封面', '图片 缓存 占用 清理'],
      ['other-cache-queries', '查询与展示结果', '缓存 音乐库 预览 占用 清理'],
      ['other-cache-collections', '在线歌单曲目列表', '缓存 track 本地 占用 清理'],
      ['other-cache-metadata', '歌曲信息', '缓存 插件 元数据 占用 清理'],
      ['other-cache-loudness', '响度分析缓存', '响度 均衡 ReplayGain LUFS 占用 清理'],
      ['other-cache-compiled', '插件编译缓存', 'WASM 适配器 占用 清理']
    ]
  },
  {
    section: 'logs',
    path: '系统 / 日志',
    items: [
      ['logs-live', '实时日志', '最新 滚动 实时 输出'],
      ['logs-management', '运行日志', '日志 文件夹 目录 打开 占用 清理'],
      ['logs-list', '日志文件', '日志 列表 文件名 大小 修改时间 复制']
    ]
  },
  {
    section: 'about',
    path: '关于',
    items: [
      ['app-version', '版本号', '版本 Nons'],
      ['app-updates', '版本更新', '升级 下载 更新'],
      ['license', '开源许可', 'GPL 协议'],
      ['repository', 'GitHub 仓库', '源码 Issue 反馈'],
      ['contact', '联系我们', '社群 QQ 群 反馈 交流']
    ]
  },
  {
    section: 'about',
    path: '关于 / 版本更新',
    items: [
      ['update-auto-check', '自动检查', '自动更新'],
      ['update-check', '检查更新', '升级 下载']
    ]
  },
  {
    section: 'about',
    path: '关于 / 特别鸣谢',
    items: [
      ['thanks-qier222/YesPlayMusic', 'YesPlayMusic'],
      ['thanks-SPlayer-Dev/SPlayer', 'SPlayer'],
      ['thanks-Ferry-200/coriander_player', 'coriander_player'],
      ['thanks-amll-dev/applemusic-like-lyrics', 'Apple Music-like Lyrics'],
      ['thanks-SPlayer-Dev/ncm-api-rs', 'ncm-api-rs']
    ]
  }
]

const desktopOnly = new Set([
  'close-behavior',
  'autostart',
  'silent-startup',
  'favorite-notification',
  'playback-bar',
  'taskbar-cover',
  'interface-density',
  'open-api-enabled',
  'open-api-docs',
  'open-api-port',
  'open-api-lan',
  'lyrics-font',
  'lyrics-desktop',
  'lyrics-desktop-font-size',
  'lyrics-desktop-font-weight',
  'lyrics-desktop-double-line',
  'lyrics-desktop-translation',
  'lyrics-desktop-pronunciation',
  'lyrics-desktop-sung-color',
  // A finger has no double click; the mobile list plays the row on a single tap.
  'track-double-click-action',
  'track-double-click-scope'
])
const windowsOnly = new Set(['taskbar-cover'])

function platformUpdateItem(item: SettingsSearchItem): SettingsSearchItem {
  if (!isAndroid()) return item
  if (item.id === 'app-updates') {
    return { ...item, title: '自动更新', keywords: '版本 升级 下载 更新' }
  }
  if (item.id === 'update-auto-check') {
    return { ...item, title: '自动检查', path: '关于 / 自动更新' }
  }
  if (item.id === 'update-check') return { ...item, path: '关于 / 自动更新' }
  return item
}

export function getSettingsSearchItems(): SettingsSearchItem[] {
  const items = groups
    .flatMap(({ section, path, items }) =>
      items.map(([id, title, keywords]) => ({ id, section, title, path, keywords }))
    )
    .map(platformUpdateItem)
    .filter(({ id }) => !isAndroid() || !desktopOnly.has(id))
    .filter(({ id }) => isWindows() || !windowsOnly.has(id))
    .filter(({ id }) => id !== 'silent-startup' || getAutostartEnabled())
  if (getShortcutStatus().settings.enabled) {
    items.push(
      ...shortcutActions.map(([action, title]) => ({
        id: `shortcut-global-${action}`,
        section: 'shortcuts' as const,
        title,
        path: '快捷键 / 全局快捷键',
        keywords: '后台 快捷键 组合键'
      }))
    )
  }
  if (import.meta.env.DEV) {
    items.push({
      id: 'devtools',
      section: 'about',
      title: '开发者工具',
      path: '关于',
      keywords: '调试 控制台'
    })
  }
  return items
}
