import {
  AudioLines,
  Blocks,
  Download,
  FolderCog,
  Globe2,
  Info,
  Keyboard,
  LayoutGrid,
  Mic2,
  ScrollText,
  Settings,
  SlidersHorizontal,
  Volume2
} from 'lucide-react'

export const settingsSections = [
  {
    id: 'general',
    label: '常规',
    description: '调整窗口与启动、引导和隐私统计。',
    icon: Settings
  },
  {
    id: 'personalization',
    label: '个性化',
    description: '调整主题、字体、播放栏与界面密度。',
    icon: SlidersHorizontal
  },
  {
    id: 'playback',
    label: '播放',
    description: '调整播放控制、歌曲操作与输出设备。',
    icon: Volume2
  },
  {
    id: 'equalizer',
    label: '均衡器与音效',
    description: '调整 10 段图形均衡器、预设、前置增益与峰值限制器。',
    icon: AudioLines
  },
  {
    id: 'network-services',
    label: '网络与服务',
    description: '控制开放 API 与局域网访问。',
    icon: Globe2
  },
  {
    id: 'download-manager',
    label: '下载管理',
    description: '查看和管理歌曲下载任务。',
    icon: Download
  },
  {
    id: 'download',
    label: '下载与缓存',
    description: '管理下载、MV 保存与缓存。',
    icon: Download
  },
  { id: 'shortcuts', label: '快捷键', description: '配置播放快捷键。', icon: Keyboard },
  { id: 'lyrics', label: '歌词', description: '调整歌词显示与来源。', icon: Mic2 },
  {
    id: 'local-library',
    label: '本地媒体库',
    description: '管理本地歌曲、封面、艺术家分隔符与音乐文件夹。',
    icon: FolderCog
  },
  { id: 'adapters', label: '适配器', description: '管理音乐来源。', icon: Blocks },
  { id: 'plugins', label: '插件', description: '管理功能插件。', icon: LayoutGrid },
  {
    id: 'logs',
    label: '日志',
    description: '查看和管理运行日志文件。',
    icon: ScrollText
  },
  { id: 'about', label: '关于', description: '了解 Nons。', icon: Info }
] as const
export type SettingsSection = (typeof settingsSections)[number]['id']
