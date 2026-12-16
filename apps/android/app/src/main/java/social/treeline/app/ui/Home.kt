package social.treeline.app.ui

import android.Manifest
import android.net.Uri
import android.provider.OpenableColumns
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.heightIn
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.material.icons.outlined.ChatBubbleOutline
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.AttachFile
import androidx.compose.material.icons.filled.Videocam
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.FormatQuote
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.Repeat
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.foundation.layout.Box
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.foundation.clickable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject

private fun limitFor(kind: String) = when (kind) { "article" -> 20_000; "voice" -> 280; else -> 600 }

@Composable
fun tlFieldColors() = OutlinedTextFieldDefaults.colors(
    focusedBorderColor = Tl.green, unfocusedBorderColor = Tl.line3,
    focusedContainerColor = Color.Transparent, unfocusedContainerColor = Color.Transparent,
    cursorColor = Tl.green,
)

@OptIn(androidx.compose.foundation.layout.ExperimentalLayoutApi::class)
@Composable
fun HomeScreen() {
    val changes by app.changes.collectAsState()
    val scope = rememberCoroutineScope()
    val ctx = LocalContext.current
    var filter by remember { mutableStateOf<String?>(null) }
    var onlyMet by remember { mutableStateOf(false) }
    var feed by remember { mutableStateOf(listOf<JSONObject>()) }
    var status by remember { mutableStateOf(JSONObject()) }

    // Composer
    var kind by remember { mutableStateOf("story") }
    var text by remember { mutableStateOf("") }
    var title by remember { mutableStateOf("") }
    val attacher = rememberAttacher(private = false)
    val attachments = attacher.items
    var note by remember { mutableStateOf<JSONObject?>(null) }
    var noteStatus by remember { mutableStateOf<JSONObject?>(null) }
    var quoting by remember { mutableStateOf<JSONObject?>(null) }
    var posting by remember { mutableStateOf(false) }
    // The composer is one tidy line until you tap it (a quote opens it too).
    var composing by remember { mutableStateOf(false) }
    val focus = remember { androidx.compose.ui.focus.FocusRequester() }
    var allowance by remember { mutableStateOf(JSONObject().put("left", 7).put("wait_secs", 0)) }
    var waitLeft by remember { mutableStateOf(0L) }
    val list = rememberLazyListState()

    LaunchedEffect(changes, filter, onlyMet) {
        app.call { it.feed(!onlyMet, filter) }?.let { feed = JSONArray(it).objects() }
        app.call { it.status() }?.let { status = JSONObject(it) }
        app.call { it.postStatus() }?.let { allowance = JSONObject(it); waitLeft = allowance.optLong("wait_secs") }
    }
    LaunchedEffect(waitLeft) {
        if (waitLeft > 0) {
            delay(1_000)
            waitLeft -= 1
            if (waitLeft == 0L) app.bump()
        }
    }
    LaunchedEffect(noteStatus?.optBoolean("recording")) {
        while (noteStatus?.optBoolean("recording") == true) {
            delay(150)
            noteStatus = app.call { JSONObject(it.noteStatus()) }
        }
    }

    val startNote: () -> Unit = {
        scope.launch {
            app.audio.stopClip()
            if (app.call { it.noteStart() } != null) {
                note = null
                noteStatus = JSONObject().put("recording", true).put("ms", 0)
            }
        }
    }
    val micPermission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { ok ->
        if (ok) startNote() else app.toasts.tryEmit("Voice notes need the microphone.")
    }

    fun post() {
        attacher.videoPct?.let { app.toasts.tryEmit("The video is still being prepared ($it%). Post when it's ready."); return }
        if (kind == "voice" && note == null) { app.toasts.tryEmit("Record a voice note first."); return }
        if (text.isBlank() && attachments.isEmpty() && note == null && quoting == null) return
        posting = true
        scope.launch {
            val hashes = attachments.map { it.getString("hash") }.toMutableList()
            if (kind == "voice") note?.let { hashes.add(0, it.getString("hash")) }
            val ok = app.call {
                it.publish(kind, text.trim(), if (kind == "article") title.trim() else null, hashes, quoting?.getString("id"))
            }
            posting = false
            if (ok != null) {
                text = ""; title = ""; attachments.clear(); note = null; quoting = null
                composing = false
                app.bump()
                list.animateScrollToItem(0)
            }
        }
    }

    LazyColumn(Modifier.fillMaxSize(), state = list) {
        item {
            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                OfflineBanner()
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("Home", style = androidx.compose.material3.MaterialTheme.typography.headlineSmall)
                    Spacer(Modifier.weight(1f))
                    val n = status.optInt("neighbors")
                    StatusDot(n > 0)
                    Spacer(Modifier.width(6.dp))
                    Muted("$n nearby", 13)
                }
                androidx.compose.foundation.layout.FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    for ((label, f) in listOf("Latest" to null, "Articles" to "article", "Voices" to "voice")) {
                        TlChip(label, filter == f) { filter = f }
                    }
                    TlChip("Met only", onlyMet) { onlyMet = !onlyMet }
                }

                // ---- Composer ----
                if (!composing && quoting == null) {
                    Row(
                        Modifier.fillMaxWidth().clip(RoundedCornerShape(24.dp)).background(Tl.surface)
                            .border(1.dp, Tl.line3, RoundedCornerShape(24.dp))
                            .clickable(onClickLabel = "Write a post") { composing = true }
                            .padding(start = 18.dp, end = 6.dp, top = 6.dp, bottom = 6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text.ifBlank { "Share a story, a photo, a thought…" },
                            color = if (text.isBlank()) Tl.muted else Tl.text, fontSize = 16.sp,
                            maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
                        )
                        Box(Modifier.size(38.dp).clip(CircleShape).background(actionBrush()), contentAlignment = Alignment.Center) {
                            Icon(Icons.Filled.Edit, contentDescription = null, tint = Tl.onAction, modifier = Modifier.size(18.dp))
                        }
                    }
                } else Panel {
                    LaunchedEffect(Unit) { runCatching { focus.requestFocus() } }
                    Row(verticalAlignment = Alignment.CenterVertically) {
                      androidx.compose.foundation.layout.FlowRow(Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        for ((label, k) in listOf("Story" to "story", "Article" to "article", "Voice" to "voice")) {
                            TlChip(label, kind == k) {
                                kind = k
                                if (k != "story") quoting = null
                            }
                        }
                      }
                      IconButton({ composing = false; quoting = null }) {
                          androidx.compose.material3.Icon(Icons.Filled.Close, "Close the composer (your draft stays)", tint = Tl.muted)
                      }
                    }
                    if (kind == "article") {
                        OutlinedTextField(
                            title, { if (it.length <= 140) title = it }, Modifier.fillMaxWidth(),
                            placeholder = { Text("Title") }, singleLine = true, colors = tlFieldColors(),
                        )
                    }
                    OutlinedTextField(
                        text, { text = it }, Modifier.fillMaxWidth().focusRequester(focus)
                            .heightIn(min = if (kind == "article") 180.dp else 96.dp),
                        placeholder = {
                            Text(
                                when {
                                    quoting != null -> "Add your thoughts"
                                    kind == "voice" -> "Say what it's about (optional)"
                                    kind == "article" -> "Write your article…"
                                    else -> "Share a story, a photo, a thought…"
                                },
                            )
                        },
                        textStyle = androidx.compose.material3.MaterialTheme.typography.bodyLarge,
                        colors = tlFieldColors(),
                    )
                    quoting?.let { q ->
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Muted("Quoting")
                            Spacer(Modifier.weight(1f))
                            TextButton({ quoting = null }) { Text("Don't quote", color = Tl.muted) }
                        }
                        QuoteCard(q, big = false)
                    }
                    if (kind == "voice") {
                        VoiceRecorder(
                            status = noteStatus, note = note,
                            onStart = {
                                if (app.audio.hasMic()) startNote() else micPermission.launch(Manifest.permission.RECORD_AUDIO)
                            },
                            onStop = {
                                scope.launch {
                                    noteStatus = null
                                    app.call { it.noteStop() }?.let {
                                        val n = JSONObject(it)
                                        note = n
                                        app.toasts.tryEmit(
                                            if (n.optBoolean("silent")) "The microphone only picked up silence. Check it isn't muted, then re-record."
                                            else "Voice note ready. Checked by Shield.",
                                        )
                                    }
                                }
                            },
                            onCancel = { scope.launch { app.call { it.noteCancel() }; noteStatus = null } },
                            onDelete = { note = null },
                        )
                    }
                    AttachChips(attacher)
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        AttachButton(attacher)
                        Column(Modifier.weight(1f)) {
                            val left = allowance.optInt("left", 7)
                            when {
                                waitLeft > 0 -> Text("7 posts done · next in ${mmss(waitLeft * 1000)}", color = Tl.mapleText, fontSize = 12.sp, fontWeight = FontWeight.SemiBold)
                                left < 7 -> Text("$left of 7 left", color = if (left <= 2) Tl.mapleText else Tl.muted, fontSize = 12.sp)
                                else -> Muted("Shield checks every file", 12)
                            }
                            val max = limitFor(kind)
                            Text("${text.length} / $max", color = if (text.length > max) Tl.mapleText else Tl.muted, fontSize = 12.sp)
                        }
                        TlButton(
                            ::post, enabled = !posting && waitLeft == 0L,
                        ) { Text(if (posting) "Posting…" else "Post", fontWeight = FontWeight.Bold) }
                    }
                }
            }
        }
        if (feed.isEmpty()) {
            item {
                Column(Modifier.fillMaxWidth().padding(32.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                    Text("Quiet out here", style = androidx.compose.material3.MaterialTheme.typography.titleLarge)
                    Spacer(Modifier.height(6.dp))
                    Muted("Posts from people nearby show up as their phones and computers come into range. Write the first one.", 14)
                }
            }
        }
        items(feed, key = { it.getString("id") }) { p ->
            PostItem(p, onQuote = { target ->
                quoting = target
                kind = "story"
                scope.launch { list.animateScrollToItem(0) }
            })
            HorizontalDivider(color = Tl.line)
        }
    }
}

