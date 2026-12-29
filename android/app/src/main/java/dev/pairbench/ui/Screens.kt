package dev.pairbench.ui

import android.graphics.BitmapFactory
import android.util.Base64
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChange
import androidx.compose.ui.input.pointer.util.VelocityTracker
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalViewConfiguration
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.pairbench.*
import dev.pairbench.R
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.*

private fun JsonElement?.text() = (this as? JsonPrimitive)?.contentOrNull.orEmpty()
private fun JsonElement?.flag() = (this as? JsonPrimitive)?.booleanOrNull == true
private fun JsonElement?.list() = (this as? JsonArray).orEmpty()
private fun JsonElement?.number(i: Int) = (list().getOrNull(i) as? JsonPrimitive)?.floatOrNull ?: 0f

/** Where in the fitted picture a touch is, in parts from 0 to 1. */
fun part(at: Offset, boxWidth: Float, boxHeight: Float, width: Int, height: Int): Offset? {
    if (width <= 0 || height <= 0) return null
    val scale = minOf(boxWidth / width, boxHeight / height)
    val x = (at.x - (boxWidth - width * scale) / 2) / (width * scale)
    val y = (at.y - (boxHeight - height * scale) / 2) / (height * scale)
    return if (x in 0f..1f && y in 0f..1f) Offset(x, y) else null
}

@Composable
fun Remote(state: State, row: Row, device: Boolean, modifier: Modifier = Modifier) {
    var about by remember(row.id, device) { mutableStateOf<JsonObject?>(null) }
    var frame by remember(row.id, device) { mutableStateOf<ImageBitmap?>(null) }
    var problem by remember(row.id, device) { mutableStateOf("") }
    var side by remember { mutableStateOf<Side?>(null) }
    var size by remember { mutableStateOf<Pair<Int, Int>?>(null) }
    val density = LocalDensity.current.density
    fun act(value: Any) {
        side?.send(obj("act" to value))
    }
    fun room() = obj("width" to size!!.first, "height" to size!!.second, "scale" to density.coerceAtMost(2f), "mobile" to true)

    DisposableEffect(row.id, device, size != null) {
        if (size == null) return@DisposableEffect onDispose {}
        val own = Side(
            state.scope, state.client, state.link, row.worker,
            opened = { send(obj("act" to obj((if (device) "device" else "browser") to obj("session" to row.id, "room" to room())))) },
            said = { kind, body ->
                if (kind == "view") {
                    val (what, value) = (body as JsonObject).entries.first()
                    when (what) {
                        "about" -> about = value as JsonObject
                        "frame" -> state.scope.launch {
                            val bitmap = withContext(Dispatchers.Default) {
                                val bytes = Base64.decode(value.jsonObject["data"].text(), Base64.DEFAULT)
                                BitmapFactory.decodeByteArray(bytes, 0, bytes.size)
                            }
                            frame = bitmap?.asImageBitmap()
                            problem = ""
                            act("taken")
                        }
                        "problem" -> problem = value.text()
                    }
                }
            },
        )
        side = own
        own.connect()
        onDispose { own.close() }
    }
    LaunchedEffect(size) { if (size != null) act(obj("room" to room())) }

    val info = about
    val tabs = info?.get("tabs").list().map { it.jsonObject }
    val tab = tabs.find { it["id"].text() == info?.get("tab").text() }
    val screen = info?.get("screen") as? JsonObject

    Column(modifier.fillMaxSize()) {
        if (!device) BrowserBar(tab, tabs, ::act)
        if (problem.isNotEmpty()) Problem(problem, Modifier.padding(12.dp, 4.dp))
        if (side?.lost == true) Muted(stringResource(R.string.reconnecting), Modifier.padding(12.dp, 4.dp))
        BoxWithConstraints(Modifier.weight(1f).fillMaxWidth().background(colors.bg)) {
            val width = (constraints.maxWidth / density).toInt()
            val height = (constraints.maxHeight / density).toInt()
            LaunchedEffect(width, height) { if (width > 0 && height > 0) size = width to height }
            val shown = frame
            when {
                device && screen == null -> Column(Modifier.fillMaxSize().padding(16.dp)) {
                    info?.get("obstacle")?.text()?.takeIf { it.isNotEmpty() }?.let { Problem(it) }
                    for (found in info?.get("devices").list().map { it.jsonObject }) {
                        Row(Modifier.fillMaxWidth().heightIn(min = 56.dp), verticalAlignment = Alignment.CenterVertically) {
                            Text("${found["name"].text()} · ${found["version"].text()}", Modifier.weight(1f))
                            TextButton({ act(obj("start" to found["id"].text())) }) { Text(stringResource(R.string.start)) }
                        }
                    }
                    if (info != null && info["devices"].list().isEmpty()) Muted(stringResource(R.string.no_devices))
                }
                !device && info != null && tabs.isEmpty() -> Centered(stringResource(if (info["available"].flag()) R.string.no_pages else R.string.no_browser))
                shown == null -> Centered(screen?.get("error").text().ifEmpty { stringResource(R.string.loading) })
                else -> {
                    val pageWidth = if (device) shown.width else tab?.get("size").number(0).toInt()
                    val pageHeight = if (device) shown.height else tab?.get("size").number(1).toInt()
                    val slop = LocalViewConfiguration.current.touchSlop
                    Image(
                        shown, stringResource(R.string.remote_picture),
                        Modifier.fillMaxSize().pointerInput(device, pageWidth, pageHeight) {
                            fun at(p: Offset) = part(p, this.size.width.toFloat(), this.size.height.toFloat(), pageWidth, pageHeight)
                            awaitEachGesture {
                                val down = awaitFirstDown()
                                val from = at(down.position) ?: return@awaitEachGesture
                                var last = down.position
                                var moved = false
                                if (device) act(obj("touch" to obj("x" to from.x, "y" to from.y, "down" to true)))
                                while (true) {
                                    val change = awaitPointerEvent().changes.firstOrNull { it.id == down.id } ?: break
                                    val delta = change.positionChange()
                                    last = change.position
                                    moved = moved || (change.position - down.position).getDistance() > slop
                                    change.consume()
                                    if (!change.pressed) break
                                    if (device) at(last)?.let { act(obj("touch" to obj("x" to it.x, "y" to it.y, "down" to true))) }
                                    else if (moved && delta != Offset.Zero) {
                                        val scale = minOf(this@pointerInput.size.width / pageWidth.toFloat(), this@pointerInput.size.height / pageHeight.toFloat())
                                        act(obj("input" to obj("wheel" to obj("x" to from.x * pageWidth, "y" to from.y * pageHeight, "dx" to -delta.x / scale, "dy" to -delta.y / scale))))
                                    }
                                }
                                val end = at(last) ?: from
                                if (device) act(obj("touch" to obj("x" to end.x, "y" to end.y, "down" to false)))
                                else if (!moved) for (kind in listOf("down", "up")) act(obj("input" to obj(kind to obj("x" to from.x * pageWidth, "y" to from.y * pageHeight, "clicks" to 1))))
                            }
                        },
                        contentScale = ContentScale.Fit,
                    )
                }
            }
        }
        if (device && screen != null) {
            Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()), Arrangement.SpaceEvenly) {
                for ((key, label) in listOf("back" to R.string.back, "home" to R.string.home, "recents" to R.string.recents)) {
                    TextButton({ act(obj("key" to key)) }) { Text(stringResource(label)) }
                }
                TextButton({ act("rotate") }) { Text(stringResource(R.string.rotate)) }
                if (screen["waiting"].flag()) TextButton({ act("release") }) { Text(stringResource(R.string.release)) }
                TextButton({ act(obj("stop" to screen["id"].text())) }) { Text(stringResource(R.string.turn_off), color = colors.er) }
            }
        }
        if (frame != null) Typing(device, ::act)
    }

    val dialog = tab?.get("dialog") as? JsonObject
    if (dialog != null) {
        var answer by remember(dialog) { mutableStateOf(dialog["answer"].text()) }
        Sheet(stringResource(R.string.page_asks), { act(obj("answer" to obj("accept" to false, "text" to null))) }, "OK", onConfirm = {
            act(obj("answer" to obj("accept" to true, "text" to answer)))
        }) {
            Text(dialog["text"].text())
            if (dialog["kind"].text() == "prompt") Field(answer, { answer = it }, stringResource(R.string.own_answer))
        }
    }
    val choice = tab?.get("choice") as? JsonObject
    if (choice != null) {
        Sheet(stringResource(R.string.choose), { act(obj("choose" to null)) }, "OK", enabled = false, onConfirm = {}) {
            choice["options"].list().map { it.jsonObject }.forEachIndexed { i, option ->
                Text(option["text"].text(), Modifier.fillMaxWidth().clickable(enabled = !option["disabled"].flag()) { act(obj("choose" to i)) }.padding(vertical = 10.dp))
            }
        }
    }
}

