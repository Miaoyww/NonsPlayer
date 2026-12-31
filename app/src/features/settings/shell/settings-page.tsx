import { useRef, useState } from 'react'
import { motion } from 'motion/react'
import { MusicPage } from '@/components/music/music-page'
import { NonsAccountCard } from '@/features/account/nons-account-card'
import { useMusicNavigation } from '@/features/workspace/music-navigation'
import { isAndroid } from '@/lib/platform'
import { cn } from '@/lib/utils'
import { useMotionPolicy } from '@/motion'
import { useTheme } from '../appearance/use-theme'
import { SettingsContent } from './settings-content'
import { SettingsHome } from './settings-home'
import { SettingsSearch } from './settings-search'
import { SettingsSearchDestination, type SettingsSearchTarget } from './settings-search-destination'
import { settingsSections, type SettingsSection } from './settings-sections'
import { version } from '../../../../package.json'

const desktopNavGroups: { label: string; sections: SettingsSection[] }[] = [
  { label: '基础', sections: ['general', 'personalization', 'shortcuts'] },
  { label: '播放', sections: ['playback', 'equalizer'] },
  { label: '体验', sections: ['lyrics', 'local-library', 'download'] },
  { label: '扩展', sections: ['adapters', 'plugins'] },
  { label: '系统', sections: ['network-services', 'logs', 'about'] }
]

const desktopSectionIds = new Set<SettingsSection>(
  desktopNavGroups.flatMap((group) => group.sections)
)

function MobileSettingsPage() {
  const { page, navigate } = useMusicNavigation()
  const [theme, setTheme] = useTheme()
  const [sectionId, ...sectionParts] = page.query.split('/')
  const detailId = sectionParts.join('/') || undefined
  const section = settingsSections.find(
    (item) =>
      item.id === sectionId &&
      !(isAndroid() && ['shortcuts', 'network-services', 'plugins'].includes(item.id))
  )
  return (
    <MusicPage
      className={`mobile-settings-page ${section ? 'mobile-settings-detail' : 'mobile-settings-home'}`}
      aria-label={section?.label ?? '设置'}
    >
      {section ? (
        <SettingsContent
          section={section.id}
          theme={theme}
          onThemeChange={setTheme}
          pluginId={section.id === 'plugins' ? detailId : undefined}
          adapterSource={section.id === 'adapters' ? detailId : undefined}
        />
      ) : (
        <SettingsHome
          onSelect={(query) =>
            query === 'accounts' ? navigate('accounts') : navigate('settings', query)
          }
          onRecognize={() => navigate('recognize')}
        />
      )}
    </MusicPage>
  )
}

function DesktopSettingsPage() {
  const { page, navigate } = useMusicNavigation()
  const [theme, setTheme] = useTheme()
  const { mode: motionMode } = useMotionPolicy()
  const reducedMotion = motionMode === 'off'
  const [searchTarget, setSearchTarget] = useState<SettingsSearchTarget>()
  const searchRequest = useRef(0)
  const mainScrollRef = useRef<HTMLDivElement>(null)
  const [rawSectionId, ...sectionParts] = page.query.split('/')
  const detailId = sectionParts.join('/') || undefined
  const activeSection =
    settingsSections.find((item) => item.id === rawSectionId && desktopSectionIds.has(item.id)) ??
    settingsSections.find((item) => item.id === 'general')!
  const pluginId = activeSection.id === 'plugins' ? detailId : undefined
  const adapterSource = activeSection.id === 'adapters' ? detailId : undefined

  const selectSection = (sectionId: SettingsSection) => {
    setSearchTarget(undefined)
    if (mainScrollRef.current) mainScrollRef.current.scrollTop = 0
    if (page.query !== sectionId) navigate('settings', sectionId)
  }

  return (
    <MusicPage className="desktop-settings-page" aria-label={activeSection.label}>
      <div className="settings-layout">
        <aside className="settings-rail" aria-label="设置导航">
          <div className="settings-rail-header">
            <div className="settings-rail-account">
              <NonsAccountCard onClick={() => navigate('accounts')} />
            </div>
            <SettingsSearch
              className="h-[34px] rounded-[10px] border-0 bg-muted shadow-none focus-within:ring-2 focus-within:ring-ring/60"
              onSelect={(item) => {
                setSearchTarget({ ...item, request: ++searchRequest.current })
                if (activeSection.id !== item.section || pluginId || adapterSource) {
                  navigate('settings', item.section)
                }
              }}
            />
          </div>
          <nav aria-label="设置分类" className="settings-rail-nav">
            {desktopNavGroups.map((group) => (
              <div key={group.label} className="settings-rail-group">
                <div className="settings-rail-group-label">{group.label}</div>
                {group.sections.map((sectionId) => {
                  const meta = settingsSections.find((item) => item.id === sectionId)!
                  const Icon = meta.icon
                  const selected = activeSection.id === sectionId
                  return (
                    <button
                      key={sectionId}
                      type="button"
                      className={cn('settings-rail-item', selected && 'is-active')}
                      aria-current={selected ? 'page' : undefined}
                      onClick={() => selectSection(sectionId)}
                    >
                      <Icon className="size-4 shrink-0" aria-hidden="true" />
                      <span className="truncate">{meta.label}</span>
                    </button>
                  )
                })}
              </div>
            ))}
          </nav>
          <footer className="settings-rail-footer">
            <span>Nons</span>
            <span className="tabular-nums">v{version}</span>
          </footer>
        </aside>
        <div ref={mainScrollRef} className="settings-main">
          <motion.div
            key={activeSection.id}
            className="settings-content"
            initial={{ opacity: reducedMotion ? 1 : 0, y: reducedMotion ? 0 : 6 }}
            animate={{ opacity: 1, y: 0 }}
            transition={{ duration: 0.16 }}
          >
            <SettingsSearchDestination
              target={searchTarget?.section === activeSection.id ? searchTarget : undefined}
            >
              <SettingsContent
                section={activeSection.id}
                theme={theme}
                onThemeChange={setTheme}
                pluginId={pluginId}
                adapterSource={adapterSource}
              />
            </SettingsSearchDestination>
          </motion.div>
        </div>
      </div>
    </MusicPage>
  )
}

export default function SettingsPage() {
  return isAndroid() ? <MobileSettingsPage /> : <DesktopSettingsPage />
}
