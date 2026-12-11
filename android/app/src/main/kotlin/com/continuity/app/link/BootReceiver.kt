package com.continuity.app.link

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

/**
 * Starts DeviceLinkService automatically after device reboot or app upgrade.
 */
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent?) {
        val action = intent?.action ?: return
        if (action == Intent.ACTION_BOOT_COMPLETED || action == Intent.ACTION_MY_PACKAGE_REPLACED) {
            runCatching {
                context.startForegroundService(Intent(context, DeviceLinkService::class.java))
            }
        }
    }
}
