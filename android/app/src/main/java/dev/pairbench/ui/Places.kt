package dev.pairbench.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.pairbench.*
import dev.pairbench.R

data class Spot(val worker: String, val dir: String, val online: Boolean) {
    val key get() = "$worker\n$dir"
}

fun spots(workers: Collection<Worker>) = workers.sortedBy { it.name }.flatMap { w -> w.projects.map { Spot(w.name, it, w.online) } }

fun chosenSpot(state: State): Spot? {
    val all = spots(state.link.workers.values)
    return all.find { it.key == state.spot } ?: all.find { it.online } ?: all.firstOrNull()
}

private val SCREENS = listOf(
    Triple("reviews", R.string.reviews, Glyph.Pr), Triple("issues", R.string.issues, Glyph.Issue),
    Triple("docs", R.string.docs, Glyph.Docs), Triple("flows", R.string.flows, Glyph.Flow),
)

private fun screens(state: State): List<Triple<String, Int, Glyph>> {
    val sources = chosenSpot(state)?.let { state.sources[it.key] }
    return listOf(Triple("", R.string.sessions, Glyph.Chat)) +
        SCREENS.filterNot { it.first == "issues" && sources?.issues == "none" || it.first == "docs" && sources != null && sources.docs == null }
}

private fun go(state: State, screen: String) {
    state.place(screen.ifEmpty { null })
    if (screen.isEmpty()) state.link.open(null)
}

@Composable
private fun PlaceIcon(state: State, id: String, glyph: Glyph, label: String) {
    val count = when (id) {
        "flows" -> state.link.workers.values.sumOf { it.waiting }
        "" -> state.link.rows.values.count { it.state == "waiting" }
        else -> 0
    }
    val name = if (count > 0) stringResource(R.string.waiting_for_you, label, count) else label
    Box(Modifier.semantics { contentDescription = name }) {
        BadgedBox({ if (count > 0) Badge(containerColor = colors.wa, contentColor = colors.on) { Text("$count") } }) { Mark(glyph) }
    }
}

@Composable
fun Rail(state: State) {
    NavigationRail(Modifier.width(80.dp), containerColor = colors.bg, windowInsets = WindowInsets(0)) {
        for ((id, name, glyph) in screens(state)) {
            val label = stringResource(name)
            NavigationRailItem(state.screen.orEmpty() == id, { go(state, id) }, { PlaceIcon(state, id, glyph, label) }, label = { Text(label, maxLines = 1) })
        }
    }
}

@Composable
fun Bar(state: State) {
    NavigationBar(containerColor = colors.bg, windowInsets = WindowInsets(0)) {
        for ((id, name, glyph) in screens(state)) {
            val label = stringResource(name)
            NavigationBarItem(state.screen.orEmpty() == id, { go(state, id) }, { PlaceIcon(state, id, glyph, label) }, label = { Text(label, maxLines = 1, style = MaterialTheme.typography.labelSmall) })
        }
    }
}

@Composable
fun Screens(state: State, phone: Boolean, modifier: Modifier = Modifier) {
    val spot = chosenSpot(state)
    val screen = state.screen ?: return
    val unknown = spot?.takeIf { state.link.status == Status.Open && it.online && state.sources[it.key] == null }?.key
    LaunchedEffect(unknown) {
        if (unknown == null) return@LaunchedEffect
        attempt { state.api.project<Sources>(spot.worker, spot.dir, mapOf("sources" to null)) }.onSuccess { state.sources[unknown] = it }
    }
    BackHandler { state.screen = null }
    Box(modifier.fillMaxSize()) {
        if (spot == null) Column(Modifier.fillMaxSize()) {
            Column(Modifier.weight(1f).fillMaxWidth().padding(24.dp), Arrangement.spacedBy(12.dp, Alignment.CenterVertically), Alignment.CenterHorizontally) {
                Muted(stringResource(R.string.no_projects))
                AddProjectButton(state, Modifier.widthIn(max = 320.dp).fillMaxWidth())
            }
            if (phone) Bar(state)
        } else key(screen, spot.key) {
            when (screen) {
                "reviews" -> Reviews(state, spot, phone)
                "issues" -> Issues(state, spot, phone)
                "docs" -> Docs(state, spot, phone)
                else -> Flows(state, spot, phone)
            }
        }
    }
}

