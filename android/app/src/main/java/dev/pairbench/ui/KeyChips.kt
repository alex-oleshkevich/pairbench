package dev.pairbench.ui

import androidx.compose.foundation.border
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.pairbench.*
import dev.pairbench.R
import kotlinx.serialization.json.JsonElement

/** A pasted key that waits for its message. [taken] is the secret that has its name now. */
data class PastedKey(val key: Key, val secret: Secret, val saved: Boolean = false, val taken: Secret? = null)

private fun how(key: Key, give: Boolean) = Secret(if (give) emptyList() else listOf(key.site), if (give) "" else key.header, give)

/** By session, or under an empty name for a new one. Only in memory: a key must not get into the storage of the app. */
class PastedKeys(private val state: State) {
    private val all = mutableStateMapOf<String, List<PastedKey>>()

    fun shown(owner: String, text: String) = all[owner].orEmpty().filter { namesSecret(text, it.key.name) }

    fun clear(owner: String) = all.remove(owner)

    fun forget(owner: String, name: String) {
        all[owner] = all[owner].orEmpty().filter { it.key.name != name }
    }

    fun change(owner: String, name: String, change: (PastedKey) -> PastedKey) {
        all[owner] = all[owner].orEmpty().map { if (it.key.name == name) change(it) else it }
    }

    fun choose(owner: String, name: String, give: Boolean) = change(owner, name) { it.copy(secret = how(it.key, give)) }

    /** The text after a change, with names in place of the keys that were pasted. Null if there were none. */
    fun swap(owner: String, keys: Keys, old: String, new: TextFieldValue): TextFieldValue? {
        val part = insertedIn(old, new.text) ?: return null
        // One that is gone from the box stays, as the keyboard may undo, unless the vault has it.
        val held = all[owner].orEmpty().filter { !it.saved || namesSecret(old, it.key.name) }
        val (text, found) = keys.take(new.text.substring(part), held.associate { it.key.name to it.key.value })
        if (text == new.text.substring(part)) return null
        all[owner] = held + found.map { PastedKey(it, how(it, it.site.isEmpty())) }
        val start = new.text.substring(0, part.first) + text
        return TextFieldValue(start + new.text.substring(part.last + 1), TextRange(start.length))
    }

    private fun usable(secret: Secret, project: String) = secret.projects.isEmpty() || project in secret.projects

    fun canReplace(held: PastedKey, project: String) = held.taken?.let { usable(it, project) } == true

    /** Finds out whose names are taken. */
    suspend fun look(owner: String, text: String, project: String) {
        val waiting = shown(owner, text).filter { !it.saved }
        if (waiting.isEmpty()) return
        val secrets = state.api.host<Vault>("vault").secrets
        for ((key) in waiting) {
            val old = secrets[key.name]
            val same = old != null && usable(old, project) && attempt { state.api.host<Boolean>("same_secret", listOf(key.name, key.value)) }.getOrDefault(false)
            change(owner, key.name) { if (same) it.copy(secret = old, saved = true, taken = null) else it.copy(taken = old) }
        }
    }

    private suspend fun save(name: String, value: String, secret: Secret) {
        val saved = mapOf("value" to value, "sites" to secret.sites, "header" to secret.header, "give" to secret.give, "projects" to secret.projects)
        state.api.host<JsonElement>("set_secret", listOf(name, saved))
    }

    /** Puts the keys of a message into the vault. False if a name is taken and the person has to choose. */
    suspend fun store(owner: String, text: String, project: String): Boolean {
        look(owner, text, project)
        val waiting = shown(owner, text).filter { !it.saved }
        if (waiting.any { it.taken != null }) return false
        for ((key, secret) in waiting) {
            save(key.name, key.value, secret.copy(projects = listOf(project)))
            change(owner, key.name) { it.copy(saved = true) }
        }
        return true
    }

    /** Only the value is new: whoever uses the secret goes on as before. */
    suspend fun replace(owner: String, held: PastedKey) {
        val old = held.taken ?: return
        save(held.key.name, held.key.value, old)
        change(owner, held.key.name) { it.copy(secret = old, saved = true, taken = null) }
    }

    suspend fun rename(owner: String, name: String): String {
        val secrets = state.api.host<Vault>("vault").secrets
        val next = free(name) { it in secrets || all[owner].orEmpty().any { held -> held.key.name == it } }
        change(owner, name) { it.copy(key = it.key.copy(name = next), taken = null) }
        return next
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun KeyChips(state: State, owner: String, text: String, project: String, write: (String) -> Unit) {
    val all = state.keys
    val shown = all.shown(owner, text)
    if (shown.isEmpty()) return
    val now by rememberUpdatedState(text)
    var error by remember { mutableStateOf("") }
    fun settle(work: suspend () -> Unit) = state.run {
        error = ""
        attempt { work() }.onFailure { error = it.message.orEmpty() }
    }
    fun put(key: Key, by: String) {
        write(renamed(text, key.name, by))
        all.forget(owner, key.name)
    }
    FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        for (held in shown) key(held.key.name) {
            val (key, secret) = held
            var open by remember { mutableStateOf(false) }
            Row(Modifier.border(1.dp, if (held.taken != null) colors.wa else colors.ln, RoundedCornerShape(10.dp)), verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.weight(1f, fill = false)) {
                    TextButton({ open = true }) {
                        Column {
                            Text(key.name, color = colors.ink, style = MaterialTheme.typography.bodyMedium.copy(fontFamily = Mono), maxLines = 1, overflow = TextOverflow.Ellipsis)
                            Muted(
                                when {
                                    held.saved -> stringResource(R.string.key_saved)
                                    secret.give -> stringResource(R.string.key_given)
                                    else -> stringResource(R.string.key_only_for, secret.sites.joinToString(", "))
                                },
                                lines = 1,
                            )
                        }
                    }
                    DropdownMenu(open, { open = false }) {
                        Muted(stringResource(R.string.key_ends, "…" + key.value.takeLast(4)), Modifier.padding(horizontal = 12.dp, vertical = 6.dp))
                        if (!held.saved && held.taken == null) {
                            if (key.site.isNotEmpty()) Choice(stringResource(R.string.key_put), stringResource(R.string.key_unseen, key.site), !secret.give) { open = false; all.choose(owner, key.name, false) }
                            Choice(stringResource(R.string.key_give), stringResource(R.string.key_give_about), secret.give) { open = false; all.choose(owner, key.name, true) }
                            Rule()
                        }
                        Choice(stringResource(R.string.key_raw), stringResource(R.string.key_raw_about), color = colors.er) { open = false; put(key, key.value) }
                    }
                }
                Tap(Glyph.Close, stringResource(R.string.remove)) { put(key, "") }
            }
        }
    }
    for (held in shown) if (held.taken != null) key(held.key.name) {
        val name = held.key.name
        val can = all.canReplace(held, project)
        Text(stringResource(if (can) R.string.key_other_value else R.string.key_other_project, name), color = colors.wa, style = MaterialTheme.typography.bodySmall)
        FlowRow {
            if (can) TextButton({ settle { all.replace(owner, held) } }) { Text(stringResource(R.string.key_replace)) }
            TextButton({ settle { val next = all.rename(owner, name); write(renamed(now, name, mention(next))) } }) { Text(stringResource(R.string.key_rename)) }
        }
    }
    if (error.isNotEmpty()) Problem(error)
}
