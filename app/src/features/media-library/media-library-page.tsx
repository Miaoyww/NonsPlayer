import { useEffect, useMemo, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { Cable, Plus, RefreshCw } from 'lucide-react'
import {
  Tabs as MusicTabs,
  TabsList,
  TabsTab,
  TabsPanel
} from '@/components/animate-ui/components/base/tabs'
import { reportCaughtError } from '@/lib/diagnostics'
import { ErrorNotice } from '@/components/error-notice'
import { TextSkeleton } from '@/components/music/loading'
import { isAndroid } from '@/lib/platform'
import { nativeCall, errorText } from '@/lib/player'
import { FolderManager } from '@/features/local/folder-manager'
import { Input } from '@/components/ui/input'
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription
} from '@/components/ui/dialog'
import { MusicPage, MusicPageHeader } from '@/components/music/music-page'
import { useMusicNavigation } from '@/features/workspace/music-navigation'
import { ActionButton } from '@/components/music/action-button'
import { CreateAggregatePlaylist } from '@/features/aggregate/aggregate-page'
import { ArtistAvatarActionsProvider } from '@/features/local/artist-avatar/actions'
import { ArtistAvatarCompletionButton } from '@/features/local/artist-avatar/completion-dialog'
import { subscribeFavoriteChanges } from '@/features/music/change-events'
import { refreshMediaLibrary, type MediaLibraryTab } from './api'
import {
  providerIdentity,
  useMediaLibraryProvider,
  useMediaLibraryProviders,
  type MediaLibraryProvider
} from './providers'
import { BrowseResults, tabsFor } from './media-results'
import { MediaSearchForm, MediaSearchResults } from './media-search-results'
import { LocalEntityDetail } from './local-entity-detail'

export { MediaSearchResults } from './media-search-results'

interface Props {
  refresh: number
  importing: boolean
  onImport: () => void
  onError: (cause: unknown) => void
  onNotice: (message: string) => void
}

