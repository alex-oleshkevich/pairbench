package dev.pairbench

import kotlinx.serialization.Serializable
import kotlinx.serialization.SerialName
import kotlinx.serialization.json.*

val JSON = Json { ignoreUnknownKeys = true; coerceInputValues = true; explicitNulls = false }

@Serializable data class Place(val epoch: String = "", val number: Long = 0)

@Serializable data class Item(
    val id: String,
    val kind: String,
    val text: String = "",
    val images: List<String> = emptyList(),
    val name: String = "",
    val title: String = "",
    val tool: String = "",
    val status: String = "",
    val output: String? = null,
    val diff: String? = null,
    val level: String = "info",
    val updated: Long? = null,
)

@Serializable data class Question(
    val id: String = "",
    val header: String = "",
    val text: String,
    val options: List<List<String>> = emptyList(),
    val multiple: Boolean = false,
)

@Serializable data class RequestKind(
    val kind: String,
    val command: String = "",
    val paths: List<String> = emptyList(),
    val diff: String = "",
    val path: String = "",
    val text: String = "",
    val questions: List<Question> = emptyList(),
    val url: String = "",
    val detail: String = "",
    val subject: String = "",
) {
    val shown: String
        get() = when (kind) {
            "command", "outside" -> command
            "edit" -> diff.ifEmpty { paths.joinToString("\n") }
            "read" -> path
            "plan" -> text
            "link" -> url
            "other" -> detail
            else -> ""
        }
}

@Serializable data class Choice(val id: String, val label: String, val allows: Boolean = false)

@Serializable data class Request(
    val id: String,
    val title: String = "",
    val reason: String = "",
    val kind: RequestKind,
    val options: List<Choice> = emptyList(),
)

@Serializable data class Tuning(val effort: String? = null, val fast: Boolean = false)
@Serializable data class Switch(val agent: String, val model: String? = null)
@Serializable data class Queued(val text: String = "")
@Serializable data class Usage(val context: Long = 0, val window: Long = 0)
@Serializable data class Model(
    val id: String,
    val name: String = id,
    val description: String = "",
    val efforts: List<String> = emptyList(),
    val fast: String? = null,
)
@Serializable data class BackTask(val id: String, val title: String)
@Serializable data class PlanEntry(val text: String, val status: String = "pending")

@Serializable data class Meta(
    val id: String = "",
    val cwd: String = "",
    val tuning: Tuning = Tuning(),
    val goal: String? = null,
    val snapshots: Map<String, String> = emptyMap(),
    val updated: Long = 0,
    val mode: String = "smart",
    val model: String? = null,
    @SerialName("in_turn") val inTurn: Boolean = false,
    val queue: List<Queued> = emptyList(),
    @SerialName("queue_paused") val queuePaused: Boolean = false,
    val switch: Switch? = null,
    val usage: Usage = Usage(),
)

@Serializable data class Head(
    val meta: Meta = Meta(),
    val requests: List<Request> = emptyList(),
    val tasks: List<BackTask> = emptyList(),
    val plan: List<PlanEntry> = emptyList(),
    val models: List<Model> = emptyList(),
    @SerialName("agent_commands") val agentCommands: List<Model> = emptyList(),
    @SerialName("current_model") val currentModel: String? = null,
    @SerialName("status_line") val statusLine: String = "",
    val interrupting: Boolean = false,
)

@Serializable data class Update(val session: String, val head: Head? = null, val items: List<JsonArray> = emptyList(), val all: Boolean = false)
@Serializable data class Step(val epoch: String, val from: Long, val to: Long, val update: Update)

@Serializable data class Row(
    val id: String,
    val worker: String = "",
    val title: String = "",
    val agent: String = "",
    val project: String = "",
    val branch: String? = null,
    val state: String = "ready",
    val unread: Boolean = false,
    val archived: Boolean = false,
    val updated: Long = 0,
    val folder: String? = null,
    val beside: String? = null,
)

@Serializable data class AgentInfo(val id: String, val name: String = id, val installed: Boolean = true)
@Serializable data class Worker(
    val name: String,
    val agents: List<AgentInfo> = emptyList(),
    val projects: List<String> = emptyList(),
    val online: Boolean = false,
)

@Serializable data class Commit(val hash: String, val time: Long = 0, val subject: String = "")
@Serializable data class Changes(val text: String = "", val generated: List<String> = emptyList())
@Serializable data class Check(val name: String, val outcome: String, val url: String = "")
@Serializable data class Remark(val author: String = "", val text: String = "", val place: JsonArray? = null, val resolved: Boolean = false)
@Serializable data class Pull(
    val number: Long,
    val title: String = "",
    val url: String = "",
    val state: String = "open",
    val base: String = "",
    val head: String = "",
    val commit: String = "",
    val unpushed: Int = 0,
    val review: String = "",
    val conflicts: Boolean = false,
    val checks: List<Check> = emptyList(),
    val remarks: List<Remark> = emptyList(),
)
@Serializable data class PullInfo(val remote: Boolean = false, val branch: String? = null, val base: String? = null, val dirty: Int = 0, val pull: Pull? = null)
@Serializable data class DeviceKey(val id: String, val kind: String = "client", val name: String = "", val created: Long = 0, val seen: Long = 0)
@Serializable data class Offer(val pin: String, val code: String, val until: Long, val url: String, val link: String)
@Serializable data class Ticket(val path: String)
@Serializable data class Folders(val dir: String, val git: Boolean = false, val folders: List<JsonArray> = emptyList())
@Serializable data class Live(val id: String, val command: String? = null)
@Serializable data class About(val prepare: String? = null, val buttons: Map<String, String> = emptyMap())
@Serializable data class Project(val trusted: Boolean = false, val about: About = About())

