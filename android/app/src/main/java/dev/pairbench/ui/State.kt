package dev.pairbench.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.compose.runtime.*
import dev.pairbench.Api
import dev.pairbench.Artifact
import dev.pairbench.Do
import dev.pairbench.Entrance
import dev.pairbench.Link
import dev.pairbench.Model
import dev.pairbench.Rewrite
import dev.pairbench.Row
import dev.pairbench.Sources
import dev.pairbench.Store
import dev.pairbench.Ticket
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import okhttp3.OkHttpClient

data class Insert(
    val session: String, val text: String, val images: List<String> = emptyList(), val files: List<String> = emptyList(),
    val rewrite: Rewrite? = null,
)
data class Target(val path: String, val line: Int? = null, val artifact: Boolean = false)
data class Plan(val what: Pair<Long, String>?, val problem: String? = null)

/** What a message box holds that is not text: it stays when the box is not on screen. */
class Box {
    val files = mutableStateListOf<Upload>()
    var sending by mutableStateOf(false)
    var aside: List<Upload> = emptyList()
    var begun = false
}

/** What is open on this device. */
class State(val link: Link, val api: Api, val store: Store, val client: OkHttpClient, val scope: CoroutineScope) {
    var theme by mutableStateOf(store.get("theme").orEmpty())
        private set
    var background by mutableStateOf(store.get("background") == "true")
        private set
    /** The host wakes this app, so it needs no link of its own while it is closed. */
    var woken by mutableStateOf(false)
    var onBackground: (Boolean) -> Unit = {}
    var creating by mutableStateOf(false)
    var settings by mutableStateOf<String?>(null)
    var work by mutableStateOf(false)
    var tab by mutableStateOf("files")
    var split by mutableFloatStateOf(store.get("split")?.toFloatOrNull() ?: .42f)
    var insert by mutableStateOf<Insert?>(null)
    var file by mutableStateOf<Target?>(null)
    var entrance by mutableStateOf<Entrance?>(null)
    var screen by mutableStateOf<String?>(null)
    var spot by mutableStateOf(store.get("project").orEmpty())
        private set
    val chosen = mutableStateMapOf<String, String>()
    val sources = mutableStateMapOf<String, Sources>()
    var palette by mutableStateOf(false)
    var jump by mutableStateOf<Pair<String, String>?>(null)
    var moving by mutableStateOf<Row?>(null)
    var usage by mutableStateOf<Row?>(null)
    var folder by mutableStateOf<String?>(null)
    val planned = mutableStateMapOf<String, Plan>()
    val models = mutableStateMapOf<String, List<Model>>()
    val unanswered = mutableStateListOf<String>()

    suspend fun models(worker: String, agent: String) {
        val key = "$worker\n$agent"
        unanswered.remove(key)
        attempt { api.worker<List<Model>>(worker, "models", agent) }.onSuccess { models[key] = it }.onFailure { unanswered.add(key) }
    }

    private var handed by mutableStateOf<Pair<String, List<Artifact>>?>(null)

    /** Null as long as nothing is known. */
    fun artifacts(session: String) = handed?.takeIf { it.first == session }?.second

    suspend fun loadArtifacts(session: String) {
        // An older host has none.
        attempt { api.host<List<Artifact>>("artifacts", session) }.onSuccess { handed = session to it }
    }

    suspend fun address(row: Row, path: String, shared: Boolean) =
        link.host + api.host<Ticket>("ticket", mapOf("worker" to row.worker, "session" to row.id, "path" to path, "shared" to shared)).path

    private val asked = HashMap<String, Int>()
    private val boxes = HashMap<String, Box>()
    val keys = PastedKeys(this)
    /** A pasted key for the card that asks for one: its request and the value. */
    var given by mutableStateOf<Pair<String, String>?>(null)

    fun box(session: String) = boxes.getOrPut(session, ::Box)

    fun spot(key: String) {
        spot = key
        store.put("project", key)
    }

    suspend fun later(row: Row, what: Pair<Long, String>?): Boolean {
        val mine = (asked[row.id] ?: 0) + 1
        asked[row.id] = mine
        return attempt {
            api.worker<JsonArray?>(row.worker, "later", mapOf("session" to row.id, "what" to what?.let { listOf(it.first, it.second) }))
        }.onSuccess { said ->
            if (asked[row.id] == mine) planned[row.id] = Plan(said?.let { it[0].jsonPrimitive.long to it[1].jsonPrimitive.content })
        }.onFailure {
            if (asked[row.id] == mine) planned[row.id] = Plan(planned[row.id]?.what, it.message)
        }.isSuccess
    }

    fun go(session: String) {
        open(null)
        link.go(session)
    }

    /** The copy is shown only to one who has not gone elsewhere meanwhile. */
    fun duplicate(session: String) = run {
        val at = link.current
        val copy = link.copyOf(session, Do.duplicate)
        if (link.current == at) open(copy)
    }

    fun theme(value: String) {
        theme = value
        store.put("theme", value)
    }

    fun background(value: Boolean) {
        background = value
        store.put("background", value.toString())
        onBackground(value)
    }

    fun place(screen: String?) {
        val row = link.current?.let { link.rows[it] }
        if (screen != null && row != null) spot("${row.worker}\n${row.project}")
        this.screen = screen
    }

    fun open(session: String?) {
        link.open(session)
        creating = false
        settings = null
        work = false
        file = null
        screen = null
        palette = false
        folder = null
    }

    fun tell(session: String, text: String, images: List<String> = emptyList()) {
        insert = Insert(session, text, images)
        work = false
    }

    fun show(path: String, line: Int? = null, dir: String? = null, artifact: Boolean = false) {
        folder = dir
        screen = null
        file = Target(path, line, artifact)
        tab = "files"
        work = true
    }

    /** Runs a request and tells the person why it failed. */
    fun run(work: suspend () -> Unit) {
        scope.launch {
            try {
                work()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                link.problem = e.message
            }
        }
    }
}

suspend fun <T> attempt(work: suspend () -> T): Result<T> = try {
    Result.success(work())
} catch (e: CancellationException) {
    throw e
} catch (e: Exception) {
    Result.failure(e)
}

fun Context.copy(text: String) = getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("", text))

@Composable
fun now(): Long {
    val time by produceState(System.currentTimeMillis() / 1000) {
        while (true) {
            delay(30_000)
            value = System.currentTimeMillis() / 1000
        }
    }
    return time
}
