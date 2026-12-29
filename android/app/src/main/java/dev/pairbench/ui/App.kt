package dev.pairbench.ui

import kotlinx.serialization.json.JsonObject
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.platform.LocalConfiguration
import androidx.activity.compose.PredictiveBackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import dev.pairbench.R
import dev.pairbench.PullInfo
import dev.pairbench.projectName
import dev.pairbench.mentioned
import dev.pairbench.Row
import dev.pairbench.Status
import dev.pairbench.cards
import dev.pairbench.titled
import kotlinx.coroutines.CancellationException

@Composable
fun App(state: State) {
    val dark = when (state.theme) { "dark" -> true; "light" -> false; else -> isSystemInDarkTheme() }
    Theme(dark) {
        Surface(Modifier.fillMaxSize(), color = colors.sf) {
            Box(Modifier.fillMaxSize().safeDrawingPadding()) {
                val link = state.link
                if (link.status == Status.Out || link.status == Status.Refused || state.entrance != null) {
                    PredictiveBackHandler(state.entrance != null) { it.collect {}; state.entrance = null }
                    Enter(state)
                } else {
                    Workspace(state)
                    if (state.palette) Palette(state)
                    state.moving?.let { MoveSession(state, it) { state.moving = null } }
                    state.usage?.let { UsageSheet(state, it) { state.usage = null } }
                }
                link.problem?.let { problem ->
                    Snackbar(
                        Modifier.align(Alignment.BottomCenter).padding(12.dp),
                        action = { TextButton({ link.problem = null }) { Text(stringResource(R.string.close)) } },
                    ) { Text(problem) }
                }
            }
        }
    }
}

/** Follows the finger of the system back gesture. */
@Composable
private fun Returning(enabled: Boolean, back: () -> Unit, content: @Composable () -> Unit) {
    var progress by remember { mutableFloatStateOf(0f) }
    PredictiveBackHandler(enabled) { events ->
        try {
            events.collect { progress = it.progress }
            back()
        } catch (e: CancellationException) {
            throw e
        } finally {
            progress = 0f
        }
    }
    Box(Modifier.fillMaxSize().graphicsLayer { translationX = progress * size.width * .15f; scaleX = 1 - progress * .05f; scaleY = 1 - progress * .05f }) { content() }
}

// A phone on its side is wide too, so the screen itself has to be large.
@Composable
fun wide(width: Dp) = width >= 600.dp && LocalConfiguration.current.smallestScreenWidthDp >= 600

@Composable
fun Workspace(state: State) {
    val link = state.link
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val wide = wide(maxWidth)
        val width = maxWidth
        val row = link.current?.let { link.rows[it] }
        if (state.settings != null) {
            val back = { state.settings = if (state.settings.isNullOrEmpty()) null else "" }
            Returning(true, back) { Settings(state, back) }
        } else if (wide && state.screen != null) {
            Row(Modifier.fillMaxSize()) {
                Rail(state)
                VerticalDivider(color = colors.ln)
                Screens(state, false, Modifier.weight(1f))
            }
        } else if (state.screen != null) {
            Screens(state, true)
        } else if (wide) {
            Row(Modifier.fillMaxSize()) {
                Rail(state)
                VerticalDivider(color = colors.ln)
                SessionList(state, Modifier.width(if (width >= 840.dp) 280.dp else 260.dp))
                VerticalDivider(color = colors.ln)
                if (row == null) NewSession(state, modifier = Modifier.weight(1f))
                else key(row.id) {
                    if (width >= 840.dp) Split(state, row, Modifier.weight(1f))
                    else Returning(state.work, { state.work = false }) { Single(state, row, null, Modifier.fillMaxSize()) }
                }
            }
        } else if (row != null) {
            val back = { if (state.work) state.work = false else state.open(null) }
            Returning(true, back) { key(row.id) { Single(state, row, back, Modifier.fillMaxSize()) } }
        } else if (state.creating || link.current != null) {
            Returning(true, { state.open(null) }) {
                if (link.current != null) Column {
                    Header(stringResource(R.string.loading), { state.open(null) })
                    ConnectionNote(state)
                } else NewSession(state, { state.open(null) })
            }
        } else Column {
            SessionList(state, Modifier.weight(1f))
            Bar(state)
        }
        if (state.settings == null && state.screen == null) SideChat(state, Modifier.align(Alignment.CenterEnd).then(if (wide) Modifier.width(420.dp) else Modifier.fillMaxWidth()))
    }
}

