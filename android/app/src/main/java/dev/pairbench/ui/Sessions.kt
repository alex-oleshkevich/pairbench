package dev.pairbench.ui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.pairbench.Do
import dev.pairbench.Tree
import dev.pairbench.moment
import dev.pairbench.projectName
import dev.pairbench.R
import dev.pairbench.Row
import dev.pairbench.language
import dev.pairbench.mentioned
import dev.pairbench.titled
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import java.text.SimpleDateFormat
import java.util.Calendar
import java.util.Date
import java.util.Locale

data class Groups(val pinned: List<Row>, val projects: List<Pair<Pair<String, String>, List<Row>>>, val later: List<Row>, val done: List<Row>, val depth: Map<String, Int>)

fun isLater(row: Row, now: Long) =
    laterUntil(row)?.let { it > now } == true && row.state != "waiting"

private fun laterUntil(row: Row) = row.folder?.takeIf { it.startsWith("later:") }?.drop(6)?.toLongOrNull()

fun groups(rows: Collection<Row>, now: Long): Groups {
    val all = rows.filter { it.beside == null }
        .sortedByDescending { it.updated }
    val open = all.filter { !it.archived || it.state == "waiting" }
    val depth = HashMap<String, Int>()
    fun nested(list: List<Row>): List<Row> {
        val ids = list.mapTo(HashSet()) { it.id }
        val children = list.filter { it.parent in ids }.groupBy { it.parent }
        fun newest(row: Row): Long = maxOf(row.updated, children[row.id]?.maxOf(::newest) ?: 0)
        fun family(row: Row, level: Int): List<Row> {
            depth[row.id] = level
            return listOf(row) + children[row.id].orEmpty().flatMap { family(it, level + 1) }
        }
        return list.filter { it.parent !in ids }.sortedByDescending(::newest).flatMap { family(it, 0) }
    }
    return Groups(
        nested(open.filter { it.folder == "pinned" }),
        open.filter { it.folder != "pinned" && !isLater(it, now) }.groupBy { it.worker to it.project }.map { it.key to nested(it.value) },
        nested(open.filter { it.folder != "pinned" && isLater(it, now) }),
        nested(all.filter { it.archived && it.state != "waiting" }),
        depth,
    )
}

fun folderName(path: String) = path.trimEnd('/').substringAfterLast('/').ifEmpty { path }

@Composable
fun ago(time: Long, now: Long): String {
    val seconds = maxOf(0, now - time)
    val locale = LocalContext.current.language
    return when {
        seconds < 60 -> stringResource(R.string.now)
        seconds < 3600 -> stringResource(R.string.minutes, seconds / 60)
        seconds < 86400 -> stringResource(R.string.hours, seconds / 3600)
        seconds < 172800 -> stringResource(R.string.yesterday)
        else -> SimpleDateFormat(if (seconds < 604800) "EE" else "d MMM", locale).format(Date(time * 1000))
    }
}

@Composable
fun SessionList(state: State, modifier: Modifier = Modifier) {
    val link = state.link
    val now = now()
    var renamed by remember { mutableStateOf<Row?>(null) }
    var openLater by rememberSaveable { mutableStateOf(false) }
    var openDone by rememberSaveable { mutableStateOf(false) }
    val groups by remember(now) { derivedStateOf { groups(link.rows.values, now) } }

    Column(modifier.fillMaxSize()) {
        Header(stringResource(R.string.sessions)) {
            Tap(Glyph.Search, stringResource(R.string.search_commands)) { state.palette = true }
            Tap(Glyph.Gear, stringResource(R.string.settings)) { state.settings = "" }
            Tap(Glyph.Plus, stringResource(R.string.new_session)) { state.open(null); state.creating = true }
        }
        ConnectionNote(state)
        LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = 16.dp)) {
            @Composable
            fun row(row: Row) = SessionRow(state, row, now, groups.depth[row.id] ?: 0) { renamed = row }
            if (groups.pinned.isNotEmpty()) {
                item("h-pinned") { Group(stringResource(R.string.pinned)) }
                items(groups.pinned, { it.id }) { row(it) }
            }
            for ((place, rows) in groups.projects) {
                val (worker, project) = place
                item("h-$worker-$project") { Group(projectName(project, worker, link.workers.values)) }
                items(rows, { it.id }) { row(it) }
            }
            if (link.rows.isEmpty()) item("empty") {
                Muted(stringResource(if (link.status == dev.pairbench.Status.Open) R.string.no_sessions else R.string.loading), Modifier.padding(16.dp), MaterialTheme.typography.bodyMedium)
            }
            if (groups.later.isNotEmpty()) {
                item("h-later") { Group(stringResource(R.string.later), groups.later.size, openLater) { openLater = !openLater } }
                if (openLater) items(groups.later, { it.id }) { row(it) }
            }
            if (groups.done.isNotEmpty()) {
                item("h-done") { Group(stringResource(R.string.done_group), groups.done.size, openDone) { openDone = !openDone } }
                if (openDone) items(groups.done, { it.id }) { row(it) }
            }
        }
    }
    renamed?.let { RenameDialog(state, it) { renamed = null } }
}

