package social.treeline.app

import android.Manifest
import android.content.pm.PackageManager
import android.os.Build
import social.treeline.app.radio.Radios
import android.os.Bundle
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.SystemBarStyle
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.ui.unit.dp
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.Scaffold
import androidx.compose.ui.graphics.Color
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.material3.LocalContentColor
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import social.treeline.app.ui.HomeScreen
import social.treeline.app.ui.MessagesScreen
import social.treeline.app.ui.MarketScreen
import social.treeline.app.ui.PeopleScreen
import social.treeline.app.ui.Thread
import social.treeline.app.ui.Tl
import social.treeline.app.ui.TreelineTheme
import social.treeline.app.ui.ThemeBackdrop
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.coroutines.launch
import social.treeline.app.ui.Photos
import social.treeline.app.ui.ProfileDialogHost
import social.treeline.app.ui.VoicesScreen

class MainActivity : androidx.fragment.app.FragmentActivity() {
    override fun onStop() {
        super.onStop()
        // Going to the background: save what's carried right away.
        TreelineApp.instance.saveCarried()
        social.treeline.app.ui.AppLock.left()
    }

    override fun onStart() {
        super.onStart()
        social.treeline.app.ui.AppLock.cameBack()
    }

    // Tapping an alert's notification while Treeline is open.
    override fun onNewIntent(intent: android.content.Intent) {
        super.onNewIntent(intent)
        if (intent.getStringExtra("open") == "alerts") social.treeline.app.ui.AlertState.openRequested = true
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (intent?.getStringExtra("open") == "alerts") social.treeline.app.ui.AlertState.openRequested = true
        social.treeline.app.ui.AlertNotifier.ensureChannel(this)
        social.treeline.app.ui.AppLock.load(this)
        enableEdgeToEdge()
        setContent {
            // Dark status-bar icons on the light Winter theme, light ones otherwise.
            val light = Tl.palette.light
            LaunchedEffect(light) {
                val t = android.graphics.Color.TRANSPARENT
                val style = if (light) SystemBarStyle.light(t, t) else SystemBarStyle.dark(t)
                enableEdgeToEdge(statusBarStyle = style, navigationBarStyle = style)
            }
            TreelineTheme { Main(this) }
        }
    }

    /** Messages are private: block screenshots and screen recording there
     * (and everywhere, if the app lock hides Treeline in recent apps). */
    fun setPrivate(on: Boolean) {
        if (on) window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        else window.clearFlags(WindowManager.LayoutParams.FLAG_SECURE)
    }
}

