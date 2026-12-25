package com.miaoyww.nons

import android.app.Activity
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioPlaybackCaptureConfiguration
import android.media.AudioRecord
import android.media.projection.MediaProjection
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.PowerManager
import androidx.core.app.NotificationCompat
import java.io.ByteArrayOutputStream
import kotlin.math.sqrt

/** 系统音频采集状态，插件轮询读取。 */
object RecognitionCapture {
    @Volatile var level: Double = 0.0
    @Volatile var done: Boolean = false
    @Volatile var error: String? = null
    @Volatile var sampleRate: Int = 0
    @Volatile var cancelled: Boolean = false
    @Volatile var stopRequested: Boolean = false
    private val captured = ByteArrayOutputStream()
    private var readOffset = 0

    @Synchronized
    fun reset() {
        level = 0.0
        done = false
        error = null
        sampleRate = 0
        cancelled = false
        stopRequested = false
        captured.reset()
        readOffset = 0
    }

    fun requestStop() {
        stopRequested = true
    }

    @Synchronized
    fun append(bytes: ByteArray) {
        captured.write(bytes)
    }

    @Synchronized
    fun readPending(): ByteArray {
        val all = captured.toByteArray()
        if (readOffset >= all.size) return ByteArray(0)
        val delta = all.copyOfRange(readOffset, all.size)
        readOffset = all.size
        return delta
    }

    fun supported(): Boolean = Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q
}

