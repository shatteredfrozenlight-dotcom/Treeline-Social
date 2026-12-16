package social.treeline.app.radio

import android.annotation.SuppressLint
import android.bluetooth.BluetoothAdapter
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothGatt
import android.bluetooth.BluetoothGattCallback
import android.bluetooth.BluetoothGattCharacteristic
import android.bluetooth.BluetoothGattDescriptor
import android.bluetooth.BluetoothGattServer
import android.bluetooth.BluetoothGattServerCallback
import android.bluetooth.BluetoothGattService
import android.bluetooth.BluetoothManager
import android.bluetooth.BluetoothProfile
import android.bluetooth.BluetoothStatusCodes
import android.bluetooth.le.AdvertiseCallback
import android.bluetooth.le.AdvertiseData
import android.bluetooth.le.AdvertiseSettings
import android.bluetooth.le.ScanCallback
import android.bluetooth.le.ScanFilter
import android.bluetooth.le.ScanResult
import android.bluetooth.le.ScanSettings
import android.content.Context
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.ParcelUuid
import android.os.SystemClock
import java.util.UUID
import java.util.concurrent.atomic.AtomicLong
import uniffi.treeline_ffi.Treeline

/**
 * Treeline over Bluetooth LE: every phone is both a GATT server (others
 * connect to it) and a GATT client (it connects to others).
 *
 * This class only moves small chunks of bytes. Cutting frames into chunks,
 * gluing them back together, limits, and who connects to whom are all
 * decided by the engine (`treeline_net::bluetooth`), the same as on desktop.
 *
 * - Advertising: service data under [SERVICE] with the engine's 4-byte
 *   random token. No device name, nothing that identifies the person.
 * - Scanning: filtered to [SERVICE], so it keeps working with the screen off.
 * - Of each pair, only the side the engine picks connects, then asks for a
 *   bigger MTU, subscribes to [TX] and writes to [RX].
 *
 * All Bluetooth calls happen on one background thread ([handler]), because
 * Android's Bluetooth stack does one operation at a time per link.
 */
@SuppressLint("MissingPermission") // Radios checks the permissions before start()
class BleMesh(private val ctx: Context, private val engine: Treeline) {
    companion object {
        val SERVICE: UUID = UUID.fromString("7d1e0001-5f3a-4c8e-9b2a-1c7a3e5b9d10")
        val RX: UUID = UUID.fromString("7d1e0002-5f3a-4c8e-9b2a-1c7a3e5b9d10")
        val TX: UUID = UUID.fromString("7d1e0003-5f3a-4c8e-9b2a-1c7a3e5b9d10")
        val CCCD: UUID = UUID.fromString("00002902-0000-1000-8000-00805f9b34fb")
        private const val WANTED_MTU = 517
        private const val CONNECT_TIMEOUT_MS = 15_000L
        private const val REDIAL_AFTER_MS = 8_000L
        private const val STUCK_MS = 3_000L
        private const val PUMP_MS = 25L
    }

    /** One open link, either way round. */
    private class Link(val id: ULong, val device: BluetoothDevice, val central: Boolean) {
        var gatt: BluetoothGatt? = null
        var rx: BluetoothGattCharacteristic? = null
        var mtu = 23
        var ready = false
        var busySince = 0L
    }

    private val thread = HandlerThread("treeline-ble").apply { start() }
    private val handler = Handler(thread.looper)
    private val manager = ctx.getSystemService(BluetoothManager::class.java)
    private val adapter: BluetoothAdapter? get() = manager?.adapter

    private val nextId = AtomicLong(1)
    private val links = HashMap<String, Link>() // by device address
    private val byId = HashMap<ULong, Link>()
    private val dialing = HashMap<String, Long>() // address -> when we started
    private val lastSeenLink = HashMap<String, Long>() // address -> when its link closed

    private var server: BluetoothGattServer? = null
    private var tx: BluetoothGattCharacteristic? = null
    private var running = false
    private var advertising = false
    private var scanning = false

