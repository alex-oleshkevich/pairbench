package dev.pairbench

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.*
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import java.io.IOException
import java.net.URLEncoder
import java.util.concurrent.TimeUnit

open class Api(client: OkHttpClient, private val link: Link, private val say: (Int) -> String) {
    // A clone or a long command of the worker answers after minutes.
    private val patient = client.newBuilder().readTimeout(10, TimeUnit.MINUTES).build()

    var word: (String) -> String = { it }

    open suspend fun post(path: String, body: JsonElement, host: String = link.host, key: String = link.key): JsonElement = withContext(Dispatchers.IO) {
        val request = Request.Builder().url(host + path)
            .post(body.toString().toRequestBody("application/json".toMediaType()))
            .apply { if (key.isNotEmpty()) header("authorization", "Bearer $key") }
            .build()
        val (code, text) = try {
            patient.newCall(request).execute().use { it.code to it.body.string() }
        } catch (_: IOException) {
            error(say(R.string.no_link_to_host))
        }
        if (code == 403) error(say(if (key.isEmpty()) R.string.wrong_address else R.string.refused))
        val said = runCatching { JSON.parseToJsonElement(text).jsonObject }.getOrElse {
            // The errors of a host are JSON with the same code.
            error(if (code == 422) say(R.string.old_host) else "${say(R.string.bad_message)} $code")
        }
        said["Err"]?.let { error(word(it.jsonPrimitive.content)) }
        said["Ok"] ?: JsonNull
    }

    suspend inline fun <reified T> host(name: String, about: Any? = null): T =
        JSON.decodeFromJsonElement(post("/api/host", named(name, json(about))))

    suspend inline fun <reified T> worker(worker: String, name: String, about: Any? = null): T =
        JSON.decodeFromJsonElement(post(at(worker), named(name, json(about))))

    suspend inline fun <reified T> session(row: Row, name: String, about: Any? = null, dir: String? = null): T =
        JSON.decodeFromJsonElement(post(at(row.worker), of(row.id, named(name, json(about)), dir)))

    suspend inline fun <reified T> project(worker: String, project: String, what: Any): T =
        worker(worker, "about", mapOf("project" to project, "what" to what))

    suspend inline fun <reified T> pulls(worker: String, project: String, name: String, about: Any? = null): T =
        worker(worker, "pulls", mapOf("project" to project, "what" to named(name, json(about))))

    fun at(worker: String) = "/api/worker/" + URLEncoder.encode(worker, "UTF-8").replace("+", "%20")

    suspend fun pair(host: String, code: String, name: String): String =
        post("/api/pair", obj("kind" to "client", "code" to code, "name" to name), host, "")
            .jsonObject.getValue("key").jsonPrimitive.content
}

fun of(session: String, what: JsonElement, dir: String? = null) = obj(
    "of" to JsonObject(listOfNotNull("session" to json(session), dir?.let { "dir" to json(it) }, "what" to what).toMap()),
)

/** What a person typed or pasted: a host, or a link with a code. */
data class Entrance(val host: String, val code: String?)

private fun decoded(text: String) = runCatching { java.net.URLDecoder.decode(text, "UTF-8") }.getOrDefault("")

fun entrance(text: String): Entrance? {
    var said = text.trim()
    Regex("""pairbench://pair\?(\S+)""").find(said)?.let { found ->
        val about = found.groupValues[1].split('&').associate { it.substringBefore('=') to decoded(it.substringAfter('=', "")) }
        // The older form has a whole link in `url`.
        if ("url" !in about) {
            val host = about["host"]?.takeUnless { it.startsWith("pairbench:") } ?: return null
            return entrance(host)?.copy(code = about["code"]?.takeIf { it.matches(Regex("[0-9A-Za-z]+")) })
        }
    }
    if (said.startsWith("pairbench://")) {
        said = said.removePrefix("pairbench://").removePrefix("pair?url=")
        said = decoded(said)
    }
    Regex("""https?://\S+""").find(said)?.let { said = it.value }
    if (said.isEmpty() || said.any(Char::isWhitespace)) return null
    val code = Regex("""#pair=([0-9A-Za-z]+)""").find(said)?.groupValues?.get(1)
    var host = said.substringBefore('#').trimEnd('/')
    if (!host.contains("://")) {
        val name = host.substringBefore(':').substringBefore('/')
        val local = name == "localhost" || name.endsWith(".local") || '.' !in name || name.all { it.isDigit() || it == '.' }
        host = (if (local) "http://" else "https://") + host
    }
    if (!host.startsWith("http://") && !host.startsWith("https://")) return null
    return Entrance(host, code)
}
