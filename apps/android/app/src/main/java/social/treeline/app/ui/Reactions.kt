package social.treeline.app.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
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
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject

/** 👍 👎 🖕, in order (1, 2, 3). */
private val REACTS = listOf(Triple(1, "👍", "Thumbs up"), Triple(2, "👎", "Thumbs down"), Triple(3, "🖕", "Middle finger"))

/**
 * Reaction buttons with their counts. Tapping your own again takes it back.
 * With `onlyUsed`, buttons nobody has pressed are left out (chat bubbles).
 */
@Composable
fun ReactBar(counts: JSONObject?, mine: Int, compact: Boolean = false, onlyUsed: Boolean = false, onPick: (Int) -> Unit) {
    val n = listOf(0, counts?.optInt("up") ?: 0, counts?.optInt("down") ?: 0, counts?.optInt("finger") ?: 0)
    Row(horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically) {
        for ((i, e, label) in REACTS) {
            if (onlyUsed && n[i] == 0 && mine != i) continue
            val on = mine == i
            val shape = RoundedCornerShape(50)
            Row(
                Modifier.clip(shape)
                    .border(1.dp, if (on) Tl.heading else Tl.line3, shape)
                    .background(if (on) Tl.heading.copy(alpha = 0.14f) else Color.Transparent)
                    .clickable { onPick(i) }
                    .semantics { contentDescription = "$label: ${n[i]}" + if (on) " (yours)" else "" }
                    .padding(horizontal = if (compact) 8.dp else 10.dp, vertical = if (compact) 3.dp else 5.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(e, fontSize = if (compact) 13.sp else 15.sp)
                if (n[i] > 0) {
                    Spacer(Modifier.width(4.dp))
                    Text("${n[i]}", fontSize = if (compact) 12.sp else 13.sp, color = if (on) Tl.heading else Tl.soft)
                }
            }
        }
    }
}

/** The comments under a post, with a box to write one. */
@Composable
fun PostComments(target: String) {
    val changes by app.changes.collectAsState()
    val scope = rememberCoroutineScope()
    var list by remember(target) { mutableStateOf(listOf<JSONObject>()) }
    var text by remember(target) { mutableStateOf("") }
    LaunchedEffect(changes, target) {
        app.call { JSONArray(it.postComments(target)).objects() }?.let { list = it }
    }
    Column(
        Modifier.fillMaxWidth().padding(start = 52.dp, top = 4.dp).clip(RoundedCornerShape(14.dp))
            .border(1.dp, Tl.line3, RoundedCornerShape(14.dp)).padding(10.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        if (list.isEmpty()) Muted("No comments yet. Be the first.", 13)
        for (c in list) {
            Row(verticalAlignment = Alignment.Top) {
                Avatar(c.optString("author_name"), c.optString("author"), 30)
                Spacer(Modifier.width(8.dp))
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text(
                            c.optString("author_name"), fontWeight = FontWeight.SemiBold, fontSize = 13.sp, color = Tl.heading,
                            modifier = Modifier.clickable { ProfileSheet.id = c.optString("author") },
                        )
                        Spacer(Modifier.width(5.dp))
                        BadgeRow(c.badges(), 13)
                        if (c.optBoolean("trusted") && !c.optBoolean("mine")) {
                            Spacer(Modifier.width(3.dp))
                            MapleBadge()
                        }
                        Spacer(Modifier.width(6.dp))
                        Muted(clock(c.optLong("sent_at")), 11)
                    }
                    Text(c.optString("text"), fontSize = 15.sp, color = Tl.text)
                    ReactBar(c.optJSONObject("reactions"), c.optInt("my_reaction"), compact = true) { e ->
                        scope.launch {
                            app.call { it.reactPost(c.getString("id"), e.toUByte()) }
                            app.bump()
                        }
                    }
                }
            }
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            OutlinedTextField(
                text, { text = it.take(600) }, Modifier.weight(1f),
                placeholder = { Text("Write a comment…") }, maxLines = 4, colors = tlFieldColors(),
            )
            Spacer(Modifier.width(8.dp))
            TlButton(
                {
                    val t = text.trim()
                    if (t.isNotEmpty()) scope.launch {
                        if (app.call { it.commentPost(target, t) } != null) {
                            text = ""
                            app.bump()
                        }
                    }
                },
            ) { Text("Comment") }
        }
    }
}
