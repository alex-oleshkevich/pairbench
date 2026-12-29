package dev.pairbench

const val DEFAULT = -1
const val RGB = 0x1000000
const val BOLD = 1
const val DIM = 2
const val ITALIC = 4
const val UNDERLINE = 8
const val INVERSE = 16
const val HIDDEN = 32
const val STRIKE = 64

/** A colour is [DEFAULT], one of 256, or [RGB] plus 24 bits. A code of 0 is the second half of a wide character. */
data class Cell(val code: Int = ' '.code, val fg: Int = DEFAULT, val bg: Int = DEFAULT, val flags: Int = 0)

private const val SCROLLBACK = 3000
private const val GRAPHICS = "◆▒␉␌␍␊°±␤␋┘┐┌└┼⎺⎻─⎼⎽├┤┴┬│≤≥π≠£·"

class Term(columns: Int, rows: Int, private val reply: (String) -> Unit = {}) {
    var columns = columns
        private set
    var rows = rows
        private set
    val history = ArrayDeque<Array<Cell>>()
    private var main = grid()
    private var other = grid()
    private var screen = main
    var x = 0
        private set
    var y = 0
        private set
    private var wrap = false
    private var top = 0
    private var bottom = rows - 1
    private var fg = DEFAULT
    private var bg = DEFAULT
    private var flags = 0
    private var saved = IntArray(5) { if (it == 2 || it == 3) DEFAULT else 0 }
    private var graphics = false
    private var autowrap = true
    private var origin = false
    var cursorShown = true
        private set
    var applicationCursor = false
        private set
    var bracketedPaste = false
        private set
    val alternate get() = screen === other

    private var state = 0
    private val params = StringBuilder()
    private var need = 0
    private var point = 0
    private var high = false

    private fun blank() = Array(columns) { Cell(bg = bg) }
    private fun grid() = MutableList(rows) { Array(columns) { Cell() } }

    fun line(row: Int): Array<Cell> = screen[row]

    /** Line `0` is the oldest of the history; the screen follows it. */
    fun at(index: Int): Array<Cell> = if (index < history.size) history[index] else screen[index - history.size]
    val length get() = (if (alternate) 0 else history.size) + rows

    fun text(row: Int) = line(row).filter { it.code != 0 }.joinToString("") { String(Character.toChars(it.code)) }.trimEnd()

    fun write(bytes: ByteArray) {
        for (byte in bytes) {
            val b = byte.toInt() and 0xff
            if (need > 0) {
                if (b and 0xc0 == 0x80) {
                    point = (point shl 6) or (b and 0x3f)
                    if (--need == 0) take(if (Character.isValidCodePoint(point)) point else 0xfffd)
                    continue
                }
                need = 0
                take(0xfffd)
            }
            when {
                b < 0x80 -> take(b)
                b and 0xe0 == 0xc0 -> { need = 1; point = b and 0x1f }
                b and 0xf0 == 0xe0 -> { need = 2; point = b and 0x0f }
                b and 0xf8 == 0xf0 -> { need = 3; point = b and 0x07 }
                else -> take(0xfffd)
            }
        }
    }

    fun write(text: String) = write(text.toByteArray())

    fun reset() {
        state = 0
        need = 0
        history.clear()
        fg = DEFAULT
        bg = DEFAULT
        flags = 0
        main = grid()
        other = grid()
        screen = main
        x = 0
        y = 0
        wrap = false
        top = 0
        bottom = rows - 1
        graphics = false
        autowrap = true
        origin = false
        cursorShown = true
        applicationCursor = false
        bracketedPaste = false
    }

    // ponytail: lines are cut or padded, not reflowed; reflow if rotating a phone loses too much.
    fun resize(width: Int, height: Int) {
        if (width == columns && height == rows) return
        columns = width
        while (main.size > height) {
            if (y < main.size - 1 && screen === main) main.removeAt(main.size - 1) else { keep(main.removeAt(0)); if (screen === main) y-- }
        }
        while (other.size > height) other.removeAt(other.size - 1)
        rows = height
        for (grid in listOf(main, other)) {
            for (i in grid.indices) grid[i] = Array(width) { grid[i].getOrElse(it) { Cell() } }
            while (grid.size < height) grid.add(Array(width) { Cell() })
        }
        x = x.coerceIn(0, width - 1)
        y = y.coerceIn(0, height - 1)
        top = 0
        bottom = height - 1
        wrap = false
    }

    private fun keep(line: Array<Cell>) {
        history.addLast(line)
        if (history.size > SCROLLBACK) history.removeFirst()
    }

    private fun take(c: Int) {
        when (state) {
            0 -> if (c < 32 || c == 127) control(c) else print(c)
            1 -> escape(c)
            2 -> if (c < 32) control(c) else if (c in 0x40..0x7e) { state = 0; csi(c.toChar()) } else if (params.length < 64) params.appendCodePoint(c)
            3 -> if (c == 7) state = 0 else if (c == 27) state = 4
            4 -> state = if (c == '\\'.code) 0 else 3
            5 -> { graphics = c == '0'.code; state = 0 }
            6 -> state = 0
        }
    }

