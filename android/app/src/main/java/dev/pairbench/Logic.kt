package dev.pairbench

import android.content.Context
import androidx.annotation.StringRes
import kotlinx.serialization.json.*
import java.text.NumberFormat
import java.text.SimpleDateFormat
import java.util.Calendar
import java.util.Date
import java.util.Locale

data class Words(@StringRes val id: Int, val args: List<Any> = emptyList())

val Context.language: Locale get() = Locale.forLanguageTag(getString(R.string.lang))

fun Words.text(context: Context): String = context.getString(
    id,
    *args.map {
        when (it) {
            is Words -> it.text(context)
            is List<*> -> it.joinToString(", ") { w -> (w as Words).text(context) }
            is Double -> NumberFormat.getInstance(context.language).apply { minimumFractionDigits = 1; maximumFractionDigits = 1 }.format(it)
            else -> it
        }
    }.toTypedArray(),
)

fun money(dollars: Double, language: Locale): String {
    val format = NumberFormat.getInstance(language).apply { minimumFractionDigits = 2; maximumFractionDigits = 2 }
    return (if (dollars < 0.01) "< " + format.format(0.01) else format.format(dollars)) + " $"
}

private val HOLE = Regex("""\{(\d+)(!?)\}""")

/** `{0}` in a text stands for any words, and `{0!}` in the translation for one more text of the server. */
class Said(pairs: List<Pair<String, String>>) {
    private val exact = pairs.filterNot { HOLE.containsMatchIn(it.first) }.toMap()
    private val patterns = pairs.filter { HOLE.containsMatchIn(it.first) }.map { (english, russian) ->
        val pattern = Regex(english.split(HOLE).joinToString("(.*?)") { Regex.escape(it) }, RegexOption.DOT_MATCHES_ALL)
        Triple(pattern, HOLE.findAll(english).map { it.groupValues[1] }.toList(), russian) to english.replace(HOLE, "").length
    }
        // The one that says the most itself is tried first.
        .sortedByDescending { it.second }.map { it.first }

    fun tr(text: String): String = tr(text, 3)

    private fun tr(text: String, deeper: Int): String = exact[text] ?: patterns.firstNotNullOfOrNull { (pattern, holes, russian) ->
        val found = if ('\n' in text && '\n' !in pattern.pattern) null else pattern.matchEntire(text)
        found?.let {
            HOLE.replace(russian) { hole ->
                val own = found.groupValues[holes.indexOf(hole.groupValues[1]) + 1]
                if (hole.groupValues[2].isEmpty() || deeper == 0) own else tr(own, deeper - 1)
            }
        }
    } ?: if ('\n' in text) text.split('\n').joinToString("\n") { tr(it, deeper) } else text
}

private var dictionary: Said? = null

fun Context.said(text: String): String {
    if (getString(R.string.lang) != "ru") return text
    val known = dictionary ?: Said(
        JSON.parseToJsonElement(assets.open("said.ru.json").reader().use { it.readText() }).jsonArray
            .map { it.jsonArray[0].jsonPrimitive.content to it.jsonArray[1].jsonPrimitive.content },
    ).also { dictionary = it }
    return known.tr(text)
}

fun Context.titled(title: String): String = if (getString(R.string.lang) == "ru") titled(title) { said(it) } else title

/** Only what the server added is translated: the rest are the words of a person. */
fun titled(title: String, said: (String) -> String): String {
    val name = title.removeSuffix(" (copy)")
    val own = if (name.startsWith("Side chat: ")) said("Side chat: ") + name.removePrefix("Side chat: ") else name
    return if (name == title) own else said(" (copy)") + own
}

private val MENTION = Regex("""(?<!\S)@(terminal|pr(?::(\d+))?)(?![\w/:-]|\.\w)""")

fun mentions(text: String): List<Pair<String, JsonElement>> = MENTION.findAll(text).map {
    it.value to if (it.groupValues[1] == "terminal") JsonPrimitive("terminal") else obj("pull" to it.groupValues[2].toLongOrNull())
}.distinctBy { it.first }.toList()

