package social.treeline.app.ui

import android.Manifest
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.provider.OpenableColumns
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.AttachFile
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Description
import androidx.compose.material.icons.filled.PhotoCamera
import androidx.compose.material.icons.filled.PhotoLibrary
import androidx.compose.material.icons.filled.Videocam
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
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
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.ContextCompat
import androidx.core.content.FileProvider
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.File

/**
 * What's attached to a post or a message, and the video being prepared.
 * `private` = for a DM or group chat: Shield checks it the same way, but it
 * never goes into the public media store; it travels sealed in the chat.
 */
class Attacher(val private: Boolean) {
    val items = mutableStateListOf<JSONObject>()
    var videoPct by mutableStateOf<Int?>(null)
}

@Composable
fun rememberAttacher(private: Boolean, key: Any? = null): Attacher = remember(key) { Attacher(private) }

internal fun displayName(ctx: Context, uri: Uri, fallback: String): String =
    try {
        ctx.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
            if (c.moveToFirst()) c.getString(0) else null
        }
    } catch (e: Exception) {
        null
    } ?: fallback

/** A temporary file for the camera to write into (cleared each time). */
/** Same limit as the core (session::MAX_ATTACH_BYTES). */
internal const val MAX_ATTACH_BYTES = 25 * 1024 * 1024

/** Up to `limit` + 1 bytes: one more than allowed means "too big". */
internal fun readAtMost(input: java.io.InputStream, limit: Int): ByteArray {
    val out = java.io.ByteArrayOutputStream()
    val buf = ByteArray(64 * 1024)
    while (out.size() <= limit) {
        val n = input.read(buf)
        if (n < 0) break
        out.write(buf, 0, n)
    }
    return out.toByteArray()
}

private fun cameraFile(ctx: Context, ext: String): Uri {
    val dir = File(ctx.cacheDir, "camera").apply { mkdirs() }
    dir.listFiles()?.forEach { it.delete() }
    val f = File(dir, "capture-${System.currentTimeMillis()}.$ext")
    return FileProvider.getUriForFile(ctx, ctx.packageName + ".files", f)
}

/**
 * The 📎 button: a photo or video from the gallery, take a photo, record a
 * video, or any file (PDF, text…). Everything goes through Shield on this
 * phone first.
 */
@Composable
fun AttachButton(a: Attacher) {
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    var menu by remember { mutableStateOf(false) }
    var cameraUri by remember { mutableStateOf<Uri?>(null) }
    var afterPermission by remember { mutableStateOf<(() -> Unit)?>(null) }

    fun attachBytes(uri: Uri, fallbackName: String) {
        scope.launch {
            val name = displayName(ctx, uri, fallbackName)
            // Read off the main thread, and never more than Treeline carries:
            // a huge file is turned away instead of filling the phone's memory.
            val bytes = withContext(Dispatchers.IO) {
                try { ctx.contentResolver.openInputStream(uri)?.use { readAtMost(it, MAX_ATTACH_BYTES) } } catch (e: Exception) { null }
            }
            if (bytes == null) {
                app.toasts.tryEmit("Couldn't read that file.")
                return@launch
            }
            if (bytes.size > MAX_ATTACH_BYTES) {
                app.toasts.tryEmit("That file is over 25 MB. Treeline carries files up to 25 MB.")
                return@launch
            }
            app.toasts.tryEmit("Shield is checking it…")
            app.call { if (a.private) it.attachPrivate(name, bytes) else it.attach(name, bytes) }?.let {
                val m = JSONObject(it)
                a.items.add(m)
                app.toasts.tryEmit(
                    if (m.optString("kind") == "image") "Checked by Shield: clean, location and camera data removed."
                    else "Checked by Shield: clean.",
                )
            }
        }
    }

    fun prepareVideo(uri: Uri) {
        scope.launch {
            val fd = try { ctx.contentResolver.openFileDescriptor(uri, "r")?.detachFd() } catch (e: Exception) { null }
            if (fd == null) {
                app.toasts.tryEmit("Couldn't read that video.")
            } else if (app.call { if (a.private) it.prepareVideoFdPrivate(fd) else it.prepareVideoFd(fd) } != null) {
                a.videoPct = 0
                app.toasts.tryEmit("Shrinking and rebuilding the video on this phone. Nothing is sent until you do.")
            }
        }
    }

    fun take(uri: Uri) {
        val type = try { ctx.contentResolver.getType(uri) } catch (e: Exception) { null } ?: ""
        if (type.startsWith("video/")) prepareVideo(uri) else attachBytes(uri, "file")
    }

    val gallery = rememberLauncherForActivityResult(ActivityResultContracts.PickVisualMedia()) { uri: Uri? -> uri?.let(::take) }
    val files = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri: Uri? -> uri?.let(::take) }
    val photo = rememberLauncherForActivityResult(ActivityResultContracts.TakePicture()) { ok ->
        val u = cameraUri
        if (ok && u != null) attachBytes(u, "photo.jpg")
    }
    val video = rememberLauncherForActivityResult(ActivityResultContracts.CaptureVideo()) { ok ->
        val u = cameraUri
        if (ok && u != null) prepareVideo(u)
    }
    val camPermission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { ok ->
        if (ok) afterPermission?.invoke() else app.toasts.tryEmit("Taking a photo or video needs the camera.")
        afterPermission = null
    }
    fun withCamera(go: () -> Unit) {
        if (ContextCompat.checkSelfPermission(ctx, Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) go()
        else {
            afterPermission = go
            camPermission.launch(Manifest.permission.CAMERA)
        }
    }
    fun launchSafely(go: () -> Unit) {
        try { go() } catch (e: ActivityNotFoundException) { app.toasts.tryEmit("No app on this phone can do that.") }
    }

    Box {
        IconButton({ menu = true }) {
            Icon(Icons.Filled.AttachFile, if (a.private) "Attach (sealed in the chat)" else "Attach", tint = Tl.green)
        }
        DropdownMenu(menu, { menu = false }) {
            DropdownMenuItem(
                text = { Text("Photo or video") },
                leadingIcon = { Icon(Icons.Filled.PhotoLibrary, null, tint = Tl.green) },
                onClick = {
                    menu = false
                    launchSafely { gallery.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageAndVideo)) }
                },
            )
            DropdownMenuItem(
                text = { Text("Take a photo") },
                leadingIcon = { Icon(Icons.Filled.PhotoCamera, null, tint = Tl.green) },
                onClick = {
                    menu = false
                    withCamera {
                        val u = cameraFile(ctx, "jpg")
                        cameraUri = u
                        launchSafely { photo.launch(u) }
                    }
                },
            )
            DropdownMenuItem(
                text = { Text("Record a video") },
                leadingIcon = { Icon(Icons.Filled.Videocam, null, tint = Tl.green) },
                onClick = {
                    menu = false
                    withCamera {
                        val u = cameraFile(ctx, "mp4")
                        cameraUri = u
                        launchSafely { video.launch(u) }
                    }
                },
            )
            DropdownMenuItem(
                text = { Text("File (PDF, text…)") },
                leadingIcon = { Icon(Icons.Filled.Description, null, tint = Tl.green) },
                onClick = {
                    menu = false
                    launchSafely { files.launch(arrayOf("*/*")) }
                },
            )
        }
    }
}