    private fun control(c: Int) {
        when (c) {
            8 -> { x = maxOf(0, x - 1); wrap = false }
            9 -> x = minOf(columns - 1, (x / 8 + 1) * 8)
            10, 11, 12 -> down()
            13 -> { x = 0; wrap = false }
            27 -> state = 1
            24, 26 -> state = 0
        }
    }

    private fun escape(c: Int) {
        state = 0
        when (c.toChar()) {
            '[' -> { state = 2; params.clear() }
            ']', 'P', '_', '^', 'X' -> state = 3
            '(' -> state = 5
            ')', '*', '+', '#', '%' -> state = 6
            '7' -> save()
            '8' -> restore()
            'D' -> down()
            'E' -> { x = 0; down() }
            'M' -> if (y == top) scroll(-1) else y = maxOf(0, y - 1)
            'c' -> reset()
        }
    }

    private fun print(code: Int) {
        val c = if (graphics && code in 0x60..0x7e) GRAPHICS[code - 0x60].code else code
        val width = width(c)
        if (width == 0) return
        if (wrap && autowrap) { x = 0; down() }
        wrap = false
        if (width == 2 && x == columns - 1) {
            if (!autowrap) return
            screen[y][x] = Cell(bg = bg)
            x = 0
            down()
        }
        screen[y][x] = Cell(c, fg, bg, flags)
        if (width == 2 && x + 1 < columns) screen[y][x + 1] = Cell(0, fg, bg, flags)
        if (x + width < columns) x += width else { x = columns - 1; wrap = true }
    }

    private fun down() {
        wrap = false
        if (y == bottom) scroll(1) else y = minOf(rows - 1, y + 1)
    }

    private fun scroll(by: Int, from: Int = top) {
        repeat(minOf(Math.abs(by), bottom - from + 1)) {
            if (by > 0) {
                val gone = screen.removeAt(from)
                if (from == 0 && screen === main) keep(gone)
                screen.add(bottom, blank())
            } else {
                screen.removeAt(bottom)
                screen.add(from, blank())
            }
        }
    }

    private fun save() {
        saved = intArrayOf(x, y, fg, bg, flags)
    }

    private fun restore() {
        x = saved[0].coerceAtMost(columns - 1)
        y = saved[1].coerceAtMost(rows - 1)
        fg = saved[2]
        bg = saved[3]
        flags = saved[4]
        wrap = false
    }

    private fun move(column: Int, row: Int) {
        x = column.coerceIn(0, columns - 1)
        y = if (origin) row.coerceIn(top, bottom) else row.coerceIn(0, rows - 1)
        wrap = false
    }

    private fun erase(row: Int, from: Int, to: Int) {
        for (i in maxOf(0, from) until minOf(columns, to)) screen[row][i] = Cell(bg = bg)
    }

    private fun csi(final: Char) {
        val mark = params.firstOrNull()?.takeIf { it in "?><=" }
        val text = params.drop(if (mark != null) 1 else 0).toString()
        if (text.any { it in ' '..'/' }) return
        val all = text.split(';', ':').map { it.toIntOrNull()?.coerceAtMost(65535) ?: 0 }
        fun n(i: Int = 0) = maxOf(1, all.getOrElse(i) { 0 })
        val first = all[0]
        if (mark == '?') {
            if (final == 'h' || final == 'l') all.forEach { mode(it, final == 'h') }
            return
        }
        if (mark != null) {
            if (mark == '>' && final == 'c') reply("\u001b[>0;0;0c")
            return
        }
        val base = if (origin) top else 0
        when (final) {
            'A' -> move(x, maxOf(if (y >= top) top else 0, y - n()))
            'B', 'e' -> move(x, minOf(if (y <= bottom) bottom else rows - 1, y + n()))
            'C', 'a' -> move(x + n(), y)
            'D' -> move(x - n(), y)
            'E' -> move(0, y + n())
            'F' -> move(0, y - n())
            'G', '`' -> move(n() - 1, y)
            'H', 'f' -> move(n(1) - 1, base + n() - 1)
            'd' -> move(x, base + n() - 1)
            'J' -> {
                wrap = false
                when (first) {
                    0 -> { erase(y, x, columns); for (r in y + 1 until rows) erase(r, 0, columns) }
                    1 -> { erase(y, 0, x + 1); for (r in 0 until y) erase(r, 0, columns) }
                    2 -> for (r in 0 until rows) erase(r, 0, columns)
                    3 -> history.clear()
                }
            }
            'K' -> { wrap = false; erase(y, if (first == 0) x else 0, if (first == 1) x + 1 else columns) }
            'L' -> if (y in top..bottom) scroll(-n(), y)
            'M' -> if (y in top..bottom) {
                repeat(minOf(n(), bottom - y + 1)) { screen.removeAt(y); screen.add(bottom, blank()) }
            }
            'P' -> {
                val line = screen[y]
                val by = minOf(n(), columns - x)
                for (i in x until columns) line[i] = if (i + by < columns) line[i + by] else Cell(bg = bg)
            }
            '@' -> {
                val line = screen[y]
                val by = minOf(n(), columns - x)
                for (i in columns - 1 downTo x) line[i] = if (i - by >= x) line[i - by] else Cell(bg = bg)
            }
            'X' -> erase(y, x, x + n())
            'S' -> scroll(n())
            'T' -> scroll(-n())
            'b' -> if (x > 0) { val last = screen[y][if (wrap) x else x - 1].code; repeat(minOf(n(), columns * rows)) { print(last) } }
            'r' -> {
                val from = n() - 1
                val to = (if (all.getOrElse(1) { 0 } == 0) rows else all[1]) - 1
                if (from < to && to < rows) { top = from; bottom = to; move(0, base) }
            }
            's' -> save()
            'u' -> restore()
            'm' -> style(all)
            'n' -> if (first == 6) reply("\u001b[${y + 1 - base};${x + 1}R") else if (first == 5) reply("\u001b[0n")
            'c' -> reply("\u001b[?1;2c")
        }
    }

