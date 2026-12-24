import type { CSSProperties } from 'react'
import { ErrorNotice } from '@/components/error-notice'
import { NumberSlider } from '@/components/ui/number-slider'
import { Switch } from '@/components/ui/switch'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue
} from '@/components/ui/select'
import {
  backgroundRendererValues,
  type BackgroundRendererKind,
  defaultBackgroundSpeed,
  defaultDesktopLyricsSungColor,
  defaultLyricsFontWeight,
  defaultLyricsFontScale,
  defaultLyricsOffsetMs,
  maxLyricsFontScale,
  maxLyricsFontWeight,
  minLyricsFontScale,
  minLyricsFontWeight,
  useLyricsSettings
} from '@/features/lyrics/use-lyrics-settings'
import { useLyricSources } from '@/features/lyrics/use-lyric-sources'
import { DesktopLyricsSwitch } from '@/features/desktop-lyrics/desktop-lyrics-switch'
import { SettingsCard } from '@/features/settings/shell/settings-card'
import { FontPicker } from '@/features/settings/appearance/font-picker'
import { useFontSettings } from '@/features/settings/appearance/use-font-settings'
import { isAndroid } from '@/lib/platform'

const backgroundRendererLabels: Record<BackgroundRendererKind, string> = {
  blur: 'Blur',
  'mesh-gradient': 'Mesh Gradient',
  pixi: 'Pixi',
  isolation: 'Isolation',
  titanium: 'Titanium'
}

