package dev.pony.app

import android.Manifest
import android.annotation.SuppressLint
import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.PowerManager
import android.provider.Settings
import android.webkit.RenderProcessGoneDetail
import android.webkit.ValueCallback
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.FrameLayout
import androidx.activity.ComponentActivity
import androidx.activity.OnBackPressedCallback
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.webkit.JavaScriptReplyProxy
import androidx.webkit.WebViewAssetLoader
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import com.journeyapps.barcodescanner.ScanContract
import com.journeyapps.barcodescanner.ScanOptions
import org.json.JSONObject
import java.io.IOException

/** Shows Pony's interface, which is a page in the app itself. */
class MainActivity : ComponentActivity() {
    private lateinit var root: FrameLayout
    private lateinit var web: WebView
    private val app get() = application as PonyApp

    /** Where messages for the page go, once it has asked for something. */
    private var reply: JavaScriptReplyProxy? = null

    /** The session of the notification that opened the app, until the page listens. */
    private var wanted: String? = null
    private var scanning: Any? = null
    private var choosing: ValueCallback<Array<Uri>>? = null

    private val scan = registerForActivityResult(ScanContract()) { result ->
        val id = scanning
        scanning = null
        if (id != null) answer(id, result.contents ?: JSONObject.NULL)
    }
    private val choose = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
        choosing?.onReceiveValue(WebChromeClient.FileChooserParams.parseResult(result.resultCode, result.data))
        choosing = null
    }
    private val allow = registerForActivityResult(ActivityResultContracts.RequestPermission()) {}

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        // The room behind the buttons has the color of the page.
        if (Build.VERSION.SDK_INT >= 29) window.isNavigationBarContrastEnforced = false
        root = FrameLayout(this)
        root.setBackgroundColor(getColor(R.color.stable))
        // The page gets the room between the bars, and above the keyboard.
        ViewCompat.setOnApplyWindowInsetsListener(root) { view, insets ->
            val kinds = WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout() or WindowInsetsCompat.Type.ime()
            val used = insets.getInsets(kinds)
            view.setPadding(used.left, used.top, used.right, used.bottom)
            WindowInsetsCompat.CONSUMED
        }
        setContentView(root)
        if (savedInstanceState == null) wanted = intent.getStringExtra(SESSION)
        onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
            override fun handleOnBackPressed() {
                web.evaluateJavascript("window.ponyBack ? ponyBack() : false") { done ->
                    if (done != "true") moveTaskToBack(true)
                }
            }
        })
        app.page = this
        load()
    }

    @SuppressLint("SetJavaScriptEnabled")
    private fun load() {
        web = WebView(this)
        web.setBackgroundColor(0)
        web.settings.apply {
            javaScriptEnabled = true
            // For the preferences of the page.
            domStorageEnabled = true
            setSupportZoom(false)
            allowFileAccess = false
            allowContentAccess = false
        }
        WebView.setWebContentsDebuggingEnabled(applicationInfo.flags and android.content.pm.ApplicationInfo.FLAG_DEBUGGABLE != 0)
        val loader = WebViewAssetLoader.Builder().addPathHandler("/", ::file).build()
        web.webViewClient = object : WebViewClient() {
            override fun shouldInterceptRequest(view: WebView, request: WebResourceRequest): WebResourceResponse =
                // Nothing in the page comes from anywhere else.
                loader.shouldInterceptRequest(request.url) ?: WebResourceResponse(null, null, null)

            override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean = "${request.url.scheme}://${request.url.host}" != ORIGIN

            override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
                // Android needed the memory. The page starts again.
                reply = null
                root.removeAllViews()
                view.destroy()
                load()
                return true
            }
        }
        web.webChromeClient = object : WebChromeClient() {
            override fun onShowFileChooser(view: WebView, callback: ValueCallback<Array<Uri>>, params: FileChooserParams): Boolean {
                choosing?.onReceiveValue(null)
                choosing = callback
                return try {
                    choose.launch(params.createIntent())
                    true
                } catch (_: ActivityNotFoundException) {
                    choosing = null
                    false
                }
            }
        }
        root.addView(web)
        if (!WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER)) {
            web.loadData("Update \"Android System WebView\" in the Play Store, and open Pony again.", "text/plain", "utf-8")
            return
        }
        WebViewCompat.addWebMessageListener(web, "ponyPhone", setOf(ORIGIN)) { _, message, _, isMainFrame, proxy ->
            if (isMainFrame) {
                reply = proxy
                message.data?.let(::ask)
            }
        }
        web.loadUrl("$ORIGIN/index.html")
    }

    /** A file of the interface. */
    private fun file(path: String): WebResourceResponse? {
        val name = path.ifEmpty { "index.html" }
        val type = when (name.substringAfterLast('.')) {
            "html" -> "text/html"
            "js" -> "text/javascript"
            "css" -> "text/css"
            "svg" -> "image/svg+xml"
            "woff2" -> "font/woff2"
            else -> "application/octet-stream"
        }
        return try {
            val headers = mapOf("Content-Security-Policy" to POLICY)
            WebResourceResponse(type, "utf-8", 200, "OK", headers, assets.open("www/$name"))
        } catch (_: IOException) {
            null
        }
    }

    /** A message for the page. */
    fun receive(text: String) {
        reply?.postMessage(text)
    }

    private fun answer(id: Any, result: Any) {
        receive(JSONObject().put("id", id).put("result", result).toString())
    }

    private fun refuse(id: Any, message: String) {
        receive(JSONObject().put("id", id).put("error", JSONObject().put("message", message)).toString())
    }

    /** Takes a request of the page. What is not about this phone goes to the computer. */
    private fun ask(text: String) {
        val request = JSONObject(text)
        val id = request.get("id")
        val params = request.optJSONObject("params") ?: JSONObject()
        val nothing = JSONObject.NULL
        when (request.getString("method")) {
            "app/scan" -> {
                scanning = id
                val options = ScanOptions().setDesiredBarcodeFormats(ScanOptions.QR_CODE)
                scan.launch(options.setPrompt("Scan the code in Pony on your computer").setBeepEnabled(false).setOrientationLocked(false))
            }
            "app/allow_notifications" -> {
                if (!Notices.isAllowed(this) && Build.VERSION.SDK_INT >= 33) allow.launch(Manifest.permission.POST_NOTIFICATIONS)
                answer(id, nothing)
            }
            "app/notification_settings" -> {
                startActivity(Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, packageName))
                answer(id, nothing)
            }
            "app/background" -> answer(id, getSystemService(PowerManager::class.java).isIgnoringBatteryOptimizations(packageName))
            "app/allow_background" -> {
                val free = getSystemService(PowerManager::class.java).isIgnoringBatteryOptimizations(packageName)
                // It can only be taken back in the list of all apps.
                val intent = if (free) Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS) else askForBattery()
                startActivity(intent)
                answer(id, nothing)
            }
            "app/open_url" -> openUrl(id, Uri.parse(params.optString("url")))
            "app/copy" -> {
                getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("Pony", params.optString("text")))
                answer(id, nothing)
            }
            "app/theme" -> {
                val dark = params.optBoolean("dark")
                root.setBackgroundColor(if (dark) DARK else LIGHT)
                WindowCompat.getInsetsController(window, root).apply {
                    isAppearanceLightStatusBars = !dark
                    isAppearanceLightNavigationBars = !dark
                }
                answer(id, nothing)
            }
            else -> Native.send(text)
        }
        wanted?.let {
            wanted = null
            show(it)
        }
    }

    @SuppressLint("BatteryLife")
    private fun askForBattery() = Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, Uri.parse("package:$packageName"))

    private fun openUrl(id: Any, url: Uri) {
        if (url.scheme != "https" && url.scheme != "http") return refuse(id, "Only web pages can be opened.")
        if (url.host in listOf("localhost", "127.0.0.1", "[::1]")) return refuse(id, "This page is only on your computer.")
        try {
            startActivity(Intent(Intent.ACTION_VIEW, url))
            answer(id, JSONObject.NULL)
        } catch (_: ActivityNotFoundException) {
            refuse(id, "No app can open this page.")
        }
    }

    private fun show(session: String) {
        val params = JSONObject().put("session_id", session)
        receive(JSONObject().put("method", "open").put("params", params).toString())
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        val session = intent.getStringExtra(SESSION) ?: return
        if (reply == null) wanted = session else show(session)
    }

    override fun onStart() {
        super.onStart()
        app.setVisible(true)
    }

    override fun onStop() {
        super.onStop()
        app.setVisible(false)
        // Android still allows this in the first seconds.
        if (app.follows) FollowService.start(app)
    }

    override fun onDestroy() {
        super.onDestroy()
        if (app.page === this) app.page = null
        root.removeView(web)
        web.destroy()
    }

    companion object {
        const val SESSION = "session"
        private const val ORIGIN = "https://${WebViewAssetLoader.DEFAULT_DOMAIN}"
        private const val POLICY =
            "default-src 'self'; connect-src 'none'; img-src 'self' data:; font-src 'self' data:; " +
                "style-src 'self' 'unsafe-inline'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'"
        private const val LIGHT = 0xffedf0f5.toInt()
        private const val DARK = 0xff191d25.toInt()
    }
}
