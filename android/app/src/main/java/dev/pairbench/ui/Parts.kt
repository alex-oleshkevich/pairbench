package dev.pairbench.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.addPathNodes
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import dev.pairbench.R
import dev.pairbench.said

enum class Glyph(val path: String) {
    Chat("M4 5h16v11H10l-4 4v-4H4z"),
    Branch("M7 8v8M7 4a2 2 0 1 0 0 4a2 2 0 1 0 0-4zM7 16a2 2 0 1 0 0 4a2 2 0 1 0 0-4zM17 5a2 2 0 1 0 0 4a2 2 0 1 0 0-4zM17 9c0 4-4 4-9 7.5"),
    Plus("M12 5v14M5 12h14"),
    Up("M12 19V5M6 11l6-6 6 6"),
    Stop("M6 6h12v12H6z"),
    Gear("M4 7h9M17 7h3M4 17h3M11 17h9M15 4.5a2.5 2.5 0 1 0 0 5a2.5 2.5 0 1 0 0-5zM9 14.5a2.5 2.5 0 1 0 0 5a2.5 2.5 0 1 0 0-5z"),
    Clip("M20 11l-8.5 8.5a5 5 0 0 1-7-7L13 4a3.3 3.3 0 0 1 4.7 4.7l-8.5 8.5a1.7 1.7 0 0 1-2.4-2.4L14.5 7"),
    Close("M6 6l12 12M18 6L6 18"),
    Down("M12 4v11M7 11l5 5 5-5M5 20h14"),
    Right("M9 6l6 6-6 6"),
    Chevron("M6 9l6 6 6-6"),
    Search("M11 4a7 7 0 1 0 0 14a7 7 0 1 0 0-14zM16 16l4.5 4.5"),
    Back("M15 5l-7 7 7 7"),
    External("M14 4h6v6M20 4l-9 9M18 14v6H4V6h6"),
    File("M6 3h8l4 4v14H6zM14 3v4h4"),
    Folder("M3 6h6l2 2h10v11H3z"),
    Check("M5 12.5l4.5 4.5L19 7.5"),
    Copy("M9 9h11v11H9zM5 15H4V4h11v1"),
    Reload("M19 12a7 7 0 1 1-2-5M19 4v4h-4"),
    Link("M10 14l4-4M8 11l-2 2a3.5 3.5 0 0 0 5 5l2-2M16 13l2-2a3.5 3.5 0 0 0-5-5l-2 2"),
    More("M6 12h.01M12 12h.01M18 12h.01"),
    Minus("M6 12h12"),
    Panel("M4 5h16v14H4zM13 5v14"),
    Play("M8 5l11 7-11 7z"),
    Pr("M7 9v6M7 4a2.5 2.5 0 1 0 0 5a2.5 2.5 0 1 0 0-5zM7 15a2.5 2.5 0 1 0 0 5a2.5 2.5 0 1 0 0-5zM17 15a2.5 2.5 0 1 0 0 5a2.5 2.5 0 1 0 0-5zM17 15V9a3 3 0 0 0-3-3h-2"),
    Issue("M12 4a8 8 0 1 0 0 16a8 8 0 1 0 0-16zM12 11.5v1"),
    Docs("M12 7c-2-2-5-2-8-2v13c3 0 6 0 8 2 2-2 5-2 8-2V5c-3 0-6 0-8 2zM12 7v13"),
    Flow("M4 5h6v5H4zM14 14h6v5h-6zM7 10v6.5h7"),
    Max("M6 6h12v12H6z");

    val vector: ImageVector by lazy {
        ImageVector.Builder(name, 24.dp, 24.dp, 24f, 24f).addPath(
            pathData = addPathNodes(path),
            stroke = SolidColor(Color.Black),
            strokeLineWidth = if (name == "More") 2.6f else 1.7f,
            strokeLineCap = StrokeCap.Round,
            strokeLineJoin = StrokeJoin.Round,
        ).build()
    }
}

@Composable
fun Mark(glyph: Glyph, size: Dp = 20.dp, tint: Color = LocalContentColor.current, modifier: Modifier = Modifier) =
    Icon(glyph.vector, null, modifier.size(size), tint)

@Composable
fun Tap(glyph: Glyph, label: String, modifier: Modifier = Modifier, tint: Color = colors.ink, enabled: Boolean = true, onClick: () -> Unit) {
    IconButton(onClick, modifier.semantics { contentDescription = label }, enabled = enabled) {
        Mark(glyph, 22.dp, if (enabled) tint else tint.copy(alpha = .4f))
    }
}

private val Round = RoundedCornerShape(10.dp)

