package social.treeline.app

import android.net.wifi.WifiManager
import android.net.NetworkRequest
import android.net.NetworkCapabilities
import android.net.Network
import android.net.ConnectivityManager
import android.app.Application
import android.content.ContentValues
import android.content.Intent
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import java.io.File
import java.util.TimeZone
import androidx.core.content.ContextCompat
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import social.treeline.app.radio.Radios
import social.treeline.app.ui.Tl
import uniffi.treeline_ffi.Treeline
import uniffi.treeline_ffi.TreelineException

/**
 * Holds the one Treeline engine for the whole app. The engine runs its own
 * background thread (sending, receiving, discovering); this collects what
 * happened and tells the screens to refresh.
 */
class TreelineApp : Application() {
    lateinit var engine: Treeline
        private set

    /** Goes up whenever something changed; screens reload when it does. */
    val changes = MutableStateFlow(0L)

    /** One-off messages for a snackbar. */
    val toasts = MutableSharedFlow<String>(extraBufferCapacity = 16)

    val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    lateinit var audio: AudioIO
        private set
    lateinit var radios: Radios
        private set

    override fun onCreate() {
        super.onCreate()
        instance = this
        System.setProperty("jna.nosys", "true")
        engine = Treeline.open(filesDir.resolve("treeline").absolutePath)
        engine.setUtcOffset(TimeZone.getDefault().getOffset(System.currentTimeMillis()) / 1000L)
        // The theme picked last time.
        Tl.use(runCatching { JSONObject(engine.me()).optString("theme") }.getOrNull())
        watchWifi()
        audio = AudioIO(this)
        radios = Radios(this, engine)
        startMesh()
        scope.launch { pollEvents() }
        scope.launch {
            // A gentle refresh for times like "Received 2 min ago" and post countdowns.
            while (true) {
                delay(5_000)
                changes.value = changes.value + 1
            }
        }
    }

    /** On the mesh (true) or taken off it from the notification or the app. */
    val online = MutableStateFlow(true)
    private val prefs by lazy { getSharedPreferences("treeline", MODE_PRIVATE) }

    /**
     * Joins the mesh and keeps running in the background (a foreground
     * service with a quiet notification), unless the person took the phone
     * off the mesh: then nothing starts until they reconnect.
     */
    fun startMesh() {
        if (prefs.getBoolean("offline", false)) {
            online.value = false
            engine.setOnline(false)
            return
        }
        online.value = true
        engine.setOnline(true)
        try {
            ContextCompat.startForegroundService(this, Intent(this, MeshService::class.java))
        } catch (e: Exception) {
            // Android may refuse until the Nearby devices permission is granted;
            // MainActivity calls this again after asking for it.
        }
        // Bluetooth and Wi-Fi Direct start with whatever permissions are granted;
        // MainActivity calls this again after asking for them.
        radios.start()
    }

    /** Off the mesh: radios and Wi-Fi discovery stop, the notification goes.
     *  Everything carried is saved and goes out again on reconnecting. */
    fun goOffline() {
        prefs.edit().putBoolean("offline", true).apply()
        online.value = false
        scope.launch(Dispatchers.IO) { runCatching { engine.setOnline(false) } }
        radios.stop()
        stopService(Intent(this, MeshService::class.java))
        bump()
    }

    fun goOnline() {
        prefs.edit().putBoolean("offline", false).apply()
        startMesh()
        bump()
    }

    /** Saves what this phone carries (also done every few seconds on its own). */
    fun saveCarried() {
        scope.launch(Dispatchers.IO) { runCatching { engine.saveCarried() } }
    }

    override fun onTrimMemory(level: Int) {
        super.onTrimMemory(level)
        saveCarried()
    }

    /** A Space recording being made or just saved, for the Voices screen. */
    val recordingNote = MutableStateFlow<String?>(null)

    /**
     * Space recordings (host only): shows progress while the video is made,
     * then copies it into the phone's Movies/Treeline folder, where the
     * gallery and file apps find it. Runs in the background too.
     */
    private fun checkRecordings(lookForFiles: Boolean) {
        val st = runCatching { JSONObject(engine.recordingStatus()) }.getOrNull()
        when (st?.optString("state")) {
            "making" -> recordingNote.value = "Making the video of \u201c${st.optString("title")}\u201d… ${st.optInt("pct")}%"
            "failed" -> recordingNote.value = "The recording couldn't be made. ${st.optString("error")}"
        }
        if (!lookForFiles && st?.optString("state") != "made") return
        val pending = runCatching { JSONArray(engine.pendingRecordings()).objects() }.getOrDefault(listOf())
        for (r in pending) {
            val path = r.optString("path")
            val name = r.optString("name")
            if (saveToMovies(File(path), name)) {
                engine.recordingSaved(path)
                recordingNote.value = "Recording saved: $name, in Movies/Treeline"
                toasts.tryEmit("Your Space recording is saved in Movies/Treeline.")
                bump()
            }
        }
    }

    private fun JSONArray.objects(): List<JSONObject> = (0 until length()).map { getJSONObject(it) }

