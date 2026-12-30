package dev.pairbench

import kotlinx.coroutines.*
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.ByteString
import okio.ByteString.Companion.toByteString
import java.io.ByteArrayOutputStream
import java.util.zip.GZIPOutputStream
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import java.io.File
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.util.concurrent.Executors
import kotlin.concurrent.thread

private fun free() = ServerSocket(0).use { it.localPort }

/** The fake host of the web client, on a port of its own. */
class Host : AutoCloseable {
    private val script = File(System.getProperty("host.script").orEmpty())
    val port = free()
    private val process: Process

    init {
        assumeTrue("pass -Phost=/path/to/host.py", script.isFile)
        process = ProcessBuilder("uv", "run", "--with", "aiohttp", "python", script.path, "$port")
            .redirectErrorStream(true).redirectOutput(File.createTempFile("host", ".log").apply { deleteOnExit() }).start()
        val end = System.currentTimeMillis() + 20_000
        while (runCatching { Socket("127.0.0.1", port).close() }.isFailure) {
            check(System.currentTimeMillis() < end) { "the host does not listen" }
            Thread.sleep(50)
        }
    }

    override fun close() {
        process.destroy()
        process.waitFor()
    }
}

/** Stands between, so that the connection can be cut. */
private class Proxy(private val to: Int) {
    private val server = ServerSocket(0, 50, InetAddress.getByName("127.0.0.1"))
    private val sockets = mutableListOf<Socket>()
    @Volatile var up = true
    val port = server.localPort

    init {
        thread(isDaemon = true) {
            while (!server.isClosed) {
                val near = runCatching { server.accept() }.getOrNull() ?: break
                if (!up) { near.close(); continue }
                val far = Socket("127.0.0.1", to)
                synchronized(sockets) { sockets += near; sockets += far }
                for ((from, into) in listOf(near to far, far to near)) thread(isDaemon = true) {
                    runCatching { from.getInputStream().copyTo(into.getOutputStream()) }
                    runCatching { into.close() }
                }
            }
        }
    }

    fun cut() {
        up = false
        synchronized(sockets) { sockets.forEach { it.close() }; sockets.clear() }
    }

    fun close() {
        cut()
        server.close()
    }
}

class Memory : Store {
    val map = HashMap<String, String>()
    override fun get(name: String) = map[name]
    override fun put(name: String, value: String?) { if (value == null) map.remove(name) else map[name] = value }
}

class LinkTest {
    @Test fun `nothing reaches the host before the hello`() {
        val sent = mutableListOf<String>()
        val sockets = WebSocket.Factory { asked, _ ->
            object : WebSocket {
                override fun request() = asked
                override fun queueSize() = 0L
                override fun send(text: String) = sent.add(text)
                override fun send(bytes: ByteString) = false
                override fun close(code: Int, reason: String?) = true
                override fun cancel() = Unit
            }
        }
        val scope = CoroutineScope(Job())
        val store = Memory().apply { put("key", "k"); put("host", "http://127.0.0.1:1") }
        val link = Link(scope, sockets, store) { "" }.apply { start() }
        assertEquals("""{"hello":{"token":"k"}}""", sent.firstOrNull())
        sent.clear()
        val side = Side(scope, sockets, link, "w", {}, { _, _ -> })
        side.connect()
        side.send(obj("size" to 1))
        assertEquals("""{"token":"k","worker":"w"}""", sent.firstOrNull())
        scope.cancel()
    }

    private suspend fun until(what: String, check: () -> Boolean) {
        withTimeoutOrNull(20_000) { while (!check()) delay(20) } ?: fail("never: $what")
    }

