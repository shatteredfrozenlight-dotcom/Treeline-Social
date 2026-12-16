package social.treeline.app.ui

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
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
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import social.treeline.app.MainActivity
import social.treeline.app.R
import social.treeline.app.TreelineApp

private val app get() = TreelineApp.instance

/** Community alerts (build 45): what the banner, the drawer and the screen share. */
object AlertState {
    var list by mutableStateOf(listOf<JSONObject>())
        private set

    /** Set when a notification was tapped: MainActivity opens Alerts. */
    var openRequested by mutableStateOf(false)

    /** Banners you closed, per version of an alert (an update shows again). */
    val dismissed = mutableStateListOf<String>()

    fun version(a: JSONObject) = a.optString("id") + ":" + a.optLong("at")

    val loudCount: Int get() = list.count { it.optBoolean("loud") }

    suspend fun refresh() {
        app.call { it.alerts(true) }?.let { list = JSONArray(it).objects() }
    }

    val icons = listOf("🔥", "🌊", "⚡", "🚧", "🏠", "🧍", "⚠️")
    fun icon(a: JSONObject) = icons.getOrElse(a.optInt("kind")) { "⚠️" }

    fun ago(s: Long): String {
        val m = ((System.currentTimeMillis() / 1000 - s) / 60).coerceAtLeast(0)
        return when {
            m < 1 -> "just now"
            m < 60 -> "$m min ago"
            m < 24 * 60 -> "${m / 60} h ago"
            else -> clock(s)
        }
    }

    fun meta(a: JSONObject): String {
        val bits = mutableListOf(if (a.optBoolean("mine")) "From you" else "From ${a.optString("author")}", ago(a.optLong("at")))
        val c = a.optInt("confirms")
        val ca = a.optInt("confirms_all")
        val fa = a.optInt("falses_all")
        when {
            c > 0 -> bits += "confirmed by $c ${if (c == 1) "person" else "people"} you trust"
            ca > 0 -> bits += "$ca ${if (ca == 1) "person sees" else "people see"} it too"
        }
        if (fa > 0) bits += "$fa ${if (fa == 1) "says" else "say"} false alarm"
        bits += "until ${clock(a.optLong("expires_at"))}"
        return bits.joinToString(" · ")
    }
}

/** The red of an alert, the same in every theme. */
private val AlertRed = Color(0xFFC8372D)
private val AlertBrush = Brush.horizontalGradient(listOf(Color(0xFFA51E28), Color(0xFFD0432F)))

/**
 * A trusted alert across the top of every screen, until you dismiss it:
 * from someone you met (or who is vouched for by them), or confirmed by
 * people you trust.
 */
@Composable
fun AlertBanner(view: () -> Unit) {
    val live = AlertState.list.filter { it.optBoolean("loud") && AlertState.version(it) !in AlertState.dismissed }
    val a = live.firstOrNull() ?: return
    val more = live.size - 1
    Column(
        Modifier.fillMaxWidth().background(AlertBrush).clickable(onClickLabel = "See alerts", onClick = view)
            .padding(horizontal = 16.dp, vertical = 10.dp)
            .semantics { liveRegion = LiveRegionMode.Assertive },
        verticalArrangement = Arrangement.spacedBy(3.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(AlertState.icon(a), fontSize = 20.sp)
            Spacer(Modifier.width(8.dp))
            Text(
                (a.optString("kind_name") + " · " + a.optString("area")).uppercase(),
                color = Color.White, fontWeight = FontWeight.ExtraBold, fontSize = 13.sp, letterSpacing = 0.4.sp,
                maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
            )
            TextButton({ AlertState.dismissed.add(AlertState.version(a)) }) { Text("Dismiss", color = Color.White) }
        }
        Text(a.optString("text"), color = Color.White, fontSize = 15.sp, maxLines = 3, overflow = TextOverflow.Ellipsis)
        Text(
            AlertState.meta(a) + if (more > 0) " · $more more" else "",
            color = Color.White.copy(alpha = 0.88f), fontSize = 12.sp, maxLines = 2,
        )
    }
}

