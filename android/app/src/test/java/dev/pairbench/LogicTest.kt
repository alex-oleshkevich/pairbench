package dev.pairbench

import dev.pairbench.ui.answers
import java.util.Locale
import dev.pairbench.ui.groups
import dev.pairbench.ui.parts
import dev.pairbench.ui.under
import dev.pairbench.ui.slug
import dev.pairbench.ui.typed
import kotlinx.serialization.json.decodeFromJsonElement
import org.junit.Assert.*
import org.junit.Test

private fun step(from: Long, to: Long, items: String, epoch: String = "e", all: Boolean = false) =
    JSON.decodeFromString<Step>("""{"epoch":"$epoch","from":$from,"to":$to,"update":{"session":"s","head":null,"items":$items,"all":$all}}""")

private fun whole(at: Int, id: String, text: String, kind: String = "assistant") = """[$at,{"whole":{"id":"$id","kind":"$kind","text":"$text"}}]"""

class CopyTest {
    @Test fun `steps are applied once and in order`() {
        val copy = Copy()
        assertFalse(copy.apply(step(1, 2, "[${whole(0, "a", "x")}]")))
        assertTrue(copy.apply(step(0, 2, "[${whole(0, "a", "Прив")}]", all = true)))
        val entry = copy.entries[0]
        val more = step(2, 3, """[[0,{"more":{"text":"ет","updated":5}}]]""")
        assertTrue(copy.apply(more))
        assertTrue(copy.apply(more))
        assertEquals("Привет", copy.entries[0].item.text)
        assertSame(entry, copy.entries[0])
        assertFalse("a step is missing", copy.apply(step(4, 5, "[]")))
        assertFalse("another life of the host", copy.apply(step(3, 4, "[]", epoch = "f")))
        assertEquals(Place("e", 3), copy.place)
        assertTrue(copy.apply(step(0, 1, "[${whole(0, "b", "новое")}]", epoch = "f", all = true)))
        assertEquals(listOf("b"), copy.entries.map { it.id })
    }

    @Test fun `the output of a tool grows`() {
        val copy = Copy()
        copy.apply(step(0, 1, """[[0,{"whole":{"id":"t","kind":"tool","status":"running"}}]]""", all = true))
        copy.apply(step(1, 2, """[[0,{"more":{"text":"ok","updated":1}}]]"""))
        assertEquals("ok", copy.entries[0].item.output)
    }

    @Test fun `deeds are grouped`() {
        val entries = listOf("user", "thought", "tool", "assistant", "tool").mapIndexed { i, k -> Entry(Item("$i", k)) }
        assertEquals(listOf(1, 2, 1, 1), parts(entries).map { it.entries.size })
    }

    @Test fun `compaction is offered for a long conversation that has rested`() {
        val worker = Worker("w", listOf(AgentInfo("claude", cools = true), AgentInfo("codex")), compact = "return")
        val meta = Meta(updated = 0, usage = Usage(context = 200_000))
        assertEquals(200_000L, cold(meta, "claude", worker, 4_201))
        assertNull(cold(meta, "claude", worker, 4_200))
        assertNull(cold(meta, "codex", worker, 4_201))
        assertNull(cold(meta, "claude", worker.copy(compact = "never"), 4_201))
        assertNull(cold(meta.copy(inTurn = true), "claude", worker, 4_201))
        assertNull(cold(meta.copy(usage = Usage(context = 199_999)), "claude", worker, 4_201))
    }
}

class AttachmentTest {
    @Test fun `what a message had attached is found again`() {
        val prompt = Queued("t", listOf("/s/files/abcdefgh-a.png"), "Приложен файл b: c.txt: /s/files/abcdefgh-b: c.txt\n\nterminal")
        assertEquals(listOf("/s/files/abcdefgh-a.png" to true, "/s/files/abcdefgh-b: c.txt" to false), attachments(prompt))
        assertEquals("a.png", fileName("/s/files/abcdefgh-a.png"))
    }

    @Test fun `a subagent keeps what it did and a task finds its call`() {
        val items = listOf(Item("a", "tool", tool = "agent", title = "look"), Item("b", "tool", parent = "a"), Item("c", "assistant"))
        val entries = items.map(::Entry)
        assertEquals(listOf("b"), under(entries)["a"]?.map { it.id })
        assertEquals(listOf("a", "c"), parts(entries).map { it.entries.single().id })
        assertEquals("a", calls(listOf(BackTask("1", "look", true)), items)["1"]?.id)
    }
}

