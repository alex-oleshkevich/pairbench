package dev.pairbench

import android.app.Application
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onLast
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTextInput
import com.github.takahirom.roborazzi.captureRoboImage
import dev.pairbench.ui.App
import dev.pairbench.ui.State
import kotlinx.coroutines.MainScope
import kotlinx.serialization.json.JsonElement
import okhttp3.OkHttpClient
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.ParameterizedRobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

private val NOW = System.currentTimeMillis() / 1000

private fun row(id: String, title: String, project: String, state: String, ago: Long, more: String = "") =
    """{"id":"$id","worker":"home-server","title":"$title","agent":"claude","project":"$project","branch":"fix/payment-retry","state":"$state","unread":false,"archived":false,"updated":${NOW - ago}$more}"""

private val LIST = """{"list":{"workers":{"home-server":{"name":"home-server","agents":[{"id":"claude","name":"Claude","installed":true},{"id":"codex","name":"Codex","installed":true}],"projects":["/p/orders-api","/p/shop-android"],"online":true}},
"sessions":[${row("s0", "Повторная оплата", "/p/orders-api", "ready", 300)},${row("s1", "Обновить зависимости", "/p/orders-api", "waiting", 60)},${row("s2", "Экран корзины", "/p/shop-android", "running", 3600)},
${row("s3", "Экспорт заказов в CSV", "/p/orders-api", "ready", 90000, ""","folder":"pinned"""")},${row("s4", "Описание API для партнёров", "/p/orders-api", "failed", 400000)},${row("s5", "Старая задача", "/p/orders-api", "ready", 900000).replace("\"archived\":false", "\"archived\":true")}]}}"""

private const val META = """"meta":{"id":"s0","cwd":"/p/orders-api","mode":"smart","model":"opus","in_turn":false,"snapshots":{"i0":"a"}},"models":[{"id":"opus","name":"Opus 5.6"}],"current_model":"opus""""

private val TALK = """{"step":{"epoch":"e","from":0,"to":1,"update":{"session":"s0","all":true,"head":{$META},"items":[
[0,{"whole":{"id":"i0","kind":"user","text":"Клиентов иногда списывают дважды, если они жмут «Повторить». Найди причину и почини."}}],
[1,{"whole":{"id":"t1","kind":"tool","name":"Bash","title":"cargo test retry","tool":"execute","status":"done","output":"ok"}}],
[2,{"whole":{"id":"t2","kind":"tool","name":"Edit","title":"src/retry.rs","tool":"edit","status":"done"}}],
[3,{"whole":{"id":"i2","kind":"assistant","text":"Причина в `retry.rs`: каждая попытка создавала **новый** ключ, и шлюз считал её отдельным платежом.\n\n- Ключ берётся из заказа\n- Повтор возвращает уже созданный платёж\n\n```rust\nlet key = order.payment_key();\n```\n\n| Проверка | Итог |\n|---|---|\n| Тесты | 48 прошли |\n| Линтер | без замечаний |"}}],
[4,{"whole":{"id":"i4","kind":"user","text":"Добавь тест на двойное нажатие"}}],
[5,{"whole":{"id":"i5","kind":"assistant","text":"Добавил тест, все 48 тестов проходят."}}]]}}}"""

private val HANDED = """{"step":{"epoch":"e","from":0,"to":1,"update":{"session":"s0","all":true,"head":{$META},"items":[
[0,{"whole":{"id":"i0","kind":"user","text":"Поправь отступ в корзине и собери APK."}}],
[1,{"whole":{"id":"t1","kind":"tool","name":"Bash","title":"./gradlew assembleDebug","tool":"execute","status":"done","output":"ok"}}],
[2,{"whole":{"id":"a1","kind":"tool","name":"pairbench · artifact","tool":"other","status":"done","input":{"action":"put","path":"out/shop-debug.apk"}}}],
[3,{"whole":{"id":"a2","kind":"tool","name":"pairbench · artifact","tool":"other","status":"done","input":{"action":"put","path":"lost.zip"}}}],
[4,{"whole":{"id":"i2","kind":"assistant","text":"Собрал отладочную версию."}}]]}}}"""

private val ASK = """{"step":{"epoch":"e","from":0,"to":1,"update":{"session":"s1","all":true,"head":{"meta":{"id":"s1","mode":"smart","in_turn":true},"models":[{"id":"opus","name":"Opus 5.6"}],"current_model":"opus",
"requests":[{"id":"r","title":"Выполнить команду?","reason":"Она изменит базу db.staging.local.","kind":{"kind":"command","command":"sqlx migrate run"}}]},
"items":[[0,{"whole":{"id":"i0","kind":"assistant","text":"Все группы обновлены, тесты проходят. Осталось выполнить миграцию на базе staging."}}]]}}}"""

