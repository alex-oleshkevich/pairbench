package dev.pairbench.ui

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import dev.pairbench.*
import dev.pairbench.R
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.json.JsonElement

class Held(val vault: Vault?, val error: String, val reload: () -> Unit, val drop: (String, String) -> Unit)

@Composable
fun held(state: State): Held {
    var vault by remember { mutableStateOf<Vault?>(null) }
    var error by remember { mutableStateOf("") }
    var version by remember { mutableIntStateOf(0) }
    LaunchedEffect(version) {
        attempt { state.api.host<Vault>("vault") }.onSuccess { vault = it; error = "" }.onFailure { error = it.message.orEmpty() }
    }
    return Held(vault, error, { version++ }) { kind, name ->
        state.run {
            attempt { state.api.host<JsonElement>("drop", listOf(kind, name)) }.onSuccess { version++ }.onFailure { error = it.message.orEmpty() }
        }
    }
}

@Composable
private fun inProjects(projects: List<String>) =
    stringResource(R.string.in_projects, projects.joinToString { folderName(it) }.ifEmpty { stringResource(R.string.all_projects) })

@Composable
private fun Entry(name: String, about: String, edit: () -> Unit, remove: () -> Unit) {
    var menu by remember { mutableStateOf(false) }
    var sure by remember { mutableStateOf(false) }
    Card {
        Row(Modifier.padding(start = 14.dp, top = 8.dp, bottom = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text(name, style = MaterialTheme.typography.titleSmall)
                Muted(about)
            }
            Box {
                Tap(Glyph.More, stringResource(R.string.actions_of, name)) { menu = true }
                DropdownMenu(menu, { menu = false }) {
                    Choice(stringResource(R.string.change)) { menu = false; edit() }
                    Choice(stringResource(R.string.delete), color = colors.er) { menu = false; sure = true }
                }
            }
        }
    }
    if (sure) Sheet(name, { sure = false }, stringResource(R.string.yes_delete), onConfirm = { sure = false; remove() }) {}
}

@Composable
private fun ProjectBoxes(state: State, chosen: List<String>, change: (List<String>) -> Unit) {
    Muted(stringResource(if (chosen.isEmpty()) R.string.in_all_projects else R.string.in_chosen_projects))
    Boxes(state, chosen, change)
}

@Composable
private fun Boxes(state: State, chosen: List<String>, change: (List<String>) -> Unit) {
    val workers = state.link.workers.values
    val all = (workers.flatMap { it.projects } + chosen).distinct()
    Column {
        for (dir in all) {
            val name = workers.sortedBy { it.name }.find { dir in it.projects }?.let { projectName(dir, it.name, workers) } ?: folderName(dir)
            Tick(name, dir in chosen) { change(if (it) chosen + dir else chosen - dir) }
        }
    }
}

@Composable
fun Secrets(state: State) {
    val held = held(state)
    val vault = held.vault
    var editing by remember { mutableStateOf<String?>(null) }
    val now = now()
    val together = state.link.host.substringAfter("://").substringBefore('/').let { it.startsWith("localhost") || it.startsWith("127.0.0.1") || it.startsWith("[::1]") }
    Column(Modifier.padding(16.dp), Arrangement.spacedBy(12.dp)) {
        Primary(stringResource(R.string.add_secret), Modifier.fillMaxWidth(), vault != null) { editing = "" }
        if (together) Text(stringResource(R.string.same_machine), color = colors.wa)
        if (held.error.isNotEmpty()) Problem(held.error)
        if (vault == null) {
            if (held.error.isEmpty()) Muted(stringResource(R.string.loading))
            return@Column
        }
        if (vault.secrets.isEmpty()) Muted(stringResource(R.string.no_secrets))
        for ((name, secret) in vault.secrets) {
            val how = when {
                secret.give -> stringResource(R.string.secret_given)
                secret.sites.isEmpty() -> stringResource(R.string.secret_mcp)
                else -> stringResource(R.string.secret_put, secret.sites.joinToString())
            }
            Entry(name, "$how. ${inProjects(secret.projects)}", { editing = name }) { held.drop("secret", name) }
        }
        if (vault.uses.isNotEmpty()) {
            Text(stringResource(R.string.last_uses), style = MaterialTheme.typography.titleSmall)
            for (used in vault.uses) Column {
                Text(used.secret)
                val by = when (used.by) {
                    "agent" -> stringResource(R.string.given_to_agent)
                    "restart" -> stringResource(R.string.given_again)
                    else -> stringResource(R.string.used_for, used.by)
                }
                Muted("${used.title ?: stringResource(R.string.session_deleted)}, $by, ${ago(used.time, now)}")
            }
        }
    }
    val name = editing
    if (name != null && vault != null) SecretForm(state, name, vault) { editing = null; held.reload() }
}

