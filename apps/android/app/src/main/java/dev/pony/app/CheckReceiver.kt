package dev.pony.app

import android.app.AlarmManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.SystemClock
import kotlin.concurrent.thread

/** Looks at the computer from time to time, for work that started there. */
class CheckReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val app = context.applicationContext as PonyApp
        if (app.computer == null || app.visible) return
        schedule(app)
        if (intent.action != CHECK) return
        val pending = goAsync()
        thread {
            try {
                Native.check(SECONDS)
                if (app.follows && !app.visible) FollowService.start(app)
            } finally {
                pending.finish()
            }
        }
    }

    companion object {
        private const val CHECK = "dev.pony.app.CHECK"

        /** Android takes back a receiver that needs much longer. */
        private const val SECONDS = 9
        private const val PAUSE = 15 * 60_000L

        private fun alarm(context: Context): PendingIntent {
            val intent = Intent(context, CheckReceiver::class.java).setAction(CHECK)
            return PendingIntent.getBroadcast(context, 0, intent, PendingIntent.FLAG_IMMUTABLE)
        }

        fun schedule(context: Context) {
            val at = SystemClock.elapsedRealtime() + PAUSE
            context.getSystemService(AlarmManager::class.java)
                .setAndAllowWhileIdle(AlarmManager.ELAPSED_REALTIME_WAKEUP, at, alarm(context))
        }

        fun cancel(context: Context) {
            context.getSystemService(AlarmManager::class.java).cancel(alarm(context))
        }
    }
}
