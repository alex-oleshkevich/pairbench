package dev.pairbench

import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.w3c.dom.Element
import java.io.File
import javax.xml.parsers.DocumentBuilderFactory

class WordsTest {
    private val meant = setOf<String>()

    private fun Element.children() = (0 until childNodes.length).mapNotNull { childNodes.item(it) as? Element }

    // In the form of the web client: {0} for what varies, and no escapes of Android.
    private fun plain(text: String): String {
        var next = 0
        return text.replace("\\'", "'").replace("\\\"", "\"").replace("\\n", "\n").replace("%%", "%")
            .replace(Regex("""%(?:(\d+)\$)?[sd]""")) { found -> "{${found.groupValues[1].toIntOrNull()?.minus(1) ?: next++}}" }
    }

    private fun strings(folder: String): Map<String, String> {
        val document = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(File("src/main/res/$folder/strings.xml"))
        return document.documentElement.children().filter { it.tagName == "string" }.associate { it.getAttribute("name") to plain(it.textContent) }
    }

    @Test fun `the same Russian words have the same English as in the web client`() {
        val web = File("../../web/src/en").listFiles().orEmpty().filter { it.extension == "json" }
            .flatMap { JSON.parseToJsonElement(it.readText()).jsonObject.entries }
            .groupBy({ it.key }, { it.value.jsonPrimitive.content })
        assertTrue("the words of the web client are not there", web.isNotEmpty())
        val english = strings("values-en")
        val apart = strings("values").mapNotNull { (name, russian) ->
            val theirs = web[russian] ?: return@mapNotNull null
            if (name in meant || english[name] in theirs) null else "$name: ${english[name]} != $theirs"
        }
        assertEquals("", apart.joinToString("\n"))
    }
}
