package social.treeline.app.ui

import androidx.activity.compose.BackHandler
import android.Manifest
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.AccountBalanceWallet
import kotlinx.coroutines.delay
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.material.icons.filled.Info
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CheckboxDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject

/** A conversation: a person (dm) or a group. */
/** `draft`: text to start the box with ("Is your canoe still available?"). */
data class Thread(val type: String, val id: String, val name: String, val draft: String? = null)

@Composable
fun MessagesScreen(open: Thread?, setOpen: (Thread?) -> Unit) {
    val drafts = remember { mutableStateMapOf<String, String>() }
    if (open != null) {
        BackHandler { setOpen(null) }
        ThreadView(open, drafts[open.id] ?: open.draft ?: "", { drafts[open.id] = it }, openOther = { setOpen(it) }) { setOpen(null) }
    } else {
        Conversations(setOpen)
    }
}

@Composable
private fun Conversations(setOpen: (Thread) -> Unit) {
    val changes by app.changes.collectAsState()
    var people by remember { mutableStateOf(listOf<JSONObject>()) }
    // Everyone you've paired with, and anyone who has messaged you (even
    // before you've paired back on this phone). Newest first.
    var convos by remember { mutableStateOf(listOf<JSONObject>()) }
    var groups by remember { mutableStateOf(listOf<JSONObject>()) }
    var invites by remember { mutableStateOf(listOf<JSONObject>()) }
    val listScope = rememberCoroutineScope()
    var newGroup by remember { mutableStateOf(false) }
    LaunchedEffect(changes) {
        app.call { it.people() }?.let { people = JSONArray(it).objects().filter { p -> p.optBoolean("named") || p.optBoolean("trusted") } }
        app.call { it.conversations() }?.let { convos = JSONArray(it).objects() }
        app.call { it.groups() }?.let { groups = JSONArray(it).objects() }
        app.call { it.groupInvites() }?.let { invites = JSONArray(it).objects() }
    }
    LazyColumn(Modifier.fillMaxSize()) {
        item {
            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("Messages", style = MaterialTheme.typography.headlineSmall)
                    Spacer(Modifier.weight(1f))
                    OutlinedButton({ newGroup = true }) { Text("New group", color = Tl.soft) }
                }
                Muted("🔒 End-to-end encrypted: phones that carry your messages can't read them. Screenshots are blocked here.", 12)
            }
        }
        item { SectionLabel("PEOPLE") }
        if (convos.isEmpty()) item { Column(Modifier.padding(horizontal = 16.dp)) { Muted("Pair with someone in People to message them.") } }
        items(convos, key = { "p" + it.getString("id") }) { p ->
            val last = if (p.isNull("last")) null else p.optString("last")
            val sub = listOfNotNull(if (p.optBoolean("paired")) null else "Not paired back yet", last).joinToString(" · ").ifEmpty { null }
            ConversationRow(p.optString("name"), p.getString("id"), sub) {
                setOpen(Thread("dm", p.getString("id"), p.optString("name")))
            }
        }
        item { SectionLabel("GROUPS") }
        // Groups you were added to by someone you haven't paired back with:
        // they wait for a yes or no, like a message request.
        items(invites, key = { "i" + it.getString("id") }) { g ->
            Column(
                Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp)
                    .clip(RoundedCornerShape(14.dp)).background(Tl.surface).border(1.dp, Tl.line3, RoundedCornerShape(14.dp))
                    .padding(12.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(g.optString("name"), fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
                Muted("${g.optString("from")} added you · ${g.optInt("members")} members · not paired back yet", 12)
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    TlButton({
                        listScope.launch {
                            if (app.call { it.acceptGroupInvite(g.getString("id")) } != null) {
                                app.bump()
                                setOpen(Thread("group", g.getString("id"), g.optString("name")))
                            }
                        }
                    }) { Text("Join") }
                    OutlinedButton({
                        listScope.launch {
                            app.call { it.declineGroupInvite(g.getString("id")) }
                            app.bump()
                        }
                    }) { Text("Decline", color = Tl.soft) }
                }
            }
        }
        if (groups.isEmpty() && invites.isEmpty()) item { Column(Modifier.padding(horizontal = 16.dp)) { Muted("No groups yet.") } }
        // A group you left and were invited back to shows once, as the invite.
        val invited = invites.map { it.optString("id") }.toSet()
        items(groups.filter { it.getString("id") !in invited }.sortedByDescending { it.optLong("last_at") }, key = { "g" + it.getString("id") }) { g ->
            ConversationRow(g.optString("name"), g.getString("id"), groupSubtitle(g)) {
                setOpen(Thread("group", g.getString("id"), g.optString("name")))
            }
        }
    }
    if (newGroup) NewGroupDialog(people, close = { newGroup = false }) { id, name -> setOpen(Thread("group", id, name)) }
}