    /** Turns the mesh on. Safe to call again (e.g. after Bluetooth comes back on). */
    fun start() = handler.post {
        if (running) return@post
        val a = adapter
        if (a == null) {
            engine.radioNote("bluetooth", "This device has no Bluetooth.")
            return@post
        }
        if (!a.isEnabled) {
            engine.btSetAvailable(false)
            engine.radioNote("bluetooth", "Bluetooth is off.")
            return@post
        }
        if (!ctx.packageManager.hasSystemFeature("android.hardware.bluetooth_le")) {
            engine.radioNote("bluetooth", "This device has no Bluetooth LE.")
            return@post
        }
        running = true
        openServer()
        engine.btSetAvailable(true)
        engine.radioNote("bluetooth", "")
        handler.post(pump)
    }

    /** Turns everything off (Bluetooth switched off, or permission taken away). */
    fun stop(reason: String = "") = handler.post {
        if (!running) return@post
        running = false
        engine.btSetAvailable(false)
        if (reason.isNotEmpty()) engine.radioNote("bluetooth", reason)
        try { adapter?.bluetoothLeScanner?.stopScan(scanCb) } catch (_: Exception) {}
        try { adapter?.bluetoothLeAdvertiser?.stopAdvertising(advertiseCb) } catch (_: Exception) {}
        scanning = false
        advertising = false
        for (l in links.values) {
            try { l.gatt?.close() } catch (_: Exception) {}
            if (!l.central) try { server?.cancelConnection(l.device) } catch (_: Exception) {}
        }
        links.clear()
        byId.clear()
        dialing.clear()
        try { server?.close() } catch (_: Exception) {}
        server = null
    }

    // ---------------- Server side (others connect to us) ----------------

    private fun openServer() {
        val rx = BluetoothGattCharacteristic(
            RX,
            BluetoothGattCharacteristic.PROPERTY_WRITE or BluetoothGattCharacteristic.PROPERTY_WRITE_NO_RESPONSE,
            BluetoothGattCharacteristic.PERMISSION_WRITE,
        )
        val t = BluetoothGattCharacteristic(
            TX,
            BluetoothGattCharacteristic.PROPERTY_NOTIFY,
            BluetoothGattCharacteristic.PERMISSION_READ,
        ).apply {
            addDescriptor(
                BluetoothGattDescriptor(
                    CCCD,
                    BluetoothGattDescriptor.PERMISSION_READ or BluetoothGattDescriptor.PERMISSION_WRITE,
                ),
            )
        }
        val svc = BluetoothGattService(SERVICE, BluetoothGattService.SERVICE_TYPE_PRIMARY).apply {
            addCharacteristic(rx)
            addCharacteristic(t)
        }
        tx = t
        server = manager?.openGattServer(ctx, serverCb)
        if (server == null || server?.addService(svc) != true) {
            engine.radioNote("bluetooth", "Couldn't start Bluetooth sharing on this device.")
            // Scanning and connecting out still work without the server.
            startScan()
        }
        // Advertising and scanning start once the service is added (onServiceAdded).
    }

