package dev.pairbench.ui

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.selectable
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.pairbench.*
import dev.pairbench.R
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull

private val EXAMPLE = """prepare: npm ci
copy: [.env]
buttons:
  Запустить: npm run dev
  Тесты: npm test"""

@Composable
fun Projects(state: State) {
    val workers = state.link.workers.values.filter { it.projects.isNotEmpty() }.sortedBy { it.name }
    val held = held(state)
    Column(Modifier.padding(16.dp), Arrangement.spacedBy(12.dp)) {
        AddProjectButton(state, Modifier.fillMaxWidth())
        Muted(stringResource(R.string.trust_about), style = MaterialTheme.typography.bodyMedium)
        if (workers.isEmpty()) Muted(stringResource(R.string.no_projects))
        for (worker in workers) {
            Text(worker.name, style = MaterialTheme.typography.titleSmall)
            if (!worker.online) Text(stringResource(R.string.worker_offline, worker.name), color = colors.wa)
            else for (dir in worker.projects) key(worker.name, dir) { OneProject(state, worker.name, dir, held) }
        }
    }
}

@Composable
private fun OneProject(state: State, worker: String, dir: String, held: Held) {
    var project by remember { mutableStateOf<Project?>(null) }
    var error by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var version by remember { mutableIntStateOf(0) }
    var example by remember { mutableStateOf(false) }
    LaunchedEffect(version, state.link.status) {
        attempt { state.api.worker<Project>(worker, "project", dir) }.onSuccess { project = it; error = "" }.onFailure { error = it.message.orEmpty() }
    }
    Card {
        Column(Modifier.padding(12.dp), Arrangement.spacedBy(8.dp)) {
            Text(folderName(dir), style = MaterialTheme.typography.titleSmall)
            Text(dir, color = colors.mu, fontFamily = Mono, fontSize = 12.sp)
            val got = project
            if (got != null) {
                Text(stringResource(if (got.trusted) R.string.trusted else R.string.untrusted), color = if (got.trusted) colors.mu else colors.wa, style = MaterialTheme.typography.bodySmall)
                Secondary(stringResource(if (got.trusted) R.string.untrust else R.string.trust), enabled = !busy) {
                    busy = true
                    state.run {
                        attempt { state.api.worker<JsonElement>(worker, "trust", listOf(dir, !got.trusted)) }.onSuccess { version++ }.onFailure { error = it.message.orEmpty() }
                        busy = false
                    }
                }
            }
            if (error.isNotEmpty()) Problem(error)
            Rule()
            SourcesForm(state, worker, dir)
            Rule()
            ProjectServers(state, dir, held)
            Rule()
            TextButton({
                state.run { attempt { state.api.worker<JsonElement>(worker, "drop_project", dir) }.onFailure { error = it.message.orEmpty() } }
            }) { Text(stringResource(R.string.drop_project), color = colors.er) }
            Muted(stringResource(R.string.folder_stays))
            Rule()
            when {
                got == null -> if (error.isEmpty()) Muted(stringResource(R.string.loading))
                got.about.prepare == null && got.about.copy.isEmpty() && got.about.buttons.isEmpty() -> {
                    TextButton({ example = !example }) { Text(stringResource(R.string.no_settings)) }
                    if (example) Code(EXAMPLE)
                }
                else -> {
                    got.about.prepare?.let { Setting(stringResource(R.string.prepare), plain(it)) }
                    if (got.about.copy.isNotEmpty()) Setting(stringResource(R.string.copied_files), got.about.copy.joinToString())
                    for ((name, command) in got.about.buttons) Setting(stringResource(R.string.button_name, name), plain(command))
                }
            }
        }
    }
}

@Composable
private fun Setting(name: String, value: String) = Column {
    Muted(name)
    Text(value, fontFamily = Mono, fontSize = 12.sp)
}