/** Agent and working area side by side; the border between them is dragged. */
@Composable
private fun Split(state: State, row: Row, modifier: Modifier) {
    LoadArtifacts(state, row)
    var panel by remember { mutableStateOf(true) }
    BoxWithConstraints(modifier) {
        val total = constraints.maxWidth.toFloat()
        Row(Modifier.fillMaxSize()) {
            Column(if (panel) Modifier.fillMaxWidth(state.split) else Modifier.weight(1f)) {
                AgentHeader(state, row, null, panel) { panel = !panel }
                Agent(state, row, Modifier.weight(1f))
            }
            if (panel) {
                val name = stringResource(R.string.agent_width)
                Box(
                    Modifier.width(16.dp).fillMaxHeight().semantics { contentDescription = name }.pointerInput(total) {
                        detectHorizontalDragGestures(onDragEnd = { state.store.put("split", state.split.toString()) }) { _, by ->
                            state.split = (state.split + by / total).coerceIn(.25f, .75f)
                        }
                    },
                    Alignment.Center,
                ) {
                    VerticalDivider(color = colors.ln)
                    Box(Modifier.size(5.dp, 36.dp).background(colors.ln, androidx.compose.foundation.shape.CircleShape))
                }
                Work(state, row, Modifier.weight(1f))
            }
        }
    }
}

@Composable
private fun LoadArtifacts(state: State, row: Row) {
    val link = state.link
    val copy = link.copy
    val given by remember(copy) { derivedStateOf { cards(copy.entries) } }
    LaunchedEffect(row.id, given, copy.head?.meta?.inTurn, link.status) { if (link.status == Status.Open) state.loadArtifacts(row.id) }
}

/** One of the two parts at a time. */
@Composable
private fun Single(state: State, row: Row, back: (() -> Unit)?, modifier: Modifier) {
    LoadArtifacts(state, row)
    Column(modifier) {
        AgentHeader(state, row, back ?: if (state.work) ({ state.work = false }) else null, state.work) { state.work = !state.work }
        if (state.work) Work(state, row, Modifier.weight(1f)) else Agent(state, row, Modifier.weight(1f))
    }
}

@Composable
private fun AgentHeader(state: State, row: Row, back: (() -> Unit)?, on: Boolean, toggle: () -> Unit) {
    var menu by remember { mutableStateOf(false) }
    var renaming by remember { mutableStateOf(false) }
    val meta = state.link.copy.head?.meta?.takeIf { it.id == row.id }
    val own = if (meta != null && meta.worktree == null) stringResource(R.string.project_folder) else null
    val place = listOfNotNull(projectName(row.project, row.worker, state.link.workers.values), own, row.branch).joinToString(", ")
    Header(mentioned(androidx.compose.ui.platform.LocalContext.current.titled(row.title), state.link.rows).ifEmpty { stringResource(R.string.new_session) }, back, place) {
        Tap(Glyph.Search, stringResource(R.string.search_commands)) { state.palette = true }
        Tap(Glyph.Panel, stringResource(R.string.work_area), tint = if (on) colors.ac else colors.ink, onClick = toggle)
        Box {
            Tap(Glyph.More, stringResource(R.string.session_menu)) { menu = true }
            SessionMenu(state, row, menu, { menu = false }) { renaming = true }
        }
    }
    Rule()
    if (renaming) RenameDialog(state, row) { renaming = false }
}

@Composable
fun ConnectionNote(state: State) {
    val link = state.link
    if (link.status == Status.Open) return
    val unsent = link.commands.count { !it.accepted }
    Text(
        stringResource(R.string.no_link_to, link.host.substringAfter("://")) + if (unsent > 0) " " + stringResource(R.string.unsent, unsent) else "",
        Modifier.fillMaxWidth().background(colors.was).padding(16.dp, 8.dp), colors.wa, style = MaterialTheme.typography.bodySmall,
    )
}

