package dev.pairbench

import dev.pairbench.ui.errorLines
import dev.pairbench.ui.here
import dev.pairbench.ui.local
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class BrowserTest {
    @Test
    fun onlyAPageOfTheWorkerOpensAtTheHost() {
        assertNull(local("https://example.com/"))
        assertEquals("http://host.lan:41000/a?b=1#c", here(local("http://localhost:3000/a?b=1#c")!!, "https://host.lan:8443", 41000))
    }

    @Test
    fun errorsAreWhatGoesToTheAgent() {
        val record = JSON.parseToJsonElement(
            """{"lines":[{"level":"info","text":"hi","place":""},{"level":"error","text":"boom","place":"a.js:1"}],
            "loads":[{"method":"GET","url":"/x","status":404,"failure":""},{"method":"GET","url":"/y","status":200,"failure":""}]}""",
        ).jsonObject
        assertEquals("boom (a.js:1)\nGET /x: 404", errorLines(record))
    }
}
