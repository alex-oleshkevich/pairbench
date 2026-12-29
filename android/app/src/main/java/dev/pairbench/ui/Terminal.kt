package dev.pairbench.ui

import androidx.compose.ui.platform.LocalResources
import android.graphics.Paint
import android.graphics.Typeface
import android.util.Base64
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.rememberScrollableState
import androidx.compose.foundation.gestures.scrollable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.drawscope.drawIntoCanvas
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.input.key.*
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.pairbench.edited
import dev.pairbench.*
import dev.pairbench.R
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.contentOrNull
import java.util.UUID

private const val SENTINEL = "  "

private data class Named(val id: String, val command: String?, val name: String)

@Composable
fun Terminals(state: State, row: Row, modifier: Modifier = Modifier) {
    var tabs by remember(row.id) { mutableStateOf(emptyList<Named>()) }
    var active by remember(row.id) { mutableStateOf("") }
    var loaded by remember(row.id) { mutableStateOf(false) }
    var failed by remember(row.id) { mutableStateOf("") }
    var project by remember(row.id) { mutableStateOf<Project?>(null) }
    var asked by remember(row.id) { mutableStateOf<Pair<String, String>?>(null) }
    var tries by remember(row.id) { mutableIntStateOf(0) }
    val terminal = stringResource(R.string.terminal_number)

    fun shell() = generateSequence(1) { it + 1 }.map { terminal.format(it) }.first { name -> tabs.none { it.name == name } }
    fun add(command: String?) {
        val made = Named(UUID.randomUUID().toString(), command, command ?: shell())
        tabs = tabs + made
        active = made.id
    }

    LaunchedEffect(row.id, tries) {
        attempt { state.api.worker<List<Live>>(row.worker, "terminals", row.id) }
            .onSuccess { live ->
                tabs = emptyList()
                for (t in live) tabs = tabs + Named(t.id, t.command, t.command ?: shell())
                if (tabs.isEmpty()) add(null) else active = tabs[0].id
                loaded = true
                failed = ""
            }
            .onFailure { failed = it.message.orEmpty() }
        attempt { state.api.worker<Project>(row.worker, "project", row.project) }.onSuccess { project = it }
    }

    Column(modifier.fillMaxSize()) {
        val buttons = project?.about?.buttons.orEmpty()
        if (buttons.isNotEmpty()) Row(Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = 8.dp), Arrangement.spacedBy(8.dp)) {
            for ((name, command) in buttons) OutlinedButton({ if (project?.trusted == true) add(command) else asked = name to command }, enabled = loaded) { Text(name) }
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            Row(Modifier.weight(1f).horizontalScroll(rememberScrollState())) {
                for (tab in tabs) {
                    Row(Modifier.background(if (tab.id == active) colors.hv else Color.Transparent).clickable { active = tab.id }.heightIn(min = 44.dp), verticalAlignment = Alignment.CenterVertically) {
                        Text(tab.name, Modifier.widthIn(max = 160.dp).padding(start = 12.dp), maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.labelMedium)
                        Tap(Glyph.Close, stringResource(R.string.close_name, tab.name), tint = colors.mu) {
                            state.run {
                                // Opening a command that has ended would run it once more.
                                if (state.api.worker<List<Live>>(row.worker, "terminals", row.id).any { it.id == tab.id }) {
                                    val side = Side(state.scope, state.client, state.link, row.worker, {
                                        send(obj("open" to obj("session" to row.id, "id" to tab.id, "command" to tab.command, "columns" to 80, "rows" to 24)))
                                        send(JsonPrimitive("close"))
                                    }, { _, _ -> })
                                    side.connect()
                                    kotlinx.coroutines.delay(1500)
                                    side.close()
                                }
                            }
                            tabs = tabs - tab
                            if (active == tab.id) active = tabs.lastOrNull()?.id.orEmpty()
                        }
                    }
                }
            }
            Tap(Glyph.Plus, stringResource(R.string.new_terminal), enabled = loaded) { add(null) }
        }
        Rule()
        if (failed.isNotEmpty()) Row(Modifier.padding(12.dp), verticalAlignment = Alignment.CenterVertically) {
            Problem(failed, Modifier.weight(1f))
            TextButton({ tries++ }) { Text(stringResource(R.string.retry)) }
        }
        val tab = tabs.find { it.id == active }
        if (tab == null) Centered(stringResource(R.string.no_terminals), Modifier.weight(1f))
        else key(tab.id) {
            TermView(state, row, tab.id, tab.command, Modifier.weight(1f)) {
                val at = tabs.indexOf(tab)
                val made = tab.copy(id = UUID.randomUUID().toString())
                tabs = tabs.toMutableList().also { it[at] = made }
                active = made.id
            }
        }
    }
    asked?.let { (name, command) ->
        Sheet(stringResource(R.string.trust_title), { asked = null }, stringResource(R.string.trust_run), onConfirm = {
            state.run {
                state.api.worker<JsonElement>(row.worker, "trust", listOf(row.project, true))
                project = project?.copy(trusted = true)
                asked = null
                add(command)
            }
        }) {
            Text(stringResource(R.string.trust_text, name))
            Text(plain(command), fontFamily = Mono, fontSize = 13.sp)
        }
    }
}

