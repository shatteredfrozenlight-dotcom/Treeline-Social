package social.treeline.app.ui

import android.Manifest
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CheckboxDefaults
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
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
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject

private val EMOJI = listOf("👏", "🌱", "🔥", "😂", "❤️", "🙏")

private suspend fun act(action: String, who: String? = null, on: Boolean? = null, emoji: Int? = null) {
    app.call { it.spaceAction(action, who, on, emoji?.toUByte()) }
    app.bump()
}

@Composable
fun VoicesScreen() {
    val changes by app.changes.collectAsState()
    var view by remember { mutableStateOf(JSONObject()) }
    var nearby by remember { mutableStateOf(listOf<JSONObject>()) }
    LaunchedEffect(changes) {
        app.call { it.spaceView() }?.let { view = JSONObject(it) }
        app.call { it.spaces() }?.let { nearby = JSONArray(it).objects() }
    }
    // Host: keep the recording clock moving.
    val hostRecording = view.optBoolean("is_host") && view.optBoolean("recording")
    LaunchedEffect(hostRecording) {
        while (hostRecording) {
            delay(1_000)
            app.call { it.spaceView() }?.let { view = JSONObject(it) }
        }
    }
    val recordingNote by app.recordingNote.collectAsState()
    // While your mic is live, keep the level meter moving.
    LaunchedEffect(view.optJSONObject("mic")?.optBoolean("live")) {
        while (view.optJSONObject("mic")?.optBoolean("live") == true) {
            delay(200)
            app.call { it.spaceView() }?.let { view = JSONObject(it) }
        }
    }
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(16.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
        Text("Voices", style = MaterialTheme.typography.headlineSmall)
        if (view.optBoolean("in_space")) {
            if (view.has("speakers")) {
                Room(view)
            } else if (view.optBoolean("joining_over_bluetooth")) {
                Muted(
                    "Joining over Bluetooth, from someone right next to you. It works, but the sound may " +
                        "break up now and then; on the same Wi-Fi it's smooth.",
                )
            } else {
                Muted("Joining… looking for a way in through someone nearby.")
            }
            if (!view.has("speakers")) {
                val scope = rememberCoroutineScope()
                OutlinedButton({ scope.launch { act("leave") } }) { Text("Cancel", color = Tl.soft) }
            }
        } else {
            recordingNote?.let { RecordingNote(it) }
            StartSpace()
            SectionLabel("LIVE NEARBY")
            if (nearby.isEmpty()) Muted("No Spaces nearby right now.")
            for (s in nearby) NearbySpace(s)
        }
    }
}

@Composable
private fun StartSpace() {
    val scope = rememberCoroutineScope()
    var title by remember { mutableStateOf("") }
    var record by remember { mutableStateOf(false) }
    Panel {
        Text("Start a Space", fontWeight = FontWeight.SemiBold, color = Tl.heading)
        OutlinedTextField(title, { title = it.take(100) }, Modifier.fillMaxWidth(), placeholder = { Text("What are you talking about?") }, singleLine = true, colors = tlFieldColors())
        Row(verticalAlignment = Alignment.CenterVertically) {
            Checkbox(record, { record = it }, colors = CheckboxDefaults.colors(checkedColor = Tl.green))
            Muted("Record it: saved as a video on this phone, never posted (everyone is told before they speak)", 14)
        }
        TlButton(
            onClick = {
                if (title.isBlank()) app.toasts.tryEmit("Give it a title.")
                else scope.launch {
                    if (app.call { it.startSpace(title.trim(), record) } != null) { title = ""; record = false; app.bump() }
                }
            },
        ) { Text("Go live", fontWeight = FontWeight.Bold) }
        Muted("Public, for the people nearby. Only one person speaks at a time.", 12)
    }
}

@Composable
private fun NearbySpace(s: JSONObject) {
    val scope = rememberCoroutineScope()
    Panel {
        Row(verticalAlignment = Alignment.CenterVertically) {
            LiveTag()
            Spacer(Modifier.width(8.dp))
            Muted("Started ${clock(s.optLong("started_at"))} · hosted by ${s.optString("host")}" + if (s.optBoolean("recording")) " · recorded" else "", 12)
        }
        Text(s.optString("title"), style = MaterialTheme.typography.titleLarge)
        val speakers = s.optJSONArray("speakers")?.strings() ?: listOf()
        Muted("${speakers.joinToString(", ")} on stage · ${s.optInt("listeners")} listening", 13)
        if (s.optBoolean("in_reach")) {
            TlButton(
                onClick = { scope.launch { app.call { it.joinSpace(s.getString("id")) }; app.bump() } },
            ) { Text("Listen", fontWeight = FontWeight.Bold) }
            if (s.optBoolean("bluetooth_only")) {
                Muted("Close by, over Bluetooth: the sound may break up now and then.", 12)
            }
        } else {
            Muted("Out of reach right now: whoever told you about it has moved away. Move closer to someone in it.", 12)
        }
    }
}

