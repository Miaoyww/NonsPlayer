package com.miaoyww.nons

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.os.Handler
import android.os.Looper

/**
 * Keeps Android audio focus aligned with the Rust playback actor.
 * Transient losses pause playback and resume only after GAIN if the app still owns the track.
 */
internal class PlaybackAudioFocus(
    context: Context,
    private val onPause: () -> Unit,
    private val onResume: () -> Unit
) {
    private val audioManager = context.getSystemService(AudioManager::class.java)
    private val handler = Handler(Looper.getMainLooper())
    private var held = false
    private var pausedByTransientLoss = false
    private val attributes = AudioAttributes.Builder()
        .setUsage(AudioAttributes.USAGE_MEDIA)
        .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
        .build()
    private val request = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
        .setAudioAttributes(attributes)
        .setAcceptsDelayedFocusGain(false)
        .setOnAudioFocusChangeListener({ change -> handleChange(change) }, handler)
        .build()

    fun update(active: Boolean) {
        if (active) {
            pausedByTransientLoss = false
            if (!held) requestFocus()
        } else if (!pausedByTransientLoss) {
            abandon()
        }
    }

    fun release() {
        pausedByTransientLoss = false
        abandon()
    }

    private fun requestFocus() {
        val result = audioManager.requestAudioFocus(request)
        if (result == AudioManager.AUDIOFOCUS_REQUEST_GRANTED) {
            held = true
            return
        }
        MediaSessionBridge.reportDiagnostic(
            AndroidDiagnosticOperation.AUDIO_FOCUS,
            IllegalStateException("audio focus denied")
        )
        onPause()
    }

    private fun abandon() {
        if (!held) return
        audioManager.abandonAudioFocusRequest(request)
        held = false
    }

    private fun handleChange(change: Int) {
        when (change) {
            AudioManager.AUDIOFOCUS_LOSS -> {
                pausedByTransientLoss = false
                held = false
                onPause()
            }
            AudioManager.AUDIOFOCUS_LOSS_TRANSIENT,
            AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK -> {
                if (!held) return
                pausedByTransientLoss = true
                onPause()
            }
            AudioManager.AUDIOFOCUS_GAIN -> {
                if (!held || !pausedByTransientLoss) return
                pausedByTransientLoss = false
                if (MediaSessionBridge.latest.key.isNotEmpty()) onResume()
            }
        }
    }
}
