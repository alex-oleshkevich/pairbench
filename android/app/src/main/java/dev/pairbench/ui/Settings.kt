package dev.pairbench.ui

import androidx.compose.ui.text.style.TextOverflow
import android.os.Build
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.pairbench.*
import dev.pairbench.R
import kotlinx.coroutines.delay
import kotlinx.serialization.json.JsonElement

private val SECTIONS = listOf(
    "general" to R.string.general, "devices" to R.string.devices, "workers" to R.string.workers,
    "projects" to R.string.projects, "tools" to R.string.tools, "secrets" to R.string.secrets, "about" to R.string.about,
)

@Composable
fun Settings(state: State, back: () -> Unit, modifier: Modifier = Modifier) {
    val section = SECTIONS.find { it.first == state.settings }
    var leaving by remember { mutableStateOf(false) }
    Column(modifier.fillMaxSize()) {
        Header(stringResource(section?.second ?: R.string.settings), back)
        Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()), horizontalAlignment = Alignment.CenterHorizontally) {
            Column(Modifier.widthIn(max = 640.dp).fillMaxWidth()) {
                when (section?.first) {
                    "general" -> General(state)
                    "devices" -> Devices(state)
                    "workers" -> Workers(state)
                    "projects" -> Projects(state)
                    "tools" -> ToolsAndSkills(state)
                    "secrets" -> Secrets(state)
                    "about" -> Column(Modifier.padding(16.dp), Arrangement.spacedBy(8.dp)) {
                        Text(stringResource(R.string.about_text))
                        if (state.link.version.isNotEmpty()) Muted(stringResource(R.string.version, state.link.version))
                    }
                    else -> {
                        Rule()
                        for ((id, name) in SECTIONS) {
                            Row(Modifier.fillMaxWidth().clickable { state.settings = id }.heightIn(min = 60.dp).padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
                                Column(Modifier.weight(1f)) {
                                    Text(stringResource(name), style = MaterialTheme.typography.bodyLarge)
                                    if (id == "workers") Muted(state.link.workers.values.joinToString { it.name })
                                }
                                Mark(Glyph.Right, 16.dp, colors.mu)
                            }
                            Rule()
                        }
                        Muted(state.link.host, Modifier.padding(16.dp, 12.dp))
                        Secondary(stringResource(R.string.leave), Modifier.fillMaxWidth().padding(16.dp), color = colors.er) { leaving = true }
                    }
                }
            }
        }
    }
    if (leaving) Sheet(stringResource(R.string.leave), { leaving = false }, stringResource(R.string.leave_confirm), onConfirm = {
        leaving = false
        state.background(false)
        state.settings = null
        state.link.leave()
    }) { Text(stringResource(R.string.leave_text)) }
}

@Composable
private fun General(state: State) {
    Column(Modifier.padding(16.dp), Arrangement.spacedBy(12.dp)) {
        Text(stringResource(R.string.theme), style = MaterialTheme.typography.titleSmall)
        Segments(
            listOf("" to stringResource(R.string.theme_system), "light" to stringResource(R.string.theme_light), "dark" to stringResource(R.string.theme_dark)),
            state.theme,
        ) { state.theme(it) }
        Rule()
        val permission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {}
        if (state.woken) {
            Muted(stringResource(R.string.notices_come))
        } else {
            Toggle(stringResource(R.string.keep_connection), state.background) {
                if (it && Build.VERSION.SDK_INT >= 33) permission.launch(android.Manifest.permission.POST_NOTIFICATIONS)
                state.background(it)
            }
            Muted(stringResource(R.string.keep_connection_about))
        }
    }
}

@Composable
private fun keys(state: State, kind: String, version: Int): Pair<List<DeviceKey>?, String> {
    var keys by remember { mutableStateOf<List<DeviceKey>?>(null) }
    var error by remember { mutableStateOf("") }
    LaunchedEffect(version, state.link.status) {
        attempt { state.api.host<List<DeviceKey>>("keys") }.onSuccess { all -> keys = all.filter { it.kind == kind }; error = "" }.onFailure { error = it.message.orEmpty() }
    }
    return keys to error
}