export function LyricsPage() {
  const android = isAndroid()
  const { fonts, setFont } = useFontSettings()
  const {
    backgroundSpeed,
    setBackgroundSpeed,
    backgroundRenderer,
    setBackgroundRenderer,
    staticBackground,
    setStaticBackground,
    lyricsOffsetMs,
    setLyricsOffsetMs,
    autoBlur,
    setAutoBlur,
    fontWeight,
    setFontWeight,
    fontScale,
    setFontScale,
    desktopLyricsFontScale,
    setDesktopLyricsFontScale,
    desktopLyricsFontWeight,
    setDesktopLyricsFontWeight,
    showDesktopLyricsDoubleLine,
    setShowDesktopLyricsDoubleLine,
    showDesktopLyricsTranslation,
    setShowDesktopLyricsTranslation,
    showDesktopLyricsPronunciation,
    setShowDesktopLyricsPronunciation,
    desktopLyricsSungColor,
    setDesktopLyricsSungColor
  } = useLyricsSettings()
  const { sources, ready, busy, error, setSources } = useLyricSources()
  return (
    <div className="flex flex-col gap-8">
      <div>
        <h2 className="text-xl font-bold">歌词设置</h2>
        <p className="mt-2 text-sm text-muted-foreground">调整歌词显示与来源。</p>
      </div>
      <section aria-labelledby="lyrics-display-heading" className="flex flex-col gap-8">
        <h3 id="lyrics-display-heading" className="text-base font-semibold">
          歌词显示
        </h3>
        <div
          className="lyrics-font-preview rounded-lg bg-muted/40 px-6 py-5"
          aria-label="歌词字体预览"
          style={
            {
              fontFamily: 'var(--nons-lyrics-font)',
              '--nons-lyrics-font-scale': String(fontScale)
            } as CSSProperties
          }
        >
          <h4 className="mb-5 text-xs font-medium text-muted-foreground">字体预览</h4>
          {[false, true].map((active) => (
            <div
              key={String(active)}
              className={`mb-5 last:mb-0 ${active ? 'text-foreground' : 'text-muted-foreground/60'}`}
            >
              <p className="leading-tight" style={{ fontWeight }}>
                我是一句歌词
              </p>
              <p className="mt-3" style={{ fontWeight, fontSize: '0.7em' }}>
                I'm the lyric
              </p>
              <p className="mt-1" style={{ fontWeight, fontSize: '0.7em' }}>
                wo shi yi ju ge ci
              </p>
            </div>
          ))}
        </div>
        <SettingsCard
          searchId="lyrics-font"
          title="歌词字体"
          description="用于歌词、翻译与发音，默认跟随应用字体。"
        >
          <FontPicker
            label="歌词字体"
            value={fonts.lyrics}
            onChange={(family) => setFont('lyrics', family)}
            defaultLabel="跟随应用字体"
          />
        </SettingsCard>
        {!android && (
          <SettingsCard
            searchId="lyrics-font-weight"
            title="歌词字重"
            description="用于歌词、翻译与发音。"
          >
            <NumberSlider
              label="歌词字重"
              min={minLyricsFontWeight}
              max={maxLyricsFontWeight}
              step={100}
              value={fontWeight}
              defaultValue={defaultLyricsFontWeight}
              showReset
              onValueChange={setFontWeight}
            />
          </SettingsCard>
        )}
        {!android && (
          <SettingsCard
            searchId="lyrics-font-size"
            title="字体大小"
            description="按当前字号缩放歌词、翻译与发音。"
          >
            <NumberSlider
              label="歌词字体大小"
              min={minLyricsFontScale}
              max={maxLyricsFontScale}
              step={0.05}
              unit="%"
              value={fontScale}
              defaultValue={defaultLyricsFontScale}
              showReset
              formatValue={(value) => String(Math.round(value * 100))}
              parseValue={(text) => Number(text) / 100}
              onValueChange={setFontScale}
            />
          </SettingsCard>
        )}
        <SettingsCard
          searchId="lyrics-offset"
          title="歌词偏移"
          description="负数提前，正数延后；单曲偏移优先于全局设置。"
        >
          <div className="flex w-60 items-center gap-2">
            <Input
              className="w-28 text-right tabular-nums"
              aria-label="歌词偏移（毫秒）"
              type="number"
              min={-60000}
              max={60000}
              step={1}
              value={lyricsOffsetMs}
              onChange={(event) => setLyricsOffsetMs(event.currentTarget.valueAsNumber)}
            />
            <span className="text-sm text-muted-foreground">毫秒</span>
            <Button
              variant="ghost"
              size="sm"
              className="ml-auto"
              onClick={() => setLyricsOffsetMs(defaultLyricsOffsetMs)}
            >
              恢复默认
            </Button>
          </div>
        </SettingsCard>
        <SettingsCard
          searchId="lyrics-background-renderer"
          title="渲染器"
          description="歌词页专辑背景的渲染方式。"
        >
          <Select
            items={backgroundRendererValues.map((value) => ({
              value,
              label: backgroundRendererLabels[value]
            }))}
            value={backgroundRenderer}
            onValueChange={(value) => {
              if ((backgroundRendererValues as readonly string[]).includes(value ?? ''))
                setBackgroundRenderer(value as BackgroundRendererKind)
            }}
          >
            <SelectTrigger aria-label="渲染器" className="min-w-40">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {backgroundRendererValues.map((value) => (
                <SelectItem key={value} value={value}>
                  {backgroundRendererLabels[value]}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </SettingsCard>
        <SettingsCard
          searchId="lyrics-background-static"
          title="静态模式"
          description="背景换图后保持静止，不随流速流动。"
        >
          <Switch
            aria-label="静态模式"
            checked={staticBackground}
            onCheckedChange={setStaticBackground}
          />
        </SettingsCard>
        {!android && (
          <SettingsCard
            searchId="lyrics-background-speed"
            title="背景流速"
            description="设为 0 停止流动，遵循系统减少动态效果设置。"
          >
            <NumberSlider
              label="背景流速"
              min={0}
              max={4}
              step={0.1}
              value={backgroundSpeed}
              defaultValue={defaultBackgroundSpeed}
              showReset
              formatValue={(value) => value.toFixed(1)}
              onValueChange={setBackgroundSpeed}
            />
          </SettingsCard>
        )}
        <SettingsCard
          searchId="lyrics-auto-blur"
          title="歌词自动模糊"
          description="自动模糊远离当前播放位置的歌词，遵循系统减少动态效果设置。"
        >
          <Switch aria-label="歌词自动模糊" checked={autoBlur} onCheckedChange={setAutoBlur} />
        </SettingsCard>
      </section>
      <section aria-labelledby="lyrics-desktop-heading" className="flex flex-col gap-8">
        <div>
          <h3 id="lyrics-desktop-heading" className="text-base font-semibold">
            桌面歌词
          </h3>
          <p className="mt-2 text-sm text-muted-foreground">
            在独立置顶窗口中显示歌词，可在原文下方显示翻译与注音；锁定后鼠标可穿透，悬停歌词窗口可解锁。
          </p>
        </div>
        <SettingsCard
          searchId="lyrics-desktop"
          title="启用桌面歌词"
          description="关闭后桌面上不再显示歌词。"
        >
          <DesktopLyricsSwitch />
        </SettingsCard>
        {!android && (
          <SettingsCard
            searchId="lyrics-desktop-font-size"
            title="字体大小"
            description="按比例调整桌面歌词字号。"
          >
            <NumberSlider
              label="桌面歌词字体大小"
              min={minLyricsFontScale}
              max={maxLyricsFontScale}
              step={0.05}
              unit="%"
              value={desktopLyricsFontScale}
              defaultValue={defaultLyricsFontScale}
              showReset
              formatValue={(value) => String(Math.round(value * 100))}
              parseValue={(text) => Number(text) / 100}
              onValueChange={setDesktopLyricsFontScale}
            />
          </SettingsCard>
        )}
        {!android && (
          <SettingsCard
            searchId="lyrics-desktop-font-weight"
            title="字重"
            description="用于歌词、翻译与注音。"
          >
            <NumberSlider
              label="桌面歌词字重"
              min={minLyricsFontWeight}
              max={maxLyricsFontWeight}
              step={100}
              value={desktopLyricsFontWeight}
              defaultValue={defaultLyricsFontWeight}
              showReset
              onValueChange={setDesktopLyricsFontWeight}
            />
          </SettingsCard>
        )}
        <SettingsCard
          searchId="lyrics-desktop-double-line"
          title="双行显示"
          description="在原文下方显示翻译与注音；关闭后仅显示原文。"
        >
          <Switch
            aria-label="桌面歌词双行显示"
            checked={showDesktopLyricsDoubleLine}
            onCheckedChange={setShowDesktopLyricsDoubleLine}
          />
        </SettingsCard>
        <SettingsCard
          searchId="lyrics-desktop-translation"
          title="显示翻译"
          description="在双行显示的第二行中显示翻译。"
        >
          <Switch
            aria-label="显示桌面歌词翻译"
            checked={showDesktopLyricsTranslation}
            onCheckedChange={setShowDesktopLyricsTranslation}
          />
        </SettingsCard>
        <SettingsCard
          searchId="lyrics-desktop-pronunciation"
          title="显示注音"
          description="在双行显示的第二行中显示注音或音译。"
        >
          <Switch
            aria-label="显示桌面歌词注音"
            checked={showDesktopLyricsPronunciation}
            onCheckedChange={setShowDesktopLyricsPronunciation}
          />
        </SettingsCard>
        <SettingsCard
          searchId="lyrics-desktop-sung-color"
          title="已唱部分颜色"
          description="已唱歌词的逐字高亮颜色。"
        >
          <div className="flex items-center gap-3">
            <Input
              type="color"
              aria-label="已唱部分颜色"
              className="h-9 w-12 cursor-pointer p-1"
              value={desktopLyricsSungColor}
              onChange={(event) => setDesktopLyricsSungColor(event.currentTarget.value)}
            />
            <output className="w-20 text-sm uppercase tabular-nums" aria-label="当前已唱部分颜色">
              {desktopLyricsSungColor}
            </output>
            <Button
              variant="ghost"
              size="sm"
              onClick={() => setDesktopLyricsSungColor(defaultDesktopLyricsSungColor)}
            >
              恢复默认
            </Button>
          </div>
        </SettingsCard>
      </section>
      <section aria-labelledby="lyrics-sources-heading" className="flex flex-col gap-8">
        <div>
          <h3 id="lyrics-sources-heading" className="text-base font-semibold">
            来源
          </h3>
          <p className="mt-2 text-sm text-muted-foreground">
            流媒体歌曲始终在线获取歌词，依次尝试 AMLL DB、QQ 音乐、网易云音乐。
          </p>
        </div>
        <SettingsCard
          searchId="lyrics-amll"
          title="AMLL DB"
          description="优先获取 TTML 逐字歌词，失败时尝试下一来源。"
        >
          <Switch
            aria-label="AMLL DB"
            checked={sources.amll}
            disabled={!ready || busy}
            onCheckedChange={(checked) => void setSources({ ...sources, amll: checked })}
          />
        </SettingsCard>
        <SettingsCard
          searchId="lyrics-qq"
          title="QQ 音乐"
          description="匹配歌曲信息，未命中时使用网易云音乐。"
        >
          <Switch
            aria-label="QQ 音乐"
            checked={sources.qq}
            disabled={!ready || busy}
            onCheckedChange={(checked) => void setSources({ ...sources, qq: checked })}
          />
        </SettingsCard>
        {error && <ErrorNotice error={error} />}
      </section>
    </div>
  )
}
