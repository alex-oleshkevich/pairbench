package dev.pairbench

import dev.pairbench.ui.Offered
import dev.pairbench.ui.Glyph
import dev.pairbench.ui.names
import dev.pairbench.ui.parts
import dev.pairbench.ui.search
import dev.pairbench.ui.spots
import kotlinx.serialization.json.JsonElement
import org.junit.Assert.*
import org.junit.Test

private fun said(value: JsonElement) = value.toString()

class PlacesTest {
    @Test fun `links that pair`() {
        assertEquals(Entrance("https://bench.example", "ab12"), entrance("pairbench://pair?host=bench.example&code=ab12"))
        assertEquals(Entrance("http://10.0.0.2:8080", "7"), entrance("pairbench://pair?host=http%3A%2F%2F10.0.0.2%3A8080&code=7"))
        assertEquals(Entrance("http://h:1", null), entrance("pairbench://pair?host=h:1&code=%0A"))
        assertNull(entrance("pairbench://pair?code=ab"))
        assertNull(entrance("pairbench://pair?host=pairbench://pair?host=x"))
        assertNull(entrance("pairbench://pair?host=%zz"))
        assertEquals(Entrance("http://192.168.0.2", "c0"), entrance("http://192.168.0.2/#pair=c0"))
    }

    @Test fun `the wire of what is new`() {
        assertEquals("""{"of":{"session":"s","what":"files"}}""", said(dev.pairbench.of("s", json("files"))))
        assertEquals("""{"of":{"session":"s","dir":"/b","what":"pull"}}""", said(dev.pairbench.of("s", json("pull"), "/b")))
        assertEquals("""{"own":{"import":{"session":"s","file":"/f"}}}""", said(Out.import("s", "/f")))
        assertEquals("""{"add_folder":"/b"}""", said(Do.addFolder("/b")))
        assertEquals("""{"drop_folder":"/b"}""", said(Do.dropFolder("/b")))
        assertEquals("""{"limit":null}""", said(Do.limit(null)))
        assertEquals("""{"review":null}""", said(Do.review()))
        assertEquals("\"side_chat\"", said(Do.sideChat))
        assertEquals("""{"about":{"project":"/p","what":{"sources":null}}}""", said(named("about", json(mapOf("project" to "/p", "what" to mapOf("sources" to null))))))
        assertEquals("""{"rules":null}""", said(named("rules")))
        assertEquals("\"flows\"", said(named("flows")))
        val notes = listOf(Note("a.rs", 3, 5, false, 0, 2, "why"), Note("b.rs", 7, 7, true, 1, 1, "no"))
        assertEquals(
            """{"verdict":"comment","text":"t","comments":[[{"path":"a.rs","line":5,"old":false,"start":[false,3]},"why"],[{"path":"b.rs","line":7,"old":true,"start":null},"no"]]}""",
            said(review("comment", " t ", notes)),
        )
    }

    @Test fun `what the host and workers send`() {
        val head = JSON.decodeFromString<Head>("""{"meta":{"extra":[{"dir":"/b"}],"limit":2.5,"limit_hit":true,"last_end":{"failed":"no"}},"limits":[{"minutes":300,"used":100.0,"resets":50,"full":false}]}""")
        assertEquals("/b", head.meta.extra.single().dir)
        assertEquals("no", head.meta.failed)
        assertNull(JSON.decodeFromString<Head>("""{"meta":{"last_end":"completed"}}""").meta.failed)
        assertEquals(110L, reset(head.limits, 10))
        assertNull(reset(head.limits, 60))
        val flows = JSON.decodeFromString<Flows>("""{"flows":[{"project":"/p","file":"a.yaml","flow":{"name":"n","when":{"schedule":"daily 9"},"steps":[{"name":null,"run":"ls\nx","agent":null}]}}],"runs":[]}""")
        assertEquals(listOf(Words(R.string.cause_schedule, listOf(Words(R.string.at_time, listOf(Words(R.string.every_day), "9:00"))))), causes(flows.flows[0].flow))
        assertEquals("ls", title(flows.flows[0].flow!!.steps[0]))
        val remark = JSON.decodeFromString<Remark>("""{"place":["src/a.rs",null],"thread":{"id":"t","resolvable":true}}""")
        assertEquals("src/a.rs" to null, remark.path to remark.line)
    }

