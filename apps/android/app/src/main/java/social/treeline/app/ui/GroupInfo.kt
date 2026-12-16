package social.treeline.app.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CheckboxDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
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
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject

// Group chats (build 46): the group's info, members and roles, and the
// owner's and admins' controls. Owners can do everything; admins add and
// remove members (not the owner or other admins), rename and change who
// can send; anyone can leave. Every change shows as a line in the chat.

/** Loads a group's info (null until it arrives), again whenever anything changes. */
@Composable
fun rememberGroupInfo(id: String): JSONObject? {
    val changes by app.changes.collectAsState()
    var info by remember(id) { mutableStateOf<JSONObject?>(null) }
    LaunchedEffect(changes, id) {
        app.call { it.groupInfo(id) }?.let { info = JSONObject(it) }
    }
    return info
}

/** "3 members · you own it", for lists and headers. */
fun groupSubtitle(g: JSONObject): String {
    if (!g.optBoolean("in_group", true)) return "You're no longer in this group"
    if (g.optBoolean("closed")) return "Closed"
    val n = g.optJSONArray("members")?.length() ?: g.optInt("members")
    val count = if (n == 1) "1 member" else "$n members"
    return when (g.optString("role")) {
        "owner" -> "$count · you own it"
        "admin" -> "$count · you're an admin"
        else -> count
    }
}

/** A line in the conversation saying what changed ("Sam added Dana"). */
@Composable
fun SystemLine(m: JSONObject) {
    Box(Modifier.fillMaxWidth().padding(vertical = 2.dp), contentAlignment = Alignment.Center) {
        Text(
            "${m.optString("text")}  ·  ${clock(m.optLong("sent_at"))}",
            modifier = Modifier.widthIn(max = 320.dp).clip(RoundedCornerShape(12.dp)).background(Tl.raised)
                .padding(horizontal = 12.dp, vertical = 5.dp),
            color = Tl.soft, fontSize = 12.sp, textAlign = TextAlign.Center,
        )
    }
}

/** Why you can't send here, in place of the message box. */
@Composable
fun GroupLockedBar(info: JSONObject, onDelete: () -> Unit) {
    val why = when {
        !info.optBoolean("in_group") -> "You're no longer in this group. You can still read what's here."
        info.optBoolean("closed") -> "This group was closed. Nobody can send messages any more."
        else -> "Only admins can send messages in this group."
    }
    Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(why, color = Tl.soft, fontSize = 14.sp, modifier = Modifier.weight(1f))
        if (!info.optBoolean("in_group")) TextButton(onDelete) { Text("Delete", color = Tl.mapleText) }
    }
}

private class Ask(val text: String, val yes: String, val run: () -> Unit)