@Composable
private fun SourcesForm(state: State, worker: String, dir: String) {
    var saved by remember { mutableStateOf<Sources?>(null) }
    var issues by remember { mutableStateOf("github") }
    var team by remember { mutableStateOf("") }
    var shown by remember { mutableStateOf(true) }
    var folder by remember { mutableStateOf("") }
    var error by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }

    suspend fun ask(sources: Any?) {
        busy = true
        error = ""
        attempt { state.api.project<Sources>(worker, dir, mapOf("sources" to sources)) }.onSuccess {
            saved = it
            issues = it.issues
            team = it.team
            shown = it.docs != null
            folder = it.docs.orEmpty()
            state.sources["$worker\n$dir"] = it
        }.onFailure { error = it.message.orEmpty() }
        busy = false
    }
    LaunchedEffect(Unit) { ask(null) }

    val next = Sources(issues, team.trim(), if (shown) folder.trim() else null)
    if (saved != null) {
        val names = listOf("github" to "GitHub", "linear" to "Linear", "none" to stringResource(R.string.not_connected))
        Row(verticalAlignment = Alignment.CenterVertically) {
            Muted(stringResource(R.string.issues))
            Drop(names.first { it.first == issues }.second) { close ->
                for ((id, name) in names) Choice(name, on = id == issues) { issues = id; close() }
            }
        }
        if (issues == "linear") {
            Field(team, { team = it }, stringResource(R.string.team_key))
            Muted(stringResource(R.string.linear_secret))
        }
        Toggle(stringResource(R.string.show_docs), shown) { shown = it }
        if (shown) {
            Muted(stringResource(R.string.docs_folder))
            Field(folder, { folder = it }, stringResource(R.string.whole_repo), mono = true)
        }
        if (next != saved) Secondary(stringResource(if (busy) R.string.saving else R.string.save_sources), enabled = !busy && (issues != "linear" || team.isNotBlank())) {
            state.run { ask(mapOf("issues" to next.issues, "team" to next.team, "docs" to next.docs)) }
        }
    } else if (error.isEmpty()) Muted(stringResource(R.string.loading_sources))
    if (error.isNotEmpty()) {
        Problem(error)
        if (saved == null) TextButton({ state.run { ask(null) } }) { Text(stringResource(R.string.retry)) }
    }
}