/** The Alerts screen: every live alert, and sending one. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun AlertsScreen() {
    val changes by app.changes.collectAsState()
    val scope = rememberCoroutineScope()
    var form by remember { mutableStateOf<AlertForm?>(null) }
    LaunchedEffect(changes) { AlertState.refresh() }
    LazyColumn(Modifier.fillMaxSize(), contentPadding = androidx.compose.foundation.layout.PaddingValues(bottom = 24.dp)) {
        item {
            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("Alerts", style = MaterialTheme.typography.headlineSmall, modifier = Modifier.weight(1f))
                    TlButton({ form = AlertForm() }) { Text("Send an alert") }
                }
                Muted(
                    "For emergencies only. Alerts from people you've met, or who are vouched for by them, show as a banner and travel far. Others wait here quietly until people you trust confirm them.",
                    13,
                )
                Text(
                    "Not an official warning service. These come from people nearby. In an emergency, follow emergency services and official alerts, and call your local emergency number.",
                    fontSize = 12.sp, color = Tl.soft,
                    modifier = Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).background(Tl.raised).padding(10.dp),
                )
            }
        }
        if (AlertState.list.isEmpty()) item {
            Box(Modifier.padding(horizontal = 16.dp, vertical = 24.dp)) {
                Muted("No alerts nearby. When someone sends one, it shows here and, if it's from someone you trust, across the top of every screen.")
            }
        }
        items(AlertState.list, key = { it.optString("id") }) { a ->
            val loud = a.optBoolean("loud")
            val clear = a.optBoolean("all_clear")
            val muted = a.optBoolean("muted")
            Column(
                Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp)
                    .clip(RoundedCornerShape(16.dp)).background(Tl.surface)
                    .border(if (loud) 1.5.dp else 1.dp, if (loud) AlertRed else Tl.line3, RoundedCornerShape(16.dp))
                    .padding(14.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(AlertState.icon(a) + " " + a.optString("kind_name").uppercase(), fontWeight = FontWeight.ExtraBold, fontSize = 13.sp, color = if (loud) AlertRed else Tl.text)
                    Text(a.optString("area"), fontWeight = FontWeight.SemiBold, fontSize = 13.sp)
                    val (tag, bg, fg) = when {
                        clear -> Triple("ALL CLEAR", Tl.greenTint, Tl.green)
                        loud -> Triple(if (a.optBoolean("mine")) "SENT BY YOU" else if (a.optBoolean("trusted_author")) "FROM SOMEONE YOU TRUST" else "CONFIRMED", AlertRed.copy(alpha = 0.16f), AlertRed)
                        a.optInt("falses") >= 2 -> Triple("FLAGGED AS FALSE", Tl.warnBg, Tl.warnText)
                        else -> Triple("UNVERIFIED", Tl.raised, Tl.muted)
                    }
                    Text(tag, fontSize = 11.sp, fontWeight = FontWeight.Bold, color = fg, modifier = Modifier.clip(RoundedCornerShape(10.dp)).background(bg).padding(horizontal = 8.dp, vertical = 2.dp))
                }
                Text(a.optString("text"), fontSize = 15.sp, color = if (muted) Tl.muted else Tl.text)
                Muted(AlertState.meta(a) + if (muted) " · muted" else "", 12)
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    val id = a.optString("id")
                    when {
                        a.optBoolean("mine") -> if (!clear) {
                            OutlinedButton({ form = AlertForm(update = a) }) { Text("Update", color = Tl.soft) }
                            TlButton({ form = AlertForm(update = a, allClear = true) }) { Text("All clear") }
                        }
                        muted -> OutlinedButton({
                            scope.launch { app.call { it.muteAlertsFrom(a.optString("author_id"), false) }; AlertState.refresh() }
                        }) { Text("Unmute ${a.optString("author")}", color = Tl.soft, maxLines = 1, overflow = TextOverflow.Ellipsis) }
                        else -> {
                            val mine = a.optInt("my_vote")
                            val vote = { says: String, n: Int ->
                                scope.launch {
                                    app.call { it.voteAlert(id, if (mine == n) "none" else says) }
                                    AlertState.refresh()
                                }
                            }
                            if (mine == 1) TlButton({ vote("confirm", 1) }) { Text("✓ You see this too") }
                            else OutlinedButton({ vote("confirm", 1) }) { Text("I see this too", color = Tl.soft) }
                            OutlinedButton({ vote("false", 2) }) { Text(if (mine == 2) "✓ False alarm" else "False alarm", color = Tl.soft) }
                            var asking by remember { mutableStateOf(false) }
                            TextButton({ asking = true }) { Text("Mute sender", color = Tl.muted) }
                            if (asking) AlertDialog(
                                onDismissRequest = { asking = false },
                                title = { Text("Mute ${a.optString("author")}?") },
                                text = { Text("You won't see their alerts or banners on this phone. You can unmute them here.") },
                                confirmButton = {
                                    TlButton({
                                        asking = false
                                        scope.launch { app.call { it.muteAlertsFrom(a.optString("author_id"), true) }; AlertState.refresh() }
                                    }) { Text("Mute") }
                                },
                                dismissButton = { TextButton({ asking = false }) { Text("Cancel", color = Tl.muted) } },
                            )
                        }
                    }
                }
            }
        }
    }
    form?.let { f -> SendAlertDialog(f) { form = null } }
}

/** A new alert, an update to one of yours, or its all-clear. */
data class AlertForm(val update: JSONObject? = null, val allClear: Boolean = false)

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun SendAlertDialog(f: AlertForm, close: () -> Unit) {
    val scope = rememberCoroutineScope()
    val kinds = remember { listOf("Fire", "Flood", "Power out", "Road closed", "Shelter / help", "Missing person", "Other danger") }
    var kind by remember { mutableStateOf(f.update?.optInt("kind") ?: -1) }
    var area by remember { mutableStateOf(f.update?.optString("area") ?: "") }
    var text by remember { mutableStateOf(if (f.allClear) "All clear: the danger has passed." else f.update?.optString("text") ?: "") }
    var hours by remember { mutableStateOf(6) }
    var sending by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    AlertDialog(
        onDismissRequest = { if (!sending) close() },
        title = { Text(if (f.allClear) "Call the all-clear" else if (f.update != null) "Update your alert" else "Send a community alert") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text(
                    "Alerts are for emergencies only. They go first to everyone nearby. People can flag misuse, and you can be muted.",
                    fontSize = 13.sp, color = Tl.text,
                    modifier = Modifier.clip(RoundedCornerShape(10.dp)).background(AlertRed.copy(alpha = 0.12f)).padding(10.dp),
                )
                if (f.update == null) FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    kinds.forEachIndexed { i, k ->
                        val on = kind == i
                        Text(
                            AlertState.icons[i] + " " + k, fontSize = 13.sp,
                            color = if (on) Color.White else Tl.soft, fontWeight = if (on) FontWeight.SemiBold else FontWeight.Normal,
                            modifier = Modifier.clip(RoundedCornerShape(18.dp)).background(if (on) AlertRed else Color.Transparent)
                                .border(1.dp, if (on) AlertRed else Tl.line3, RoundedCornerShape(18.dp))
                                .clickable(onClickLabel = k) { kind = i }.heightIn(min = 36.dp).padding(horizontal = 12.dp, vertical = 8.dp),
                        )
                    }
                }
                OutlinedTextField(area, { area = it.take(60) }, Modifier.fillMaxWidth(), label = { Text("Where") }, placeholder = { Text("A neighbourhood, road or town") }, singleLine = true, enabled = f.update == null, colors = tlFieldColors())
                OutlinedTextField(
                    text, { text = it.take(280) }, Modifier.fillMaxWidth().heightIn(min = 110.dp),
                    label = { Text("What's happening, and what to do") },
                    placeholder = { Text("Plain words only: no links, email addresses or phone numbers.") },
                    supportingText = { Text("${text.length} / 280") }, colors = tlFieldColors(),
                )
                if (!f.allClear) FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Muted("Lasts", 13)
                    for (h in listOf(3, 6, 12, 24)) TlChip("$h h", hours == h) { hours = h }
                }
                Muted("Sending takes up to half a minute of your phone's work. That cost is what keeps alerts free of spam. You can send two new alerts a day, and update them as often as you need.", 12)
                error?.let { Text(it, color = Tl.mapleText, fontSize = 13.sp) }
            }
        },
        confirmButton = {
            TlButton(
                onClick = {
                    if (kind < 0) { error = "Pick what kind of alert it is."; return@TlButton }
                    sending = true
                    error = null
                    scope.launch {
                        // Up to half a minute of work, off the main thread; the
                        // engine keeps the mesh running meanwhile.
                        val r = withContext(Dispatchers.IO) {
                            runCatching { app.engine.sendAlert(kind.toUByte(), area, text, hours.toUInt(), f.update?.optString("id"), f.allClear) }
                        }
                        sending = false
                        r.onSuccess {
                            app.toasts.tryEmit(if (f.allClear) "All-clear sent. It replaces your alert everywhere it reached." else if (f.update != null) "Update sent." else "Alert sent. It goes first to everyone nearby.")
                            app.bump()
                            close()
                        }.onFailure { e -> error = e.message ?: "Couldn't send that." }
                    }
                },
                enabled = !sending,
            ) { Text(if (sending) "Working… up to half a minute" else if (f.allClear) "Send the all-clear" else if (f.update != null) "Send the update" else "Send alert") }
        },
        dismissButton = { TextButton({ if (!sending) close() }) { Text("Cancel", color = Tl.muted) } },
    )
}

