package memoweave.capture

import android.Manifest
import android.app.NotificationManager
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build

internal object CapturePermissions {
    private fun microphoneGranted(context: Context): Boolean =
        context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED

    fun missingRuntimePermissions(context: Context): Array<String> = buildList {
        if (!microphoneGranted(context)) add(Manifest.permission.RECORD_AUDIO)
        if (Build.VERSION.SDK_INT >= 33 &&
            context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            add(Manifest.permission.POST_NOTIFICATIONS)
        }
    }.toTypedArray()

    fun ready(context: Context): Boolean {
        val notifications = context.getSystemService(NotificationManager::class.java)
        return microphoneGranted(context) && notifications.areNotificationsEnabled() &&
            notifications.getNotificationChannel(CaptureService.CHANNEL)?.importance != NotificationManager.IMPORTANCE_NONE
    }
}
