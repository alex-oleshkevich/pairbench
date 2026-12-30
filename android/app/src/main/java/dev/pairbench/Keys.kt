package dev.pairbench

import android.content.Context
import kotlinx.serialization.Serializable

@Serializable data class Shape(val name: String, val pattern: String, val site: String = "", val header: String = "", val page: String = "")

data class Key(val name: String, val value: String, val site: String = "", val header: String = "")

private const val SHORTEST = 8
private val NAMED = Regex("""@secret:([A-Za-z0-9_-]+)""")
private val BEFORE = Regex("""(?:^|[^A-Za-z0-9_])([A-Z][A-Z0-9_]{1,63})["']?[ \t]*[:=][ \t]*["']?$""")

fun mention(name: String) = "@secret:$name"

fun secretsIn(text: String) = NAMED.findAll(text).map { it.range }.toList()

fun namesSecret(text: String, name: String) = NAMED.findAll(text).any { it.groupValues[1] == name }

fun renamed(text: String, name: String, by: String) = NAMED.replace(text) { if (it.groupValues[1] == name) by else it.value }

fun free(name: String, taken: (String) -> Boolean) = (sequenceOf(name) + generateSequence(2) { it + 1 }.map { "${name}_$it" }).first { !taken(it) }

/** The part that one change put into a text, if it is long enough for a paste: typing is not looked at. [selected] is what was selected before. */
fun insertedIn(old: String, selected: IntRange, new: String): IntRange? {
    if (old == new) return null
    val (before, after) = old.substring(0, selected.first) to old.substring(selected.last + 1)
    // What replaces a selection may begin or end as the selection did. A keyboard may also change other words.
    val here = new.length >= before.length + after.length && new.startsWith(before) && new.endsWith(after)
    val start = if (here) before.length else old.commonPrefixWith(new).length
    val end = if (here) after.length else old.drop(start).commonSuffixWith(new.drop(start)).length
    if (new.length - end - start < SHORTEST) return null
    var (from, to) = start to new.length - end
    while (from > 0 && !new[from - 1].isWhitespace()) from--
    while (to < new.length && !new[to].isWhitespace()) to++
    return from until to
}

@Serializable
class Keys(private val shapes: List<Shape>, private val line: String, private val secret: String, private val address: String, private val sample: String, private val public: String) {
    private class Rules(own: Keys) {
        val shapes = own.shapes.map { it to Regex(it.pattern) }
        val line = Regex(own.line, RegexOption.MULTILINE)
        val secret = Regex(own.secret)
        val address = Regex(own.address)
        val sample = Regex(own.sample, RegexOption.IGNORE_CASE)
        val public = Regex(own.public)
    }

    private val rules by lazy { Rules(this) }

    fun about(site: String) = shapes.filter { site.isNotEmpty() && it.site == site }.maxByOrNull { it.page.isNotEmpty() }

    /** Takes the keys out of a text and leaves their names there. [known] has the values by the names in use. */
    fun take(text: String, known: Map<String, String> = emptyMap()): Pair<String, List<Key>> {
        val found = ArrayList<Pair<Int, Key>>()
        fun add(at: Int, key: Key) {
            if (found.none { (old, had) -> at < old + had.value.length && old < at + key.value.length }) found += at to key
        }
        fun word(at: Int) = text.getOrNull(at)?.let { it in 'a'..'z' || it in 'A'..'Z' || it in '0'..'9' || it == '_' || it == '-' } == true
        for ((shape, pattern) in rules.shapes) for (match in pattern.findAll(text)) {
            val start = match.range.first
            if (word(start - 1) || word(match.range.last + 1)) continue
            val body = match.groupValues.getOrNull(1).orEmpty()
            // Such as ghp_xxxx in a manual.
            if (body.isNotEmpty() && body.all { it == body[0] }) continue
            val own = BEFORE.find(text.substring(0, start).substringAfterLast('\n'))?.groupValues?.get(1)
            if (own != null && rules.public.containsMatchIn(own)) continue
            add(start, Key(own ?: shape.name, match.value, shape.site, shape.header))
        }
        for (match in rules.line.findAll(text)) {
            val name = match.groupValues[1]
            val quoted = (2..4).firstNotNullOf { match.groups[it] }
            val value = quoted.value
            val says = rules.secret.containsMatchIn(name) && !rules.public.containsMatchIn(name) && value.any { it in 'a'..'z' || it in 'A'..'Z' } && value.any { it in '0'..'9' } && !rules.sample.containsMatchIn(value)
            if (!says && !rules.address.containsMatchIn(value)) continue
            add(match.range.first + match.value.indexOf(value, match.value.indexOf('=')), Key(name, value))
        }
        val all = LinkedHashMap(known)
        val keys = ArrayList<Key>()
        val done = StringBuilder()
        var from = 0
        for ((at, key) in found.sortedBy { it.first }) {
            val name = all.entries.find { it.value == key.value }?.key ?: free(key.name) { it in all }.also {
                all[it] = key.value
                keys += key.copy(name = it)
            }
            done.append(text, from, at).append(mention(name))
            from = at + key.value.length
        }
        return done.append(text, from, text.length).toString() to keys
    }
}

private var table: Keys? = null

fun Context.keys(): Keys = table ?: JSON.decodeFromString(Keys.serializer(), assets.open("keys.json").reader().use { it.readText() }).also { table = it }
