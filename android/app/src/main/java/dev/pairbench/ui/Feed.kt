package dev.pairbench.ui

import dev.pairbench.R
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.selection.selectable
import androidx.compose.ui.semantics.Role
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.*
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.pairbench.*
import dev.pairbench.Span
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

data class Part(val key: String, val entries: List<Entry>, val deeds: Boolean)

/** What each subagent did, by the call that started it. */
fun under(entries: List<Entry>): Map<String, List<Entry>> {
    val seen = HashSet<String>()
    val under = HashMap<String, MutableList<Entry>>()
    for (entry in entries) {
        seen.add(entry.id)
        val parent = entry.parent
        if (parent != null && parent in seen) under.getOrPut(parent, ::mutableListOf).add(entry)
    }
    return under
}

private fun card(entry: Entry, under: Map<String, List<Entry>>) = entry.kind == "tool" && !entry.page && (entry.agent || entry.id in under)

private fun planned(item: Item) = item.kind == "tool" && item.name == "ExitPlanMode"

fun parts(entries: List<Entry>, under: Map<String, List<Entry>> = under(entries), cards: Map<String, String> = emptyMap()): List<Part> {
    val parts = mutableListOf<Part>()
    var deeds = mutableListOf<Entry>()
    for ((index, entry) in entries.withIndex()) {
        if (entry.parent in under) continue
        if (entry.kind == "thought" || entry.kind == "tool" && !entry.page && entry.id !in cards && !card(entry, under) && !planned(entry.item) && reply(entry.item) == null) {
            if (deeds.isEmpty()) {
                deeds = mutableListOf(entry)
                parts += Part("${entry.id}/$index", deeds, true)
            } else deeds.add(entry)
        } else {
            deeds = mutableListOf()
            parts += Part("${entry.id}/$index", listOf(entry), false)
        }
    }
    return parts
}