@Composable
private fun Agent(state: State, row: Row, modifier: Modifier) {
    val link = state.link
    Column(modifier.fillMaxWidth()) {
        ConnectionNote(state)
        val worker = link.workers[row.worker]
        if (link.status == Status.Open && worker?.online == false) Text(stringResource(R.string.worker_offline, row.worker), Modifier.padding(16.dp, 6.dp), colors.wa)
        Feed(state, row, link.copy, Modifier.weight(1f))
        Column(Modifier.widthIn(max = 860.dp).align(Alignment.CenterHorizontally)) { Composer(state, row, link.copy) }
    }
}

@Composable
fun Work(state: State, row: Row, modifier: Modifier = Modifier) {
    var info by remember(row.id, state.folder) { mutableStateOf<PullInfo?>(null) }
    val turn = state.link.copy.head?.meta?.inTurn
    LaunchedEffect(row.id, state.folder, state.link.status, turn) {
        attempt { state.api.session<PullInfo?>(row, "pull", dir = otherFolder(state)) }.onSuccess { info = it }
    }
    val local = info?.takeIf { !it.remote }
    val android = state.link.workers[row.worker]?.android?.contains(row.project) == true
    val tab = if (state.tab == "pull" && local != null) "files" else state.tab
    Column(modifier.fillMaxSize()) {
        Tabs(
            listOfNotNull(
                "files" to stringResource(R.string.tab_files), "terminal" to stringResource(R.string.tab_terminal),
                ("pull" to "PR").takeIf { local == null },
                "browser" to stringResource(R.string.tab_browser),
                ("device" to stringResource(R.string.tab_device)).takeIf { android || tab == "device" },
            ),
            tab,
        ) { state.tab = it }
        if (tab == "files" || tab == "pull") FolderPick(state)
        if (tab == "files" && local != null) LocalWork(state, row, local)
        when (tab) {
            "terminal" -> Terminals(state, row)
            "pull" -> PullPanel(state, row)
            "browser" -> Remote(state, row, false)
            "device" -> Remote(state, row, true)
            else -> Files(state, row)
        }
    }
}

fun otherFolder(state: State) = state.folder?.takeIf { dir -> state.link.copy.head?.meta?.extra?.any { it.dir == dir } == true }

@Composable
private fun FolderPick(state: State) {
    val meta = state.link.copy.head?.meta?.takeIf { it.extra.isNotEmpty() } ?: return
    val chosen = otherFolder(state) ?: meta.cwd
    Drop(folderName(chosen), Modifier.padding(horizontal = 8.dp), colors.ac) { close ->
        for (dir in listOf(meta.cwd) + meta.extra.map { it.dir }) Choice(folderName(dir), dir, dir == chosen) {
            state.folder = dir.takeIf { it != meta.cwd }
            state.file = null
            close()
        }
    }
}

@Composable
private fun LocalWork(state: State, row: Row, info: PullInfo) {
    val commit = stringResource(R.string.ask_commit)
    val origin = state.link.copy.head?.meta?.worktree?.let { (it as? JsonObject)?.get("origin") }.takeIf { state.folder == null }
    var checkedOut by remember(row.id, origin) { mutableStateOf<String?>(null) }
    LaunchedEffect(row.id, origin, info.base) {
        if (origin != null && info.base.isNullOrEmpty()) attempt { state.api.pulls<PullInfo>(row.worker, row.project, "pull") }.onSuccess { checkedOut = it.branch }
    }
    val target = info.base?.ifEmpty { null } ?: checkedOut ?: stringResource(R.string.main_branch)
    val merge = stringResource(R.string.ask_merge, target, row.project)
    androidx.compose.foundation.layout.Row(Modifier.padding(horizontal = 12.dp, vertical = 4.dp), Arrangement.spacedBy(8.dp)) {
        if (info.dirty > 0) Secondary(stringResource(R.string.commit_work)) { state.tell(row.id, commit) }
        if (row.branch != null) Secondary(stringResource(R.string.merge_into, target)) { state.tell(row.id, merge) }
    }
}