@Serializable data class Command(
    val id: String,
    val worker: String,
    val what: JsonElement,
    val session: String? = null,
    val message: String? = null,
    val accepted: Boolean = false,
    val done: Boolean = false,
)

fun obj(vararg pairs: Pair<String, Any?>): JsonObject = JsonObject(pairs.associate { it.first to json(it.second) })

fun json(value: Any?): JsonElement = when (value) {
    null -> JsonNull
    is JsonElement -> value
    is String -> JsonPrimitive(value)
    is Number -> JsonPrimitive(value)
    is Boolean -> JsonPrimitive(value)
    is List<*> -> JsonArray(value.map(::json))
    is Map<*, *> -> JsonObject(value.entries.associate { it.key as String to json(it.value) })
    else -> error("not JSON: $value")
}

object Out {
    fun hello(token: String) = obj("hello" to obj("token" to token))
    fun watch(places: Map<String, Place>) = obj("watch" to places.mapValues { obj("epoch" to it.value.epoch, "number" to it.value.number) })
    fun command(c: Command) = obj("command" to obj("id" to c.id, "worker" to c.worker, "what" to c.what))

    fun to(session: String, what: JsonElement) = obj("ask" to obj("to" to listOf(session, what)))
    fun create(session: JsonObject, prompt: JsonObject) = obj("ask" to obj("create" to listOf(session, prompt)))
    fun switch(session: String, agent: String, model: String?) = obj("own" to obj("switch" to obj("session" to session, "to" to obj("agent" to agent, "model" to model))))
    fun rewind(session: String, item: String, files: Boolean) = obj("own" to obj("rewind" to obj("session" to session, "item" to item, "files" to files)))

    fun newSession(dir: String, agent: String, mode: String, worktree: Boolean) = obj(
        "dir" to dir, "extra" to emptyList<String>(), "agent" to agent, "mode" to mode, "model" to null,
        "team" to obj("kind" to "single"), "tuning" to obj("effort" to null, "fast" to false),
        "place" to if (worktree) "new_worktree" else "local",
    )

    fun prompt(text: String, images: List<String> = emptyList(), context: String = "", goal: String? = null) = JsonObject(
        buildMap {
            put("text", json(text))
            if (images.isNotEmpty()) put("images", json(images))
            if (context.isNotEmpty()) put("context", json(context))
            if (goal != null) put("goal", json(goal))
        },
    )
}

object Do {
    val stop: JsonElement = JsonPrimitive("stop")
    val duplicate: JsonElement = JsonPrimitive("duplicate")
    val resumeQueue: JsonElement = JsonPrimitive("resume_queue")
    val dropGoal: JsonElement = JsonPrimitive("drop_goal")
    val delete: JsonElement = JsonPrimitive("delete")

    fun submit(prompt: JsonObject, now: Boolean) = obj("submit" to obj("prompt" to prompt, "when" to if (now) "now" else "next", "terminal" to null))
    fun answer(request: String, answer: JsonObject, forSession: Boolean = false) =
        obj("answer" to obj("request" to request, "answer" to answer, "remember" to if (forSession) "session" else "once"))
    fun mode(mode: String) = obj("mode" to mode)
    fun unread(value: Boolean) = obj("unread" to value)
    fun sendNow(at: Int, text: String) = obj("send_now" to obj("at" to at, "text" to text))
    fun unqueue(at: Int, text: String) = obj("unqueue" to obj("at" to at, "text" to text))
    fun edit(at: Int, text: String) = obj("edit" to obj("at" to at, "text" to text))
    fun rename(title: String) = obj("rename" to title)
    fun folder(folder: String?) = obj("folder" to folder)
    fun done(done: Boolean) = obj("done" to done)
    fun models(model: String?, tuning: Tuning) = obj(
        "models" to obj("model" to model, "team" to obj("kind" to "single"), "tuning" to obj("effort" to tuning.effort, "fast" to tuning.fast)),
    )
}

object Answer {
    fun allow() = obj("allow" to obj("command" to null))
    fun deny() = obj("deny" to obj("feedback" to null))
    fun option(id: String) = obj("option" to id)
    fun questions(answers: List<List<String>>) = obj("questions" to answers)
}

// The worker reads a question without anything to tell as its bare name, except `rules`.
fun named(name: String, about: JsonElement = JsonNull): JsonElement =
    if (about is JsonNull && name != "rules") JsonPrimitive(name) else obj(name to about)