@Composable
private fun TermView(state: State, row: Row, id: String, command: String?, modifier: Modifier, again: () -> Unit) {
    var version by remember { mutableIntStateOf(0) }
    var ended by remember { mutableStateOf<String?>(null) }
    val replaying = remember { booleanArrayOf(false) }
    var ctrl by remember { mutableStateOf(false) }
    var scroll by remember { mutableFloatStateOf(0f) }
    var side by remember { mutableStateOf<Side?>(null) }

    fun send(bytes: ByteArray) {
        side?.send(obj("input" to Base64.encodeToString(bytes, Base64.NO_WRAP)))
    }
    val term = remember { Term(80, 24) { if (!replaying[0]) send(it.toByteArray()) } }

    fun type(data: String) {
        var out = data
        if (ctrl && data.length == 1) {
            out = (data[0].uppercaseChar().code and 0x1f).toChar().toString()
            ctrl = false
        }
        scroll = 0f
        send(out.replace('\n', '\r').toByteArray())
    }
    fun arrow(final: Char) {
        type(if (ctrl) "\u001b[1;5$final" else "\u001b${if (term.applicationCursor) "O" else "["}$final")
        ctrl = false
    }

    DisposableEffect(id) {
        val own = Side(
            state.scope, state.client, state.link, row.worker,
            opened = { send(obj("open" to obj("session" to row.id, "id" to id, "command" to command, "columns" to term.columns, "rows" to term.rows))) },
            said = { kind, body ->
                when (kind) {
                    "again", "more" -> {
                        val bytes = Base64.decode((body as JsonPrimitive).content, Base64.DEFAULT)
                        // Replayed questions of programs must not be answered twice.
                        replaying[0] = kind == "again"
                        if (kind == "again") term.reset()
                        term.write(bytes)
                        replaying[0] = false
                        version++
                        side?.send(obj("taken" to bytes.size))
                    }
                    "ended" -> {
                        ended = (body as? JsonPrimitive)?.contentOrNull.orEmpty()
                        side?.close()
                    }
                }
            },
            alive = { state.api.worker<List<Live>>(row.worker, "terminals", row.id).any { it.id == id } },
        )
        side = own
        own.connect()
        onDispose { own.close() }
    }

    val context = LocalContext.current
    val resources = LocalResources.current
    val density = LocalDensity.current
    val paint = remember {
        Paint(Paint.ANTI_ALIAS_FLAG).apply {
            typeface = resources.getFont(R.font.plexmono)
            textSize = with(density) { 13.sp.toPx() }
        }
    }
    val cellWidth = remember { paint.measureText("M") }
    val cellHeight = remember { with(density) { 18.sp.toPx() } }
    val focus = remember { FocusRequester() }
    val keyboard = LocalSoftwareKeyboardController.current
    val prompt = stringResource(R.string.terminal_output)
    val inputName = stringResource(R.string.terminal_input)
    val pad = with(density) { 10.dp.toPx() }

    Column(modifier) {
        BoxWithConstraints(Modifier.weight(1f).fillMaxWidth().background(colors.term)) {
            val columns = ((constraints.maxWidth - 2 * pad) / cellWidth).toInt().coerceIn(2, 400)
            val rows = ((constraints.maxHeight - 2 * pad) / cellHeight).toInt().coerceIn(1, 200)
            LaunchedEffect(columns, rows) {
                term.resize(columns, rows)
                version++
                // The keyboard changes the height step by step.
                kotlinx.coroutines.delay(100)
                side?.send(obj("size" to obj("columns" to columns, "rows" to rows)))
            }
            val dragged = remember { floatArrayOf(0f) }
            val scrollable = rememberScrollableState { delta ->
                if (term.alternate) {
                    dragged[0] += delta
                    while (dragged[0] > cellHeight) { arrow('A'); dragged[0] -= cellHeight }
                    while (dragged[0] < -cellHeight) { arrow('B'); dragged[0] += cellHeight }
                } else scroll = (scroll + delta / cellHeight).coerceIn(0f, term.history.size.toFloat())
                delta
            }
            var value by remember { mutableStateOf(TextFieldValue(SENTINEL, TextRange(SENTINEL.length))) }
            BasicTextField(
                value,
                { new ->
                    val (erased, added) = edited(value.text, new.text)
                    repeat(erased) { send(byteArrayOf(127)) }
                    if (added.isNotEmpty()) type(added)
                    // A keyboard that is composing a word repeats it whole if the field is emptied under it.
                    value = if (new.composition == null) TextFieldValue(SENTINEL, TextRange(SENTINEL.length)) else new
                },
                Modifier.size(1.dp).focusRequester(focus).semantics { contentDescription = inputName }.onPreviewKeyEvent {
                    if (it.type != KeyEventType.KeyDown) return@onPreviewKeyEvent false
                    val letter = it.nativeKeyEvent.getUnicodeChar(0)
                    when (it.key) {
                        Key.Enter, Key.NumPadEnter -> type("\r")
                        Key.Backspace -> type("\u007f")
                        Key.Tab -> type("\t")
                        Key.Escape -> type("\u001b")
                        Key.DirectionUp -> arrow('A')
                        Key.DirectionDown -> arrow('B')
                        Key.DirectionRight -> arrow('C')
                        Key.DirectionLeft -> arrow('D')
                        // The field is emptied only at the next frame, so keys that come faster would be sent again.
                        else -> if (it.isCtrlPressed && letter in 64..127) type(((letter.toChar().uppercaseChar().code) and 0x1f).toChar().toString())
                        else if (!it.isCtrlPressed && it.nativeKeyEvent.unicodeChar >= 32) type(String(Character.toChars(it.nativeKeyEvent.unicodeChar)))
                        else return@onPreviewKeyEvent false
                    }
                    true
                },
                textStyle = TextStyle(color = Color.Transparent),
                cursorBrush = SolidColor(Color.Transparent),
                keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.None, autoCorrectEnabled = false, keyboardType = KeyboardType.Password),
            )
            val term8 = colors.term.toArgb() and 0xffffff
            val ink = colors.termi.toArgb() and 0xffffff
            Canvas(
                Modifier.fillMaxSize().semantics { contentDescription = prompt }
                    .scrollable(scrollable, Orientation.Vertical)
                    .pointerInput(Unit) { detectTapGestures { focus.requestFocus(); keyboard?.show() } },
            ) {
                version
                drawIntoCanvas { canvas ->
                    val native = canvas.nativeCanvas
                    val back = scroll.toInt().coerceAtMost(term.history.size)
                    val first = term.length - term.rows - back
                    for (r in 0 until term.rows) {
                        val line = term.at(first + r)
                        val top = pad + r * cellHeight
                        var x = 0
                        while (x < line.size) {
                            val cell = line[x]
                            val wide = x + 1 < line.size && line[x + 1].code == 0
                            val cursor = term.cursorShown && ended == null && back == 0 && r == term.y && x == term.x
                            var fg = rgb(if (cell.flags and BOLD != 0 && cell.fg in 0..7) cell.fg + 8 else cell.fg, ink)
                            var bg = rgb(cell.bg, term8)
                            if ((cell.flags and INVERSE != 0) != cursor) fg = bg.also { bg = fg }
                            val left = pad + x * cellWidth
                            val span = if (wide) 2 else 1
                            if (bg != term8) {
                                paint.color = bg or (0xff shl 24)
                                native.drawRect(left, top, left + span * cellWidth, top + cellHeight, paint)
                            }
                            if (cell.code > 32 && cell.flags and HIDDEN == 0) {
                                paint.color = fg or (if (cell.flags and DIM != 0) 0x99 shl 24 else 0xff shl 24)
                                paint.isFakeBoldText = cell.flags and BOLD != 0
                                paint.textSkewX = if (cell.flags and ITALIC != 0) -.2f else 0f
                                paint.isUnderlineText = cell.flags and UNDERLINE != 0
                                paint.isStrikeThruText = cell.flags and STRIKE != 0
                                native.drawText(String(Character.toChars(cell.code)), left, top + cellHeight * .75f, paint)
                            }
                            x += span
                        }
                    }
                }
            }
        }
        ended?.let { why ->
            Row(Modifier.padding(horizontal = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                Muted(stringResource(R.string.ended))
                Text(why, Modifier.weight(1f).padding(horizontal = 8.dp), colors.er, maxLines = 2)
                TextButton(again) { Text(stringResource(R.string.run_again)) }
            }
        }
        if (side?.lost == true && ended == null) Muted(stringResource(R.string.reconnecting), Modifier.padding(12.dp, 4.dp))
        val hand = stringResource(R.string.terminal_result)
        Row(Modifier.fillMaxWidth().background(colors.term).horizontalScroll(rememberScrollState())) {
            @Composable
            fun press(label: String, on: Boolean = false, click: () -> Unit) {
                Box(Modifier.background(if (on) colors.acs else Color.Transparent).clickable(onClick = click).widthIn(min = 46.dp).height(48.dp).padding(horizontal = 6.dp), Alignment.Center) {
                    Text(label, color = if (on) colors.ac else colors.termi, fontFamily = Mono, fontSize = 14.sp)
                }
            }
            press("Esc") { type("\u001b") }
            press("Tab") { type("\t") }
            press("Ctrl", ctrl) { ctrl = !ctrl }
            press("←") { arrow('D') }
            press("↑") { arrow('A') }
            press("↓") { arrow('B') }
            press("→") { arrow('C') }
            for (key in listOf("|", "/", "-", "~")) press(key) { type(key) }
            val clipboard = context.getSystemService(android.content.ClipboardManager::class.java)
            press(stringResource(R.string.paste)) {
                val text = clipboard.primaryClip?.getItemAt(0)?.coerceToText(context)?.toString().orEmpty()
                // An escape in the text could end the paste, and the rest would run as typed.
                val clean = text.filter { it in "\n\r\t" || !it.isISOControl() }
                if (clean.isNotEmpty()) type(if (term.bracketedPaste) "\u001b[200~$clean\u001b[201~" else clean)
            }
            press(stringResource(R.string.to_agent)) {
                val all = (maxOf(0, term.length - 100) until term.length).joinToString("\n") { i ->
                    term.at(i).filter { it.code != 0 }.joinToString("") { String(Character.toChars(it.code)) }.trimEnd()
                }.trim()
                val fence = if ("```" in all) "````" else "```"
                if (all.isNotEmpty()) state.tell(row.id, "$hand\n$fence\n$all\n$fence")
            }
        }
    }
}