@Composable
private fun RecordingNote(text: String) {
    Row(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(Tl.warnBg)
            .border(1.dp, Tl.warnLine, RoundedCornerShape(12.dp)).padding(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.size(10.dp).clip(CircleShape).background(Tl.maple))
        Spacer(Modifier.width(8.dp))
        Text(text, color = Tl.warnText, fontSize = 14.sp, modifier = Modifier.weight(1f))
    }
}

@Composable
private fun LiveTag() {
    Text(
        "● LIVE", color = Color.White, fontSize = 11.sp, fontWeight = FontWeight.Bold,
        modifier = Modifier.clip(RoundedCornerShape(6.dp)).background(Tl.maple).padding(horizontal = 7.dp, vertical = 2.dp),
    )
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Room(v: JSONObject) {
    val scope = rememberCoroutineScope()
    val isHost = v.optBoolean("is_host")
    val mic = v.optJSONObject("mic") ?: JSONObject()
    val floor = v.optJSONObject("floor")
    val upNext = v.optJSONArray("up_next")?.objects() ?: listOf()
    val waiting = upNext.map { it.getString("id") }.toSet()
    val micPermission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { ok ->
        if (ok) scope.launch { act("mic_open") } else app.toasts.tryEmit("Speaking needs the microphone.")
    }
    val openMic: () -> Unit = {
        if (app.audio.hasMic()) scope.launch { act("mic_open") } else micPermission.launch(Manifest.permission.RECORD_AUDIO)
    }

    Row(verticalAlignment = Alignment.CenterVertically) {
        LiveTag()
        Spacer(Modifier.width(8.dp))
        Box(Modifier.weight(1f)) {
            Muted(if (isHost) "You're hosting" else "Listening · ${v.optInt("depth")} ${if (v.optInt("depth") == 1) "hop" else "hops"} from the host", 13, maxLines = 2)
        }
        Spacer(Modifier.width(8.dp))
        if (isHost) {
            Button({ scope.launch { act("end") } }, colors = ButtonDefaults.buttonColors(containerColor = Tl.maple, contentColor = Color.White)) { Text("End") }
        } else {
            OutlinedButton({ scope.launch { act("leave") } }) { Text("Leave", color = Tl.soft) }
        }
    }
    Text(v.str("title") ?: "Live Space", style = MaterialTheme.typography.headlineSmall)
    if (v.optBoolean("over_bluetooth")) {
        Muted("Listening over Bluetooth from someone right next to you. If the sound breaks up, getting onto the same Wi-Fi makes it smooth.", 12)
    }

    if (v.optBoolean("recording")) {
        Column(
            Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(Tl.warnBg)
                .border(1.dp, Tl.warnLine, RoundedCornerShape(12.dp)).padding(12.dp),
        ) {
          Row(verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(10.dp).clip(CircleShape).background(Tl.maple))
            Spacer(Modifier.width(8.dp))
            val ms = if (v.isNull("recording_ms")) -1L else v.optLong("recording_ms", -1L)
            Text(
                if (isHost) {
                    "Recording" + (if (ms >= 0) " · ${ms / 60_000}:${"%02d".format(ms / 1_000 % 60)}" else "") +
                        ". When you end the Space it's saved as a video in Movies/Treeline on this phone."
                } else {
                    "This Space is being recorded by the host. Everyone sees this before they speak."
                },
                color = Tl.warnText, fontSize = 14.sp, modifier = Modifier.weight(1f),
            )
          }
          if (mic.optBoolean("needs_ok")) {
              Spacer(Modifier.height(8.dp))
              OutlinedButton({ scope.launch { act("ack") } }) { Text("I'm OK to speak", color = Tl.warnText) }
          }
        }
    }

    // The campfire.
    Campfire(
        v,
        v.optJSONArray("speakers")?.objects() ?: listOf(),
        floor?.optString("id"),
        waiting,
        isHost,
    ) { who -> scope.launch { act("audience", who = who) } }

    // The floor: one voice at a time.
    Panel {
        if (floor != null) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    if (floor.optBoolean("me")) "YOU'RE LIVE" else "SPEAKING", color = Tl.greenInk, fontSize = 11.sp, fontWeight = FontWeight.Bold,
                    modifier = Modifier.clip(RoundedCornerShape(6.dp)).background(Tl.green).padding(horizontal = 7.dp, vertical = 2.dp),
                )
                Spacer(Modifier.width(8.dp))
                Text(if (floor.optBoolean("me")) "You have the floor" else "${floor.optString("name")} has the floor", fontWeight = FontWeight.SemiBold)
            }
            Muted("since ${clock(floor.optLong("since"))} · nobody can talk over them", 12)
            if (floor.optBoolean("me")) {
                LinearProgressIndicator(
                    progress = { mic.optInt("level") / 100f },
                    modifier = Modifier.fillMaxWidth().height(8.dp).clip(RoundedCornerShape(4.dp)),
                    color = Tl.green, trackColor = Tl.line3,
                )
            }
            if (isHost && !floor.optBoolean("me")) {
                OutlinedButton({ scope.launch { act("close_mic", who = floor.getString("id")) } }) { Text("Close their mic", color = Tl.soft) }
            }
        } else {
            Text("The floor is open", fontWeight = FontWeight.SemiBold, color = Tl.heading)
            Muted(if (v.optBoolean("is_speaker")) "Open your mic to speak." else "Speakers take turns, one at a time.", 12)
        }
        if (upNext.isNotEmpty()) {
            Muted("Up next", 12)
            for ((n, u) in upNext.withIndex()) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("${n + 1}. ✋ ${if (u.optBoolean("me")) "You" else u.optString("name")}", color = if (u.optBoolean("me")) Tl.green else Tl.text)
                    if (isHost && !u.optBoolean("me")) {
                        TextButton({ scope.launch { act("close_mic", who = u.getString("id")) } }) { Text("Take out of line", fontSize = 12.sp, color = Tl.muted) }
                    }
                }
            }
        }
        if (v.optBoolean("is_speaker")) {
            val place = if (mic.isNull("place_in_line")) -1 else mic.optInt("place_in_line", -1)
            when {
                mic.optBoolean("needs_ok") -> Muted("The host is recording: tap \"I'm OK to speak\" above to use your mic.", 13)
                mic.optBoolean("live") -> Button({ scope.launch { act("mic_close") } }, colors = ButtonDefaults.buttonColors(containerColor = Tl.maple, contentColor = Color.White)) { Text("■ Close mic", fontWeight = FontWeight.Bold) }
                mic.optBoolean("wants") && place >= 0 -> {
                    Text(if (place == 0) "✋ You're next." else "✋ You're #${place + 1} in line.", fontWeight = FontWeight.SemiBold)
                    Muted("Your mic opens by itself when it's your turn.", 12)
                    OutlinedButton({ scope.launch { act("mic_close") } }) { Text("Leave line", color = Tl.soft) }
                }
                mic.optBoolean("wants") -> Muted("Asking for the floor…", 13)
                floor != null && !floor.optBoolean("me") -> TlButton(openMic) { Text("✋ Raise hand to go next", fontWeight = FontWeight.Bold) }
                else -> TlButton(openMic) { Text("🎙 Open mic", fontWeight = FontWeight.Bold) }
            }
        }
    }

    Comments(v)

    if (isHost) {
        Panel {
            val reqs = v.optJSONArray("requests")?.objects() ?: listOf()
            Text("Requests to speak · ${reqs.size}", fontWeight = FontWeight.SemiBold, color = Tl.heading)
            Setting("Auto-approve", "Bring raised hands up without asking", v.optBoolean("auto_approve"), true) { scope.launch { act("auto", on = it) } }
            Setting("Vouched people only", "Others still come to you for a yes", v.optBoolean("vouched_only"), v.optBoolean("auto_approve")) { scope.launch { act("vouched_only", on = it) } }
            Setting("Record this Space", "Saved as a video on this phone; everyone sees a banner", v.optBoolean("recording"), true) { scope.launch { act("record", on = it) } }
            Setting("Audience comments", "A public comment section while you're live", v.optBoolean("comments_on"), true) { scope.launch { act("comments", on = it) } }
            if (reqs.isEmpty()) Muted("No raised hands.")
            for (r in reqs) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Avatar(r.optString("name"), r.getString("id"), 34)
                    Spacer(Modifier.width(10.dp))
                    Column(Modifier.weight(1f)) {
                        Text(r.optString("name"), fontWeight = FontWeight.SemiBold)
                        Text(
                            (if (r.optBoolean("vouched")) "Vouched" else "Not vouched for yet") + " · asked ${clock(r.optLong("asked_at"))}",
                            color = if (r.optBoolean("vouched")) Tl.muted else Tl.mapleText, fontSize = 12.sp,
                        )
                    }
                    TextButton({ scope.launch { act("decline", who = r.getString("id")) } }) { Text("✕", color = Tl.muted) }
                    TlButton({ scope.launch { act("approve", who = r.getString("id")) } }) { Text("Approve") }
                }
            }
        }
    } else if (!v.optBoolean("is_speaker")) {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            TlButton({ scope.launch { act("hand"); app.toasts.tryEmit("Hand raised. The host will see it.") } }) { Text("✋ Raise hand") }
            OutlinedButton({ scope.launch { act("lower") } }) { Text("Lower hand", color = Tl.soft) }
        }
    }

    // Six reactions in 44 dp circles fit any phone; they wrap rather than
    // running off the edge.
    FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        for ((i, e) in EMOJI.withIndex()) {
            Box(
                Modifier.size(44.dp).clip(CircleShape).background(Tl.raised)
                    .clickable(onClickLabel = "React $e") { scope.launch { act("react", emoji = i) } },
                contentAlignment = Alignment.Center,
            ) { Text(e, fontSize = 20.sp) }
        }
    }
    val recent = v.optJSONArray("reactions")?.objects()?.takeLast(12) ?: listOf()
    if (recent.isNotEmpty()) Text(recent.joinToString(" ") { it.optString("emoji") }, fontSize = 18.sp)
}