@Composable
fun Feed(state: State, row: Row, copy: Copy, modifier: Modifier = Modifier) {
    val link = state.link
    val head = copy.head
    // A side chat begins with a copy of the conversation, but has no artifacts.
    val named by remember(copy, row.beside) { derivedStateOf { if (row.beside == null) cards(copy.entries) else emptyMap() } }
    val arranged by remember(copy, row.beside) { derivedStateOf { under(copy.entries).let { it to parts(copy.entries, it, named).asReversed() } } }
    val (under, blocks) = arranged
    val sending = link.commands.filter { it.session == row.id && it.message != null }
    val list = rememberLazyListState()
    var follow by remember(copy) { mutableStateOf(true) }
    val near = with(LocalDensity.current) { 48.dp.roundToPx() }
    val atEnd by remember { derivedStateOf { list.firstVisibleItemIndex == 0 && list.firstVisibleItemScrollOffset < near } }

    // Only a person leaves the end.
    LaunchedEffect(list, copy) {
        var scrolled = false
        snapshotFlow { list.isScrollInProgress }.collect { moving ->
            if (moving) { scrolled = true; follow = false }
            else if (scrolled) follow = atEnd
        }
    }
    val failed = head?.takeIf { !it.meta.inTurn && it.requests.isEmpty() }?.meta?.failed
    val shown = blocks.filterNot { part ->
        failed != null && part === blocks.firstOrNull() && part.entries[0].kind == "notice" && part.entries[0].item.text == failed
    }
    val limited = head?.meta?.limitHit == true
    val held = head?.meta?.held == true
    val working = (head?.meta?.inTurn == true || held) && head?.requests.isNullOrEmpty()
    var found by remember(copy) { mutableStateOf(emptySet<String>()) }
    val jump = state.jump?.takeIf { it.first == row.id }?.second
    LaunchedEffect(jump, shown.size) {
        val chain = generateSequence(jump) { id -> copy.entries.find { it.id == id }?.parent }.toSet()
        val at = shown.indexOfFirst { part -> part.entries.any { it.id in chain } }
        if (jump == null || at < 0) return@LaunchedEffect
        follow = false
        found = chain
        val index = listOf(limited, failed != null, working).count { it } + (head?.requests?.size ?: 0) + sending.size + at
        list.scrollToItem(index)
        // The list is upside down: its start is the bottom, and the beginning of the part belongs at the top.
        list.layoutInfo.visibleItemsInfo.firstOrNull { it.index == index }?.let { list.scrollToItem(index, it.size - list.layoutInfo.viewportSize.height) }
        state.jump = null
    }
    var sent by remember(copy) { mutableStateOf(sending.map { it.id }.toSet()) }
    val ids = sending.map { it.id }.toSet()
    LaunchedEffect(ids) {
        if (!sent.containsAll(ids)) {
            follow = true
            list.requestScrollToItem(0)
        }
        sent = ids
    }
    val born = head?.meta?.created?.takeIf { row.beside != null && it > 0 }
    val side = born?.let { at -> copy.entries.indexOfFirst { it.item.started >= at * 1000 } }
    val divided = side?.takeIf { it > 0 }?.let { copy.entries[it].id }
    val size = blocks.size + sending.size + (head?.requests?.size ?: 0)
    LaunchedEffect(size, head?.meta?.inTurn) {
        if (follow) list.requestScrollToItem(0)
    }

    Column(modifier.fillMaxWidth()) {
    Box(Modifier.weight(1f).fillMaxWidth()) {
        LazyColumn(
            Modifier.fillMaxSize(),
            state = list,
            reverseLayout = true,
            contentPadding = PaddingValues(16.dp, 12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.Top),
        ) {
            if (limited) item("limit") {
                Card(border = colors.wa, fill = colors.was) {
                    Column(Modifier.padding(12.dp), Arrangement.spacedBy(10.dp)) {
                        val language = LocalContext.current.language
                        Text(stringResource(R.string.limit_hit, head?.meta?.limit?.let { money(it, language) }.orEmpty()), style = MaterialTheme.typography.titleMedium)
                        Primary(stringResource(R.string.without_limit), Modifier.fillMaxWidth()) { link.to(row.id, Do.limit(null)) }
                    }
                }
            }
            if (failed != null) item("failed") { Failed(state, row, copy, failed, sending.isNotEmpty()) { follow = true } }
            if (working) item("status") {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    CircularProgressIndicator(Modifier.size(12.dp), colors.ac, 1.5.dp)
                    Spacer(Modifier.width(8.dp))
                    Muted(
                        when {
                            head?.interrupting == true -> stringResource(R.string.stopping)
                            held -> stringResource(R.string.held)
                            else -> LocalContext.current.said(head?.statusLine.orEmpty()).ifEmpty { stringResource(R.string.state_running) }
                        },
                    )
                }
            }
            items(head?.requests.orEmpty().asReversed(), { "r-${it.id}" }) { RequestCard(state, row.id, it) }
            items(sending.asReversed(), { "c-${it.id}" }) {
                Bubble(mentioned(it.message.orEmpty(), link.rows)) {
                    val away = link.workers[row.worker]?.online == false
                    Muted(
                        when {
                            it.accepted && away -> stringResource(R.string.waits_worker, row.worker)
                            it.accepted -> stringResource(R.string.delivered)
                            link.status != dev.pairbench.Status.Open -> stringResource(R.string.goes_later)
                            else -> stringResource(R.string.sending)
                        },
                    )
                }
            }
            if (side == -1 && copy.entries.isNotEmpty()) item("side-start") { SideStart() }
            items(shown, { it.key }, { if (it.deeds) "deeds" else it.entries[0].kind }) { part ->
                Box(Modifier.background(if (part.entries.any { it.id in found }) colors.acs else Color.Transparent)) {
                    val first = part.entries[0]
                    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                        if (part.entries.any { it.id == divided }) SideStart()
                        when {
                            part.deeds -> Deeds(state, part.entries, part.entries.find { it.id in found }?.id)
                            first.id in named -> ArtifactCard(state, row, named.getValue(first.id))
                            card(first, under) -> Subagent(state, row, copy, first, under, found)
                            else -> FeedItem(state, row, copy, first)
                        }
                    }
                }
            }
            if (head == null) item("loading") { Muted(stringResource(R.string.loading)) }
        }
        if (!atEnd) {
            Secondary(
                stringResource(if (head?.requests.isNullOrEmpty()) R.string.to_end else R.string.agent_waits),
                Modifier.align(Alignment.BottomCenter).padding(bottom = 6.dp),
            ) {
                follow = true
                list.requestScrollToItem(0)
            }
        }
    }
    Doing(state, row, copy, Modifier.align(Alignment.CenterHorizontally))
    }
}

@Composable
private fun SideStart() {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Rule(Modifier.weight(1f))
        Muted(stringResource(R.string.side_starts), Modifier.padding(horizontal = 8.dp))
        Rule(Modifier.weight(1f))
    }
}