private val SECRET = """{"step":{"epoch":"e","from":0,"to":1,"update":{"session":"s1","all":true,"head":{"meta":{"id":"s1","mode":"smart","in_turn":true},
"requests":[{"id":"r","title":"Нужен секрет SENTRY_TOKEN","reason":"Прочитать ошибки за неделю.","kind":{"kind":"other","subject":"secret-new","detail":"{\"name\":\"SENTRY_TOKEN\",\"site\":\"sentry.io\"}"}}]},"items":[]}}}"""

private val DIFF = """diff --git a/src/retry.rs b/src/retry.rs
--- a/src/retry.rs
+++ b/src/retry.rs
@@ -41,10 +41,13 @@
 pub async fn retry(order: &Order) -> Result<Payment> {
-    let key = Uuid::new_v4();
+    let key = order.payment_key();
     let res = gateway
         .charge(order.total)
         .idempotency_key(key)
         .send()
         .await?;
 
-    Ok(res.into())
+    match res.status {
+        Status::Duplicate => Payment::find(key).await,
+        _ => Ok(res.into()),
+    }
 }
diff --git a/tests/retry.rs b/tests/retry.rs
new file mode 100644
--- /dev/null
+++ b/tests/retry.rs
@@ -0,0 +1 @@
+#[test] fn double_press() {}
"""

private class Canned(client: OkHttpClient, link: Link) : Api(client, link, { "" }) {
    override suspend fun post(path: String, body: JsonElement, host: String, key: String): JsonElement {
        val asked = body.toString()
        return when {
            "\"changes\"" in asked -> obj("text" to DIFF, "generated" to emptyList<String>())
            "\"commits\"" in asked -> json(emptyList<String>())
            "\"sources\"" in asked -> JSON.parseToJsonElement("""{"issues":"github","team":"","docs":""}""")
            "\"issue\":" in asked -> JSON.parseToJsonElement("""{"id":"1","name":"#1","title":"Двойное списание","url":"https://x.io","state":"OPEN","author":"anna","labels":["bug"],"text":"Клиентов **списывают** дважды.","comments":[{"author":"ivan","text":"Вижу то же.","time":"2026-12-01T10:00:00Z"}]}""")
            "\"issues\"" in asked -> JSON.parseToJsonElement("""[{"id":"1","name":"#1","title":"Двойное списание"},{"id":"2","name":"#2","title":"Экспорт в CSV"}]""")
            "\"docs\"" in asked -> json(listOf("README.md", "docs/api.md", "docs/deploy.md"))
            "\"pull_of\"" in asked -> JSON.parseToJsonElement("""{"number":7,"title":"Один ключ на заказ","url":"https://x.io","base":"main","head":"fix/retry","checks":[{"name":"tests","outcome":"Passed"}],"remarks":[{"author":"anna","text":"А если шлюз молчит?","place":["src/retry.rs",43],"thread":{"id":"t","resolvable":true}}]}""")
            "\"pull_diff\"" in asked -> json(DIFF)
            "\"pulls\"" in asked -> JSON.parseToJsonElement("""[{"number":7,"title":"Один ключ на заказ","author":"anna"},{"number":8,"title":"Черновик выгрузки","author":"ivan","draft":true}]""")
            "\"flows\"" in asked -> JSON.parseToJsonElement("""{"flows":[{"project":"/p/orders-api","file":"triage.yaml","trusted":true,"text":"name: Разбор задач","flow":{"name":"Разбор задач","steps":[{"agent":"Прочитай задачи"},{"ask":"Начать работу?"}]}}],"runs":[{"id":"r","project":"/p/orders-api","file":"triage.yaml","state":"waiting","started":$NOW,"flow":{"name":"Разбор задач","steps":[{"agent":"Прочитай задачи"},{"ask":"Начать работу?"}]},"done":[{"output":"ok","from":1,"to":90}]}]}""")
            "\"project\"" in asked -> JSON.parseToJsonElement("""{"trusted":true,"about":{}}""")
            "\"vault\"" in asked -> JSON.parseToJsonElement("""{"tools":{"sentry":{"url":"https://mcp.sentry.dev/mcp"},"docs":{"command":"npx docs-mcp","projects":["/p/orders-api"]},"figma":{"url":"https://mcp.figma.com/mcp","unassigned":true}},"skills":{"release":{"about":"Выпуск версии.","text":"x"}},"secrets":{"SENTRY_TOKEN":{"sites":["sentry.io"]}},"uses":[]}""")
            "\"artifacts\"" in asked -> JSON.parseToJsonElement("""[{"name":"shop-debug.apk","path":"/h/artifacts/s0/1/shop-debug.apk","size":24100000,"time":${NOW - 130}},{"name":"очень длинное имя отчёта о покрытии тестами за декабрь.html","path":"/h/artifacts/s0/2/очень длинное имя отчёта о покрытии тестами за декабрь.html","size":86000,"time":$NOW}]""")
            else -> json(null)
        }
    }
}

