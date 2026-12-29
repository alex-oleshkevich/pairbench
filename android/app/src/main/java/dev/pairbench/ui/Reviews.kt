package dev.pairbench.ui

import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.pairbench.*
import dev.pairbench.R
import kotlinx.coroutines.launch
import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.decodeFromJsonElement

private val VERDICTS = listOf("comment" to R.string.verdict_comment, "approve" to R.string.verdict_approve, "request_changes" to R.string.changes_requested)

fun pullState(state: String) = when (state) { "draft" -> R.string.pull_draft; "merged" -> R.string.pull_merged; "closed" -> R.string.pull_closed; else -> R.string.pull_open }

@Composable
fun pullReview(review: String) = when (review) {
    "Approved" -> stringResource(R.string.approved)
    "Changes requested" -> stringResource(R.string.changes_requested)
    "Review required" -> stringResource(R.string.review_required)
    else -> review
}

fun outcome(name: String) = when (name) {
    "Failed" -> R.string.check_failed
    "Pending" -> R.string.check_pending
    "Passed" -> R.string.check_passed
    else -> R.string.check_skipped
}

@Composable
fun Reviews(state: State, spot: Spot, phone: Boolean) {
    val key = "reviews\n${spot.key}"
    val number = state.chosen[key]?.toLongOrNull()
    var pulls by remember { mutableStateOf<List<Brief>?>(null) }
    var listError by remember { mutableStateOf("") }
    var version by remember { mutableIntStateOf(0) }
    var pull by remember(number) { mutableStateOf<Pull?>(null) }
    var raw by remember(number) { mutableStateOf<JsonElement?>(null) }
    var files by remember(number) { mutableStateOf<List<DiffFile>?>(null) }
    var error by remember(number) { mutableStateOf("") }
    var reread by remember(number) { mutableIntStateOf(0) }
    val store = "review.${spot.key}.$number"
    var notes by remember(number) {
        mutableStateOf(runCatching { JSON.decodeFromString(ListSerializer(Note.serializer()), state.store.get(store)!!) }.getOrDefault(emptyList()))
    }
    var side by remember(number) { mutableStateOf("about") }
    var path by remember(number) { mutableStateOf<String?>(null) }
    var sending by remember(number) { mutableStateOf(false) }
    var starting by remember(number) { mutableStateOf(false) }
    val brief = pulls?.find { it.number == number }
    val uri = LocalUriHandler.current
    val gone = stringResource(R.string.pull_gone)
    val noAgent = stringResource(R.string.no_installed_agent)

    fun keep(next: List<Note>) {
        notes = next
        state.store.put(store, if (next.isEmpty()) null else JSON.encodeToString(ListSerializer(Note.serializer()), next))
    }

    LaunchedEffect(version) {
        listError = ""
        attempt { state.api.pulls<List<Brief>>(spot.worker, spot.dir, "pulls") }.onSuccess { pulls = it }.onFailure { listError = it.message.orEmpty() }
    }
    LaunchedEffect(number, version, reread) {
        if (number == null) return@LaunchedEffect
        error = ""
        attempt {
            val of = state.api.pulls<JsonElement>(spot.worker, spot.dir, "pull_of", number)
            val text = state.api.pulls<String>(spot.worker, spot.dir, "pull_diff", number)
            raw = of
            pull = if (of is JsonNull) null else JSON.decodeFromJsonElement<Pull>(of)
            files = diff(text)
            if (of is JsonNull) error = gone
        }.onFailure { error = it.message.orEmpty() }
    }

    val task = stringResource(R.string.review_task)
    Frame(
        state, spot, R.string.reviews, phone, number != null, { state.chosen.remove(key) },
        tools = { Tap(Glyph.Reload, stringResource(R.string.refresh)) { version++ } },
        list = {
            if (listError.isNotEmpty()) Problem(listError, Modifier.padding(16.dp))
            if (pulls?.isEmpty() == true) Muted(stringResource(R.string.no_pulls), Modifier.padding(16.dp))
            if (pulls == null && listError.isEmpty()) Muted(stringResource(R.string.loading), Modifier.padding(16.dp))
            for ((name, draft) in listOf(R.string.open_pulls to false, R.string.draft_pulls to true)) {
                val of = pulls.orEmpty().filter { it.draft == draft }
                if (of.isNotEmpty()) Heading(stringResource(name))
                for (p in of) ListLine(p.title, p.number == number, "${p.number}") { state.chosen[key] = "${p.number}" }
            }
        },
        bar = {
            Muted("PR $number" + (brief?.let { ", ${it.author}" } ?: ""), Modifier.weight(1f), lines = 1)
            val url = pull?.url?.ifEmpty { null } ?: brief?.url?.ifEmpty { null }
            if (url != null) Tap(Glyph.External, stringResource(R.string.open_site)) { runCatching { uri.openUri(url) } }
            TextButton({
                val title = pull?.title ?: brief!!.title
                starting = true
                state.run {
                    try {
                        startSession(state, spot, Out.prompt(task.format(number, title, number, url.orEmpty())), noAgent)
                    } finally {
                        starting = false
                    }
                }
            }, enabled = !starting && spot.online && (pull != null || brief != null)) { Text(stringResource(if (starting) R.string.creating else R.string.give_agent)) }
        },
    ) {
        val of = pull
        if (number == null) Centered(stringResource(R.string.choose_pull))
        else {
            if (error.isNotEmpty()) Box(Modifier.padding(12.dp)) { Failure(error) { reread++ } }
            if (of == null) {
                if (error.isEmpty()) Centered(stringResource(R.string.loading))
            } else {
                Segments(listOf("about" to stringResource(R.string.about_pull), "diff" to stringResource(R.string.diff_side)), side, Modifier.padding(12.dp, 8.dp)) { side = it }
                Box(Modifier.weight(1f)) {
                    if (side == "about") Body {
                        Text(of.title, style = MaterialTheme.typography.titleMedium)
                        val review = pullReview(of.review)
                        Muted(listOf(stringResource(pullState(of.state)), "${of.head} → ${of.base}", review).filter { it.isNotEmpty() }.joinToString(", "))
                        Description(state, of.body, null)
                        if (of.conflicts) Problem(stringResource(R.string.conflicts, of.base))
                        if (of.checks.isNotEmpty()) {
                            Text(stringResource(R.string.checks), style = MaterialTheme.typography.titleSmall)
                            Card {
                                for (check in of.checks) Row(Modifier.heightIn(min = 40.dp).padding(horizontal = 14.dp), verticalAlignment = Alignment.CenterVertically) {
                                    Text(check.name, Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis)
                                    Text(stringResource(outcome(check.outcome)), color = if (check.outcome == "Failed") colors.er else colors.mu, style = MaterialTheme.typography.bodySmall)
                                }
                            }
                        }
                        Text(stringResource(R.string.remarks), style = MaterialTheme.typography.titleSmall)
                        if (of.remarks.isEmpty()) Muted(stringResource(R.string.no_remarks))
                        for (remark in of.remarks) RemarkCard(remark, null, false) { text, resolve ->
                            val thread = remark.thread!!
                            val about = mapOf("pull" to raw, "thread" to mapOf("id" to thread.id, "resolvable" to thread.resolvable), "text" to text, "resolve" to resolve)
                            attempt { state.api.pulls<JsonElement>(spot.worker, spot.dir, "reply", about) }.also { if (it.isSuccess) reread++ }.map {}
                        }
                    } else files?.let { found ->
                        Column {
                            Changed(found, emptyList(), path, { path = it }, { file, range, text ->
                                note(file.path, file.lines, range, text)?.let { keep(notes + it) }
                            }, notes, { keep(notes - it) }, R.string.add)
                        }
                    }
                }
                Primary(
                    if (notes.isEmpty()) stringResource(R.string.send_review) else pluralStringResource(R.plurals.send_notes, notes.size, notes.size),
                    Modifier.fillMaxWidth().padding(12.dp, 6.dp),
                ) { sending = true }
            }
        }
    }
    val of = pull
    if (sending && of != null) Verdict(of.number, notes, { keep(notes - it) }, { sending = false }) { verdict, text ->
        val sent = notes
        attempt { state.api.pulls<JsonElement>(spot.worker, spot.dir, "submit", mapOf("pull" to raw, "review" to review(verdict, text, sent))) }
            .onSuccess {
                // A note left while it was being sent stays.
                keep(notes - sent.toSet())
                sending = false
                reread++
            }.map {}
    }
}

