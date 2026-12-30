package dev.pairbench

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import kotlinx.serialization.encodeToString

const val SESSION = "dev.pairbench.session"
private const val REQUEST = "request"
private const val ANSWER = "answer"
private const val WORKER = "worker"
const val FLOW = "flow"

/** What a notice says, if the step from [was] to [row] is worth one. [told]: an earlier process has shown its request. */
fun news(was: Row?, row: Row, told: Boolean = false): Int? = when {
    row.beside != null || row.archived && row.state != "waiting" -> null
    row.ready && (was?.state == "running" || was != null && was.commands > 0) -> R.string.state_ready
    was?.state == row.state -> null
    row.state == "waiting" -> if (was == null && told) null else R.string.state_waiting
    row.state == "failed" && was != null -> R.string.state_failed
    else -> null
}

class Notices(private val context: Context, private val link: Link, private val store: Store) {
    private val manager = context.getSystemService(NotificationManager::class.java)
    private val asked = HashMap(store.get("told")?.let { runCatching { JSON.decodeFromString<Map<String, String>>(it) }.getOrNull() }.orEmpty())

    init {
        manager.createNotificationChannel(NotificationChannel("sessions", context.getString(R.string.channel_sessions), NotificationManager.IMPORTANCE_HIGH))
        manager.createNotificationChannel(NotificationChannel("watch", context.getString(R.string.channel_watch), NotificationManager.IMPORTANCE_MIN))
    }

    private fun keep() = store.put("told", JSON.encodeToString(asked.toMap()))

    private fun allowed() = Build.VERSION.SDK_INT < 33 || context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED

    private fun seen(session: String) = link.visible && link.current == session

    private fun builder(row: Row, text: String) = Notification.Builder(context, "sessions")
        .setSmallIcon(R.drawable.ic_notice)
        .setContentTitle(context.titled(row.title).ifEmpty { context.getString(R.string.new_session) })
        .setContentText(text)
        .setAutoCancel(true)
        .setContentIntent(
            PendingIntent.getActivity(
                context, row.id.hashCode(),
                Intent(context, MainActivity::class.java).putExtra(SESSION, row.id).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            ),
        )

    fun row(was: Row?, row: Row) {
        val settled = row.state != "waiting" && asked.remove(row.id) != null
        if (settled) keep()
        val said = news(was, row, row.id in asked)
        if (said == null) {
            if (settled || was != null && was.state != row.state) manager.cancel(row.id, 0)
            return
        }
        if (seen(row.id) || !allowed()) return
        manager.notify(row.id, 0, builder(row, context.getString(said)).build())
    }

    fun flow(state: String) {
        if (!allowed() || link.visible) return
        val said = context.getString(if (state == "waiting") R.string.flow_waits else R.string.flow_broke)
        manager.notify(FLOW, 0, builder(Row(FLOW, title = context.getString(R.string.flows)), said).build())
    }

    /** The host has woken the app. The link may have said the same already, or may not be there. */
    fun woken(session: String, state: String) {
        if (session == FLOW) return flow(state)
        val row = link.rows[session]
        if (row != null && (row.state != state || seen(session)) || !allowed()) return
        if (manager.activeNotifications.any { it.tag == session }) return
        val said = when (state) { "waiting" -> R.string.state_waiting; "failed" -> R.string.state_failed; else -> R.string.state_ready }
        val about = row ?: Row(session, title = context.getString(R.string.app_name))
        manager.notify(session, 0, builder(about, context.getString(said)).build())
    }

    fun requests(session: String, requests: List<Request>) {
        val row = link.rows[session] ?: return
        val request = requests.firstOrNull() ?: return
        if (!allowed() || asked.put(session, request.id) == request.id) return
        asked.keys.retainAll(link.rows.keys)
        keep()
        if (seen(session)) return
        if (request.kind.kind == "questions") {
            // Takes the place of a notice whose buttons answer an earlier request.
            manager.notify(session, 0, builder(row, context.getString(R.string.state_waiting)).build())
            return
        }
        val secret = secretAsk(request.kind)
        val choices = if (secret?.fresh == true) {
            // The value is typed in the app; allowing without it would tell the agent it is there.
            emptyList()
        } else if (secret != null) {
            listOf(context.getString(R.string.give_secret) to "allow", context.getString(R.string.deny) to "deny")
        } else if (request.options.isEmpty()) {
            listOf(context.getString(R.string.allow) to "allow", context.getString(R.string.deny) to "deny")
        } else {
            listOfNotNull(request.options.find { it.allows }, request.options.find { !it.allows }).map { plain(it.label) to "option:${it.id}" }
        }
        val title = plain(context.said(request.title))
        val text = plain((if (secret != null) context.said(request.reason) else request.kind.shown).ifEmpty { title }.take(500))
        val notice = builder(row, text).setSubText(title).setStyle(Notification.BigTextStyle().bigText(text))
        for ((label, answer) in choices) {
            val intent = Intent(context, Answering::class.java).putExtra(SESSION, session).putExtra(WORKER, row.worker)
                .putExtra(REQUEST, request.id).putExtra(ANSWER, answer)
                .setData(android.net.Uri.parse("answer:$session/${request.id}/$answer"))
            val action = Notification.Action.Builder(null, label, PendingIntent.getBroadcast(context, 0, intent, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT))
            if (Build.VERSION.SDK_INT >= 31) action.setAuthenticationRequired(true)
            notice.addAction(action.build())
        }
        manager.notify(session, 0, notice.build())
    }
}

class Answering : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val session = intent.getStringExtra(SESSION) ?: return
        val worker = intent.getStringExtra(WORKER) ?: return
        val request = intent.getStringExtra(REQUEST) ?: return
        val answer = when (val said = intent.getStringExtra(ANSWER) ?: return) {
            "allow" -> Answer.allow()
            "deny" -> Answer.deny()
            else -> Answer.option(said.removePrefix("option:"))
        }
        (context.applicationContext as Pairbench).state.link.to(session, Do.answer(request, answer), worker)
        context.getSystemService(NotificationManager::class.java).cancel(session, 0)
    }
}

/** Keeps the process, and with it the connection, while the person wants that. */
class Watch : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val notice = Notification.Builder(this, "watch").setSmallIcon(R.drawable.ic_notice)
            .setContentTitle(getString(R.string.watching)).setOngoing(true).build()
        if (Build.VERSION.SDK_INT >= 29) startForeground(1, notice, ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE)
        else startForeground(1, notice)
        return START_STICKY
    }

    companion object {
        fun start(context: Context) {
            runCatching { context.startForegroundService(Intent(context, Watch::class.java)) }
        }

        fun stop(context: Context) {
            context.stopService(Intent(context, Watch::class.java))
        }
    }
}
