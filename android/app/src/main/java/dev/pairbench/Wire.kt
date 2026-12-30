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
    val input: JsonElement? = null,
    val context: String? = null,
    val goal: String? = null,
    val level: String = "info",
    val updated: Long? = null,
    val parent: String? = null,
    val started: Long = 0,
)

@Serializable data class Question(
    val id: String = "",
    val header: String = "",
    val text: String,
    val options: List<List<String>> = emptyList(),
    val multiple: Boolean = false,
    val secret: Boolean = false,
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
@Serializable data class Switch(val agent: String, val model: String? = null, val effort: String? = null)
@Serializable data class Queued(val text: String = "", val images: List<String> = emptyList(), val context: String? = null, val goal: String? = null)
@Serializable data class Editing(val at: Int, val queued: Queued, val before: String = "")
@Serializable data class Rewrite(val item: String, val files: Boolean, val before: String = "")
@Serializable data class Usage(
    val context: Long = 0,
    val window: Long = 0,
    val input: Long = 0,
    val output: Long = 0,
    val cached: Long = 0,
    val cost: Double? = null,
    val estimated: Boolean = false,
    val unpriced: Boolean = false,
)
@Serializable data class Limit(val minutes: Long = 0, val used: Double = 0.0, val resets: Long = 0, val full: Boolean = false)
@Serializable data class Extra(val dir: String, val seen: String? = null)
@Serializable data class LastTurn(val seconds: Long = 0)
@Serializable data class Model(
    val id: String,
    val name: String = id,
    val description: String = "",
    val efforts: List<String> = emptyList(),
    val fast: String? = null,
)
@Serializable data class BackTask(val id: String, val title: String = "", val agent: Boolean = false)
@Serializable data class PlanEntry(val text: String, val status: String = "pending")

@Serializable data class Meta(
    val id: String = "",
    val cwd: String = "",
    val tuning: Tuning = Tuning(),
    val goal: String? = null,
    val snapshots: Map<String, String> = emptyMap(),
    val updated: Long = 0,
    val mode: String = "smart",
    @SerialName("agent_mode") val agentMode: String? = null,
    val model: String? = null,
    @SerialName("in_turn") val inTurn: Boolean = false,
    val queue: List<Queued> = emptyList(),
    @SerialName("queue_paused") val queuePaused: Boolean = false,
    val switch: Switch? = null,
    val usage: Usage = Usage(),
    val extra: List<Extra> = emptyList(),
    val limit: Double? = null,
    @SerialName("limit_hit") val limitHit: Boolean = false,
    val held: Boolean = false,
    @SerialName("last_turn") val lastTurn: LastTurn? = null,
    @SerialName("last_end") val lastEnd: JsonElement? = null,
    val created: Long = 0,
    val worktree: JsonElement? = null,
    val seen: String? = null,
) {
    val failed: String? get() = ((lastEnd as? JsonObject)?.get("failed") as? JsonPrimitive)?.contentOrNull
}

@Serializable data class AgentOption(val id: String, val name: String = id, val values: List<Model> = emptyList(), val value: String = "")

@Serializable data class Head(
    val meta: Meta = Meta(),
    val requests: List<Request> = emptyList(),
    val tasks: List<BackTask> = emptyList(),
    val plan: List<PlanEntry> = emptyList(),
    val models: List<Model> = emptyList(),
    @SerialName("agent_commands") val agentCommands: List<Model> = emptyList(),
    @SerialName("agent_modes") val agentModes: List<Model> = emptyList(),
    @SerialName("agent_options") val agentOptions: List<AgentOption> = emptyList(),
    @SerialName("current_model") val currentModel: String? = null,
    @SerialName("status_line") val statusLine: String = "",
    val interrupting: Boolean = false,
    val limits: List<Limit> = emptyList(),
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
    val commands: Int = 0,
    val unread: Boolean = false,
    val archived: Boolean = false,
    val updated: Long = 0,
    val folder: String? = null,
    val beside: String? = null,
    val parent: String? = null,
    val pull: Badge? = null,
) {
    val ready: Boolean get() = state == "ready" && commands == 0
}
@Serializable data class Badge(val number: Long)

@Serializable data class AgentInfo(val id: String, val name: String = id, val installed: Boolean = true, @SerialName("own_modes") val ownModes: Boolean = false, val cools: Boolean = false)
@Serializable data class Worker(
    val name: String,
    val agents: List<AgentInfo> = emptyList(),
    val projects: List<String> = emptyList(),
    val online: Boolean = false,
    val waiting: Int = 0,
    val failed: Int = 0,
    val android: List<String> = emptyList(),
    val compact: String = "never",
)

@Serializable data class Commit(val hash: String, val time: Long = 0, val subject: String = "")
@Serializable data class Changes(val text: String = "", val generated: List<String> = emptyList(), val tree: String? = null)
@Serializable data class Check(val name: String, val outcome: String, val url: String = "")
@Serializable data class ReviewThread(val id: String, val resolvable: Boolean = false)
@Serializable data class Remark(val author: String = "", val text: String = "", val place: JsonArray? = null, val resolved: Boolean = false, val thread: ReviewThread? = null) {
    val path: String? get() = (place?.getOrNull(0) as? JsonPrimitive)?.contentOrNull
    val line: Int? get() = (place?.getOrNull(1) as? JsonPrimitive)?.intOrNull
}
@Serializable data class Pull(
    val number: Long,
    val title: String = "",
    val body: String = "",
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
@Serializable data class DeviceKey(val id: String, val kind: String = "client", val name: String = "", val created: Long = 0, val seen: Long = 0, val own: Boolean = false)
@Serializable data class Offer(val pin: String, val code: String, val until: Long, val url: String, val link: String)
/** The path is another one for each version. */
@Serializable data class Artifact(val name: String, val path: String, val size: Long = 0, val time: Long = 0)
@Serializable data class Ticket(val path: String)
@Serializable data class Folders(val dir: String, val git: Boolean = false, val folders: List<JsonArray> = emptyList())
@Serializable data class Live(val id: String, val command: String? = null)
@Serializable data class About(val prepare: String? = null, val copy: List<String> = emptyList(), val buttons: Map<String, String> = emptyMap())
@Serializable data class Project(val trusted: Boolean = false, val about: About = About())

@Serializable data class Talk(val agent: String = "", val id: String = "", val title: String = "", val cwd: String = "", val updated: Long = 0, val file: String)
@Serializable data class Tree(val path: String, val branch: String? = null, val sessions: List<String> = emptyList(), val size: Long = 0, val kept: String? = null)
@Serializable data class Rules(val on: Boolean = false, @SerialName("done_days") val doneDays: Int = 0, @SerialName("idle_days") val idleDays: Int = 0, val compact: String = "return")
@Serializable data class Brief(val number: Long, val title: String = "", val author: String = "", val url: String = "", val draft: Boolean = false, val day: String = "")
@Serializable data class Sources(val issues: String = "github", val team: String = "", val docs: String? = null)
@Serializable data class Comment(val author: String? = null, val text: String = "", val time: String = "")
@Serializable data class Issue(
    val id: String,
    val name: String = id,
    val title: String = "",
    val url: String = "",
    val author: String? = null,
    val labels: List<String> = emptyList(),
    val assignees: List<String> = emptyList(),
    val state: String = "",
    val text: String? = null,
    val comments: List<Comment> = emptyList(),
)
@Serializable data class When(val schedule: String? = null, val webhook: Boolean = false, val pull: Boolean = false, val issue: Boolean = false)
@Serializable data class FlowStep(val name: String? = null, val agent: String? = null, val run: String? = null, val ask: String? = null, val model: String? = null)
@Serializable data class Flow(val name: String = "", @SerialName("when") val causes: When = When(), val steps: List<FlowStep> = emptyList())
@Serializable data class FlowFile(
    val project: String,
    val file: String,
    val text: String = "",
    val hook: String? = null,
    val trusted: Boolean = false,
    val next: Long? = null,
    val error: String? = null,
    val flow: Flow? = null,
)
@Serializable data class StepDone(val output: String = "", val session: String? = null, val from: Long = 0, val to: Long = 0, val failed: Boolean = false, val skipped: Boolean = false)
@Serializable data class FlowRun(
    val id: String,
    val project: String,
    val file: String,
    val flow: Flow = Flow(),
    val cause: String = "",
    val started: Long = 0,
    val state: String = "running",
    val done: List<StepDone> = emptyList(),
    val session: String? = null,
    val seen: Boolean = false,
)
@Serializable data class Flows(val flows: List<FlowFile> = emptyList(), val runs: List<FlowRun> = emptyList())
@Serializable data class Hit(val item: String, val text: String = "")
@Serializable data class Found(val session: String, val hits: List<Hit> = emptyList())
@Serializable data class Tool(
    val url: String = "",
    val command: String = "",
    val env: Map<String, String> = emptyMap(),
    val headers: Map<String, String> = emptyMap(),
    val projects: List<String> = emptyList(),
    val unassigned: Boolean = false,
) {
    val everywhere get() = !unassigned && projects.isEmpty()
}
@Serializable data class Skill(val about: String = "", val text: String = "", val projects: List<String> = emptyList())
@Serializable data class Secret(val sites: List<String> = emptyList(), val header: String = "", val give: Boolean = false, val projects: List<String> = emptyList())
@Serializable data class Use(val secret: String, val by: String = "", val time: Long = 0, val title: String? = null)
@Serializable data class Vault(
    val tools: Map<String, Tool> = emptyMap(),
    val skills: Map<String, Skill> = emptyMap(),
    val secrets: Map<String, Secret> = emptyMap(),
    val uses: List<Use> = emptyList(),
)

@Serializable data class Command(
    val id: String,
    val worker: String,
    val what: JsonElement,
    val session: String? = null,
    val message: String? = null,
    val accepted: Boolean = false,
    val done: Boolean = false,
    val secret: Boolean = false,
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
    fun addProject(dir: String) = obj("ask" to obj("add_space" to dir))
    fun create(session: JsonObject, prompt: JsonObject) = obj("ask" to obj("create" to listOf(session, prompt)))
    fun switch(session: String, agent: String, model: String?, effort: String? = null) =
        obj("own" to obj("switch" to obj("session" to session, "to" to obj("agent" to agent, "model" to model, "effort" to effort))))
    fun rewind(session: String, item: String, files: Boolean) = obj("own" to obj("rewind" to obj("session" to session, "item" to item, "files" to files)))

    fun import(session: String, file: String) = obj("own" to obj("import" to obj("session" to session, "file" to file)))

    fun newSession(dir: String, agent: String, mode: String, worktree: Boolean, extra: List<String> = emptyList(), model: String? = null, effort: String? = null) = obj(
        "dir" to dir, "extra" to extra, "agent" to agent, "mode" to mode, "model" to model,
        "team" to obj("kind" to "single"), "tuning" to obj("effort" to effort, "fast" to false),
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
    val stopAll: JsonElement = JsonPrimitive("stop_all")
    val sideChat: JsonElement = JsonPrimitive("side_chat")

    fun stopTask(id: String) = obj("stop_task" to id)
    fun addFolder(dir: String) = obj("add_folder" to dir)
    fun dropFolder(dir: String) = obj("drop_folder" to dir)
    fun limit(dollars: Double?) = obj("limit" to dollars)
    fun review() = obj("review" to null)
    val accept: JsonElement = JsonPrimitive("accept")
    fun acceptFiles(dir: String, tree: String, paths: List<String>) =
        obj("accept_some" to listOf(dir, obj("files" to listOf(tree, paths))))

    val compact get() = submit(Out.prompt("/compact"), false)
    fun submit(prompt: JsonObject, now: Boolean, place: Int? = null) = obj(
        "submit" to obj("prompt" to prompt, "when" to (place?.let { obj("place" to it) } ?: if (now) "now" else "next"), "terminal" to null),
    )
    fun answer(request: String, answer: JsonObject, forSession: Boolean = false) =
        obj("answer" to obj("request" to request, "answer" to answer, "remember" to if (forSession) "session" else "once"))
    fun mode(mode: String) = obj("mode" to mode)
    fun agentMode(id: String) = obj("agent_mode" to id)
    fun agentOption(id: String, value: String) = obj("agent_option" to listOf(id, value))
    fun unread(value: Boolean) = obj("unread" to value)
    fun sendNow(at: Int, text: String) = obj("send_now" to obj("at" to at, "text" to text))
    fun unqueue(at: Int, text: String) = obj("unqueue" to obj("at" to at, "text" to text))
    fun edit(at: Int, text: String) = obj("edit" to obj("at" to at, "text" to text))
    fun edited() = obj("edit" to null)
    fun rename(title: String) = obj("rename" to title)
    fun folder(folder: String?) = obj("folder" to folder)
    fun done(done: Boolean) = obj("done" to done)
    fun models(model: String?, tuning: Tuning) = obj(
        "models" to obj("model" to model, "team" to obj("kind" to "single"), "tuning" to obj("effort" to tuning.effort, "fast" to tuning.fast)),
    )
}

object Answer {
    fun allow() = obj("allow" to obj("command" to null))
    fun deny(feedback: String? = null) = obj("deny" to obj("feedback" to feedback))
    fun option(id: String) = obj("option" to id)
    fun questions(answers: List<List<String>>) = obj("questions" to answers)
}

fun tidy(path: String, files: Boolean) = mapOf("path" to path, "files" to files)

// The worker reads a question without anything to tell as its bare name, except `rules`.
fun named(name: String, about: JsonElement = JsonNull): JsonElement =
    if (about is JsonNull && name != "rules" && name != "push") JsonPrimitive(name) else obj(name to about)
