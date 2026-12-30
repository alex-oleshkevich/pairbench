package dev.pairbench.ui

import dev.pairbench.R
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import dev.pairbench.*
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.decodeFromJsonElement

private val TRANSLIT = "a b v g d e zh z i y k l m n o p r s t u f h ts ch sh sch _ y _ e yu ya".split(" ")

fun slug(title: String): String {
    val latin = title.lowercase().replace('ё', 'е').map { if (it in 'а'..'я') TRANSLIT[it - 'а'].replace("_", "") else it.toString() }.joinToString("")
    return latin.replace(Regex("[^a-z0-9]+"), "-").take(50).trim('-').ifEmpty { "changes" }
}

private val typed = mutableStateMapOf<String, String>()

/** Text that stays when another tab is looked at. */
@Composable
fun held(name: String, first: String = ""): MutableState<String> = remember(name) {
    object : MutableState<String> {
        override var value: String
            get() = typed[name] ?: first
            set(value) {
                typed[name] = value
            }
        override fun component1() = value
        override fun component2(): (String) -> Unit = { value = it }
    }
}

private val HOWS = listOf("squash" to R.string.merge_squash, "merge" to R.string.merge_commit, "rebase" to R.string.merge_rebase)

@Composable
fun PullPanel(state: State, row: Row, modifier: Modifier = Modifier) {
    val dir = otherFolder(state)
    key(dir) { Panel(state, row, dir, modifier) }
}

@Composable
private fun Panel(state: State, row: Row, dir: String?, modifier: Modifier) {
    var info by remember(row.id) { mutableStateOf<PullInfo?>(null) }
    var raw by remember(row.id) { mutableStateOf<JsonElement?>(null) }
    var lost by remember(row.id) { mutableStateOf("") }
    var failed by remember(row.id) { mutableStateOf("") }
    var busy by remember(row.id) { mutableStateOf(false) }
    var version by remember(row.id) { mutableIntStateOf(0) }
    val pending = info?.pull?.let { p -> p.state in listOf("open", "draft") && p.checks.any { it.outcome == "Pending" } } == true

    LaunchedEffect(row.id, version, state.link.status) {
        attempt {
            val said = state.api.session<JsonElement>(row, "pull", dir = dir)
            raw = (said as? JsonObject)?.get("pull")
            JSON.decodeFromJsonElement<PullInfo?>(said)
        }.onSuccess { info = it; lost = "" }.onFailure { lost = it.message.orEmpty() }
    }
    LaunchedEffect(row.id, pending) {
        while (pending) {
            delay(60_000)
            version++
        }
    }

    fun act(work: suspend () -> Unit) {
        if (busy) return
        busy = true
        failed = ""
        state.run {
            attempt { work() }.onFailure { failed = it.message.orEmpty() }
            busy = false
            version++
        }
    }

    Column(modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(16.dp), Arrangement.spacedBy(12.dp)) {
        if (lost.isNotEmpty()) {
            Problem(lost)
            Secondary(stringResource(R.string.retry)) { version++ }
        }
        val got = info
        val pull = got?.pull
        when {
            got == null -> if (lost.isEmpty()) Muted(stringResource(R.string.loading))
            !got.remote -> Text(stringResource(R.string.no_remote))
            pull == null -> NewPullForm(state, row, dir, got, busy, ::act)
            else -> PullShown(state, row, dir, got, pull, raw!!, busy, ::act) { version++ }
        }
        if (failed.isNotEmpty()) Problem(failed)
    }
}