class ArtifactTest {
    private fun call(id: String, input: String, status: String = "done", parent: String? = null) =
        Entry(Item(id, "tool", name = "pairbench · artifact", status = status, parent = parent, input = JSON.parseToJsonElement(input)))

    @Test fun `only the last version of an artifact has a card`() {
        val first = call("1", """{"action":"put","path":"out/app.apk"}""")
        val other = call("2", """{"arguments":{"action":"put","path":"/tmp/x","name":"report.html"}}""")
        assertEquals(mapOf("1" to "app.apk", "2" to "report.html"), cards(listOf(first, other)))
        val next = listOf(first, other, call("3", """{"action":"put","path":"app.apk"}"""))
        assertEquals(mapOf("2" to "report.html", "3" to "app.apk"), cards(next))
        assertEquals(listOf(true, false, false), parts(next, cards = cards(next)).map { it.deeds })
        assertEquals(mapOf("2" to "report.html"), cards(next + call("4", """{"action":"delete","name":"app.apk"}""")))
    }

    @Test fun `what was not handed over has no card`() {
        val put = """{"action":"put","path":"a.txt"}"""
        val all = listOf("running", "failed", "declined").map { call(it, put, it) } + call("p", put, parent = "9") + call("l", """{"action":"list"}""")
        assertEquals(emptyMap<String, String>(), cards(all))
    }
}

class WireTest {
    private fun same(expected: String, got: Any) = assertEquals(expected, got.toString())

    @Test fun `messages of a client are as wire ts says`() {
        same("""{"hello":{"token":"k"}}""", Out.hello("k"))
        same("""{"watch":{"s0":{"epoch":"e","number":3}}}""", Out.watch(mapOf("s0" to Place("e", 3))))
        same("""{"command":{"id":"1","worker":"w","what":{"ask":{"to":["s0","stop"]}}}}""", Out.command(Command("1", "w", Out.to("s0", Do.stop))))
        same("""{"ask":{"add_space":"/p"}}""", Out.addProject("/p"))
        same("""{"submit":{"prompt":{"text":"a","images":["/i.png"]},"when":"now","terminal":null}}""", Do.submit(Out.prompt("a", listOf("/i.png")), true))
        same("""{"own":{"switch":{"session":"s","to":{"agent":"codex","model":null,"effort":null}}}}""", Out.switch("s", "codex", null))
        same("""{"own":{"switch":{"session":"s","to":{"agent":"codex","model":"m","effort":"high"}}}}""", Out.switch("s", "codex", "m", "high"))
        same("""{"own":{"rewind":{"session":"s","item":"i0","files":true}}}""", Out.rewind("s", "i0", true))
        same("""{"models":{"model":"opus","team":{"kind":"single"},"tuning":{"effort":null,"fast":true}}}""", Do.models("opus", Tuning(null, true)))
        same(
            """{"ask":{"create":[{"dir":"/p","extra":[],"agent":"claude","mode":"smart","model":null,"team":{"kind":"single"},"tuning":{"effort":null,"fast":false},"place":"new_worktree"},{"text":"t"}]}}""",
            Out.create(Out.newSession("/p", "claude", "smart", true), Out.prompt("t")),
        )
        same("""{"send_now":{"at":0,"text":"x"}}""", Do.sendNow(0, "x"))
        same("""{"folder":null}""", Do.folder(null))
        same("""{"done":true}""", Do.done(true))
    }

    @Test fun `answers to an agent`() {
        same("""{"answer":{"request":"r","answer":{"allow":{"command":null}},"remember":"session"}}""", Do.answer("r", Answer.allow(), true))
        same("""{"deny":{"feedback":null}}""", Answer.deny())
        same("""{"deny":{"feedback":"no"}}""", Answer.deny("no"))
        same("""{"deny":{"feedback":"не так"}}""", Answer.deny("не так"))
        same("""{"option":"o"}""", Answer.option("o"))
        same("""{"questions":[["A","B"],["своё"],[]]}""", Answer.questions(answers(3, mapOf(0 to listOf("A", "B"), 1 to listOf("A")), mapOf(1 to "своё"))))
        same("""{"questions":[["A","своё"]]}""", Answer.questions(answers(1, mapOf(0 to listOf("A")), mapOf(0 to "своё"), setOf(0))))
        assertEquals("rm ⟨U+202E⟩a\nls", plain("rm \u202ea\r\nls"))
    }

