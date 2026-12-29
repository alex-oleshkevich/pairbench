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
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.intOrNull

private val TRANSLIT = "a b v g d e zh z i y k l m n o p r s t u f h ts ch sh sch _ y _ e yu ya".split(" ")

fun slug(title: String): String {
    val latin = title.lowercase().replace('ё', 'е').map { if (it in 'а'..'я') TRANSLIT[it - 'а'].replace("_", "") else it.toString() }.joinToString("")
    return latin.replace(Regex("[^a-z0-9]+"), "-").take(50).trim('-').ifEmpty { "changes" }
}

private val HOWS = listOf("squash" to R.string.merge_squash, "merge" to R.string.merge_commit, "rebase" to R.string.merge_rebase)

@Composable
fun PullPanel(state: State, row: Row, modifier: Modifier = Modifier) {
    var info by remember(row.id) { mutableStateOf<PullInfo?>(null) }
    var lost by remember(row.id) { mutableStateOf("") }
    var failed by remember(row.id) { mutableStateOf("") }
    var busy by remember(row.id) { mutableStateOf(false) }
    var version by remember(row.id) { mutableIntStateOf(0) }
    val pending = info?.pull?.let { p -> p.state in listOf("open", "draft") && p.checks.any { it.outcome == "Pending" } } == true

    LaunchedEffect(row.id, version) {
        attempt { state.api.session<PullInfo>(row, "pull") }.onSuccess { info = it; lost = "" }.onFailure { lost = it.message.orEmpty() }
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
            pull == null -> NewPullForm(state, row, got, busy, ::act)
            else -> PullShown(state, row, got, pull, busy, ::act) { version++ }
        }
        if (failed.isNotEmpty()) Problem(failed)
    }
}

@Composable
private fun NewPullForm(state: State, row: Row, info: PullInfo, busy: Boolean, act: (suspend () -> Unit) -> Unit) {
    var title by rememberSaveable(row.id) { mutableStateOf(row.title) }
    var body by rememberSaveable(row.id) { mutableStateOf("") }
    var branch by rememberSaveable(row.id) { mutableStateOf(info.branch?.takeIf { it != info.base } ?: slug(row.title)) }
    var base by rememberSaveable(row.id) { mutableStateOf(info.base.orEmpty()) }
    var draft by rememberSaveable(row.id) { mutableStateOf(false) }
    var all by rememberSaveable(row.id) { mutableStateOf(true) }
    var message by rememberSaveable(row.id) { mutableStateOf(row.title) }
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
            if (commit != null) state.api.session<String>(row, "commit", commit)
            state.api.session<Pull?>(row, "create_pull", made)
        }
    }
    val ask = stringResource(R.string.ask_pull)
    Secondary(stringResource(R.string.agent_describes), Modifier.fillMaxWidth()) { state.tell(row.id, ask) }
}

@Composable
fun Toggle(label: String, value: Boolean, change: (Boolean) -> Unit) {
    Row(Modifier.fillMaxWidth().clickable { change(!value) }.heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(label, Modifier.weight(1f))
        Switch(value, null)
    }
}

@Composable
private fun PullShown(state: State, row: Row, info: PullInfo, pull: Pull, busy: Boolean, act: (suspend () -> Unit) -> Unit, refresh: () -> Unit) {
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
    Muted(listOf(stringResource(word), "${pull.base} ← ${pull.head}", review).filter { it.isNotEmpty() }.joinToString(" · "))
    if (pull.conflicts && live) Text(stringResource(R.string.conflicts, pull.base), color = colors.er)
    if (info.dirty > 0 && live) Text(stringResource(R.string.dirty, info.dirty), color = colors.wa)
    if (pull.unpushed > 0 && live) Secondary(pluralStringResource(R.plurals.push, pull.unpushed, pull.unpushed), enabled = !busy) {
        act { state.api.session<kotlinx.serialization.json.JsonElement>(row, "push") }
    }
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
                        else state.run { logs[id] = state.api.session<String>(row, "pull_log", about) }
                    }) { Text(stringResource(if (id in logs) R.string.hide_log else R.string.show_log)) }
                    TextButton({
                        state.run {
                            val log = logs[id] ?: state.api.session<String>(row, "pull_log", about)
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
        Text(stringResource(R.string.remarks), style = MaterialTheme.typography.titleSmall)
        val places = pull.remarks.map { remark ->
            val path = remark.place?.getOrNull(0)?.jsonPrimitive?.content
            val line = remark.place?.getOrNull(1)?.jsonPrimitive?.intOrNull
            Triple(remark, path, line)
        }
        for ((remark, path, line) in places) Card(Modifier.clickable(enabled = path != null) { state.show(path!!, line) }) {
            Column(Modifier.padding(12.dp)) {
                Muted(listOfNotNull(remark.author, path?.let { it + (line?.let { n -> ":$n" } ?: "") }, stringResource(R.string.resolved).takeIf { remark.resolved }).joinToString(" · "))
                Text(remark.text)
            }
        }
        val intro = stringResource(R.string.deal_with, pull.number)
        val open = places.filter { !it.first.resolved }
        if (open.isNotEmpty()) Secondary(stringResource(R.string.remarks_to_agent), Modifier.fillMaxWidth()) {
            val list = open.mapIndexed { n, (remark, path, line) -> "${n + 1}. ${remark.author}${path?.let { ", $it" + (line?.let { l -> ":$l" } ?: "") } ?: ""}\n${remark.text}" }
            state.tell(row.id, "$intro\n\n${list.joinToString("\n\n")}")
        }
    }
    if (live) {
        if (pull.state == "draft") {
            Muted(stringResource(R.string.draft_not_merged))
            Primary(stringResource(R.string.ready_for_review), Modifier.fillMaxWidth(), !busy) {
                act { state.api.session<kotlinx.serialization.json.JsonElement>(row, "change_pull", mapOf("number" to pull.number, "what" to "ready")) }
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
                    act { state.api.session<kotlinx.serialization.json.JsonElement>(row, "merge_pull", mapOf("number" to pull.number, "how" to how, "commit" to pull.commit)) }
                }
            }
            if (red) Muted(stringResource(R.string.checks_red))
        }
    }
    if (pull.state != "merged") Secondary(stringResource(if (live) R.string.close_pull else R.string.reopen), Modifier.fillMaxWidth(), !busy, if (live) colors.er else colors.ink) {
        act { state.api.session<kotlinx.serialization.json.JsonElement>(row, "change_pull", mapOf("number" to pull.number, "what" to if (live) "close" else "reopen")) }
    }
}