    private val serverCb = object : BluetoothGattServerCallback() {
        override fun onServiceAdded(status: Int, service: BluetoothGattService) {
            handler.post {
                startAdvertising()
                startScan()
            }
        }

        override fun onConnectionStateChange(device: BluetoothDevice, status: Int, newState: Int) {
            if (newState == BluetoothProfile.STATE_DISCONNECTED) handler.post { closeLink(device.address, centralOnly = false) }
        }

        override fun onMtuChanged(device: BluetoothDevice, mtu: Int) {
            handler.post {
                val l = links[device.address] ?: return@post
                if (l.central) return@post
                l.mtu = mtu
                if (l.ready) engine.btSetMtu(l.id, mtu.toUShort())
            }
        }

        override fun onDescriptorWriteRequest(
            device: BluetoothDevice, requestId: Int, descriptor: BluetoothGattDescriptor,
            preparedWrite: Boolean, responseNeeded: Boolean, offset: Int, value: ByteArray?,
        ) {
            handler.post {
                val ok = descriptor.uuid == CCCD && descriptor.characteristic.uuid == TX
                if (responseNeeded) {
                    server?.sendResponse(device, requestId, if (ok) BluetoothGatt.GATT_SUCCESS else BluetoothGatt.GATT_FAILURE, 0, null)
                }
                if (!ok) return@post
                val on = value != null && value.isNotEmpty() && (value[0].toInt() and 1) == 1
                if (on) {
                    // They subscribed: the link is ready.
                    if (links[device.address] != null) return@post
                    val l = Link(nextId.getAndIncrement().toULong(), device, central = false)
                    if (!engine.btConnected(l.id, l.mtu.toUShort())) {
                        server?.cancelConnection(device)
                        return@post
                    }
                    l.ready = true
                    links[device.address] = l
                    byId[l.id] = l
                } else {
                    closeLink(device.address, centralOnly = false)
                }
            }
        }

        override fun onDescriptorReadRequest(device: BluetoothDevice, requestId: Int, offset: Int, descriptor: BluetoothGattDescriptor) {
            handler.post {
                val on = links[device.address]?.let { !it.central } == true
                val v = if (on) BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE else BluetoothGattDescriptor.DISABLE_NOTIFICATION_VALUE
                server?.sendResponse(device, requestId, BluetoothGatt.GATT_SUCCESS, 0, v)
            }
        }

        override fun onCharacteristicWriteRequest(
            device: BluetoothDevice, requestId: Int, characteristic: BluetoothGattCharacteristic,
            preparedWrite: Boolean, responseNeeded: Boolean, offset: Int, value: ByteArray?,
        ) {
            handler.post {
                val l = links[device.address]
                val ok = characteristic.uuid == RX && !preparedWrite && offset == 0 && value != null && l != null && !l.central
                if (responseNeeded) {
                    server?.sendResponse(device, requestId, if (ok) BluetoothGatt.GATT_SUCCESS else BluetoothGatt.GATT_FAILURE, 0, null)
                }
                if (ok) engine.btReceived(l!!.id, value!!)
            }
        }

        override fun onNotificationSent(device: BluetoothDevice, status: Int) {
            handler.post {
                val l = links[device.address] ?: return@post
                l.busySince = 0L
                send(l)
            }
        }
    }

    private fun startAdvertising() {
        if (advertising || !running) return
        val adv = adapter?.bluetoothLeAdvertiser ?: run {
            engine.radioNote("bluetooth", "This device can't advertise over Bluetooth LE; it can still find others.")
            return
        }
        val settings = AdvertiseSettings.Builder()
            .setAdvertiseMode(AdvertiseSettings.ADVERTISE_MODE_BALANCED)
            .setTxPowerLevel(AdvertiseSettings.ADVERTISE_TX_POWER_MEDIUM)
            .setConnectable(true)
            .setTimeout(0)
            .build()
        val data = AdvertiseData.Builder()
            .setIncludeDeviceName(false)
            .setIncludeTxPowerLevel(false)
            .addServiceData(ParcelUuid(SERVICE), engine.btToken())
            .build()
        try {
            adv.startAdvertising(settings, data, advertiseCb)
            advertising = true
        } catch (e: Exception) {
            engine.radioNote("bluetooth", "Bluetooth advertising failed: ${e.message}")
        }
    }

    private val advertiseCb = object : AdvertiseCallback() {
        override fun onStartFailure(errorCode: Int) {
            handler.post {
                advertising = false
                if (errorCode != ADVERTISE_FAILED_ALREADY_STARTED) {
                    engine.radioNote("bluetooth", "Bluetooth advertising failed (code $errorCode); others may not find this phone.")
                }
            }
        }
    }

    // ---------------- Client side (we connect to others) ----------------

    private fun startScan() {
        if (scanning || !running) return
        val scanner = adapter?.bluetoothLeScanner ?: return
        val filter = ScanFilter.Builder().setServiceData(ParcelUuid(SERVICE), ByteArray(0)).build()
        val settings = ScanSettings.Builder()
            .setScanMode(ScanSettings.SCAN_MODE_BALANCED)
            .setCallbackType(ScanSettings.CALLBACK_TYPE_ALL_MATCHES)
            .build()
        try {
            scanner.startScan(listOf(filter), settings, scanCb)
            scanning = true
        } catch (e: Exception) {
            engine.radioNote("bluetooth", "Bluetooth scanning failed: ${e.message}")
        }
    }

