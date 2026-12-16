package social.treeline.app.radio

import android.annotation.SuppressLint
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.net.wifi.p2p.WifiP2pConfig
import android.net.wifi.p2p.WifiP2pGroup
import android.net.wifi.p2p.WifiP2pInfo
import android.net.wifi.p2p.WifiP2pManager
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.SystemClock
import androidx.core.content.ContextCompat
import java.security.SecureRandom
import org.json.JSONArray
import uniffi.treeline_ffi.Treeline

/**
 * Wi-Fi Direct groups for photos, voice and video between phones that aren't
 * on the same Wi-Fi.
 *
 * The engine decides everything (`treeline_net::wifi_direct`): it meets
 * people over Bluetooth, agrees with them who hosts, and tells this class
 * what to do. This class just runs `WifiP2pManager` and reports back:
 *
 * - `host`: start a group as its owner, report its name, passphrase and address
 * - `join`: join a group by name and passphrase (Android 10 and newer)
 * - `stop_hosting` / `leave`
 *
 * Joining a Wi-Fi Direct group doesn't disconnect the phone from its normal
 * Wi-Fi on phones that support both at once (almost all of them).
 */
@SuppressLint("MissingPermission") // Radios checks the permissions before start()
class WifiDirect(private val ctx: Context, private val engine: Treeline) {
    private val thread = HandlerThread("treeline-wfd").apply { start() }
    private val handler = Handler(thread.looper)
    private val manager: WifiP2pManager? = ctx.getSystemService(WifiP2pManager::class.java)
    private var channel: WifiP2pManager.Channel? = null
    @Volatile private var running = false
    private var role = "idle" // idle, hosting, joining, joined
    private var p2pOn = false

    private val canJoin get() = Build.VERSION.SDK_INT >= 29

    fun start() = handler.post {
        if (running) return@post
        val m = manager
        if (m == null || !ctx.packageManager.hasSystemFeature("android.hardware.wifi.direct")) {
            engine.radioNote("wifi_direct", "This device has no Wi-Fi Direct.")
            engine.wfdSetCaps(false, false)
            return@post
        }
        channel = newChannel(m)
        running = true
        val filter = IntentFilter().apply {
            addAction(WifiP2pManager.WIFI_P2P_STATE_CHANGED_ACTION)
            addAction(WifiP2pManager.WIFI_P2P_CONNECTION_CHANGED_ACTION)
        }
        ContextCompat.registerReceiver(ctx, receiver, filter, null, handler, ContextCompat.RECEIVER_NOT_EXPORTED)
        // Commands from the engine, on their own thread (they block while waiting).
        Thread({ commandLoop() }, "treeline-wfd-commands").apply { isDaemon = true }.start()
    }

    private fun newChannel(m: WifiP2pManager): WifiP2pManager.Channel? = m.initialize(ctx, thread.looper) {
        // The framework dropped our channel: get a new one.
        handler.post {
            groupGone()
            if (running) channel = newChannel(m)
        }
    }

    fun stop() = handler.post {
        if (!running) return@post
        running = false
        engine.wfdSetCaps(false, false)
        try { ctx.unregisterReceiver(receiver) } catch (_: Exception) {}
        removeGroup()
    }

    private fun updateCaps() {
        engine.wfdSetCaps(p2pOn, p2pOn && canJoin)
        engine.radioNote(
            "wifi_direct",
            when {
                !p2pOn -> "Wi-Fi Direct is off (turn on Wi-Fi)."
                !canJoin -> "This Android version can host Wi-Fi Direct groups but not join them."
                else -> ""
            },
        )
    }

    private val receiver = object : BroadcastReceiver() {
        override fun onReceive(c: Context, i: Intent) {
            when (i.action) {
                WifiP2pManager.WIFI_P2P_STATE_CHANGED_ACTION -> {
                    p2pOn = i.getIntExtra(WifiP2pManager.EXTRA_WIFI_STATE, -1) == WifiP2pManager.WIFI_P2P_STATE_ENABLED
                    updateCaps()
                    if (!p2pOn) groupGone()
                }
                WifiP2pManager.WIFI_P2P_CONNECTION_CHANGED_ACTION -> {
                    val info: WifiP2pInfo? = if (Build.VERSION.SDK_INT >= 33) {
                        i.getParcelableExtra(WifiP2pManager.EXTRA_WIFI_P2P_INFO, WifiP2pInfo::class.java)
                    } else {
                        @Suppress("DEPRECATION")
                        i.getParcelableExtra(WifiP2pManager.EXTRA_WIFI_P2P_INFO)
                    }
                    if (info?.groupFormed != true) groupGone()
                }
            }
        }
    }

    /** The group closed under us (Wi-Fi off, the host left, ...). */
    private fun groupGone() {
        when (role) {
            "hosting" -> engine.wfdHostingStopped()
            "joining" -> engine.wfdJoined(false)
            "joined" -> engine.wfdLeft()
        }
        role = "idle"
    }

