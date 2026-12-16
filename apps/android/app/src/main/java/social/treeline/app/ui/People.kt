package social.treeline.app.ui

import android.content.Intent
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import android.net.Uri
import android.provider.OpenableColumns
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.border
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.QrCodeScanner
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.journeyapps.barcodescanner.ScanContract
import com.journeyapps.barcodescanner.ScanOptions
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject

@OptIn(androidx.compose.foundation.layout.ExperimentalLayoutApi::class)
@Composable
fun PeopleScreen() {
    val changes by app.changes.collectAsState()
    val scope = rememberCoroutineScope()
    val ctx = LocalContext.current
    val clipboard = LocalClipboardManager.current
    var me by remember { mutableStateOf<JSONObject?>(null) }
    var name by remember { mutableStateOf("") }
    var place by remember { mutableStateOf("") }
    var bio by remember { mutableStateOf("") }
    var picked by remember { mutableStateOf(listOf<String>()) }
    var photo by remember { mutableStateOf<String?>(null) }
    val photoPicker = rememberLauncherForActivityResult(ActivityResultContracts.PickVisualMedia()) { uri: Uri? ->
        if (uri != null) scope.launch {
            val fname = ctx.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
                if (c.moveToFirst()) c.getString(0) else null
            } ?: "picture.jpg"
            val bytes = withContext(Dispatchers.IO) {
                try { ctx.contentResolver.openInputStream(uri)?.use { readAtMost(it, MAX_ATTACH_BYTES) } } catch (e: Exception) { null }
            }
            if (bytes == null) {
                app.toasts.tryEmit("Couldn't read that picture.")
            } else if (bytes.size > MAX_ATTACH_BYTES) {
                app.toasts.tryEmit("That picture is over 25 MB.")
            } else {
                app.toasts.tryEmit("Shield is checking the picture…")
                app.call { it.setBadgePhoto(fname, bytes) }?.let {
                    photo = JSONObject(it).optString("hash")
                    app.toasts.tryEmit("Picture checked and ready. Save your profile to use it.")
                }
            }
        }
    }
    var people by remember { mutableStateOf(listOf<JSONObject>()) }
    var hidden by remember { mutableStateOf(listOf<JSONObject>()) }
    var status by remember { mutableStateOf(JSONObject()) }
    var code by remember { mutableStateOf("") }
    var preview by remember { mutableStateOf<JSONObject?>(null) }
    var theirName by remember { mutableStateOf("") }
    var relay by remember { mutableStateOf("") }

    LaunchedEffect(Unit) {
        app.call { it.me() }?.let {
            val m = JSONObject(it)
            me = m
            name = m.optString("name")
            place = m.optString("place")
            bio = m.optString("bio")
            picked = m.badges().filter { b -> b in BADGES }
            photo = m.str("photo")
        }
    }
    LaunchedEffect(changes) {
        app.call { it.people() }?.let { people = JSONArray(it).objects() }
        app.call { it.hiddenPeople() }?.let { hidden = JSONArray(it).objects() }
        app.call { it.status() }?.let { status = JSONObject(it) }
    }
    fun check(c: String) {
        code = c.trim()
        scope.launch { preview = app.call { JSONObject(it.previewPair(code)) } }
    }
    val scanner = rememberLauncherForActivityResult(ScanContract()) { r ->
        r.contents?.let { check(it) }
    }

    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(16.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
        Text("People", style = MaterialTheme.typography.headlineSmall)
        Muted("Pair in person: scan each other's code and compare the six words out loud.", 13)

        Panel {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("Your profile", fontWeight = FontWeight.SemiBold, color = Tl.heading, modifier = Modifier.weight(1f))
                me?.let { m -> TextButton({ ProfileSheet.id = m.optString("id") }) { Text("Preview", color = Tl.green) } }
            }
            Muted("Everyone your posts reach can see this. Leave anything blank you'd rather not share.", 12)
            OutlinedTextField(name, { name = it.take(32) }, Modifier.fillMaxWidth(), label = { Text("Name") }, singleLine = true, colors = tlFieldColors())
            OutlinedTextField(place, { place = it.take(40) }, Modifier.fillMaxWidth(), label = { Text("Where you're from (optional)") }, singleLine = true, colors = tlFieldColors())
            OutlinedTextField(
                bio, { bio = it.take(280) }, Modifier.fillMaxWidth(), label = { Text("Bio") }, minLines = 3, maxLines = 6,
                supportingText = { Text("${bio.length} / 280") }, colors = tlFieldColors(),
            )
            Muted("Your picture badge (optional, shown next to your name)", 12)
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                if (photo != null) PhotoBadge(photo, 56) else Box(Modifier.size(56.dp).clip(CircleShape).border(1.dp, Tl.line3, CircleShape))
                OutlinedButton({ photoPicker.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)) }) { Text("Choose…", color = Tl.soft) }
                if (photo != null) TextButton({ photo = null }) { Text("Remove", color = Tl.mapleText) }
            }
            Muted("Shield checks it on this phone, removes location and camera data, and shrinks it to a small square. Everyone who gets it checks it again.", 11)
            Muted("Icon badges · ${picked.size} of 3", 12)
            BadgePicker(picked) { picked = it }
            Muted("The red maple leaf isn't a badge you can pick: it only shows for people someone has met in person.", 11)
            Muted("You around the fire (who sits for you in Voices)", 12)
            FigurePicker(me?.optInt("figure", 0) ?: 0) { n ->
                scope.launch {
                    if (app.call { it.setFigure(n.toUByte()) } != null) {
                        me = me?.let { JSONObject(it.toString()).put("figure", n) }
                        app.toasts.tryEmit("That's you around the fire now. It goes out with your profile.")
                    }
                }
            }
            TlButton(
                {
                    scope.launch {
                        app.call { it.setProfile(name, picked, bio, place, photo) }?.let { r ->
                            me = JSONObject(r)
                            app.toasts.tryEmit("Profile saved. It goes out to everyone in range.")
                            app.bump()
                        }
                    }
                },
                Modifier.align(Alignment.End),
            ) { Text("Save profile") }
        }

        Panel {
            Text("Pair with you", fontWeight = FontWeight.SemiBold, color = Tl.heading)
            me?.let { m ->
                Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
                    Qr(m.optInt("qr_width"), m.optString("qr_cells"))
                }
                Muted("Your check words", 12)
                Text(m.optJSONArray("words")?.strings()?.joinToString(" · ") ?: "", color = Tl.green, fontWeight = FontWeight.SemiBold, fontSize = 17.sp)
                Muted("Your pairing code", 12)
                SelectionContainer {
                    Text(m.optString("pair_code"), fontFamily = FontFamily.Monospace, fontSize = 11.sp, color = Tl.soft, maxLines = 4)
                }
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedButton({ clipboard.setText(AnnotatedString(m.optString("pair_code"))); app.toasts.tryEmit("Code copied.") }) { Text("Copy code", color = Tl.soft) }
                    OutlinedButton({
                        val send = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, m.optString("pair_code"))
                        ctx.startActivity(Intent.createChooser(send, "Send your Treeline code"))
                    }) { Text("Share", color = Tl.soft) }
                }
                Muted("id ${m.optString("short")} · keys stay on this phone", 12)
            }
        }

        Panel {
            Text("Pair with someone", fontWeight = FontWeight.SemiBold, color = Tl.heading)
            TlButton(
                {
                    scanner.launch(
                        ScanOptions().setDesiredBarcodeFormats(ScanOptions.QR_CODE)
                            .setPrompt("Scan their Treeline code").setBeepEnabled(false).setOrientationLocked(true),
                    )
                },
            ) {
                Icon(Icons.Filled.QrCodeScanner, null)
                Spacer(Modifier.width(8.dp))
                Text("Scan their code")
            }
            Muted("Or paste a code they sent you:", 12)
            OutlinedTextField(code, { code = it; preview = null }, Modifier.fillMaxWidth().height(90.dp), placeholder = { Text("TL1-…") }, colors = tlFieldColors())
            OutlinedButton({ check(code) }) { Text("Check", color = Tl.soft) }
            preview?.let { p ->
                Muted("Their check words. Ask them to read theirs out loud:", 12)
                Text(p.optJSONArray("words")?.strings()?.joinToString(" · ") ?: "", color = Tl.green, fontWeight = FontWeight.SemiBold, fontSize = 17.sp)
                if (p.optBoolean("machine")) Text("This is an AI account: it can only join group chats you invite it to.", color = Tl.mapleText, fontSize = 13.sp)
                OutlinedTextField(theirName, { theirName = it.take(40) }, Modifier.fillMaxWidth(), placeholder = { Text("What do you call them?") }, singleLine = true, colors = tlFieldColors())
                androidx.compose.foundation.layout.FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    TlButton(
                        {
                            scope.launch {
                                if (app.call { it.confirmPair(code, theirName) } != null) {
                                    app.toasts.tryEmit("Paired with ${theirName.ifBlank { p.optString("short") }}.")
                                    code = ""; theirName = ""; preview = null
                                    app.bump()
                                }
                            }
                        },
                    ) { Text("The words match") }
                    OutlinedButton({
                        code = ""; preview = null
                        app.toasts.tryEmit("Not paired. If the words don't match, someone may be pretending to be them.")
                    }) { Text("They don't", color = Tl.soft) }
                }
            }
        }

        SectionLabel("PEOPLE YOU KNOW OF")
        if (people.isEmpty()) Muted("Nobody yet. People you pair with, and people your contacts vouch for, show up here.")
        for (p in people) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Avatar(p.optString("name"), p.getString("id"))
                Spacer(Modifier.width(12.dp))
                Column(Modifier.clickable(onClickLabel = "See profile") { ProfileSheet.id = p.getString("id") }) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text(p.optString("name") + if (p.optBoolean("machine")) "  AI" else "", fontWeight = FontWeight.SemiBold, color = Tl.heading)
                        Spacer(Modifier.width(6.dp))
                        BadgeRow(p.badges())
                    }
                    Muted(
                        when {
                            p.optString("trust") == "Verified" -> "Met in person"
                            p.optBoolean("trusted") -> "Vouched for by people you trust"
                            else -> "Not vouched for yet"
                        },
                        12,
                    )
                }
            }
        }
        if (hidden.isNotEmpty()) {
            SectionLabel("HIDDEN FROM YOUR TIMELINE")
            for (h in hidden) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Avatar(h.optString("name"), h.getString("id"))
                    Spacer(Modifier.width(12.dp))
                    Column(Modifier.weight(1f)) {
                        Text(h.optString("name"), fontWeight = FontWeight.SemiBold)
                        Muted("Their posts aren't shown or passed along by this phone.", 12)
                    }
                    TextButton({ scope.launch { app.call { it.unhidePerson(h.getString("id")) }; app.bump() } }) { Text("Unhide", color = Tl.green) }
                }
            }
        }

        // Your settings, kept together under their own heading.
        Text(
            "SETTINGS", color = Tl.muted, fontSize = 12.sp, fontWeight = FontWeight.Bold, letterSpacing = 1.sp,
            modifier = Modifier.padding(top = 10.dp),
        )

        MyWalletPanel()

        AppLockPanel()

        Panel {
            val online by app.online.collectAsState()
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("Your mesh", fontWeight = FontWeight.SemiBold, color = Tl.heading, modifier = Modifier.weight(1f))
                Text(if (online) "On" else "Off", color = Tl.soft, fontSize = 13.sp)
                Spacer(Modifier.width(8.dp))
                Switch(
                    online, { on -> if (on) app.goOnline() else app.goOffline() },
                    colors = SwitchDefaults.colors(checkedTrackColor = Tl.green, checkedThumbColor = Tl.ground),
                )
            }
            Muted(
                if (online) "Runs in the background, screen off, phone in your pocket. Posts you carry are saved and keep travelling for their 7 days, even after a restart. Disconnect any time from the notification."
                else "Off the mesh: nothing is sent or received. What you carry is saved and goes out again when you turn this back on.",
                12,
            )
            BatteryNote()
            Row(verticalAlignment = Alignment.CenterVertically) {
                StatusDot(status.optInt("neighbors") > 0)
                Spacer(Modifier.width(8.dp))
                Text("${status.optInt("neighbors")} nearby")
            }
            val ts = status.optJSONArray("transports")?.objects() ?: listOf()
            for (kind in listOf("Bluetooth", "Wi-Fi Direct", "WLAN")) {
                val t = ts.firstOrNull { it.optString("kind") == kind }
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(kind, modifier = Modifier.weight(1f))
                    StatusDot(t?.optBoolean("on") == true)
                    Spacer(Modifier.width(6.dp))
                    Text(
                        if (t == null) "not available" else if (t.optBoolean("on")) "on · ${t.optInt("links")} link" + if (t.optInt("links") == 1) "" else "s" else "off",
                        color = if (t?.optBoolean("on") == true) Tl.green else Tl.muted, fontSize = 13.sp,
                    )
                }
            }
            status.str("wifi_direct")?.takeIf { it.isNotEmpty() }?.let { Muted("Wi-Fi Direct: $it", 12) }
            val notes = status.optJSONObject("radio_notes")
            if (notes != null) {
                for (k in notes.keys()) {
                    val n = notes.optString(k)
                    if (n.isNotEmpty()) Text(n, color = Tl.warnText, fontSize = 12.sp)
                }
            }
            // What you're connected to, as icons. No IP addresses are ever shown.
            status.optJSONArray("connections")?.let { cs ->
                for (i in 0 until cs.length()) {
                    val via = cs.getJSONObject(i).optJSONArray("via")?.let { a -> (0 until a.length()).map { a.getString(it) } }.orEmpty()
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                        Text("Nearby device ${i + 1}", color = Tl.soft, fontSize = 13.sp, modifier = Modifier.weight(1f))
                        via.forEachIndexed { j, k -> RadioIcon(k, inUse = j == 0) }
                    }
                }
            }
            val heard = status.optInt("wlan_heard_count")
            Muted(
                when {
                    !status.optBoolean("wlan_on_network") -> "Not on Wi-Fi."
                    heard > 0 -> "On Wi-Fi · hearing $heard Treeline device" + if (heard == 1) "." else "s."
                    else -> "On Wi-Fi · not hearing other Treeline devices yet."
                },
                12,
            )
            // The network check: what discovery is doing (counts only).
            status.optJSONObject("wlan_diag")?.let { d ->
                Muted("Discovery: sent ${d.optLong("beacons_sent")} · heard ${d.optLong("beacons_heard")}", 12)
                if (d.str("listen_error") != null) {
                    Text("Can't listen for others: the discovery port is in use by another app.", color = Tl.warnText, fontSize = 12.sp)
                }
                d.str("send_error")?.let { Text("Can't send: $it", color = Tl.warnText, fontSize = 12.sp) }
                if (d.optLong("dial_failures") > 0) {
                    Muted("Connections that failed: ${d.optLong("dial_failures")}" + (d.str("last_dial_error")?.let { " ($it)" } ?: ""), 12)
                }
            }
            Muted("Bluetooth finds people nearby and carries posts and messages. When you're not on the same Wi-Fi, photos, voice and video go over Wi-Fi Direct.", 12)
            Muted("Carrying sealed mail: ${status.optInt("carrying")}", 13)
            status.str("lan_error")?.let { Text("WLAN: $it", color = Tl.mapleText, fontSize = 12.sp) }
            Muted("Join an extended mesh through a relay", 12)
            Row(verticalAlignment = Alignment.CenterVertically) {
                OutlinedTextField(relay, { relay = it.take(60) }, Modifier.weight(1f), placeholder = { Text("192.168.1.20:47700") }, singleLine = true, colors = tlFieldColors())
                Spacer(Modifier.width(8.dp))
                OutlinedButton({ scope.launch { if (app.call { it.addRelay(relay) } != null) { app.toasts.tryEmit("Connecting to the relay…"); relay = "" } } }) { Text("Connect", color = Tl.soft) }
            }
            val relays = status.optJSONArray("relays")?.strings() ?: listOf()
            if (relays.isNotEmpty()) Muted("Relays: ${relays.joinToString(", ")}", 12)
        }
        Spacer(Modifier.height(8.dp))
    }
}

/** Draws a QR code from the engine's squares (pairing, wallet addresses). */
@Composable
internal fun Qr(width: Int, cells: String, sizeDp: Int = 220) {
    if (width <= 0 || cells.length != width * width) return
    // Always black on white, whatever the theme, so every camera reads it.
    Box(Modifier.clip(RoundedCornerShape(14.dp)).background(Color.White).padding(12.dp)) {
        Canvas(Modifier.size(sizeDp.dp)) {
            val cell = size.width / width
            for (y in 0 until width) for (x in 0 until width) {
                if (cells[y * width + x] == '1') {
                    drawRect(Color.Black, topLeft = Offset(x * cell, y * cell), size = Size(cell + 0.5f, cell + 0.5f))
                }
            }
        }
    }
}