    private val scanCb = object : ScanCallback() {
        override fun onScanResult(callbackType: Int, result: ScanResult) {
            val token = result.scanRecord?.getServiceData(ParcelUuid(SERVICE)) ?: return
            val device = result.device
            handler.post { maybeDial(device, token) }
        }

        override fun onBatchScanResults(results: MutableList<ScanResult>) {
            for (r in results) onScanResult(ScanSettings.CALLBACK_TYPE_ALL_MATCHES, r)
        }

        override fun onScanFailed(errorCode: Int) {
            handler.post {
                scanning = false
                engine.radioNote("bluetooth", "Bluetooth scanning stopped (code $errorCode). Retrying.")
                handler.postDelayed({ startScan() }, 10_000)
            }
        }
    }

    private fun maybeDial(device: BluetoothDevice, token: ByteArray) {
        if (!running || token.size != 4) return
        val addr = device.address
        val now = SystemClock.elapsedRealtime()
        if (links.containsKey(addr)) return
        dialing[addr]?.let { if (now - it < CONNECT_TIMEOUT_MS) return }
        lastSeenLink[addr]?.let { if (now - it < REDIAL_AFTER_MS) return }
        if (!engine.btShouldConnect(token)) return
        dialing[addr] = now
        val l = Link(nextId.getAndIncrement().toULong(), device, central = true)
        links[addr] = l
        byId[l.id] = l
        l.gatt = try {
            device.connectGatt(ctx, false, ClientCb(l), BluetoothDevice.TRANSPORT_LE)
        } catch (e: Exception) {
            null
        }
        if (l.gatt == null) closeLink(addr, centralOnly = true)
        // A connection that never completes is given up on.
        handler.postDelayed({
            val cur = links[addr]
            if (cur === l && !l.ready) closeLink(addr, centralOnly = true)
        }, CONNECT_TIMEOUT_MS)
    }

    private inner class ClientCb(private val l: Link) : BluetoothGattCallback() {
        override fun onConnectionStateChange(gatt: BluetoothGatt, status: Int, newState: Int) {
            handler.post {
                if (newState == BluetoothProfile.STATE_CONNECTED && status == BluetoothGatt.GATT_SUCCESS) {
                    if (!gatt.requestMtu(WANTED_MTU)) gatt.discoverServices()
                } else {
                    closeLink(l.device.address, centralOnly = true, expected = l)
                }
            }
        }

        override fun onMtuChanged(gatt: BluetoothGatt, mtu: Int, status: Int) {
            handler.post {
                if (status == BluetoothGatt.GATT_SUCCESS) l.mtu = mtu
                if (l.ready) engine.btSetMtu(l.id, l.mtu.toUShort()) else gatt.discoverServices()
            }
        }

        override fun onServicesDiscovered(gatt: BluetoothGatt, status: Int) {
            handler.post {
                val svc = gatt.getService(SERVICE)
                val rx = svc?.getCharacteristic(RX)
                val t = svc?.getCharacteristic(TX)
                val cccd = t?.getDescriptor(CCCD)
                if (status != BluetoothGatt.GATT_SUCCESS || rx == null || t == null || cccd == null) {
                    closeLink(l.device.address, centralOnly = true, expected = l)
                    return@post
                }
                l.rx = rx
                gatt.setCharacteristicNotification(t, true)
                val v = BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE
                val ok = if (Build.VERSION.SDK_INT >= 33) {
                    gatt.writeDescriptor(cccd, v) == BluetoothStatusCodes.SUCCESS
                } else {
                    @Suppress("DEPRECATION")
                    cccd.value = v
                    @Suppress("DEPRECATION")
                    gatt.writeDescriptor(cccd)
                }
                if (!ok) closeLink(l.device.address, centralOnly = true, expected = l)
            }
        }

        override fun onDescriptorWrite(gatt: BluetoothGatt, descriptor: BluetoothGattDescriptor, status: Int) {
            handler.post {
                if (status != BluetoothGatt.GATT_SUCCESS) {
                    closeLink(l.device.address, centralOnly = true, expected = l)
                    return@post
                }
                // Subscribed: the link is ready.
                dialing.remove(l.device.address)
                if (!engine.btConnected(l.id, l.mtu.toUShort())) {
                    closeLink(l.device.address, centralOnly = true, expected = l)
                    return@post
                }
                l.ready = true
                send(l)
            }
        }

        // Android 13+ calls both versions; the old one is only used before that.
        override fun onCharacteristicChanged(gatt: BluetoothGatt, characteristic: BluetoothGattCharacteristic, value: ByteArray) {
            if (characteristic.uuid == TX) handler.post { if (l.ready) engine.btReceived(l.id, value) }
        }

        @Deprecated("Android 12 and older")
        override fun onCharacteristicChanged(gatt: BluetoothGatt, characteristic: BluetoothGattCharacteristic) {
            if (Build.VERSION.SDK_INT >= 33) return
            @Suppress("DEPRECATION")
            val value = characteristic.value ?: return
            if (characteristic.uuid == TX) handler.post { if (l.ready) engine.btReceived(l.id, value.copyOf()) }
        }

        override fun onCharacteristicWrite(gatt: BluetoothGatt, characteristic: BluetoothGattCharacteristic, status: Int) {
            handler.post {
                l.busySince = 0L
                if (status != BluetoothGatt.GATT_SUCCESS) {
                    closeLink(l.device.address, centralOnly = true, expected = l)
                } else {
                    send(l)
                }
            }
        }
    }