    private fun mode(mode: Int, on: Boolean) {
        when (mode) {
            1 -> applicationCursor = on
            6 -> { origin = on; move(0, if (on) top else 0) }
            7 -> autowrap = on
            25 -> cursorShown = on
            47, 1047 -> swap(on)
            1048 -> if (on) save() else restore()
            1049 -> { if (on) save(); swap(on); if (!on) restore() }
            2004 -> bracketedPaste = on
        }
    }

    private fun swap(on: Boolean) {
        if (on == alternate) return
        if (on) other = grid()
        screen = if (on) other else main
        top = 0
        bottom = rows - 1
    }

    private fun style(all: List<Int>) {
        var i = 0
        while (i < all.size) {
            when (val code = all[i]) {
                0 -> { flags = 0; fg = DEFAULT; bg = DEFAULT }
                1 -> flags = flags or BOLD
                2 -> flags = flags or DIM
                3 -> flags = flags or ITALIC
                4 -> flags = flags or UNDERLINE
                7 -> flags = flags or INVERSE
                8 -> flags = flags or HIDDEN
                9 -> flags = flags or STRIKE
                22 -> flags = flags and (BOLD or DIM).inv()
                23 -> flags = flags and ITALIC.inv()
                24 -> flags = flags and UNDERLINE.inv()
                27 -> flags = flags and INVERSE.inv()
                28 -> flags = flags and HIDDEN.inv()
                29 -> flags = flags and STRIKE.inv()
                in 30..37 -> fg = code - 30
                in 40..47 -> bg = code - 40
                in 90..97 -> fg = code - 90 + 8
                in 100..107 -> bg = code - 100 + 8
                39 -> fg = DEFAULT
                49 -> bg = DEFAULT
                38, 48 -> {
                    var colour: Int? = null
                    if (all.getOrNull(i + 1) == 5 && i + 2 < all.size) {
                        colour = all[i + 2].coerceIn(0, 255)
                        i += 2
                    } else if (all.getOrNull(i + 1) == 2 && i + 4 < all.size) {
                        colour = RGB or ((all[i + 2] and 255) shl 16) or ((all[i + 3] and 255) shl 8) or (all[i + 4] and 255)
                        i += 4
                    }
                    if (colour != null) if (code == 38) fg = colour else bg = colour
                }
            }
            i++
        }
    }
}

fun width(c: Int): Int {
    val type = Character.getType(c).toByte()
    if (type == Character.NON_SPACING_MARK || type == Character.ENCLOSING_MARK || type == Character.FORMAT) return 0
    val wide = c in 0x1100..0x115f || c in 0x2e80..0xa4cf || c in 0xac00..0xd7a3 || c in 0xf900..0xfaff ||
        c in 0xfe30..0xfe4f || c in 0xff00..0xff60 || c in 0xffe0..0xffe6 || c in 0x1f300..0x1f64f ||
        c in 0x1f900..0x1f9ff || c in 0x20000..0x3fffd
    return if (wide) 2 else 1
}

private val BASIC = intArrayOf(
    0x21272a, 0xe06c75, 0x8fbf7f, 0xd9b36c, 0x6ea8e0, 0xc08ad8, 0x5fbfc0, 0xcfd6d8,
    0x6b777c, 0xff8b92, 0xa8dc96, 0xf0cb84, 0x8cc2f5, 0xdaa6ee, 0x7ddada, 0xffffff,
)

fun rgb(colour: Int, default: Int): Int = when {
    colour == DEFAULT -> default
    colour >= RGB -> colour and 0xffffff
    colour < 16 -> BASIC[colour]
    colour < 232 -> {
        val n = colour - 16
        fun level(v: Int) = if (v == 0) 0 else 55 + v * 40
        (level(n / 36) shl 16) or (level(n / 6 % 6) shl 8) or level(n % 6)
    }
    else -> (8 + (colour - 232) * 10) * 0x010101
}
