package dev.pony.app

import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.IBinder
import android.os.PowerManager
import androidx.core.app.ServiceCompat

/** Keeps the connection while Pony works and nobody looks at the app. */
class FollowService : Service() {
    private var awake: PowerManager.WakeLock? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val app = application as PonyApp
        running = this
        val type = if (android.os.Build.VERSION.SDK_INT >= 34) ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE else 0
        val notice = Notices.following(this, app.computer ?: "your computer")
        ServiceCompat.startForeground(this, Notices.FOLLOWING, notice, type)
        if (!app.follows || app.visible) {
            // That changed while the service was starting.
            stopSelf()
        } else if (awake == null) {
            // Without it, the connection breaks soon after the screen goes off.
            val power = getSystemService(PowerManager::class.java)
            awake = power.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "pony:follow").apply { acquire(LIMIT) }
        }
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        running = null
        awake?.takeIf { it.isHeld }?.release()
        awake = null
    }

    companion object {
        /** A little longer than the library follows. */
        private const val LIMIT = 65 * 60_000L

        fun start(context: Context) {
            try {
                context.startForegroundService(Intent(context, FollowService::class.java))
            } catch (_: IllegalStateException) {
                // Android does not always allow this from the background. The checks go on.
            }
        }

        /** Only used on the main thread. */
        private var running: FollowService? = null

        /** A service that is still starting sees by itself that nobody needs it. */
        fun stop() {
            running?.stopSelf()
        }
    }
}
