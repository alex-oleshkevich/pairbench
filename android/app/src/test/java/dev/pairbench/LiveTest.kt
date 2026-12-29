package dev.pairbench

import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.v2.createEmptyComposeRule
import androidx.test.core.app.ActivityScenario
import com.github.takahirom.roborazzi.ExperimentalRoborazziApi
import com.github.takahirom.roborazzi.captureScreenRoboImage
import dev.pairbench.ui.App
import org.junit.Assume.assumeTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.io.File
import java.time.Duration

@OptIn(ExperimentalRoborazziApi::class)
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], qualifiers = "ru-w412dp-h915dp-port-xhdpi")
class LiveTest {
    @get:Rule val compose = createEmptyComposeRule()
    @get:Rule val project = TemporaryFolder()
    private var last = System.nanoTime()

    // The link counts silence by the looper's clock, so it has to run as fast as the real one.
    private fun pass(millis: Long = 100) {
        Thread.sleep(millis)
        val now = System.nanoTime()
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofNanos(now - last))
        last = now
        compose.mainClock.advanceTimeBy(millis)
    }

    private fun nodes(what: String) = compose.onAllNodes(hasText(what, substring = true) or hasContentDescription(what), useUnmergedTree = true)

    private fun see(what: String) {
        val end = System.currentTimeMillis() + 600_000
        while (nodes(what).fetchSemanticsNodes().isEmpty()) {
            check(System.currentTimeMillis() < end) { "never: $what" }
            pass()
        }
        pass(500)
    }

    private fun tap(what: String, last: Boolean = false) {
        see(what)
        nodes(what).let { if (last) it.onLast() else it.onFirst() }.performClick()
        pass(500)
    }

    private fun type(field: String, text: String) {
        compose.onNodeWithContentDescription(field).performTextReplacement(text)
        pass()
    }

    private fun shot(name: String) = captureScreenRoboImage("live-$name.png")

    @Test fun `pairs after a wrong PIN and gets an answer of an agent`() {
        val said = System.getProperty("live").orEmpty()
        val given = entrance(File(said).takeIf { it.isFile }?.readText() ?: said)
        assumeTrue("pass -Plive='<the link that `pairbench pair` shows, or a file with it>'", given?.code != null)
        val app = RuntimeEnvironment.getApplication() as Pairbench
        compose.mainClock.autoAdvance = false
        ActivityScenario.launch(ComponentActivity::class.java).use { screen ->
            screen.onActivity { it.setContent { App(app.state) } }
            app.state.link.visible = true
            type("host.tail1a2b.ts.net", given!!.host)
            type("6 цифр", "000000")
            tap("Подключить")
            see("Код неверный")
            shot("1-wrong-pin")
            type("6 цифр", given.code!!)
            tap("Подключить")
            tap("Новая сессия")
            tap("Проект")
            tap("Добавить проект…")
            see("Клонировать")
            shot("2-add-project")
            type("Папка", project.root.canonicalPath)
            tap("Добавить", last = true)
            tap("Модель")
            tap("Haiku")
            type("Что сделать?", "Напиши одним словом животное из букв ж, и, р, а, ф.")
            tap("Начать")
            see("ираф.")
            shot("3-answer")
            app.state.link.stop()
        }
    }
}