export default function MediaLibraryPage({
  refresh,
  importing,
  onImport,
  onError,
  onNotice
}: Props) {
  const { providers, loading: providersLoading, error: providersError } = useMediaLibraryProviders()
  const { provider, select, pending } = useMediaLibraryProvider(providers, providersLoading)
  const mobile = isAndroid()
  const { page, navigate } = useMusicNavigation()
  const [kind, setKind] = useState<MediaLibraryTab>('song')
  const [input, setInput] = useState(page.query)
  const [revision, setRevision] = useState(0)
  const [favoriteRevision, setFavoriteRevision] = useState(0)
  const [creating, setCreating] = useState(false)
  const [name, setName] = useState('')
  const [saving, setSaving] = useState(false)
  const [dialogError, setDialogError] = useState<string>()

  useEffect(() => setDialogError(undefined), [creating])
  useEffect(() => {
    setInput(page.query)
  }, [page.query])
  const tabs = useMemo(() => tabsFor(provider), [provider])
  useEffect(() => {
    if (tabs.length && !tabs.some((item) => item.value === kind)) setKind('song')
  }, [tabs, kind])
  useEffect(() => {
    if (provider?.kind !== 'adapter') return
    const source = provider.source
    return subscribeFavoriteChanges((change) => {
      if (change.source === source) setFavoriteRevision((value) => value + 1)
    })
  }, [provider])

  const initialCollection = page.view !== 'local' ? page.collection : undefined

  async function savePlaylist() {
    if (saving) return
    setSaving(true)
    setDialogError(undefined)
    try {
      const id = await nativeCall<string>('create_local_playlist', { name })
      navigate('local-playlist', '', {
        id: 0,
        localId: id,
        reference: null,
        kind: 'playlist',
        playlistType: 'local',
        name: name.trim(),
        cover: '',
        subtitle: '',
        trackCount: 0
      })
      setRevision((value) => value + 1)
      setCreating(false)
    } catch (cause) {
      reportCaughtError('app/src/features/media-library/media-library-page.tsx', cause)
      setDialogError(errorText(cause))
    } finally {
      setSaving(false)
    }
  }

  const version = refresh + revision
  const submitSearch = () => navigate('local', input.trim())
  const clearSearch = () => {
    setInput('')
    if (page.query) navigate('local')
  }
  const changeProvider = (next: MediaLibraryProvider) => {
    if (!provider || provider.key === next.key) return
    select(next)
    setKind('song')
    setInput('')
    setRevision((value) => value + 1)
    if (page.query) navigate('local')
  }
  const refreshProvider = () => {
    if (!provider) return
    refreshMediaLibrary(provider)
    setRevision((value) => value + 1)
  }

  const categoryTools =
    !page.query && provider ? (
      provider.kind === 'local' ? (
        <>
          {kind === 'artist' && (
            <ArtistAvatarCompletionButton onError={onError} onNotice={onNotice} />
          )}
          {kind === 'playlist' && (
            <>
              <ActionButton
                variant="outline"
                disabled={!isTauri()}
                onClick={() => {
                  setName('')
                  setCreating(true)
                }}
              >
                <Plus aria-hidden="true" />
                创建歌单
              </ActionButton>
              <CreateAggregatePlaylist variant="outline" onError={onError} />
            </>
          )}
        </>
      ) : (
        <ActionButton variant="ghost" disabled={!isTauri()} onClick={refreshProvider}>
          <RefreshCw aria-hidden="true" />
          刷新
        </ActionButton>
      )
    ) : null
  const showMobileTools =
    !page.query &&
    !!provider &&
    (provider.kind === 'local' ? kind === 'artist' || kind === 'playlist' : true)

  return (
    <ArtistAvatarActionsProvider onError={onError} onNotice={onNotice}>
      <MusicPage aria-label="媒体库" className="local-page media-library-page">
        {initialCollection ? (
          <LocalEntityDetail
            initialCollection={initialCollection}
            refresh={refresh}
            revision={revision}
            onError={onError}
            onNotice={onNotice}
          />
        ) : (
          <>
            <MusicPageHeader title="媒体库">
              <p>浏览本机与已连接服务器上的音乐。</p>
            </MusicPageHeader>
            {providersError && (
              <div className="mb-4">
                <ErrorNotice error={providersError} />
              </div>
            )}
            <div className="mb-4 flex flex-wrap items-center justify-between gap-3">
              <div
                role="group"
                aria-label="媒体库提供者"
                className="flex flex-wrap items-center gap-2"
              >
                {providers.map((item) => (
                  <ActionButton
                    key={item.key}
                    size="sm"
                    variant={provider?.key === item.key ? 'secondary' : 'ghost'}
                    aria-pressed={provider?.key === item.key}
                    disabled={!provider && item.key !== 'local'}
                    onClick={() => changeProvider(item)}
                  >
                    {item.name}
                  </ActionButton>
                ))}
              </div>
              <ActionButton variant="ghost" size="sm" onClick={() => navigate('accounts')}>
                <Cable aria-hidden="true" />
                管理连接
              </ActionButton>
            </div>
            {pending || !provider ? (
              <TextSkeleton />
            ) : (
              <>
                {mobile && (
                  <div className="local-folder-actions">
                    {provider.kind === 'local' && (
                      <FolderManager onImport={onImport} importing={importing} />
                    )}
                    <MediaSearchForm
                      mobile
                      value={input}
                      hasQuery={Boolean(page.query)}
                      onChange={setInput}
                      onSubmit={submitSearch}
                      onClear={clearSearch}
                    />
                  </div>
                )}
                <MusicTabs
                  className="gap-0"
                  value={kind}
                  onValueChange={(value) => {
                    setKind(value as MediaLibraryTab)
                    if (page.query) navigate('local')
                  }}
                >
                  <div
                    className="local-tabs-row"
                    data-kind={mobile ? (page.query ? 'search' : kind) : undefined}
                  >
                    <TabsList className="music-tabs" aria-label="媒体库分类">
                      {tabs.map(({ value, label, icon: Icon }) => (
                        <TabsTab key={value} value={value}>
                          <Icon aria-hidden="true" />
                          {label}
                        </TabsTab>
                      ))}
                    </TabsList>
                    {!mobile && (
                      <MediaSearchForm
                        mobile={false}
                        value={input}
                        hasQuery={Boolean(page.query)}
                        onChange={setInput}
                        onSubmit={submitSearch}
                        onClear={clearSearch}
                      />
                    )}
                    {mobile ? (
                      showMobileTools && <div className="local-tabs-tools">{categoryTools}</div>
                    ) : (
                      <div className="local-tabs-tools">
                        {categoryTools}
                        {provider.kind === 'local' && (
                          <>
                            <ActionButton
                              variant="ghost"
                              disabled={importing || !isTauri()}
                              onClick={onImport}
                            >
                              <Plus aria-hidden="true" />
                              打开文件
                            </ActionButton>
                            <FolderManager />
                          </>
                        )}
                      </div>
                    )}
                  </div>
                  {page.query ? (
                    <MediaSearchResults
                      key={`${providerIdentity(provider)}:${page.query}:${version}`}
                      provider={provider}
                      keyword={page.query}
                      refresh={version}
                      onError={onError}
                      onNotice={onNotice}
                    />
                  ) : (
                    tabs.map(({ value }) => (
                      <TabsPanel
                        key={`${providerIdentity(provider)}:${value}:${
                          value === 'favorite' ? favoriteRevision : ''
                        }`}
                        value={value}
                      >
                        <BrowseResults
                          key={`${providerIdentity(provider)}:${value}:${version}:${
                            value === 'favorite' ? favoriteRevision : ''
                          }`}
                          provider={provider}
                          kind={value}
                          keyword=""
                          refresh={value === 'favorite' ? version + favoriteRevision : version}
                          onError={onError}
                          onNotice={onNotice}
                        />
                      </TabsPanel>
                    ))
                  )}
                </MusicTabs>
              </>
            )}
          </>
        )}
        <Dialog
          open={creating}
          onOpenChange={(open) => {
            if (!open && !saving) setCreating(false)
          }}
        >
          <DialogContent>
            <DialogHeader>
              <DialogTitle>创建歌单</DialogTitle>
              <DialogDescription>给喜欢的音乐一个名字。</DialogDescription>
            </DialogHeader>
            <form
              onSubmit={(event) => {
                event.preventDefault()
                void savePlaylist()
              }}
              className="flex flex-col gap-4"
            >
              <Input
                autoFocus
                aria-label="歌单名称"
                value={name}
                maxLength={100}
                onChange={(event) => setName(event.target.value)}
              />
              {dialogError && <ErrorNotice error={dialogError} />}
              <ActionButton type="submit" disabled={saving || !name.trim()}>
                {saving ? '正在创建…' : '创建'}
              </ActionButton>
            </form>
          </DialogContent>
        </Dialog>
      </MusicPage>
    </ArtistAvatarActionsProvider>
  )
}
