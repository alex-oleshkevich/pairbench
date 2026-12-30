package dev.pairbench.ui

import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.platform.LocalResources
import dev.pairbench.R
import android.net.Uri
import android.app.DatePickerDialog
import android.app.TimePickerDialog
import java.util.Calendar
import android.provider.OpenableColumns
import android.util.Base64
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.pairbench.*
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

val MODES = listOf(
    Triple("ask", R.string.mode_ask, R.string.mode_ask_about),
    Triple("plan", R.string.mode_plan, R.string.mode_plan_about),
    Triple("code", R.string.mode_code, R.string.mode_code_about),
    Triple("smart", R.string.mode_smart, R.string.mode_smart_about),
    Triple("bypass", R.string.mode_bypass, R.string.mode_bypass_about),
)
private val EFFORTS = mapOf(
    "minimal" to R.string.effort_minimal, "low" to R.string.effort_low, "medium" to R.string.effort_medium,
    "high" to R.string.effort_high, "xhigh" to R.string.effort_xhigh, "max" to R.string.effort_max,
    "ultra" to R.string.effort_ultra, "persistent" to R.string.effort_persistent,
)
private const val PART = 192 * 1024

class Upload(val name: String, val image: Boolean, val size: Long, path: String = "") {
    var path by mutableStateOf(path)
    var done by mutableLongStateOf(0L)
    var error by mutableStateOf<String?>(null)
}

private data class Hint(val label: String, val about: String, val insert: String)

/** The `@word` or `/word` that ends at the cursor. */
fun typed(before: String): String {
    val word = Regex("""(?:^|\s)([@/]\S*)$""").find(before)?.groupValues?.get(1).orEmpty()
    return if (word.startsWith("/") && before.trimStart() != word) "" else word
}

@Composable
fun effortName(effort: String) = EFFORTS[effort]?.let { stringResource(it) } ?: effort

@Composable
fun tierName(tier: String) = when (tier) {
    "fast" -> stringResource(R.string.tier_fast)
    "priority" -> stringResource(R.string.tier_priority)
    else -> tier
}

