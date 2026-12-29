package dev.pairbench.ui

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import dev.pairbench.*
import dev.pairbench.R
import kotlinx.coroutines.launch

@Composable
fun ImportTalks(state: State, worker: String, dir: String, close: () -> Unit) {
    val link = state.link
    var talks by remember { mutableStateOf<List<Talk>?>(null) }
    var word by remember { mutableStateOf("") }
    var error by remember { mutableStateOf("") }
    var waited by remember { mutableStateOf("") }
    val now = now()

    LaunchedEffect(Unit) {
        attempt { state.api.worker<List<Talk>>(worker, "talks", dir) }.onSuccess { talks = it }.onFailure { error = it.message.orEmpty() }
    }
    LaunchedEffect(waited, waited in link.rows) {
        if (waited in link.rows) {
            state.open(waited)
            close()
        }
    }
    LaunchedEffect(link.problem) { if (link.problem != null) waited = "" }

    AlertDialog(
        onDismissRequest = close,
        title = { Text(stringResource(R.string.old_talk), style = MaterialTheme.typography.titleMedium) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Muted(stringResource(R.string.old_talk_about, folderName(dir)))
                Field(word, { word = it }, stringResource(R.string.find))
                Column(Modifier.heightIn(max = 360.dp).verticalScroll(rememberScrollState())) {
                    val shown = talks.orEmpty().filter { it.title.contains(word.trim(), true) }
                    for (talk in shown) ListLine(talk.title, false, (if (talk.agent == "claude") "Claude" else "Codex") + ", " + ago(talk.updated, now)) {
                        if (waited.isEmpty()) {
                            link.problem = null
                            waited = link.importTalk(worker, talk.file)
                        }
                    }
                    if (shown.isEmpty()) Muted(error.ifEmpty { stringResource(if (talks == null) R.string.searching else R.string.no_talks) })
                }
            }
        },
        confirmButton = { TextButton(close) { Text(stringResource(R.string.close)) } },
        containerColor = colors.sf,
    )
}

@Composable
fun MoveSession(state: State, row: Row, close: () -> Unit) {
    val link = state.link
    var to by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var problem by remember { mutableStateOf("") }
    var moved by remember { mutableStateOf("") }
    val scope = rememberCoroutineScope()
    val others = link.workers.values.filter { it.online && it.name != row.worker }.sortedBy { it.name }
    val chosen = others.find { it.name == to } ?: others.firstOrNull()
    val working = link.rows[row.id]?.state.let { it == "running" || it == "waiting" }

    AlertDialog(
        onDismissRequest = { if (!busy) close() },
        title = { Text(stringResource(R.string.move_title), style = MaterialTheme.typography.titleMedium) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), Arrangement.spacedBy(10.dp)) {
                if (moved.isNotEmpty()) Text(stringResource(R.string.moved, moved, row.worker))
                else {
                    for (worker in others) {
                        val runs = link.rows.values.count { it.worker == worker.name && it.state == "running" }
                        val about = if (runs == 0) stringResource(R.string.free) else pluralStringResource(R.plurals.working_sessions, runs, runs)
                        Radio(worker.name, about, worker.name == chosen?.name) { if (!busy) to = worker.name }
                    }
                    if (others.isEmpty()) Muted(stringResource(R.string.no_other_workers))
                    Muted(stringResource(R.string.move_about), style = MaterialTheme.typography.bodyMedium)
                    if (working) {
                        Text(stringResource(R.string.move_working), color = colors.wa)
                        Secondary(stringResource(R.string.stop_agent), Modifier.fillMaxWidth()) { link.to(row.id, Do.stop) }
                    }
                    if (problem.isNotEmpty()) Problem(problem)
                }
            }
        },
        confirmButton = {
            if (moved.isNotEmpty()) TextButton({ link.to(row.id, Do.done(true)); close() }) { Text(stringResource(R.string.finish_old)) }
            else TextButton({
                val name = chosen!!.name
                busy = true
                problem = ""
                scope.launch {
                    attempt { state.api.host<String>("move", mapOf("session" to row.id, "to" to name)) }
                        .onSuccess {
                            moved = name
                            state.open(it)
                        }
                        .onFailure { problem = it.message.orEmpty() }
                    busy = false
                }
            }, enabled = !busy && !working && chosen != null) {
                Text(if (busy) stringResource(R.string.moving) else chosen?.let { stringResource(R.string.move_to, it.name) } ?: stringResource(R.string.move))
            }
        },
        dismissButton = { TextButton(close, enabled = !busy) { Text(stringResource(if (moved.isEmpty()) R.string.cancel else R.string.leave_as_is)) } },
        containerColor = colors.sf,
    )
}

