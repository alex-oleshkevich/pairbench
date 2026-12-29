package dev.pairbench

data class Line(val kind: Char, val old: Int, val new: Int, val text: String)

class DiffFile(var path: String) {
    var from: String? = null
    var status = "modified"
    var binary = false
    val lines = mutableListOf<Line>()
    var added = 0
    var removed = 0
}

private val ESCAPES = mapOf('a' to 7, 'b' to 8, 't' to 9, 'n' to 10, 'v' to 11, 'f' to 12, 'r' to 13)

// git quotes unusual names like a C string with bytes in octal.
private fun name(written: String): String {
    if (!written.startsWith('"')) return written.removeSuffix("\t")
    val bytes = java.io.ByteArrayOutputStream()
    for (m in Regex("""\\([0-7]{3})|\\(.)|([^\\]+)""").findAll(written.substring(1, written.lastIndexOf('"')))) {
        val (octal, escaped, plain) = m.destructured
        when {
            octal.isNotEmpty() -> bytes.write(octal.toInt(8))
            escaped.isNotEmpty() -> bytes.write(ESCAPES[escaped[0]] ?: escaped[0].code)
            else -> bytes.write(plain.toByteArray())
        }
    }
    return bytes.toString("UTF-8")
}

private fun bare(written: String) = name(written).replace(Regex("^[abciow]/"), "")

private fun headed(rest: String): String {
    var at = rest.indexOf(' ')
    while (at >= 0) {
        val right = bare(rest.substring(at + 1))
        if (bare(rest.substring(0, at)) == right) return right
        at = rest.indexOf(' ', at + 1)
    }
    return bare(rest.substring(rest.lastIndexOf(' ') + 1))
}

private val HUNK = Regex("""^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@""")

fun diff(text: String): List<DiffFile> {
    val files = mutableListOf<DiffFile>()
    var file: DiffFile? = null
    var old = 0
    var new = 0
    var oldLeft = 0
    var newLeft = 0
    for (line in text.split('\n')) {
        val own = file
        if (own != null && (oldLeft > 0 || newLeft > 0) && !line.startsWith("\\")) {
            val kind = line.firstOrNull().takeIf { it == '+' || it == '-' } ?: ' '
            own.lines += Line(kind, if (kind == '+') 0 else old, if (kind == '-') 0 else new, line.drop(1))
            if (kind != '+') { old++; oldLeft-- }
            if (kind != '-') { new++; newLeft-- }
            if (kind == '+') own.added++
            if (kind == '-') own.removed++
            continue
        }
        if (line.startsWith("diff --git ")) {
            file = DiffFile(headed(line.drop(11))).also(files::add)
            oldLeft = 0
            newLeft = 0
        } else if (own == null) continue
        else if (line.startsWith("@@ ")) {
            val at = HUNK.find(line)?.groupValues ?: continue
            old = at[1].toInt()
            oldLeft = at[2].ifEmpty { "1" }.toInt()
            new = at[3].toInt()
            newLeft = at[4].ifEmpty { "1" }.toInt()
            if (old > 1 || new > 1) own.lines += Line('@', 0, 0, line)
        } else if (line.startsWith("new file mode")) own.status = "added"
        else if (line.startsWith("deleted file mode")) own.status = "deleted"
        else if (line.startsWith("rename from ")) { own.status = "renamed"; own.from = name(line.drop(12)) }
        else if (line.startsWith("rename to ")) own.path = name(line.drop(10))
        else if (line.startsWith("+++ ") && line != "+++ /dev/null") own.path = bare(line.drop(4))
        else if (line.startsWith("Binary files ") || line == "GIT binary patch") own.binary = true
    }
    return files
}

sealed interface Shown {
    data class At(val index: Int) : Shown
    data class Gap(val from: Int, val to: Int) : Shown
}

/** Long unchanged runs are folded to three lines at either side. */
fun fold(lines: List<Line>, open: Set<Int>): List<Shown> {
    val shown = mutableListOf<Shown>()
    var i = 0
    while (i < lines.size) {
        var end = i
        while (end < lines.size && lines[end].kind == ' ') end++
        val folded = end - i > 8 && i !in open
        var at = i
        while (at < maxOf(end, i + 1)) {
            if (folded && at == i + 3) {
                shown += Shown.Gap(at, end - 3)
                at = end - 3
            }
            shown += Shown.At(at)
            at++
        }
        i = maxOf(end, i + 1)
    }
    return shown
}

fun quote(path: String, lines: List<Line>, remark: String): String {
    val current = lines.any { it.new > 0 }
    val numbers = lines.map { if (current) it.new else it.old }.filter { it > 0 }
    val place = when {
        numbers.isEmpty() -> ""
        numbers.first() == numbers.last() -> ":${numbers.first()}"
        else -> ":${numbers.first()}-${numbers.last()}"
    }
    val code = lines.filter { it.kind != '@' }.joinToString("\n") { "${it.kind}${it.text}" }
    val ticks = Regex("`+").findAll(code).maxOfOrNull { it.value.length + 1 } ?: 3
    val fence = "`".repeat(maxOf(3, ticks))
    return "$path$place\n${fence}diff\n$code\n$fence\n$remark"
}
