package dev.pairbench.ui

import android.content.ClipboardManager
import android.os.Build
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import dev.pairbench.R
import dev.pairbench.Status
import dev.pairbench.entrance

@Composable
fun Enter(state: State) {
    val context = LocalContext.current
    var host by remember { mutableStateOf(state.link.host) }
    var code by remember { mutableStateOf("") }
    var error by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    val given = state.entrance
    // A link from another app must not connect by itself: it may lead to a stranger's host.
    LaunchedEffect(given) {
        if (given != null) {
            host = given.host
            code = given.code.orEmpty()
        }
    }

    val notHost = stringResource(R.string.bad_address)
    val noLink = stringResource(R.string.no_link)
    fun enter() {
        val to = entrance(host) ?: return run { error = notHost }
        val secret = to.code ?: code.filterNot(Char::isWhitespace)
        if (secret.isEmpty()) return
        busy = true
        error = ""
        state.run {
            attempt { state.api.pair(to.host, secret, "${Build.MANUFACTURER} ${Build.MODEL}, Android") }
                .onSuccess {
                    state.entrance = null
                    state.link.enter(to.host, it)
                }
                .onFailure {
                    error = it.message.orEmpty()
                    code = ""
                }
            busy = false
        }
    }

    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()), horizontalAlignment = Alignment.CenterHorizontally) {
        Column(Modifier.widthIn(max = 420.dp).fillMaxWidth().padding(24.dp, 64.dp, 24.dp, 24.dp), Arrangement.spacedBy(14.dp)) {
            Text(stringResource(R.string.connect_title), style = MaterialTheme.typography.titleLarge)
            if (state.link.status == Status.Refused) Problem(stringResource(R.string.refused))
            Muted(stringResource(R.string.connect_about), style = MaterialTheme.typography.bodyMedium)
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Muted(stringResource(R.string.host_address))
                Field(host, { host = it }, stringResource(R.string.host_hint), mono = true, keyboard = KeyboardOptions(keyboardType = KeyboardType.Uri, autoCorrectEnabled = false))
            }
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Muted("PIN")
                Field(code, { code = it }, stringResource(R.string.pin_hint), mono = true, secret = code.length > 6, keyboard = KeyboardOptions(keyboardType = KeyboardType.Number), onDone = ::enter)
            }
            if (error.isNotEmpty()) Problem(error)
            Primary(stringResource(if (busy) R.string.connecting else R.string.connect), Modifier.fillMaxWidth(), !busy && host.isNotBlank() && (code.isNotBlank() || "#pair=" in host), ::enter)
            Secondary(stringResource(R.string.paste_link), Modifier.fillMaxWidth()) {
                val text = context.getSystemService(ClipboardManager::class.java).primaryClip?.getItemAt(0)?.coerceToText(context)?.toString().orEmpty()
                val to = entrance(text)
                if (to == null) error = noLink
                else {
                    host = to.host
                    code = to.code.orEmpty()
                    error = ""
                }
            }
        }
    }
}