/**
 * The Space's public comment section: everyone in the Space sees it, it's
 * gone when the Space ends, and the host can turn it off.
 */
@Composable
private fun Comments(v: JSONObject) {
    val scope = rememberCoroutineScope()
    val on = v.optBoolean("comments_on")
    val list = v.optJSONArray("comments")?.objects() ?: listOf()
    var text by remember { mutableStateOf("") }
    Panel {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text("Comments", style = MaterialTheme.typography.titleLarge, modifier = Modifier.weight(1f))
            Muted(if (list.isEmpty()) "" else "${list.size}", 12)
        }
        Muted(
            when {
                on -> "Public to everyone in this Space · gone when it ends"
                v.optBoolean("is_host") -> "Comments are off. Turn them on in your controls below."
                else -> "The host has turned comments off."
            },
            12,
        )
        if (list.isEmpty()) Muted(if (on) "No comments yet. Say hello." else "No comments.", 13)
        for (c in list.takeLast(60)) {
            Row(verticalAlignment = Alignment.Top) {
                Avatar(c.optString("name"), c.optString("id"), 30)
                Spacer(Modifier.width(10.dp))
                Column(Modifier.weight(1f)) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text(
                            c.optString("name"), fontWeight = FontWeight.SemiBold, fontSize = 13.sp, color = Tl.heading,
                            maxLines = 1, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f, fill = false).clickable { ProfileSheet.id = c.optString("id") },
                        )
                        Spacer(Modifier.width(5.dp))
                        BadgeRow(c.badges(), 13)
                        if (c.optBoolean("trusted") && !c.optBoolean("me")) {
                            Spacer(Modifier.width(3.dp))
                            MapleBadge()
                        }
                        Spacer(Modifier.width(6.dp))
                        Muted(clock(c.optLong("at")), 11)
                    }
                    Text(c.optString("text"), fontSize = 15.sp, color = if (c.optBoolean("me")) Tl.soft else Tl.text)
                }
            }
        }
        if (on) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                OutlinedTextField(
                    text, { text = it.take(280) }, Modifier.weight(1f),
                    placeholder = { Text("Say something to the room…") }, singleLine = true, colors = tlFieldColors(),
                )
                Spacer(Modifier.width(8.dp))
                TlButton(
                    {
                        val t = text.trim()
                        if (t.isNotEmpty()) scope.launch {
                            if (app.call { it.spaceComment(t) } != null) {
                                text = ""
                                app.bump()
                            }
                        }
                    },
                ) { Text("Send") }
            }
        }
    }
}

@Composable
private fun Setting(label: String, sub: String, on: Boolean, enabled: Boolean, set: (Boolean) -> Unit) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(label)
            Muted(sub, 12)
        }
        Switch(on, set, enabled = enabled, colors = SwitchDefaults.colors(checkedTrackColor = Tl.green, checkedThumbColor = Tl.ground))
    }
}