    @Test fun `removing a worktree says whether its files go too`() {
        same("""{"tidy":{"path":"/w","files":false}}""", named("tidy", json(tidy("/w", false))))
    }

    @Test fun `questions without anything to tell are only a name`() {
        same(""""files"""", named("files"))
        same("""{"rules":null}""", named("rules"))
        same("""{"size":"a"}""", named("size", json("a")))
    }

    @Test fun `a request is read`() {
        val request = JSON.decodeFromString<Request>("""{"id":"r","title":"?","reason":"","kind":{"kind":"questions","questions":[{"id":"q","header":"h","text":"t","options":[["A","about"]],"multiple":true}]}}""")
        assertEquals("A", request.kind.questions[0].options[0][0])
        val head = JSON.decodeFromJsonElement<Head>(JSON.parseToJsonElement("""{"meta":{"in_turn":true,"model":null,"unknown":1},"current_model":null}"""))
        assertTrue(head.meta.inTurn)
    }

    @Test fun `what a person types as a host`() {
        assertEquals(Entrance("https://host.ts.net", null), entrance("host.ts.net"))
        assertEquals(Entrance("http://192.168.1.5:8080", null), entrance("192.168.1.5:8080/"))
        assertEquals(Entrance("https://bench.example", "c0de"), entrance("вот: https://bench.example/#pair=c0de"))
        assertEquals(Entrance("http://h:1", "ab"), entrance("pairbench://pair?url=http%3A%2F%2Fh%3A1%2F%23pair%3Dab"))
        assertNull(entrance("два слова"))
        assertNull(entrance(""))
    }

    @Test fun `small things`() {
        assertEquals("@src/a", typed("see @src/a"))
        assertEquals("/comp", typed("/comp"))
        assertEquals("", typed("see /tmp"))
        assertEquals("povtornaya-oplata", slug("Повторная оплата!"))
        assertNull(news(null, Row("s", state = "ready")))
        assertEquals(R.string.state_ready, news(Row("s", state = "running"), Row("s", state = "ready")))
        assertEquals(R.string.state_waiting, news(null, Row("s", state = "waiting")))
        assertNull(news(null, Row("s", state = "waiting"), told = true))
        assertEquals(R.string.state_waiting, news(Row("s", state = "running"), Row("s", state = "waiting"), told = true))
        assertNull(news(Row("s", state = "failed"), Row("s", state = "failed")))
        val rows = listOf(Row("a", folder = "pinned"), Row("b", folder = "later:200"), Row("c", archived = true), Row("d", project = "/p"), Row("e", beside = "a"), Row("f", folder = "later:50", project = "/p"))
        val groups = groups(rows, 100)
        assertEquals(listOf("a"), groups.pinned.map { it.id })
        assertEquals(listOf("b"), groups.later.map { it.id })
        assertEquals(listOf("c"), groups.done.map { it.id })
        assertEquals(listOf("/p" to listOf("d", "f")), groups.projects.map { it.first.second to it.second.map(Row::id) })
    }
}

class MarkdownTest {
    @Test fun `blocks`() {
        val blocks = markdown("# Заголовок\n\nАбзац с `кодом` и **жирным**\nвторая строка.\n\n- один\n- два\n  1. вложенный\n\n```rust\nlet a = 1;\n\n# не заголовок\n```\n\n| a | b |\n|---|:--|\n| 1 | 2 |\n\n> цитата\n---")
        assertEquals(
            listOf("Heading", "Paragraph", "Entry", "Entry", "Entry", "Code", "Table", "Quote", "Rule"),
            blocks.map { it.javaClass.simpleName },
        )
        assertEquals("let a = 1;\n\n# не заголовок", (blocks[5] as Block.Code).text)
        assertEquals(1, (blocks[4] as Block.Entry).depth)
        assertEquals(2, (blocks[6] as Block.Table).rows.size)
    }

