package dev.pairbench

import android.app.Application
import android.os.Looper
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.*
import com.github.takahirom.roborazzi.captureRoboImage
import dev.pairbench.ui.App
import dev.pairbench.ui.State
import kotlinx.coroutines.MainScope
import okhttp3.OkHttpClient
import org.junit.After
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** The screens that ask the host, against the fake one. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], application = Application::class, qualifiers = "ru-w412dp-h915dp-port-xhdpi")
class SmokeTest {
    @get:Rule val compose = createComposeRule()

    private lateinit var host: Host
    private lateinit var link: Link
    private lateinit var state: State

    @Before fun start() {
        host = Host()
        val context = RuntimeEnvironment.getApplication()
        val store = Memory().apply {
            put("key", "k")
            put("host", "http://127.0.0.1:${host.port}")
        }
        val client = OkHttpClient()
        link = Link(MainScope(), client, store, context::getString)
        state = State(link, Api(client, link, context::getString), store, client, MainScope())
        compose.mainClock.autoAdvance = false
        compose.setContent { App(state) }
        link.visible = true
        link.start()
    }

    @After fun stop() {
        if (::link.isInitialized) link.stop()
        if (::host.isInitialized) host.close()
    }

    private fun pass(millis: Long) {
        Thread.sleep(millis)
        shadowOf(Looper.getMainLooper()).idle()
        compose.mainClock.advanceTimeBy(millis)
    }

    private fun until(what: String, check: () -> Boolean) {
        repeat(300) {
            if (check()) return pass(300)
            pass(50)
        }
        shot("failed")
        throw AssertionError("never: $what; problem: ${link.problem}")
    }

    private fun there(text: String) = compose.onAllNodesWithText(text, substring = true, useUnmergedTree = true).fetchSemanticsNodes().isNotEmpty()
    private fun see(text: String) = until(text) { there(text) }
    private fun tap(text: String) {
        see(text)
        compose.onAllNodesWithText(text, useUnmergedTree = true).onFirst().performClick()
        pass(100)
    }
    private fun tapNamed(name: String) {
        compose.onAllNodesWithContentDescription(name, useUnmergedTree = true).onFirst().performClick()
        pass(100)
    }
    private fun press(text: String) {
        compose.onNodeWithText(text).performSemanticsAction(SemanticsActions.OnClick)
        pass(100)
    }
    private fun shot(name: String) = compose.onAllNodes(isRoot()).onLast().captureRoboImage("smoke-$name.png")

    @Test fun `a session, its working area and the settings`() {
        tap("Повторная оплата")
        see("Все 48 тестов проходят")
        compose.onNodeWithContentDescription("Напишите агенту").performTextInput("/")
        see("/compact")
        shot("1-slash")
        tap("/goal")
        compose.onNodeWithContentDescription("Напишите агенту").performTextReplacement("проверь ещё раз")
        tapNamed("Отправить")
        see("проверь ещё раз")

        tapNamed("Рабочая зона")
        see("Изменённые")
        until("the diff") { there(" из ") }
        shot("2-changes")
        tap("Все")
        compose.onNodeWithContentDescription("Найти файл").performTextInput("justf")
        tap("justfile")
        until("the file") { !there("Загружаю") }
        shot("3-file")

        tap("Терминал")
        see("Esc")
        until("the shell") { !there("Нет связи") }
        pass(1500)
        compose.onNodeWithContentDescription("Ввод в терминал", useUnmergedTree = true).performTextInput("  echo pair\$((40+2)) && printf '\\033[31mred\\033[0m\\n'\n")
        pass(2000)
        shot("4-terminal")
        press("Вставить в сообщение")
        see("pair42")

        tapNamed("Рабочая зона")
        tap("PR")
        see("Новый PR")
        shot("5-new-pull")
        press("Создать PR")
        see("Проверки")
        shot("6-pull")
        press("Показать вывод")
        see("unused variable")

        state.open(null)
        pass(500)
        tapNamed("Настройки")
        tap("Устройства")
        see("Chrome на ноутбуке")
        tap("Подключить устройство")
        see("402 817")
        shot("7-offer")
        tap("Отмена")
        state.settings = "workers"
        see("home-server")
        see("laptop")

        state.open(null)
        pass(500)
        state.creating = true
        tap("orders-api")
        tap("Добавить проект…")
        repeat(10) { pass(100) }
        // Robolectric lays out a dialog that changed only when it is drawn; without this it is never idle.
        repeat(3) { shot("8-add-project"); pass(500) }
        see("Добавить проект")
        see("Клонировать")
        shot("8-add-project")
    }
}