/**
 * They messaged you, but you haven't paired with them on this phone: their
 * check words, to compare with "Your check words" in People on their phone, and
 * a button to pair back once they match.
 */
@Composable
private fun PairBack(t: Thread, changes: Long) {
    val scope = rememberCoroutineScope()
    var info by remember(t.id) { mutableStateOf<JSONObject?>(null) }
    var name by remember(t.id) { mutableStateOf(t.name.substringBefore(" ~")) }
    LaunchedEffect(changes, t.id) {
        info = app.call { it.conversations() }?.let { l -> JSONArray(l).objects().firstOrNull { it.optString("id") == t.id } }
    }
    val c = info ?: return
    if (c.optBoolean("paired")) return
    val words = c.optJSONArray("words")?.strings()?.joinToString(" · ") ?: return
    Column(
        Modifier.fillMaxWidth().padding(12.dp).clip(RoundedCornerShape(14.dp)).background(Tl.raised).padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text("You haven't paired with ${t.name} on this phone.", fontWeight = FontWeight.SemiBold, fontSize = 14.sp)
        Muted("Their messages are end-to-end encrypted. To be sure it's really them, compare these words with \u201cYour check words\u201d in People on their phone:", 13)
        Text(words, color = Tl.green, fontWeight = FontWeight.SemiBold, fontSize = 16.sp)
        Row(verticalAlignment = Alignment.CenterVertically) {
            OutlinedTextField(name, { name = it.take(40) }, Modifier.weight(1f), singleLine = true, placeholder = { Text("Their name") }, colors = tlFieldColors())
            Spacer(Modifier.width(8.dp))
            TlButton({
                scope.launch {
                    if (app.call { it.confirmSender(t.id, name) } != null) {
                        app.toasts.tryEmit("Paired, and vouched for: you checked in person.")
                        app.bump()
                    }
                }
            }) { Text("They match") }
        }
    }
}

@Composable
fun SectionLabel(text: String) {
    Text(text, color = Tl.muted, fontSize = 12.sp, fontWeight = FontWeight.Bold, letterSpacing = 1.sp, modifier = Modifier.padding(horizontal = 16.dp, vertical = 10.dp))
}

@Composable
private fun ConversationRow(name: String, id: String, sub: String?, onClick: () -> Unit) {
    Row(Modifier.fillMaxWidth().clickable(onClick = onClick).padding(horizontal = 16.dp, vertical = 10.dp), verticalAlignment = Alignment.CenterVertically) {
        Avatar(name, id)
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Text(name, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
            sub?.let { Muted(it, 12, maxLines = 1) }
        }
    }
}

@Composable
private fun NewGroupDialog(people: List<JSONObject>, close: () -> Unit, opened: (String, String) -> Unit) {
    val scope = rememberCoroutineScope()
    var name by remember { mutableStateOf("") }
    val picked = remember { mutableStateMapOf<String, Boolean>() }
    AlertDialog(
        onDismissRequest = close,
        containerColor = Tl.solid,
        title = { Text("New group") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(name, { name = it.take(60) }, placeholder = { Text("Group name") }, singleLine = true, colors = tlFieldColors())
                Muted("Only people you've paired with can be added. Only members can read it.", 12)
                for (p in people.filter { !it.optBoolean("machine") && it.optBoolean("trusted") }) {
                    val id = p.getString("id")
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Checkbox(picked[id] == true, { picked[id] = it }, colors = CheckboxDefaults.colors(checkedColor = Tl.green))
                        Text(p.optString("name"))
                    }
                }
            }
        },
        confirmButton = {
            TlButton(
                onClick = {
                    val members = picked.filterValues { it }.keys.toList()
                    if (name.isBlank() || members.isEmpty()) {
                        app.toasts.tryEmit("Give it a name and pick at least one person.")
                    } else {
                        scope.launch {
                            val made = app.call { it.createGroup(name.trim(), members) }
                            if (made != null) {
                                app.bump()
                                close()
                                // The engine answers with the new group's id, as JSON text.
                                runCatching { org.json.JSONTokener(made).nextValue() as String }.getOrNull()?.let { opened(it, name.trim()) }
                            }
                        }
                    }
                },
            ) { Text("Create") }
        },
        dismissButton = { TextButton(close) { Text("Cancel", color = Tl.muted) } },
    )
}

