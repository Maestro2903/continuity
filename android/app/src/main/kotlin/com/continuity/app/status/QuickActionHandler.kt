package com.continuity.app.status

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.media.AudioAttributes
import android.media.AudioManager
import android.media.MediaPlayer
import android.media.RingtoneManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.VibrationEffect
import android.os.Vibrator
import android.os.VibratorManager
import android.util.Log
import android.view.KeyEvent
import androidx.core.app.NotificationCompat
import com.continuity.app.R
import com.continuity.app.link.DeviceLinkService
import com.continuity.app.link.QuicTransport
import com.continuity.proto.Envelope
import com.continuity.proto.QuickActionRequest
import com.continuity.proto.QuickActionResponse
import com.continuity.proto.QuickActionType
import kotlin.math.roundToInt

object QuickActionHandler {
    private const val TAG = "QuickActionHandler"
    private const val FIND_CHANNEL_ID = "continuity_find_phone"
    private const val FIND_NOTIF_ID = 4201
    const val ACTION_STOP_FIND_PHONE = "com.continuity.app.ACTION_STOP_FIND_PHONE"

    @Volatile
    var isFindingPhone: Boolean = false
        private set

    private var mediaPlayer: MediaPlayer? = null
    private var vibrator: Vibrator? = null
    private val mainHandler = Handler(Looper.getMainLooper())
    private val autoStopRunnable = Runnable { stopFindPhoneInternal(null) }

    fun handleIncoming(context: Context, req: QuickActionRequest): QuickActionResponse {
        return try {
            when (req.action) {
                QuickActionType.FIND_PHONE_START -> {
                    startFindPhone(context)
                    ok("Ringing phone")
                }
                QuickActionType.FIND_PHONE_STOP -> {
                    stopFindPhone(context)
                    ok("Stopped ringing")
                }
                QuickActionType.MEDIA_PLAY_PAUSE -> {
                    dispatchMediaKey(context, KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE)
                    ok("Toggled play/pause")
                }
                QuickActionType.MEDIA_NEXT -> {
                    dispatchMediaKey(context, KeyEvent.KEYCODE_MEDIA_NEXT)
                    ok("Skipped to next track")
                }
                QuickActionType.MEDIA_PREV -> {
                    dispatchMediaKey(context, KeyEvent.KEYCODE_MEDIA_PREVIOUS)
                    ok("Skipped to previous track")
                }
                QuickActionType.VOLUME_UP -> {
                    adjustMusicVolume(context, AudioManager.ADJUST_RAISE)
                    ok("Volume raised")
                }
                QuickActionType.VOLUME_DOWN -> {
                    adjustMusicVolume(context, AudioManager.ADJUST_LOWER)
                    ok("Volume lowered")
                }
                QuickActionType.VOLUME_MUTE_TOGGLE -> {
                    adjustMusicVolume(context, AudioManager.ADJUST_TOGGLE_MUTE)
                    ok("Toggled mute")
                }
                QuickActionType.VOLUME_SET -> {
                    setMusicVolumePercent(context, req.value)
                    ok("Set volume to ${req.value.coerceIn(0, 100)}%")
                }
                else -> QuickActionResponse.newBuilder()
                    .setOk(false)
                    .setMessage("Unsupported action: ${req.action}")
                    .build()
            }
        } catch (e: Exception) {
            Log.e(TAG, "QuickAction ${req.action} failed", e)
            QuickActionResponse.newBuilder()
                .setOk(false)
                .setMessage(e.message ?: "Action failed")
                .build()
        }
    }

    fun sendPcAction(action: QuickActionType, value: Int = 0) {
        val env = Envelope.newBuilder()
            .setQuickActionRequest(
                QuickActionRequest.newBuilder()
                    .setAction(action)
                    .setValue(value)
                    .build()
            )
            .build()
        QuicTransport.sendEvent(env.toByteArray())
    }

    fun stopFindPhone(context: Context) {
        mainHandler.post { stopFindPhoneInternal(context.applicationContext) }
    }

