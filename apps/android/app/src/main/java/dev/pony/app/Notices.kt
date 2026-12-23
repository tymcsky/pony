package dev.pony.app

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.app.NotificationCompat

/** What the phone shows while nobody looks at the app. */
object Notices {
    private const val QUESTIONS = "questions"
    private const val DONE = "done"
    private const val LINK = "link"
    const val FOLLOWING = 1
    private const val SESSION = 2

    private fun manager(context: Context) = context.getSystemService(NotificationManager::class.java)

    fun prepare(context: Context) {
        fun channel(id: String, name: String, importance: Int) = NotificationChannel(id, name, importance)
        manager(context).createNotificationChannels(
            listOf(
                channel(QUESTIONS, "Pony needs your answer", NotificationManager.IMPORTANCE_HIGH),
                channel(DONE, "Pony is done", NotificationManager.IMPORTANCE_DEFAULT),
                channel(LINK, "Connection while Pony works", NotificationManager.IMPORTANCE_LOW),
            ),
        )
    }

    fun isAllowed(context: Context): Boolean =
        Build.VERSION.SDK_INT < 33 ||
            context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED

    private fun open(context: Context, session: String?): PendingIntent {
        val intent = Intent(context, MainActivity::class.java)
            .setAction("open ${session.orEmpty()}")
            .putExtra(MainActivity.SESSION, session)
        return PendingIntent.getActivity(context, 0, intent, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
    }

    fun show(context: Context, session: String, kind: Int, title: String, project: String) {
        // Only one for each session: the latest counts.
        manager(context).cancel(session, SESSION)
        val needsYou = kind == Native.NEEDS_YOU
        if (!needsYou && kind != Native.DONE) return
        if (!isAllowed(context)) return
        val notice = NotificationCompat.Builder(context, if (needsYou) QUESTIONS else DONE)
            .setSmallIcon(R.drawable.shoe)
            .setColor(0xff2b55c4.toInt())
            .setContentTitle(if (needsYou) "Pony needs your answer" else "Pony is done")
            .setContentText(title)
            .setSubText(project)
            .setContentIntent(open(context, session))
            .setAutoCancel(true)
            .setCategory(if (needsYou) NotificationCompat.CATEGORY_MESSAGE else NotificationCompat.CATEGORY_STATUS)
            // A locked phone does not show what the work is about.
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .build()
        manager(context).notify(session, SESSION, notice)
    }

    fun clear(context: Context) {
        for (shown in manager(context).activeNotifications) {
            if (shown.id == SESSION) manager(context).cancel(shown.tag, SESSION)
        }
    }

    fun following(context: Context, computer: String): Notification =
        NotificationCompat.Builder(context, LINK)
            .setSmallIcon(R.drawable.shoe)
            .setColor(0xff2b55c4.toInt())
            .setContentTitle("Pony works on $computer")
            .setContentIntent(open(context, null))
            .setOngoing(true)
            .setSilent(true)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .build()
}