fun moment(second: Long, now: Long, day: Boolean = false): String {
    fun date(at: Long) = SimpleDateFormat("yyyyMMdd", Locale.getDefault()).format(Date(at * 1000))
    val pattern = when {
        !day && date(second) == date(now) -> "HH:mm"
        second - now > 6 * 86400 -> "d MMM HH:mm"
        else -> "EE HH:mm"
    }
    return SimpleDateFormat(pattern, Locale.getDefault()).format(Date(second * 1000))
}

fun date(second: Long): String = SimpleDateFormat("d MMM, HH:mm", Locale.getDefault()).format(Date(second * 1000))

fun times(now: Long): List<Pair<Int, Long>> {
    fun at(days: Int, hour: Int) = Calendar.getInstance().run {
        timeInMillis = now * 1000
        add(Calendar.DAY_OF_MONTH, days)
        set(Calendar.HOUR_OF_DAY, hour)
        set(Calendar.MINUTE, 0)
        set(Calendar.SECOND, 0)
        timeInMillis / 1000
    }
    return listOf(R.string.in_hour to now + 3600, R.string.tonight to at(0, 19), R.string.tomorrow_nine to at(1, 9)).filter { it.second > now }
}

fun reset(limits: List<Limit>, now: Long): Long? =
    limits.filter { (it.full || it.used >= 100) && it.resets > now }.maxOfOrNull { it.resets }?.plus(60)

fun window(minutes: Long) = when (minutes) {
    300L -> Words(R.string.five_hours)
    10080L -> Words(R.string.week)
    else -> Words(R.string.hours, listOf(Math.round(minutes / 60.0)))
}

fun duration(seconds: Long): Words {
    val h = seconds / 3600
    val m = seconds / 60 % 60
    val s = seconds % 60
    return when {
        h > 0 -> Words(R.string.duration_hours_minutes, listOf(h, m))
        m > 0 -> Words(R.string.duration_minutes_seconds, listOf(m, s))
        else -> Words(R.string.seconds, listOf(s))
    }
}

fun took(from: Long, to: Long): Words {
    val s = to - from
    return when {
        s < 60 -> Words(R.string.seconds, listOf(s))
        s < 3600 -> Words(R.string.minutes, listOf(Math.round(s / 60.0)))
        else -> Words(R.string.hours_exact, listOf(s / 3600.0))
    }
}

private val DAYS = mapOf("daily" to R.string.every_day, "workdays" to R.string.weekdays, "weekdays" to R.string.weekdays)
private val WEEK = mapOf(
    "mon" to R.string.weekday_mon, "tue" to R.string.weekday_tue, "wed" to R.string.weekday_wed, "thu" to R.string.weekday_thu,
    "fri" to R.string.weekday_fri, "sat" to R.string.weekday_sat, "sun" to R.string.weekday_sun,
)

fun schedule(written: String): Words {
    val parts = written.trim().lowercase().split(Regex("\\s+"), 2)
    val first = parts[0]
    val rest = parts.getOrElse(1) { "" }
    if (first == "every") {
        val (count, unit) = Regex("""^(\d+)\s*([a-z]+)""").find(rest)?.destructured ?: return Words(R.string.as_is, listOf(written))
        val every = if (unit.startsWith("m")) R.string.every_minutes else if (unit.startsWith("h")) R.string.every_hours else R.string.every_days
        return Words(every, listOf(count))
    }
    val days = DAYS[first]?.let { Words(it) }
        ?: Words(R.string.on_days, listOf(first.split(',').map { day -> WEEK[day.take(3)]?.let { Words(it) } ?: Words(R.string.as_is, listOf(day)) }))
    return Words(R.string.at_time, listOf(days, if (':' in rest) rest else "$rest:00"))
}