@Composable
fun modelName(model: Model) =
    if (model.id == "default" && '·' in model.description) stringResource(R.string.by_default, model.description.substringBefore('·').trim()) else model.name

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun Composer(state: State, row: Row, copy: Copy, modifier: Modifier = Modifier) {
    val link = state.link
    val head = copy.head
    val meta = head?.meta
    val context = LocalContext.current
    val resources = LocalResources.current
    val worker = link.workers[row.worker]
    val draft = "draft.${row.id}"
    var field by remember(row.id, link.returned[row.id]) { mutableStateOf(state.store.get(draft).orEmpty().let { TextFieldValue(it, TextRange(it.length)) }) }
    val box = state.box(row.id)
    val files = box.files
    var names by remember(row.id) { mutableStateOf<List<String>?>(null) }
    val changing = "editing.${row.id}"
    var editing by remember(row.id) {
        mutableStateOf(runCatching { JSON.decodeFromString(Editing.serializer(), state.store.get(changing)!!) }.getOrNull())
    }
    fun edit(next: Editing?) {
        editing = next
        state.store.put(changing, next?.let { JSON.encodeToString(Editing.serializer(), it) })
    }
    val sending = box.sending
    val loading = files.any { it.path.isEmpty() && it.error == null }
    val ready = (field.text.isNotBlank() || files.any { it.path.isNotEmpty() }) && !loading && !sending

    val rewound = "rewrite.${row.id}"
    var rewriting by remember(row.id) {
        mutableStateOf(runCatching { JSON.decodeFromString(Rewrite.serializer(), state.store.get(rewound)!!) }.getOrNull())
    }
    fun rewrite(next: Rewrite?) {
        rewriting = next
        state.store.put(rewound, next?.let { JSON.encodeToString(Rewrite.serializer(), it) })
    }

    fun change(value: TextFieldValue) {
        field = value
        state.store.put(draft, value.text.ifEmpty { null })
    }

    fun set(text: String, cursor: Int = text.length) = change(TextFieldValue(text, TextRange(cursor)))

    fun bring(images: List<String>, others: List<String>) {
        for ((path, image) in images.map { it to true } + others.map { it to false }) {
            if (files.none { it.path == path }) files.add(Upload(fileName(path), image, 0, path))
        }
    }

    fun typed(value: TextFieldValue) {
        val next = state.keys.swap(row.id, context.keys(), field, value) ?: return change(value)
        val asked = head?.requests.orEmpty().filter { secretAsk(it.kind)?.fresh == true }.singleOrNull()
        val only = state.keys.shown(row.id, next.text).singleOrNull()?.key?.takeIf { next.text.trim() == mention(it.name) && !namesSecret(field.text, it.name) }
        if (asked != null && only != null && (only.site.isEmpty() || only.site == secretAsk(asked.kind)?.site)) {
            state.keys.forget(row.id, only.name)
            state.given = asked.id to only.value
            return
        }
        change(next)
        state.run { attempt { state.keys.look(row.id, next.text, row.project) } }
    }

    val focus = remember { FocusRequester() }

    fun take(text: String, images: List<String>, others: List<String>): String {
        focus.requestFocus()
        val before = editing?.before ?: rewriting?.before ?: field.text
        if (editing == null && rewriting == null) box.aside = files.toList()
        files.clear()
        set(text)
        bring(images, others)
        return before
    }

    fun giveUp() {
        if (box.sending) return
        val before = editing?.before ?: rewriting?.before.orEmpty()
        if (editing != null) link.to(row.id, Do.edited())
        edit(null)
        rewrite(null)
        files.clear()
        files.addAll(box.aside)
        box.aside = emptyList()
        set(before)
    }

    // The files of a message that is being edited do not outlive the process by themselves.
    LaunchedEffect(row.id) {
        if (!box.begun) editing?.queued?.let { bring(it.images, carried(it.context).first) }
        box.begun = true
    }

    LaunchedEffect(state.insert, row.id) {
        val wanted = state.insert?.takeIf { it.session == row.id } ?: return@LaunchedEffect
        val old = field.text
        val again = wanted.rewrite
        if (again != null) {
            if (editing != null) link.to(row.id, Do.edited())
            val before = take(wanted.text, wanted.images, wanted.files)
            edit(null)
            rewrite(again.copy(before = before))
        } else {
            if (wanted.text.isNotEmpty()) set(if (old.isBlank()) wanted.text else "${old.trimEnd()}\n\n${wanted.text}")
            bring(wanted.images, wanted.files)
        }
        state.insert = null
    }

    LaunchedEffect(row.id, link.returned[row.id]) {
        val back = "back.${row.id}"
        for (line in state.store.get(back)?.lines().orEmpty()) {
            val path = line.drop(1)
            if (files.none { it.path == path }) files.add(Upload(fileName(path), line.startsWith("i"), 0, path))
        }
        state.store.put(back, null)
    }

    val word = typed(field.text.take(field.selection.start))
    LaunchedEffect(word.startsWith("@"), row.id) {
        if (word.startsWith("@") && names == null) names = attempt { state.api.session<List<String>>(row, "files") }.getOrNull()
    }
    var terminal by remember(row.id) { mutableStateOf(false) }
    LaunchedEffect(word.startsWith("@"), row.id) {
        if (word.startsWith("@")) attempt { state.api.worker<List<Live>>(row.worker, "terminals", row.id) }.onSuccess { terminal = it.isNotEmpty() }
    }
    val goalAbout = stringResource(R.string.goal_about)
    val terminalName = stringResource(R.string.tab_terminal)
    val pullName = stringResource(R.string.pull_request)
    val sessionAbout = stringResource(R.string.session)
    val hints = if (word.isEmpty()) emptyList() else {
        val find = word.drop(1).lowercase()
        if (word.startsWith("/")) {
            (listOf(Model("goal", description = goalAbout)) + head?.agentCommands.orEmpty())
                .distinctBy { it.id }
                .filter { find in it.id.lowercase() }
                .sortedBy { listOf("goal", "compact", "clear").indexOf(it.id).let { at -> if (at < 0) 3 else at } }.take(12)
                .map { Hint("/${it.id}", it.description, "/${it.id} ") }
        } else {
            val found = names.orEmpty().filter { find in it.lowercase() }
                .sortedWith(compareBy({ !it.substringAfterLast('/').lowercase().startsWith(find) }, { it.length }))
            val own = listOfNotNull(
                Hint(terminalName, "@terminal", "@terminal ").takeIf { terminal },
                row.pull?.let { Hint(pullName, "#${it.number}", "@pr ") },
            ).filter { find in it.label.lowercase() || find in it.insert }
            own + found.take(9).map { Hint(it.substringAfterLast('/'), it, "@$it ") } +
                link.rows.values.filter { it.id != row.id && it.worker == row.worker && find in context.titled(it.title).lowercase() }.take(4)
                    .map { Hint(context.titled(it.title), sessionAbout, "@session:${it.id} ") }
        }
    }

    fun add(uris: List<Uri>) {
        for (uri in uris) state.run {
            val resolver = context.contentResolver
            var name = "file"
            var size = 0L
            resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use {
                if (it.moveToFirst()) {
                    name = it.getString(0) ?: name
                    size = it.getLong(1)
                }
            }
            name = name.replace('/', '_')
            val shown = Upload(name, resolver.getType(uri)?.startsWith("image/") == true, size)
            files.add(shown)
            val unique = "${System.currentTimeMillis().toString(36)}-$name"
            attempt {
                val stream = withContext(Dispatchers.IO) { resolver.openInputStream(uri) } ?: error(resources.getString(R.string.unreadable))
                stream.use {
                    var from = 0L
                    var path = ""
                    val part = ByteArray(PART)
                    do {
                        val count = withContext(Dispatchers.IO) {
                            var got = 0
                            while (got < PART) {
                                val more = stream.read(part, got, PART - got)
                                if (more < 0) break
                                got += more
                            }
                            got
                        }
                        if (count == 0 && from > 0) break
                        val data = Base64.encodeToString(part, 0, count, Base64.NO_WRAP)
                        path = state.api.session(row, "keep", mapOf("name" to unique, "from" to from, "data" to data))
                        from += count
                        shown.done = from
                    } while (count == PART)
                    shown.path = path
                }
            }.onFailure { shown.error = it.message }
        }
    }

    val gallery = rememberLauncherForActivityResult(ActivityResultContracts.PickMultipleVisualMedia()) { add(it) }
    val documents = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { add(it) }
    val attached = stringResource(R.string.attached_file)

    suspend fun context(text: String, kept: List<Upload>): String {
        val others = kept.filter { !it.image }.map { attached.format(it.name, it.path) }
        suspend fun asked(mention: String, name: String, about: Any) = attempt { state.api.worker<String>(row.worker, name, about) }
            .onFailure { link.problem = "$mention: ${it.message}" }.getOrNull()
        val sessions = SESSION_MENTION.findAll(text).toList().mapNotNull { asked(it.value, "history", it.groupValues[1]) }
        val named = mentions(text).mapNotNull { (mention, what) -> asked(mention, "mention", mapOf("session" to row.id, "what" to what)) }
        return (others + sessions + named).joinToString("\n\n")
    }

    val past = stringResource(R.string.time_passed)
    fun defer(second: Long) {
        val sent = field.text
        if (second * 1000 <= System.currentTimeMillis()) link.problem = past
        if (box.sending || sent.isBlank() || files.isNotEmpty() || rewriting != null || second * 1000 <= System.currentTimeMillis()) return
        box.sending = true
        state.run {
            try {
                if (!attempt { state.keys.store(row.id, sent, row.project) }.onFailure { link.problem = it.message }.getOrDefault(false)) return@run
                val said = context(sent, emptyList())
                if (state.later(row, second to if (said.isEmpty()) sent.trim() else "${sent.trim()}\n\n$said") && state.store.get(draft) == sent) {
                    state.store.put(draft, null)
                    link.reread(row.id)
                }
            } finally {
                box.sending = false
            }
        }
    }

    LaunchedEffect(row.id, link.status) { state.later(row, null) }

    var whole by rememberSaveable(row.id) { mutableStateOf(false) }
    val cold = meta?.let { cold(it, row.agent, worker, now()) }

    fun send(now: Boolean) {
        if (!ready || box.sending) return
        box.sending = true
        val written = field.text
        val text = written.trim()
        val kept = files.filter { it.path.isNotEmpty() }
        state.run {
            try {
                if (!attempt { state.keys.store(row.id, written, row.project) }.onFailure { link.problem = it.message }.getOrDefault(false)) return@run
                val goal = Regex("""^/goal\s+([\s\S]+)""").find(text)?.groupValues?.get(1)
                val old = editing
                val again = rewriting
                // The conversation goes back only now; if it cannot, the text stays where it is.
                if (again != null && copy.entries.any { it.id == again.item }) link.rewound(row.id, again.item, again.files)
                val said = (goal ?: text).trim()
                // A message taken out of the queue keeps what it had besides its text.
                val asGoal = goal ?: old?.queued?.let { q -> said.takeIf { q.goal != null && q.goal == q.text } }
                val prompt = Out.prompt(said, kept.filter { it.image }.map { it.path }, recontext(context(text, kept), old?.queued), asGoal)
                var place: Int? = null
                if (old != null) {
                    if (now) link.to(row.id, Do.unqueue(old.at, old.queued.text))
                    else {
                        // Again, as another client or a restarted worker may have let it go.
                        link.to(row.id, Do.edit(old.at, old.queued.text))
                        place = old.at
                    }
                    edit(null)
                }
                if (cold != null && !whole && again == null && !said.startsWith("/")) link.to(row.id, Do.compact)
                link.to(row.id, Do.submit(prompt, now, place))
                val before = old?.before ?: again?.before
                rewrite(null)
                state.keys.release(row.id, before.orEmpty())
                if (state.store.get(draft) == written) state.store.put(draft, before?.ifEmpty { null })
                files.clear()
                if (before != null) {
                    files.addAll(box.aside)
                    box.aside = emptyList()
                }
                link.reread(row.id)
            } finally {
                box.sending = false
            }
        }
    }

    Column(modifier.fillMaxWidth().padding(horizontal = 10.dp).padding(bottom = 10.dp), Arrangement.spacedBy(6.dp)) {
        if (hints.isNotEmpty()) Card(Modifier.heightIn(max = 260.dp)) {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                for (hint in hints) Column(
                    Modifier.fillMaxWidth().clickable {
                        val end = field.selection.start
                        val start = end - word.length
                        set(field.text.substring(0, start) + hint.insert + field.text.substring(end), start + hint.insert.length)
                    }.heightIn(min = 48.dp).padding(horizontal = 12.dp, vertical = 6.dp),
                    Arrangement.Center,
                ) {
                    Text(hint.label, style = MaterialTheme.typography.labelLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    if (hint.about.isNotEmpty()) Muted(hint.about, lines = 1)
                }
            }
        }
        val input = RoundedCornerShape(14.dp)
        Column(Modifier.fillMaxWidth().clip(input).background(colors.sf).border(1.dp, colors.ln, input).padding(6.dp)) {
            for ((at, queued) in meta?.queue.orEmpty().withIndex()) {
                Row(Modifier.padding(start = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                    Muted(mentioned(queued.text, link.rows), Modifier.weight(1f), MaterialTheme.typography.bodyMedium, 1)
                    TextButton({ link.to(row.id, Do.sendNow(at, queued.text)) }, enabled = meta?.limitHit != true) { Text(stringResource(R.string.send_now)) }
                    var menu by remember { mutableStateOf(false) }
                    Box {
                        Tap(Glyph.More, stringResource(R.string.actions_of, queued.text.take(40))) { menu = true }
                        DropdownMenu(menu, { menu = false }) {
                            Choice(stringResource(R.string.change)) {
                                menu = false
                                val before = take(queued.text, queued.images, carried(queued.context).first)
                                rewrite(null)
                                edit(Editing(at, queued, before))
                                link.to(row.id, Do.edit(at, queued.text))
                            }
                            Choice(stringResource(R.string.unqueue), color = colors.er) { menu = false; link.to(row.id, Do.unqueue(at, queued.text)) }
                        }
                    }
                }
                Rule()
            }
            if (meta?.limitHit == true && meta.queue.isNotEmpty()) Muted(stringResource(R.string.raise_limit), Modifier.padding(start = 8.dp))
            if (meta?.queuePaused == true && !meta.held && meta.queue.isNotEmpty()) {
                Note(pluralStringResource(R.plurals.queue_stopped, meta.queue.size, meta.queue.size), stringResource(R.string.resume_queue)) { link.to(row.id, Do.resumeQueue) }
            }
            if (editing != null) Note(stringResource(R.string.changing_queued), stringResource(R.string.undo), ::giveUp)
            rewriting?.let { Note(stringResource(if (it.files) R.string.changing_files else R.string.changing), stringResource(R.string.undo), ::giveUp) }
            meta?.goal?.let { Note(stringResource(R.string.goal, it), stringResource(R.string.drop)) { link.to(row.id, Do.dropGoal) } }
            meta?.switch?.let { switch ->
                val name = worker?.agents?.find { it.id == switch.agent }?.name ?: switch.agent
                Note(stringResource(R.string.next_agent, name), stringResource(R.string.undo)) { link.switchTo(row.id, row.agent) }
            }
            val now = now()
            val plan = state.planned[row.id]
            plan?.what?.takeIf { it.first > now }?.let { (second, text) ->
                Note(stringResource(R.string.planned, moment(second, now), mentioned(text, link.rows)), stringResource(R.string.undo)) {
                    state.run { if (state.later(row, 0L to "")) set(if (field.text.isBlank()) text else "${field.text.trimEnd()}\n\n$text") }
                }
            }
            plan?.problem?.let { Problem(it, Modifier.padding(start = 8.dp)) }
            for (file in files) {
                Row(Modifier.padding(start = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                    Mark(Glyph.File, 16.dp, colors.mu)
                    Spacer(Modifier.width(8.dp))
                    Text(plain(file.name), Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    when {
                        file.error != null -> Text(stringResource(R.string.not_uploaded), color = colors.er, style = MaterialTheme.typography.bodySmall)
                        file.path.isEmpty() -> Muted("${if (file.size > 0) file.done * 100 / file.size else 0} %")
                    }
                    Tap(Glyph.Close, stringResource(R.string.remove)) { files.remove(file) }
                }
                file.error?.let { Problem(it, Modifier.padding(start = 8.dp)) }
            }
            Column(Modifier.padding(horizontal = 8.dp)) { KeyChips(state, row.id, field.text, row.project) { set(it) } }
            if (cold != null && ready) Row(
                Modifier.fillMaxWidth().toggleable(!whole, role = Role.Checkbox) { whole = !it }.heightIn(min = 48.dp).padding(horizontal = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Checkbox(!whole, null)
                Column(Modifier.padding(start = 8.dp)) {
                    Text(stringResource(R.string.compact_first, Math.round(cold / 1000.0)), style = MaterialTheme.typography.bodyMedium)
                    Muted(stringResource(R.string.compact_cheaper))
                }
            }
            val style = MaterialTheme.typography.bodyLarge.copy(color = colors.ink)
            val placeholder = stringResource(R.string.write_agent)
            BasicTextField(
                field, ::typed,
                Modifier.fillMaxWidth().heightIn(max = 160.dp).padding(horizontal = 8.dp, vertical = 8.dp).focusRequester(focus).semantics { contentDescription = placeholder },
                readOnly = sending,
                textStyle = style,
                cursorBrush = SolidColor(colors.ac),
                keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences),
                decorationBox = { inner ->
                    Box {
                        if (field.text.isEmpty()) Text(placeholder, color = colors.mu, style = style)
                        inner()
                    }
                },
            )
            FlowRow(itemVerticalAlignment = Alignment.CenterVertically) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    var attaching by remember { mutableStateOf(false) }
                    Box {
                        Tap(Glyph.Clip, stringResource(R.string.attach)) { attaching = true }
                        DropdownMenu(attaching, { attaching = false }) {
                            Choice(stringResource(R.string.from_gallery)) {
                                attaching = false
                                gallery.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageAndVideo))
                            }
                            Choice(stringResource(R.string.from_files)) { attaching = false; documents.launch(arrayOf("*/*")) }
                        }
                    }
                    if (meta != null) {
                        val own = head.agentModes
                        if (own.isNotEmpty() || worker?.agents?.find { it.id == row.agent }?.ownModes != true) {
                            val label = if (own.isEmpty()) stringResource((MODES.find { it.first == meta.mode } ?: MODES[3]).second)
                            else own.find { it.id == meta.agentMode }?.name ?: stringResource(R.string.mode)
                            Drop(label, Modifier.widthIn(max = 200.dp)) { close ->
                                for (mode in own) Choice(mode.name, mode.description, mode.id == meta.agentMode) {
                                    close()
                                    link.to(row.id, Do.agentMode(mode.id))
                                }
                                if (own.isEmpty()) for ((id, name, about) in MODES) Choice(stringResource(name), stringResource(about), id == meta.mode) {
                                    close()
                                    link.to(row.id, Do.mode(id))
                                }
                            }
                        }
                        Agent(state, row, head, Modifier)
                    }
                }
                Row(Modifier.weight(1f), Arrangement.End, Alignment.CenterVertically) {
                    if (meta?.inTurn == true || meta?.held == true) {
                        Tap(Glyph.Stop, stringResource(R.string.stop), enabled = head.interrupting != true) { link.to(row.id, Do.stop) }
                        if (ready) Tap(Glyph.Play, stringResource(R.string.send_now), tint = colors.ac, enabled = meta?.limitHit != true) { send(true) }
                    }
                    val sendName = stringResource(if (meta?.inTurn == true) R.string.enqueue else R.string.send)
                    FilledIconButton(
                        { send(false) }, Modifier.size(44.dp).semantics { contentDescription = sendName },
                        enabled = ready, shape = RoundedCornerShape(12.dp),
                        colors = IconButtonDefaults.filledIconButtonColors(colors.ac, colors.on, colors.bg, colors.mu),
                    ) { Mark(Glyph.Up) }
                    SendLater(field.text.isNotBlank(), files.isNotEmpty(), rewriting == null, ::defer)
                }
            }
        }
    }
}

