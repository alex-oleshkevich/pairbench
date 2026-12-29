package dev.pairbench.ui

import dev.pairbench.R
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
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

data class Part(val key: String, val entries: List<Entry>, val deeds: Boolean)

fun parts(entries: List<Entry>): List<Part> {
    val parts = mutableListOf<Part>()
    var deeds = mutableListOf<Entry>()
    for ((index, entry) in entries.withIndex()) {
        if (entry.kind == "tool" || entry.kind == "thought") {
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
fun Feed(state: State, row: Row, modifier: Modifier = Modifier) {
    val link = state.link
    val copy = link.copy
    val head = copy.head
    val blocks by remember(copy) { derivedStateOf { parts(copy.entries).asReversed() } }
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
    val size = blocks.size + sending.size + (head?.requests?.size ?: 0)
    LaunchedEffect(size, head?.meta?.inTurn) {
        if (follow) list.requestScrollToItem(0)
    }

    Box(modifier.fillMaxWidth()) {
        LazyColumn(
            Modifier.fillMaxSize(),
            state = list,
            reverseLayout = true,
            contentPadding = PaddingValues(16.dp, 12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.Top),
        ) {
            if (head?.meta?.inTurn == true && head.requests.isEmpty()) item("status") {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    CircularProgressIndicator(Modifier.size(12.dp), colors.ac, 1.5.dp)
                    Spacer(Modifier.width(8.dp))
                    Muted(if (head.interrupting) stringResource(R.string.stopping) else head.statusLine.ifEmpty { stringResource(R.string.state_running) })
                }
            }
            items(head?.requests.orEmpty().asReversed(), { "r-${it.id}" }) { RequestCard(state, row.id, it) }
            items(sending.asReversed(), { "c-${it.id}" }) {
                Bubble(it.message.orEmpty()) { Muted(stringResource(if (it.accepted) R.string.delivered else R.string.sending)) }
            }
            items(blocks, { it.key }, { if (it.deeds) "deeds" else it.entries[0].kind }) { part ->
                if (part.deeds) Deeds(state, part.entries) else FeedItem(state, row, part.entries[0])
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
private fun FeedItem(state: State, row: Row, entry: Entry) {
    val item = entry.item
    when (item.kind) {
        "user" -> {
            var menu by remember { mutableStateOf(false) }
            val context = LocalContext.current
            val known = state.link.copy.head?.meta?.snapshots?.containsKey(item.id) == true
            fun rewrite(files: Boolean) {
                menu = false
                state.link.rewind(row.id, item.id, files)
                state.insert = Insert(row.id, item.text, item.images)
            }
            Box {
                Bubble(item.text, Modifier.combinedClickable(onLongClick = { menu = true }) { menu = true }) {
                    if (item.images.isNotEmpty()) Muted(pluralStringResource(R.plurals.images, item.images.size, item.images.size))
                }
                DropdownMenu(menu, { menu = false }) {
                    Choice(stringResource(R.string.rewind_keep), stringResource(R.string.rewind_about)) { rewrite(false) }
                    if (known) Choice(stringResource(R.string.rewind_files), stringResource(R.string.rewind_about)) { rewrite(true) }
                    Choice(stringResource(R.string.copy)) { menu = false; context.copy(item.text) }
                }
            }
        }
        "assistant" -> if (item.text.isNotEmpty()) Markdown(item.text, state::show)
        "notice" -> if (item.id.startsWith("handoff-") && " handed over to " in item.text) {
            val (from, to) = item.text.split(" handed over to ", limit = 2)
            Row(verticalAlignment = Alignment.CenterVertically) {
                Rule(Modifier.weight(1f))
                Muted(stringResource(R.string.handoff, from, to), Modifier.padding(horizontal = 8.dp))
                Rule(Modifier.weight(1f))
            }
        } else {
            Text(item.text, color = when (item.level) { "error" -> colors.er; "warning" -> colors.wa; else -> colors.mu }, style = MaterialTheme.typography.bodySmall)
        }
        else -> Unit
    }
}

@Composable
private fun Deeds(state: State, entries: List<Entry>) {
    var open by rememberSaveable { mutableStateOf(false) }
    val tools = entries.filter { it.kind == "tool" }.map { it.item }
    val running = tools.lastOrNull { it.status == "running" }
    val failed = tools.count { it.status == "failed" }
    Column {
        Row(
            Modifier.clip(RoundedCornerShape(8.dp)).clickable { open = !open }.heightIn(min = 40.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            if (running != null) {
                Dot(colors.ac)
                Muted("${running.name}: ${running.title}", Modifier.weight(1f, false), lines = 1)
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
            for (entry in entries) key(entry.id) { Deed(entry.item) }
        }
    }
}

@Composable
private fun Deed(item: Item) {
    var open by rememberSaveable { mutableStateOf(false) }
    val thought = item.kind == "thought"
    if (thought && item.text.isEmpty()) return
    Card {
        Row(Modifier.fillMaxWidth().clickable { open = !open }.heightIn(min = 40.dp).padding(horizontal = 12.dp), verticalAlignment = Alignment.CenterVertically) {
            Muted(if (thought) stringResource(R.string.thinking) else item.name)
            Spacer(Modifier.width(8.dp))
            Text(if (thought) "" else item.title, Modifier.weight(1f), fontFamily = Mono, fontSize = 12.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            val (word, color) = when (item.status) {
                "running" -> R.string.tool_running to colors.mu
                "failed" -> R.string.tool_failed to colors.er
                "declined" -> R.string.tool_declined to colors.wa
                "stopped" -> R.string.tool_stopped to colors.wa
                else -> null to colors.mu
            }
            if (word != null) Text(stringResource(word), color = color, style = MaterialTheme.typography.bodySmall)
        }
        if (open) {
            if (thought) Muted(item.text, Modifier.padding(12.dp, 0.dp, 12.dp, 10.dp), MaterialTheme.typography.bodyMedium)
            item.diff?.takeIf { it.isNotEmpty() }?.let { Code(it, diff = true) }
            item.output?.takeIf { it.isNotEmpty() }?.let { Code(it.takeLast(20_000)) }
        }
    }
}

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
    Card(border = colors.wa, fill = colors.was) {
        Column(Modifier.padding(12.dp), Arrangement.spacedBy(10.dp)) {
            Text(request.title, style = MaterialTheme.typography.titleMedium)
            if (request.reason.isNotEmpty()) Text(request.reason, style = MaterialTheme.typography.bodyMedium)
            if (kind.kind == "questions") {
                Questions(kind.questions, { answer(Answer.questions(it)) }) { answer(Answer.deny()) }
            } else {
                if (kind.shown.isNotEmpty()) {
                    Box(Modifier.heightIn(max = 240.dp).clip(RoundedCornerShape(8.dp)).background(colors.sf)) {
                        Column(Modifier.verticalScroll(rememberScrollState())) {
                            if (kind.kind == "plan") Box(Modifier.padding(12.dp)) { Markdown(kind.text, state::show) }
                            else Text(
                                kind.shown.take(20_000), Modifier.fillMaxWidth().padding(12.dp),
                                fontFamily = Mono, fontSize = 13.sp, lineHeight = 19.sp,
                            )
                        }
                    }
                }
                if (request.options.isNotEmpty()) {
                    for (option in request.options) {
                        if (option.allows) Primary(option.label, Modifier.fillMaxWidth()) { answer(Answer.option(option.id)) }
                        else Secondary(option.label, Modifier.fillMaxWidth()) { answer(Answer.option(option.id)) }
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
private fun Questions(questions: List<Question>, send: (List<List<String>>) -> Unit, skip: () -> Unit) {
    val chosen = remember(questions) { mutableStateMapOf<Int, List<String>>() }
    val own = remember(questions) { mutableStateMapOf<Int, String>() }
    for ((n, question) in questions.withIndex()) {
        Text(question.text, style = MaterialTheme.typography.titleSmall)
        for (option in question.options) {
            val label = option.getOrElse(0) { "" }
            val on = label in chosen[n].orEmpty()
            Column(
                Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).background(if (on) colors.acs else colors.sf)
                    .border(1.dp, if (on) colors.ac else colors.ln, RoundedCornerShape(10.dp))
                    .clickable {
                        val old = chosen[n].orEmpty()
                        chosen[n] = if (!question.multiple) listOf(label) else if (on) old - label else old + label
                        own.remove(n)
                    }
                    .heightIn(min = 48.dp).padding(horizontal = 12.dp, vertical = 8.dp),
                Arrangement.Center,
            ) {
                Text(label, style = MaterialTheme.typography.labelLarge)
                option.getOrNull(1)?.takeIf { it.isNotEmpty() }?.let { Muted(it) }
            }
        }
        Field(own[n].orEmpty(), { own[n] = it; chosen.remove(n) }, stringResource(R.string.own_answer))
    }
    Primary(stringResource(R.string.answer), Modifier.fillMaxWidth()) { send(answers(questions.size, chosen, own)) }
    Secondary(stringResource(R.string.skip), Modifier.fillMaxWidth(), onClick = skip)
}

fun answers(count: Int, chosen: Map<Int, List<String>>, own: Map<Int, String>) =
    List(count) { n -> own[n]?.takeIf { it.isNotBlank() }?.let(::listOf) ?: chosen[n].orEmpty() }

@Composable
fun Markdown(text: String, open: (String, Int?) -> Unit, modifier: Modifier = Modifier) {
    val blocks = remember(text) { markdown(text) }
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
                is Block.Code -> Box(Modifier.clip(RoundedCornerShape(8.dp))) { Code(block.text) }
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