fun causes(flow: Flow?): List<Words> {
    val on = flow?.causes ?: return emptyList()
    return listOfNotNull(
        on.schedule?.let { Words(R.string.cause_schedule, listOf(schedule(it))) },
        Words(R.string.cause_webhook).takeIf { on.webhook },
        Words(R.string.cause_pull).takeIf { on.pull },
        Words(R.string.cause_issue).takeIf { on.issue },
    )
}

fun cause(said: String): Words {
    if (said.isEmpty()) return Words(R.string.by_hand)
    if (said == "webhook") return Words(R.string.by_webhook)
    val (kind, number) = Regex("""^(pull|issue) (#\d+)$""").find(said)?.destructured ?: return Words(R.string.on_schedule)
    return Words(if (kind == "pull") R.string.by_pull else R.string.by_issue, listOf(number))
}

fun title(step: FlowStep) = step.name ?: step.ask ?: (step.agent ?: step.run).orEmpty().trim().substringBefore('\n')

fun about(step: FlowStep) = when {
    step.run != null -> Words(R.string.about_command, listOf(step.run.trim().substringBefore('\n')))
    !step.agent.isNullOrEmpty() -> step.model?.let { Words(R.string.agent_model, listOf(it)) } ?: Words(R.string.agent)
    else -> Words(R.string.ask_you)
}

fun stateOf(run: FlowRun, at: Int): String {
    if (at < run.done.size) return if (run.done[at].skipped) "skipped" else if (run.done[at].failed) "failed" else "done"
    return if (at == run.done.size && run.state != "done" && run.state != "failed") run.state else "pending"
}

fun target(from: String, to: String): String {
    val parts = if (to.startsWith("/")) mutableListOf() else from.split('/').dropLast(1).toMutableList()
    for (part in to.split('/')) {
        if (part == "..") parts.removeLastOrNull()
        else if (part.isNotEmpty() && part != ".") parts.add(part)
    }
    return parts.joinToString("/")
}

fun picture(alt: String) = if (alt.isEmpty()) Words(R.string.picture_not_shown) else Words(R.string.picture_named, listOf(alt))

// ponytail: a regex, which also changes picture syntax quoted in code; the parser of Markdown if that matters.
fun unpictured(text: String, picture: (String) -> String) = text
    .replace(Regex("""<!--[\s\S]*?(-->|$)"""), "")
    .replace(Regex("""!\[([^\]]*)](\([^)]*\)|\[[^\]]*])""")) { "*(${picture(it.groupValues[1])})*" }
    .replace(Regex("""<img\b[^>]*>""", RegexOption.IGNORE_CASE), "*(${picture("")})*")

class Folder {
    val folders = LinkedHashMap<String, Folder>()
    val files = mutableListOf<String>()
}

fun tree(paths: List<String>): Folder {
    val root = Folder()
    for (path in paths) {
        var at = root
        for (name in path.split('/').dropLast(1)) at = at.folders.getOrPut(name, ::Folder)
        at.files.add(path)
    }
    return root
}

private val KEPT_FILE = Regex("""/[^\n]*/files/[0-9a-z]{8}-[^/\n]+$""", RegexOption.MULTILINE)

/** The attachments of a message as paths, each with whether it is an image. */
fun attachments(prompt: Queued): List<Pair<String, Boolean>> =
    prompt.images.map { it to true } + KEPT_FILE.findAll(prompt.context.orEmpty()).map { it.value to false }

private val CARRIED = Regex("""^[^\n]*?: (/[^\n]*/files/[0-9a-z]{8}-[^/\n]+)$""")

/** The tokens a next message would pay in full, if the person should be offered to compact them. */
fun cold(meta: Meta, agent: String, worker: Worker?, now: Long): Long? {
    val offered = worker?.compact == "return" && worker.agents.any { it.id == agent && it.cools }
    val rests = !meta.inTurn && meta.queue.isEmpty() && meta.switch == null && now - meta.updated > 70 * 60
    return meta.usage.context.takeIf { offered && rests && it >= 200_000 }
}