@Composable
private fun SecretForm(state: State, old: String, vault: Vault, close: () -> Unit) {
    val known = vault.secrets[old]
    var name by remember { mutableStateOf(old) }
    var value by remember { mutableStateOf("") }
    var give by remember { mutableStateOf(known?.give ?: false) }
    var sites by remember { mutableStateOf(known?.sites?.joinToString().orEmpty()) }
    var header by remember { mutableStateOf(known?.header.orEmpty()) }
    var projects by remember { mutableStateOf(known?.projects.orEmpty()) }
    var error by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    val exists = stringResource(R.string.name_exists)
    val badHeader = stringResource(R.string.bad_header)
    val ready = !busy && name.isNotEmpty() && (old.isNotEmpty() || value.isNotEmpty() && name.matches(Regex("[A-Z0-9_]+")))

    Sheet(stringResource(if (old.isEmpty()) R.string.add_secret else R.string.change_secret), close, stringResource(R.string.save), ready, {
        val to = sites(sites)
        error = when {
            old.isEmpty() && name in vault.secrets -> exists
            !give && header.isNotEmpty() && !(':' in header && "{}" in header) -> badHeader
            else -> ""
        }
        if (error.isEmpty()) {
            busy = true
            val secret = mapOf("value" to value, "sites" to if (give) emptyList() else to, "header" to if (give) "" else header.trim(), "give" to give, "projects" to projects)
            state.run {
                attempt { state.api.host<JsonElement>("set_secret", listOf(name, secret)) }.onSuccess { close() }.onFailure { error = it.message.orEmpty(); busy = false }
            }
        }
    }) {
        Muted(stringResource(R.string.name_capitals))
        if (old.isEmpty()) Field(name, { name = it }, "SENTRY_TOKEN", mono = true) else Text(old, fontFamily = Mono)
        Field(
            value, { value = it }, stringResource(if (old.isEmpty()) R.string.value else R.string.value_keep), mono = true, secret = true,
            keyboard = KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrectEnabled = false),
        )
        Muted(stringResource(R.string.how_to_use))
        Radio(stringResource(R.string.host_puts), stringResource(R.string.host_puts_about), !give) { give = false }
        Radio(stringResource(R.string.agent_gets), stringResource(R.string.agent_gets_about), give) { give = true }
        if (!give) {
            Muted(stringResource(R.string.only_sites))
            Field(sites, { sites = it }, "sentry.io, api.github.com", mono = true)
            Muted(stringResource(R.string.header_if_needed))
            Field(header, { header = it }, "Authorization: Bearer {}", mono = true)
        }
        ProjectBoxes(state, projects) { projects = it }
        if (error.isNotEmpty()) Problem(error)
    }
}

@Composable
private fun aboutTool(tool: Tool): String {
    val used = usedSecrets(if (tool.url.isNotEmpty()) tool.headers else tool.env)
    val where = if (tool.url.isNotEmpty()) stringResource(R.string.through_host, android.net.Uri.parse(tool.url).host ?: tool.url) else stringResource(R.string.host_command)
    return where + if (used.isEmpty()) "" else ", " + stringResource(R.string.with_secret, used.joinToString())
}

