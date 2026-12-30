package dev.pairbench.ui

import dev.pairbench.R
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.pairbench.*
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.boolean

@Composable
fun NewSession(state: State, back: (() -> Unit)? = null, modifier: Modifier = Modifier) {
    val link = state.link
    val context = LocalContext.current
    val last = remember { state.store.get("dir").orEmpty() }
    var chosenWorker by rememberSaveable { mutableStateOf("") }
    var chosenAgent by rememberSaveable { mutableStateOf(state.store.get("agent").orEmpty()) }
    var picked by rememberSaveable { mutableStateOf("") }
    var mode by rememberSaveable { mutableStateOf("smart") }
    var worktree by rememberSaveable { mutableStateOf(state.store.get("worktree") != "false") }
    var text by rememberSaveable { mutableStateOf(state.store.get("new").orEmpty()) }
    var typed by remember { mutableStateOf(TextFieldValue(text)) }
    var error by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var adding by remember { mutableStateOf(false) }
    var importing by remember { mutableStateOf(false) }
    var more by rememberSaveable { mutableStateOf(emptyList<String>()) }

    val workers = link.workers.values.sortedBy { it.name }
    val used = remember { state.store.get("worker").orEmpty() }
    val worker = link.workers[chosenWorker]
        ?: link.workers[used]?.takeIf { it.online } ?: workers.find { it.online } ?: workers.firstOrNull()
    val dir = picked.ifEmpty { last.takeIf { it in worker?.projects.orEmpty() } ?: worker?.projects?.firstOrNull().orEmpty() }
    val dirs = (worker?.projects.orEmpty() + listOfNotNull(dir.ifEmpty { null })).distinct()
    val others = worker?.projects.orEmpty().filter { it != dir }
    val extra = others.filter { it in more }
    val installed = worker?.agents.orEmpty().filter { it.installed }
    val agent = installed.find { it.id == chosenAgent } ?: installed.find { it.id == "claude" } ?: installed.firstOrNull()

    var from by remember(worker?.name, dir) { mutableStateOf<String?>(null) }
    var git by remember(worker?.name, dir) { mutableStateOf<Boolean?>(null) }
    LaunchedEffect(worker?.name, dir, worker?.online) {
        if (worker?.online == true && dir.isNotEmpty()) attempt { state.api.worker<Folders>(worker.name, "folders", dir) }.onSuccess { git = it.git }
        if (git == true) attempt { state.api.pulls<PullInfo?>(worker!!.name, dir, "pull") }.onSuccess { from = it?.branch }
    }
    val models = state.models["${worker?.name}\n${agent?.id}"]
    LaunchedEffect(worker?.name, agent?.id, worker?.online) {
        if (worker?.online == true && agent != null) state.models(worker.name, agent.id)
    }
    var chosenModel by remember(agent?.id) { mutableStateOf(state.store.get("model.${agent?.id}")) }
    var chosenEffort by remember(agent?.id) { mutableStateOf(state.store.get("effort.${agent?.id}")) }
    val model = models?.find { it.id == chosenModel }
    val modelId = if (models == null) chosenModel else model?.id
    val usual = models?.find { it.id == "default" }
    val efforts = (model ?: usual.takeIf { modelId == null })?.efforts.orEmpty()
    val effort = chosenEffort?.takeIf { models == null || it in efforts }

    // Still in the outbox after the process died.
    val sent = link.commands.any { !it.done && it.message == null && it.creates(text) }
    var was by remember { mutableStateOf(false) }
    LaunchedEffect(sent) {
        if (sent) was = true
        else if (was) {
            was = false
            if (state.store.get("new") == null) text = ""
        }
    }

    fun start() {
        if (worker == null || agent == null) return
        busy = true
        error = ""
        val task = text
        state.store.put("dir", dir)
        state.store.put("worker", worker.name)
        state.run {
            if (!attempt { state.keys.store("", task, dir) }.onFailure { error = it.message.orEmpty() }.getOrDefault(false)) {
                busy = false
                return@run
            }
            attempt { link.create(worker.name, Out.newSession(dir, agent.id, mode, worktree && git != false, extra, modelId, effort), Out.prompt(task)) }
                .onSuccess {
                    state.keys.release("", "")
                    if (state.store.get("new") == task) state.store.put("new", null)
                    if (state.creating || link.current == null) state.open(it)
                }
                .onFailure { error = it.message.orEmpty() }
            busy = false
        }
    }

    Column(modifier.fillMaxSize()) {
        Header(stringResource(R.string.new_session), back)
        if (worker == null) {
            Centered(stringResource(R.string.no_workers))
            return@Column
        }
        Column(Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()), horizontalAlignment = Alignment.CenterHorizontally) {
            Column(Modifier.widthIn(max = 640.dp).fillMaxWidth()) {
                Rule()
                val project = if (dir.isEmpty()) stringResource(R.string.not_chosen) else folderName(dir) + if (extra.isEmpty()) "" else " +${extra.size}"
                Pick(stringResource(R.string.project), project) { close ->
                    for (d in dirs) Choice(folderName(d), d, d == dir) { picked = d; close() }
                    Rule()
                    if (others.isNotEmpty()) {
                        Muted(stringResource(R.string.more_folders), Modifier.padding(12.dp, 6.dp))
                        for (d in others) Choice(folderName(d), d, d in more) { more = if (d in more) more - d else more + d }
                        Rule()
                    }
                    Choice(stringResource(R.string.add_project), enabled = worker.online) { close(); adding = true }
                }
                Pick(stringResource(R.string.agent), agent?.name ?: stringResource(R.string.no_agent)) { close ->
                    for (a in worker.agents) Choice(a.name, if (a.installed) null else stringResource(R.string.not_installed), a.id == agent?.id, enabled = a.installed) {
                        chosenAgent = a.id
                        state.store.put("agent", a.id)
                        close()
                    }
                }
                if (dir.isNotEmpty()) Pick(stringResource(R.string.model), model?.let { modelName(it) } ?: modelId ?: usual?.let { modelName(it) } ?: stringResource(R.string.model_usual)) { close ->
                    fun choose(id: String?) {
                        chosenModel = id
                        state.store.put("model.${agent?.id}", id)
                        close()
                    }
                    if (agent != null) LaunchedEffect(Unit) { state.models(worker.name, agent.id) }
                    if (usual == null) Choice(stringResource(R.string.model_usual), on = modelId == null) { choose(null) }
                    for (m in models.orEmpty()) Choice(modelName(m), m.description, m.id == (modelId ?: usual?.id)) { choose(m.id) }
                }
                if (efforts.isNotEmpty()) Pick(stringResource(R.string.reasoning), effort?.let { effortName(it) } ?: stringResource(R.string.effort_usual)) { close ->
                    fun choose(value: String?) {
                        chosenEffort = value
                        state.store.put("effort.${agent?.id}", value)
                        close()
                    }
                    Choice(stringResource(R.string.effort_usual), on = effort == null) { choose(null) }
                    for (e in efforts) Choice(effortName(e), on = effort == e) { choose(e) }
                }
                Pick(stringResource(R.string.worker), worker.name) { close ->
                    for (w in workers) Choice(w.name, if (w.online) null else stringResource(R.string.offline), w.name == worker.name) {
                        if (dir !in w.projects) picked = ""
                        chosenWorker = w.name
                        close()
                    }
                }
                val modes = MODES.filter { it.first != "code" }
                if (dir.isNotEmpty() && agent?.ownModes != true) Pick(stringResource(R.string.mode), stringResource(modes.find { it.first == mode }!!.second), if (mode == "bypass") colors.er else colors.ink) { close ->
                    for ((id, name, about) in modes) Choice(stringResource(name), stringResource(about), id == mode, if (id == "bypass") colors.er else colors.ink) {
                        mode = id
                        close()
                    }
                }
                val plain = git == false
                Row(Modifier.fillMaxWidth().clickable(enabled = !plain) { worktree = !worktree; state.store.put("worktree", worktree.toString()) }.heightIn(min = 56.dp).padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f)) {
                        Text(stringResource(R.string.worktree), color = if (plain) colors.mu else colors.ink, style = MaterialTheme.typography.bodyLarge)
                        if (plain) Muted(stringResource(R.string.not_git))
                        else if (worktree) from?.let { Muted(stringResource(R.string.from_branch, it)) }
                    }
                    Switch(worktree && !plain, null, enabled = !plain)
                }
                Rule()
                if (dir.isNotEmpty() && worker.online) Secondary(stringResource(R.string.continue_talk), Modifier.fillMaxWidth().padding(16.dp, 12.dp)) { importing = true }
                if (!worker.online) Text(stringResource(R.string.worker_offline, worker.name), Modifier.padding(16.dp), colors.wa)
                if (error.isNotEmpty()) Problem(error, Modifier.padding(16.dp))
            }
        }
        Column(Modifier.widthIn(max = 640.dp).fillMaxWidth().align(Alignment.CenterHorizontally).padding(12.dp), Arrangement.spacedBy(8.dp)) {
            fun write(next: String) {
                text = next
                state.store.put("new", next.ifEmpty { null })
            }
            KeyChips(state, "", text, dir) {
                write(it)
                typed = TextFieldValue(it, TextRange(it.length))
            }
            Field(typed.copy(text = text), { value ->
                val next = state.keys.swap("", context.keys(), typed.copy(text = text), value)
                typed = next ?: value
                if (typed.text != text) write(typed.text)
                if (next != null) state.run { attempt { state.keys.look("", next.text, dir) } }
            }, stringResource(R.string.task), lines = 4, keyboard = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences))
            if (dir.isEmpty()) Primary(stringResource(R.string.add_project_title), Modifier.fillMaxWidth(), worker.online) { adding = true }
            else Primary(stringResource(if (busy || sent) R.string.creating else R.string.start), Modifier.fillMaxWidth(), !busy && !sent && text.isNotBlank() && agent != null, ::start)
        }
    }
    if (importing && worker != null) ImportTalks(state, worker.name, dir) { importing = false }
    if (adding && worker != null) AddProject(state, worker.name, { picked = it; adding = false }) { adding = false }
}