@Composable
private fun Revoke(state: State, key: DeviceKey, name: String, done: () -> Unit) {
    var sure by remember { mutableStateOf(false) }
    TextButton({ sure = true }) { Text(stringResource(R.string.revoke), color = colors.er) }
    if (sure) Sheet(stringResource(R.string.revoke_title, name), { sure = false }, stringResource(R.string.revoke), onConfirm = {
        sure = false
        state.run {
            state.api.host<JsonElement>("revoke", key.id)
            done()
        }
    }) { Text(stringResource(R.string.revoke_text)) }
}

@Composable
private fun Devices(state: State) {
    var version by remember { mutableIntStateOf(0) }
    var adding by remember { mutableStateOf(false) }
    val (keys, error) = keys(state, "client", version)
    val now = now()
    Column(Modifier.padding(16.dp), Arrangement.spacedBy(12.dp)) {
        Primary(stringResource(R.string.connect_device), Modifier.fillMaxWidth()) { adding = true }
        if (error.isNotEmpty()) Problem(error)
        if (keys == null && error.isEmpty()) Muted(stringResource(R.string.loading))
        if (keys?.isEmpty() == true) Muted(stringResource(R.string.no_devices_paired))
        if (!keys.isNullOrEmpty()) Card {
            for ((i, key) in keys.withIndex()) {
                if (i > 0) Rule()
                Row(Modifier.heightIn(min = 60.dp).padding(start = 14.dp), verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f)) {
                        Text(key.name, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        val seen = ago(key.seen, now)
                        Muted(
                            when {
                                key.own -> stringResource(R.string.this_device)
                                now - key.seen < 60 -> stringResource(R.string.online_now)
                                else -> stringResource(R.string.seen, seen)
                            },
                        )
                    }
                    Revoke(state, key, key.name) { version++ }
                }
            }
        }
    }
    if (adding) Connect(state, "client") { adding = false; version++ }
}

@Composable
private fun Workers(state: State) {
    var version by remember { mutableIntStateOf(0) }
    var adding by remember { mutableStateOf(false) }
    val (keys, error) = keys(state, "worker", version)
    val names = (state.link.workers.keys + keys.orEmpty().map { it.name }).distinct().sorted()
    val now = now()
    Column(Modifier.padding(16.dp), Arrangement.spacedBy(12.dp)) {
        Primary(stringResource(R.string.connect_worker), Modifier.fillMaxWidth()) { adding = true }
        if (error.isNotEmpty()) Problem(error)
        if (names.isEmpty()) Muted(stringResource(R.string.no_workers))
        for (name in names) key(name) {
            Card {
            val worker = state.link.workers[name]
            val own = keys.orEmpty().filter { it.name == name }
            Row(Modifier.padding(start = 14.dp, top = 8.dp, bottom = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text(name, style = MaterialTheme.typography.titleSmall)
                    val status = when {
                        worker?.online == true -> stringResource(R.string.online)
                        own.isNotEmpty() -> stringResource(R.string.offline_since, ago(own[0].seen, now))
                        else -> stringResource(R.string.offline)
                    }
                    Text(status, color = if (worker?.online == true) colors.mu else colors.wa, style = MaterialTheme.typography.bodySmall)
                    worker?.agents?.forEach { Muted(it.name + ": " + stringResource(if (it.installed) R.string.installed else R.string.not_installed)) }
                }
            }
            RemoveWorker(state, name, own, worker?.online == true) { version++ }
            }
            if (state.link.workers[name]?.online == true) Trees(state, name)
        }
    }
    if (adding) Connect(state, "worker") { adding = false; version++ }
}

