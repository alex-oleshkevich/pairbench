package dev.pairbench

import android.app.Application
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onRoot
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

private val ASK = """{"step":{"epoch":"e","from":0,"to":1,"update":{"session":"s1","all":true,"head":{"meta":{"id":"s1","mode":"smart","in_turn":true},"models":[{"id":"opus","name":"Opus 5.6"}],"current_model":"opus",
"requests":[{"id":"r","title":"Выполнить команду?","reason":"Она изменит базу db.staging.local.","kind":{"kind":"command","command":"sqlx migrate run"}}]},
"items":[[0,{"whole":{"id":"i0","kind":"assistant","text":"Все группы обновлены, тесты проходят. Осталось выполнить миграцию на базе staging."}}]]}}}"""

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

    private fun shot(screen: String, key: String? = "k", prepare: (State) -> Unit) {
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
        compose.onRoot().captureRoboImage("${System.getProperty("roborazzi.output.dir")}/$name-$theme-$screen.png")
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
}
