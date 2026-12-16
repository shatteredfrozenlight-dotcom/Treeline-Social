package social.treeline.app.ui

import android.graphics.BitmapFactory
import android.text.format.DateUtils
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.IconButton
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Stop
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import android.net.Uri
import androidx.compose.foundation.clickable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.viewinterop.AndroidView
import androidx.media3.common.MediaItem
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.ui.PlayerView
import org.json.JSONArray
import org.json.JSONObject
import social.treeline.app.TreelineApp
import java.text.DateFormat
import java.util.Date

val app: TreelineApp get() = TreelineApp.instance

fun JSONArray.objects(): List<JSONObject> = (0 until length()).map { getJSONObject(it) }
fun JSONArray.strings(): List<String> = (0 until length()).map { getString(it) }
fun JSONObject.str(k: String): String? = if (isNull(k)) null else optString(k)

/** "3:54 PM" today, "Nov 18, 3:54 PM" before. */
fun clock(secs: Long): String {
    val ms = secs * 1000
    return if (DateUtils.isToday(ms)) DateFormat.getTimeInstance(DateFormat.SHORT).format(Date(ms))
    else DateFormat.getDateTimeInstance(DateFormat.MEDIUM, DateFormat.SHORT).format(Date(ms))
}

fun mmss(ms: Long): String {
    val s = (ms + 500) / 1000
    return "%d:%02d".format(s / 60, s % 60)
}

@Composable
fun Avatar(name: String, seed: String, size: Int = 40) {
    // Their own picture, if it's on this phone (Shield-checked here).
    val photo = Photos.map[seed]
    if (photo != null) {
        PhotoBadge(photo, size, fallback = { AvatarInitials(name, seed, size) })
        return
    }
    AvatarInitials(name, seed, size)
}

/** Everyone's picture (person id → picture hash) on this phone. */
object Photos {
    var map by mutableStateOf<Map<String, String>>(emptyMap())
}

@Composable
private fun AvatarInitials(name: String, seed: String, size: Int) {
    var h = 0L
    for (c in seed.ifEmpty { name }) h = (h * 31 + c.code) and 0xffffffffL
    val palettes = Tl.palette.avatars
    val (bg, fg) = palettes[(h % palettes.size).toInt()]
    val clean = name.substringBefore(" ~").trim()
    val initials = clean.split(" ").filter { it.isNotEmpty() }.take(2).joinToString("") { it.take(1).uppercase() }.ifEmpty { "?" }
    Box(Modifier.size(size.dp).clip(CircleShape).background(bg), contentAlignment = Alignment.Center) {
        Text(initials, color = fg, fontWeight = FontWeight.SemiBold, fontSize = (size / 2.8).sp)
    }
}

@Composable
fun Kicker(text: String, color: Color = Tl.maple) {
    Text(text, color = color, fontSize = 11.sp, fontWeight = FontWeight.Bold, letterSpacing = 1.sp)
}

@Composable
fun Muted(text: String, size: Int = 13, maxLines: Int = Int.MAX_VALUE) {
    Text(text, color = Tl.muted, fontSize = size.sp, maxLines = maxLines, overflow = TextOverflow.Ellipsis)
}

@Composable
fun Panel(modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) {
    Column(
        modifier.fillMaxWidth().clip(RoundedCornerShape(18.dp)).background(Tl.surface)
            .border(1.dp, Tl.line, RoundedCornerShape(18.dp)).padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) { content() }
}

internal val bitmaps = HashMap<String, ImageBitmap>()

/** A photo from a post, loaded from the engine (Shield-checked on this phone). */
@Composable
fun MediaImage(hash: String, ready: Boolean) {
    if (!ready) {
        Muted("Photo on its way: it arrives when a Wi-Fi link to someone who has it comes up.")
        return
    }
    var bmp by remember(hash) { mutableStateOf(bitmaps[hash]) }
    LaunchedEffect(hash) {
        if (bmp == null) {
            val bytes = app.call { it.mediaBytes(hash) }
            if (bytes != null) {
                BitmapFactory.decodeByteArray(bytes, 0, bytes.size)?.asImageBitmap()?.let {
                    if (bitmaps.size > 60) bitmaps.clear()
                    bitmaps[hash] = it
                    bmp = it
                }
            }
        }
    }
    val b = bmp
    if (b == null) {
        Box(Modifier.fillMaxWidth().height(180.dp).clip(RoundedCornerShape(14.dp)).background(Tl.raised))
    } else {
        Image(
            b, contentDescription = "Photo",
            modifier = Modifier.fillMaxWidth().heightIn(max = 420.dp).clip(RoundedCornerShape(14.dp)),
            contentScale = ContentScale.FillWidth,
        )
    }
}

