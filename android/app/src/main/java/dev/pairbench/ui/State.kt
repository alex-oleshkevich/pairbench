package dev.pairbench.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.compose.runtime.*
import dev.pairbench.Api
import dev.pairbench.Entrance
import dev.pairbench.Link
import dev.pairbench.Store
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import okhttp3.OkHttpClient

data class Insert(val session: String, val text: String, val images: List<String> = emptyList())
data class Target(val path: String, val line: Int? = null)

/** What is open on this device. */
class State(val link: Link, val api: Api, val store: Store, val client: OkHttpClient, val scope: CoroutineScope) {
    var theme by mutableStateOf(store.get("theme").orEmpty())
        private set
    var background by mutableStateOf(store.get("background") == "true")
        private set
    var onBackground: (Boolean) -> Unit = {}
    var creating by mutableStateOf(false)
    var settings by mutableStateOf<String?>(null)
    var work by mutableStateOf(false)
    var tab by mutableStateOf("files")
    var split by mutableFloatStateOf(store.get("split")?.toFloatOrNull() ?: .42f)
    var insert by mutableStateOf<Insert?>(null)
    var file by mutableStateOf<Target?>(null)
    var entrance by mutableStateOf<Entrance?>(null)

    fun theme(value: String) {
        theme = value
        store.put("theme", value)
    }

    fun background(value: Boolean) {
        background = value
        store.put("background", value.toString())
        onBackground(value)
    }

    fun open(session: String?) {
        link.open(session)
        creating = false
        settings = null
        work = false
        file = null
    }

    fun tell(session: String, text: String) {
        insert = Insert(session, text)
        work = false
    }

    fun show(path: String, line: Int? = null) {
        file = Target(path, line)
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