@Composable
private fun NewPullForm(state: State, row: Row, dir: String?, info: PullInfo, busy: Boolean, act: (suspend () -> Unit) -> Unit) {
    var title by held("title.${row.id}")
    var body by held("body.${row.id}")
    var branch by rememberSaveable(row.id) { mutableStateOf(info.branch?.takeIf { it != info.base } ?: slug(row.title)) }
    var base by rememberSaveable(row.id) { mutableStateOf(info.base.orEmpty()) }
    var draft by rememberSaveable(row.id) { mutableStateOf(false) }
    var all by rememberSaveable(row.id) { mutableStateOf(true) }
    var message by rememberSaveable(row.id) { mutableStateOf("") }
    Text(stringResource(R.string.new_pull), style = MaterialTheme.typography.titleMedium)
    Field(title, { title = it }, stringResource(R.string.pull_title))
    Field(body, { body = it }, stringResource(R.string.pull_body), lines = 5)
    Muted(stringResource(R.string.branch))
    Field(branch, { branch = it }, stringResource(R.string.branch), mono = true)
    Muted(stringResource(R.string.base))
    Field(base, { base = it }, stringResource(R.string.base), mono = true)
    Toggle(stringResource(R.string.draft), draft) { draft = it }
    if (info.dirty > 0) {
        Text(stringResource(R.string.dirty, info.dirty), color = colors.wa)
        Toggle(stringResource(R.string.commit_all), all) { all = it }
        if (all) Field(message, { message = it }, stringResource(R.string.commit_message))
        else Muted(stringResource(R.string.not_included))
    }
    val ready = !busy && title.isNotBlank() && branch.isNotBlank() && base.isNotBlank() && (info.dirty == 0 || !all || message.isNotBlank())
    Primary(stringResource(if (busy) R.string.creating else R.string.create_pull), Modifier.fillMaxWidth(), ready) {
        val commit = message.trim().takeIf { info.dirty > 0 && all }
        val made = mapOf("title" to title.trim(), "body" to body, "base" to base.trim(), "branch" to branch.trim(), "from" to info.branch, "draft" to draft)
        act {
            if (commit != null) state.api.session<String>(row, "commit", commit, dir)
            state.api.session<Pull?>(row, "create_pull", made, dir)
        }
    }
    val ask = stringResource(R.string.ask_pull)
    Secondary(stringResource(R.string.agent_describes), Modifier.fillMaxWidth()) { state.tell(row.id, ask) }
}

@Composable
fun Description(state: State, body: String, dir: String?) {
    if (body.isBlank()) return
    var all by remember(body) { mutableStateOf(false) }
    val lines = body.trim().lines()
    val long = lines.size > 12 || body.length > 900
    val context = LocalContext.current
    Column {
        val shown = if (all || !long) body else lines.take(12).joinToString("\n").take(900) + "\n…"
        Markdown(unpictured(shown) { picture(it).text(context) }, { path, line -> state.show(path, line, dir) })
        if (long) TextButton({ all = !all }) { Text(stringResource(if (all) R.string.show_less else R.string.show_all)) }
    }
}

@Composable
fun Toggle(label: String, value: Boolean, change: (Boolean) -> Unit) {
    Row(Modifier.fillMaxWidth().clickable { change(!value) }.heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(label, Modifier.weight(1f))
        Switch(value, null)
    }
}