@Composable
private fun Group(name: String, count: Int? = null, open: Boolean = false, onClick: (() -> Unit)? = null) {
    Row(
        Modifier.fillMaxWidth().then(if (onClick != null) Modifier.clickable(onClick = onClick) else Modifier)
            .heightIn(min = 40.dp).padding(start = 16.dp, end = 16.dp, top = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(name, style = MaterialTheme.typography.labelMedium, color = colors.mu, maxLines = 1, overflow = TextOverflow.Ellipsis)
        if (count != null) {
            Muted("  $count")
            Spacer(Modifier.width(4.dp))
            Mark(if (open) Glyph.Chevron else Glyph.Right, 14.dp, colors.mu)
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun SessionRow(state: State, row: Row, now: Long, depth: Int, rename: () -> Unit) {
    var menu by remember { mutableStateOf(false) }
    val current = state.link.current == row.id
    val swipe = rememberSwipeToDismissBoxState()
    val scope = rememberCoroutineScope()
    SwipeToDismissBox(
        swipe,
        onDismiss = {
            if (it == SwipeToDismissBoxValue.StartToEnd) state.link.to(row.id, Do.folder(if (row.folder == "pinned") null else "pinned"))
            else if (it == SwipeToDismissBoxValue.EndToStart) state.link.to(row.id, Do.done(!row.archived))
            scope.launch { swipe.reset() }
        },
        backgroundContent = {
            val end = swipe.dismissDirection == SwipeToDismissBoxValue.EndToStart
            if (swipe.dismissDirection != SwipeToDismissBoxValue.Settled) {
                Box(Modifier.fillMaxSize().background(colors.acs).padding(horizontal = 20.dp), if (end) Alignment.CenterEnd else Alignment.CenterStart) {
                    Text(
                        stringResource(if (end) if (row.archived) R.string.undone else R.string.finish else if (row.folder == "pinned") R.string.unpin else R.string.pin),
                        color = colors.ac, style = MaterialTheme.typography.labelLarge,
                    )
                }
            }
        },
    ) {
        Box(Modifier.background(colors.sf)) {
            Row(
                Modifier.fillMaxWidth().padding(start = (6 + depth * 16).dp, end = 6.dp).clip(RoundedCornerShape(10.dp))
                    .background(if (current) colors.acs else Color.Transparent)
                    .combinedClickable(onLongClick = { menu = true }) { state.open(row.id) }
                    .heightIn(min = 56.dp).padding(horizontal = 10.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Box(Modifier.width(16.dp)) {
                    when (row.state) {
                        "running" -> CircularProgressIndicator(Modifier.size(10.dp), colors.ac, 1.5.dp)
                        "waiting" -> Dot(colors.wa)
                        "failed" -> Dot(colors.er)
                        else -> if (row.commands > 0) Box(Modifier.size(8.dp).border(1.5.dp, colors.ac, CircleShape))
                        else if (row.unread) Dot(colors.ac)
                    }
                }
                Column(Modifier.weight(1f)) {
                    Text(
                        mentioned(LocalContext.current.titled(row.title), state.link.rows).ifEmpty { stringResource(R.string.new_session) },
                        style = MaterialTheme.typography.bodyLarge, fontWeight = if (row.unread) FontWeight.SemiBold else FontWeight.Medium,
                        maxLines = 1, overflow = TextOverflow.Ellipsis,
                    )
                    val (word, color) = when (row.state) {
                        "waiting" -> stringResource(R.string.state_waiting) to colors.wa
                        "failed" -> stringResource(R.string.state_failed) to colors.er
                        "running" -> stringResource(R.string.state_running) to colors.mu
                        else -> stringResource(if (row.commands > 0) R.string.state_background else R.string.state_ready) to colors.mu
                    }
                    val place = row.branch ?: folderName(row.project)
                    Text("$word, $place", color = color, style = MaterialTheme.typography.bodySmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                Spacer(Modifier.width(8.dp))
                val until = laterUntil(row)
                Muted(if (until != null && isLater(row, now)) stringResource(R.string.until_time, moment(until, now)) else ago(row.updated, now))
            }
            SessionMenu(state, row, menu, { menu = false }, rename)
        }
    }
}

private fun later(hours: Int): Long = Calendar.getInstance().run {
    if (hours > 0) add(Calendar.HOUR_OF_DAY, hours)
    else {
        add(Calendar.DAY_OF_MONTH, 1)
        set(Calendar.HOUR_OF_DAY, 9)
        set(Calendar.MINUTE, 0)
    }
    timeInMillis / 1000
}

@Composable
fun SessionMenu(state: State, row: Row, open: Boolean, close: () -> Unit, rename: () -> Unit) {
    var sure by remember(open) { mutableStateOf(false) }
    var adding by remember(open) { mutableStateOf(false) }
    val link = state.link
    val context = LocalContext.current
    fun run(work: () -> Unit) {
        close()
        work()
    }
    val meta = listOfNotNull(link.copy.head, link.besideCopy.head).find { it.meta.id == row.id }?.meta
    val extra = meta?.extra?.map { it.dir }.orEmpty()
    val working = row.state == "running" || row.state == "waiting"
    val noSide = stringResource(R.string.no_side_chat)
    DropdownMenu(open, close) {
        if (sure) {
            Muted(stringResource(R.string.delete_sure), Modifier.widthIn(max = 260.dp).padding(horizontal = 12.dp, vertical = 8.dp), MaterialTheme.typography.bodyMedium)
            var dirty by remember { mutableStateOf<Int?>(null) }
            var path by remember { mutableStateOf(row.project) }
            var unknown by remember { mutableStateOf(false) }
            LaunchedEffect(row.id) {
                attempt { state.api.session<Int>(row, "dirty") }.onSuccess { count ->
                    if (count > 0) {
                        val own = ((meta?.worktree as? JsonObject)?.get("path") as? JsonPrimitive)?.content ?: meta?.cwd?.ifEmpty { null }
                        val tree = if (own != null || row.branch == null) null
                        else attempt { state.api.worker<List<Tree>>(row.worker, "trees") }.getOrNull()?.find { row.id in it.sessions }
                        path = own ?: tree?.path ?: row.project
                    }
                    dirty = count
                }.onFailure { unknown = true }
            }
            val count = dirty
            val warning = when {
                unknown -> stringResource(R.string.dirty_unknown)
                count == null -> stringResource(R.string.dirty_checking)
                count > 0 -> stringResource(R.string.dirty_kept, count, path)
                else -> null
            }
            warning?.let { Text(it, Modifier.widthIn(max = 260.dp).padding(horizontal = 12.dp, vertical = 8.dp), colors.wa, style = MaterialTheme.typography.bodyMedium) }
            Choice(stringResource(R.string.delete), color = colors.er) { run { link.to(row.id, Do.delete) } }
            Choice(stringResource(R.string.cancel)) { sure = false }
        } else if (adding) {
            val free = link.workers[row.worker]?.projects.orEmpty().filter { it != row.project && it != meta?.cwd && it !in extra }
            for (dir in free) Choice(folderName(dir), dir) { run { link.to(row.id, Do.addFolder(dir)) } }
            if (free.isEmpty()) Muted(stringResource(R.string.no_other_projects), Modifier.padding(12.dp, 6.dp))
            Choice(stringResource(R.string.back)) { adding = false }
        } else {
            if (link.current == row.id && row.beside == null) {
                Choice(stringResource(R.string.side_chat)) { run { openSide(state, noSide) } }
            }
            if (meta != null && link.copy.head?.meta?.id == row.id) Choice(stringResource(R.string.usage)) { run { state.usage = row } }
            Choice(stringResource(R.string.rename)) { run(rename) }
            Choice(stringResource(if (row.folder == "pinned") R.string.unpin else R.string.pin)) { run { link.to(row.id, Do.folder(if (row.folder == "pinned") null else "pinned")) } }
            if (row.folder?.startsWith("later:") == true) {
                Choice(stringResource(R.string.unsnooze)) { run { link.to(row.id, Do.folder(null)) } }
            } else {
                Choice(stringResource(R.string.later_hours)) { run { link.to(row.id, Do.folder("later:${later(3)}")) } }
                Choice(stringResource(R.string.later_tomorrow)) { run { link.to(row.id, Do.folder("later:${later(0)}")) } }
            }
            Choice(stringResource(R.string.mark_unread)) { run { link.to(row.id, Do.unread(true)) } }
            Choice(stringResource(R.string.duplicate), stringResource(R.string.duplicate_about)) { run { state.duplicate(row.id) } }
            if (meta != null) {
                Choice(stringResource(R.string.add_folder), enabled = !working) { adding = true }
                for (dir in extra) Choice(stringResource(R.string.drop_folder, folderName(dir)), dir, enabled = !working) { run { link.to(row.id, Do.dropFolder(dir)) } }
                if (working && extra.isNotEmpty()) Muted(stringResource(R.string.folders_wait), Modifier.widthIn(max = 260.dp).padding(12.dp, 6.dp))
            }
            val movable = link.workers[row.worker]?.online == true && link.workers.values.any { it.online && it.name != row.worker }
            if (movable) Choice(stringResource(R.string.move_menu)) { run { state.moving = row } }
            Choice(stringResource(if (row.archived) R.string.undone else if (working || row.commands > 0) R.string.stop_finish else R.string.finish)) { run { link.to(row.id, Do.done(!row.archived)) } }
            Rule()
            Choice(stringResource(R.string.delete), color = colors.er) { sure = true }
        }
    }
}

@Composable
fun RenameDialog(state: State, row: Row, close: () -> Unit) {
    var title by remember(row.id) { mutableStateOf(row.title) }
    fun save() {
        if (title.isNotBlank()) state.link.to(row.id, Do.rename(title.trim()))
        close()
    }
    Sheet(stringResource(R.string.session_title), close, stringResource(R.string.save), title.isNotBlank(), ::save) {
        Field(title, { title = it }, stringResource(R.string.session_title), onDone = ::save)
    }
}