    @Test fun `words of workflows`() {
        assertEquals(Words(R.string.every_minutes, listOf("15")), schedule("every 15m"))
        assertEquals(Words(R.string.at_time, listOf(Words(R.string.on_days, listOf(listOf(Words(R.string.weekday_mon), Words(R.string.weekday_fri)))), "10:30")), schedule("Mon,Friday 10:30"))
        assertEquals(Words(R.string.by_pull, listOf("#12")), cause("pull #12"))
        assertEquals(Words(R.string.on_schedule), cause("workdays 09:00"))
        assertEquals(Words(R.string.by_hand), cause(""))
        val run = FlowRun("r", "/p", "a", state = "waiting", done = listOf(StepDone()))
        assertEquals(listOf("done", "waiting", "pending"), (0..2).map { stateOf(run, it) })
        assertEquals("failed", stateOf(run.copy(state = "failed", done = listOf(StepDone(failed = true))), 0))
        assertEquals("done", stateOf(run.copy(state = "failed"), 0))
        assertEquals(Words(R.string.minutes, listOf(2L)), took(0, 100))
    }

    @Test fun `documents and issues`() {
        val root = tree(listOf("README.md", "docs/a.md", "docs/deep/b.md"))
        assertEquals(listOf("README.md"), root.files)
        assertEquals(listOf("docs/deep/b.md"), root.folders.getValue("docs").folders.getValue("deep").files)
        assertEquals("docs/b.md", target("docs/x/a.md", "../b.md"))
        assertEquals("b.md", target("docs/a.md", "/b.md"))
        assertEquals("*(picture: схема)* *(no picture)*", unpictured("![схема](x.png) <img src=x>") { if (it.isEmpty()) "no picture" else "picture: $it" })
        assertTrue(names("Правка #1", "#1"))
        assertFalse(names("Правка #12", "#1"))
        assertEquals(listOf("a\n/p", "a\n/q"), spots(listOf(Worker("a", projects = listOf("/p", "/q")))).map { it.key })
    }

    @Test fun `the palette finds by every word`() {
        fun of(label: String, about: String = "") = Offered(Glyph.File, label, about) {}
        val commands = listOf(of("Новая сессия"), of("Настройки"))
        val hits = listOf(of("сказано"))
        assertEquals(commands, search("", commands, emptyList(), listOf(of("a")), emptyList()))
        assertEquals(listOf("a.rs", "сказано"), search("src RS", commands, emptyList(), listOf(of("a.rs", "src/a.rs")), hits).map { it.label })
    }

    @Test fun `a page of the agent stands by itself`() {
        fun tool(input: String, status: String = "done") = JSON.decodeFromString<Item>("""{"id":"t","kind":"tool","name":"pairbench · show","status":"$status","input":$input}""")
        assertEquals(Page("T", "<b>"), shownPage(tool("""{"title":"T","html":"<b>"}""")))
        assertEquals(Page("", "<i>"), shownPage(tool("""{"arguments":{"html":"<i>"}}""")))
        assertNull(shownPage(tool("""{"html":"<b>"}""", "failed")))
        assertNull(shownPage(tool("null")))
        val entries = listOf(Entry(Item("a", "tool")), Entry(tool("""{"html":"x"}""")), Entry(Item("b", "tool")))
        assertEquals(listOf(true, false, true), parts(entries).map { it.deeds })
        val page = sealed("<script>1</script>", true)
        assertTrue(page.indexOf("default-src 'none'") < page.indexOf("<script>"))
    }

    @Test fun `secrets`() {
        fun kind(subject: String, detail: String) = RequestKind("other", subject = subject, detail = detail)
        assertEquals(SecretAsk(true, "K", "api.x.io"), secretAsk(kind("secret-new", """{"name":"K","site":"https://api.x.io/v1"}""")))
        assertEquals(SecretAsk(false, "K", ""), secretAsk(kind("secret-give", """{"name":"K","why":"w"}""")))
        assertNull(secretAsk(kind("secret-new", "not json")))
        assertNull(secretAsk(kind("other", "{}")))
        assertEquals(listOf("a.io", "b.io"), sites(" https://a.io/x, b.io ,"))
        assertEquals(listOf("A"), usedSecrets(mapOf("x" to "Bearer \${secret:A}", "y" to "\${secret:A}")))
        assertEquals(Triple("my-skill", "Делает: всё", "Текст"), pasted("---\nname: my skill\ndescription: >\n  Делает:\n  всё\n---\n\nТекст"))
        assertNull(pasted("Просто текст"))
    }

    @Test fun `small things of settings`() {
        assertEquals(Words(R.string.dirty, listOf(3L)), whyKept("3 files are not committed."))
        assertEquals(Words(R.string.as_is, listOf("как есть")), whyKept("как есть"))
        assertEquals(Words(R.string.size_kb, listOf(1.5)), size(1500))
        assertEquals(Words(R.string.size_b, listOf("999")), size(999))
        assertEquals(Words(R.string.duration_hours_minutes, listOf(1L, 1L)), duration(3660))
    }
}
