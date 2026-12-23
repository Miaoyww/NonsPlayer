import { ChevronRight } from 'lucide-react'
import { useEffect, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { Cover } from '@/components/music/cover'
import { MusicPage, MusicPageHeader } from '@/components/music/music-page'
import { useEntityDetail } from '@/features/library/shared/music-entities'
import type { CoverInput } from '@/features/music/types'
import { nativeCall, type MusicCredit } from '@/lib/player'
import { reportCaughtError } from '@/lib/diagnostics'
import { useMusicNavigation, type MusicCollection } from '@/features/workspace/music-navigation'

function ArtistChoiceCard({
  name,
  cover,
  navigable = true,
  onOpen
}: {
  name: string
  cover?: CoverInput
  navigable?: boolean
  onOpen?: () => void
}) {
  return (
    <button type="button" className="artist-choice-item" disabled={!navigable} onClick={onOpen}>
      <Cover cover={cover} className="artist-choice-avatar" />
      <span className="artist-choice-name">{name}</span>
      {navigable && <ChevronRight className="artist-choice-arrow" aria-hidden="true" />}
    </button>
  )
}

function OnlineArtistChoiceItem({
  artist,
  onOpen
}: {
  artist: MusicCredit
  onOpen: (cover?: CoverInput) => void
}) {
  const reference = artist.reference!
  const { detail } = useEntityDetail(
    {
      id: reference.id,
      reference,
      kind: 'artist',
      name: artist.name,
      cover: '',
      subtitle: '',
      trackCount: 0
    },
    0
  )
  const cover = detail?.item.cover
  return <ArtistChoiceCard name={artist.name} cover={cover} onOpen={() => onOpen(cover)} />
}

function LocalArtistChoiceItem({
  name,
  onOpen
}: {
  name: string
  onOpen: (cover?: CoverInput) => void
}) {
  const [cover, setCover] = useState<CoverInput>()
  useEffect(() => {
    if (!isTauri()) return
    let disposed = false
    void nativeCall<{ cover: CoverInput }>('local_entity_detail', { kind: 'artist', id: name })
      .then((item) => {
        if (!disposed) setCover(item.cover)
      })
      .catch((cause) => {
        reportCaughtError('app/src/features/library/artist/artist-choice-page.tsx', cause)
      })
    return () => {
      disposed = true
    }
  }, [name])
  return <ArtistChoiceCard name={name} cover={cover} onOpen={() => onOpen(cover)} />
}

export default function ArtistChoicePage({ collection }: { collection: MusicCollection }) {
  const { navigate } = useMusicNavigation()
  const local = collection.localId !== undefined
  const artists = collection.artists ?? []
  return (
    <MusicPage aria-label="选择艺术家">
      <MusicPageHeader title="选择要查看的艺术家" />
      <div className="artist-choice-list">
        {artists.map((artist, index) => {
          const reference = artist.reference ?? null
          const key = `${reference?.source ?? 'local'}:${reference?.id ?? artist.name}:${index}`
          if (local)
            return (
              <LocalArtistChoiceItem
                key={key}
                name={artist.name}
                onOpen={(cover) =>
                  navigate('local-artist', '', {
                    id: 0,
                    localId: artist.name,
                    reference: null,
                    kind: 'artist',
                    name: artist.name,
                    cover: cover ?? '',
                    subtitle: '',
                    trackCount: 0
                  })
                }
              />
            )
          if (reference)
            return (
              <OnlineArtistChoiceItem
                key={key}
                artist={artist}
                onOpen={(cover) =>
                  navigate('artist', '', {
                    id: reference.id,
                    reference,
                    kind: 'artist',
                    name: artist.name,
                    cover: cover ?? '',
                    subtitle: '',
                    trackCount: 0
                  })
                }
              />
            )
          return <ArtistChoiceCard key={key} name={artist.name} navigable={false} />
        })}
        {!artists.length && <p className="artist-choice-empty">没有可查看的艺术家。</p>}
      </div>
    </MusicPage>
  )
}