/** The files that open the context of a message, one paragraph each, and what follows them. */
fun carried(context: String?): Pair<List<String>, String> {
    val parts = context.orEmpty().split("\n\n")
    val files = parts.asSequence().map { CARRIED.find(it)?.groupValues?.get(1) }.takeWhile { it != null }.filterNotNull().toList()
    return files to parts.drop(files.size).joinToString("\n\n")
}

val SESSION_MENTION = Regex("""@session:([\w-]+)""")

/** The context of a queued message as it is sent again: what was read from its text is read anew, anything else stays. */
fun recontext(made: String, old: Queued?): String {
    val rest = old?.takeUnless { SESSION_MENTION.containsMatchIn(it.text) || mentions(it.text).isNotEmpty() }?.let { carried(it.context).second }
    return listOfNotNull(made, rest).filter { it.isNotEmpty() }.joinToString("\n\n")
}

fun folded(text: String): String {
    val lines = text.split('\n')
    return if (text.length < 4000 && lines.size < 40) text else lines.take(20).joinToString("\n").take(2000) + "…"
}

fun question(item: Item): String? = (((item.input as? JsonObject)?.get("questions") as? JsonArray)?.firstOrNull() as? JsonObject)
    ?.let { (it["question"] as? JsonPrimitive)?.contentOrNull }

fun projectName(dir: String, worker: String, workers: Collection<Worker>): String {
    val name = folder(dir)
    val twin = workers.any { w -> w.name != worker && w.projects.any { folder(it) == name } }
    return if (twin) "$name · $worker" else name
}

private fun folder(path: String) = path.trimEnd('/').substringAfterLast('/').ifEmpty { path }

fun stopped(item: Item) = item.status == "stopped" ||
    item.status == "failed" && Regex("interrupted by user|\\[Request interrupted|The user doesn't want to proceed with this tool use", RegexOption.IGNORE_CASE).containsMatchIn(item.output.orEmpty())

private val SAID_NO = Regex("""the user (?:declined this and said|wants changes to the plan): ([\s\S]*)""", RegexOption.IGNORE_CASE)

/** What the person answered when they declined a call. */
fun reply(item: Item): String? =
    if (item.status != "declined") null else SAID_NO.find(item.output.orEmpty())?.groupValues?.get(1)?.trim()?.ifEmpty { null }

/** The output is only what the agent's CLI says about a call that the person did not let run. */
fun refusal(output: String) = Regex("""^(error: )?the user (declined this|wants changes to the plan|doesn't want to proceed)""", RegexOption.IGNORE_CASE).containsMatchIn(output)

// Pairbench writes these in the name of the person, see turns.rs and watch.rs. The line, and whether there is more.
fun written(text: String): Pair<String, Boolean>? {
    if (text.startsWith("Implement this plan:\n\n")) return "Implement the plan." to true
    val line = Regex("""^(Continue\.|Continue where you left off\.|Implement the plan\.|Quick review of the changes)$|^Pull request #\d+ needs work\.""").find(text)?.value
    return line?.let { it to (it != text) }
}

data class Finding(val place: String, val level: String, val title: String, val fix: String)
data class Reviewed(val before: String, val list: List<Finding>, val after: String, val complete: Boolean)

// The same rules as findings() in crates/core/src/assist.rs.
private fun findings(block: String, complete: Boolean): List<Finding>? {
    val lines = block.split('\n').filter { it.isNotBlank() }
    val list = mutableListOf<Finding>()
    for ((n, line) in lines.withIndex()) {
        val found = runCatching {
            val about = JSON.parseToJsonElement(line).jsonObject
            fun said(name: String) = (about.getValue(name) as JsonPrimitive).also { require(it.isString) }.content
            Finding(said("place"), said("level"), said("title"), if ("fix" in about) said("fix") else "")
        }.getOrNull()
        if (found != null) list += found else if (complete || n + 1 < lines.size) return null
    }
    return list
}

