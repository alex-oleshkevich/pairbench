package dev.pairbench.ui

import android.net.Uri
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import dev.pairbench.*
import dev.pairbench.R

@Composable
fun Docs(state: State, spot: Spot, phone: Boolean) {
    val context = LocalContext.current
    val key = "docs\n${spot.key}"
    val path = state.chosen[key]
    var paths by remember { mutableStateOf<List<String>?>(null) }
    var listError by remember { mutableStateOf("") }
    var version by remember { mutableIntStateOf(0) }
    var doc by remember(path) { mutableStateOf<String?>(null) }
    var error by remember(path) { mutableStateOf("") }
    var reread by remember(path) { mutableIntStateOf(0) }
    var query by remember { mutableStateOf("") }
    val closed = remember { mutableStateMapOf<String, Boolean>() }
    val off = state.sources[spot.key]?.let { it.docs == null } == true
    val found = remember(paths, query) {
        val words = query.lowercase().split(Regex("\\s+")).filter { it.isNotEmpty() }
        paths.orEmpty().filter { p -> words.all { it in p.lowercase() } }
    }
    val root = remember(found) { tree(found) }

    LaunchedEffect(version, off) {
        listError = ""
        if (off) return@LaunchedEffect
        attempt { state.api.project<List<String>>(spot.worker, spot.dir, "docs") }.onSuccess { paths = it }.onFailure { listError = it.message.orEmpty() }
    }
    LaunchedEffect(path, version, reread) {
        if (path == null) return@LaunchedEffect
        error = ""
        attempt { state.api.project<String>(spot.worker, spot.dir, mapOf("doc" to path)) }.onSuccess { doc = it }.onFailure { error = it.message.orEmpty() }
    }

    @Composable
    fun folder(of: Folder, under: String, depth: Int) {
        for ((name, inner) in of.folders) {
            val at = "$under$name/"
            val shut = closed[at] == true
            ListLine(name, false, indent = depth, lead = { Mark(if (shut) Glyph.Right else Glyph.Chevron, 16.dp, colors.mu); Spacer(Modifier.width(8.dp)) }) { closed[at] = !shut }
            if (!shut) folder(inner, at, depth + 1)
        }
        for (file in of.files) ListLine(folderName(file), file == path, indent = depth, lead = { Mark(Glyph.File, 16.dp, colors.mu); Spacer(Modifier.width(8.dp)) }) { state.chosen[key] = file }
    }

    Frame(
        state, spot, R.string.docs, phone, path != null, { state.chosen.remove(key) },
        tools = { Tap(Glyph.Reload, stringResource(R.string.refresh)) { version++ } },
        list = {
            if (off) {
                Muted(stringResource(R.string.docs_off), Modifier.padding(16.dp))
                TextButton({ state.settings = "projects" }) { Text(stringResource(R.string.set_up)) }
            } else {
                if (listError.isNotEmpty()) Problem(listError, Modifier.padding(16.dp))
                if (!paths.isNullOrEmpty()) Field(query, { query = it }, stringResource(R.string.find_doc), Modifier.padding(12.dp, 8.dp))
                val note = when {
                    paths?.isEmpty() == true -> R.string.no_docs
                    paths != null && found.isEmpty() -> R.string.nothing_found
                    paths == null && listError.isEmpty() -> R.string.loading
                    else -> null
                }
                if (note != null) Muted(stringResource(note), Modifier.padding(16.dp))
                folder(root, "", 0)
            }
        },
        bar = {
            Muted(path.orEmpty(), Modifier.weight(1f), lines = 1)
            TextButton({
                val draft = state.store.get("new").orEmpty()
                state.store.put("new", draft + (if (draft.isNotEmpty() && !draft.last().isWhitespace()) " " else "") + "@$path ")
                state.store.put("dir", spot.dir)
                state.store.put("worker", spot.worker)
                state.open(null)
                state.creating = true
            }) { Text(stringResource(R.string.ask_agent)) }
        },
    ) {
        if (path == null) Centered(stringResource(R.string.choose_doc))
        else key(path) {
            Body {
                val text = doc
                when {
                    error.isNotEmpty() -> Failure(error) { reread++ }
                    text == null -> Muted(stringResource(R.string.loading))
                    text.isBlank() -> Muted(stringResource(R.string.empty_file))
                    else -> Markdown(unpictured(text) { picture(it).text(context) }, { to, _ ->
                        val name = Uri.decode(to.replace(Regex("[#?].*$"), ""))
                        if (name.endsWith(".md", true)) state.chosen[key] = target(path, name)
                    })
                }
            }
        }
    }
}
