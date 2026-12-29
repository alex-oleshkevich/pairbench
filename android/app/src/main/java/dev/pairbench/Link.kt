package dev.pairbench

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.json.*
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import java.util.UUID
import java.util.zip.GZIPInputStream
import okio.ByteString

interface Store {
    fun get(name: String): String?
    fun put(name: String, value: String?)
}

enum class Status { Out, Connecting, Open, Refused }

const val SILENCE = 25_000L

/** Only the last piece of a large message is shorter. */
const val PIECE = 32 * 1024
const val BEAT = 10_000L
const val LONGEST_PAUSE = 10_000L

/** Everything here runs on the thread of [scope]. */
class Link(private val scope: CoroutineScope, private val client: WebSocket.Factory, private val store: Store, private val say: (Int) -> String) {
    var host = store.get("host").orEmpty()
        private set
    var key = store.get("key").orEmpty()
        private set
    var status by mutableStateOf(if (key.isEmpty()) Status.Out else Status.Connecting)
        private set
    val workers = mutableStateMapOf<String, Worker>()
    val rows = mutableStateMapOf<String, Row>()
    var current by mutableStateOf<String?>(null)
        private set
    var copy by mutableStateOf(Copy())
        private set
    var beside by mutableStateOf<String?>(null)
        private set
    var besideCopy by mutableStateOf(Copy())
        private set
    var commands by mutableStateOf(load())
        private set
    var problem by mutableStateOf<String?>(null)
    var version by mutableStateOf("")
        private set
    var visible = false
        set(value) {
            field = value
            watch()
            if (value) seen()
        }
    var notify = false
        set(value) {
            field = value
            watch()
        }
    var word: (String) -> String = { it }
    var onRow: (Row?, Row) -> Unit = { _, _ -> }
    var onRequests: (String, List<Request>) -> Unit = { _, _ -> }
    var onFlow: (String) -> Unit = {}

    /** Counts what was put back into a draft, so that the message box reads it again. */
    val returned = mutableStateMapOf<String, Int>()
    /** Texts this process has sent, for those that come back unsent. */
    private val mine = HashSet<String>()
    private val copies = LinkedHashMap<String, Copy>(16, .75f, true)
    private val answers = HashMap<String, CompletableDeferred<String>>()
    /** Waiting sessions whose request has come: no need to watch them any longer. */
    private val heard = HashSet<String>()
    private var socket: WebSocket? = null
    private var pause = 250L
    private var silence: Job? = null
    private var retry: Job? = null
    private var beat: Job? = null

    init {
        commands.forEach { prompt(it.what)?.let { said -> mine += said.text } }
    }

    fun reread(session: String) {
        returned[session] = (returned[session] ?: 0) + 1
    }

    /** The message in a command. */
    private fun prompt(what: JsonElement): Queued? {
        val ask = (what as? JsonObject)?.get("ask") as? JsonObject ?: return null
        val create = ask["create"] as? JsonArray
        val to = (ask["to"] as? JsonArray)?.getOrNull(1) as? JsonObject
        val said = create?.getOrNull(1) ?: (to?.get("submit") as? JsonObject)?.get("prompt")
        return said?.let(::words)
    }

    private fun words(prompt: JsonElement): Queued? =
        (prompt as? JsonObject)?.takeIf { "text" in it }?.let { JSON.decodeFromJsonElement(Queued.serializer(), it) }

    /** Puts a message that was not sent back where it was written. */
    private fun giveBack(session: String?, prompt: Queued) {
        val text = prompt.goal?.let { "/goal $it" } ?: prompt.text
        val name = if (session == null) "new" else "draft.$session"
        val old = store.get(name).orEmpty()
        if (text !in old) store.put(name, if (old.isEmpty()) text else "$old\n\n$text")
        if (session == null) return
        val files = attachments(prompt).map { (path, image) -> "${if (image) "i" else "f"}$path" }
        if (files.isNotEmpty()) store.put("back.$session", (store.get("back.$session")?.lines().orEmpty() + files).distinct().joinToString("\n"))
        reread(session)
    }

