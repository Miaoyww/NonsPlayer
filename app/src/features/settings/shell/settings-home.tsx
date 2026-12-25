import { memo } from 'react'
import { ChevronRight, Download, Mic } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { NonsAccountCard } from '@/features/account/nons-account-card'
import { useDownloads } from '@/features/downloads/download-provider'
import { settingsSections } from './settings-sections'
import { isAndroid } from '@/lib/platform'

export const SettingsHome = memo(function SettingsHome({
  onSelect,
  onRecognize
}: {
  onSelect: (query?: string) => void
  onRecognize?: () => void
}) {
  const android = isAndroid()
  const downloads = useDownloads()
  const activeDownloads = downloads.tasks.filter(
    (task) => task.state === 'waiting' || task.state === 'running'
  ).length
  const card = ({ id, label, icon: Icon }: (typeof settingsSections)[number]) => (
    <Button
      key={id}
      variant="secondary"
      className="mobile-settings-category"
      onClick={() => onSelect(id)}
    >
      <Icon aria-hidden="true" />
      <span className="flex-1 text-left">{label}</span>
      <ChevronRight aria-hidden="true" />
    </Button>
  )
  return (
    <div className="settings-home-content">
      <div className="settings-home-scroll">
        <section className="settings-home-group" aria-label="账号">
          <h2 className="settings-home-heading">账号</h2>
          <NonsAccountCard onClick={() => onSelect('nons-account')} />
        </section>
        <section className="settings-home-group" aria-label="一般设置">
          <h2 className="settings-home-heading">一般设置</h2>
          <nav aria-label="设置分类" className="mobile-settings-categories">
            {settingsSections
              .filter(
                (item) =>
                  item.id !== 'nons-account' &&
                  item.id !== 'plugins' &&
                  item.id !== 'download-manager' &&
                  (android || item.id !== 'about') &&
                  !(isAndroid() && ['shortcuts', 'network-services'].includes(item.id))
              )
              .map(card)}
          </nav>
        </section>
      </div>
      <nav aria-label={android ? '听歌识曲与下载' : '关于与下载'} className="settings-home-footer">
        {android ? (
          <Button
            key="recognize"
            variant="secondary"
            className="mobile-settings-category"
            onClick={() => onRecognize?.()}
          >
            <Mic aria-hidden="true" />
            <span className="flex-1 text-left">听歌识曲</span>
            <ChevronRight aria-hidden="true" />
          </Button>
        ) : (
          card(settingsSections.find((item) => item.id === 'about')!)
        )}
        <Button
          key="download-manager"
          variant="secondary"
          className="mobile-settings-category"
          onClick={() => onSelect('download-manager')}
        >
          <Download aria-hidden="true" />
          <span className="flex-1 text-left">
            下载{activeDownloads > 0 ? `（${activeDownloads}）` : ''}
          </span>
          <ChevronRight aria-hidden="true" />
        </Button>
      </nav>
    </div>
  )
})