/** Runs a group action; true if it worked (the engine shows why if not). */
suspend fun groupManage(id: String, action: String, args: List<String> = emptyList()): Boolean {
    val ok = app.call { it.groupManage(id, action, args) } != null
    app.bump()
    return ok
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun GroupInfoDialog(id: String, close: () -> Unit, openDm: (String, String) -> Unit, deleted: () -> Unit) {
    val g = rememberGroupInfo(id) ?: return
    val scope = rememberCoroutineScope()
    var ask by remember { mutableStateOf<Ask?>(null) }
    var editing by remember { mutableStateOf(false) }
    var adding by remember { mutableStateOf(false) }
    val name = g.optString("name")
    val members = g.optJSONArray("members")?.objects() ?: emptyList()
    val role = g.optString("role")
    val canManage = g.optBoolean("can_manage")
    fun act(action: String, args: List<String> = emptyList(), after: () -> Unit = {}) {
        scope.launch { if (groupManage(id, action, args)) after() }
    }
    Dialog(onDismissRequest = close, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Surface(
            Modifier.fillMaxWidth(0.94f).heightIn(max = 640.dp),
            shape = RoundedCornerShape(20.dp), color = Tl.solid,
        ) {
            Column(Modifier.verticalScroll(rememberScrollState()).padding(20.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Avatar(name, id, 52)
                    Spacer(Modifier.width(12.dp))
                    Column(Modifier.weight(1f)) {
                        Text(name, color = Tl.heading, fontSize = 22.sp, fontWeight = FontWeight.SemiBold, maxLines = 2, overflow = TextOverflow.Ellipsis)
                        Muted(groupSubtitle(g), 13)
                    }
                }
                val about = g.optString("about")
                if (about.isNotEmpty()) Text(about, fontSize = 15.sp)
                if (canManage) {
                    TextButton({ editing = true }) { Text("Edit name and description", color = Tl.green) }
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Column(Modifier.weight(1f)) {
                            Text("Only admins can send messages", fontWeight = FontWeight.SemiBold)
                            Muted("For announcements: everyone else can read and react, but not post", 12)
                        }
                        Switch(
                            g.optBoolean("only_admins_post"), { on -> act("only_admins", listOf(if (on) "on" else "off")) },
                            colors = SwitchDefaults.colors(checkedTrackColor = Tl.green, checkedThumbColor = Tl.ground),
                        )
                    }
                } else if (g.optBoolean("in_group") && g.optBoolean("only_admins_post")) {
                    Muted("Only admins can send messages in this group.")
                }
                if (g.optBoolean("in_group")) {
                    SectionLabel("MEMBERS (${members.size})")
                    for (p in members) MemberRow(p, g, ask = { ask = it }, act = ::act, openDm = { pid, pname -> close(); openDm(pid, pname) })
                }
                if (canManage) OutlinedButton({ adding = true }) { Text("Add people", color = Tl.soft) }
                HorizontalDivider(color = Tl.line)
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (g.optBoolean("in_group") && !g.optBoolean("closed")) {
                        val ownerNote = if (role == "owner" && members.size > 1) " You own it, so it goes to an admin (or the next person) first." else ""
                        OutlinedButton({ ask = Ask("Leave “$name”? You'll keep what's here but won't get new messages.$ownerNote", "Leave") { act("leave") } }) {
                            Text("Leave group", color = Tl.mapleText)
                        }
                    }
                    if (g.optBoolean("is_owner")) {
                        OutlinedButton({ ask = Ask("Close “$name” for everyone? Nobody will be able to send messages in it again. This can't be undone.", "Close group") { act("close") } }) {
                            Text("Close group", color = Tl.mapleText)
                        }
                    }
                    if (!g.optBoolean("in_group") || g.optBoolean("closed")) {
                        OutlinedButton({
                            ask = Ask("Delete “$name” from this phone? Its messages and files go too.", "Delete") {
                                scope.launch {
                                    if (g.optBoolean("in_group") && !groupManage(id, "leave")) return@launch
                                    if (groupManage(id, "delete")) { close(); deleted() }
                                }
                            }
                        }) { Text("Delete conversation", color = Tl.mapleText) }
                    }
                }
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                    TextButton(close) { Text("Close", color = Tl.soft) }
                }
            }
        }
    }
    if (editing) EditGroupDialog(g, close = { editing = false }) { n, a -> act("edit", listOf(n, a)) { editing = false } }
    if (adding) AddPeopleDialog(members.map { it.optString("id") }.toSet(), close = { adding = false }) { ids -> act("add", ids) { adding = false } }
    ask?.let { a ->
        AlertDialog(
            onDismissRequest = { ask = null },
            containerColor = Tl.solid,
            text = { Text(a.text) },
            confirmButton = { TextButton({ ask = null; a.run() }) { Text(a.yes, color = Tl.mapleText) } },
            dismissButton = { TextButton({ ask = null }) { Text("Cancel", color = Tl.soft) } },
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun MemberRow(
    p: JSONObject,
    g: JSONObject,
    ask: (Ask) -> Unit,
    act: (String, List<String>, () -> Unit) -> Unit,
    openDm: (String, String) -> Unit,
) {
    val pid = p.optString("id")
    val pname = p.optString("name")
    val first = pname.substringBefore(" ~")
    val groupName = g.optString("name")
    val myRole = g.optString("role")
    val theirRole = p.optString("role")
    val me = p.optBoolean("me")
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(Tl.raised).padding(10.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Avatar(pname, pid, 36)
            Spacer(Modifier.width(10.dp))
            Column(Modifier.weight(1f)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(if (me) "You" else pname, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
                    if (p.optBoolean("machine")) { Spacer(Modifier.width(6.dp)); Muted("AI", 11) }
                    when (theirRole) {
                        "owner" -> RoleTag("Owner", Tl.maple, Tl.onAction)
                        "admin" -> RoleTag("Admin", Tl.greenTint, Tl.green)
                    }
                }
                if (!me && !p.optBoolean("trusted")) Muted("Not someone you've paired with", 12)
            }
        }
        if (!me && !g.optBoolean("closed")) {
            FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                if (p.optBoolean("can_message")) SmallAction("Message") { openDm(pid, pname) }
                if (myRole == "owner" && !p.optBoolean("machine")) {
                    if (theirRole == "admin") SmallAction("Remove as admin") { act("admin", listOf(pid, "off")) {} }
                    else SmallAction("Make admin") { act("admin", listOf(pid, "on")) {} }
                    SmallAction("Make owner") {
                        ask(Ask("Make $first the owner of “$groupName”? They'll be able to do everything, including removing you. You'll stay on as an admin.", "Make owner") { act("owner", listOf(pid)) {} })
                    }
                }
                if (myRole == "owner" || (myRole == "admin" && theirRole == "member")) {
                    SmallAction("Remove", danger = true) {
                        ask(Ask("Remove $first from “$groupName”? They won't be able to read anything sent after this.", "Remove") { act("remove", listOf(pid)) {} })
                    }
                }
            }
        }
    }
}