@Composable
private fun Main(activity: MainActivity) {
    var tab by rememberSaveable { mutableStateOf("home") }
    var thread by remember { mutableStateOf<Thread?>(null) }
    val drawer = androidx.compose.material3.rememberDrawerState(androidx.compose.material3.DrawerValue.Closed)
    val menuScope = androidx.compose.runtime.rememberCoroutineScope()
    val go: (String) -> Unit = { key ->
        if (key != "messages") thread = null
        tab = key
        menuScope.launch { drawer.close() }
    }
    val snack = remember { SnackbarHostState() }
    val app = TreelineApp.instance
    // Community alerts: the banner, the menu's count and the screen share these.
    val alertChanges by app.changes.collectAsState()
    LaunchedEffect(alertChanges) { social.treeline.app.ui.AlertState.refresh() }
    LaunchedEffect(social.treeline.app.ui.AlertState.openRequested) {
        if (social.treeline.app.ui.AlertState.openRequested) {
            social.treeline.app.ui.AlertState.openRequested = false
            go("alerts")
        }
    }

    // Notifications, plus "Nearby devices" for Bluetooth and Wi-Fi Direct,
    // asked for together when the app first opens.
    val askRadios = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) {
        app.startMesh()
    }
    LaunchedEffect(Unit) {
        val want = Radios.missing(activity).toMutableList()
        if (Build.VERSION.SDK_INT >= 33 &&
            activity.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            want += Manifest.permission.POST_NOTIFICATIONS
        }
        if (want.isNotEmpty()) askRadios.launch(want.toTypedArray())
    }
    LaunchedEffect(Unit) {
        // Nothing shows over the lock (a toast could give away a name).
        app.toasts.collect { if (!social.treeline.app.ui.AppLock.locked) snack.showSnackbar(it) }
    }
    // Everyone's picture (Shield-checked on this phone), for avatars:
    // straight away, whenever something changes, and every few seconds.
    LaunchedEffect(Unit) {
        while (true) {
            app.call { org.json.JSONObject(it.photos()) }?.let { o ->
                val m = HashMap<String, String>()
                for (k in o.keys()) m[k] = o.getString(k)
                if (m != Photos.map) Photos.map = m
            }
            withTimeoutOrNull(5_000) { app.changes.drop(1).first() }
        }
    }
    // With the lock on, the app switcher shows a blank card, not the screen
    // (Android 13+ does that without stopping screenshots; older versions
    // need FLAG_SECURE, which is the "hide in recent apps" switch).
    val lockOn = social.treeline.app.ui.AppLock.enabled
    val hideRecents = lockOn && social.treeline.app.ui.AppLock.hideInRecents && Build.VERSION.SDK_INT < 33
    DisposableEffect(tab, hideRecents) {
        activity.setPrivate(tab == "messages" || hideRecents)
        onDispose { }
    }
    LaunchedEffect(lockOn) {
        if (Build.VERSION.SDK_INT >= 33) activity.setRecentsScreenshotEnabled(!lockOn)
    }

    // The page is see-through (the theme's sky shows behind it), so Compose
    // can't work out the text colour from it and would fall back to black:
    // set it from the theme for everything inside, dialogs included.
    // Back closes the menu first.
    androidx.activity.compose.BackHandler(enabled = drawer.isOpen) { menuScope.launch { drawer.close() } }

    // The page is see-through (the theme's sky shows behind it), so Compose
    // can't work out the text colour from it and would fall back to black:
    // set it from the theme for everything inside, dialogs included.
    CompositionLocalProvider(LocalContentColor provides Tl.text) {
    // The places in the app live in a menu down the left side (as in the
    // desktop app's sidebar) that slides in from the ☰ button, instead of a
    // tab bar: the screens get the phone's whole height.
    androidx.compose.material3.ModalNavigationDrawer(
        drawerState = drawer,
        // Swiping only closes it: an edge swipe to open would fight
        // Android's own back gesture.
        gesturesEnabled = drawer.isOpen,
        scrimColor = Color(0x8C000000),
        drawerContent = { social.treeline.app.ui.TreelineDrawer(tab, go) },
    ) {
    Box(Modifier.fillMaxSize()) {
    ThemeBackdrop()
    Scaffold(
        containerColor = Color.Transparent,
        contentColor = Tl.text,
        snackbarHost = { SnackbarHost(snack) },
        // The logo and trees with the menu button, on every screen except an
        // open conversation, which gets the whole screen.
        topBar = {
            if (!(tab == "messages" && thread != null)) {
                social.treeline.app.ui.BrandHeader(onMenu = { menuScope.launch { drawer.open() } })
            }
        },
    ) { pad ->
        // Typing: everything moves up above the keyboard, by exactly the part
        // of it that isn't already padding.
        androidx.compose.foundation.layout.Column(
            Modifier.fillMaxSize().padding(pad)
                .consumeWindowInsets(pad)
                .imePadding(),
        ) {
            // A trusted alert, across the top of every screen until dismissed.
            if (tab != "alerts") social.treeline.app.ui.AlertBanner { go("alerts") }
            Box(Modifier.weight(1f)) {
            when (tab) {
                "home" -> HomeScreen()
                "alerts" -> social.treeline.app.ui.AlertsScreen()
                "messages" -> MessagesScreen(thread) { thread = it }
                "voices" -> VoicesScreen()
                "market" -> MarketScreen { t -> thread = t; tab = "messages" }
                "jobs" -> social.treeline.app.ui.JobsScreen { t -> thread = t; tab = "messages" }
                else -> PeopleScreen()
            }
            }
        }
    }
    ProfileDialogHost()
    }
    }
    social.treeline.app.ui.LockCover(activity)
    }
}