@Composable
fun Trees(state: State, worker: String) {
    val context = LocalContext.current
    var trees by remember { mutableStateOf<List<Tree>?>(null) }
    var counting by remember { mutableStateOf(false) }
    var removing by remember { mutableStateOf("") }
    var losing by remember { mutableStateOf<Tree?>(null) }
    var error by remember { mutableStateOf("") }
    var rules by remember { mutableStateOf<Rules?>(null) }
    var rulesError by remember { mutableStateOf("") }
    var wanted by remember { mutableStateOf<Rules?>(null) }

    LaunchedEffect(wanted) {
        val change = wanted?.let { mapOf("on" to it.on, "done_days" to it.doneDays, "idle_days" to it.idleDays, "compact" to it.compact) }
        attempt { state.api.worker<Rules>(worker, "rules", change) }.onSuccess { rules = it; rulesError = "" }.onFailure { rulesError = it.message.orEmpty() }
    }
    fun save(next: Rules) {
        rules = next
        wanted = next
    }

    Row(verticalAlignment = Alignment.CenterVertically) {
        val total = trees?.let { found -> ": " + size(found.sumOf { it.size }).text(context) + ", " + pluralStringResource(R.plurals.folders, found.size, found.size) }.orEmpty()
        Text(stringResource(R.string.tree_space) + total, Modifier.weight(1f))
        TextButton({
            counting = true
            error = ""
            state.run {
                attempt { state.api.worker<List<Tree>>(worker, "trees") }.onSuccess { trees = it }.onFailure { error = it.message.orEmpty() }
                counting = false
            }
        }, enabled = !counting) { Text(stringResource(if (counting) R.string.counting else R.string.count_space)) }
    }
    if (error.isNotEmpty()) Problem(error)
    if (trees?.isEmpty() == true) Muted(stringResource(R.string.no_trees))
    for (tree in trees.orEmpty()) Card {
        Column(Modifier.padding(12.dp), Arrangement.spacedBy(4.dp)) {
            Text(tree.path, fontFamily = Mono, fontSize = 12.sp)
            Muted((tree.branch ?: stringResource(R.string.no_branch)) + ", " + size(tree.size).text(context))
            for (id in tree.sessions) {
                val row = state.link.rows[id]
                if (row == null) Muted(id)
                else TextButton({ state.go(id) }) { Text(context.titled(row.title).ifEmpty { stringResource(R.string.new_session) }) }
            }
            tree.kept?.let { kept ->
                var terminal by remember(tree.path) { mutableStateOf<Boolean?>(null) }
                val busy = kept == "Something is running in it."
                if (busy) LaunchedEffect(tree.path) {
                    terminal = tree.sessions.any { id -> attempt { state.api.worker<List<Live>>(worker, "terminals", id) }.getOrNull().orEmpty().isNotEmpty() }
                }
                val why = if (busy && terminal != null) stringResource(if (terminal == true) R.string.open_terminal else R.string.agent_running) else whyKept(kept).text(context)
                Text(why, color = colors.wa, style = MaterialTheme.typography.bodySmall)
                if (uncommitted(kept) > 0) Secondary(stringResource(R.string.remove_with_files), enabled = removing.isEmpty(), color = colors.er) { losing = tree }
            }
            if (tree.kept == null) Secondary(stringResource(if (removing == tree.path) R.string.removing else R.string.remove_now), enabled = removing.isEmpty()) {
                removing = tree.path
                error = ""
                state.run {
                    attempt { state.api.worker<JsonElement>(worker, "tidy", tidy(tree.path, false)) }
                        .onSuccess { trees = trees?.filter { it.path != tree.path } }
                        .onFailure { error = it.message.orEmpty() }
                    removing = ""
                }
            }
        }
    }
    losing?.let { tree ->
        val count = uncommitted(tree.kept.orEmpty())
        Sheet(stringResource(R.string.remove_with_files), { losing = null }, stringResource(R.string.remove_with_files), onConfirm = {
            losing = null
            removing = tree.path
            error = ""
            state.run {
                attempt { state.api.worker<JsonElement>(worker, "tidy", tidy(tree.path, true)) }
                    .onSuccess { trees = trees?.filter { it.path != tree.path } }
                    .onFailure { error = it.message.orEmpty() }
                removing = ""
            }
        }) { Text(pluralStringResource(R.plurals.lose_files, count, count)) }
    }
    rules?.let { now ->
        Muted(stringResource(R.string.tidy_rules))
        Toggle(stringResource(R.string.tidy_on), now.on) { save(now.copy(on = it)) }
        Days(stringResource(R.string.days_after_done), now.doneDays, now.on) { save(now.copy(doneDays = it)) }
        Days(stringResource(R.string.days_idle), now.idleDays, now.on) { save(now.copy(idleDays = it)) }
        Muted(stringResource(R.string.compact_long))
        for ((id, name) in listOf("return" to R.string.compact_return, "before" to R.string.compact_before, "never" to R.string.compact_never)) {
            Row(Modifier.fillMaxWidth().selectable(now.compact == id, role = Role.RadioButton) { save(now.copy(compact = id)) }.heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically) {
                RadioButton(now.compact == id, null)
                Column(Modifier.padding(start = 8.dp)) {
                    Text(stringResource(name))
                    if (id == "return") Muted(stringResource(R.string.compact_return_about))
                    if (id == "before") Muted(stringResource(R.string.compact_before_about))
                }
            }
        }
        Muted(stringResource(R.string.compact_about))
    }
    if (rulesError.isNotEmpty()) Problem(rulesError)
}

@Composable
private fun Days(label: String, value: Int, enabled: Boolean, save: (Int) -> Unit) {
    var text by remember(value) { mutableStateOf("$value") }
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text(label, Modifier.weight(1f), if (enabled) colors.ink else colors.mu)
        if (enabled) Field(
            text, { text = it.filter(Char::isDigit).take(4) }, label, Modifier.width(88.dp),
            keyboard = androidx.compose.foundation.text.KeyboardOptions(keyboardType = KeyboardType.Number, imeAction = androidx.compose.ui.text.input.ImeAction.Done),
            onDone = { text.toIntOrNull()?.let(save) ?: run { text = "$value" } },
        ) else Muted("$value")
        if (enabled && text != "$value") TextButton({ text.toIntOrNull()?.let(save) }) { Text("OK") }
    }
}

private fun uncommitted(kept: String) = Regex("""(\d+) files are not committed""").find(kept)?.groupValues?.get(1)?.toInt() ?: 0