@Composable
private fun SendLater(written: Boolean, files: Boolean, fresh: Boolean, defer: (Long) -> Unit) {
    val can = written && fresh && !files
    var open by remember { mutableStateOf(false) }
    val context = LocalContext.current
    fun own() {
        val at = Calendar.getInstance().apply { add(Calendar.HOUR_OF_DAY, 1) }
        DatePickerDialog(context, { _, year, month, day ->
            TimePickerDialog(context, { _, hour, minute ->
                at.set(year, month, day, hour, minute, 0)
                defer(at.timeInMillis / 1000)
            }, at[Calendar.HOUR_OF_DAY], 0, true).show()
        }, at[Calendar.YEAR], at[Calendar.MONTH], at[Calendar.DAY_OF_MONTH]).show()
    }
    Box {
        Tap(Glyph.Chevron, stringResource(R.string.send_later)) { open = true }
        DropdownMenu(open, { open = false }) {
            val why = if (files) R.string.later_only_text else if (written) R.string.send_later else R.string.later_write_first
            Muted(stringResource(why), Modifier.widthIn(max = 260.dp).padding(horizontal = 12.dp, vertical = 6.dp))
            val now = System.currentTimeMillis() / 1000
            for ((label, second) in times(now)) Choice(stringResource(label), moment(second, now), enabled = can) { open = false; defer(second) }
            Choice(stringResource(R.string.own_time), enabled = can) { open = false; own() }
        }
    }
}