@Composable
fun TlChip(label: String, selected: Boolean, onClick: () -> Unit) {
    FilterChip(
        selected, onClick, label = { Text(label) },
        colors = FilterChipDefaults.filterChipColors(
            selectedContainerColor = Tl.chipOn, selectedLabelColor = Tl.onChipOn,
            containerColor = Color.Transparent, labelColor = Tl.soft,
        ),
    )
}

@Composable
private fun VoiceRecorder(status: JSONObject?, note: JSONObject?, onStart: () -> Unit, onStop: () -> Unit, onCancel: () -> Unit, onDelete: () -> Unit) {
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(14.dp)).background(Tl.ground)
            .border(1.dp, Tl.line, RoundedCornerShape(14.dp)).padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        when {
            status != null && status.optBoolean("recording") -> {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Spacer(Modifier.size(12.dp).clip(CircleShape).background(Tl.maple))
                    Spacer(Modifier.width(8.dp))
                    Text("Recording ${mmss(status.optLong("ms"))}", fontWeight = FontWeight.SemiBold)
                    Spacer(Modifier.width(10.dp))
                    LinearProgressIndicator(
                        progress = { status.optInt("level") / 100f },
                        modifier = Modifier.weight(1f).height(8.dp).clip(RoundedCornerShape(4.dp)),
                        color = Tl.green, trackColor = Tl.line3,
                    )
                }
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedButton(onCancel) { Text("Cancel", color = Tl.soft) }
                    TlButton(onStop) { Text("■ Stop") }
                    Spacer(Modifier.weight(1f))
                    Muted(if (status.optBoolean("full")) "That's the 3-minute limit." else "up to 3:00", 12)
                }
            }
            note != null -> {
                ClipPlayer(note.getString("hash"), true, note.optLong("duration_ms"))
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    Muted("Voice note · ${mmss(note.optLong("duration_ms"))} · ✓ Shield", 12)
                    Spacer(Modifier.weight(1f))
                    TextButton(onDelete) { Text("Delete", color = Tl.muted) }
                    TextButton(onStart) { Text("Re-record", color = Tl.green) }
                }
            }
            else -> {
                Button(onStart, colors = ButtonDefaults.buttonColors(containerColor = Tl.maple, contentColor = androidx.compose.ui.graphics.Color.White)) {
                    Text("● Record a voice note", fontWeight = FontWeight.Bold)
                }
                Muted("Up to 3 minutes. Nothing is sent until you post.", 12)
            }
        }
    }
}