/** What's attached, with a ✕ each, and the video being prepared. */
@Composable
fun AttachChips(a: Attacher) {
    val scope = rememberCoroutineScope()
    // A video being shrunk and rebuilt on this phone.
    LaunchedEffect(a.videoPct != null) {
        while (a.videoPct != null) {
            delay(300)
            val st = app.call { JSONObject(it.videoStatus()) } ?: continue
            when (st.optString("state")) {
                "running" -> a.videoPct = (st.optDouble("progress") * 100).toInt()
                "ready" -> {
                    a.videoPct = null
                    a.items.add(st.getJSONObject("media"))
                    app.toasts.tryEmit("Video ready (${st.optString("size")}). Checked by Shield.")
                }
                "failed" -> {
                    a.videoPct = null
                    val m = st.optString("message")
                    if (m != "Cancelled.") app.toasts.tryEmit("Video not attached. $m")
                }
                else -> a.videoPct = null
            }
        }
    }
    for (m in a.items.toList()) {
        Row(
            Modifier.clip(RoundedCornerShape(10.dp)).background(Tl.greenTint).padding(horizontal = 10.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text("✓ Shield  ", color = Tl.green, fontSize = 12.sp)
            Text(
                when (m.optString("kind")) {
                    "video" -> "🎬 Video · ${mmss(m.optLong("duration_ms"))} · ${sizeText(m.optLong("size"))}"
                    "audio" -> "🎙 Voice note · ${mmss(m.optLong("duration_ms"))}"
                    else -> "${m.optString("name", "file")} · ${sizeText(m.optLong("size"))}"
                },
                fontSize = 13.sp, modifier = Modifier.weight(1f),
            )
            IconButton({ a.items.remove(m) }, Modifier.size(28.dp)) {
                Icon(Icons.Filled.Close, "Remove", tint = Tl.muted, modifier = Modifier.size(16.dp))
            }
        }
    }
    a.videoPct?.let { pct ->
        Row(
            Modifier.clip(RoundedCornerShape(10.dp)).background(Tl.raised).padding(horizontal = 10.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text("🎬 Preparing video… $pct%", fontSize = 13.sp)
            Spacer(Modifier.width(10.dp))
            LinearProgressIndicator(
                progress = { pct / 100f },
                modifier = Modifier.weight(1f).height(6.dp).clip(RoundedCornerShape(3.dp)),
                color = Tl.green, trackColor = Tl.line3,
            )
            IconButton({ scope.launch { app.call { it.cancelVideo() }; a.videoPct = null } }, Modifier.size(28.dp)) {
                Icon(Icons.Filled.Close, "Cancel the video", tint = Tl.muted, modifier = Modifier.size(16.dp))
            }
        }
    }
}

/** A PDF or text file: tap to open it in another app (a copy checked by Shield). */
@Composable
fun FileChip(hash: String, name: String, size: Long, ready: Boolean) {
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    Row(
        Modifier.clip(RoundedCornerShape(10.dp)).background(Tl.raised)
            .clickable(enabled = ready) {
                scope.launch {
                    val dir = File(ctx.cacheDir, "shared").apply { mkdirs() }
                    // Only the file being opened now stays in the shareable folder.
                    dir.listFiles()?.forEach { it.delete() }
                    val safe = name.replace(Regex("[^A-Za-z0-9 ._-]"), "_").trimStart('.').ifBlank { "file" }
                    val out = File(dir, safe)
                    if (app.call { it.saveMedia(hash, out.absolutePath) } == null) return@launch
                    val uri = FileProvider.getUriForFile(ctx, ctx.packageName + ".files", out)
                    val type = if (safe.endsWith(".pdf", true)) "application/pdf" else "text/plain"
                    val i = Intent(Intent.ACTION_VIEW).setDataAndType(uri, type).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                    try { ctx.startActivity(Intent.createChooser(i, "Open with")) } catch (e: Exception) { app.toasts.tryEmit("No app on this phone opens that.") }
                }
            }
            .padding(horizontal = 12.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text("📄  ", fontSize = 14.sp)
        Text(if (ready) "$name · ${sizeText(size)}" else "$name on its way…", fontSize = 13.sp)
    }
}