/** MediaProjection 前台服务：把系统播放音频累加到内存缓冲区供 Rust 增量读取。 */
class RecognitionCaptureService : Service() {
    private var projection: MediaProjection? = null
    private var recorder: AudioRecord? = null
    private var worker: Thread? = null
    private var wakeLock: PowerManager.WakeLock? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val resultCode = intent?.getIntExtra(EXTRA_RESULT_CODE, Activity.RESULT_CANCELED)
            ?: Activity.RESULT_CANCELED
        val data = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            intent?.getParcelableExtra(EXTRA_RESULT_DATA, Intent::class.java)
        } else {
            @Suppress("DEPRECATION")
            intent?.getParcelableExtra(EXTRA_RESULT_DATA)
        }
        val durationMs = intent?.getIntExtra(EXTRA_DURATION_MS, 8000) ?: 8000
        startForegroundNotification()
        if (data == null) {
            RecognitionCapture.error = "系统音频录制授权无效"
            RecognitionCapture.done = true
            stopForegroundCompat()
            stopSelf()
            return START_NOT_STICKY
        }
        val manager = getSystemService(Context.MEDIA_PROJECTION_SERVICE) as android.media.projection.MediaProjectionManager
        val active = try {
            manager.getMediaProjection(resultCode, data)
        } catch (error: Exception) {
            null
        }
        if (active == null) {
            RecognitionCapture.error = "无法获取系统音频录制权限"
            RecognitionCapture.done = true
            stopForegroundCompat()
            stopSelf()
            return START_NOT_STICKY
        }
        projection = active
        active.registerCallback(object : MediaProjection.Callback() {
            override fun onStop() {
                RecognitionCapture.requestStop()
            }
        }, Handler(Looper.getMainLooper()))
        worker = Thread({ record(active, durationMs) }, "nons-recognition").also { it.start() }
        return START_NOT_STICKY
    }

    private fun record(active: MediaProjection, durationMs: Int) {
        val lock = getSystemService(PowerManager::class.java)
            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Nons:recognition")
            .apply { setReferenceCounted(false); acquire() }
        wakeLock = lock
        try {
            val sampleRate = chooseSampleRate()
            val captureConfig = AudioPlaybackCaptureConfiguration.Builder(active)
                .addMatchingUsage(AudioAttributes.USAGE_MEDIA)
                .addMatchingUsage(AudioAttributes.USAGE_GAME)
                .addMatchingUsage(AudioAttributes.USAGE_UNKNOWN)
                .build()
            val format = AudioFormat.Builder()
                .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                .setSampleRate(sampleRate)
                .setChannelMask(AudioFormat.CHANNEL_IN_MONO)
                .build()
            val minBuffer = AudioRecord.getMinBufferSize(
                sampleRate,
                AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
            )
            val record = AudioRecord.Builder()
                .setAudioFormat(format)
                .setBufferSizeInBytes(maxOf(minBuffer, sampleRate / 5))
                .setAudioPlaybackCaptureConfig(captureConfig)
                .build()
            recorder = record
            if (record.state != AudioRecord.STATE_INITIALIZED) {
                RecognitionCapture.error = "系统音频录制初始化失败"
                return
            }
            val chunk = ShortArray(maxOf(400, sampleRate / 10))
            val targetSamples = sampleRate.toLong() * durationMs / 1000
            RecognitionCapture.sampleRate = sampleRate
            var total = 0L
            record.startRecording()
            while (total < targetSamples && !RecognitionCapture.stopRequested) {
                val read = record.read(chunk, 0, chunk.size)
                if (read <= 0) {
                    if (read == AudioRecord.ERROR_INVALID_OPERATION || read == AudioRecord.ERROR_BAD_VALUE) {
                        RecognitionCapture.error = "系统音频录制中断"
                        break
                    }
                    continue
                }
                var energy = 0.0
                for (index in 0 until read) {
                    val value = chunk[index] / 32768.0
                    energy += value * value
                }
                val rms = sqrt(energy / read)
                RecognitionCapture.level = minOf(1.0, sqrt(rms * 4.5))
                val bytes = ByteArray(read * 2)
                for (index in 0 until read) {
                    val sample = chunk[index].toInt()
                    bytes[index * 2] = (sample and 0xFF).toByte()
                    bytes[index * 2 + 1] = ((sample shr 8) and 0xFF).toByte()
                }
                RecognitionCapture.append(bytes)
                total += read
            }
            record.stop()
            if (RecognitionCapture.stopRequested) {
                RecognitionCapture.cancelled = true
            }
        } catch (error: Exception) {
            RecognitionCapture.error = "系统音频录制失败"
        } finally {
            try {
                recorder?.release()
            } catch (_: Exception) {
            }
            recorder = null
            try {
                active.stop()
            } catch (_: Exception) {
            }
            if (lock.isHeld) lock.release()
            wakeLock = null
            RecognitionCapture.done = true
            stopForegroundCompat()
            stopSelf()
        }
    }

    private fun chooseSampleRate(): Int {
        for (rate in intArrayOf(48000, 44100)) {
            if (AudioRecord.getMinBufferSize(
                    rate,
                    AudioFormat.CHANNEL_IN_MONO,
                    AudioFormat.ENCODING_PCM_16BIT,
                ) > 0
            ) {
                return rate
            }
        }
        return 48000
    }

    private fun startForegroundNotification() {
        val manager = getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(
            NotificationChannel(CHANNEL_ID, "听歌识曲", NotificationManager.IMPORTANCE_LOW),
        )
        val open = PendingIntent.getActivity(
            this,
            0,
            Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val notification = NotificationCompat.Builder(this, CHANNEL_ID)
            .setContentTitle("听歌识曲")
            .setContentText("正在监听系统声音")
            .setSmallIcon(R.drawable.ic_playback_notification)
            .setContentIntent(open)
            .setOngoing(true)
            .build()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(NOTIFICATION_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION)
        } else {
            startForeground(NOTIFICATION_ID, notification)
        }
    }

    private fun stopForegroundCompat() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            stopForeground(STOP_FOREGROUND_REMOVE)
        } else {
            @Suppress("DEPRECATION")
            stopForeground(true)
        }
    }

    override fun onDestroy() {
        RecognitionCapture.requestStop()
        try {
            recorder?.stop()
        } catch (_: Exception) {
        }
        try {
            projection?.stop()
        } catch (_: Exception) {
        }
        projection = null
        super.onDestroy()
    }

    companion object {
        const val EXTRA_RESULT_CODE = "resultCode"
        const val EXTRA_RESULT_DATA = "resultData"
        const val EXTRA_DURATION_MS = "durationMs"
        private const val CHANNEL_ID = "nons-recognition"
        private const val NOTIFICATION_ID = 2
    }
}