/** The "Community alerts" notification: loud, on the lock screen, its own sound. */
object AlertNotifier {
    private const val CHANNEL = "community_alerts"

    fun ensureChannel(ctx: Context) {
        val nm = ctx.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        if (nm.getNotificationChannel(CHANNEL) != null) return
        nm.createNotificationChannel(
            NotificationChannel(CHANNEL, "Community alerts", NotificationManager.IMPORTANCE_HIGH).apply {
                description = "Emergencies nearby from people you trust: fire, flood, power out, road closed, shelter, missing person."
                lockscreenVisibility = Notification.VISIBILITY_PUBLIC
                enableVibration(true)
                vibrationPattern = longArrayOf(0, 400, 200, 400, 200, 400)
            },
        )
    }

    fun show(ctx: Context, a: JSONObject) {
        ensureChannel(ctx)
        val open = PendingIntent.getActivity(
            ctx, 7, Intent(ctx, MainActivity::class.java).putExtra("open", "alerts").addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val title = AlertState.icon(a) + " " + a.optString("kind_name") + " · " + a.optString("area")
        val n = Notification.Builder(ctx, CHANNEL)
            .setSmallIcon(R.drawable.ic_stat_treeline)
            .setContentTitle(title)
            .setContentText(a.optString("text"))
            .setStyle(Notification.BigTextStyle().bigText(a.optString("text") + "\n" + AlertState.meta(a)))
            .setCategory(Notification.CATEGORY_ALARM)
            .setVisibility(Notification.VISIBILITY_PUBLIC)
            .setContentIntent(open)
            .setAutoCancel(true)
            .build()
        runCatching {
            (ctx.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager).notify(a.optString("id").hashCode(), n)
        }
    }
}