    @Test fun `a growing text reads as a whole one and keeps what is finished`() {
        val text = "# A\n\nодин\nдва\n\n- a\n\n  ещё\n- b\n\n```kt\nx\n\ny\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n> q\r\n\r\nконец"
        val growing = Growing()
        for (end in 0..text.length) assertEquals(markdown(text.take(end)), growing.read(text.take(end)))
        val first = growing.read(text)
        assertSame(first[0], growing.read("$text и ещё")[0])
        assertEquals(markdown("other"), growing.read("other"))
    }

    @Test fun `an unfinished fence is code`() {
        assertEquals(listOf(Block.Code("", "a")), markdown("```\na"))
    }

    @Test fun `inline`() {
        assertEquals(
            listOf(Span("a "), Span("b", bold = true), Span(" "), Span("src/a.rs", url = "src/a.rs#L3"), Span(" snake_case_name 2 * 3 * 4")),
            inline("a **b** [src/a.rs](src/a.rs#L3) snake_case_name 2 * 3 * 4"),
        )
        assertEquals(Span("https://x.io/a", url = "https://x.io/a"), inline("см. https://x.io/a.")[1])
        assertEquals(listOf(Span("**not bold**", code = true)), inline("`**not bold**`"))
    }
}

class DiffTest {
    private val text = """diff --git a/src/a.rs b/src/a.rs
index 1..2 100644
--- a/src/a.rs
+++ b/src/a.rs
@@ -41,3 +41,3 @@ fn x
 keep
-old
+new
 tail
diff --git "a/\321\217.txt" "b/\321\217.txt"
new file mode 100644
--- /dev/null
+++ "b/\321\217.txt"
@@ -0,0 +1 @@
++++ not a header
\ No newline at end of file
diff --git a/old b/new
similarity index 100%
rename from old
rename to new
diff --git a/i.png b/i.png
Binary files a/i.png and b/i.png differ
"""

    @Test fun `files and lines`() {
        val files = diff(text)
        assertEquals(listOf("src/a.rs", "я.txt", "new", "i.png"), files.map { it.path })
        assertEquals(listOf('@', ' ', '-', '+', ' '), files[0].lines.map { it.kind })
        assertEquals(Line('-', 42, 0, "old"), files[0].lines[2])
        assertEquals(1 to 1, files[0].added to files[0].removed)
        assertEquals("added", files[1].status)
        assertEquals("+++ not a header", files[1].lines.single().text)
        assertEquals("old", files[2].from)
        assertTrue(files[3].binary)
    }

    @Test fun `long unchanged runs fold`() {
        val lines = List(20) { Line(' ', it + 1, it + 1, "") }
        assertEquals(Shown.Gap(3, 17), fold(lines, emptySet())[3])
        assertEquals(20, fold(lines, setOf(0)).size)
    }

    @Test fun `a remark quotes its lines`() {
        val lines = diff(text)[0].lines.subList(2, 4)
        assertEquals("src/a.rs:42\n```diff\n-old\n+new\n```\nпочему?", quote("src/a.rs", lines, "почему?"))
    }
}

class TermTest {
    private fun term(text: String, columns: Int = 10, rows: Int = 3) = Term(columns, rows).apply { write(text) }
    private fun Term.all() = (0 until rows).map(::text)

    @Test fun `text wraps and scrolls into history`() {
        val term = term("one\r\ntwo\r\nthree\r\nfour")
        assertEquals(listOf("two", "three", "four"), term.all())
        assertEquals(1, term.history.size)
        assertEquals(listOf("abcdefghij", "kl", ""), term("abcdefghijkl").all())
        assertEquals("the last column does not wrap yet", listOf("abcdefghij", "", ""), term("abcdefghij").all())
    }

    @Test fun `cursor and erasing`() {
        assertEquals(listOf("aXcde", "", ""), term("abcde\u001b[1;2HX").all())
        assertEquals(listOf("ab", "", ""), term("abcde\u001b[3G\u001b[K").all())
        assertEquals(listOf("", "", "z"), term("abc\r\ndef\u001b[2J\u001b[3;1Hz").all())
        assertEquals("ade", term("abcde\u001b[2G\u001b[2P").text(0))
        assertEquals("a  bc", term("abc\u001b[2G\u001b[2@").text(0))
        assertEquals("100%", term("  0%\r100%").text(0))
    }