@Composable
private fun PullShown(state: State, row: Row, dir: String?, info: PullInfo, pull: Pull, raw: JsonElement, busy: Boolean, act: (suspend () -> Unit) -> Unit, refresh: () -> Unit) {
    val uri = LocalUriHandler.current
    val context = LocalContext.current
    val live = pull.state == "open" || pull.state == "draft"
    val logs = remember(pull.commit) { mutableStateMapOf<String, String>() }
    var sure by remember { mutableStateOf(false) }
    var how by rememberSaveable { mutableStateOf(state.store.get("merge") ?: "squash") }
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text("#${pull.number} ${pull.title}", Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
        Tap(Glyph.Reload, stringResource(R.string.refresh), onClick = refresh)
        Tap(Glyph.External, stringResource(R.string.open_outside)) { runCatching { uri.openUri(pull.url) } }
    }
    val word = when (pull.state) { "draft" -> R.string.pull_draft; "merged" -> R.string.pull_merged; "closed" -> R.string.pull_closed; else -> R.string.pull_open }
    val review = when (pull.review) {
        "Approved" -> stringResource(R.string.approved)
        "Changes requested" -> stringResource(R.string.changes_requested)
        "Review required" -> stringResource(R.string.review_required)
        else -> pull.review
    }
    Muted(listOf(stringResource(word), "${pull.base} ← ${pull.head}", review.takeIf { live }.orEmpty()).filter { it.isNotEmpty() }.joinToString(", "))
    Description(state, pull.body, dir)
    if (pull.conflicts && live) Text(stringResource(R.string.conflicts, pull.base), color = colors.er)
    if (info.dirty > 0 && live) Text(stringResource(R.string.dirty, info.dirty), color = colors.wa)
    if (pull.unpushed > 0 && live) Secondary(pluralStringResource(R.plurals.push, pull.unpushed, pull.unpushed), enabled = !busy) {
        act { state.api.session<JsonElement>(row, "push", dir = dir) }
    }
    if (live) Watched(state, row)
    if (pull.checks.isNotEmpty()) {
        Text(stringResource(R.string.checks), style = MaterialTheme.typography.titleSmall)
        Card {
            for ((i, check) in pull.checks.sortedBy { listOf("Failed", "Pending", "Passed", "Skipped").indexOf(it.outcome) }.withIndex()) {
                if (i > 0) Rule()
                val (verdict, color) = when (check.outcome) {
                    "Failed" -> R.string.check_failed to colors.er
                    "Pending" -> R.string.check_pending to colors.wa
                    "Passed" -> R.string.check_passed to colors.mu
                    else -> R.string.check_skipped to colors.mu
                }
                Row(Modifier.heightIn(min = 48.dp).padding(horizontal = 14.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(check.name, Modifier.weight(1f))
                    Text(stringResource(verdict), color = color, style = MaterialTheme.typography.bodySmall)
                }
                if (check.outcome == "Failed") Row(Modifier.padding(horizontal = 6.dp)) {
                    val id = check.name + check.url
                    val about = mapOf("name" to check.name, "outcome" to check.outcome, "url" to check.url)
                    val fix = stringResource(R.string.fix_check, check.name, pull.number)
                    TextButton({
                        if (id in logs) logs.remove(id)
                        else state.run { logs[id] = state.api.session<String>(row, "pull_log", about, dir) }
                    }) { Text(stringResource(if (id in logs) R.string.hide_log else R.string.show_log)) }
                    if (live) TextButton({
                        state.run {
                            val log = logs[id] ?: state.api.session<String>(row, "pull_log", about, dir)
                            val tail = log.trimEnd().lines().takeLast(60).joinToString("\n").takeLast(4000)
                            state.tell(row.id, if (tail.isEmpty()) fix else "$fix\n\n```\n$tail\n```")
                        }
                    }) { Text(stringResource(R.string.fix)) }
                }
                logs[check.name + check.url]?.let { Code(it) }
            }
        }
    }
    if (pull.remarks.isNotEmpty()) {
        val open = pull.remarks.filter { !it.resolved }
        val done = pull.remarks.filter { it.resolved }
        var all by remember { mutableStateOf(false) }
        Text(stringResource(R.string.remarks), style = MaterialTheme.typography.titleSmall)
        Muted(if (open.isEmpty()) stringResource(R.string.all_resolved) else stringResource(R.string.unresolved, open.size))
        @Composable
        fun remark(remark: Remark) = RemarkCard(remark, remark.path?.let { path -> { state.show(path, remark.line, dir) } }, busy) { text, resolve ->
            val about = mapOf("pull" to raw, "thread" to mapOf("id" to remark.thread!!.id, "resolvable" to remark.thread.resolvable), "text" to text, "resolve" to resolve)
            attempt { state.api.session<JsonElement>(row, "reply", about, dir) }.also { if (it.isSuccess) refresh() }.map {}
        }
        for (one in open) remark(one)
        val intro = stringResource(R.string.deal_with, pull.number)
        if (open.isNotEmpty()) Secondary(stringResource(R.string.remarks_to_agent), Modifier.fillMaxWidth()) {
            val list = open.mapIndexed { n, r -> "${n + 1}. ${r.author}${r.path?.let { ", $it" + (r.line?.let { l -> ":$l" } ?: "") } ?: ""}\n${r.text}" }
            state.tell(row.id, "$intro\n\n${list.joinToString("\n\n")}")
        }
        if (done.isNotEmpty()) {
            TextButton({ all = !all }) { Text(stringResource(R.string.resolved_count, done.size)) }
            if (all) for (one in done) remark(one)
        }
    }
    if (pull.state == "merged") {
        Muted(stringResource(R.string.merged_into, pull.base), style = MaterialTheme.typography.bodyMedium)
        if (row.archived) Muted(stringResource(R.string.session_done))
        else Primary(stringResource(R.string.finish_session), Modifier.fillMaxWidth()) { state.link.to(row.id, Do.done(true)) }
    }
    if (live) {
        if (pull.state == "draft") {
            Muted(stringResource(R.string.draft_not_merged))
            Primary(stringResource(R.string.ready_for_review), Modifier.fillMaxWidth(), !busy) {
                act { state.api.session<JsonElement>(row, "change_pull", mapOf("number" to pull.number, "what" to "ready"), dir) }
            }
        } else {
            val name = stringResource(HOWS.first { it.first == how }.second)
            Drop(name) { close ->
                for ((id, label) in HOWS) Choice(stringResource(label), on = id == how) {
                    how = id
                    state.store.put("merge", id)
                    close()
                }
            }
            val red = pull.checks.any { it.outcome == "Failed" || it.outcome == "Pending" }
            Primary(stringResource(if (sure) R.string.merge_anyway else R.string.merge), Modifier.fillMaxWidth(), !busy && !pull.conflicts) {
                if (red && !sure) sure = true
                else {
                    sure = false
                    act { state.api.session<JsonElement>(row, "merge_pull", mapOf("number" to pull.number, "how" to how, "commit" to pull.commit), dir) }
                }
            }
            if (red) Muted(stringResource(R.string.checks_red))
        }
    }
    if (pull.state != "merged") Secondary(stringResource(if (live) R.string.close_pull else R.string.reopen), Modifier.fillMaxWidth(), !busy, if (live) colors.er else colors.ink) {
        act { state.api.session<JsonElement>(row, "change_pull", mapOf("number" to pull.number, "what" to if (live) "close" else "reopen"), dir) }
    }
}

@Composable
private fun Watched(state: State, row: Row) {
    var watched by remember(row.id) { mutableStateOf<Boolean?>(null) }
    var failed by remember(row.id) { mutableStateOf("") }
    var wanted by remember(row.id) { mutableStateOf<Boolean?>(null) }
    var tries by remember(row.id) { mutableIntStateOf(0) }
    LaunchedEffect(row.id, tries) {
        attempt { state.api.worker<Boolean>(row.worker, "watch", mapOf("session" to row.id, "on" to wanted)) }
            .onSuccess { watched = it; failed = "" }
            .onFailure { failed = it.message.orEmpty() }
    }
    Toggle(stringResource(R.string.watch_pull), if (failed.isEmpty()) wanted ?: watched == true else watched == true) {
        wanted = it
        failed = ""
        tries++
    }
    Muted(stringResource(R.string.watch_about))
    if (failed.isNotEmpty()) Problem(failed)
}

@Composable
fun RemarkCard(remark: Remark, open: (() -> Unit)?, busy: Boolean, reply: suspend (String, Boolean) -> Result<Unit>) {
    var writing by remember(remark.thread?.id) { mutableStateOf(typed["reply.${remark.thread?.id}"]?.isNotEmpty() == true) }
    var text by held("reply.${remark.thread?.id}")
    var sending by remember { mutableStateOf(false) }
    var failed by remember(remark.thread?.id) { mutableStateOf("") }
    val scope = rememberCoroutineScope()
    fun send(said: String, resolve: Boolean) {
        sending = true
        failed = ""
        scope.launch {
            reply(said, resolve).onSuccess { writing = false; text = "" }.onFailure { failed = it.message.orEmpty() }
            sending = false
        }
    }
    Card {
        Column(Modifier.fillMaxWidth().clickable(enabled = open != null) { open?.invoke() }.padding(12.dp)) {
            val place = remark.path?.let { it + (remark.line?.let { n -> ":$n" } ?: "") }
            Muted(listOfNotNull(remark.author, place, stringResource(R.string.resolved).takeIf { remark.resolved }).joinToString(", "))
            Text(remark.text)
        }
        val thread = remark.thread ?: return@Card
        if (writing) Field(text, { text = it }, stringResource(R.string.reply_to, remark.author), Modifier.padding(horizontal = 12.dp), lines = 2)
        Row(Modifier.padding(horizontal = 4.dp)) {
            if (writing) {
                TextButton({ send(text.trim(), false) }, enabled = !busy && !sending && text.isNotBlank()) { Text(stringResource(if (sending) R.string.sending_review else R.string.send_reply)) }
                TextButton({ writing = false; text = "" }) { Text(stringResource(R.string.cancel)) }
            } else {
                TextButton({ writing = true }) { Text(stringResource(R.string.answer)) }
                if (thread.resolvable && !remark.resolved) TextButton({ send("", true) }, enabled = !busy && !sending) { Text(stringResource(R.string.resolve)) }
            }
        }
        if (failed.isNotEmpty()) Problem(failed, Modifier.padding(12.dp, 4.dp))
    }
}