@Composable
private fun RoleTag(text: String, bg: androidx.compose.ui.graphics.Color, fg: androidx.compose.ui.graphics.Color) {
    Spacer(Modifier.width(6.dp))
    Text(
        text, color = fg, fontSize = 11.sp, fontWeight = FontWeight.Bold,
        modifier = Modifier.clip(RoundedCornerShape(10.dp)).background(bg).padding(horizontal = 8.dp, vertical = 2.dp),
    )
}

@Composable
private fun SmallAction(text: String, danger: Boolean = false, onClick: () -> Unit) {
    Text(
        text, color = if (danger) Tl.mapleText else Tl.soft, fontSize = 13.sp,
        modifier = Modifier.clip(RoundedCornerShape(16.dp)).clickable(onClick = onClick)
            .background(Tl.surface).padding(horizontal = 12.dp, vertical = 7.dp),
    )
}

@Composable
private fun EditGroupDialog(g: JSONObject, close: () -> Unit, save: (String, String) -> Unit) {
    var name by remember { mutableStateOf(g.optString("name")) }
    var about by remember { mutableStateOf(g.optString("about")) }
    AlertDialog(
        onDismissRequest = close,
        containerColor = Tl.solid,
        title = { Text("Group name and description") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(name, { name = it.take(80) }, placeholder = { Text("Group name") }, singleLine = true, colors = tlFieldColors())
                OutlinedTextField(about, { about = it.take(300) }, placeholder = { Text("What the group is for (optional)") }, minLines = 2, maxLines = 5, colors = tlFieldColors())
            }
        },
        confirmButton = { TlButton({ if (name.isBlank()) app.toasts.tryEmit("Give the group a name.") else save(name.trim(), about.trim()) }) { Text("Save") } },
        dismissButton = { TextButton(close) { Text("Cancel", color = Tl.muted) } },
    )
}

@Composable
private fun AddPeopleDialog(already: Set<String>, close: () -> Unit, add: (List<String>) -> Unit) {
    var people by remember { mutableStateOf(listOf<JSONObject>()) }
    LaunchedEffect(Unit) {
        app.call { it.people() }?.let { s ->
            people = JSONArray(s).objects().filter { it.optBoolean("trusted") && !it.optBoolean("machine") && it.optString("id") !in already }
        }
    }
    val picked = remember { mutableStateMapOf<String, Boolean>() }
    AlertDialog(
        onDismissRequest = close,
        containerColor = Tl.solid,
        title = { Text("Add people") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                if (people.isEmpty()) Muted("Everyone you've paired with is already in it.")
                for (p in people) {
                    val pid = p.getString("id")
                    Row(Modifier.fillMaxWidth().clickable { picked[pid] = picked[pid] != true }, verticalAlignment = Alignment.CenterVertically) {
                        Checkbox(picked[pid] == true, { picked[pid] = it }, colors = CheckboxDefaults.colors(checkedColor = Tl.green))
                        Text(p.optString("name"))
                    }
                }
            }
        },
        confirmButton = {
            TlButton({
                val ids = picked.filterValues { it }.keys.toList()
                if (ids.isEmpty()) app.toasts.tryEmit("Pick at least one person.") else add(ids)
            }) { Text("Add") }
        },
        dismissButton = { TextButton(close) { Text("Cancel", color = Tl.muted) } },
    )
}