    private fun commandLoop() {
        while (running) {
            val cmds = try { JSONArray(engine.wfdTakeCommands(1_000u)) } catch (_: Exception) { JSONArray() }
            for (k in 0 until cmds.length()) {
                val c = cmds.getJSONObject(k)
                handler.post {
                    when (c.optString("do")) {
                        "host" -> host()
                        "join" -> join(c.optString("ssid"), c.optString("passphrase"))
                        "stop_hosting", "leave" -> { role = "idle"; removeGroup() }
                    }
                }
            }
        }
    }

    private fun removeGroup() {
        val m = manager ?: return
        val ch = channel ?: return
        try { m.removeGroup(ch, null) } catch (_: Exception) {}
    }

    // ---------------- Hosting ----------------

    private fun randomText(n: Int, alphabet: String): String {
        val r = SecureRandom()
        return (1..n).map { alphabet[r.nextInt(alphabet.length)] }.joinToString("")
    }

    private fun host() {
        val m = manager ?: return engine.wfdHostingStopped()
        val ch = channel ?: return engine.wfdHostingStopped()
        role = "hosting"
        createGroup(m, ch, retry = true)
    }

    private fun createGroup(m: WifiP2pManager, ch: WifiP2pManager.Channel, retry: Boolean) {
        val l = object : WifiP2pManager.ActionListener {
            override fun onSuccess() {
                handler.postDelayed({ reportGroup(SystemClock.elapsedRealtime()) }, 500)
            }

            override fun onFailure(reason: Int) {
                handler.post {
                    if (retry && reason == WifiP2pManager.BUSY) {
                        // Usually an old group still up: take it down and try once more.
                        removeGroup()
                        handler.postDelayed({ if (role == "hosting") createGroup(m, ch, retry = false) }, 1_500)
                    } else {
                        role = "idle"
                        engine.wfdHostingStopped()
                    }
                }
            }
        }
        if (Build.VERSION.SDK_INT >= 29) {
            // Our own name and passphrase, new every time.
            val cfg = WifiP2pConfig.Builder()
                .setNetworkName("DIRECT-tl" + randomText(6, "ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnpqrstuvwxyz23456789"))
                .setPassphrase(randomText(20, "ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnpqrstuvwxyz23456789"))
                .setGroupOperatingBand(WifiP2pConfig.GROUP_OWNER_BAND_AUTO)
                .enablePersistentMode(false)
                .build()
            m.createGroup(ch, cfg, l)
        } else {
            m.createGroup(ch, l) // Android picks the name and passphrase
        }
    }

    /** Waits for the group to be up, then tells the engine its details. */
    private fun reportGroup(started: Long) {
        if (role != "hosting") return
        val m = manager ?: return
        val ch = channel ?: return
        m.requestConnectionInfo(ch) { info ->
            m.requestGroupInfo(ch) { g: WifiP2pGroup? ->
                handler.post {
                    if (role != "hosting") return@post
                    val ip = info?.groupOwnerAddress?.hostAddress
                    if (info?.groupFormed == true && info.isGroupOwner && g != null && ip != null && g.passphrase != null) {
                        engine.wfdHostingReady(g.networkName, g.passphrase, ip)
                    } else if (SystemClock.elapsedRealtime() - started < 15_000) {
                        handler.postDelayed({ reportGroup(started) }, 500)
                    } else {
                        role = "idle"
                        removeGroup()
                        engine.wfdHostingStopped()
                    }
                }
            }
        }
    }

    // ---------------- Joining ----------------

    private fun join(ssid: String, passphrase: String) {
        val m = manager
        val ch = channel
        if (m == null || ch == null || !canJoin) return engine.wfdJoined(false)
        role = "joining"
        val cfg = try {
            WifiP2pConfig.Builder()
                .setNetworkName(ssid)
                .setPassphrase(passphrase)
                .setGroupOperatingBand(WifiP2pConfig.GROUP_OWNER_BAND_AUTO)
                .enablePersistentMode(false)
                .build()
        } catch (_: IllegalArgumentException) {
            role = "idle"
            return engine.wfdJoined(false)
        }
        m.connect(ch, cfg, object : WifiP2pManager.ActionListener {
            override fun onSuccess() { handler.postDelayed({ checkJoined(SystemClock.elapsedRealtime()) }, 1_000) }
            override fun onFailure(reason: Int) {
                handler.post { role = "idle"; engine.wfdJoined(false) }
            }
        })
    }

    private fun checkJoined(started: Long) {
        if (role != "joining") return
        val m = manager ?: return
        val ch = channel ?: return
        m.requestConnectionInfo(ch) { info ->
            handler.post {
                if (role != "joining") return@post
                if (info?.groupFormed == true && !info.isGroupOwner) {
                    role = "joined"
                    engine.wfdJoined(true)
                } else if (SystemClock.elapsedRealtime() - started < 30_000) {
                    handler.postDelayed({ checkJoined(started) }, 1_000)
                } else {
                    role = "idle"
                    removeGroup()
                    engine.wfdJoined(false)
                }
            }
        }
    }
}
