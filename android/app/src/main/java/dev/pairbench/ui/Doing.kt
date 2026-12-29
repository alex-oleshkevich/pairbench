package dev.pairbench.ui

import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.pairbench.*
import dev.pairbench.R
import kotlinx.coroutines.delay

/** The plan of the agent and what runs in the background. */
@Composable
fun Doing(state: State, row: Row, copy: Copy, modifier: Modifier = Modifier) {
    val plan = copy.head?.plan.orEmpty()
    val tasks = copy.head?.tasks.orEmpty()
    if (plan.isEmpty() && tasks.isEmpty()) return
    var planned by rememberSaveable(row.id) { mutableStateOf(false) }
    var listed by rememberSaveable(row.id) { mutableStateOf(false) }
    Column(
        modifier.widthIn(max = 860.dp).padding(horizontal = 10.dp).padding(bottom = 6.dp).fillMaxWidth().heightIn(max = 240.dp)
            .border(1.dp, colors.ln, RoundedCornerShape(10.dp)).verticalScroll(rememberScrollState()),
    ) {
        if (plan.isNotEmpty()) {
            val at = plan.indexOfFirst { it.status == "active" }.takeIf { it >= 0 } ?: plan.indexOfFirst { it.status == "pending" }
            Summary(
                if (at < 0) stringResource(R.string.plan_done, plan.size) else stringResource(R.string.plan_at, at + 1, plan.size, plan[at].text),
                planned,
            ) { planned = !planned }
            if (planned) for (entry in plan) PlanLine(entry)
        }
        if (tasks.isNotEmpty()) {
            if (plan.isNotEmpty()) Rule()
            val agents = tasks.count { it.agent }
            val count = listOfNotNull(
                if (agents > 0) stringResource(R.string.tasks_agents, agents) else null,
                if (tasks.size > agents) pluralStringResource(R.plurals.background_commands, tasks.size - agents, tasks.size - agents) else null,
            ).joinToString(", ").replaceFirstChar(Char::uppercase)
            Summary(count, listed) { listed = !listed }
            if (listed) Tasks(state, row, copy, tasks)
        }
    }
}

@Composable
private fun Summary(text: String, open: Boolean, toggle: () -> Unit) {
    Row(Modifier.fillMaxWidth().clickable(onClick = toggle).heightIn(min = 48.dp).padding(horizontal = 12.dp), verticalAlignment = Alignment.CenterVertically) {
        Mark(if (open) Glyph.Chevron else Glyph.Right, 14.dp, colors.mu)
        Spacer(Modifier.width(8.dp))
        Text(text, style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

@Composable
private fun PlanLine(entry: PlanEntry) {
    val done = entry.status == "done"
    val active = entry.status == "active"
    val word = stringResource(if (done) R.string.step_done else if (active) R.string.step_active else R.string.step_pending)
    Row(Modifier.padding(horizontal = 12.dp).padding(bottom = 6.dp)) {
        Box(Modifier.size(14.dp, 20.dp).semantics { contentDescription = word }, Alignment.Center) {
            if (done) Mark(Glyph.Check, 14.dp, colors.mu) else Dot(if (active) colors.ac else colors.ln, 7.dp)
        }
        Spacer(Modifier.width(8.dp))
        Text(entry.text, color = if (done) colors.mu else colors.ink, style = MaterialTheme.typography.bodyMedium, fontWeight = if (active) FontWeight.Medium else null)
    }
}

@Composable
private fun Tasks(state: State, row: Row, copy: Copy, tasks: List<BackTask>) {
    val context = LocalContext.current
    val calls = calls(tasks, copy.entries.map { it.item })
    val now by produceState(System.currentTimeMillis()) {
        while (true) {
            delay(1000)
            value = System.currentTimeMillis()
        }
    }
    for (task in tasks) key(task.id) {
        val title = task.title.ifEmpty { stringResource(if (task.agent) R.string.subagent else R.string.command) }
        val call = calls[task.id]
        Row(Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(start = 12.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text(title, style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (call != null && call.started > 0) Muted(duration(((now - call.started) / 1000).coerceAtLeast(0)).text(context))
            }
            if (call != null) TextButton({ state.jump = row.id to call.id }) { Text(stringResource(R.string.show)) }
            Tap(Glyph.Stop, stringResource(R.string.stop_task, title)) { state.link.to(row.id, Do.stopTask(task.id)) }
        }
    }
}
