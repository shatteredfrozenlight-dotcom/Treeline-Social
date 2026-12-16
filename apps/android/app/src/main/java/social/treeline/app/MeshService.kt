package social.treeline.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.PowerManager
import org.json.JSONObject

/**
 * Keeps Treeline sending, receiving and discovering while the app is in the
 * background or the screen is off (phone in a pocket), with a quiet ongoing
 * notification (Android requires one). The notification says what's being
 * carried and has a Disconnect button that takes the phone off the mesh.
 * Holds the Wi-Fi multicast lock so nearby phones can find each other.
 * Starts again on its own after the phone restarts (see BootReceiver).
 */
class MeshService : Service() {
    private var multicast: WifiManager.MulticastLock? = null
    private var wake: PowerManager.WakeLock? = null
    private val handler = Handler(Looper.getMainLooper())
    private val refresh = object : Runnable {
        override fun run() {
            // Keep the CPU lock fresh and the notification's numbers current.
            wake?.acquire(WAKE_MS)
            (getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager).notify(ID, build())
            handler.postDelayed(this, 60_000)
        }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        val nm = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        nm.createNotificationChannel(
            NotificationChannel(CHANNEL, "Mesh", NotificationManager.IMPORTANCE_MIN).apply {
                description = "Treeline keeps passing posts and messages along in the background."
                setShowBadge(false)
            },
        )
    }

    private fun build(): Notification {
        val open = PendingIntent.getActivity(
            this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE,
        )
        val disconnect = PendingIntent.getService(
            this, 1, Intent(this, MeshService::class.java).setAction(ACTION_DISCONNECT), PendingIntent.FLAG_IMMUTABLE,
        )
        val st = runCatching { JSONObject(TreelineApp.instance.engine.status()) }.getOrNull()
        val nearby = st?.optInt("neighbors") ?: 0
        val carried = st?.optInt("carried_posts") ?: 0
        val text = buildString {
            append(if (nearby == 0) "Nobody nearby right now" else "$nearby nearby")
            append(" · carrying $carried post")
            if (carried != 1) append("s")
        }
        return Notification.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_stat_treeline)
            .setContentTitle("Treeline is on the mesh")
            .setContentText(text)
            .setContentIntent(open)
            .setOngoing(true)
            .addAction(Notification.Action.Builder(null, "Disconnect", disconnect).build())
            .build()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_DISCONNECT) {
            TreelineApp.instance.goOffline()
            stopSelf()
            return START_NOT_STICKY
        }
        val n = build()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(ID, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE)
        } else {
            startForeground(ID, n)
        }
        if (multicast == null) {
            val wifi = applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager
            multicast = wifi.createMulticastLock("treeline-discovery").apply {
                setReferenceCounted(false)
                acquire()
            }
        }
        if (wake == null) {
            val pm = getSystemService(Context.POWER_SERVICE) as PowerManager
            wake = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "treeline:mesh").apply {
                setReferenceCounted(false)
                acquire(WAKE_MS)
            }
            handler.postDelayed(refresh, 60_000)
        }
        return START_STICKY
    }

    override fun onDestroy() {
        handler.removeCallbacks(refresh)
        runCatching { TreelineApp.instance.engine.saveCarried() }
        multicast?.release()
        wake?.release()
        super.onDestroy()
    }

    companion object {
        private const val CHANNEL = "mesh"
        private const val ID = 1
        const val ACTION_DISCONNECT = "social.treeline.app.DISCONNECT"
        /** Renewed every minute while running. */
        private const val WAKE_MS = 10 * 60 * 1000L
    }
}