@Composable
private fun Bubble(text: String, modifier: Modifier = Modifier, under: @Composable () -> Unit = {}) {
    Row(Modifier.fillMaxWidth(), Arrangement.End) {
        Column(Modifier.widthIn(max = 520.dp).padding(start = 40.dp).clip(RoundedCornerShape(12.dp)).background(colors.bg).then(modifier).padding(horizontal = 14.dp, vertical = 10.dp)) {
            val mark = SpanStyle(colors.ac, fontFamily = Mono)
            if (text.isNotEmpty()) Text(AnnotatedString(text, secretsIn(text).map { AnnotatedString.Range(mark, it.first, it.last + 1) }), style = MaterialTheme.typography.bodyLarge)
            under()
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun FeedItem(state: State, row: Row, copy: Copy, entry: Entry) {
    val item = entry.item
    if (item.kind == "user" && item.text == "/compact") return Muted(stringResource(R.string.compacting))
    if (item.kind == "user" && item.text == "Keep working on the goal") return Muted(stringResource(R.string.goal_goes_on))
    val auto = if (item.kind == "user") written(item.text) else null
    if (auto != null) return Written(LocalContext.current.said(auto.first), item.text.takeIf { auto.second })
    when (item.kind) {
        "user" -> {
            var menu by remember { mutableStateOf(false) }
            val context = LocalContext.current
            val known = copy.head?.meta?.snapshots?.containsKey(item.id) == true
            fun rewrite(files: Boolean) {
                menu = false
                state.insert = Insert(row.id, item.text, item.images, carried(item.context).first, Rewrite(item.id, files))
            }
            var whole by rememberSaveable(item.id) { mutableStateOf(false) }
            val short = remember(item.text) { folded(item.text) }
            Box {
                Bubble(mentioned(if (whole) item.text else short, state.link.rows), Modifier.combinedClickable(onLongClick = { menu = true }) { menu = true }) {
                    if (short != item.text) TextButton({ whole = !whole }) { Text(stringResource(if (whole) R.string.show_less else R.string.show_full)) }
                    for (path in item.images + carried(item.context).first) Row(verticalAlignment = Alignment.CenterVertically) {
                        Mark(Glyph.Clip, 14.dp, colors.mu)
                        Text(plain(fileName(path)), Modifier.padding(start = 4.dp), colors.mu, style = MaterialTheme.typography.bodySmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                }
                DropdownMenu(menu, { menu = false }) {
                    Choice(stringResource(R.string.rewind_keep), stringResource(R.string.rewind_about)) { rewrite(false) }
                    if (known) Choice(stringResource(R.string.rewind_files), stringResource(R.string.rewind_about)) { rewrite(true) }
                    Choice(stringResource(R.string.copy)) { menu = false; context.copy(item.text) }
                }
            }
        }
        "tool" -> {
            val answer = reply(item)
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                if (planned(item)) PlanCard(state, item)
                else if (answer != null) Deed(item, false)
                else shownPage(item)?.let { Shown(it) }
                answer?.let { Bubble(it) }
            }
        }
        "assistant" -> {
            val found = remember(item.text) { reviewed(item.text) }
            if (found != null) Review(state, row, found) else if (item.text.isNotEmpty()) Markdown(item.text, state::show)
        }
        "notice" -> if (item.id.startsWith("handoff-") && " handed over to " in item.text) {
            val (from, to) = item.text.split(" handed over to ", limit = 2)
            Row(verticalAlignment = Alignment.CenterVertically) {
                Rule(Modifier.weight(1f))
                Muted(stringResource(R.string.handoff, from, to), Modifier.padding(horizontal = 8.dp))
                Rule(Modifier.weight(1f))
            }
        } else if (item.text.startsWith(RECAP)) {
            Written(stringResource(R.string.got_recap), item.text.removePrefix(RECAP).trim())
        } else {
            val spent = LIMIT.matchEntire(item.text)?.groupValues?.get(1)?.toDoubleOrNull()
            val context = LocalContext.current
            Text(spent?.let { stringResource(R.string.spent_limit, money(it, context.language)) } ?: context.said(item.text), color = when (item.level) { "error" -> colors.er; "warning" -> colors.wa; else -> colors.mu }, style = MaterialTheme.typography.bodySmall)
        }
        else -> Unit
    }
}

/** An approved or refused plan stays; while it is asked about, the request shows it. */
@Composable
private fun PlanCard(state: State, item: Item) {
    val text = ((item.input as? JsonObject)?.get("plan") as? JsonPrimitive)?.content ?: return
    if (item.status == "running") return
    var open by rememberSaveable(item.id) { mutableStateOf(false) }
    Card {
        Row(Modifier.fillMaxWidth().clickable { open = !open }.heightIn(min = 48.dp).padding(horizontal = 12.dp), verticalAlignment = Alignment.CenterVertically) {
            Mark(if (open) Glyph.Chevron else Glyph.Right, 14.dp, colors.mu)
            Text(stringResource(R.string.plan), Modifier.weight(1f).padding(start = 8.dp), style = MaterialTheme.typography.labelLarge)
            when {
                stopped(item) -> Muted(stringResource(R.string.plan_stopped))
                item.status == "declined" -> Text(stringResource(R.string.plan_declined), color = colors.wa, style = MaterialTheme.typography.bodySmall)
                else -> Status(item.status)
            }
        }
        if (open) Box(Modifier.padding(12.dp)) { Markdown(text, state::show) }
    }
}

private const val RECAP = "What the main session is about:"
private val LIMIT = Regex("""Stopped, because this session has reached its limit of \$([\d.]+)""")

/** A line that Pairbench wrote, with the whole text under it if there is more. */
@Composable
private fun Written(line: String, more: String?) {
    var open by rememberSaveable { mutableStateOf(false) }
    Column {
        if (more == null) Muted(line)
        else Row(Modifier.fillMaxWidth().clickable { open = !open }.heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically) {
            Mark(if (open) Glyph.Chevron else Glyph.Right, 14.dp, colors.mu)
            Muted(line, Modifier.padding(start = 8.dp))
        }
        if (open && more != null) Muted(plain(more), Modifier.padding(start = 22.dp))
    }
}

@Composable
private fun Review(state: State, row: Row, found: Reviewed) {
    val ask = stringResource(R.string.fix_review)
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (found.before.isNotBlank()) Markdown(found.before, state::show)
        for (one in found.list) Card {
            Column(Modifier.padding(12.dp, 4.dp, 12.dp, 10.dp)) {
                val at = Regex("""^(.*?)(?::(\d+)(?:-\d+)?)?$""").find(one.place)
                Row(
                    Modifier.fillMaxWidth().clickable { at?.let { state.show(it.groupValues[1], it.groupValues[2].toIntOrNull()) } }.heightIn(min = 48.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(plain(one.place), Modifier.weight(1f), colors.ac, style = MaterialTheme.typography.labelLarge)
                    val (word, color) = when (one.level) {
                        "high" -> stringResource(R.string.level_high) to colors.er
                        "medium" -> stringResource(R.string.level_medium) to colors.wa
                        "low" -> stringResource(R.string.level_low) to colors.mu
                        else -> plain(one.level) to colors.mu
                    }
                    Text(word, Modifier.padding(start = 8.dp), color, style = MaterialTheme.typography.bodySmall)
                }
                Text(plain(one.title), style = MaterialTheme.typography.bodyMedium)
                if (one.fix.isNotEmpty()) Muted(plain(one.fix), style = MaterialTheme.typography.bodyMedium)
            }
        }
        if (found.complete && found.list.isNotEmpty()) Secondary(stringResource(R.string.fix)) {
            val lines = found.list.map { "- ${it.place}: ${it.title}" + if (it.fix.isEmpty()) "" else "\n  ${it.fix}" }
            state.tell(row.id, plain((listOf(ask) + lines).joinToString("\n")))
        }
        if (found.after.isNotBlank()) Markdown(found.after, state::show)
    }
}

@Composable
private fun ArtifactCard(state: State, row: Row, name: String) {
    val list = state.artifacts(row.id)
    val found = list?.find { it.name == name }
    Card {
        if (found != null) ArtifactLine(state, row, found, bytes(found.size))
        else Row(Modifier.heightIn(min = 56.dp).padding(horizontal = 12.dp), verticalAlignment = Alignment.CenterVertically) {
            Mark(Glyph.File, 18.dp, colors.mu)
            Muted(name, Modifier.weight(1f).padding(horizontal = 12.dp), lines = 1)
            if (list != null) Muted(stringResource(R.string.artifact_missing))
        }
    }
}

@Composable
private fun Subagent(state: State, row: Row, copy: Copy, entry: Entry, under: Map<String, List<Entry>>, found: Set<String>) {
    var open by rememberSaveable { mutableStateOf(false) }
    val steps = under[entry.id].orEmpty()
    LaunchedEffect(found) { if (entry.id in found) open = true }
    val item = entry.item
    Card {
        Column(Modifier.fillMaxWidth().clickable { open = !open }.heightIn(min = 48.dp).padding(horizontal = 12.dp, vertical = 6.dp), Arrangement.Center) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Mark(if (open) Glyph.Chevron else Glyph.Right, 14.dp, colors.mu)
                Muted(stringResource(R.string.subagent))
                Text(item.title, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (item.status == "done") Muted(stringResource(R.string.tool_done)) else Status(if (stopped(item)) "stopped" else item.status)
            }
            steps.lastOrNull()?.let { last ->
                val step = last.item
                val said = when (step.kind) {
                    "tool" -> "${step.name}: ${step.title}"
                    "thought" -> stringResource(R.string.thinking)
                    else -> step.text.trim().substringBefore('\n')
                }
                Muted("${pluralStringResource(R.plurals.steps, steps.size, steps.size)} · $said", lines = 1)
            }
        }
        if (open) {
            Rule()
            Column(Modifier.padding(8.dp), Arrangement.spacedBy(6.dp)) {
                for (child in steps) key(child.id) {
                    when {
                        card(child, under) -> Subagent(state, row, copy, child, under, found)
                        child.kind == "thought" || child.kind == "tool" && !child.page -> Deed(child.item, child.id in found)
                        else -> FeedItem(state, row, copy, child)
                    }
                }
                item.output?.takeIf { it.isNotEmpty() }?.let { Markdown(it, state::show) }
                if (steps.isEmpty() && item.output.isNullOrEmpty()) Muted(stringResource(R.string.nothing_yet))
            }
        }
    }
}

@Composable
private fun Status(status: String) {
    val (word, color) = when (status) {
        "running" -> R.string.tool_running to colors.mu
        "failed" -> R.string.tool_failed to colors.er
        "declined" -> R.string.tool_declined to colors.wa
        "stopped" -> R.string.tool_stopped to colors.wa
        else -> return
    }
    Text(stringResource(word), color = color, style = MaterialTheme.typography.bodySmall)
}

@Composable
private fun Deeds(state: State, entries: List<Entry>, wanted: String?) {
    var open by rememberSaveable { mutableStateOf(false) }
    LaunchedEffect(wanted) { if (entries.any { it.id == wanted }) open = true }
    val tools = entries.filter { it.kind == "tool" }.map { it.item }
    val running = tools.lastOrNull { it.status == "running" }
    val failed = tools.count { it.status == "failed" && !stopped(it) }
    Column {
        Row(
            Modifier.clip(RoundedCornerShape(8.dp)).clickable { open = !open }.heightIn(min = 48.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            if (running != null) {
                Dot(colors.ac)
                Muted(called(running), Modifier.weight(1f, false), lines = 1)
            } else {
                val done = tools.filter { it.status != "declined" && it.status != "failed" && !stopped(it) }
                val files = done.filter { it.tool == "edit" && !planFile(it.title) }.map { it.title }.toSet().size
                val commands = done.count { it.tool == "execute" }
                val rest = done.count { it.tool != "edit" && it.tool != "execute" }
                val declined = tools.filter { it.status == "declined" }
                val halted = tools.filter { stopped(it) }
                val summary = listOfNotNull(
                    if (files > 0) pluralStringResource(R.plurals.changed_files, files, files) else null,
                    if (commands > 0) pluralStringResource(R.plurals.commands, commands, commands) else null,
                    if (rest > 0) pluralStringResource(R.plurals.actions, rest, rest) else null,
                    if (declined.isNotEmpty()) pluralStringResource(if (declined.all { it.tool == "execute" }) R.plurals.declined_commands else R.plurals.declined_actions, declined.size, declined.size) else null,
                    if (halted.isNotEmpty()) pluralStringResource(if (halted.all { it.tool == "execute" }) R.plurals.stopped_commands else R.plurals.stopped_actions, halted.size, halted.size) else null,
                ).joinToString(", ").ifEmpty { if (failed > 0) "" else stringResource(R.string.thoughts) }
                Muted(summary.replaceFirstChar(Char::uppercase), Modifier.weight(1f, false))
                if (failed > 0) Text(stringResource(R.string.failed_count, failed), color = colors.er, style = MaterialTheme.typography.bodySmall)
            }
            Mark(if (open) Glyph.Chevron else Glyph.Right, 14.dp, colors.mu)
        }
        if (open) Column(Modifier.padding(top = 4.dp), Arrangement.spacedBy(6.dp)) {
            for (entry in entries) key(entry.id) { Deed(entry.item, entry.id == wanted) }
        }
    }
}

@Composable
private fun Deed(item: Item, wanted: Boolean) {
    var open by rememberSaveable { mutableStateOf(wanted) }
    val thought = item.kind == "thought"
    if (thought && item.text.isEmpty()) return
    Card {
        val asked = item.name == "AskUserQuestion"
        Row(Modifier.fillMaxWidth().clickable { open = !open }.heightIn(min = 48.dp).padding(horizontal = 12.dp), verticalAlignment = Alignment.CenterVertically) {
            Muted(if (thought) stringResource(R.string.thinking) else if (asked) stringResource(R.string.question) else item.name)
            Spacer(Modifier.width(8.dp))
            Text(if (thought) "" else if (asked) question(item).orEmpty() else item.title, Modifier.weight(1f), fontFamily = if (asked) null else Mono, fontSize = 12.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Status(if (stopped(item)) "stopped" else item.status)
        }
        if (open) {
            if (thought) Muted(item.text, Modifier.padding(12.dp, 0.dp, 12.dp, 10.dp), MaterialTheme.typography.bodyMedium)
            item.diff?.takeIf { it.isNotEmpty() }?.let { Code(it, diff = true) }
            item.output?.takeIf { it.isNotEmpty() && !((stopped(item) || item.status != "done") && refusal(it)) }?.let { Code(it.takeLast(20_000)) }
        }
    }
}

@Composable
private fun called(tool: Item) = if (tool.name != "AskUserQuestion") "${tool.name}: ${tool.title}"
else listOfNotNull(stringResource(R.string.question), question(tool)).joinToString(": ")

/** Monospace text that scrolls sideways; a diff is coloured by line. */
@Composable
fun Code(text: String, modifier: Modifier = Modifier, diff: Boolean = false) {
    val colors = colors
    val shown = remember(text, diff, colors) {
        val lines = text.trimEnd('\n').split('\n')
        buildAnnotatedString {
            for ((i, line) in lines.take(400).withIndex()) {
                if (i > 0) append('\n')
                val color = when {
                    diff && line.startsWith("+") -> colors.addi
                    diff && line.startsWith("-") -> colors.deli
                    diff && line.startsWith("@@") -> colors.mu
                    else -> colors.ink
                }
                withStyle(SpanStyle(color = color)) { append(line) }
            }
            if (lines.size > 400) append("\n…")
        }
    }
    SelectionContainer {
        Box(modifier.fillMaxWidth().background(colors.bg).horizontalScroll(rememberScrollState()).padding(12.dp)) {
            Text(shown, fontFamily = Mono, fontSize = 12.sp, lineHeight = 18.sp, softWrap = false)
        }
    }
}

@Composable
fun RequestCard(state: State, session: String, request: Request) {
    val kind = request.kind
    fun answer(answer: kotlinx.serialization.json.JsonObject, forSession: Boolean = false) =
        state.link.to(session, Do.answer(request.id, answer, forSession))
    val secret = remember(kind) { secretAsk(kind) }
    // Until the host says otherwise, one answer is on its way and a second would contradict it.
    val answered = state.link.commands.any { !it.done && it.answers(session, request.id) }
    Card(border = colors.wa, fill = colors.was) {
        Column(Modifier.padding(12.dp), Arrangement.spacedBy(10.dp)) {
            val context = LocalContext.current
            Text(plain(context.said(request.title)), style = MaterialTheme.typography.titleMedium)
            if (request.reason.isNotEmpty()) Text(plain(context.said(request.reason)), style = MaterialTheme.typography.bodyMedium)
            if (answered) {
                Muted(stringResource(R.string.sending))
            } else if (secret != null) {
                if (secret.fresh) NewSecret(state, session, request.id, secret)
                else {
                    Text(stringResource(R.string.secret_give_about), style = MaterialTheme.typography.bodyMedium)
                    Primary(stringResource(R.string.give_secret), Modifier.fillMaxWidth()) { answer(Answer.allow()) }
                    Secondary(stringResource(R.string.deny), Modifier.fillMaxWidth()) { answer(Answer.deny()) }
                }
            } else if (kind.kind == "questions") {
                val secretly = kind.questions.any { it.secret }
                Questions(kind.questions, { state.link.to(session, Do.answer(request.id, Answer.questions(it)), secret = secretly) }) { answer(Answer.deny()) }
            } else {
                if (kind.shown.isNotEmpty()) {
                    Box(Modifier.heightIn(max = 240.dp).clip(RoundedCornerShape(8.dp)).background(colors.sf)) {
                        Column(Modifier.verticalScroll(rememberScrollState())) {
                            if (kind.kind == "plan") Box(Modifier.padding(12.dp)) { Markdown(kind.text, state::show) }
                            else Text(
                                plain(kind.shown.take(20_000)), Modifier.fillMaxWidth().padding(12.dp),
                                fontFamily = Mono, fontSize = 13.sp, lineHeight = 19.sp,
                            )
                        }
                    }
                }
                var instead by rememberSaveable(request.id) { mutableStateOf("") }
                val words = instead.trim()
                if (kind.kind == "plan") Muted(stringResource(R.string.then_edits))
                if (request.options.isEmpty()) Field(instead, { instead = it }, stringResource(R.string.instead))
                if (request.options.isNotEmpty()) {
                    for (option in request.options) {
                        if (option.allows) Primary(plain(context.said(option.label)), Modifier.fillMaxWidth()) { answer(Answer.option(option.id)) }
                        else Secondary(plain(context.said(option.label)), Modifier.fillMaxWidth()) { answer(Answer.option(option.id)) }
                    }
                } else if (words.isNotEmpty()) {
                    Primary(stringResource(R.string.deny_reply), Modifier.fillMaxWidth()) { answer(Answer.deny(words)) }
                    Secondary(stringResource(if (kind.kind == "plan") R.string.implement else R.string.allow), Modifier.fillMaxWidth()) { answer(Answer.allow()) }
                } else {
                    Primary(stringResource(if (kind.kind == "plan") R.string.implement else R.string.allow), Modifier.fillMaxWidth()) { answer(Answer.allow()) }
                    if (kind.kind != "plan") Secondary(stringResource(if (kind.kind == "command" || kind.kind == "outside") R.string.allow_session else R.string.allow_session_other), Modifier.fillMaxWidth()) { answer(Answer.allow(), true) }
                    Secondary(stringResource(R.string.deny), Modifier.fillMaxWidth()) { answer(Answer.deny()) }
                }
            }
        }
    }
}

@Composable
private fun NewSecret(state: State, session: String, request: String, secret: SecretAsk) {
    var value by remember(request) { mutableStateOf("") }
    var busy by remember(request) { mutableStateOf(false) }
    var error by remember(request) { mutableStateOf("") }
    val taken = stringResource(R.string.secret_taken, secret.name)
    val keys = LocalContext.current.keys()
    val about = keys.about(secret.site)
    var shown by remember(request) { mutableStateOf(false) }
    val found = remember(value) { keys.take(value.trim()).second.firstOrNull() }
    LaunchedEffect(state.given) {
        val (to, given) = state.given ?: return@LaunchedEffect
        if (to != request) return@LaunchedEffect
        value = given
        state.given = null
    }
    Text(
        if (secret.site.isEmpty()) stringResource(R.string.secret_new_given) else stringResource(R.string.secret_new_site, secret.site),
        style = MaterialTheme.typography.bodyMedium,
    )
    Field(value, { value = it }, stringResource(R.string.value), mono = true, secret = !shown, keyboard = KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrectEnabled = false))
    if (found != null && found.site.isNotEmpty() && secret.site.isNotEmpty() && found.site != secret.site) Text(stringResource(R.string.key_elsewhere, found.site, secret.site), color = colors.wa, style = MaterialTheme.typography.bodySmall)
    Row {
        TextButton({ shown = !shown }) { Text(stringResource(if (shown) R.string.hide_value else R.string.show_value)) }
        val uri = androidx.compose.ui.platform.LocalUriHandler.current
        about?.page?.ifEmpty { null }?.let { page -> TextButton({ runCatching { uri.openUri(page) } }) { Text(stringResource(R.string.key_page, page.removePrefix("https://"))) } }
    }
    if (error.isNotEmpty()) Problem(error)
    Primary(stringResource(R.string.save), Modifier.fillMaxWidth(), !busy && value.isNotEmpty()) {
        val project = state.link.rows[session]?.project ?: return@Primary
        busy = true
        error = ""
        state.run {
            attempt {
                // Saving replaces the whole secret, so one that another project has must not be lost.
                val old = state.api.host<Vault>("vault").secrets[secret.name]
                if (old != null && old.projects.isNotEmpty() && project !in old.projects) error(taken)
                val saved = mapOf(
                    "value" to (found?.value ?: value), "sites" to listOfNotNull(secret.site.ifEmpty { null }), "header" to about?.header.orEmpty(),
                    "give" to secret.site.isEmpty(), "projects" to (old?.projects ?: listOf(project)),
                )
                state.api.host<JsonElement>("set_secret", listOf(secret.name, saved))
                value = ""
                state.link.to(session, Do.answer(request, Answer.allow()))
            }.onFailure {
                error = it.message.orEmpty()
                busy = false
            }
        }
    }
    Secondary(stringResource(R.string.deny), Modifier.fillMaxWidth(), !busy) { state.link.to(session, Do.answer(request, Answer.deny())) }
}

@Composable
private fun Failed(state: State, row: Row, copy: Copy, why: String, sending: Boolean, follow: () -> Unit) {
    val plan = state.planned[row.id]
    val now = now()
    val due = plan?.what?.takeIf { it.first > now }
    val reset = reset(copy.head?.limits.orEmpty(), now)
    LaunchedEffect(row.id, state.link.status) { state.later(row, null) }
    Card(border = colors.wa, fill = colors.was) {
        Column(Modifier.padding(12.dp), Arrangement.spacedBy(10.dp)) {
            Text(stringResource(R.string.turn_failed), style = MaterialTheme.typography.titleMedium)
            Text(LocalContext.current.said(why), style = MaterialTheme.typography.bodyMedium)
            if (due != null) Muted(stringResource(R.string.goes_on_at, moment(due.first, now)), style = MaterialTheme.typography.bodyMedium)
            plan?.problem?.let { Problem(it) }
            if (due != null) Secondary(stringResource(R.string.cancel), Modifier.fillMaxWidth()) { state.run { state.later(row, 0L to "") } }
            else if (reset != null) Primary(stringResource(R.string.go_on_at, moment(reset, now)), Modifier.fillMaxWidth()) { state.run { state.later(row, reset to "Continue.") } }
            val again = {
                copy.entries.lastOrNull { it.kind == "user" && it.parent == null }?.item?.let {
                    state.link.to(row.id, Do.submit(Out.prompt(it.text, it.images, it.context.orEmpty(), it.goal), false))
                    follow()
                }
                Unit
            }
            if (reset != null || due != null) Secondary(stringResource(R.string.retry), Modifier.fillMaxWidth(), !sending, onClick = again)
            else Primary(stringResource(R.string.retry), Modifier.fillMaxWidth(), !sending, again)
        }
    }
}

@Composable
private fun Questions(questions: List<Question>, send: (List<List<String>>) -> Unit, skip: () -> Unit) {
    val chosen = remember(questions) { mutableStateMapOf<Int, List<String>>() }
    val own = remember(questions) { mutableStateMapOf<Int, String>() }
    for ((n, question) in questions.withIndex()) {
        Text(plain(question.text), style = MaterialTheme.typography.titleSmall)
        for (option in question.options) {
            val label = option.getOrElse(0) { "" }
            val on = label in chosen[n].orEmpty()
            Row(
                Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).background(if (on) colors.acs else colors.sf)
                    .border(if (on) 2.dp else 1.dp, if (on) colors.ac else colors.ln, RoundedCornerShape(10.dp))
                    .selectable(on, role = if (question.multiple) Role.Checkbox else Role.RadioButton) {
                        val old = chosen[n].orEmpty()
                        chosen[n] = if (!question.multiple) listOf(label) else if (on) old - label else old + label
                        if (!question.multiple) own.remove(n)
                    }
                    .heightIn(min = 48.dp).padding(horizontal = 12.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(Modifier.weight(1f)) {
                    Text(plain(label), style = MaterialTheme.typography.labelLarge)
                    option.getOrNull(1)?.takeIf { it.isNotEmpty() }?.let { Muted(it) }
                }
                if (on) Mark(Glyph.Check, 18.dp, colors.ac)
            }
        }
        Field(
            own[n].orEmpty(), { own[n] = it; if (!question.multiple) chosen.remove(n) }, stringResource(R.string.own_answer), secret = question.secret,
            keyboard = if (question.secret) KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrectEnabled = false) else KeyboardOptions.Default,
        )
    }
    val given = answers(questions.size, chosen, own, questions.indices.filter { questions[it].multiple }.toSet())
    Primary(stringResource(R.string.answer), Modifier.fillMaxWidth(), given.any { it.isNotEmpty() }) { send(given) }
    Secondary(stringResource(R.string.skip), Modifier.fillMaxWidth(), onClick = skip)
}

fun answers(count: Int, chosen: Map<Int, List<String>>, own: Map<Int, String>, multiple: Set<Int> = emptySet()) =
    List(count) { n ->
        val typed = own[n]?.takeIf { it.isNotBlank() }?.let(::listOf)
        if (n in multiple) chosen[n].orEmpty() + typed.orEmpty() else typed ?: chosen[n].orEmpty()
    }

private fun Command.answers(session: String, request: String): Boolean {
    val to = ((what as? JsonObject)?.get("ask") as? JsonObject)?.get("to") as? JsonArray ?: return false
    val answer = (to.getOrNull(1) as? JsonObject)?.get("answer") as? JsonObject ?: return false
    return (to[0] as? JsonPrimitive)?.content == session && (answer["request"] as? JsonPrimitive)?.content == request
}

@Composable
fun Markdown(text: String, open: (String, Int?) -> Unit, modifier: Modifier = Modifier) {
    val growing = remember { Growing() }
    val blocks = remember(text) { growing.read(text) }
    val colors = colors
    val uri = LocalUriHandler.current

    fun styled(spans: List<Span>) = buildAnnotatedString {
        for (span in spans) {
            val style = SpanStyle(
                fontWeight = if (span.bold) FontWeight.SemiBold else null,
                fontStyle = if (span.italic) FontStyle.Italic else null,
                fontFamily = if (span.code) Mono else null,
                background = if (span.code) colors.bg else androidx.compose.ui.graphics.Color.Unspecified,
                textDecoration = if (span.strike) TextDecoration.LineThrough else null,
            )
            val url = span.url
            if (url == null) withStyle(style) { append(span.text) }
            else withLink(
                LinkAnnotation.Clickable(url, TextLinkStyles(style.copy(color = colors.ac))) {
                    if (Regex("^(https?|mailto):", RegexOption.IGNORE_CASE).containsMatchIn(url)) runCatching { uri.openUri(url) }
                    else if (!url.startsWith("#") && !Regex("^[a-z][a-z0-9+.-]*:", RegexOption.IGNORE_CASE).containsMatchIn(url)) {
                        val found = Regex("""^(.*?)(?:(?:#L|:)(\d+))?$""").find(url)!!.groupValues
                        open(found[1], found[2].toIntOrNull())
                    }
                },
            ) { append(span.text) }
        }
    }

    SelectionContainer {
        Column(modifier, Arrangement.spacedBy(8.dp)) {
            for (block in blocks) when (block) {
                is Block.Paragraph -> Text(styled(block.spans), style = MaterialTheme.typography.bodyLarge)
                is Block.Heading -> Text(styled(block.spans), style = if (block.level <= 2) MaterialTheme.typography.titleMedium else MaterialTheme.typography.titleSmall)
                is Block.Code -> Column(Modifier.clip(RoundedCornerShape(8.dp)).background(colors.bg)) {
                    val context = LocalContext.current
                    val button = @Composable { Tap(Glyph.Copy, stringResource(R.string.copy)) { context.copy(block.text) } }
                    if (block.language.isEmpty()) Row {
                        Box(Modifier.weight(1f)) { Code(block.text) }
                        button()
                    } else {
                        Row(Modifier.fillMaxWidth().padding(start = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                            Muted(block.language, Modifier.weight(1f), lines = 1)
                            button()
                        }
                        Code(block.text)
                    }
                }
                is Block.Entry -> Row(Modifier.padding(start = (block.depth * 16).dp)) {
                    Text(block.marker, Modifier.widthIn(min = 20.dp).padding(end = 4.dp), colors.mu, style = MaterialTheme.typography.bodyLarge)
                    Text(styled(block.spans), style = MaterialTheme.typography.bodyLarge)
                }
                is Block.Quote -> Row(Modifier.height(IntrinsicSize.Min)) {
                    Box(Modifier.width(2.dp).fillMaxHeight().background(colors.ln))
                    Text(styled(block.spans), Modifier.padding(start = 10.dp), colors.mu, style = MaterialTheme.typography.bodyLarge)
                }
                is Block.Table -> Table(block.rows.map { row -> row.map(::styled) })
                Block.Rule -> Rule()
            }
        }
    }
}

@Composable
private fun Table(rows: List<List<AnnotatedString>>) {
    val columns = rows.maxOf { it.size }
    Row(Modifier.horizontalScroll(rememberScrollState()).border(1.dp, colors.ln)) {
        for (column in 0 until columns) Column(Modifier.width(IntrinsicSize.Max).widthIn(max = 240.dp)) {
            for ((i, row) in rows.withIndex()) {
                if (i > 0) Rule()
                // One line per cell keeps the columns in step.
                Text(
                    row.getOrElse(column) { AnnotatedString("") }, Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
                    style = MaterialTheme.typography.bodyMedium, fontWeight = if (i == 0) FontWeight.SemiBold else null,
                    maxLines = 1, overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}