@Composable
fun ToolsAndSkills(state: State) {
    val held = held(state)
    val vault = held.vault
    var editing by remember { mutableStateOf<Pair<String, String>?>(null) }
    Column(Modifier.padding(16.dp), Arrangement.spacedBy(12.dp)) {
        Primary(stringResource(R.string.add), Modifier.fillMaxWidth(), vault != null) { editing = "tool" to "" }
        if (held.error.isNotEmpty()) Problem(held.error)
        if (vault == null) {
            if (held.error.isEmpty()) Muted(stringResource(R.string.loading))
            return@Column
        }
        Text(stringResource(R.string.mcp_servers), style = MaterialTheme.typography.titleSmall)
        if (vault.tools.isEmpty()) Muted(stringResource(R.string.no_servers))
        for ((name, tool) in vault.tools) Entry(name, "${aboutTool(tool)}. ${if (tool.unassigned) stringResource(R.string.in_no_project) else inProjects(tool.projects)}", { editing = "tool" to name }) { held.drop("tool", name) }
        Text(stringResource(R.string.skills), style = MaterialTheme.typography.titleSmall)
        if (vault.skills.isEmpty()) Muted(stringResource(R.string.no_skills))
        for ((name, skill) in vault.skills) Entry(name, "${skill.about.removeSuffix(".")}. ${inProjects(skill.projects)}", { editing = "skill" to name }) { held.drop("skill", name) }
    }
    val (kind, old) = editing ?: return
    if (vault != null) ToolForm(state, kind, old, vault) { editing = null; held.reload() }
}

@Composable
fun ProjectServers(state: State, dir: String, held: Held) {
    val vault = held.vault
    var adding by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf("") }
    val before = remember { Mutex() }
    Muted(stringResource(R.string.host_mcp))
    if (held.error.isNotEmpty()) Problem(held.error)
    if (vault == null) {
        if (held.error.isEmpty()) Muted(stringResource(R.string.loading))
        return
    }
    if (vault.tools.isEmpty()) Muted(stringResource(R.string.no_servers))
    for ((name, tool) in vault.tools) {
        Tick(name, tool.everywhere || dir in tool.projects, if (tool.everywhere) stringResource(R.string.in_all_projects) else null, !tool.everywhere) { on ->
            state.run {
                before.withLock {
                    attempt { state.api.host<JsonElement>("assign", listOf(name, dir, on)) }.onSuccess { error = "" }.onFailure { error = it.message.orEmpty() }
                }
                held.reload()
            }
        }
    }
    if (error.isNotEmpty()) Problem(error)
    Secondary(stringResource(R.string.add_server)) { adding = true }
    if (adding) ToolForm(state, "tool", "", vault, dir) { adding = false; held.reload() }
}

private data class KeyValue(val key: String, val value: String)

