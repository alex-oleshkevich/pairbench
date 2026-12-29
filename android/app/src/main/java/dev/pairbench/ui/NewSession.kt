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
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.pairbench.*
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.boolean

@Composable
fun NewSession(state: State, back: (() -> Unit)? = null, modifier: Modifier = Modifier) {
    val link = state.link
    val last = remember { state.store.get("dir").orEmpty() }
    var chosenWorker by rememberSaveable { mutableStateOf("") }
    var chosenAgent by rememberSaveable { mutableStateOf("") }
    var picked by rememberSaveable { mutableStateOf(last) }
    var mode by rememberSaveable { mutableStateOf("smart") }
    var worktree by rememberSaveable { mutableStateOf(state.store.get("worktree") != "false") }
    var text by rememberSaveable { mutableStateOf(state.store.get("new").orEmpty()) }
    var error by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var adding by remember { mutableStateOf(false) }
    var importing by remember { mutableStateOf(false) }
    var more by rememberSaveable { mutableStateOf(emptyList<String>()) }

    val workers = link.workers.values.sortedBy { it.name }
    val worker = link.workers[chosenWorker]
        ?: workers.find { it.online && last in it.projects } ?: workers.find { it.online } ?: workers.firstOrNull()
    val dir = picked.ifEmpty { worker?.projects?.firstOrNull().orEmpty() }
    val dirs = (worker?.projects.orEmpty() + listOfNotNull(dir.ifEmpty { null })).distinct()
    val others = worker?.projects.orEmpty().filter { it != dir }
    val extra = others.filter { it in more }
    val installed = worker?.agents.orEmpty().filter { it.installed }
    val agent = installed.find { it.id == chosenAgent } ?: installed.find { it.id == "claude" } ?: installed.firstOrNull()

    fun start() {
        if (worker == null || agent == null) return
        busy = true
        error = ""
        val sent = text
        state.store.put("dir", dir)
        state.run {
            attempt { link.create(worker.name, Out.newSession(dir, agent.id, mode, worktree, extra), Out.prompt(sent)) }
                .onSuccess {
                    state.store.put("new", null)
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
                        close()
                    }
                }
                Pick(stringResource(R.string.worker), worker.name) { close ->
                    for (w in workers) Choice(w.name, if (w.online) null else stringResource(R.string.offline), w.name == worker.name) {
                        if (dir !in w.projects) picked = ""
                        chosenWorker = w.name
                        close()
                    }
                }
                val modes = MODES.filter { it.first != "code" }
                Pick(stringResource(R.string.mode), stringResource(modes.find { it.first == mode }!!.second), if (mode == "bypass") colors.er else colors.ink) { close ->
                    for ((id, name, about) in modes) Choice(stringResource(name), stringResource(about), id == mode, if (id == "bypass") colors.er else colors.ink) {
                        mode = id
                        close()
                    }
                }
                Row(Modifier.fillMaxWidth().clickable { worktree = !worktree; state.store.put("worktree", worktree.toString()) }.heightIn(min = 56.dp).padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(stringResource(R.string.worktree), Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge)
                    Switch(worktree, null)
                }
                Rule()
                if (dir.isNotEmpty() && worker.online) Secondary(stringResource(R.string.continue_talk), Modifier.fillMaxWidth().padding(16.dp, 12.dp)) { importing = true }
                if (!worker.online) Text(stringResource(R.string.worker_offline, worker.name), Modifier.padding(16.dp), colors.wa)
                if (error.isNotEmpty()) Problem(error, Modifier.padding(16.dp))
            }
        }
        Column(Modifier.widthIn(max = 640.dp).fillMaxWidth().align(Alignment.CenterHorizontally).padding(12.dp), Arrangement.spacedBy(8.dp)) {
            Field(text, { text = it; state.store.put("new", it.ifEmpty { null }) }, stringResource(R.string.task), lines = 4, keyboard = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences))
            Primary(stringResource(if (busy) R.string.creating else R.string.start), Modifier.fillMaxWidth(), !busy && text.isNotBlank() && dir.isNotEmpty() && agent != null, ::start)
        }
    }
    if (importing && worker != null) ImportTalks(state, worker.name, dir) { importing = false }
    if (adding && worker != null) AddProject(state, worker.name, { picked = it; adding = false }) { adding = false }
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
private fun AddProject(state: State, worker: String, added: (String) -> Unit, close: () -> Unit) {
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

    fun browse(to: String) = go {
        val found = state.api.worker<Folders>(worker, "folders", to)
        here = found
        path = found.dir
    }

    fun confirm() = go {
        if (tab == "folder") added(state.api.worker<Folders>(worker, "folders", path.trim().ifEmpty { "~" }).dir)
        else {
            var to = into.trim()
            if (to == "~" || to.startsWith("~/")) to = state.api.worker<Folders>(worker, "folders", "~").dir + to.drop(1)
            added(state.api.worker<String>(worker, "clone", mapOf("address" to address.trim(), "into" to to)))
        }
    }

    LaunchedEffect(worker) { browse("~") }

    Sheet(
        stringResource(R.string.add_project_title), close,
        stringResource(if (tab == "folder") R.string.add else if (busy) R.string.cloning else R.string.clone),
        !busy && (tab == "folder" && here != null || tab == "clone" && address.isNotBlank()), ::confirm,
    ) {
        Segments(listOf("folder" to stringResource(R.string.folder_on, worker), "clone" to stringResource(R.string.clone)), tab) { tab = it; error = "" }
        if (tab == "folder") {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Tap(Glyph.Up, stringResource(R.string.parent)) { here?.let { browse(it.dir.trimEnd('/').substringBeforeLast('/').ifEmpty { "/" }) } }
                Field(path, { path = it }, stringResource(R.string.folder), mono = true, onDone = { browse(path.trim().ifEmpty { "~" }) })
            }
            Column(Modifier.height(240.dp).verticalScroll(rememberScrollState())) {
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
        } else {
            Field(address, { address = it }, stringResource(R.string.repo_address), mono = true)
            Muted(stringResource(R.string.into_folder))
            Field(into, { into = it }, stringResource(R.string.into_folder), mono = true)
        }
        if (error.isNotEmpty()) Problem(error)
    }
}