/** A post inside a quote or repost. */
@Composable
fun QuoteCard(q: JSONObject, big: Boolean) {
    if (q.optBoolean("hidden")) {
        Muted("From someone you've hidden.")
        return
    }
    val mod = if (big) Modifier.fillMaxWidth() else Modifier.fillMaxWidth().clip(RoundedCornerShape(14.dp))
        .border(1.dp, Tl.line3, RoundedCornerShape(14.dp)).padding(12.dp)
    Column(mod, verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Avatar(q.optString("author_name"), q.optString("author"), if (big) 40 else 22)
            Spacer(Modifier.width(8.dp))
            Text(
                q.optString("author_name"), fontWeight = FontWeight.SemiBold, fontSize = 14.sp, color = Tl.heading,
                modifier = Modifier.weight(1f, fill = false).clickable(onClickLabel = "See profile") { ProfileSheet.id = q.optString("author") },
                maxLines = 1, overflow = TextOverflow.Ellipsis,
            )
            if (q.badges().isNotEmpty()) {
                Spacer(Modifier.width(5.dp))
                BadgeRow(q.badges(), 13)
            }
            Spacer(Modifier.width(8.dp))
            Muted("Sent ${clock(q.optLong("sent_at"))}", 12)
        }
        when (q.optString("kind")) {
            "article" -> Kicker("ARTICLE")
            "voice" -> Kicker("VOICE")
        }
        q.str("title")?.let { Text(it, style = androidx.compose.material3.MaterialTheme.typography.titleLarge) }
        val t = q.optString("text")
        val shown = if (!big && q.optString("kind") == "article" && t.length > 320) t.take(320).trimEnd() + "…" else t
        if (shown.isNotEmpty()) Text(shown, style = androidx.compose.material3.MaterialTheme.typography.bodyLarge, fontSize = if (big) 17.sp else 15.sp)
        MediaList(q.optJSONArray("media") ?: JSONArray(), q.optJSONArray("media_ready") ?: JSONArray())
        q.optJSONObject("quoted")?.let { inner ->
            Muted(
                if (inner.optBoolean("hidden")) "Quoting someone you've hidden"
                else "Quoting ${inner.optString("author_name")}: ${inner.str("title") ?: inner.optString("text")}",
                12, maxLines = 1,
            )
        }
    }
}

