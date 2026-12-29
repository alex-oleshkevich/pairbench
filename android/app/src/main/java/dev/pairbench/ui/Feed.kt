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

fun parts(entries: List<Entry>, under: Map<String, List<Entry>> = under(entries), cards: Map<String, String> = emptyMap()): List<Part> {
    val parts = mutableListOf<Part>()
    var deeds = mutableListOf<Entry>()
    for ((index, entry) in entries.withIndex()) {
        if (entry.parent in under) continue
        if (entry.kind == "thought" || entry.kind == "tool" && !entry.page && entry.id !in cards && !card(entry, under)) {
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
                            else -> head?.statusLine.orEmpty().ifEmpty { stringResource(R.string.state_running) }
                        },
                    )
                }
            }
            items(head?.requests.orEmpty().asReversed(), { "r-${it.id}" }) { RequestCard(state, row.id, it) }
            items(sending.asReversed(), { "c-${it.id}" }) {
                Bubble(it.message.orEmpty()) { Muted(stringResource(if (it.accepted) R.string.delivered else R.string.sending)) }
            }
            items(shown, { it.key }, { if (it.deeds) "deeds" else it.entries[0].kind }) { part ->
                Box(Modifier.background(if (part.entries.any { it.id in found }) colors.acs else Color.Transparent)) {
                    val first = part.entries[0]
                    when {
                        part.deeds -> Deeds(state, part.entries, part.entries.find { it.id in found }?.id)
                        first.id in named -> ArtifactCard(state, row, named.getValue(first.id))
                        card(first, under) -> Subagent(state, row, copy, first, under, found)
                        else -> FeedItem(state, row, copy, first)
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
private fun Bubble(text: String, modifier: Modifier = Modifier, under: @Composable () -> Unit = {}) {
    Row(Modifier.fillMaxWidth(), Arrangement.End) {
        Column(Modifier.widthIn(max = 520.dp).padding(start = 40.dp).clip(RoundedCornerShape(12.dp)).background(colors.bg).then(modifier).padding(horizontal = 14.dp, vertical = 10.dp)) {
            Text(text, style = MaterialTheme.typography.bodyLarge)
            under()
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun FeedItem(state: State, row: Row, copy: Copy, entry: Entry) {
    val item = entry.item
    when (item.kind) {
        "user" -> {
            var menu by remember { mutableStateOf(false) }
            val context = LocalContext.current
            val known = copy.head?.meta?.snapshots?.containsKey(item.id) == true
            fun rewrite(files: Boolean) {
                menu = false
                state.link.rewind(row.id, item.id, files)
                state.insert = Insert(row.id, item.text, item.images, carried(item.context).first)
            }
            var whole by rememberSaveable(item.id) { mutableStateOf(false) }
            val short = remember(item.text) { folded(item.text) }
            Box {
                Bubble(if (whole) item.text else short, Modifier.combinedClickable(onLongClick = { menu = true }) { menu = true }) {
                    if (short != item.text) TextButton({ whole = !whole }) { Text(stringResource(if (whole) R.string.show_less else R.string.show_full)) }
                    if (item.images.isNotEmpty()) Muted(pluralStringResource(R.plurals.images, item.images.size, item.images.size))
                }
                DropdownMenu(menu, { menu = false }) {
                    Choice(stringResource(R.string.rewind_keep), stringResource(R.string.rewind_about)) { rewrite(false) }
                    if (known) Choice(stringResource(R.string.rewind_files), stringResource(R.string.rewind_about)) { rewrite(true) }
                    Choice(stringResource(R.string.copy)) { menu = false; context.copy(item.text) }
                }
            }
        }
        "tool" -> shownPage(item)?.let { Shown(it) }
        "assistant" -> if (item.text.isNotEmpty()) Markdown(item.text, state::show)
        "notice" -> if (item.id.startsWith("handoff-") && " handed over to " in item.text) {
            val (from, to) = item.text.split(" handed over to ", limit = 2)
            Row(verticalAlignment = Alignment.CenterVertically) {
                Rule(Modifier.weight(1f))
                Muted(stringResource(R.string.handoff, from, to), Modifier.padding(horizontal = 8.dp))
                Rule(Modifier.weight(1f))
            }
        } else {
            Text(LocalContext.current.said(item.text), color = when (item.level) { "error" -> colors.er; "warning" -> colors.wa; else -> colors.mu }, style = MaterialTheme.typography.bodySmall)
        }
        else -> Unit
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
                if (item.status == "done") Muted(stringResource(R.string.tool_done)) else Status(item.status)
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
    val failed = tools.count { it.status == "failed" }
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
                val files = tools.filter { it.tool == "edit" }.map { it.title }.toSet().size
                val commands = tools.count { it.tool == "execute" }
                val rest = tools.count { it.tool != "edit" && it.tool != "execute" }
                val summary = listOfNotNull(
                    if (files > 0) pluralStringResource(R.plurals.changed_files, files, files) else null,
                    if (commands > 0) pluralStringResource(R.plurals.commands, commands, commands) else null,
                    if (rest > 0) pluralStringResource(R.plurals.actions, rest, rest) else null,
                ).joinToString(", ").ifEmpty { stringResource(R.string.thoughts) }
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
            Status(item.status)
        }
        if (open) {
            if (thought) Muted(item.text, Modifier.padding(12.dp, 0.dp, 12.dp, 10.dp), MaterialTheme.typography.bodyMedium)
            item.diff?.takeIf { it.isNotEmpty() }?.let { Code(it, diff = true) }
            item.output?.takeIf { it.isNotEmpty() }?.let { Code(it.takeLast(20_000)) }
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
                Questions(kind.questions, { answer(Answer.questions(it)) }) { answer(Answer.deny()) }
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
                if (request.options.isNotEmpty()) {
                    for (option in request.options) {
                        if (option.allows) Primary(plain(option.label), Modifier.fillMaxWidth()) { answer(Answer.option(option.id)) }
                        else Secondary(plain(option.label), Modifier.fillMaxWidth()) { answer(Answer.option(option.id)) }
                    }
                } else {
                    Primary(stringResource(R.string.allow), Modifier.fillMaxWidth()) { answer(Answer.allow()) }
                    if (kind.kind != "plan") Secondary(stringResource(R.string.allow_session), Modifier.fillMaxWidth()) { answer(Answer.allow(), true) }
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
    Text(
        if (secret.site.isEmpty()) stringResource(R.string.secret_new_given) else stringResource(R.string.secret_new_site, secret.site),
        style = MaterialTheme.typography.bodyMedium,
    )
    Field(value, { value = it }, stringResource(R.string.value), mono = true, secret = true, keyboard = KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrectEnabled = false))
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
                    "value" to value, "sites" to listOfNotNull(secret.site.ifEmpty { null }), "header" to "",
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
    LaunchedEffect(row.id) { state.later(row, null) }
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
        Field(own[n].orEmpty(), { own[n] = it; if (!question.multiple) chosen.remove(n) }, stringResource(R.string.own_answer))
    }
    Primary(stringResource(R.string.answer), Modifier.fillMaxWidth()) { send(answers(questions.size, chosen, own, questions.indices.filter { questions[it].multiple }.toSet())) }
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
                    Row(Modifier.fillMaxWidth().padding(start = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                        Muted(block.language, Modifier.weight(1f), lines = 1)
                        Tap(Glyph.Copy, stringResource(R.string.copy)) { context.copy(block.text) }
                    }
                    Code(block.text)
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
