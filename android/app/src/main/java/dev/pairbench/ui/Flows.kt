package dev.pairbench.ui

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.pairbench.Flows as Told
import dev.pairbench.*
import dev.pairbench.R
import kotlinx.coroutines.delay
import kotlinx.serialization.json.JsonElement

private val STATES = mapOf(
    "running" to R.string.state_running, "waiting" to R.string.state_waiting, "interrupted" to R.string.run_interrupted,
    "failed" to R.string.state_failed, "done" to R.string.state_ready, "stopped" to R.string.run_stopped,
    "skipped" to R.string.step_skipped,
)

private val EXAMPLE = """name: Разбор новых задач
# when:
#   schedule: workdays 09:00
steps:
  - agent: |
      Прочитай новые задачи. Для каждой найди причину в коде и напиши, что менять.
  - ask: Начать работу над этими задачами?
  - run: npm test
"""

private fun selected(kind: String, worker: String, project: String = "", id: String = "") = listOf(kind, worker, project, id).joinToString("\n")

@Composable
fun Flows(state: State, spot: Spot, phone: Boolean) {
    val link = state.link
    val told = remember { mutableStateMapOf<String, Told>() }
    val errors = remember { mutableStateMapOf<String, String>() }
    var version by remember { mutableIntStateOf(0) }
    val online = link.workers.values.filter { it.online }.map { it.name }.sorted()
    val pick = state.chosen["flows"]?.split('\n')?.takeIf { it[0] == "run" || it[1] == spot.worker && it[2] == spot.dir }
    val kind = pick?.get(0)

    suspend fun read(worker: String) {
        attempt { state.api.worker<Told>(worker, "flows") }.onSuccess { told[worker] = it; errors.remove(worker) }.onFailure { errors[worker] = it.message.orEmpty() }
    }
    LaunchedEffect(online, version) {
        while (true) {
            if (link.visible) for (worker in online) read(worker)
            delay(3000)
        }
    }

    val runs = told.keys.sorted().flatMap { worker -> told[worker]?.runs.orEmpty().map { worker to it } }
    val going = runs.filter { it.second.state in listOf("running", "waiting", "interrupted") || it.second.state == "failed" && !it.second.seen }
    val files = told[spot.worker]?.flows?.filter { it.project == spot.dir }
    val run = if (kind == "run") runs.find { it.first == pick[1] && it.second.id == pick[3] }?.second else null
    val file = if (kind == "file") told[pick[1]]?.flows?.find { it.project == pick[2] && it.file == pick[3] } else null

    LaunchedEffect(run?.id, run?.state) {
        if (run?.state == "failed" && !run.seen) {
            val worker = pick!![1]
            attempt { state.api.worker<JsonElement>(worker, "seen_flow", run.id) }.onSuccess { read(worker) }
        }
    }

    val draft = "flow.${pick?.joinToString("\n")}"
    var edited by remember(draft) { mutableStateOf(state.store.get(draft)) }
    val text = edited ?: file?.text ?: if (kind == "new") EXAMPLE else ""
    val dirty = file != null && text != file.text
    var name by remember(draft) { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var failed by remember(draft) { mutableStateOf("") }
    var removing by remember(draft) { mutableStateOf(false) }
    val exists = stringResource(R.string.flow_exists)
    val context = LocalContext.current
    var copied by remember(draft) { mutableStateOf(false) }

    fun show(next: String?) {
        if (next == null) state.chosen.remove("flows") else state.chosen["flows"] = next
    }
    fun keep(next: String?) {
        edited = next
        state.store.put(draft, next)
    }
    fun act(worker: String, job: suspend () -> Unit) {
        if (busy) return
        busy = true
        failed = ""
        state.run {
            attempt { job() }.onFailure { failed = it.message.orEmpty() }
            read(worker)
            busy = false
        }
    }
    fun onRun(name: String, about: Any) = act(pick!![1]) { state.api.worker<JsonElement>(pick[1], name, about) }

    fun save() {
        val (_, worker, project, old) = pick!!
        val written = text
        val own = if (kind == "file") old else name.trim().let { if (Regex("\\.ya?ml$").containsMatchIn(it)) it else "$it.yaml" }
        if (kind == "new" && files?.any { it.file == own } == true) {
            failed = exists.format(own)
            return
        }
        act(worker) {
            state.api.worker<JsonElement>(worker, "write_flow", mapOf("project" to project, "file" to own, "text" to written))
            read(worker)
            // What was typed while it was being saved stays.
            if (edited == null || edited == written) keep(null)
            if (kind == "new") show(selected("file", worker, project, own))
        }
    }

    Frame(
        state, spot, R.string.flows, phone, pick != null, { show(null) },
        tools = { Tap(Glyph.Plus, stringResource(R.string.new_flow), enabled = spot.online) { show(selected("new", spot.worker, spot.dir)) } },
        list = {
            for ((worker, error) in errors) if (worker in online) Problem("$worker: $error", Modifier.padding(16.dp, 4.dp))
            if (going.isNotEmpty()) Heading(stringResource(R.string.going))
            for ((worker, r) in going) ListLine(
                r.flow.name.ifEmpty { r.file }, kind == "run" && pick[3] == r.id, if (r.project != spot.dir) folderName(r.project) else "",
                lead = { RunMark(r.state); Spacer(Modifier.width(8.dp)) },
            ) { show(selected("run", worker, r.project, r.id)) }
            Heading(stringResource(R.string.flow_files))
            if (!spot.online) Muted(stringResource(R.string.worker_offline, spot.worker), Modifier.padding(16.dp))
            else if (files == null) {
                if (spot.worker !in errors) Muted(stringResource(R.string.loading), Modifier.padding(16.dp))
            } else {
                if (files.isEmpty()) Muted(stringResource(R.string.no_flows), Modifier.padding(16.dp))
                for (f in files) ListLine(
                    f.flow?.name?.ifEmpty { null } ?: f.file, kind == "file" && pick[3] == f.file,
                    if (f.error != null) stringResource(R.string.flow_error) else f.next?.let(::date).orEmpty(),
                    if (f.error != null) colors.er else colors.mu,
                ) { show(selected("file", spot.worker, f.project, f.file)) }
            }
        },
        bar = {
            when {
                run != null -> {
                    Muted(stringResource(R.string.started_by, cause(run.cause).text(context), date(run.started)), Modifier.weight(1f), lines = 2)
                    if (run.state in listOf("running", "waiting", "interrupted")) TextButton({ onRun("stop_flow", run.id) }, enabled = !busy) { Text(stringResource(R.string.stop_run)) }
                }
                file != null -> {
                    Muted(file.file, Modifier.weight(1f), lines = 1)
                    TextButton({ removing = true }, enabled = !busy) { Text(stringResource(R.string.delete)) }
                    if (dirty) {
                        TextButton({ keep(null) }) { Text(stringResource(R.string.revert_edits)) }
                        TextButton(::save, enabled = !busy) { Text(stringResource(R.string.save)) }
                    } else TextButton({
                        val (_, worker, project, own) = pick!!
                        act(worker) {
                            val id = state.api.worker<String>(worker, "start_flow", mapOf("project" to project, "file" to own))
                            read(worker)
                            show(selected("run", worker, project, id))
                        }
                    }, enabled = !busy && file.trusted && file.error == null) { Text(stringResource(R.string.run_flow)) }
                }
                kind == "new" -> {
                    Muted(stringResource(R.string.new_flow_in, folderName(pick[2])), Modifier.weight(1f), lines = 1)
                    TextButton(::save, enabled = !busy && name.isNotBlank()) { Text(stringResource(R.string.create)) }
                }
                else -> Spacer(Modifier.weight(1f))
            }
        },
    ) {
        when {
            pick == null -> Centered(stringResource(R.string.choose_flow))
            kind == "new" -> Body {
                Field(name, { name = it }, stringResource(R.string.flow_file_name), mono = true)
                if (failed.isNotEmpty()) Problem(failed)
                Yaml(text, ::keep)
            }
            run != null -> Body {
                Text(run.flow.name.ifEmpty { run.file }, style = MaterialTheme.typography.titleMedium)
                Text(
                    stringResource(R.string.run_at, stringResource(STATES[run.state] ?: R.string.state_running), folderName(run.project), pick[1]),
                    color = if (run.state == "failed") colors.er else colors.mu, style = MaterialTheme.typography.bodySmall,
                )
                if (failed.isNotEmpty()) Problem(failed)
                if (run.state == "waiting") Card(border = colors.wa, fill = colors.was) {
                    Column(Modifier.padding(12.dp), Arrangement.spacedBy(10.dp)) {
                        Text(plain(run.flow.steps.getOrNull(run.done.size)?.ask.orEmpty()), style = MaterialTheme.typography.titleSmall)
                        Primary(stringResource(R.string.go_on), Modifier.fillMaxWidth(), !busy) { onRun("answer_flow", mapOf("run" to run.id, "step" to run.done.size, "yes" to true)) }
                        Secondary(stringResource(R.string.stop_run), Modifier.fillMaxWidth(), !busy) { onRun("answer_flow", mapOf("run" to run.id, "step" to run.done.size, "yes" to false)) }
                    }
                }
                if (run.state == "interrupted" || run.state == "failed") Card(border = colors.wa, fill = colors.was) {
                    Column(Modifier.padding(12.dp), Arrangement.spacedBy(10.dp)) {
                        Text(stringResource(if (run.state == "interrupted") R.string.run_broke else R.string.step_broke))
                        Primary(stringResource(R.string.repeat_step), Modifier.fillMaxWidth(), !busy) { onRun("resume_flow", mapOf("run" to run.id, "skip" to false)) }
                        Secondary(stringResource(R.string.skip_step), Modifier.fillMaxWidth(), !busy) { onRun("resume_flow", mapOf("run" to run.id, "skip" to true)) }
                        if (run.state == "interrupted") Secondary(stringResource(R.string.stop_run), Modifier.fillMaxWidth(), !busy) { onRun("stop_flow", run.id) }
                    }
                }
                Card {
                    for ((i, step) in run.flow.steps.withIndex()) {
                        if (i > 0) Rule()
                        RunStep(state, run, i, step)
                    }
                }
            }
            file != null -> Body {
                if (!file.trusted) Card(border = colors.wa, fill = colors.was) {
                    Column(Modifier.padding(12.dp), Arrangement.spacedBy(10.dp)) {
                        Text(stringResource(R.string.flow_untrusted))
                        Primary(stringResource(R.string.trust_project), enabled = !busy) { act(pick[1]) { state.api.worker<JsonElement>(pick[1], "trust", listOf(file.project, true)) } }
                    }
                }
                file.error?.let { Problem(it) }
                if (failed.isNotEmpty()) Problem(failed)
                Yaml(text, ::keep)
                Text(stringResource(R.string.when_runs), style = MaterialTheme.typography.titleSmall)
                val causes = causes(file.flow)
                if (causes.isEmpty()) Muted(stringResource(R.string.only_by_hand))
                for (line in causes) Muted(line.text(context), style = MaterialTheme.typography.bodyMedium)
                file.next?.let { Muted(stringResource(R.string.next_run, date(it)), style = MaterialTheme.typography.bodyMedium) }
                if (file.hook != null) {
                    val hook = "${link.host}/hook/${android.net.Uri.encode(pick[1])}/${file.hook}"
                    SelectionContainer { Text(hook, fontFamily = Mono, fontSize = 12.sp) }
                    Secondary(stringResource(if (copied) R.string.copied else R.string.copy)) { context.copy(hook); copied = true }
                }
                Text(stringResource(R.string.past_runs), style = MaterialTheme.typography.titleSmall)
                val past = runs.filter { it.first == pick[1] && it.second.project == file.project && it.second.file == file.file }.sortedByDescending { it.second.started }
                if (past.isEmpty()) Muted(stringResource(R.string.never_ran))
                else Card {
                    for ((worker, r) in past) ListLine(date(r.started), false, stringResource(STATES[r.state] ?: R.string.state_running) + ", " + cause(r.cause).text(context), if (r.state == "failed") colors.er else colors.mu) {
                        show(selected("run", worker, r.project, r.id))
                    }
                }
            }
            else -> Centered(stringResource(if (pick[1] in told) R.string.gone else R.string.loading))
        }
    }
    if (removing && file != null) Sheet(stringResource(R.string.delete), { removing = false }, stringResource(R.string.delete), onConfirm = {
        removing = false
        val (_, worker, project, own) = pick!!
        act(worker) {
            state.api.worker<JsonElement>(worker, "write_flow", mapOf("project" to project, "file" to own, "text" to null))
            keep(null)
            show(null)
        }
    }) { Text(stringResource(R.string.delete_file_sure, file.file)) }
}

@Composable
private fun Yaml(text: String, change: (String) -> Unit) =
    Field(text, change, stringResource(R.string.flow_yaml), mono = true, lines = 8, most = 40)

@Composable
private fun RunMark(state: String) = when (state) {
    "running" -> CircularProgressIndicator(Modifier.size(10.dp), colors.ac, 1.5.dp)
    "waiting", "interrupted" -> Dot(colors.wa)
    "failed" -> Dot(colors.er)
    "stopped" -> Dot(colors.mu)
    "skipped" -> Unit
    else -> Mark(Glyph.Check, 14.dp, colors.ac)
}

@Composable
private fun RunStep(state: State, run: FlowRun, at: Int, step: FlowStep) {
    val context = LocalContext.current
    val now = stateOf(run, at)
    val done = run.done.getOrNull(at)
    val session = done?.session ?: if (at == run.done.size) run.session else null
    var open by remember(run.id, at, now) { mutableStateOf(now == "failed") }
    Column(Modifier.padding(12.dp, 8.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.width(24.dp)) { if (now != "pending") RunMark(now) }
            Column(Modifier.weight(1f)) {
                Text(title(step), color = if (now == "pending") colors.mu else colors.ink, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Muted(about(step).text(context), lines = 1)
            }
        }
        Row(Modifier.padding(start = 24.dp), verticalAlignment = Alignment.CenterVertically) {
            if (now != "pending") {
                val word = stringResource(STATES[now] ?: R.string.state_running) + (done?.takeUnless { it.skipped }?.let { ", " + took(it.from, it.to).text(context) } ?: "")
                Text(word, color = when (now) { "failed" -> colors.er; "waiting", "interrupted" -> colors.wa; else -> colors.mu }, style = MaterialTheme.typography.bodySmall)
            }
            Spacer(Modifier.weight(1f))
            if (!done?.output.isNullOrEmpty()) TextButton({ open = !open }) { Text(stringResource(R.string.output)) }
            if (session != null && session in state.link.rows) TextButton({ state.go(session) }) { Text(stringResource(R.string.session)) }
        }
        if (open) done?.output?.takeIf { it.isNotEmpty() }?.let { Code(it.takeLast(20_000)) }
    }
}