    private fun startFindPhone(context: Context) {
        val appCtx = context.applicationContext
        mainHandler.post {
            stopFindPhoneInternal(appCtx)
            isFindingPhone = true

            val uri = RingtoneManager.getDefaultUri(RingtoneManager.TYPE_ALARM)
                ?: RingtoneManager.getDefaultUri(RingtoneManager.TYPE_RINGTONE)
            try {
                val player = MediaPlayer().apply {
                    setAudioAttributes(
                        AudioAttributes.Builder()
                            .setUsage(AudioAttributes.USAGE_ALARM)
                            .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
                            .build()
                    )
                    setDataSource(appCtx, uri)
                    isLooping = true
                    prepare()
                    start()
                }
                mediaPlayer = player
            } catch (e: Exception) {
                Log.w(TAG, "MediaPlayer failed for Find Phone", e)
            }

            try {
                val vib = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                    appCtx.getSystemService(VibratorManager::class.java)?.defaultVibrator
                } else {
                    @Suppress("DEPRECATION")
                    appCtx.getSystemService(Context.VIBRATOR_SERVICE) as? Vibrator
                }
                vib?.vibrate(
                    VibrationEffect.createWaveform(longArrayOf(0, 500, 300, 500), 0)
                )
                vibrator = vib
            } catch (e: Exception) {
                Log.w(TAG, "Vibrator failed", e)
            }

            postFindNotification(appCtx)
            mainHandler.removeCallbacks(autoStopRunnable)
            mainHandler.postDelayed(autoStopRunnable, 60_000L)
        }
    }

    private fun stopFindPhoneInternal(context: Context?) {
        mainHandler.removeCallbacks(autoStopRunnable)
        isFindingPhone = false
        try {
            mediaPlayer?.stop()
        } catch (_: Exception) {}
        try {
            mediaPlayer?.release()
        } catch (_: Exception) {}
        mediaPlayer = null
        try {
            vibrator?.cancel()
        } catch (_: Exception) {}
        vibrator = null
        context?.getSystemService(NotificationManager::class.java)?.cancel(FIND_NOTIF_ID)
    }

    private fun postFindNotification(context: Context) {
        val nm = context.getSystemService(NotificationManager::class.java) ?: return
        val channel = NotificationChannel(
            FIND_CHANNEL_ID,
            "Find My Phone",
            NotificationManager.IMPORTANCE_HIGH
        ).apply {
            description = "Alerts when ringing your phone from Linux"
        }
        nm.createNotificationChannel(channel)

        val stopIntent = Intent(context, DeviceLinkService::class.java).apply {
            action = ACTION_STOP_FIND_PHONE
        }
        val stopPending = PendingIntent.getService(
            context,
            4201,
            stopIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )

        val notif = NotificationCompat.Builder(context, FIND_CHANNEL_ID)
            .setSmallIcon(android.R.drawable.ic_lock_idle_alarm)
            .setContentTitle("Find My Phone")
            .setContentText("Ringing from your Linux PC")
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setCategory(NotificationCompat.CATEGORY_ALARM)
            .setOngoing(true)
            .addAction(0, "Stop Ringing", stopPending)
            .build()
        nm.notify(FIND_NOTIF_ID, notif)
    }

    private fun dispatchMediaKey(context: Context, keyCode: Int) {
        val am = context.getSystemService(AudioManager::class.java) ?: return
        val now = System.currentTimeMillis()
        am.dispatchMediaKeyEvent(KeyEvent(now, now, KeyEvent.ACTION_DOWN, keyCode, 0))
        am.dispatchMediaKeyEvent(KeyEvent(now, now, KeyEvent.ACTION_UP, keyCode, 0))
    }

    private fun adjustMusicVolume(context: Context, direction: Int) {
        val am = context.getSystemService(AudioManager::class.java) ?: return
        am.adjustStreamVolume(AudioManager.STREAM_MUSIC, direction, AudioManager.FLAG_SHOW_UI)
    }

    private fun setMusicVolumePercent(context: Context, percent: Int) {
        val am = context.getSystemService(AudioManager::class.java) ?: return
        val max = am.getStreamMaxVolume(AudioManager.STREAM_MUSIC)
        val target = ((percent.coerceIn(0, 100) / 100f) * max).roundToInt().coerceIn(0, max)
        am.setStreamVolume(AudioManager.STREAM_MUSIC, target, AudioManager.FLAG_SHOW_UI)
    }

    private fun ok(msg: String): QuickActionResponse =
        QuickActionResponse.newBuilder().setOk(true).setMessage(msg).build()
}