@RunWith(ParameterizedRobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], application = Application::class)
class ShotsTest(private val name: String, private val qualifiers: String, private val theme: String) {
    companion object {
        @JvmStatic
        @ParameterizedRobolectricTestRunner.Parameters(name = "{0}-{2}")
        fun sizes() = listOf(
            arrayOf("phone", "ru-w412dp-h915dp-port-xhdpi", "light"),
            arrayOf("phone", "ru-w412dp-h915dp-port-xhdpi", "dark"),
            arrayOf("tablet", "ru-w1280dp-h800dp-land-mdpi", "light"),
            arrayOf("tablet", "ru-w1280dp-h800dp-land-mdpi", "dark"),
            arrayOf("portrait", "ru-w800dp-h1280dp-port-mdpi", "light"),
        )
    }

    @get:Rule val compose = createComposeRule()

    private fun shot(screen: String, key: String? = "k", act: () -> Unit = {}, prepare: (State) -> Unit) {
        RuntimeEnvironment.setQualifiers(qualifiers)
        val context = RuntimeEnvironment.getApplication()
        val store = Memory().apply {
            put("key", key)
            put("host", "https://bench.example")
            put("theme", theme)
        }
        val client = OkHttpClient()
        val link = Link(MainScope(), client, store, context::getString)
        val state = State(link, Canned(client, link), store, client, MainScope())
        if (key != null) link.hear(JSON.parseToJsonElement(LIST))
        prepare(state)
        compose.mainClock.autoAdvance = false
        compose.setContent { App(state) }
        repeat(10) { compose.mainClock.advanceTimeBy(300) }
        act()
        repeat(3) { compose.mainClock.advanceTimeBy(300) }
        compose.onAllNodes(androidx.compose.ui.test.isRoot()).onLast().captureRoboImage("${System.getProperty("roborazzi.output.dir")}/$name-$theme-$screen.png")
    }

    private fun State.talk(id: String, step: String) {
        link.open(id)
        link.hear(JSON.parseToJsonElement(step))
    }

    @Test fun enter() = shot("0-enter", null) {}
    @Test fun list() = shot("1-list") {}
    @Test fun session() = shot("2-session") { it.talk("s0", TALK) }
    @Test fun request() = shot("3-request") { it.talk("s1", ASK) }
    @Test fun diff() = shot("4-diff") { it.talk("s0", TALK); it.work = true }
    @Test fun create() = shot("5-new") { it.creating = true }
    @Test fun settings() = shot("6-settings") { it.settings = "general" }
    @Test fun reviews() = shot("7-reviews") { it.screen = "reviews"; it.chosen["reviews\nhome-server\n/p/orders-api"] = "7" }
    @Test fun issues() = shot("8-issues") { it.screen = "issues"; it.chosen["issues\nhome-server\n/p/orders-api"] = "1" }
    @Test fun docs() = shot("9-docs") { it.screen = "docs" }
    @Test fun flows() = shot("10-flows") { it.link.visible = true; it.screen = "flows"; it.chosen["flows"] = "run\nhome-server\n/p/orders-api\nr" }
    @Test fun palette() = shot("11-palette") { it.talk("s0", TALK); it.palette = true }
    @Test fun side() = shot("12-side") { it.talk("s0", TALK); it.link.openBeside("s2") }
    @Test fun secrets() = shot("13-secrets") { it.settings = "secrets" }
    @Test fun projects() = shot("15-projects") { it.settings = "projects" }
    @Test fun tools() = shot("16-tools") { it.settings = "tools" }
    @Test fun card() = shot("17-card") { it.talk("s0", HANDED) }
    @Test fun artifacts() = shot("18-artifacts", act = { compose.onNodeWithText("Артефакты 2").performClick() }) { it.talk("s0", HANDED); it.work = true }
    @Test fun keys() = shot("19-keys", act = {
        val key = "ghp_" + "aB3dEF5gH7jK9mN1pQ2rS4tU6vW8xY0zA".repeat(2).take(36)
        compose.onNodeWithContentDescription("Напишите агенту").performTextInput("Проверь ключ $key и заведи .env:\nSENTRY_TOKEN=0123456789abcdef")
    }) { it.talk("s0", TALK) }
    @Test fun secret() = shot("14-secret") { it.talk("s1", SECRET) }
}
