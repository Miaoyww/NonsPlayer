package com.miaoyww.nons

import android.content.Context
import android.content.Intent
import android.util.Log
import androidx.core.content.ContextCompat
import androidx.media3.common.util.UnstableApi
import app.tauri.plugin.Channel
import app.tauri.plugin.JSObject

internal enum class AndroidDiagnosticOperation(val wireName: String) {
    ARTWORK_LOAD("android.artwork.load"),
    AUDIO_FOCUS("android.audio.focus"),
    MEDIA_COMMAND_RESULT("android.media_command.result"),
    PLAYBACK_UPDATE("android.playback.update"),
    CREDENTIALS("android.credentials.access"),
    UPDATE_INSTALL("android.update.install")
}

/** Process-scoped bridge, without an Activity or WebView reference. Only diagnostics may run off-main. */
@UnstableApi
object MediaSessionBridge {
    @Volatile var commands: Channel? = null
    var latest = PlaybackArgs()
    var favorite = MediaFavoriteArgs()
    var lyrics = MediaLyricsArgs()
    var service: PlaybackService? = null
    private var starting = false
    private var artworkKey = ""
    private var artworkCover = ""
    private var artworkPath = ""

    internal fun reportDiagnostic(operation: AndroidDiagnosticOperation, error: Exception) {
        val exception = diagnosticType(error)
        val cause = error.cause?.let(::diagnosticType)
        val channel = commands
        val fallback = if (channel == null) {
            "channel_unavailable"
        } else {
            try {
                channel.send(JSObject().put("action", "diagnostic").put("operation", operation.wireName)
                    .put("exception", exception).put("cause", cause))
                return
            } catch (_: Exception) {
                "channel_send_failed"
            } catch (_: LinkageError) {
                "channel_send_failed"
            }
        }
        Log.w("NonsDiagnostics",
            "operation=${operation.wireName} exception=$exception cause=${cause ?: "none"} transport=$fallback")
    }

    private fun diagnosticType(error: Throwable): String = when (val name = error.javaClass.simpleName) {
        "AEADBadTagException", "CancellationException", "ErrnoException", "ExecutionException",
        "FileNotFoundException", "ForegroundServiceStartNotAllowedException", "IOException",
        "IllegalArgumentException", "IllegalStateException", "InterruptedException",
        "InvalidKeyException", "KeyStoreException", "RejectedExecutionException",
        "SecurityException", "UnrecoverableKeyException" -> name
        else -> "Exception"
    }

    fun update(context: Context, value: PlaybackArgs) {
        if (value.sequence < latest.sequence) return
        if (value.key != latest.key || value.cover != latest.cover) artworkPath = ""
        if (value.key != latest.key) favorite = MediaFavoriteArgs()
        if (value.key != latest.key) lyrics = MediaLyricsArgs()
        latest = value
        service?.update(value)
        if (value.active && service == null && !starting && commands != null) {
            starting = true
            try {
                ContextCompat.startForegroundService(context, Intent(context, PlaybackService::class.java).setAction(PlaybackService.SYNC))
            } catch (error: Exception) { starting = false; throw error }
        }
    }
    fun artwork(key: String, cover: String, path: String) {
        if (key != latest.key || cover != latest.cover) return
        artworkKey = key; artworkCover = cover; artworkPath = path
        service?.player?.artwork(key, cover, path)
    }
    fun attached(value: PlaybackService) {
        service = value; starting = false
        if (artworkPath.isNotEmpty()) value.player?.artwork(artworkKey, artworkCover, artworkPath)
        value.favorite(favorite)
        value.player?.lyrics(lyrics)
    }
    fun favorite(value: MediaFavoriteArgs) {
        if (value.key != latest.key || value.sequence < favorite.sequence) return
        favorite = value
        service?.favorite(value)
    }
    fun lyrics(value: MediaLyricsArgs) {
        if (value.key != latest.key || value.sequence < lyrics.sequence) return
        lyrics = value
        service?.player?.lyrics(value)
    }
    fun detached(value: PlaybackService) { if (service === value) service = null; starting = false }
    fun shutdown(context: Context) {
        latest = PlaybackArgs()
        favorite = MediaFavoriteArgs()
        lyrics = MediaLyricsArgs()
        service?.update(latest)
        commands = null
        artworkPath = ""
        context.stopService(Intent(context, PlaybackService::class.java))
        starting = false
    }
}