    /** Copies a finished recording into Movies/Treeline. */
    private fun saveToMovies(file: File, name: String): Boolean = runCatching {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            val values = ContentValues().apply {
                put(MediaStore.Video.Media.DISPLAY_NAME, name)
                put(MediaStore.Video.Media.MIME_TYPE, "video/mp4")
                put(MediaStore.Video.Media.RELATIVE_PATH, Environment.DIRECTORY_MOVIES + "/Treeline")
                put(MediaStore.Video.Media.IS_PENDING, 1)
            }
            val uri = contentResolver.insert(MediaStore.Video.Media.EXTERNAL_CONTENT_URI, values) ?: return@runCatching false
            val ok = contentResolver.openOutputStream(uri)?.use { out -> file.inputStream().use { it.copyTo(out) }; true } ?: false
            if (!ok) {
                contentResolver.delete(uri, null, null)
                return@runCatching false
            }
            values.clear()
            values.put(MediaStore.Video.Media.IS_PENDING, 0)
            contentResolver.update(uri, values, null, null)
            true
        } else {
            // Android 8 and 9: Treeline's own Movies folder (no storage permission needed).
            val dir = File(getExternalFilesDir(Environment.DIRECTORY_MOVIES), "Treeline").apply { mkdirs() }
            var to = File(dir, name)
            var i = 2
            while (to.exists()) to = File(dir, name.removeSuffix(".mp4") + " (${i++}).mp4")
            file.copyTo(to)
            true
        }
    }.getOrDefault(false)

    private suspend fun pollEvents() {
        var n = 0
        while (true) {
            n++
            if (n % 4 == 0) withContext(Dispatchers.IO) { checkRecordings(lookForFiles = n % 40 == 0) }
            val text = try { engine.takeEvents() } catch (e: Exception) { "[]" }
            val events = JSONArray(text)
            if (events.length() > 0) {
                for (i in 0 until events.length()) {
                    val e = events.getJSONObject(i)
                    // A new alert from someone you trust: a real notification,
                    // loud and on the lock screen, not just a message in the app.
                    if (e.optString("type") == "alert") {
                        val a = e.optJSONObject("alert")
                        if (a != null && e.optBoolean("new") && a.optBoolean("loud")) social.treeline.app.ui.AlertNotifier.show(this, a)
                        continue
                    }
                    describe(e)?.let { toasts.tryEmit(it) }
                }
                changes.value = changes.value + 1
            }
            audio.sync()
            delay(250)
        }
    }

    /** Words for the events worth telling you about. */
    private fun describe(e: JSONObject): String? = when (e.optString("type")) {
        "dm" -> "New message from ${e.optString("name")}"
        "group_invite" -> "${e.optString("from")} added you to the group “${e.optString("name")}”. Join or decline it in Messages."
        "space_found" -> "Live nearby: ${e.optString("title")}"
        "hand" -> "✋ ${e.optString("name")} wants to speak" + if (e.optBoolean("vouched")) "" else " (not vouched for yet)"
        "space_ended" -> "The Space has ended."
        "media_blocked" -> "Shield blocked a file: ${e.optString("message")}"
        "space_changed" -> when {
            e.optBoolean("became_speaker") -> "You're on stage. Open your mic when you want to speak."
            e.optBoolean("recording_started") -> "The host started recording."
            else -> null
        }
        "mic" -> when (e.optString("state")) {
            "live" -> "🎙 Your turn: you're live."
            "closed" -> "Your mic is closed."
            "needs_ok" -> "The host started recording. Your mic is closed until you say you're OK."
            "error" -> e.optString("message")
            else -> null
        }
        "note_full" -> "That's 3 minutes, the most a voice note can hold."
        "deal" -> when (e.optString("what")) {
            "offer" -> "${e.optString("name")} agrees to buy “${e.optString("title")}”. Answer in Market › Deals."
            "accepted" -> "${e.optString("name")} accepted your offer for “${e.optString("title")}”. It's agreed: all sales are final."
            "declined" -> "${e.optString("name")} declined your offer for “${e.optString("title")}”."
            "withdrawn" -> "${e.optString("name")} took back their offer for “${e.optString("title")}”."
            else -> null
        }
        "app_ready" -> "The app you bought (“${e.optString("title")}”) is here and passed Shield. Save it from Market › Deals."
        "app_problem" -> "Shield refused the app for “${e.optString("title")}”: ${e.optString("message")}. Don't install it from anywhere else."
        else -> null
    }

    /** Runs an engine call off the main thread; errors become a snackbar. */
    suspend fun <T> call(block: (Treeline) -> T): T? = withContext(Dispatchers.IO) {
        try {
            block(engine)
        } catch (e: TreelineException) {
            toasts.tryEmit(e.message ?: "Something went wrong.")
            null
        } catch (e: Exception) {
            toasts.tryEmit(e.message ?: "Something went wrong.")
            null
        }
    }

    fun bump() {
        changes.value = changes.value + 1
    }

    companion object {
        lateinit var instance: TreelineApp
            private set
    }

    private var multicastLock: WifiManager.MulticastLock? = null

    /**
     * Discovery on the WLAN:
     * - holds the multicast lock for as long as the app runs (without it,
     *   Android throws away the messages other devices send to find us);
     * - tells the engine which network is the Wi-Fi one, so its WLAN sockets
     *   stay on Wi-Fi even when the Wi-Fi has no internet and Android would
     *   otherwise send app traffic over mobile data.
     */
    private fun watchWifi() {
        runCatching {
            val wifi = applicationContext.getSystemService(WifiManager::class.java)
            multicastLock = wifi?.createMulticastLock("treeline-app")?.apply {
                setReferenceCounted(false)
                acquire()
            }
        }
        val cm = getSystemService(ConnectivityManager::class.java) ?: return
        val request = NetworkRequest.Builder()
            .addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
            .removeCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
            .build()
        runCatching {
            cm.registerNetworkCallback(
                request,
                object : ConnectivityManager.NetworkCallback() {
                    override fun onAvailable(network: Network) {
                        engine.setWifiNetwork(network.networkHandle)
                    }

                    override fun onLost(network: Network) {
                        engine.setWifiNetwork(0L)
                    }
                },
            )
        }
    }
}