@Composable
private fun RemoveWorker(state: State, name: String, keys: List<DeviceKey>, online: Boolean, done: () -> Unit) {
    var sure by remember { mutableStateOf(false) }
    TextButton({ sure = true }, Modifier.padding(horizontal = 4.dp)) { Text(stringResource(R.string.remove), color = colors.er) }
    if (sure) Sheet(stringResource(R.string.forget_title, name), { sure = false }, stringResource(R.string.remove), onConfirm = {
        sure = false
        state.run {
            for (key in keys) state.api.host<JsonElement>("revoke", key.id)
            // The host drops a worker only once its link is down.
            var tries = 0
            while (online && state.link.workers[name]?.online == true && tries++ < 50) delay(100)
            state.api.host<JsonElement>("forget", name)
            state.link.workers.remove(name)
            done()
        }
    }) { Text(stringResource(R.string.forget_text)) }
}

@Composable
private fun Connect(state: State, kind: String, close: () -> Unit) {
    var offer by remember { mutableStateOf<Offer?>(null) }
    var error by remember { mutableStateOf("") }
    val context = LocalContext.current
    LaunchedEffect(kind) {
        attempt { state.api.host<Offer>("offer", kind) }.onSuccess { offer = it }.onFailure { error = it.message.orEmpty() }
    }
    val got = offer
    val left by produceState(0L, got) {
        while (got != null) {
            value = maxOf(0, got.until - System.currentTimeMillis() / 1000)
            delay(1000)
        }
    }
    val port = got?.let { local(it.url)?.port }
    val open = port?.let { "tailscale serve --bg $it\n./install.sh -- --name-as ${stringResource(R.string.machine_name)}" }
    val command = got?.let { "pairbench worker --host ${it.url.replaceFirst("http", "ws")} --code ${it.code}" }
    var known by remember { mutableStateOf<Set<String>?>(null) }
    var joined by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(kind) {
        while (true) {
            attempt { state.api.host<List<DeviceKey>>("keys") }.onSuccess { all ->
                val mine = all.filter { it.kind == kind }
                val before = known
                if (before == null) known = mine.map { it.id }.toSet() else mine.find { it.id !in before }?.let { joined = it.name }
            }
            delay(3000)
        }
    }
    Sheet(
        stringResource(if (kind == "client") R.string.connect_device else R.string.connect_worker), close,
        stringResource(if (kind == "client" && open == null) R.string.copy_link else R.string.copy), got != null,
        { context.copy(open ?: if (kind == "client") got!!.link else command!!) },
    ) {
        if (error.isNotEmpty()) Problem(error)
        if (got == null && error.isEmpty()) Muted(stringResource(R.string.loading))
        joined?.let { Text(stringResource(R.string.joined, it), color = colors.ac) }
        if (got != null && joined == null) {
            if (open != null) {
                Text(stringResource(R.string.only_here))
                SelectionContainer { Text(open, fontFamily = Mono, fontSize = 13.sp) }
                if (kind == "client") {
                    Muted(stringResource(R.string.pin_here))
                    Text(got.pin.chunked(3).joinToString(" "), Modifier.fillMaxWidth(), colors.ink, fontFamily = Mono, fontSize = 32.sp, textAlign = TextAlign.Center)
                }
            } else if (kind == "client") {
                Muted(stringResource(R.string.enter_pin))
                Text(got.pin.chunked(3).joinToString(" "), Modifier.fillMaxWidth(), colors.ink, fontFamily = Mono, fontSize = 32.sp, textAlign = TextAlign.Center)
                SelectionContainer { Text(got.link, fontFamily = Mono, fontSize = 13.sp) }
            } else {
                Muted(stringResource(R.string.install_first))
                SelectionContainer { Text(command!!, fontFamily = Mono, fontSize = 13.sp) }
            }
            if (open == null || kind == "client") Muted(stringResource(R.string.code_valid, "%d:%02d".format(left / 60, left % 60)))
        }
    }
}
