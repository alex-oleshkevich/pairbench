package dev.pairbench

import android.content.Context
import com.google.firebase.FirebaseApp
import com.google.firebase.FirebaseOptions
import com.google.firebase.messaging.FirebaseMessaging
import com.google.firebase.messaging.FirebaseMessagingService
import com.google.firebase.messaging.RemoteMessage
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.Serializable
import kotlinx.serialization.SerialName
import kotlinx.serialization.encodeToString
import kotlin.coroutines.resume

@Serializable data class PushApp(
    @SerialName("app_id") val app: String,
    @SerialName("api_key") val key: String,
    @SerialName("project_id") val project: String,
    @SerialName("sender_id") val sender: String,
)

/** Lets the host wake this app through Firebase. The project belongs to the owner of the host, so the host names it. */
class Push(private val context: Context, private val api: Api, private val store: Store) {
    init {
        // Firebase starts the process by itself and expects to be ready then.
        store.get("push")?.let { runCatching { ready(JSON.decodeFromString<PushApp>(it)) } }
    }

    private fun ready(about: PushApp) {
        FirebaseApp.getApps(context).firstOrNull()?.let { if (it.options.applicationId == about.app) return else it.delete() }
        FirebaseApp.initializeApp(
            context,
            FirebaseOptions.Builder().setApplicationId(about.app).setApiKey(about.key).setProjectId(about.project).setGcmSenderId(about.sender).build(),
        )
    }

    /** False if the host cannot wake phones, or this one has no Google services. */
    suspend fun register(): Boolean = runCatching {
        val about = api.host<PushApp?>("push") ?: return false
        store.put("push", JSON.encodeToString(about))
        ready(about)
        val address = suspendCancellableCoroutine<String?> { wait ->
            FirebaseMessaging.getInstance().token.addOnCompleteListener { wait.resume(if (it.isSuccessful) it.result else null) }
        } ?: return false
        api.host<PushApp?>("push", address)
        true
    }.getOrDefault(false)
}

class Pushed : FirebaseMessagingService() {
    override fun onNewToken(token: String) = (application as Pairbench).registerPush()

    override fun onMessageReceived(message: RemoteMessage) {
        val session = message.data["session"] ?: return
        val state = message.data["state"] ?: return
        val app = application as Pairbench
        runBlocking(Dispatchers.Main) {
            val link = app.state.link
            link.hurry()
            if (session != FLOW) withTimeoutOrNull(8_000) { while (link.rows[session]?.state != state) delay(200) }
            app.notices.woken(session, state)
        }
    }
}