    @Test fun `entering, watching, commands, and a cut connection`() {
        val host = Host()
        val proxy = Proxy(host.port)
        val thread = Executors.newSingleThreadExecutor().asCoroutineDispatcher()
        val scope = CoroutineScope(SupervisorJob() + thread)
        val client = OkHttpClient()
        val store = Memory()
        val link = Link(scope, client, store) { "#$it" }
        val api = Api(client, link) { "#$it" }
        try {
            runBlocking {
                val address = "http://127.0.0.1:${proxy.port}"

                assertTrue(runCatching { api.pair(address, "000000", "test") }.exceptionOrNull()!!.message!!.contains("wrong"))
                val key = api.pair(address, "402817", "test")
                assertEquals("k", key)
                withContext(thread) {
                    link.visible = true
                    link.enter(address, key)
                }
                until("the list") { link.status == Status.Open && link.rows.size == 4 && link.workers.isNotEmpty() }
                assertEquals("waiting", link.rows["s1"]!!.state)
                assertEquals("home-server", link.workers.keys.single())

                withContext(thread) { link.open("s0") }
                until("the conversation") { link.copy.entries.size == 7 }
                assertEquals("user", link.copy.entries[0].kind)

                withContext(thread) { link.to("s0", Do.submit(Out.prompt("первое"), false)) }
                until("the message comes back") { link.copy.entries.lastOrNull()?.item?.text == "первое" }
                until("nothing is on its way") { link.commands.isEmpty() }

                val files = api.session<List<String>>(link.rows["s0"]!!, "files")
                assertTrue("justfile" in files)

                proxy.cut()
                until("the loss is noticed") { link.status == Status.Connecting }
                withContext(thread) { link.to("s0", Do.submit(Out.prompt("пока нет связи"), false)) }
                assertEquals(1, link.commands.size)
                assertTrue("it survives the process", "пока нет связи" in store.map["outbox"]!!)
                delay(600)
                proxy.up = true
                until("sent again and heard") { link.status == Status.Open && link.copy.entries.lastOrNull()?.item?.text == "пока нет связи" }
                until("done") { link.commands.isEmpty() }
                assertEquals(1, link.copy.entries.count { it.item.text == "пока нет связи" })

                val copy = withContext(thread) { async { link.copyOf("s0", Do.duplicate) } }.await()
                until("the copy is listed") { copy in link.rows }
                withContext(thread) { link.to(copy, Do.delete) }
                until("and gone") { copy !in link.rows }
                withContext(thread) { link.to("s1", Do.answer("r", Answer.allow())) }
                until("answered") { link.rows["s1"]!!.state != "waiting" }

                withContext(thread) { link.enter(address, "not the key") }
                until("refused") { link.status == Status.Refused }
            }
        } finally {
            link.stop()
            scope.cancel()
            thread.close()
            proxy.close()
            host.close()
            client.dispatcher.executorService.shutdown()
        }
    }
}

class FramesTest {
    @Test fun `a compressed frame is unpacked in its place between text frames`() {
        lateinit var listener: WebSocketListener
        val socket = object : WebSocket {
            override fun request() = Request.Builder().url("http://host").build()
            override fun queueSize() = 0L
            override fun send(text: String) = true
            override fun send(bytes: ByteString) = true
            override fun close(code: Int, reason: String?) = true
            override fun cancel() {}
        }
        val scope = CoroutineScope(Job() + Dispatchers.Unconfined)
        val link = Link(scope, { _, heard -> listener = heard; socket }, Memory()) { "#$it" }
        fun row(title: String) = """{"row":{"id":"s","title":"$title"}}"""
        val packed = ByteArrayOutputStream().also { out -> GZIPOutputStream(out).use { it.write(row("второе").toByteArray()) } }.toByteArray()
        val seen = mutableListOf<String>()
        link.onRow = { _, now -> seen += now.title }
        link.enter("http://host", "k")
        listener.onMessage(socket, row("первое"))
        listener.onMessage(socket, packed.toByteString())
        listener.onMessage(socket, row("третье"))
        link.stop()
        scope.cancel()
        assertEquals(listOf("первое", "второе", "третье"), seen)
        assertNull(link.problem)
    }

    @Test fun `pieces of a large message are put together`() {
        lateinit var listener: WebSocketListener
        val socket = object : WebSocket {
            override fun request() = Request.Builder().url("http://host").build()
            override fun queueSize() = 0L
            override fun send(text: String) = true
            override fun send(bytes: ByteString) = true
            override fun close(code: Int, reason: String?) = true
            override fun cancel() {}
        }
        val scope = CoroutineScope(Job() + Dispatchers.Unconfined)
        val link = Link(scope, { _, heard -> listener = heard; socket }, Memory()) { "#$it" }
        val random = java.util.Random(1)
        val title = String(CharArray(200_000) { 'a' + random.nextInt(26) })
        val packed = ByteArrayOutputStream().also { out -> GZIPOutputStream(out).use { it.write("""{"row":{"id":"s","title":"$title"}}""".toByteArray()) } }.toByteArray()
        assertTrue(packed.size > 2 * PIECE)
        val seen = mutableListOf<String>()
        link.onRow = { _, now -> seen += now.title }
        link.enter("http://host", "k")
        for (from in packed.indices step PIECE) listener.onMessage(socket, packed.copyOfRange(from, minOf(from + PIECE, packed.size)).toByteString())
        link.stop()
        scope.cancel()
        assertEquals(listOf(title), seen)
        assertNull(link.problem)
    }
}