    @Test fun `colours of 16, 256 and full depth`() {
        val line = term("\u001b[31ma\u001b[38;5;200mb\u001b[48;2;1;2;3mc\u001b[1;7md\u001b[0me").line(0)
        assertEquals(1, line[0].fg)
        assertEquals(200, line[1].fg)
        assertEquals(RGB or 0x010203, line[2].bg)
        assertEquals(BOLD or INVERSE, line[3].flags)
        assertEquals(Cell('e'.code), line[4])
        assertEquals(0xff0000, rgb(196, 0))
    }

    @Test fun `the alternate screen keeps the main one`() {
        val term = term("shell\u001b[?1049h\u001b[Hvim\r\n\r\n\r\n\r\n")
        assertTrue(term.alternate)
        assertEquals(0, term.history.size)
        term.write("\u001b[?1049l")
        assertEquals("shell", term.text(0))
        assertEquals(5, term.x)
    }

    @Test fun `scroll region and reverse index`() {
        assertEquals(listOf("a", "c", ""), term("a\r\nb\r\nc\u001b[2;3r\u001b[3;1H\n").all())
        assertEquals(listOf("", "a", "b"), term("a\r\nb\u001b[H\u001bM").all())
    }

    @Test fun `bytes may come cut anywhere`() {
        val term = Term(10, 2)
        for (byte in "я\u001b[32m界x\u001b]0;title\u0007!".toByteArray()) term.write(byteArrayOf(byte))
        assertEquals("я界x!", term.text(0))
        assertEquals(0, term.line(0)[2].code)
        assertEquals(5, term.x)
    }

    @Test fun `programs are answered and modes noticed`() {
        var said = ""
        val term = Term(10, 3) { said += it }
        term.write("ab\u001b[6n\u001b[?1h\u001b[?25l\u001b[?2004h")
        assertEquals("\u001b[1;3R", said)
        assertTrue(term.applicationCursor && !term.cursorShown && term.bracketedPaste)
    }

    @Test fun `resize keeps the last lines`() {
        val term = term("1\r\n2\r\n3")
        term.resize(5, 2)
        assertEquals(listOf("2", "3"), term.all())
        assertEquals(1, term.history.size)
        term.resize(12, 4)
        term.write("\r\n4")
        assertEquals(listOf("2", "3", "4", ""), term.all())
    }
}

class SidebarTest {
    @Test fun `a child stands below its parent, and its news lifts the family`() {
        val rows = listOf(
            Row("old", project = "/p", updated = 1),
            Row("other", project = "/p", updated = 5),
            Row("child", project = "/p", updated = 9, parent = "old"),
            Row("grand", project = "/p", updated = 2, parent = "child"),
            Row("elsewhere", project = "/q", updated = 7, parent = "old"),
            Row("orphan", project = "/p", updated = 3, parent = "gone"),
        )
        val groups = groups(rows, 100)
        assertEquals(listOf("/p", "/q"), groups.projects.map { it.first.second })
        assertEquals(listOf("old", "child", "grand", "other", "orphan"), groups.projects[0].second.map { it.id })
        assertEquals(listOf("elsewhere"), groups.projects[1].second.map { it.id })
        assertEquals(listOf(0, 1, 2, 0, 0), groups.projects[0].second.map { groups.depth[it.id] })
        assertEquals(0, groups.depth["elsewhere"])
    }
}

class SaidTest {
    private val said = Said(listOf("Stopped" to "Остановлено", "Side chat: {0}" to "Боковой чат: {0}", "{0} of {1} (x)" to "{1} и {0}", "Not done. {0}" to "Не сделано. {0!}", "no start of {0}" to "{0} не запущен", "no start of {0} in {1}: {2}" to "{0} не запущен в {1}: {2!}", "{0} is busy" to "{0} занят", "“{0}” failed:\n{1}" to "«{0}» упал:\n{1}"))

    @Test fun `exact entries, then the ones with places, else the text as it is`() {
        assertEquals("Остановлено", said.tr("Stopped"))
        assertEquals("Боковой чат: a $1 b\nc", said.tr("Side chat: a $1 b\nc"))
        assertEquals("2 и 1", said.tr("1 of 2 (x)"))
        assertEquals("Not stopped", said.tr("Not stopped"))
        assertEquals("A side chat: x", said.tr("A side chat: x"))
        assertEquals("Не сделано. Box занят", said.tr("Not done. Box is busy"))
        assertEquals("Боковой чат: Stopped", said.tr("Side chat: Stopped"))
        assertEquals("Не сделано. sh не запущен в /a: Остановлено", said.tr("Not done. no start of sh in /a: Stopped"))
        assertTrue(said.tr("Not done. ".repeat(999) + "Stopped").startsWith("Не сделано. ".repeat(4) + "Not done. "))
        assertEquals("Остановлено\nBox занят", said.tr("Stopped\nBox is busy"))
        assertEquals("«ls» упал:\nStopped\nx", said.tr("“ls” failed:\nStopped\nx"))
        assertEquals("Не сделано. {0}", said.tr("Not done. {0}"))
    }