@Composable
fun Primary(text: String, modifier: Modifier = Modifier, enabled: Boolean = true, onClick: () -> Unit) =
    Button(onClick, modifier.heightIn(min = 48.dp), enabled = enabled, shape = Round) { Text(text) }

@Composable
fun Secondary(text: String, modifier: Modifier = Modifier, enabled: Boolean = true, color: Color = colors.ink, onClick: () -> Unit) =
    OutlinedButton(
        onClick, modifier.heightIn(min = 48.dp), enabled = enabled, shape = Round,
        border = BorderStroke(1.dp, colors.ln),
        colors = ButtonDefaults.outlinedButtonColors(containerColor = colors.sf, contentColor = color),
    ) { Text(text) }

@Composable
fun Muted(text: String, modifier: Modifier = Modifier, style: TextStyle = MaterialTheme.typography.bodySmall, lines: Int = Int.MAX_VALUE) =
    Text(text, modifier, colors.mu, style = style, maxLines = lines, overflow = TextOverflow.Ellipsis)

@Composable
fun Problem(text: String, modifier: Modifier = Modifier) = Text(LocalContext.current.said(text), modifier, colors.er, style = MaterialTheme.typography.bodyMedium)

@Composable
fun Rule(modifier: Modifier = Modifier) = HorizontalDivider(modifier, color = colors.ln)