fun openSide(state: State, failed: String) {
    val link = state.link
    val of = link.current ?: return
    val old = link.rows.values.filter { it.beside == of }.maxByOrNull { it.updated }
    if (old != null) return link.openBeside(old.id)
    state.run {
        attempt { link.copyOf(of, Do.sideChat) }
            .onSuccess { if (link.current == of) link.openBeside(it) }
            .onFailure { link.problem = it.message?.ifEmpty { null } ?: failed }
    }
}

@Composable
fun SideChat(state: State, modifier: Modifier = Modifier) {
    val link = state.link
    val row = link.beside?.let { link.rows[it] } ?: return
    androidx.activity.compose.BackHandler { link.openBeside(null) }
    Surface(modifier.fillMaxHeight(), color = colors.sf, shadowElevation = 8.dp) {
        Column {
            Row(Modifier.padding(start = 16.dp), verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text(stringResource(R.string.side_chat), style = MaterialTheme.typography.titleSmall)
                    Muted(stringResource(R.string.side_chat_about))
                }
                Tap(Glyph.Close, stringResource(R.string.close_side_chat)) { link.openBeside(null) }
            }
            Rule()
            key(row.id) {
                Feed(state, row, link.besideCopy, Modifier.weight(1f))
                Composer(state, row, link.besideCopy)
            }
        }
    }
}

@Composable
fun UsageSheet(state: State, row: Row, close: () -> Unit) {
    val head = state.link.copy.head?.takeIf { it.meta.id == row.id } ?: return close()
    val meta = head.meta
    val usage = meta.usage
    val context = LocalContext.current
    val now = now()
    var limit by remember { mutableStateOf(meta.limit?.toString()?.removeSuffix(".0").orEmpty()) }
    val number = java.text.NumberFormat.getIntegerInstance(java.util.Locale.forLanguageTag("ru"))
    val value = limit.trim().replace(',', '.').toDoubleOrNull()

    @Composable
    fun pair(name: String, said: String) = Row {
        Text(name, Modifier.weight(1f))
        Text(said)
    }
    Sheet(stringResource(R.string.usage), close, stringResource(R.string.set_limit), limit.isBlank() || value != null && value > 0, {
        state.link.to(row.id, Do.limit(value))
        close()
    }) {
        if (usage.window > 0) {
            pair(stringResource(R.string.context), stringResource(R.string.of_total, number.format(usage.context), number.format(usage.window)))
            LinearProgressIndicator({ usage.context.toFloat() / usage.window }, Modifier.fillMaxWidth())
        }
        for (one in head.limits) {
            Text(stringResource(R.string.limit_line, window(one.minutes).text(context), Math.round(one.used), moment(one.resets, now, true)))
            LinearProgressIndicator({ (one.used / 100).toFloat() }, Modifier.fillMaxWidth(), if (one.full || one.used >= 100) colors.er else colors.ac)
        }
        Rule()
        pair(stringResource(R.string.tokens_in), number.format(usage.input))
        pair(stringResource(R.string.tokens_cached), number.format(usage.cached))
        pair(stringResource(R.string.tokens_out), number.format(usage.output))
        Rule()
        pair(stringResource(R.string.this_session), usage.cost?.let { "%.2f $".format(java.util.Locale.forLanguageTag("ru"), it) } ?: stringResource(R.string.unknown))
        if (usage.estimated) Muted(stringResource(R.string.estimated))
        if (usage.unpriced) Muted(stringResource(if (usage.cost == null) R.string.unpriced else R.string.unpriced_part))
        meta.lastTurn?.takeIf { it.seconds > 0 }?.let { pair(stringResource(R.string.span_last), duration(it.seconds).text(context)) }
        Muted(stringResource(R.string.stop_at))
        Field(limit, { limit = it }, stringResource(R.string.not_set), keyboard = androidx.compose.foundation.text.KeyboardOptions(keyboardType = androidx.compose.ui.text.input.KeyboardType.Decimal))
    }
}