    @Test fun `a title keeps the words of the person`() {
        val said = Said(listOf("Side chat: {0}" to "Боковой чат: {0}", "{0} (copy)" to "Копия: {0}", "{0} is not a git repository" to "{0} не git-репозиторий"))
        assertEquals("Боковой чат: a is not a git repository", titled("Side chat: a is not a git repository", said::tr))
        assertEquals("Копия: Боковой чат: a", titled("Side chat: a (copy)", said::tr))
        assertEquals("Копия: a (copy)", titled("a (copy) (copy)", said::tr))
        assertEquals("a is not a git repository", titled("a is not a git repository", said::tr))
    }

    @Test fun `mentions and money`() {
        assertEquals(
            listOf("""@terminal="terminal"""", """@pr={"pull":null}""", """@pr:12={"pull":12}"""),
            mentions("see @terminal, @pr and @pr:12. Not @prisma, @pr.md, a@pr or @terminal/x").map { "${it.first}=${it.second}" },
        )
        val russian = Locale.forLanguageTag("ru")
        assertEquals("< 0,01 $", money(0.0, russian))
        assertEquals("0,50 $", money(0.5, russian))
        assertEquals("< 0.01 $", money(0.004, Locale.ENGLISH))
    }

    @Test fun `a queued message keeps its files and other context`() {
        val file = "Приложен файл a.txt: /w/files/0abc1234-a.txt"
        assertEquals(listOf("/w/files/0abc1234-a.txt") to "issue text\n\nmore", carried("$file\n\nissue text\n\nmore"))
        assertEquals("new\n\nissue text", recontext("new", Queued("fix", context = "$file\n\nissue text")))
        assertEquals("", recontext("", Queued("see @terminal", context = "old screen")))
    }

    @Test fun `a long message is folded`() {
        assertEquals("short", folded("short"))
        assertEquals("x\n".repeat(19) + "x…", folded("x\n".repeat(50)))
    }

    @Test fun `review findings are read from their block`() {
        val text = "Two:\n```findings\n{\"place\":\"a.py:3\",\"level\":\"high\",\"title\":\"divides by zero\",\"fix\":\"check\"}\n```\nDone."
        val got = reviewed(text)!!
        assertEquals(listOf(Finding("a.py:3", "high", "divides by zero", "check")), got.list)
        assertEquals("\nDone.", got.after)
        assertNull(reviewed("```findings\nnot json\n```"))
        assertEquals(emptyList<Finding>(), reviewed("```findings\n{\"pla")!!.list)
    }

    @Test fun `a declined call keeps the answer of the person`() {
        val tool = Item(id = "t", kind = "tool", status = "declined", output = "The user declined this and said: add a test")
        assertEquals("add a test", reply(tool))
        assertEquals("shorter", reply(tool.copy(output = "The user wants changes to the plan: shorter")))
        assertTrue(refusal(tool.output!!))
        assertTrue(stopped(tool.copy(status = "failed", output = "The user doesn't want to proceed with this tool use.")))
    }

    @Test fun `a skipped step is not a finished one`() {
        assertEquals("skipped", stateOf(FlowRun("r", "p", "f", done = listOf(StepDone(skipped = true))), 0))
    }

    @Test fun `what Pairbench writes for the person is told apart`() {
        assertEquals("Continue." to false, written("Continue."))
        assertEquals("Pull request #3 needs work." to true, written("Pull request #3 needs work. It has conflicts."))
        assertNull(written("Continue. And add a test."))
    }

    @Test fun `a word that a keyboard composes is typed once`() {
        assertEquals(0 to "b", edited("  a", "  ab"))
        assertEquals(1 to "d", edited("  ac", "  ad"))
        assertEquals(1 to "", edited("  ", " "))
    }
}