fun reviewed(text: String): Reviewed? {
    val open = Regex("^```findings[ \t]*$", RegexOption.MULTILINE).find(text) ?: return null
    val rest = text.substring(open.range.last + 1)
    val close = Regex("^```[ \t]*$", RegexOption.MULTILINE).find(rest)
    val list = findings(close?.let { rest.substring(0, it.range.first) } ?: rest, close != null) ?: if (close == null) emptyList() else return null
    return Reviewed(text.substring(0, open.range.first), list, close?.let { rest.substring(it.range.last + 1) }.orEmpty(), close != null)
}

fun planFile(path: String) = Regex("""(^|/)\.claude/plans/""").containsMatchIn(path)

fun mentioned(text: String, rows: Map<String, Row>): String =
    SESSION_MENTION.replace(text) { found -> rows[found.groupValues[1]]?.title?.ifEmpty { null }?.let { "@$it" } ?: found.value }

fun fileName(path: String) = path.substringAfterLast('/').replace(Regex("^[0-9a-z]{8}-"), "")

/** The tool call of each background task: a task has no id of it, only the same words. */
fun calls(tasks: List<BackTask>, items: List<Item>): Map<String, Item> {
    val found = HashMap<String, Item>()
    for (item in items.asReversed()) {
        if (found.size == tasks.size) break
        if (item.kind != "tool" || item.parent != null) continue
        val about = ((item.input as? JsonObject)?.get("description") as? JsonPrimitive)?.contentOrNull
        val said = listOfNotNull(item.title, about).map { it.substringBefore('\n') }
        val task = tasks.find { it.id !in found && item.tool == (if (it.agent) "agent" else "execute") && it.title in said }
        if (task != null) found[task.id] = item
    }
    return found
}

data class Page(val title: String, val html: String)

fun shownPage(item: Item): Page? {
    if (item.kind != "tool" || item.name != "pairbench · show" || item.status == "failed" || item.status == "declined") return null
    val input = item.input as? JsonObject ?: return null
    val about = input["arguments"] as? JsonObject ?: input
    val html = (about["html"] as? JsonPrimitive)?.takeIf { it.isString }?.content ?: return null
    return Page((about["title"] as? JsonPrimitive)?.contentOrNull.orEmpty(), html)
}

/** What this did to an artifact: whether it was put or deleted, and its name. */
fun handed(item: Item): Pair<Boolean, String>? {
    if (item.kind != "tool" || item.name != "pairbench · artifact" || item.status != "done" || item.parent != null) return null
    val input = item.input as? JsonObject ?: return null
    val about = input["arguments"] as? JsonObject ?: input
    fun text(key: String) = (about[key] as? JsonPrimitive)?.contentOrNull.orEmpty().trim()
    val name = text("name").ifEmpty { text("path").trimEnd('/').substringAfterLast('/') }
    val put = when (text("action")) { "put" -> true; "delete" -> false; else -> return null }
    return if (name.isEmpty()) null else put to name
}

/** The names of the artifacts by the entry that shows each: the last one that put it there. */
fun cards(entries: List<Entry>): Map<String, String> {
    val last = HashMap<String, String>()
    for (entry in entries) entry.handed?.let { (put, name) -> if (put) last[name] = entry.id else last.remove(name) }
    return last.entries.associate { (name, id) -> id to name }
}

private const val CSP = """<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data:; font-src data:">"""

fun sealed(html: String, dark: Boolean) =
    """<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width">$CSP<style>:root{color-scheme:${if (dark) "dark" else "light"}}body{margin:0;display:flow-root;padding:8px 10px;color:CanvasText;font:13px/1.5 system-ui,sans-serif}</style>$html"""

data class SecretAsk(val fresh: Boolean, val name: String, val site: String)

private fun bare(site: String) = site.trim().replace(Regex("^https?://"), "").substringBefore('/')

fun secretAsk(kind: RequestKind): SecretAsk? {
    if (kind.kind != "other" || kind.subject != "secret-new" && kind.subject != "secret-give") return null
    val about = runCatching { JSON.parseToJsonElement(kind.detail).jsonObject }.getOrNull() ?: return null
    fun said(name: String) = (about[name] as? JsonPrimitive)?.contentOrNull.orEmpty()
    return SecretAsk(kind.subject == "secret-new", said("name"), bare(said("site")))
}