@Composable
private fun Verdict(number: Long, notes: List<Note>, drop: (Note) -> Unit, close: () -> Unit, send: suspend (String, String) -> Result<Unit>) {
    var verdict by remember { mutableStateOf("comment") }
    var text by held("review.$number")
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf("") }
    val scope = rememberCoroutineScope()
    Sheet(
        stringResource(R.string.send_review_to, number), close, stringResource(if (busy) R.string.sending_review else R.string.send),
        !busy && (verdict == "approve" || text.isNotBlank() || notes.isNotEmpty()),
        {
            busy = true
            error = ""
            scope.launch { send(verdict, text).onSuccess { text = "" }.onFailure { error = it.message.orEmpty() }; busy = false }
        },
    ) {
        Muted(stringResource(R.string.verdict))
        for ((id, name) in VERDICTS) Radio(stringResource(name), null, verdict == id) { verdict = id }
        Field(text, { text = it }, stringResource(R.string.review_text), lines = 4)
        for (note in notes) Row(verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Muted("${note.path}:${if (note.from == note.to) "${note.from}" else "${note.from}-${note.to}"}")
                Text(note.text, style = MaterialTheme.typography.bodyMedium)
            }
            Tap(Glyph.Close, stringResource(R.string.remove)) { drop(note) }
        }
        if (error.isNotEmpty()) Problem(error)
    }
}