@Composable
private fun ThreadView(t: Thread, draft: String, setDraft: (String) -> Unit, openOther: (Thread) -> Unit, back: () -> Unit) {
    val changes by app.changes.collectAsState()
    // Groups: members, roles and settings, for the header, the info panel
    // and whether you can send (build 46).
    val ginfo = if (t.type == "group") rememberGroupInfo(t.id) else null
    var showInfo by remember(t.id) { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    var items by remember(t.id) { mutableStateOf(listOf<JSONObject>()) }
    val list = rememberLazyListState()
    LaunchedEffect(changes, t.id) {
        val text = app.call { if (t.type == "dm") it.dmThread(t.id) else it.groupThread(t.id) }
        if (text != null) {
            val fresh = JSONArray(text).objects()
            val grew = fresh.size > items.size
            items = fresh
            if (grew && fresh.isNotEmpty()) list.animateScrollToItem(fresh.size - 1)
        }
    }
    // The keyboard is handled for every screen in MainActivity.
    Column(Modifier.fillMaxSize()) {
        Row(Modifier.fillMaxWidth().padding(8.dp), verticalAlignment = Alignment.CenterVertically) {
            IconButton(back) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back", tint = Tl.soft) }
            val title = ginfo?.optString("name")?.takeIf { it.isNotEmpty() } ?: t.name
            Row(
                Modifier.weight(1f).clip(RoundedCornerShape(12.dp)).clickable(enabled = t.type == "group", onClickLabel = "Group info") { showInfo = true },
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Avatar(title, t.id, 34)
                Spacer(Modifier.width(10.dp))
                Column(Modifier.weight(1f)) {
                    Text(title, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
                    val sub = when {
                        t.type == "dm" -> "Encrypted · screenshots blocked"
                        ginfo == null -> "Group · encrypted"
                        !ginfo.optBoolean("in_group") -> "You're no longer in this group"
                        else -> {
                            val names = (ginfo.optJSONArray("members")?.objects() ?: emptyList()).map { if (it.optBoolean("me")) "you" else it.optString("name").substringBefore(" ~") }
                            "${names.size} ${if (names.size == 1) "member" else "members"} · " + names.take(4).joinToString(", ") + if (names.size > 4) " +${names.size - 4}" else ""
                        }
                    }
                    Muted(sub, 12, maxLines = 1)
                }
            }
            if (t.type == "group") {
                IconButton({ showInfo = true }) { Icon(Icons.Filled.Info, "Group info and members", tint = Tl.green) }
            }
            if (t.type == "dm") {
                var askWallet by remember(t.id) { mutableStateOf<JSONObject?>(null) }
                IconButton({
                    scope.launch {
                        val w = app.call { it.myWallet() }?.let { if (it == "null") null else JSONObject(it) }
                        if (w == null) app.toasts.tryEmit("Add your wallet first: People › Your wallet, for getting paid.") else askWallet = w
                    }
                }) { Icon(Icons.Filled.AccountBalanceWallet, "Send your wallet so they can pay you", tint = Tl.green) }
                askWallet?.let { w ->
                    androidx.compose.material3.AlertDialog(
                        onDismissRequest = { askWallet = null },
                        title = { Text("Send your wallet?") },
                        text = { Text("${t.name} will see your ${w.optString("coin")} address and a QR code, so they can pay you.") },
                        confirmButton = {
                            TextButton({
                                askWallet = null
                                scope.launch { if (app.call { it.sendWallet(t.id) } != null) { app.toasts.tryEmit("Wallet sent."); app.bump() } }
                            }) { Text("Send", color = Tl.green) }
                        },
                        dismissButton = { TextButton({ askWallet = null }) { Text("Cancel", color = Tl.soft) } },
                    )
                }
            }
        }
        if (showInfo) {
            GroupInfoDialog(
                t.id, close = { showInfo = false },
                openDm = { pid, pname -> openOther(Thread("dm", pid, pname)) },
                deleted = back,
            )
        }
        HorizontalDivider(color = Tl.line)
        if (t.type == "dm") PairBack(t, changes)
        LazyColumn(Modifier.weight(1f).fillMaxWidth().padding(horizontal = 12.dp), state = list, verticalArrangement = Arrangement.spacedBy(8.dp)) {
            item { Spacer(Modifier.padding(4.dp)) }
            itemsIndexed(items, key = { _, m -> m.optString("id") }) { i, m ->
                if (m.optBoolean("system")) {
                    SystemLine(m)
                    return@itemsIndexed
                }
                // In a group, a run of messages from one person shows their
                // name and picture once.
                val prev = items.getOrNull(i - 1)
                val firstOfRun = prev == null || prev.optBoolean("system") || prev.optBoolean("mine") || prev.optString("from") != m.optString("from")
                Bubble(m, t.type == "group", firstOfRun) { e ->
                    scope.launch {
                        app.call { it.reactMessage(t.type, t.id, m.optString("id"), e.toUByte()) }
                        app.bump()
                    }
                }
            }
            item { Spacer(Modifier.padding(4.dp)) }
        }
        if (ginfo != null && (!ginfo.optBoolean("in_group") || ginfo.optBoolean("closed") || !ginfo.optBoolean("can_post"))) {
            GroupLockedBar(ginfo) { scope.launch { if (groupManage(t.id, "delete")) back() } }
            return@Column
        }
        // Photos, videos, files and voice notes: checked by Shield on this
        // phone, then sealed inside the conversation (never public).
        val attacher = rememberAttacher(private = true, key = t.id)
        var noteStatus by remember(t.id) { mutableStateOf<JSONObject?>(null) }
        LaunchedEffect(noteStatus?.optBoolean("recording")) {
            while (noteStatus?.optBoolean("recording") == true) {
                delay(150)
                noteStatus = app.call { JSONObject(it.noteStatus()) }
            }
        }
        val startNote: () -> Unit = {
            scope.launch {
                app.audio.stopClip()
                if (app.call { it.noteStart() } != null) noteStatus = JSONObject().put("recording", true).put("ms", 0)
            }
        }
        val micPermission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { ok ->
            if (ok) startNote() else app.toasts.tryEmit("Voice notes need the microphone.")
        }
        Column(Modifier.fillMaxWidth().padding(horizontal = 10.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            AttachChips(attacher)
            if (noteStatus?.optBoolean("recording") == true) {
                val st = noteStatus ?: JSONObject()
                Row(
                    Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(Tl.raised).padding(horizontal = 12.dp, vertical = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Box(Modifier.size(10.dp).clip(CircleShape).background(Tl.maple))
                    Spacer(Modifier.width(8.dp))
                    Text(
                        if (st.optBoolean("full")) "3:00, the most a note holds" else "Recording ${mmss(st.optLong("ms"))}",
                        fontSize = 14.sp, modifier = Modifier.weight(1f),
                    )
                    TextButton({ scope.launch { app.call { it.noteCancel() }; noteStatus = null } }) { Text("Cancel", color = Tl.muted) }
                    TextButton({
                        scope.launch {
                            noteStatus = null
                            app.call { it.noteStopPrivate() }?.let {
                                val n = JSONObject(it)
                                attacher.items.add(n)
                                if (n.optBoolean("silent")) app.toasts.tryEmit("The microphone only picked up silence. Check it isn't muted.")
                            }
                        }
                    }) { Text("■ Stop", color = Tl.green) }
                }
            }
        }
        Row(Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            AttachButton(attacher)
            IconButton({
                if (noteStatus?.optBoolean("recording") != true) {
                    if (app.audio.hasMic()) startNote() else micPermission.launch(Manifest.permission.RECORD_AUDIO)
                }
            }) { Icon(Icons.Filled.Mic, "Record a voice note", tint = Tl.green) }
            OutlinedTextField(
                draft, setDraft, Modifier.weight(1f),
                placeholder = { Text("Message", maxLines = 1) }, maxLines = 5, colors = tlFieldColors(),
                shape = RoundedCornerShape(24.dp),
            )
            IconButton({
                val text = draft.trim()
                val media = attacher.items.map { it.getString("hash") }
                when {
                    noteStatus?.optBoolean("recording") == true -> app.toasts.tryEmit("Stop the voice note first.")
                    attacher.videoPct != null -> app.toasts.tryEmit("The video is still being prepared.")
                    text.isNotEmpty() || media.isNotEmpty() -> scope.launch {
                        val ok = app.call { if (t.type == "dm") it.sendDm(t.id, text, media) else it.sendGroup(t.id, text, media) }
                        if (ok != null) {
                            setDraft("")
                            attacher.items.clear()
                        }
                        app.bump()
                    }
                }
            }) { Icon(Icons.AutoMirrored.Filled.Send, "Send", tint = Tl.green) }
        }
    }
}

@Composable
@OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
private fun Bubble(m: JSONObject, group: Boolean, firstOfRun: Boolean = true, onReact: (Int) -> Unit) {
    val mine = m.optBoolean("mine")
    if (group && !mine) {
        // Someone else in a group: their picture beside the message.
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.Top) {
            if (firstOfRun) Avatar(m.optString("from"), m.optString("from"), 30) else Spacer(Modifier.width(30.dp))
            Spacer(Modifier.width(8.dp))
            Box(Modifier.weight(1f)) { BubbleBody(m, group, firstOfRun, onReact) }
        }
        return
    }
    BubbleBody(m, group, firstOfRun, onReact)
}

@Composable
@OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
private fun BubbleBody(m: JSONObject, group: Boolean, firstOfRun: Boolean, onReact: (Int) -> Unit) {
    val mine = m.optBoolean("mine")
    // Long-press a message to react; reactions already on it always show.
    var picking by remember { mutableStateOf(false) }
    // Tap a message for its full times; the short time is always there.
    var details by remember { mutableStateOf(false) }
    Column(Modifier.fillMaxWidth(), horizontalAlignment = if (mine) Alignment.End else Alignment.Start) {
        Column(
            Modifier.widthIn(max = 300.dp).clip(
                RoundedCornerShape(topStart = 18.dp, topEnd = 18.dp, bottomStart = if (mine) 18.dp else 6.dp, bottomEnd = if (mine) 6.dp else 18.dp),
            )
                .combinedClickable(
                    onClick = { if (picking) picking = false else details = !details },
                    onClickLabel = "Show times",
                    onLongClick = { picking = !picking }, onLongClickLabel = "React",
                )
                .background(if (mine) Tl.greenDark else Tl.raised).padding(horizontal = 12.dp, vertical = 8.dp),
        ) {
            if (group && !mine && firstOfRun) {
                Text(m.optString("from") + if (m.optBoolean("machine")) "  AI" else "", color = Tl.green, fontSize = 12.sp, fontWeight = FontWeight.SemiBold)
            }
            val media = m.optJSONArray("media") ?: JSONArray()
            for (x in media.objects()) {
                val here = x.optBoolean("here")
                when (x.optString("kind")) {
                    "image" -> MediaImage(x.getString("hash"), here)
                    "audio" -> ClipPlayer(x.getString("hash"), here, if (x.isNull("duration_ms")) null else x.optLong("duration_ms"))
                    "video" -> if (here) VideoCard(x.getString("hash"), true, x.optLong("duration_ms"), x.optLong("size"))
                        else Muted("🎬 Video on its way, sealed, piece by piece…", 13)
                    else -> FileChip(x.getString("hash"), x.optString("name", "file"), x.optLong("size"), here)
                }
                Spacer(Modifier.height(4.dp))
            }
            val wallet = m.optJSONObject("wallet")
            if (wallet != null) {
                val coin = wallet.optString("coin")
                if (mine) WalletBlock(wallet, "You sent your $coin wallet", "So they can pay you. It goes only to this conversation.", "Address copied.")
                else WalletBlock(
                    wallet, "${m.optString("from").substringBefore(" ~")}'s $coin wallet, to pay them",
                    "Sent privately in this conversation. Pay only for work or things you've agreed, and check the address with them before you pay: payments can't be undone. Treeline never handles money.",
                    "Address copied. Check it with them before you pay.",
                )
            } else if (m.optString("text").isNotEmpty()) Text(m.optString("text"), fontSize = 16.sp)
        }
        val times = if (details) buildString {
            append("Sent ${clock(m.optLong("sent_at"))}")
            if (!mine && !m.isNull("received_at")) append(" · Received ${clock(m.optLong("received_at"))}")
            if (mine) append(if (!m.isNull("delivered_at")) " · Delivered ${clock(m.optLong("delivered_at"))} ✓✓" else if (group) "" else " · ✓")
        } else buildString {
            append(clock(m.optLong("sent_at")))
            if (mine && !group) append(if (!m.isNull("delivered_at")) "  ✓✓" else "  ✓")
        }
        Box(Modifier.padding(horizontal = 6.dp, vertical = 2.dp)) { Muted(times, 11) }
        val counts = m.optJSONObject("counts")
        val any = counts != null && (counts.optInt("up") + counts.optInt("down") + counts.optInt("finger")) > 0
        if (picking || any) {
            ReactBar(counts, m.optInt("my_reaction"), compact = true, onlyUsed = !picking) { e ->
                picking = false
                onReact(e)
            }
        }
    }
}