@Composable
fun Header(title: String, back: (() -> Unit)? = null, subtitle: String? = null, actions: @Composable RowScope.() -> Unit = {}) {
    Column(Modifier.background(colors.sf)) {
        Row(Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(horizontal = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            if (back != null) Tap(Glyph.Back, stringResource(R.string.back), onClick = back)
            else Spacer(Modifier.width(12.dp))
            Column(Modifier.weight(1f).padding(horizontal = 4.dp)) {
                Text(title, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (subtitle != null) Muted(subtitle, lines = 1)
            }
            actions()
        }
    }
}

@Composable
fun Tabs(names: List<Pair<String, String>>, chosen: String, onChoose: (String) -> Unit) {
    Column {
        Row(Modifier.fillMaxWidth()) {
            for ((id, name) in names) {
                val on = id == chosen
                Column(Modifier.weight(1f).clickable { onChoose(id) }.heightIn(min = 44.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                    Box(Modifier.height(42.dp), Alignment.Center) {
                        Text(name, color = if (on) colors.ink else colors.mu, style = MaterialTheme.typography.labelMedium, maxLines = 1)
                    }
                    Box(Modifier.width(36.dp).height(2.dp).background(if (on) colors.ac else Color.Transparent))
                }
            }
        }
        Rule()
    }
}

@Composable
fun Segments(names: List<Pair<String, String>>, chosen: String, modifier: Modifier = Modifier, onChoose: (String) -> Unit) {
    Row(modifier.clip(Round).background(colors.bg).padding(3.dp)) {
        for ((id, name) in names) {
            val on = id == chosen
            Box(
                Modifier.clip(RoundedCornerShape(8.dp)).background(if (on) colors.sf else Color.Transparent)
                    .then(if (on) Modifier.border(1.dp, colors.ln, RoundedCornerShape(8.dp)) else Modifier)
                    .clickable { onChoose(id) }.heightIn(min = 36.dp).padding(horizontal = 12.dp),
                Alignment.Center,
            ) { Text(name, color = if (on) colors.ink else colors.mu, style = MaterialTheme.typography.labelMedium, maxLines = 1) }
        }
    }
}

/** A quiet button that opens a list. */
@Composable
fun Drop(label: String, modifier: Modifier = Modifier, color: Color = colors.mu, items: @Composable ColumnScope.(close: () -> Unit) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Box(modifier) {
        Row(
            Modifier.clip(Round).clickable { open = true }.heightIn(min = 44.dp).padding(horizontal = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(label, Modifier.weight(1f, false), color, style = MaterialTheme.typography.labelMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Spacer(Modifier.width(4.dp))
            Mark(Glyph.Chevron, 14.dp, color)
        }
        DropdownMenu(open, { open = false }, Modifier.widthIn(max = 320.dp)) { items { open = false } }
    }
}

@Composable
fun Choice(title: String, about: String? = null, on: Boolean = false, color: Color = colors.ink, enabled: Boolean = true, onClick: () -> Unit) {
    DropdownMenuItem(
        text = {
            Column(Modifier.padding(vertical = 4.dp)) {
                Text(title, color = color, maxLines = 2, overflow = TextOverflow.Ellipsis)
                if (!about.isNullOrEmpty()) Muted(about, lines = 2)
            }
        },
        onClick = onClick,
        enabled = enabled,
        trailingIcon = if (on) ({ Mark(Glyph.Check, 18.dp, colors.ac) }) else null,
    )
}

@Composable
fun Field(
    value: String,
    onChange: (String) -> Unit,
    placeholder: String,
    modifier: Modifier = Modifier,
    mono: Boolean = false,
    lines: Int = 1,
    most: Int = 8,
    secret: Boolean = false,
    keyboard: KeyboardOptions = KeyboardOptions.Default,
    onDone: (() -> Unit)? = null,
) {
    var own by remember { mutableStateOf(TextFieldValue(value)) }
    // Two changes may come before this is drawn again.
    var last by remember(value) { mutableStateOf(value) }
    val shown = own.copy(text = value)
    // A selection that no longer fits must not come back with the next text.
    SideEffect { if (shown.selection != own.selection || shown.composition != own.composition) own = shown }
    Field(shown, {
        own = it
        if (it.text != last) {
            last = it.text
            onChange(it.text)
        }
    }, placeholder, modifier, mono, lines, most, secret, keyboard, onDone)
}

@Composable
fun Field(
    value: TextFieldValue,
    onChange: (TextFieldValue) -> Unit,
    placeholder: String,
    modifier: Modifier = Modifier,
    mono: Boolean = false,
    lines: Int = 1,
    most: Int = 8,
    secret: Boolean = false,
    keyboard: KeyboardOptions = KeyboardOptions.Default,
    onDone: (() -> Unit)? = null,
) {
    val style = MaterialTheme.typography.bodyLarge.copy(color = colors.ink).let { if (mono) it.copy(fontFamily = Mono) else it }
    BasicTextField(
        value, onChange,
        modifier.fillMaxWidth().semantics { contentDescription = placeholder },
        textStyle = style,
        singleLine = lines == 1,
        minLines = lines,
        maxLines = if (lines == 1) 1 else most,
        visualTransformation = if (secret) PasswordVisualTransformation() else VisualTransformation.None,
        cursorBrush = SolidColor(colors.ac),
        // With the default action a hardware Enter key does nothing.
        keyboardOptions = if (onDone == null) keyboard else keyboard.copy(imeAction = ImeAction.Done),
        keyboardActions = KeyboardActions { onDone?.invoke() },
        decorationBox = { inner ->
            Box(Modifier.clip(Round).background(colors.sf).border(1.dp, colors.ln, Round).padding(horizontal = 12.dp, vertical = 12.dp)) {
                if (value.text.isEmpty()) Text(placeholder, color = colors.mu, style = style, maxLines = lines, overflow = TextOverflow.Ellipsis)
                inner()
            }
        },
    )
}

@Composable
fun Card(modifier: Modifier = Modifier, border: Color = colors.ln, fill: Color = colors.sf, content: @Composable ColumnScope.() -> Unit) =
    Column(modifier.fillMaxWidth().clip(Round).background(fill).border(1.dp, border, Round), content = content)

@Composable
fun Dot(color: Color, size: Dp = 8.dp) = Box(Modifier.size(size).clip(CircleShape).background(color))

@Composable
fun Sheet(title: String, onClose: () -> Unit, confirm: String, enabled: Boolean = true, onConfirm: () -> Unit, content: @Composable ColumnScope.() -> Unit) {
    AlertDialog(
        onDismissRequest = onClose,
        title = { Text(title, style = MaterialTheme.typography.titleMedium) },
        text = { Column(Modifier.verticalScroll(rememberScrollState()), Arrangement.spacedBy(10.dp), content = content) },
        confirmButton = { TextButton(onConfirm, enabled = enabled) { Text(confirm) } },
        dismissButton = { TextButton(onClose) { Text(stringResource(R.string.cancel)) } },
        containerColor = colors.sf,
    )
}

@Composable
fun Centered(text: String, modifier: Modifier = Modifier) =
    Box(modifier.fillMaxSize().padding(24.dp), Alignment.Center) { Muted(text, style = MaterialTheme.typography.bodyMedium) }

@Composable
fun Radio(title: String, about: String?, on: Boolean, choose: () -> Unit) {
    Row(Modifier.fillMaxWidth().selectable(on, role = Role.RadioButton, onClick = choose).heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically) {
        RadioButton(on, null)
        Column(Modifier.padding(start = 8.dp)) {
            Text(title)
            if (about != null) Muted(about)
        }
    }
}

@Composable
fun Tick(title: String, on: Boolean, about: String? = null, enabled: Boolean = true, change: (Boolean) -> Unit) {
    Row(Modifier.fillMaxWidth().toggleable(value = on, enabled = enabled, role = Role.Checkbox, onValueChange = change).heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically) {
        Checkbox(on, null, enabled = enabled)
        Column(Modifier.padding(start = 8.dp)) {
            Text(title, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (about != null) Muted(about, lines = 1)
        }
    }
}
