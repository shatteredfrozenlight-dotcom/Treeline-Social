package social.treeline.app.radio

import android.Manifest
import android.bluetooth.BluetoothAdapter
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.content.ContextCompat
import uniffi.treeline_ffi.Treeline

/**
 * Starts and stops Bluetooth LE and Wi-Fi Direct together, and follows the
 * radios being switched on and off. WLAN needs nothing here: the engine runs
 * it by itself.
 */
class Radios(private val ctx: Context, private val engine: Treeline) {
    val ble = BleMesh(ctx, engine)
    val wifiDirect = WifiDirect(ctx, engine)
    private var watching = false
    /** Off the mesh: Bluetooth turning on again doesn't restart anything. */
    @Volatile var paused = false

    companion object {
        /** What Bluetooth and Wi-Fi Direct need on this Android version. */
        fun permissions(): List<String> = buildList {
            if (Build.VERSION.SDK_INT >= 31) {
                add(Manifest.permission.BLUETOOTH_SCAN)
                add(Manifest.permission.BLUETOOTH_ADVERTISE)
                add(Manifest.permission.BLUETOOTH_CONNECT)
            } else {
                // Before Android 12, finding Bluetooth devices counted as location.
                add(Manifest.permission.ACCESS_FINE_LOCATION)
            }
            if (Build.VERSION.SDK_INT >= 33) {
                add(Manifest.permission.NEARBY_WIFI_DEVICES)
            } else if (Build.VERSION.SDK_INT >= 31) {
                add(Manifest.permission.ACCESS_FINE_LOCATION) // Wi-Fi Direct on Android 12
            }
        }.distinct()

        fun missing(ctx: Context): List<String> =
            permissions().filter { ContextCompat.checkSelfPermission(ctx, it) != PackageManager.PERMISSION_GRANTED }
    }

    /** Starts whatever the granted permissions allow. Safe to call again. */
    private fun btAllowed(): Boolean {
        val missing = missing(ctx)
        return if (Build.VERSION.SDK_INT >= 31) {
            missing.none { it.startsWith("android.permission.BLUETOOTH") }
        } else {
            Manifest.permission.ACCESS_FINE_LOCATION !in missing
        }
    }

    /** Stops Bluetooth and Wi-Fi Direct (taking this phone off the mesh). */
    fun stop() {
        paused = true
        ble.stop("Off the mesh.")
        wifiDirect.stop()
    }

    fun start() {
        paused = false
        val missing = missing(ctx)
        val btOk = btAllowed()
        val wfdOk = when {
            Build.VERSION.SDK_INT >= 33 -> Manifest.permission.NEARBY_WIFI_DEVICES !in missing
            else -> Manifest.permission.ACCESS_FINE_LOCATION !in missing
        }
        if (btOk) {
            ble.start()
        } else {
            engine.btSetAvailable(false)
            engine.radioNote("bluetooth", "Bluetooth needs the Nearby devices permission.")
        }
        if (wfdOk) {
            wifiDirect.start()
        } else {
            engine.wfdSetCaps(false, false)
            engine.radioNote("wifi_direct", "Wi-Fi Direct needs the Nearby devices permission.")
        }
        if (!watching) {
            watching = true
            ContextCompat.registerReceiver(
                ctx,
                object : BroadcastReceiver() {
                    override fun onReceive(c: Context, i: Intent) {
                        when (i.getIntExtra(BluetoothAdapter.EXTRA_STATE, -1)) {
                            BluetoothAdapter.STATE_ON -> if (btAllowed() && !paused) ble.start()
                            BluetoothAdapter.STATE_TURNING_OFF, BluetoothAdapter.STATE_OFF -> ble.stop("Bluetooth is off.")
                        }
                    }
                },
                IntentFilter(BluetoothAdapter.ACTION_STATE_CHANGED),
                ContextCompat.RECEIVER_NOT_EXPORTED,
            )
        }
    }
}