@Composable
fun ToolForm(state: State, first: String, old: String, vault: Vault, project: String? = null, close: () -> Unit) {
    var kind by remember { mutableStateOf(first) }
    val tool = if (first == "tool") vault.tools[old] else null
    val skill = if (first == "skill") vault.skills[old] else null
    var name by remember { mutableStateOf(old) }
    var target by remember { mutableStateOf(tool?.url?.ifEmpty { tool.command }.orEmpty()) }
    var pairs by remember { mutableStateOf((if (tool?.url.isNullOrEmpty()) tool?.env else tool.headers).orEmpty().map { KeyValue(it.key, it.value) }) }
    var about by remember { mutableStateOf(skill?.about.orEmpty()) }
    var text by remember { mutableStateOf(skill?.text.orEmpty()) }
    var projects by remember { mutableStateOf(tool?.projects ?: skill?.projects ?: listOfNotNull(project)) }
    var only by remember { mutableStateOf(tool?.everywhere != true) }
    var wrong by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    val web = Regex("^https?://", RegexOption.IGNORE_CASE).containsMatchIn(target.trim())
    val exists = stringResource(R.string.name_exists)
    val badAddress = stringResource(R.string.address_scheme)
    val ready = !busy && name.matches(Regex("[A-Za-z0-9_-]+")) && if (kind == "tool") target.isNotBlank() else about.isNotBlank() && text.isNotBlank()
    val title = if (project != null) R.string.add_server else if (old.isEmpty()) R.string.add else if (kind == "tool") R.string.change_server else R.string.change_skill

    Sheet(stringResource(title), close, stringResource(if (old.isEmpty()) R.string.add else R.string.save), ready, {
        wrong = when {
            old.isEmpty() && name in (if (kind == "tool") vault.tools.keys else vault.skills.keys) -> exists
            kind == "tool" && !web && Regex("^\\S*://").containsMatchIn(target.trim()) -> badAddress
            else -> ""
        }
        if (wrong.isEmpty()) {
            busy = true
            val said = if (kind == "skill") mapOf("about" to about.trim(), "text" to text, "projects" to projects)
            else {
                val values = pairs.filter { it.key.isNotBlank() }.associate { it.key.trim() to it.value }
                val none = emptyMap<String, String>()
                mapOf(
                    "url" to if (web) target.trim() else "", "command" to if (web) "" else target.trim(),
                    "headers" to if (web) values else none, "env" to if (web) none else values,
                    "projects" to projects, "unassigned" to (only && projects.isEmpty()),
                )
            }
            state.run {
                attempt { state.api.host<JsonElement>("set_$kind", listOf(name, said)) }.onSuccess { close() }.onFailure { wrong = it.message.orEmpty(); busy = false }
            }
        }
    }) {
        if (old.isEmpty() && project == null) Segments(listOf("tool" to stringResource(R.string.mcp_server), "skill" to stringResource(R.string.skill)), kind) { kind = it }
        Muted(stringResource(R.string.name_latin))
        if (old.isEmpty()) Field(name, { name = it }, stringResource(R.string.name), mono = true) else Text(old, fontFamily = Mono)
        if (kind == "tool") {
            Muted(stringResource(R.string.address_or_command))
            Field(target, { target = it }, "https://mcp.sentry.dev/mcp", mono = true)
            Muted(stringResource(if (web) R.string.headers else R.string.variables))
            for ((n, pair) in pairs.withIndex()) {
                fun put(next: KeyValue) {
                    pairs = pairs.mapIndexed { i, one -> if (i == n) next else one }
                }
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Field(pair.key, { put(pair.copy(key = it)) }, if (web) "Authorization" else "TOKEN", Modifier.weight(1f), mono = true)
                    Tap(Glyph.Close, stringResource(R.string.remove_line, n + 1)) { pairs = pairs.filterIndexed { i, _ -> i != n } }
                }
                Field(pair.value, { put(pair.copy(value = it)) }, stringResource(R.string.value), mono = true)
                if (vault.secrets.isNotEmpty()) Drop(stringResource(R.string.put_secret)) { done ->
                    for (secret in vault.secrets.keys) Choice(secret) { put(pair.copy(value = pair.value + "\${secret:$secret}")); done() }
                }
            }
            TextButton({ pairs = pairs + KeyValue("", "") }) { Text(stringResource(if (web) R.string.add_header else R.string.add_variable)) }
        } else {
            Muted(stringResource(R.string.when_needed))
            Field(about, { about = it }, stringResource(R.string.when_needed))
            Muted(stringResource(R.string.skill_text))
            Field(text, { said ->
                val found = pasted(said)
                if (found == null) text = said
                else {
                    val (called, description, rest) = found
                    if (!called.isNullOrEmpty() && old.isEmpty()) name = called
                    if (!description.isNullOrEmpty()) about = description
                    text = rest
                }
            }, stringResource(R.string.skill_hint), mono = true, lines = 6, most = 12)
        }
        if (kind == "tool") {
            Muted(stringResource(R.string.projects))
            Radio(stringResource(R.string.in_all_projects), null, !only) { only = false; projects = emptyList() }
            Radio(stringResource(R.string.in_chosen_projects), if (only && projects.isEmpty()) stringResource(R.string.stays_in_pool) else null, only) { only = true }
            if (only) Boxes(state, projects) { projects = it }
        } else ProjectBoxes(state, projects) { projects = it }
        if (wrong.isNotEmpty()) Problem(wrong)
    }
}
