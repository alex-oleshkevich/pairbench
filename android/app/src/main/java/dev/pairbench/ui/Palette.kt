package dev.pairbench.ui

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import dev.pairbench.*
import dev.pairbench.R
import kotlinx.coroutines.delay

data class Offered(val glyph: Glyph, val label: String, val about: String, val run: () -> Unit)

fun search(text: String, commands: List<Offered>, sessions: List<Offered>, files: List<Offered>, said: List<Offered>, project: List<Offered> = emptyList()): List<Offered> {
    val words = text.lowercase().split(Regex("\\s+")).filter { it.isNotEmpty() }
    if (words.isEmpty()) return commands.take(9) + sessions.take(6)
    fun fits(entry: Offered) = words.all { it in "${entry.label} ${entry.about}".lowercase() }
    return commands.filter(::fits).take(9) + sessions.filter(::fits).take(8) + files.filter(::fits).take(12) + project.filter(::fits).take(8) + said
}

@Composable
fun Palette(state: State) {
    val link = state.link
    val row = link.current?.let { link.rows[it] }
    val resources = androidx.compose.ui.platform.LocalResources.current
    var text by remember { mutableStateOf("") }
    var files by remember { mutableStateOf(emptyList<String>()) }
    var said by remember { mutableStateOf(emptyList<Pair<String, Hit>>()) }
    var problem by remember { mutableStateOf("") }
    var issues by remember { mutableStateOf(emptyList<Issue>()) }
    var docs by remember { mutableStateOf(emptyList<String>()) }
    val spot = row?.takeIf { it.project in link.workers[it.worker]?.projects.orEmpty() }?.let { Spot(it.worker, it.project, true) }
    val focus = remember { FocusRequester() }
    val close = { state.palette = false }

    LaunchedEffect(row?.id) {
        if (row != null) attempt { state.api.session<List<String>>(row, "files") }.onSuccess { files = it }
    }
    LaunchedEffect(spot?.key) {
        if (spot != null) attempt { state.api.project<List<Issue>>(spot.worker, spot.dir, "issues") }.onSuccess { issues = it }
    }
    LaunchedEffect(spot?.key) {
        if (spot != null) attempt { state.api.project<List<String>>(spot.worker, spot.dir, "docs") }.onSuccess { docs = it }
    }
    LaunchedEffect(text.trim()) {
        val wanted = text.trim()
        said = emptyList()
        problem = ""
        if (wanted.length < 2) return@LaunchedEffect
        delay(200)
        attempt { state.api.host<List<Found>>("search", wanted) }
            .onSuccess { found -> said = found.flatMap { f -> f.hits.map { f.session to it } } }
            .onFailure { problem = it.message.orEmpty() }
    }

    fun command(glyph: Glyph, name: Int, about: String = "", run: () -> Unit) = Offered(glyph, resources.getString(name), about, run)
    fun work(tab: String) {
        state.screen = null
        state.tab = tab
        state.work = true
    }
    val commands = buildList {
        add(command(Glyph.Plus, R.string.new_session) { state.open(null); state.creating = true })
        add(command(Glyph.Chat, R.string.session_list) { state.open(null) })
        add(command(Glyph.Gear, R.string.settings) { state.settings = "" })
        add(command(Glyph.Link, R.string.connect_device) { state.settings = "devices" })
        if (row != null) {
            add(command(Glyph.File, R.string.files_and_changes) { work("files") })
            add(command(Glyph.Max, R.string.tab_terminal) { work("terminal") })
            add(command(Glyph.Chat, R.string.side_chat) { openSide(state, resources.getString(R.string.no_side_chat)) })
            add(command(Glyph.Pr, R.string.pull_request) { work("pull") })
            val working = row.state == "running" || row.state == "waiting"
            if (working) add(command(Glyph.Stop, R.string.stop_agent) { link.to(row.id, Do.stop) })
            if (working || row.commands > 0) add(command(Glyph.Stop, R.string.stop_all) { link.to(row.id, Do.stopAll) })
            if (link.workers[row.worker]?.agents?.find { it.id == row.agent }?.ownModes == false) add(command(Glyph.Chat, R.string.compact) { link.to(row.id, Do.compact) })
            add(command(Glyph.Search, R.string.review_by_agent, resources.getString(R.string.review_by_agent_about)) { link.to(row.id, Do.review()) })
            val pinned = row.folder == "pinned"
            add(command(Glyph.Check, if (pinned) R.string.unpin_session else R.string.pin_session) { link.to(row.id, Do.folder(if (pinned) null else "pinned")) })
            add(command(Glyph.Check, if (row.archived) R.string.undone_session else if (working || row.commands > 0) R.string.stop_finish else R.string.finish_session) { link.to(row.id, Do.done(!row.archived)) })
            add(command(Glyph.Branch, R.string.duplicate, resources.getString(R.string.duplicate_about)) { state.duplicate(row.id) })
        }
        add(command(Glyph.Pr, R.string.reviews, resources.getString(R.string.project_pulls)) { state.place("reviews"); val kept = state.screen; state.open(null); state.screen = kept })
        add(command(Glyph.Issue, R.string.issues) { state.place("issues"); val kept = state.screen; state.open(null); state.screen = kept })
        add(command(Glyph.Docs, R.string.docs) { state.place("docs"); val kept = state.screen; state.open(null); state.screen = kept })
        add(command(Glyph.Flow, R.string.flows) { state.place("flows"); val kept = state.screen; state.open(null); state.screen = kept })
    }
    val untitled = stringResource(R.string.new_session)
    fun place(screen: String, id: String) {
        val at = spot ?: return
        state.open(null)
        state.spot(at.key)
        state.chosen["$screen\n${at.key}"] = id
        state.screen = screen
    }
    val project = issues.map { Offered(Glyph.Issue, it.title, it.name) { place("issues", it.id) } } +
        docs.map { Offered(Glyph.Docs, folderName(it), it) { place("docs", it) } }
    val context = androidx.compose.ui.platform.LocalContext.current
    val sessions = link.rows.values.filter { it.beside == null }.sortedByDescending { it.updated }
        .map { Offered(Glyph.Chat, context.titled(it.title).ifEmpty { untitled }, projectName(it.project, it.worker, link.workers.values)) { state.go(it.id) } }
    val names = files.map { path -> Offered(Glyph.File, folderName(path), path) { state.show(path) } }
    val hits = said.map { (session, hit) ->
        Offered(Glyph.Chat, hit.text, link.rows[session]?.title?.let(context::titled)?.ifEmpty { null } ?: untitled) {
            state.go(session)
            state.jump = session to hit.item
        }
    }
    val found = search(text, commands, sessions, names, hits, project)

    Dialog(close, DialogProperties(usePlatformDefaultWidth = false)) {
        Surface(Modifier.widthIn(max = 640.dp).fillMaxSize(), color = colors.sf) {
            Column(Modifier.safeDrawingPadding()) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Tap(Glyph.Back, stringResource(R.string.back), onClick = close)
                    Field(text, { text = it }, stringResource(R.string.palette_hint), Modifier.focusRequester(focus).weight(1f).padding(end = 12.dp))
                }
                if (problem.isNotEmpty()) Problem(problem, Modifier.padding(16.dp, 6.dp))
                LazyColumn(Modifier.fillMaxSize()) {
                    items(found.size) { n ->
                        val entry = found[n]
                        if (entry in hits && found.getOrNull(n - 1) !in hits) Heading(stringResource(R.string.in_talks))
                        ListLine(entry.label, false, entry.about.take(32), lead = { Mark(entry.glyph, 18.dp, colors.mu); Spacer(Modifier.width(10.dp)) }) {
                            close()
                            entry.run()
                        }
                    }
                    if (found.isEmpty()) item { Muted(stringResource(R.string.nothing_found), Modifier.padding(16.dp)) }
                }
            }
        }
    }
    LaunchedEffect(Unit) { focus.requestFocus() }
}