@Composable
private fun BrowserBar(tab: JsonObject?, tabs: List<JsonObject>, act: (Any) -> Unit) {
    val url = tab?.get("url").text()
    var address by remember(url) { mutableStateOf(url) }
    fun go() {
        val to = address.trim()
        if (to.isEmpty()) return
        val full = if ("://" in to) to else "http://$to"
        act(obj((if (tab == null) "open" else "go") to full))
    }
    if (tabs.size > 1) Row(Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = 8.dp)) {
        for (one in tabs) {
            val id = one["id"].text()
            FilterChip(one === tab || id == tab?.get("id").text(), { act(obj("tab" to id)) }, {
                Text(one["title"].text().ifEmpty { one["url"].text() }, Modifier.widthIn(max = 160.dp), maxLines = 1, overflow = TextOverflow.Ellipsis)
            }, Modifier.padding(end = 6.dp), trailingIcon = { Mark(Glyph.Close, 16.dp, modifier = Modifier.clickable { act(obj("close" to id)) }) })
        }
    }
    Row(Modifier.padding(end = 8.dp), verticalAlignment = Alignment.CenterVertically) {
        Tap(Glyph.Back, stringResource(R.string.back)) { act(obj("step" to -1)) }
        Tap(Glyph.Right, stringResource(R.string.forward)) { act(obj("step" to 1)) }
        Tap(Glyph.Reload, stringResource(R.string.refresh)) { act("reload") }
        Field(address, { address = it }, stringResource(R.string.address), mono = true, onDone = ::go)
    }
}

@Composable
private fun Typing(device: Boolean, act: (Any) -> Unit) {
    var text by remember { mutableStateOf("") }
    fun key(name: String, web: String) = act(if (device) obj("key" to name) else obj("input" to obj("key" to obj("key" to web, "modifiers" to 0))))
    fun send() {
        if (text.isEmpty()) return key("enter", "Enter")
        act(if (device) obj("type" to text) else obj("input" to obj("text" to text)))
        text = ""
    }
    Row(Modifier.padding(8.dp), verticalAlignment = Alignment.CenterVertically) {
        Field(text, { text = it }, stringResource(R.string.type_text), Modifier.weight(1f), onDone = ::send)
        TextButton({ key("backspace", "Backspace") }) { Text("⌫") }
        TextButton(::send) { Text("⏎") }
    }
}
