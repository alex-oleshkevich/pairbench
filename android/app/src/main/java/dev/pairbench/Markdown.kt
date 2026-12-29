package dev.pairbench

data class Span(
    val text: String,
    val bold: Boolean = false,
    val italic: Boolean = false,
    val code: Boolean = false,
    val strike: Boolean = false,
    val url: String? = null,
)

sealed interface Block {
    data class Paragraph(val spans: List<Span>) : Block
    data class Heading(val level: Int, val spans: List<Span>) : Block
    data class Code(val language: String, val text: String) : Block
    data class Entry(val depth: Int, val marker: String, val spans: List<Span>) : Block
    data class Quote(val spans: List<Span>) : Block
    data class Table(val rows: List<List<List<Span>>>) : Block
    data object Rule : Block
}

private val HEADING = Regex("""^(#{1,6})\s+(.*?)\s*#*$""")
private val ITEM = Regex("""^(\s*)([-*+]|\d{1,9}[.)])\s+(.*)$""")
private val RULE = Regex("""^\s*([-*_])\s*(\1\s*){2,}$""")
private val DIVIDER = Regex("""^\s*\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?\s*$""")

fun markdown(text: String, settled: (line: Int, count: Int) -> Unit = { _, _ -> }): List<Block> {
    val lines = text.replace("\r", "").split('\n')
    val blocks = mutableListOf<Block>()
    var at = 0
    val loose = mutableListOf<String>()
    fun flush() {
        if (loose.isNotEmpty()) blocks += Block.Paragraph(inline(loose.joinToString("\n")))
        loose.clear()
    }
    while (at < lines.size) {
        val line = lines[at]
        val trimmed = line.trimStart()
        val fence = trimmed.takeWhile { it == '`' || it == '~' }
        val heading = HEADING.find(trimmed)
        val item = ITEM.find(line)
        when {
            fence.length >= 3 -> {
                flush()
                val body = mutableListOf<String>()
                val indent = line.length - trimmed.length
                at++
                while (at < lines.size && !lines[at].trim().let { it.startsWith(fence) && it.all { c -> c == fence[0] } }) {
                    body += lines[at].drop(minOf(indent, lines[at].length - lines[at].trimStart().length))
                    at++
                }
                blocks += Block.Code(trimmed.drop(fence.length).trim(), body.joinToString("\n"))
            }
            trimmed.isEmpty() -> {
                flush()
                val next = lines.getOrNull(at + 1).orEmpty()
                // An indented line may still belong to the list item above.
                if (next.isNotBlank() && !next.startsWith("  ")) settled(at + 1, blocks.size)
            }
            heading != null -> {
                flush()
                blocks += Block.Heading(heading.groupValues[1].length, inline(heading.groupValues[2]))
            }
            RULE.matches(line) -> {
                flush()
                blocks += Block.Rule
            }
            '|' in line && at + 1 < lines.size && '|' in lines[at + 1] && DIVIDER.matches(lines[at + 1]) -> {
                flush()
                val rows = mutableListOf(cells(line))
                at += 2
                while (at < lines.size && '|' in lines[at]) rows += cells(lines[at++])
                blocks += Block.Table(rows)
                continue
            }
            item != null -> {
                flush()
                val (indent, marker, rest) = item.destructured
                val task = Regex("""^\[([ xX])]\s+(.*)$""").find(rest)
                val shown = when {
                    task != null -> if (task.groupValues[1] == " ") "☐" else "☑"
                    marker[0].isDigit() -> marker
                    else -> "•"
                }
                blocks += Block.Entry(indent.length / 2, shown, inline(task?.groupValues?.get(2) ?: rest))
            }
            trimmed.startsWith(">") -> {
                flush()
                val quoted = mutableListOf<String>()
                while (at < lines.size && lines[at].trimStart().startsWith(">")) quoted += lines[at++].trimStart().removePrefix(">").removePrefix(" ")
                blocks += Block.Quote(inline(quoted.joinToString("\n")))
                continue
            }
            loose.isEmpty() && line.startsWith("  ") && blocks.lastOrNull() is Block.Entry -> {
                val last = blocks.removeAt(blocks.lastIndex) as Block.Entry
                blocks += last.copy(spans = last.spans + Span("\n") + inline(trimmed))
            }
            else -> loose += line
        }
        at++
    }
    flush()
    return blocks
}

/** Markdown of a text that grows: what stands before the last settled blank line is parsed once. */
class Growing {
    private var done = ""
    private var blocks = emptyList<Block>()

    fun read(text: String): List<Block> {
        if (!text.startsWith(done)) {
            done = ""
            blocks = emptyList()
        }
        var line = 0
        var count = 0
        val rest = text.substring(done.length)
        val parsed = markdown(rest) { at, size -> line = at; count = size }
        val all = blocks + parsed
        if (line > 0) {
            var end = 0
            repeat(line) { end = rest.indexOf('\n', end) + 1 }
            done += rest.substring(0, end)
            blocks = blocks + parsed.subList(0, count)
        }
        return all
    }
}

private fun cells(line: String) = line.trim().removePrefix("|").removeSuffix("|").split(Regex("""(?<!\\)\|""")).map { inline(it.trim().replace("\\|", "|")) }

private val INLINE = Regex(
    listOf(
        """(`+)(.+?)\1""",
        """!?\[((?:[^\[\]]|\[[^\]]*])*)]\(\s*<?([^)\s>]+)>?(?:\s+"[^"]*")?\s*\)""",
        """<(https?://[^>\s]+)>""",
        """(https?://[^\s<>)\]]+[^\s<>)\].,:;!?'"])""",
        """\*\*(?=\S)(.+?)(?<=\S)\*\*""",
        """(?<![\w_])__(?=\S)(.+?)(?<=\S)__(?![\w_])""",
        """~~(?=\S)(.+?)(?<=\S)~~""",
        """\*(?=[^\s*])(.+?)(?<=[^\s*])\*""",
        """(?<![\w_])_(?=[^\s_])(.+?)(?<=[^\s_])_(?![\w_])""",
        """\\([\\`*_{}\[\]()#+\-.!|~>])""",
    ).joinToString("|"),
    RegexOption.DOT_MATCHES_ALL,
)

fun inline(text: String, under: Span = Span("")): List<Span> {
    val spans = mutableListOf<Span>()
    var from = 0
    fun plain(part: String) {
        if (part.isNotEmpty()) spans += under.copy(text = part)
    }
    for (match in INLINE.findAll(text)) {
        plain(text.substring(from, match.range.first))
        from = match.range.last + 1
        val g = match.groups
        when {
            g[2] != null -> spans += under.copy(text = g[2]!!.value.removeSurrounding(" "), code = true)
            g[4] != null -> spans += inline(g[3]!!.value.ifEmpty { g[4]!!.value }, under.copy(url = g[4]!!.value))
            g[5] != null -> spans += under.copy(text = g[5]!!.value, url = g[5]!!.value)
            g[6] != null -> spans += under.copy(text = g[6]!!.value, url = g[6]!!.value)
            g[7] != null -> spans += inline(g[7]!!.value, under.copy(bold = true))
            g[8] != null -> spans += inline(g[8]!!.value, under.copy(bold = true))
            g[9] != null -> spans += inline(g[9]!!.value, under.copy(strike = true))
            g[10] != null -> spans += inline(g[10]!!.value, under.copy(italic = true))
            g[11] != null -> spans += inline(g[11]!!.value, under.copy(italic = true))
            else -> plain(g[12]!!.value)
        }
    }
    plain(text.substring(from))
    return spans
}
