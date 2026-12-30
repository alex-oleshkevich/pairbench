package dev.pairbench

import androidx.compose.ui.platform.LocalConfiguration
import android.app.Application
import android.content.Context
import android.content.Intent
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.runtime.LaunchedEffect
import dev.pairbench.ui.App
import dev.pairbench.ui.State
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.launch
import okhttp3.OkHttpClient

class Prefs(context: Context) : Store {
    private val prefs = context.getSharedPreferences("pairbench", Context.MODE_PRIVATE)
    override fun get(name: String): String? = prefs.getString(name, null)
    override fun put(name: String, value: String?) = prefs.edit().putString(name, value).apply()
}

class Pairbench : Application() {
    lateinit var state: State
        private set
    lateinit var notices: Notices
        private set
    private lateinit var push: Push
    private val scope = MainScope()

    fun registerPush() {
        scope.launch {
            state.woken = push.register()
            if (state.woken) Watch.stop(this@Pairbench)
        }
    }

    override fun onCreate() {
        super.onCreate()
        val client = OkHttpClient()
        val store = Prefs(this)
        val link = Link(scope, client, store, ::getString)
        val api = Api(client, link, ::getString)
        link.word = ::said
        api.word = ::said
        state = State(link, api, store, client, scope)
        notices = Notices(this, link, store)
        push = Push(this, api, store)
        link.onRow = notices::row
        link.onRequests = notices::requests
        link.onFlow = notices::flow
        link.notify = true
        state.onBackground = { if (it) Watch.start(this) else Watch.stop(this) }
        link.start()
    }
}

class MainActivity : ComponentActivity() {
    private val state get() = (application as Pairbench).state

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        smooth()
        if (savedInstanceState == null) take(intent)
        setContent {
            val dark = when (state.theme) { "dark" -> true; "light" -> false; else -> isSystemInDarkTheme() }
            // The system puts its own icons back after a turn of the screen.
            LaunchedEffect(dark, LocalConfiguration.current) {
                val bars = if (dark) SystemBarStyle.dark(0) else SystemBarStyle.light(0, 0)
                enableEdgeToEdge(bars, bars)
            }
            LaunchedEffect(state.link.status) {
                if (state.link.status == Status.Open) (application as Pairbench).registerPush()
                if (state.link.status == Status.Open && Build.VERSION.SDK_INT >= 33 && state.store.get("asked") == null) {
                    state.store.put("asked", "true")
                    requestPermissions(arrayOf(android.Manifest.permission.POST_NOTIFICATIONS), 0)
                }
            }
            App(state)
        }
    }

    // Phones keep 60 Hz for an app that does not ask.
    private fun smooth() {
        @Suppress("DEPRECATION")
        val screen = if (Build.VERSION.SDK_INT >= 30) display else windowManager.defaultDisplay
        val now = screen?.mode ?: return
        val best = screen.supportedModes
            .filter { it.physicalWidth == now.physicalWidth && it.physicalHeight == now.physicalHeight }
            .maxByOrNull { it.refreshRate } ?: return
        window.attributes = window.attributes.apply { preferredDisplayModeId = best.modeId }
    }

    override fun onStart() {
        super.onStart()
        state.link.visible = true
        state.link.hurry()
        // A service may not be started from the background, so it is brought back here.
        if (state.background && !state.woken) Watch.start(this)
    }

    override fun onStop() {
        state.link.visible = false
        super.onStop()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        take(intent)
    }

    private fun take(intent: Intent) {
        val said = when (intent.action) {
            Intent.ACTION_SEND -> intent.getStringExtra(Intent.EXTRA_TEXT)
            Intent.ACTION_VIEW -> intent.dataString
            else -> null
        }
        if (said != null) entrance(said)?.takeIf { it.code != null }?.let { state.entrance = it }
        intent.getStringExtra(SESSION)?.let {
            if (it == FLOW) {
                state.open(null)
                state.chosen.remove("flows")
                state.screen = "flows"
            } else state.open(it)
        }
    }
}
