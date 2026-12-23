package dev.pony.app

import android.app.Application
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import java.io.File

/** Lives as long as the process, with or without a page. */
class PonyApp : Application(), Native.Listener {
    private val main = Handler(Looper.getMainLooper())

    /** The page, while there is one. Only used on the main thread. */
    var page: MainActivity? = null

    /** The name of the computer, if the phone is paired. */
    @Volatile
    var computer: String? = null
        private set

    @Volatile
    var follows = false
        private set

    @Volatile
    var visible = false
        private set

    override fun onCreate() {
        super.onCreate()
        Notices.prepare(this)
        val given = Settings.Global.getString(contentResolver, Settings.Global.DEVICE_NAME)
        val file = File(noBackupFilesDir, "phone.json")
        computer = Native.start(this, this, file.path, given ?: "${Build.MANUFACTURER} ${Build.MODEL}")
        val networks = getSystemService(ConnectivityManager::class.java)
        networks.registerDefaultNetworkCallback(object : ConnectivityManager.NetworkCallback() {
            private var last: Network? = null

            override fun onAvailable(network: Network) {
                last = network
                Native.networkChanged()
            }

            override fun onCapabilitiesChanged(network: Network, now: NetworkCapabilities) {
                // This comes often, for example with each change of the signal.
                if (network != last) onAvailable(network)
            }
        })
    }

    fun setVisible(now: Boolean) {
        visible = now
        Native.setVisible(now)
        if (now) {
            FollowService.stop()
            CheckReceiver.cancel(this)
            Notices.clear(this)
        } else if (computer != null) {
            CheckReceiver.schedule(this)
        }
    }

    override fun onMessage(text: String) {
        main.post { page?.receive(text) }
    }

    override fun onNotice(session: String, kind: Int, title: String, project: String) {
        if (!visible) Notices.show(this, session, kind, title, project)
    }

    override fun onState(computer: String?, connected: Boolean, follows: Boolean) {
        this.computer = computer
        this.follows = follows
        if (!follows) main.post { FollowService.stop() }
        if (computer == null) CheckReceiver.cancel(this)
    }
}
