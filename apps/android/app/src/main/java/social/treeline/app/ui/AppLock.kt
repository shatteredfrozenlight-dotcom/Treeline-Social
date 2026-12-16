package social.treeline.app.ui

import android.content.Context
import android.os.SystemClock
import androidx.biometric.BiometricManager
import androidx.biometric.BiometricManager.Authenticators.BIOMETRIC_STRONG
import androidx.biometric.BiometricManager.Authenticators.BIOMETRIC_WEAK
import androidx.biometric.BiometricManager.Authenticators.DEVICE_CREDENTIAL
import androidx.biometric.BiometricPrompt
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.ContextCompat
import androidx.fragment.app.FragmentActivity
import social.treeline.app.TreelineApp
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.ui.draw.clip

/**
 * The app lock on phones: Treeline's screens hide behind the phone's own
 * screen lock (fingerprint, face, PIN, pattern or password). Only the
 * screens lock: the mesh service keeps running, so messages keep arriving,
 * posts keep travelling and Spaces keep playing.
 */
object AppLock {
    private const val PREFS = "applock"
    /** Strong (Class 3) biometrics or the phone's PIN, pattern or password.
     * Android 9 and 10 can't pair Class 3 with the PIN, so there it's any
     * biometric the phone accepts for its own lock screen, or the PIN. */
    private val ALLOWED = if (android.os.Build.VERSION.SDK_INT >= 30) BIOMETRIC_STRONG or DEVICE_CREDENTIAL else BIOMETRIC_WEAK or DEVICE_CREDENTIAL

    /** Minutes away before it locks again (0: as soon as you leave Treeline). */
    val choices = listOf(0 to "As soon as I leave Treeline", 1 to "After 1 minute away", 5 to "After 5 minutes away", 15 to "After 15 minutes away")

    var locked by mutableStateOf(false)
        private set
    var enabled by mutableStateOf(false)
        private set
    var idleMinutes by mutableStateOf(0)
        private set
    var hideInRecents by mutableStateOf(false)
        private set
    private var leftAt = 0L

    private fun prefs(ctx: Context) = ctx.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    /** Reads the settings; locked from the start if the lock is on. */
    fun load(ctx: Context) {
        val p = prefs(ctx)
        enabled = p.getBoolean("on", false)
        idleMinutes = p.getInt("idle", 0)
        hideInRecents = p.getBoolean("recents", false)
        if (enabled) locked = true
    }

    /** True if the phone has a screen lock Treeline can ask for. */
    fun available(ctx: Context): Boolean =
        BiometricManager.from(ctx).canAuthenticate(ALLOWED) == BiometricManager.BIOMETRIC_SUCCESS

    fun left() {
        leftAt = SystemClock.elapsedRealtime()
    }

    fun cameBack() {
        if (enabled && !locked && SystemClock.elapsedRealtime() - leftAt >= idleMinutes * 60_000L) locked = true
    }

    fun lockNow() {
        if (enabled) locked = true
    }

    /** Asks for the phone's screen lock; `done(true)` when it's you. */
    fun ask(activity: FragmentActivity, title: String, done: (Boolean) -> Unit) {
        val prompt = BiometricPrompt(activity, ContextCompat.getMainExecutor(activity), object : BiometricPrompt.AuthenticationCallback() {
            override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) = done(true)
            override fun onAuthenticationError(errorCode: Int, errString: CharSequence) = done(false)
        })
        val info = BiometricPrompt.PromptInfo.Builder()
            .setTitle(title)
            .setSubtitle("Use your phone's screen lock")
            .setAllowedAuthenticators(ALLOWED)
            .build()
        prompt.authenticate(info)
    }

    fun unlock(activity: FragmentActivity) = ask(activity, "Unlock Treeline") { ok -> if (ok) locked = false }

    fun turnOn(activity: FragmentActivity) {
        if (!available(activity)) {
            TreelineApp.instance.toasts.tryEmit("Set a screen lock (PIN, pattern, password, fingerprint or face) in your phone's settings first.")
            return
        }
        ask(activity, "Turn on the app lock") { ok ->
            if (ok) {
                enabled = true
                prefs(activity).edit().putBoolean("on", true).apply()
                TreelineApp.instance.toasts.tryEmit("App lock is on. Treeline asks for your screen lock when you come back.")
            }
        }
    }

    fun turnOff(activity: FragmentActivity) = ask(activity, "Turn off the app lock") { ok ->
        if (ok) {
            enabled = false
            locked = false
            setRecents(activity, false)
            prefs(activity).edit().putBoolean("on", false).apply()
        }
    }

    fun setIdle(ctx: Context, minutes: Int) {
        idleMinutes = minutes
        prefs(ctx).edit().putInt("idle", minutes).apply()
    }

    fun setRecents(ctx: Context, on: Boolean) {
        hideInRecents = on
        prefs(ctx).edit().putBoolean("recents", on).apply()
    }
}

