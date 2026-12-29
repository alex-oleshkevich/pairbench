package dev.pairbench

import android.Manifest
import android.app.NotificationManager
import android.os.Looper
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Pairbench::class, qualifiers = "ru")
class NoticesTest {
    @Test fun `a request is told with its buttons, and a button answers it`() {
        val app = RuntimeEnvironment.getApplication() as Pairbench
        shadowOf(app as android.app.Application).grantPermissions(Manifest.permission.POST_NOTIFICATIONS)
        val link = app.state.link
        fun hear(text: String) = link.hear(JSON.parseToJsonElement(text))
        val row = """{"id":"s","worker":"w","title":"Обновить зависимости","state":"running"}"""
        hear("""{"list":{"workers":{},"sessions":[$row]}}""")
        hear("""{"row":${row.replace("running", "waiting")}}""")
        val manager = shadowOf(app.getSystemService(NotificationManager::class.java))
        assertEquals(1, manager.allNotifications.size)
        hear("""{"step":{"epoch":"e","from":0,"to":1,"update":{"session":"s","all":true,"items":[],"head":{"requests":[{"id":"r","title":"Выполнить команду?","kind":{"kind":"command","command":"npm update"}}]}}}}""")
        val notice = manager.allNotifications.single()
        assertEquals(listOf("Разрешить", "Отклонить"), notice.actions.map { it.title.toString() })

        app.sendBroadcast(shadowOf(notice.actions[0].actionIntent).savedIntent)
        shadowOf(Looper.getMainLooper()).idle()
        assertEquals(
            """{"ask":{"to":["s",{"answer":{"request":"r","answer":{"allow":{"command":null}},"remember":"once"}}]}}""",
            link.commands.single().what.toString(),
        )
        assertTrue(manager.allNotifications.isEmpty())
    }
}
