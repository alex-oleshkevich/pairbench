package dev.pairbench

import kotlinx.serialization.Serializable
import kotlinx.serialization.builtins.ListSerializer
import org.junit.Assert.assertEquals
import org.junit.Test
import java.io.File

class KeysTest {
    @Serializable private data class Case(val text: String, val out: String? = null, val keys: List<String> = emptyList())

    private val keys = JSON.decodeFromString(Keys.serializer(), File("../../words/keys.json").readText())
    private fun chars(count: Int) = "aB3dE5gH7jK9mN1pQ2rS4tU6vW8xY0z".repeat(3).take(count)
    private val github = "ghp_${chars(36)}"

    @Test fun `keys leave their names in a pasted text`() {
        val own = mapOf(
            "{openrouter}" to "sk-or-v1-${"0123456789abcdef".repeat(4)}", "{github}" to github, "{github2}" to "ghp_9${chars(35)}",
            "{groq}" to "gsk_${chars(52)}", "{google}" to "AIza${chars(35)}",
        )
        for (case in JSON.decodeFromString(ListSerializer(Case.serializer()), File("../../web/tests/keys.json").readText())) {
            val full = own.entries.fold(case.text) { text, (name, value) -> text.replace(name, value) }
            val (text, found) = keys.take(full)
            assertEquals(case.out ?: full, text)
            assertEquals(case.keys, found.map { "${it.name} ${it.site}" })
        }
        assertEquals("@secret:OWN" to emptyList<Key>(), keys.take(github, mapOf("OWN" to github)))
    }

    @Test fun `only what one change put in is a paste`() {
        fun put(before: String, selected: String, after: String, new: String) = insertedIn(before + selected + after, before.length until before.length + selected.length, new)
        assertEquals(null, put(github.dropLast(1), "", "", github))
        assertEquals(null, put(github, " more", "", github))
        assertEquals(null, put("", github, "", github))
        assertEquals(4 until 4 + github.length, put("Use ", "", " now", "Use $github now"))
        assertEquals(4 until 8 + github.length, put("Use ", "", " git", "Use $github git"))
        assertEquals(0 until 21, put("", "DB_PASSWORD=longpass2", "", "DB_PASSWORD=longpass3"))
        assertEquals(6 until 16, insertedIn("Write teh", 9 until 9, "Write thewordsss"))
    }

    @Test fun `a name is told from a longer one`() {
        assertEquals(false, namesSecret("@secret:KEY_2", "KEY"))
        assertEquals("x @secret:KEY_2", renamed("@secret:KEY @secret:KEY_2", "KEY", "x"))
        assertEquals("KEY_3", free("KEY") { it != "KEY_3" })
    }
}