    // ---------------- Moving chunks ----------------

    /** Sends the next waiting chunk on a link, if it isn't busy with one. */
    private fun send(l: Link) {
        if (!running || !l.ready || l.busySince != 0L) return
        val chunk = engine.btNextChunk(l.id) ?: return
        l.busySince = SystemClock.elapsedRealtime()
        val ok = if (l.central) {
            val g = l.gatt
            val rx = l.rx
            if (g == null || rx == null) {
                false
            } else if (Build.VERSION.SDK_INT >= 33) {
                g.writeCharacteristic(rx, chunk, BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT) == BluetoothStatusCodes.SUCCESS
            } else {
                @Suppress("DEPRECATION")
                rx.writeType = BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT
                @Suppress("DEPRECATION")
                rx.value = chunk
                @Suppress("DEPRECATION")
                g.writeCharacteristic(rx)
            }
        } else {
            val s = server
            val t = tx
            if (s == null || t == null) {
                false
            } else if (Build.VERSION.SDK_INT >= 33) {
                s.notifyCharacteristicChanged(l.device, t, false, chunk) == BluetoothStatusCodes.SUCCESS
            } else {
                @Suppress("DEPRECATION")
                t.value = chunk
                @Suppress("DEPRECATION")
                s.notifyCharacteristicChanged(l.device, t, false)
            }
        }
        if (!ok) {
            // The stack was busy. The chunk is lost, so drop the link; the
            // engine resends over another route or after reconnecting.
            closeLink(l.device.address, centralOnly = l.central, expected = l)
        }
    }

    /** Wakes links that have new chunks waiting, and unsticks stuck ones. */
    private val pump: Runnable = object : Runnable {
        override fun run() {
            if (!running) return
            val now = SystemClock.elapsedRealtime()
            for (l in byId.values.toList()) {
                if (l.busySince != 0L && now - l.busySince > STUCK_MS) {
                    closeLink(l.device.address, centralOnly = l.central, expected = l)
                }
            }
            for (id in engine.btBusyPeers()) byId[id]?.let { send(it) }
            handler.postDelayed(this, PUMP_MS)
        }
    }

    private fun closeLink(addr: String, centralOnly: Boolean, expected: Link? = null) {
        val l = links[addr] ?: run { dialing.remove(addr); return }
        if (expected != null && l !== expected) return
        if (centralOnly && !l.central) return
        links.remove(addr)
        byId.remove(l.id)
        dialing.remove(addr)
        lastSeenLink[addr] = SystemClock.elapsedRealtime()
        engine.btDisconnected(l.id)
        if (l.central) {
            try { l.gatt?.disconnect() } catch (_: Exception) {}
            try { l.gatt?.close() } catch (_: Exception) {}
        } else {
            try { server?.cancelConnection(l.device) } catch (_: Exception) {}
        }
    }
}