fun sites(written: String) = written.split(',').map(::bare).filter { it.isNotEmpty() }

fun pasted(text: String): Triple<String?, String?, String>? {
    val found = Regex("""^---\r?\n([\s\S]*?)\r?\n---[ \t]*(?:\r?\n|$)""").find(text) ?: return null
    fun field(key: String) = Regex("""^$key:[ \t]*(.*(?:\r?\n[ \t]+.*)*)""", RegexOption.MULTILINE).find(found.groupValues[1])?.groupValues?.get(1)
        ?.replace(Regex("^[>|][+-]?"), "")?.replace(Regex("\\s+"), " ")?.trim()?.replace(Regex("""^(["'])(.*)\1$"""), "$2")
    val name = field("name")
    val about = field("description")
    if (name == null && about == null) return null
    return Triple(name?.replace(Regex("[^A-Za-z0-9_-]+"), "-"), about, text.substring(found.value.length).replace(Regex("""^\s*\n"""), ""))
}

fun usedSecrets(values: Map<String, String>) = values.values.flatMap { Regex("""\$\{secret:([^}]+)}""").findAll(it).map { m -> m.groupValues[1] } }.distinct()

private val KEPT = mapOf(
    "It is in use." to R.string.kept_in_use,
    "Something is running in it." to R.string.kept_running,
    "It is locked with git worktree lock." to R.string.kept_locked,
    "No session is known for it, so it is left alone." to R.string.kept_no_session,
)

fun whyKept(kept: String) = KEPT[kept]?.let { Words(it) }
    ?: Regex("""(\d+) files are not committed""").find(kept)?.let { Words(R.string.dirty, listOf(it.groupValues[1].toLong())) }
    ?: Words(R.string.as_is, listOf(kept))

fun size(count: Long): Words {
    val units = listOf(R.string.size_b, R.string.size_kb, R.string.size_mb, R.string.size_gb)
    var shown = count.toDouble()
    var at = 0
    while (shown >= 1000 && at < units.size - 1) {
        shown /= 1000
        at++
    }
    return Words(units[at], listOf(if (shown >= 10 || at == 0) "${Math.round(shown)}" else shown))
}

@kotlinx.serialization.Serializable
data class Note(val path: String, val from: Int, val to: Int, val old: Boolean, val first: Int, val last: Int, val text: String)

fun note(path: String, lines: List<Line>, range: IntRange, text: String): Note? {
    val picked = lines.subList(range.first, range.last + 1).filter { it.kind != '@' }
    val old = picked.all { it.kind == '-' }
    val numbers = picked.map { if (old) it.old else it.new }.filter { it > 0 }
    if (numbers.isEmpty()) return null
    return Note(path, numbers.first(), numbers.last(), old, range.first, range.last, text)
}

fun review(verdict: String, text: String, notes: List<Note>): JsonObject = obj(
    "verdict" to verdict,
    "text" to text.trim(),
    "comments" to notes.map { n ->
        listOf(obj("path" to n.path, "line" to n.to, "old" to n.old, "start" to if (n.from == n.to) null else listOf(n.old, n.from)), n.text)
    },
)

private val HIDDEN_MARKS = Regex("[\\u0000-\\u0008\\u000b-\\u001f\\u007f-\\u009f\\u00ad\\u061c\\u200b-\\u200f\\u2028-\\u202e\\u2060-\\u2069\\ufeff]")

/** Marks that reorder or hide characters are shown as their numbers, so that a command reads as it runs. */
fun plain(text: String) = HIDDEN_MARKS.replace(text.replace("\r\n", "\n")) { "⟨U+%04X⟩".format(it.value[0].code) }

fun edited(old: String, new: String): Pair<Int, String> {
    val same = new.commonPrefixWith(old).length
    return old.length - same to new.substring(same)
}