/** Covers everything while locked, in a window of its own above any dialog
 * that was open. Back sends Treeline to the background (nothing underneath
 * stops). */
@Composable
fun LockCover(activity: FragmentActivity) {
    if (!AppLock.locked) return
    LaunchedEffect(Unit) { AppLock.unlock(activity) }
    androidx.compose.ui.window.Dialog(
        onDismissRequest = { activity.moveTaskToBack(true) },
        properties = androidx.compose.ui.window.DialogProperties(dismissOnClickOutside = false, usePlatformDefaultWidth = false, decorFitsSystemWindows = false),
    ) {
    // Fully opaque (nothing behind it shows through): the theme's own sky,
    // the forest along the bottom, and Treeline's name, as on the desktop.
    Box(Modifier.fillMaxSize().background(Tl.ground)) {
        ThemeBackdrop()
        TreelineStrip(Modifier.align(Alignment.BottomCenter).fillMaxWidth().height(150.dp).padding(bottom = 36.dp))
        Column(
            Modifier.align(Alignment.Center).padding(horizontal = 28.dp).fillMaxWidth()
                .clip(androidx.compose.foundation.shape.RoundedCornerShape(24.dp)).background(Tl.solid.copy(alpha = 0.9f))
                .border(1.dp, Tl.line3, androidx.compose.foundation.shape.RoundedCornerShape(24.dp))
                .padding(horizontal = 24.dp, vertical = 28.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            androidx.compose.foundation.Image(
                androidx.compose.ui.res.painterResource(social.treeline.app.R.drawable.treeline_logo),
                contentDescription = null, modifier = Modifier.size(68.dp),
            )
            Column(horizontalAlignment = Alignment.CenterHorizontally) {
                Wordmark(34.sp)
                Text("SOCIAL", color = Tl.muted, fontSize = 11.sp, fontWeight = FontWeight.Medium, letterSpacing = 4.sp)
            }
            Row(
                Modifier.clip(androidx.compose.foundation.shape.RoundedCornerShape(50)).background(Tl.greenTint)
                    .padding(horizontal = 12.dp, vertical = 5.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(Icons.Filled.Lock, contentDescription = null, tint = Tl.green, modifier = Modifier.size(14.dp))
                Spacer(Modifier.width(6.dp))
                Text("Locked", color = Tl.green, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
            }
            Text("Still running underneath: messages and posts keep arriving.", color = Tl.soft, fontSize = 14.sp, textAlign = TextAlign.Center)
            TlButton(
                onClick = { AppLock.unlock(activity) },
                modifier = Modifier.fillMaxWidth().height(48.dp),
            ) { Text("Unlock", fontWeight = FontWeight.Bold) }
        }
        Box(Modifier.align(Alignment.BottomCenter).navigationBarsPadding().padding(bottom = 10.dp)) { MakerMark() }
    }
    }
}

/** The App lock settings, for the People tab. */
@Composable
fun AppLockPanel() {
    val ctx = LocalContext.current
    val activity = ctx as? FragmentActivity ?: return
    Panel {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text("App lock", fontWeight = FontWeight.SemiBold, color = Tl.heading, modifier = Modifier.weight(1f))
            Switch(
                AppLock.enabled, { on -> if (on) AppLock.turnOn(activity) else AppLock.turnOff(activity) },
                colors = SwitchDefaults.colors(checkedTrackColor = Tl.green, checkedThumbColor = Tl.ground),
            )
        }
        Muted("Uses your phone's own screen lock: fingerprint, face, PIN, pattern or password. Only the screens lock: Treeline keeps running, so messages keep arriving and Spaces keep playing.", 12)
        if (AppLock.enabled) {
            Text("Lock", fontWeight = FontWeight.SemiBold, fontSize = 14.sp)
            for ((m, label) in AppLock.choices) {
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                    androidx.compose.material3.RadioButton(selected = AppLock.idleMinutes == m, onClick = { AppLock.setIdle(ctx, m) })
                    Text(label, fontSize = 14.sp)
                }
            }
            if (android.os.Build.VERSION.SDK_INT >= 33) {
                Muted("Treeline's preview in the app switcher is blanked while the lock is on.", 12)
            } else Row(verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text("Hide in recent apps", fontSize = 14.sp)
                    Muted("Blanks Treeline's preview in the app switcher. On this version of Android that also stops screenshots in Treeline.", 12)
                }
                Spacer(Modifier.width(8.dp))
                Switch(
                    AppLock.hideInRecents, { AppLock.setRecents(ctx, it) },
                    colors = SwitchDefaults.colors(checkedTrackColor = Tl.green, checkedThumbColor = Tl.ground),
                )
            }
            TextButton(onClick = { AppLock.lockNow() }) { Text("Lock now", color = Tl.green) }
        }
    }
}