    fun start() {
        if (key.isNotEmpty() && socket == null) connect()
        if (beat == null) beat = scope.launch {
            while (isActive) {
                delay(BEAT)
                socket?.send("\"beat\"")
            }
        }
    }

    fun stop() {
        beat?.cancel()
        retry?.cancel()
        silence?.cancel()
        socket?.cancel()
        socket = null
        beat = null
    }

    fun enter(host: String, key: String) {
        stop()
        if (host != this.host) forgetAll()
        this.host = host
        this.key = key
        store.put("host", host)
        store.put("key", key)
        status = Status.Connecting
        start()
    }

    fun leave() {
        stop()
        key = ""
        store.put("key", null)
        forgetAll()
        status = Status.Out
    }

    private fun forgetAll() {
        keep(emptyList())
        rows.clear()
        workers.clear()
        copies.clear()
        heard.clear()
        current = null
        copy = Copy()
        beside = null
    }

    /** The network or the person is back: no reason to wait. */
    fun hurry() {
        if (status == Status.Connecting && retry?.isActive == true) {
            pause = 250
            connect()
        }
    }

    fun open(id: String?) {
        if (id != current) beside = null
        current = id
        copy = if (id == null) Copy() else copies.getOrPut(id) { Copy() }
        trim()
        watch()
        seen()
    }

    private fun trim() {
        copies.keys.toList().dropLast(10).filter { it != current && it != beside }.forEach(copies::remove)
    }

    fun openBeside(id: String?) {
        beside = id
        if (id != null) besideCopy = copies.getOrPut(id) { Copy() }
        watch()
        seen()
    }

    fun go(id: String) {
        val main = rows[id]?.beside
        open(main ?: id)
        if (main != null) openBeside(id)
    }

    private fun seen() {
        for (id in listOfNotNull(current, beside)) if (visible && rows[id]?.unread == true) to(id, Do.unread(false))
    }

    fun to(session: String, what: JsonElement, worker: String? = rows[session]?.worker, secret: Boolean = false) {
        if (worker == null) return
        val submit = (what as? JsonObject)?.get("submit")
        val message = submit?.jsonObject?.get("prompt")?.jsonObject?.get("text")?.jsonPrimitive?.content
        command(worker, Out.to(session, what), session.takeIf { message != null }, message, secret)
        // There may be another request behind the answered one.
        if ((what as? JsonObject)?.containsKey("answer") == true && heard.remove(session)) watch()
    }

    fun switchTo(session: String, agent: String, model: String? = null, effort: String? = null) {
        val worker = rows[session]?.worker ?: return
        command(worker, Out.switch(session, agent, model, effort))
    }

    suspend fun rewound(session: String, item: String, files: Boolean) {
        val worker = rows[session]?.worker ?: error(say(R.string.session_gone))
        answer(command(worker, Out.rewind(session, item, files)))
    }

    suspend fun create(worker: String, session: JsonObject, prompt: JsonObject): String =
        answer(command(worker, Out.create(session, prompt)))

    suspend fun copyOf(session: String, how: JsonElement): String {
        val worker = rows[session]?.worker ?: error(say(R.string.session_gone))
        return answer(command(worker, Out.to(session, how)))
    }

    fun addProject(worker: String, dir: String) {
        command(worker, Out.addProject(dir))
    }

    fun importTalk(worker: String, file: String): String {
        val session = UUID.randomUUID().toString()
        command(worker, Out.import(session, file))
        return session
    }

    private suspend fun answer(id: String): String = CompletableDeferred<String>().also { answers[id] = it }.await()

    private fun command(worker: String, what: JsonElement, session: String? = null, message: String? = null, secret: Boolean = false): String {
        val command = Command(UUID.randomUUID().toString(), worker, what, session, message, secret = secret)
        keep(commands + command)
        prompt(what)?.let { mine += it.text }
        if (status == Status.Open) send(Out.command(command))
        return command.id
    }