@Composable
private fun Note(text: String, action: String, onClick: () -> Unit) {
    Row(Modifier.padding(start = 8.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(text, Modifier.weight(1f), colors.ac, style = MaterialTheme.typography.bodySmall, maxLines = 3, overflow = TextOverflow.Ellipsis)
        TextButton(onClick) { Text(action) }
    }
}

@Composable
private fun Agent(state: State, row: Row, head: Head, modifier: Modifier) {
    val link = state.link
    val meta = head.meta
    val agents = link.workers[row.worker]?.agents.orEmpty()
    val switch = meta.switch
    val next = switch?.agent ?: row.agent
    val offered = state.models["${row.worker}\n$next"].orEmpty()
    // What the conversation knows about models is of the agent that works now, not of the one that comes next.
    val models = if (switch != null) offered else head.models.ifEmpty { offered }
    val wanted = if (switch != null) switch.model else head.currentModel ?: meta.model
    val model = models.find { it.id == (wanted ?: "default") }
    if (switch != null || head.models.isEmpty() && wanted != null) LaunchedEffect(row.worker, next) { state.models(row.worker, next) }
    fun tune(model: String?, tuning: Tuning) = link.to(row.id, Do.models(model, tuning))
    // Until the switch, the tuning is still of the agent that works now.
    val chosen = if (switch != null) switch.effort else meta.tuning.effort
    val name = model?.let { modelName(it) } ?: agents.find { it.id == next }?.name ?: next
    Drop(chosen?.let { "$name · ${effortName(it)}" } ?: name, modifier) { close ->
        if (head.models.isEmpty()) LaunchedEffect(next) { state.models(row.worker, next) }
        for (agent in agents) Choice(agent.name, if (agent.installed) null else stringResource(R.string.not_installed), agent.id == next, enabled = agent.installed) {
            if (agent.id != next) link.switchTo(row.id, agent.id)
        }
        fun think(effort: String?) {
            close()
            if (switch != null) link.switchTo(row.id, next, model?.id, effort) else tune(meta.model, meta.tuning.copy(effort = effort))
        }
        if (!model?.efforts.isNullOrEmpty()) {
            Rule()
            Muted(stringResource(R.string.reasoning), Modifier.padding(horizontal = 12.dp, vertical = 6.dp))
            Choice(stringResource(R.string.effort_usual), on = chosen == null) { think(null) }
            for (effort in model.efforts) Choice(effortName(effort), on = chosen == effort) { think(effort) }
        }
        if (models.isNotEmpty()) Rule()
        for (m in models) Choice(modelName(m), m.description, m.id == model?.id) {
            close()
            if (switch != null) link.switchTo(row.id, next, m.id, chosen?.takeIf { it in m.efforts }) else tune(m.id, meta.tuning)
        }
        if (switch != null && models.isEmpty()) {
            if ("${row.worker}\n$next" in state.unanswered) Choice(stringResource(R.string.no_models), stringResource(R.string.retry)) { state.run { state.models(row.worker, next) } }
            else Muted(stringResource(R.string.loading), Modifier.padding(horizontal = 12.dp, vertical = 6.dp))
        }
        model?.fast?.takeIf { switch == null }?.let { fast ->
            Rule()
            Choice(tierName(fast), on = meta.tuning.fast) { close(); tune(meta.model, meta.tuning.copy(fast = !meta.tuning.fast)) }
        }
        for (option in head.agentOptions.takeIf { switch == null }.orEmpty()) {
            fun choose(value: String) {
                close()
                link.to(row.id, Do.agentOption(option.id, value))
            }
            Rule()
            if (option.values.map { it.id } == listOf("true", "false")) Choice(option.name, on = option.value == "true") { choose((option.value != "true").toString()) }
            else {
                Muted(option.name, Modifier.padding(horizontal = 12.dp, vertical = 6.dp))
                for (value in option.values) Choice(value.name, on = value.id == option.value) { choose(value.id) }
            }
        }
    }
}
