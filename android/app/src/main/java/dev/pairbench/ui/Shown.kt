package dev.pairbench.ui

import android.annotation.SuppressLint
import android.graphics.Color
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import dev.pairbench.Page
import dev.pairbench.R
import dev.pairbench.sealed

@SuppressLint("SetJavaScriptEnabled")
@Composable
private fun Web(html: String, name: String, modifier: Modifier, tall: (Float) -> Unit = {}) {
    AndroidView(
        { context ->
            WebView(context).apply {
                settings.javaScriptEnabled = true
                settings.blockNetworkLoads = true
                settings.allowFileAccess = false
                settings.allowContentAccess = false
                setBackgroundColor(Color.TRANSPARENT)
                contentDescription = name
                webViewClient = object : WebViewClient() {
                    override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest) = true
                    override fun shouldInterceptRequest(view: WebView, request: WebResourceRequest) =
                        if (request.url.scheme == "data") null else WebResourceResponse("text/plain", "utf-8", "".byteInputStream())
                    override fun onPageFinished(view: WebView, url: String?) {
                        fun measure() = view.evaluateJavascript("document.documentElement.getBoundingClientRect().height") { said -> said.toFloatOrNull()?.let(tall) }
                        measure()
                        // Scripts draw a moment after the page has loaded.
                        view.postDelayed({ measure() }, 500)
                    }
                }
            }
        },
        modifier,
        onRelease = { it.destroy() },
        update = {
            if (it.tag != html) {
                it.tag = html
                it.loadDataWithBaseURL(null, html, "text/html", "utf-8", null)
            }
        },
    )
}

@Composable
fun Shown(page: Page) {
    val dark = colors.sf.luminance() < .5f
    val html = remember(page, dark) { sealed(page.html, dark) }
    val name = page.title.ifEmpty { stringResource(R.string.agent_page) }
    var height by remember(html) { mutableFloatStateOf(80f) }
    var full by remember { mutableStateOf(false) }
    Card {
        Row(Modifier.padding(start = 12.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(name, Modifier.weight(1f), style = MaterialTheme.typography.labelLarge, maxLines = 1)
            Tap(Glyph.External, stringResource(R.string.full_screen)) { full = true }
        }
        Rule()
        Web(html, name, Modifier.fillMaxWidth().height(height.dp)) { height = it.coerceIn(80f, 800f) }
    }
    if (full) Dialog({ full = false }, DialogProperties(usePlatformDefaultWidth = false)) {
        Surface(Modifier.fillMaxSize(), color = colors.sf) {
            Column(Modifier.safeDrawingPadding()) {
                Header(name, { full = false })
                Web(html, name, Modifier.fillMaxWidth().weight(1f))
            }
        }
    }
}