    private fun load(): List<Command> = runCatching {
        // Those that are done were on their way to the screen, which is read anew.
        JSON.decodeFromString(ListSerializer(Command.serializer()), store.get("outbox") ?: "[]").filter { !it.done }
    }.getOrDefault(emptyList())

    private fun keep(next: List<Command>) {
        commands = next
        // An answer to a secret question is kept in memory only.
        store.put("outbox", JSON.encodeToString(ListSerializer(Command.serializer()), next.filterNot { it.secret }))
    }

    private fun send(message: JsonElement) {
        socket?.send(message.toString())
    }

    private fun watch() {
        if (status != Status.Open) return
        // The host counts a watched session as looked at, so nothing is watched longer than needed.
        val wanted = buildSet {
            if (visible) current?.let(::add)
            if (visible) beside?.let(::add)
            if (notify) rows.values.filter { it.state == "waiting" && it.id !in heard }.forEach { add(it.id) }
        }
        send(Out.watch(wanted.associateWith { copies.getOrPut(it) { Copy() }.place }))
    }

    private fun connect() {
        retry?.cancel()
        socket?.cancel()
        val url = host.replaceFirst("http", "ws") + "/ws/client"
        val listener = object : WebSocketListener() {
            val pieces = okio.Buffer()

            override fun onMessage(webSocket: WebSocket, text: String) = take(webSocket, Result.success(text))
            // Unpacked on the socket's own thread, so the order is the one of arrival.
            override fun onMessage(webSocket: WebSocket, bytes: ByteString) {
                pieces.write(bytes)
                if (bytes.size == PIECE) return on(webSocket) { listen() }
                val small = pieces.readByteArray()
                take(webSocket, runCatching { GZIPInputStream(small.inputStream()).reader().readText() })
            }
            override fun onClosing(webSocket: WebSocket, code: Int, reason: String) = on(webSocket) { lost() }
            override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) = on(webSocket) {
                if (response?.code == 403) problem = say(R.string.wrong_address)
                lost()
            }
        }
        // Queued before anything else can be: the host refuses a socket that opens with another message.
        socket = client.newWebSocket(okhttp3.Request.Builder().url(url).build(), listener).apply { send(Out.hello(key).toString()) }
        listen()
    }

    private fun take(from: WebSocket, text: Result<String>) = on(from) {
        listen()
        runCatching { hear(JSON.parseToJsonElement(text.getOrThrow())) }
            .onFailure { problem = "${say(R.string.bad_message)} ${it.message}" }
    }

    private fun on(from: WebSocket, work: () -> Unit) {
        scope.launch { if (from === socket) work() }
    }

    private fun listen() {
        silence?.cancel()
        silence = scope.launch {
            delay(SILENCE)
            lost()
        }
    }

    private fun lost() {
        socket?.cancel()
        socket = null
        silence?.cancel()
        if (status == Status.Refused || status == Status.Out) return
        status = Status.Connecting
        retry = scope.launch {
            delay(pause)
            pause = minOf(pause * 2, LONGEST_PAUSE)
            connect()
        }
    }

    fun hear(message: JsonElement) {
        val (kind, body) = (message as? JsonObject)?.entries?.firstOrNull() ?: return
        when (kind) {
            "list" -> {
                pause = 250
                val first = status != Status.Open
                status = Status.Open
                val list = body.jsonObject
                list["version"]?.jsonPrimitive?.content?.let { version = it }
                if (first && problem?.contains(say(R.string.no_link_to_host)) == true) problem = null
                val sessions = JSON.decodeFromJsonElement(ListSerializer(Row.serializer()), list.getValue("sessions"))
                val ids = sessions.map { it.id }.toSet()
                rows.keys.filter { it !in ids }.forEach(::forget)
                sessions.forEach(::took)
                val known = list.getValue("workers").jsonObject
                workers.keys.filter { it !in known }.forEach(workers::remove)
                known.values.forEach(::worker)
                if (!first) return
                watch()
                commands.filter { !it.done }.forEach { send(Out.command(it)) }
            }
            "step" -> {
                val step = JSON.decodeFromJsonElement<Step>(body)
                val id = step.update.session
                val own = copies[id] ?: return
                if (!own.apply(step)) watch()
                step.update.head?.let { onRequests(id, it.requests) }
                settle(id, own)
                if (own.head?.requests?.isNotEmpty() == true && rows[id]?.state == "waiting" && heard.add(id)) watch()
            }
            "row" -> {
                val row = JSON.decodeFromJsonElement<Row>(body)
                val was = rows[row.id]?.state
                took(row)
                if (row.state != "waiting") heard.remove(row.id)
                if (row.id == current || row.id == beside) seen()
                if (notify && (was == "waiting") != (row.state == "waiting")) watch()
            }
            "worker" -> worker(body)
            "no_worker" -> workers.remove(body.jsonPrimitive.content)
            "gone" -> forget(body.jsonPrimitive.content)
            "accepted" -> {
                val id = body.jsonPrimitive.content
                keep(commands.map { if (it.id == id) it.copy(accepted = true) else it })
            }
            "done" -> done(body.jsonObject.getValue("id").jsonPrimitive.content, body.jsonObject.getValue("answer").jsonObject)
            "news" -> {
                val news = body.jsonObject["news"] as? JsonObject
                val said = news?.get("message") as? JsonArray
                if (said != null && said[0].jsonPrimitive.content != "info") problem = word(said[1].jsonPrimitive.content)
                // A refused message stays in the conversation, so only an unsent one goes back to the box.
                val back = news?.get("unsent") as? JsonArray
                val prompt = back?.getOrNull(1)?.let(::words)
                // Every client hears of it, only the one that sent it takes it back.
                if (prompt != null && mine.remove(prompt.text)) giveBack(back[0].jsonPrimitive.content, prompt)
            }
            "refused" -> {
                status = Status.Refused
                socket?.cancel()
                socket = null
                silence?.cancel()
            }
        }
    }

    private fun worker(body: JsonElement) {
        val worker = JSON.decodeFromJsonElement<Worker>(body)
        val old = workers.put(worker.name, worker)
        if (old != null && worker.failed > old.failed) onFlow("failed")
        else if (old != null && worker.waiting > old.waiting) onFlow("waiting")
    }

    private fun took(row: Row) {
        val old = rows[row.id]
        rows[row.id] = row
        onRow(old, row)
    }

    private fun done(id: String, answer: JsonObject) {
        val error = answer["Err"]?.jsonPrimitive?.content?.let(word)
        val waiting = answers.remove(id)
        val sent = commands.find { it.id == id }
        val prompt = sent?.let { prompt(it.what) }
        // Who waits for a new session still has what it was to be told.
        if (prompt != null && error != null && (sent.message != null || waiting == null)) giveBack(sent.session, prompt)
        // A new session that was asked for before the process died.
        else if (prompt != null && sent.message == null && store.get("new") == prompt.text) store.put("new", null)
        if (error != null) {
            if (waiting != null) waiting.completeExceptionally(RuntimeException(error)) else problem = error
        } else {
            waiting?.complete(answer["Ok"]?.jsonPrimitive?.content.orEmpty())
        }
        keep(commands.filter { it.id != id || (it.message != null && error == null) }.map { if (it.id == id) it.copy(accepted = true, done = true) else it })
        // It is in the conversation by then, or will never be.
        scope.launch {
            delay(3000)
            keep(commands.filter { it.id != id })
        }
    }

    private fun settle(session: String, own: Copy) {
        if (commands.none { it.done && it.session == session }) return
        val there = own.entries.takeLast(20).filter { it.kind == "user" }.map { it.item.text } + own.head?.meta?.queue.orEmpty().map { it.text }
        keep(commands.filterNot { it.done && it.session == session && it.message in there })
    }

    private fun forget(id: String) {
        rows.remove(id)
        copies.remove(id)
        if (beside == id) beside = null
        if (current == id) open(null)
    }
}