/** A voice clip's play button and progress. */
@Composable
fun ClipPlayer(hash: String, ready: Boolean, durationMs: Long?) {
    if (!ready) {
        Muted("Voice clip on its way: it arrives over Wi-Fi.")
        return
    }
    val playing by app.audio.clip.collectAsState()
    val on = playing?.hash == hash
    Row(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(Tl.ground)
            .border(1.dp, Tl.line, RoundedCornerShape(12.dp)).padding(horizontal = 6.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        IconButton(onClick = { if (on) app.audio.stopClip() else app.audio.playClip(hash) }) {
            Icon(if (on) Icons.Filled.Stop else Icons.Filled.PlayArrow, contentDescription = if (on) "Stop" else "Play voice clip", tint = Tl.green)
        }
        val p = playing
        LinearProgressIndicator(
            progress = { if (on && p != null && p.durMs > 0) p.posMs.toFloat() / p.durMs else 0f },
            modifier = Modifier.weight(1f).height(5.dp).clip(RoundedCornerShape(3.dp)),
            color = Tl.green, trackColor = Tl.line3,
        )
        Spacer(Modifier.width(10.dp))
        Text(
            if (on && p != null) "${mmss(p.posMs)} / ${mmss(p.durMs)}" else durationMs?.let { mmss(it) } ?: "Voice",
            color = Tl.muted, fontSize = 12.sp,
        )
        Spacer(Modifier.width(6.dp))
    }
}

@Composable
fun MediaList(media: JSONArray, ready: JSONArray) {
    for ((i, m) in media.objects().withIndex()) {
        val r = ready.optBoolean(i)
        when (m.optString("kind")) {
            "image" -> MediaImage(m.getString("hash"), r)
            "audio" -> ClipPlayer(m.getString("hash"), r, if (m.isNull("duration_ms")) null else m.optLong("duration_ms"))
            "video" -> VideoCard(m.getString("hash"), r, m.optLong("duration_ms"), m.optLong("size"))
            else -> FileChip(m.getString("hash"), m.optString("name", "file"), m.optLong("size"), r)
        }
    }
}

fun sizeText(b: Long): String = if (b >= 1_048_576) "%.1f MB".format(b / 1_048_576.0) else "${b / 1024} KB"

/** A video from a post: tap to play. It's written to the app's private cache
 *  (already checked by Shield on this phone) and played from there. */
@Composable
fun VideoCard(hash: String, ready: Boolean, durationMs: Long, size: Long) {
    if (!ready) {
        Muted("Video (${mmss(durationMs)}, ${sizeText(size)}) on its way: it arrives when a Wi-Fi link to someone who has it comes up.")
        return
    }
    val ctx = LocalContext.current
    var file by remember(hash) { mutableStateOf<java.io.File?>(null) }
    var loading by remember(hash) { mutableStateOf(false) }
    val f = file
    if (f == null) {
        Column(
            Modifier.fillMaxWidth().height(200.dp).clip(RoundedCornerShape(14.dp)).background(Tl.panel)
                .border(1.dp, Tl.line, RoundedCornerShape(14.dp))
                .clickable(enabled = !loading) { loading = true },
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.Center,
        ) {
            Box(Modifier.size(60.dp).clip(CircleShape).background(Tl.green), contentAlignment = Alignment.Center) {
                Icon(Icons.Filled.PlayArrow, "Play video", tint = Tl.greenInk, modifier = Modifier.size(34.dp))
            }
            Spacer(Modifier.height(8.dp))
            Muted(if (loading) "Loading…" else "Video · ${mmss(durationMs)} · ${sizeText(size)}")
        }
        if (loading) {
            LaunchedEffect(hash) {
                val dir = java.io.File(ctx.cacheDir, "videos").apply { mkdirs() }
                val out = java.io.File(dir, "$hash.mp4")
                val ok = out.exists() || app.call { it.saveMedia(hash, out.absolutePath) } != null
                loading = false
                if (ok) file = out
            }
        }
    } else {
        val player = remember(hash) {
            ExoPlayer.Builder(ctx).build().apply {
                setMediaItem(MediaItem.fromUri(Uri.fromFile(f)))
                prepare()
                playWhenReady = true
            }
        }
        DisposableEffect(hash) { onDispose { player.release() } }
        AndroidView(
            factory = { c -> PlayerView(c).apply { this.player = player } },
            modifier = Modifier.fillMaxWidth().height(240.dp).clip(RoundedCornerShape(14.dp)),
        )
    }
}

/** Shown at the top of Home while the phone is off the mesh. */
@Composable
fun OfflineBanner() {
    val online by app.online.collectAsState()
    if (online) return
    Panel {
        Text("You're off the mesh", fontWeight = FontWeight.SemiBold, color = Tl.heading)
        Muted("Nothing is sent or received. Posts you write wait here, and what you carry is saved.", 12)
        TlButton(
            { app.goOnline() },
        ) { Text("Reconnect") }
    }
}

/**
 * Some phones stop background apps to save battery even with the
 * notification showing. Offers the system's own "don't optimise" prompt;
 * hidden once Treeline is already exempt.
 */
@Composable
fun BatteryNote() {
    val ctx = androidx.compose.ui.platform.LocalContext.current
    val pm = ctx.getSystemService(android.content.Context.POWER_SERVICE) as android.os.PowerManager
    var exempt by remember { mutableStateOf(pm.isIgnoringBatteryOptimizations(ctx.packageName)) }
    val changes by app.changes.collectAsState()
    LaunchedEffect(changes) { exempt = pm.isIgnoringBatteryOptimizations(ctx.packageName) }
    if (exempt) return
    Muted("Your phone may pause Treeline in your pocket to save battery.", 12)
    androidx.compose.material3.OutlinedButton({
        runCatching {
            ctx.startActivity(
                android.content.Intent(android.provider.Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS)
                    .setData(android.net.Uri.parse("package:" + ctx.packageName)),
            )
        }
    }) { Text("Keep running in my pocket", color = Tl.soft) }
}

/**
 * The fill of a main button, as on the desktop app: a maple-to-amber
 * gradient in Autumn, an aurora gradient in Northern Lights, maple red in
 * Winter.
 */
fun actionBrush(): androidx.compose.ui.graphics.Brush = when (Tl.palette.id) {
    "autumn" -> androidx.compose.ui.graphics.Brush.horizontalGradient(listOf(Color(0xFFCC3B2B), Color(0xFFE2782F)))
    "northern" -> androidx.compose.ui.graphics.Brush.horizontalGradient(listOf(Color(0xFF52E3A4), Color(0xFF59D6C9)))
    else -> androidx.compose.ui.graphics.SolidColor(Tl.action)
}

/** The main button (Post, Send, Sell, Unlock…), drawn in the theme's colours. */
@Composable
fun TlButton(
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    contentPadding: androidx.compose.foundation.layout.PaddingValues = ButtonDefaults.ContentPadding,
    content: @Composable androidx.compose.foundation.layout.RowScope.() -> Unit,
) {
    val shape = androidx.compose.foundation.shape.RoundedCornerShape(50)
    Button(
        onClick = onClick,
        modifier = modifier
            .alpha(if (enabled) 1f else 0.45f)
            .clip(shape)
            .background(actionBrush(), shape),
        enabled = enabled,
        shape = shape,
        contentPadding = contentPadding,
        colors = ButtonDefaults.buttonColors(
            containerColor = Color.Transparent, contentColor = Tl.onAction,
            disabledContainerColor = Color.Transparent, disabledContentColor = Tl.onAction,
        ),
        content = content,
    )
}