private fun Command.creates(text: String): Boolean {
    val create = ((what as? JsonObject)?.get("ask") as? JsonObject)?.get("create") as? JsonArray
    return ((create?.getOrNull(1) as? JsonObject)?.get("text") as? JsonPrimitive)?.content == text
}

@Composable
private fun Pick(label: String, value: String, color: androidx.compose.ui.graphics.Color = colors.ink, items: @Composable ColumnScope.(close: () -> Unit) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Box {
        Row(Modifier.fillMaxWidth().clickable { open = true }.heightIn(min = 56.dp).padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
            Muted(label, Modifier.width(92.dp), MaterialTheme.typography.bodyMedium)
            Text(value, Modifier.weight(1f), color, style = MaterialTheme.typography.bodyLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Mark(Glyph.Right, 16.dp, colors.mu)
        }
        DropdownMenu(open, { open = false }, Modifier.widthIn(max = 340.dp)) { items { open = false } }
    }
    Rule()
}

@Composable
fun AddProject(state: State, worker: String, added: (String) -> Unit, close: () -> Unit) {
    var tab by remember { mutableStateOf("folder") }
    var path by remember { mutableStateOf("~") }
    var here by remember { mutableStateOf<Folders?>(null) }
    var address by remember { mutableStateOf("") }
    var into by remember { mutableStateOf("~/projects") }
    var error by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }

    fun go(work: suspend () -> Unit) = state.run {
        busy = true
        error = ""
        attempt { work() }.onFailure { error = it.message.orEmpty() }
        busy = false
    }

    // Only the answer to the last question counts, and never over what was typed meanwhile.
    var asked by remember { mutableIntStateOf(0) }
    fun browse(to: String, take: Boolean = true) {
        val mine = ++asked
        val before = path
        error = ""
        state.run {
            attempt { state.api.worker<Folders>(worker, "folders", to) }.onSuccess {
                if (mine != asked) return@onSuccess
                here = it
                if (take && path == before) path = it.dir
            }.onFailure {
                if (mine != asked) return@onFailure
                here = null
                error = it.message.orEmpty()
            }
        }
    }

    fun confirm() = go {
        val dir = if (tab == "folder") state.api.worker<Folders>(worker, "folders", path.trim().ifEmpty { "~" }).dir
        else {
            var to = into.trim()
            if (to == "~" || to.startsWith("~/")) to = state.api.worker<Folders>(worker, "folders", "~").dir + to.drop(1)
            state.api.worker<String>(worker, "clone", mapOf("address" to address.trim(), "into" to to))
        }
        state.link.addProject(worker, dir)
        added(dir)
    }

    LaunchedEffect(worker) { browse("~") }
    LaunchedEffect(path) {
        if (path != "~" && path != here?.dir) {
            kotlinx.coroutines.delay(700)
            browse(path.trim().ifEmpty { "~" }, false)
        }
    }

    Sheet(
        stringResource(R.string.add_project_title), close,
        stringResource(if (tab == "folder") R.string.add else if (busy) R.string.cloning else R.string.clone),
        !busy && (tab == "folder" && path.isNotBlank() && error.isEmpty() || tab == "clone" && address.isNotBlank()), ::confirm,
    ) {
        Segments(listOf("folder" to stringResource(R.string.folder_on, worker), "clone" to stringResource(R.string.clone)), tab) { tab = it; error = "" }
        if (tab == "folder") {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Tap(Glyph.Up, stringResource(R.string.parent)) { here?.let { browse(it.dir.trimEnd('/').substringBeforeLast('/').ifEmpty { "/" }) } }
                Field(path, { path = it }, stringResource(R.string.folder), mono = true, onDone = { browse(path.trim().ifEmpty { "~" }) })
            }
            if (error.isEmpty()) Column(Modifier.height(240.dp).verticalScroll(rememberScrollState())) {
                for (folder in here?.folders.orEmpty()) {
                    val name = folder[0].jsonPrimitive.content
                    Row(Modifier.fillMaxWidth().clickable { browse("${here!!.dir.trimEnd('/')}/$name") }.heightIn(min = 44.dp), verticalAlignment = Alignment.CenterVertically) {
                        Mark(Glyph.Folder, 18.dp, colors.mu)
                        Spacer(Modifier.width(8.dp))
                        Text(name, Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis)
                        if (folder[1].jsonPrimitive.boolean) Text("git", color = colors.ac, style = MaterialTheme.typography.bodySmall)
                    }
                }
                if (here?.folders?.isEmpty() == true) Muted(stringResource(R.string.no_folders))
            }
            if (here?.git == true) Muted(stringResource(R.string.is_git))
            if (here?.git == false) Text(stringResource(R.string.no_git_here), color = colors.wa, style = MaterialTheme.typography.bodySmall)
        } else {
            Field(address, { address = it }, stringResource(R.string.repo_address), mono = true)
            Muted(stringResource(R.string.into_folder))
            Field(into, { into = it }, stringResource(R.string.into_folder), mono = true)
        }
        if (error.isNotEmpty()) Problem(error)
    }
}

@Composable
fun AddProjectButton(state: State, modifier: Modifier = Modifier) {
    val online = state.link.workers.values.filter { it.online }.map { it.name }.sorted()
    var on by remember { mutableStateOf<String?>(null) }
    var picking by remember { mutableStateOf(false) }
    Box(modifier) {
        Primary(stringResource(R.string.add_project_title), Modifier.fillMaxWidth(), online.isNotEmpty()) {
            if (online.size == 1) on = online[0] else picking = true
        }
        DropdownMenu(picking, { picking = false }) {
            for (name in online) Choice(name) { picking = false; on = name }
        }
    }
    on?.let { worker -> AddProject(state, worker, { on = null }) { on = null } }
}
