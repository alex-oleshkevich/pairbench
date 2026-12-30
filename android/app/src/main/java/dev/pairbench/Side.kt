package dev.pairbench

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.*
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener

/** The second socket, `/ws/terminal`, for one terminal or screen. */
class Side(
    private val scope: CoroutineScope,
    private val client: WebSocket.Factory,
    private val link: Link,
    private val worker: String,
    private val opened: Side.() -> Unit,
    private val said: (String, JsonElement) -> Unit,
    /** False if there is nothing left to come back to. */
    private val alive: suspend () -> Boolean = { true },
) {
    var lost by mutableStateOf(false)
        private set
    private var socket: WebSocket? = null
    private var pause = 250L
    private var silence: Job? = null
    private var retry: Job? = null
    private var beat: Job? = null
    private var shown = false

    fun send(message: JsonElement): Boolean = socket?.send(message.toString()) == true

    fun connect() {
        beat = beat ?: scope.launch {
            while (isActive) {
                delay(BEAT)
                socket?.send("null")
            }
        }
        socket?.cancel()
        val listener = object : WebSocketListener() {
            override fun onOpen(webSocket: WebSocket, response: Response) = on(webSocket) { opened() }
            override fun onMessage(webSocket: WebSocket, text: String) = on(webSocket) {
                listen()
                val message = JSON.parseToJsonElement(text) as? JsonObject ?: return@on
                val (kind, body) = message.entries.first()
                pause = 250
                lost = false
                shown = true
                said(kind, body)
            }
            override fun onClosing(webSocket: WebSocket, code: Int, reason: String) = on(webSocket) { broken() }
            override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) = on(webSocket) { broken() }
        }
        val asked = Request.Builder().url(link.host.replaceFirst("http", "ws") + "/ws/terminal").build()
        // Queued before anything else can be: the host drops a socket whose first message is not this.
        socket = client.newWebSocket(asked, listener).apply { send(obj("token" to link.key, "worker" to worker).toString()) }
        listen()
    }

    private fun on(from: WebSocket, work: () -> Unit) {
        scope.launch { if (from === socket) work() }
    }

    private fun listen() {
        silence?.cancel()
        silence = scope.launch {
            delay(SILENCE)
            broken()
        }
    }

    private fun drop() {
        silence?.cancel()
        socket?.cancel()
        socket = null
    }

    private fun broken() {
        drop()
        lost = true
        retry = scope.launch {
            delay(pause)
            pause = minOf(LONGEST_PAUSE, pause * 2)
            // Opening a command that has ended would run it once more.
            val there = if (shown) runCatching { alive() }.getOrElse { if (it is CancellationException) throw it; return@launch broken() } else true
            if (there) connect() else said("ended", kotlinx.serialization.json.JsonNull)
        }
    }

    fun close() {
        beat?.cancel()
        retry?.cancel()
        drop()
    }
}