@Composable
@OptIn(androidx.compose.foundation.layout.ExperimentalLayoutApi::class)
private fun PostItem(p: JSONObject, onQuote: (JSONObject) -> Unit) {
    val scope = rememberCoroutineScope()
    val mine = p.optBoolean("mine")
    val times = if (mine) "Sent ${clock(p.optLong("sent_at"))}" else {
        "Sent ${clock(p.optLong("sent_at"))} · Received ${clock(p.optLong("received_at"))}"
    }
    var menu by remember { mutableStateOf(false) }
    val hide: () -> Unit = {
        menu = false
        scope.launch {
            if (app.call { it.hidePerson(p.getString("author")) } != null) {
                app.toasts.tryEmit("Hidden ${p.optString("author_name")}. Undo in People.")
                app.bump()
            }
        }
    }
    val target = if (p.optString("kind") == "repost") p.optJSONObject("quoted") ?: p else p

    Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (p.optString("kind") == "repost" && p.optJSONObject("quoted") != null) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Icon(Icons.Filled.Repeat, null, tint = Tl.muted, modifier = Modifier.size(16.dp))
                Spacer(Modifier.width(6.dp))
                Muted("${if (mine) "You" else p.optString("author_name")} reposted · $times", 12, maxLines = 2)
                Spacer(Modifier.weight(1f))
                if (!mine) PostMenu(menu, { menu = it }, hide)
            }
            QuoteCard(p.getJSONObject("quoted"), big = true)
        } else {
            Row(verticalAlignment = Alignment.Top) {
                val openProfile = { ProfileSheet.id = p.optString("author") }
                Box(Modifier.clickable(onClickLabel = "See profile") { openProfile() }) {
                    Avatar(p.optString("author_name"), p.optString("author"))
                }
                Spacer(Modifier.width(12.dp))
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text(
                            p.optString("author_name"), fontWeight = FontWeight.SemiBold, color = Tl.heading,
                            modifier = Modifier.weight(1f, fill = false).clickable(onClickLabel = "See profile") { openProfile() },
                            maxLines = 1, overflow = TextOverflow.Ellipsis,
                        )
                        if (p.badges().isNotEmpty()) {
                            Spacer(Modifier.width(6.dp))
                            BadgeRow(p.badges())
                        }
                        if (p.optBoolean("trusted") && !mine) {
                            Spacer(Modifier.width(6.dp))
                            MapleBadge()
                        }
                        Spacer(Modifier.weight(1f))
                        if (!mine) PostMenu(menu, { menu = it }, hide)
                    }
                    Muted(times, 12)
                    when (p.optString("kind")) {
                        "article" -> Kicker("ARTICLE")
                        "voice" -> Kicker("VOICE")
                    }
                    p.str("title")?.let { Text(it, style = androidx.compose.material3.MaterialTheme.typography.titleLarge) }
                    val t = p.optString("text")
                    if (t.isNotEmpty()) Text(t, style = androidx.compose.material3.MaterialTheme.typography.bodyLarge)
                    MediaList(p.optJSONArray("media") ?: JSONArray(), p.optJSONArray("media_ready") ?: JSONArray())
                    p.optJSONObject("quoted")?.let { QuoteCard(it, big = false) }
                    Trail(p)
                }
            }
        }
        // Reactions, comments, repost and quote, for the post itself (the
        // original, for a repost).
        val hidden = target.optBoolean("hidden")
        val reactTo = p.optString("target", p.optString("id"))
        var commentsOpen by remember(reactTo) { mutableStateOf(false) }
        androidx.compose.foundation.layout.FlowRow(
            horizontalArrangement = Arrangement.spacedBy(2.dp),
            verticalArrangement = Arrangement.spacedBy(2.dp),
            modifier = Modifier.padding(start = if (p.optString("kind") == "repost") 0.dp else 52.dp),
        ) {
            ReactBar(p.optJSONObject("reactions"), p.optInt("my_reaction"), compact = true) { e ->
                scope.launch {
                    app.call { it.reactPost(reactTo, e.toUByte()) }
                    app.bump()
                }
            }
            Spacer(Modifier.width(6.dp))
            PostAction(
                Icons.Outlined.ChatBubbleOutline, p.optInt("comments"), "Comments",
                if (commentsOpen) Tl.heading else Tl.muted,
            ) { commentsOpen = !commentsOpen }
            val reposted = p.optBoolean("reposted_by_me")
            PostAction(Icons.Filled.Repeat, p.optInt("reposts"), if (reposted) "Reposted" else "Repost", if (reposted) Tl.green else Tl.muted, enabled = !hidden) {
                if (reposted) {
                    app.toasts.tryEmit("You've already reposted this.")
                } else {
                    scope.launch {
                        if (app.call { it.repost(target.getString("id")) } != null) {
                            app.toasts.tryEmit("Reposted.")
                            app.bump()
                        }
                    }
                }
            }
            PostAction(Icons.Filled.FormatQuote, p.optInt("quotes"), "Quote", Tl.muted, enabled = !hidden) { onQuote(target) }
        }
        if (commentsOpen) PostComments(reactTo)
    }
}