@Composable
fun Frame(
    state: State,
    spot: Spot,
    title: Int,
    phone: Boolean,
    open: Boolean,
    back: () -> Unit,
    tools: @Composable RowScope.() -> Unit,
    list: @Composable ColumnScope.() -> Unit,
    bar: @Composable RowScope.() -> Unit,
    content: @Composable ColumnScope.() -> Unit,
) {
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val wide = wide(maxWidth)
        @Composable
        fun aside(modifier: Modifier) = Column(modifier.fillMaxHeight()) {
            Header(stringResource(title), actions = tools)
            ConnectionNote(state)
            Drop(projectName(spot.dir, spot.worker, state.link.workers.values), Modifier.padding(horizontal = 8.dp), colors.ac) { close ->
                for (one in spots(state.link.workers.values)) Choice(folderName(one.dir), one.worker + if (one.online) "" else ", " + stringResource(R.string.offline), one.key == spot.key) {
                    state.spot(one.key)
                    close()
                }
            }
            Rule()
            Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(bottom = 16.dp), content = list)
            if (phone) Bar(state)
        }
        @Composable
        fun main(modifier: Modifier) = Column(modifier.fillMaxHeight()) {
            if (open) {
                BackHandler(onBack = back)
                FlowRow(Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(horizontal = 4.dp), verticalArrangement = Arrangement.Center, itemVerticalAlignment = Alignment.CenterVertically) {
                    if (!wide) Tap(Glyph.Back, stringResource(R.string.to_list), onClick = back)
                    else Spacer(Modifier.width(12.dp))
                    bar()
                }
                Rule()
            }
            content()
        }
        if (wide) Row(Modifier.fillMaxSize()) {
            aside(Modifier.width(260.dp).background(colors.bg))
            VerticalDivider(color = colors.ln)
            main(Modifier.weight(1f))
        } else if (open) main(Modifier.fillMaxWidth()) else aside(Modifier.fillMaxWidth())
    }
}

@Composable
fun Heading(text: String) = Text(text, Modifier.padding(16.dp, 12.dp, 16.dp, 4.dp), colors.mu, style = MaterialTheme.typography.labelMedium)

@Composable
fun ListLine(text: String, chosen: Boolean, end: String = "", endColor: androidx.compose.ui.graphics.Color = colors.mu, indent: Int = 0, lead: @Composable () -> Unit = {}, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().background(if (chosen) colors.acs else androidx.compose.ui.graphics.Color.Transparent)
            .clickable(onClick = onClick).heightIn(min = 48.dp).padding(start = (16 + indent * 16).dp, end = 16.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        lead()
        Text(text, Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis)
        if (end.isNotEmpty()) Text(end, Modifier.padding(start = 8.dp), endColor, style = MaterialTheme.typography.bodySmall, maxLines = 1)
    }
}

@Composable
fun Body(modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) {
    Column(modifier.fillMaxSize().verticalScroll(rememberScrollState()), horizontalAlignment = Alignment.CenterHorizontally) {
        Column(Modifier.widthIn(max = 680.dp).fillMaxWidth().padding(16.dp), Arrangement.spacedBy(12.dp), content = content)
    }
}

@Composable
fun Failure(text: String, retry: () -> Unit) = Row(verticalAlignment = Alignment.CenterVertically) {
    Problem(text, Modifier.weight(1f))
    TextButton(retry) { Text(stringResource(R.string.retry)) }
}

suspend fun startSession(state: State, spot: Spot, prompt: kotlinx.serialization.json.JsonObject, none: String) {
    val agents = state.link.workers[spot.worker]?.agents.orEmpty().filter { it.installed }
    val agent = agents.find { it.id == state.store.get("agent") } ?: agents.find { it.id == "claude" } ?: agents.firstOrNull() ?: error(none)
    val model = state.store.get("model.${agent.id}")
    val effort = state.store.get("effort.${agent.id}")
    val from = state.screen
    val id = state.link.create(spot.worker, Out.newSession(spot.dir, agent.id, "smart", true, model = model, effort = effort), prompt)
    if (state.screen == from) state.open(id)
}
