package dev.pony.app

import android.content.Context

/** The connection to the computer, in Rust. See `apps/android/native`. */
object Native {
    init {
        System.loadLibrary("pony")
    }

    /** Called on threads of the library. */
    interface Listener {
        /** An answer or a notification for the page. */
        fun onMessage(text: String)

        /** Something happened in a session. `kind` is one of the constants below. */
        fun onNotice(session: String, kind: Int, title: String, project: String)

        /** `follows` says whether the connection should stay while nobody looks at the app. */
        fun onState(computer: String?, connected: Boolean, follows: Boolean)
    }

    const val NEEDS_YOU = 0
    const val DONE = 1

    /** Returns the name of the computer, or `null` if the phone is not paired. */
    external fun start(context: Context, listener: Listener, file: String, name: String): String?

    /** Takes a request of the page. */
    external fun send(text: String)

    external fun setVisible(visible: Boolean)

    external fun networkChanged()

    /** Asks the computer what happened, and waits for that. */
    external fun check(seconds: Int): Boolean
}