/** A small action under a post: an icon, and the count once there is one. */
@Composable
private fun PostAction(
    icon: androidx.compose.ui.graphics.vector.ImageVector, count: Int, label: String, tint: Color,
    enabled: Boolean = true, onClick: () -> Unit,
) {
    Row(
        Modifier.clip(RoundedCornerShape(50)).clickable(enabled = enabled, onClickLabel = label, onClick = onClick)
            .heightIn(min = 40.dp).padding(horizontal = 10.dp)
            .described(if (count > 0) "$label: $count" else label),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(icon, contentDescription = null, tint = if (enabled) tint else Tl.muted.copy(alpha = 0.4f), modifier = Modifier.size(18.dp))
        if (count > 0) {
            Spacer(Modifier.width(5.dp))
            Text("$count", color = tint, fontSize = 13.sp)
        }
    }
}

private fun Modifier.described(desc: String) =
    this.then(Modifier.semantics(mergeDescendants = true) { contentDescription = desc })

@Composable
private fun PostMenu(open: Boolean, setOpen: (Boolean) -> Unit, hide: () -> Unit) {
    androidx.compose.foundation.layout.Box {
        IconButton({ setOpen(true) }, Modifier.size(28.dp)) {
            Icon(Icons.Filled.MoreVert, "More", tint = Tl.muted, modifier = Modifier.size(18.dp))
        }
        DropdownMenu(open, { setOpen(false) }) {
            DropdownMenuItem(text = { Text("Hide this person") }, onClick = hide)
        }
    }
}
