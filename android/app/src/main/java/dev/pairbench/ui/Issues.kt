package dev.pairbench.ui

import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import dev.pairbench.*
import dev.pairbench.R
import java.time.Instant
import kotlinx.serialization.json.JsonElement

private fun closed(state: String) = state.lowercase() in setOf("closed", "done", "completed", "canceled")

fun names(title: String, issue: String) = Regex(Regex.escape(issue) + "(?!\\d)").containsMatchIn(title)

@Composable
fun Issues(state: State, spot: Spot, phone: Boolean) {
    val key = "issues\n${spot.key}"
    val id = state.chosen[key]
    var issues by remember { mutableStateOf<List<Issue>?>(null) }
    var listError by remember { mutableStateOf("") }
    var version by remember { mutableIntStateOf(0) }
    var issue by remember(id) { mutableStateOf<Issue?>(null) }
    var error by remember(id) { mutableStateOf("") }
    var reread by remember(id) { mutableIntStateOf(0) }
    var busy by remember(id) { mutableStateOf("") }
    var failed by remember(id) { mutableStateOf("") }
    var asking by remember(id) { mutableStateOf(false) }
    val sources = state.sources[spot.key]
    val service = if (sources?.issues == "linear") "Linear" else "GitHub"
    val draft = "issue.${spot.key}.$id"
    var comment by remember(id) { mutableStateOf(state.store.get(draft).orEmpty()) }
    val uri = LocalUriHandler.current
    val context = androidx.compose.ui.platform.LocalContext.current
    val now = now()
    val noAgent = stringResource(R.string.no_installed_agent)
    val intro = stringResource(R.string.issue_context)

    LaunchedEffect(version, sources?.issues) {
        listError = ""
        if (sources?.issues == "none") return@LaunchedEffect
        attempt { state.api.project<List<Issue>>(spot.worker, spot.dir, "issues") }.onSuccess { issues = it }.onFailure { listError = it.message.orEmpty() }
    }
    LaunchedEffect(id, version, reread) {
        if (id == null) return@LaunchedEffect
        error = ""
        attempt { state.api.project<Issue>(spot.worker, spot.dir, mapOf("issue" to id)) }.onSuccess { issue = it }.onFailure { error = it.message.orEmpty() }
    }

    fun act(what: String, job: suspend () -> Unit) {
        busy = what
        failed = ""
        state.run {
            attempt { job() }.onFailure { failed = it.message.orEmpty() }
            busy = ""
        }
    }

    val shown = issue
    Frame(
        state, spot, R.string.issues, phone, id != null, { state.chosen.remove(key) },
        tools = { Tap(Glyph.Reload, stringResource(R.string.refresh)) { version++ } },
        list = {
            if (sources?.issues == "none") {
                Muted(stringResource(R.string.issues_off), Modifier.padding(16.dp))
                TextButton({ state.settings = "projects" }) { Text(stringResource(R.string.set_up)) }
            } else {
                if (listError.isNotEmpty()) Problem(listError, Modifier.padding(16.dp))
                if (issues?.isEmpty() == true) Muted(stringResource(R.string.no_issues), Modifier.padding(16.dp))
                if (issues == null && listError.isEmpty()) Muted(stringResource(R.string.loading), Modifier.padding(16.dp))
                for (i in issues.orEmpty()) ListLine(i.title, i.id == id, i.name) { state.chosen[key] = i.id }
            }
        },
        bar = {
            Muted(shown?.let { "${it.name}, $service" }.orEmpty(), Modifier.widthIn(min = 120.dp).weight(1f), lines = 1)
            if (shown != null) {
                Tap(Glyph.External, stringResource(R.string.open_in, service)) { runCatching { uri.openUri(shown.url) } }
                if (!closed(shown.state)) TextButton({ asking = true }, enabled = busy.isEmpty()) { Text(stringResource(R.string.close_issue)) }
                TextButton({
                    val said = shown.comments.map { "${it.author ?: "?"}:\n${it.text}" }
                    val data = (listOf(shown.text.orEmpty()) + said).joinToString("\n\n").replace("</issue", "<\\/issue")
                    val context = "${intro.format(shown.name)}\n<issue>\n$data\n</issue>"
                    act("start") { startSession(state, spot, Out.prompt("${shown.name} ${shown.title}\n${shown.url}", context = context), noAgent) }
                }, enabled = busy.isEmpty() && spot.online) { Text(stringResource(if (busy == "start") R.string.creating else R.string.start_session)) }
            }
        },
    ) {
        if (id == null) Centered(stringResource(R.string.choose_issue))
        else Body {
            if (error.isNotEmpty()) Failure(error) { reread++ }
            if (failed.isNotEmpty()) Problem(failed)
            if (shown == null) {
                if (error.isEmpty()) Muted(stringResource(R.string.loading))
                return@Body
            }
            val context = LocalContext.current
            Text(shown.title, style = MaterialTheme.typography.titleMedium)
            val word = if (closed(shown.state)) stringResource(R.string.issue_closed) else if (shown.state.uppercase() == "OPEN") stringResource(R.string.pull_open) else shown.state
            val who = if (shown.assignees.isEmpty()) "" else ". " + stringResource(R.string.assignees, shown.assignees.joinToString())
            Muted((listOfNotNull(word, shown.author) + shown.labels).filter { it.isNotEmpty() }.joinToString(", ") + who)
            if (shown.text.isNullOrEmpty()) Muted(stringResource(R.string.no_description))
            else Markdown(unpictured(shown.text) { picture(it).text(context) }, { _, _ -> })
            Text(stringResource(R.string.comments), style = MaterialTheme.typography.titleSmall)
            if (shown.comments.isEmpty()) Muted(stringResource(R.string.no_comments))
            for (c in shown.comments) Column {
                val time = runCatching { Instant.parse(c.time).epochSecond }.getOrNull()
                Muted((c.author ?: stringResource(R.string.somebody)) + (time?.let { ", " + ago(it, now) } ?: ""))
                Markdown(unpictured(c.text) { picture(it).text(context) }, { _, _ -> })
            }
            Field(comment, { comment = it; state.store.put(draft, it.ifEmpty { null }) }, stringResource(R.string.comment_in, service), lines = 3)
            Secondary(stringResource(if (busy == "comment") R.string.sending_review else R.string.send), enabled = busy.isEmpty() && comment.isNotBlank()) {
                val text = comment.trim()
                act("comment") {
                    state.api.project<JsonElement>(spot.worker, spot.dir, mapOf("comment" to mapOf("issue" to id, "text" to text)))
                    if (comment.trim() == text) {
                        state.store.put(draft, null)
                        comment = ""
                    }
                    reread++
                }
            }
            val sessions = state.link.rows.values.filter { it.worker == spot.worker && it.project == spot.dir && it.beside == null && names(it.title, shown.name) }
                .sortedByDescending { it.updated }
            if (sessions.isNotEmpty()) {
                Text(stringResource(R.string.issue_sessions), style = MaterialTheme.typography.titleSmall)
                Column { for (row in sessions) ListLine(context.titled(row.title), false, ago(row.updated, now)) { state.go(row.id) } }
            }
        }
    }
    if (asking && shown != null) Sheet(stringResource(R.string.close_issue), { asking = false }, stringResource(R.string.close), onConfirm = {
        asking = false
        act("close") {
            state.api.project<JsonElement>(spot.worker, spot.dir, mapOf("close" to shown.id))
            version++
        }
    }) { Text(stringResource(R.string.close_issue_sure, shown.name, service)) }
}
