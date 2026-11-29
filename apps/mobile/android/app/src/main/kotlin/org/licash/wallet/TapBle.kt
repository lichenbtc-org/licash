package org.licash.wallet

import android.Manifest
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
import android.bluetooth.le.AdvertiseCallback
import android.bluetooth.le.AdvertiseData
import android.bluetooth.le.AdvertiseSettings
import android.bluetooth.le.ScanCallback
import android.bluetooth.le.ScanFilter
import android.bluetooth.le.ScanResult
import android.bluetooth.le.ScanSettings
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.os.ParcelUuid
import androidx.core.content.ContextCompat
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.coroutines.resume
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.launch
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withTimeoutOrNull

/*
 * Handing a payment over by Bluetooth LE (Tap.kt says what and why):
 * the payee's phone offers a GATT service named by its session, unbonded,
 * no pairing asked; the payer's writes the sealed payment to it in frames,
 * then waits for the payee's answer, notified. Android 12 and later only,
 * whose Bluetooth permissions need no location.
 */

/** Where payments are written, and the payee's answers notified. */
private val HANDED: UUID = UUID.fromString("6c696361-7368-0001-0000-000000000001")

/** The descriptor turning notifications on. */
private val CCCD: UUID = UUID.fromString("00002902-0000-1000-8000-00805f9b34fb")

/** How long the payer tries, from looking for the payee's phone to its answer. */
private const val DELIVER_MS = 15_000L

/** What the payer asks of each packet; the payee's phone may give less. */
private const val MTU = 517

/** The Bluetooth permissions tapping to pay asks for, as the payee's phone or the payer's. */
fun tapPermissions(): Array<String> =
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) {
        emptyArray()
    } else {
        arrayOf(
            Manifest.permission.BLUETOOTH_SCAN,
            Manifest.permission.BLUETOOTH_ADVERTISE,
            Manifest.permission.BLUETOOTH_CONNECT,
        )
    }

/** Whether this phone hands payments over by Bluetooth now: Android 12 or later, on, permitted. */
fun bleReady(context: Context): Boolean {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) return false
    val adapter = context.getSystemService(BluetoothManager::class.java)?.adapter ?: return false
    val permitted = tapPermissions().all {
        ContextCompat.checkSelfPermission(context, it) == PackageManager.PERMISSION_GRANTED
    }
    return permitted && runCatching { adapter.isEnabled }.getOrDefault(false)
}

/**
 * The payee's side of `session`: offered until [stop], each payment
 * opened handed to `take`, which says how it went ([TapStatus]); answered
 * with that, proved; `done` once one is delivered. Junk, or a payment not
 * sealed for it, drops that connection only.
 */
@SuppressLint("MissingPermission")
class TapServer(
    private val context: Context,
    private val session: TapSession,
    private val scope: CoroutineScope,
    private val take: suspend (String) -> Int,
    private val done: (Int) -> Unit,
) {
    private val adapter: BluetoothAdapter? = context.getSystemService(BluetoothManager::class.java)?.adapter
    private var server: BluetoothGattServer? = null
    private val assemblies = ConcurrentHashMap<String, TapAssembly>()
    private val stopped = AtomicBoolean(false)
    private val handed = BluetoothGattCharacteristic(
        HANDED,
        BluetoothGattCharacteristic.PROPERTY_WRITE or BluetoothGattCharacteristic.PROPERTY_NOTIFY,
        BluetoothGattCharacteristic.PERMISSION_WRITE,
    ).apply {
        addDescriptor(
            BluetoothGattDescriptor(CCCD, BluetoothGattDescriptor.PERMISSION_READ or BluetoothGattDescriptor.PERMISSION_WRITE),
        )
    }
    private val advertising = object : AdvertiseCallback() {
        override fun onStartFailure(errorCode: Int) = AppLog.info("tap: not offered by Bluetooth ($errorCode)")
    }

    private val callback = object : BluetoothGattServerCallback() {
        override fun onServiceAdded(status: Int, service: BluetoothGattService) {
            if (status != BluetoothGatt.GATT_SUCCESS || stopped.get()) return
            val settings = AdvertiseSettings.Builder()
                .setAdvertiseMode(AdvertiseSettings.ADVERTISE_MODE_LOW_LATENCY)
                .setTxPowerLevel(AdvertiseSettings.ADVERTISE_TX_POWER_MEDIUM)
                .setConnectable(true)
                .build()
            // The session's service alone: 21 of the 31 bytes there are.
            val data = AdvertiseData.Builder()
                .addServiceUuid(ParcelUuid(session.service))
                .setIncludeDeviceName(false)
                .setIncludeTxPowerLevel(false)
                .build()
            runCatching { adapter?.bluetoothLeAdvertiser?.startAdvertising(settings, data, advertising) }
                .onFailure { AppLog.warn("tap: offering by Bluetooth", it) }
        }

        override fun onConnectionStateChange(device: BluetoothDevice, status: Int, newState: Int) {
            if (newState == BluetoothProfile.STATE_DISCONNECTED) assemblies.remove(device.address)
        }

        override fun onDescriptorWriteRequest(
            device: BluetoothDevice,
            requestId: Int,
            descriptor: BluetoothGattDescriptor,
            preparedWrite: Boolean,
            responseNeeded: Boolean,
            offset: Int,
            value: ByteArray?,
        ) {
            if (responseNeeded) server?.sendResponse(device, requestId, BluetoothGatt.GATT_SUCCESS, 0, null)
        }

        override fun onCharacteristicWriteRequest(
            device: BluetoothDevice,
            requestId: Int,
            characteristic: BluetoothGattCharacteristic,
            preparedWrite: Boolean,
            responseNeeded: Boolean,
            offset: Int,
            value: ByteArray?,
        ) {
            val server = server ?: return
            // Answered at once, whatever comes of it: never held while a payment is taken.
            val plain = !preparedWrite && offset == 0 && characteristic.uuid == HANDED && value != null
            val answer = if (plain) BluetoothGatt.GATT_SUCCESS else BluetoothGatt.GATT_REQUEST_NOT_SUPPORTED
            if (responseNeeded) server.sendResponse(device, requestId, answer, 0, null)
            if (!plain) return
            val blob = try {
                assemblies.getOrPut(device.address) { TapAssembly() }.add(value!!)
            } catch (e: IllegalArgumentException) {
                drop(device)
                return
            } ?: return
            assemblies.remove(device.address)
            val json = tapOpen(session, blob) ?: return drop(device)
            scope.launch {
                val status = take(json)
                answer(device, tapAck(session, status, blob))
                if (TapStatus.delivered(status)) done(status)
            }
        }
    }

    /** Offer it: the service, then once added, advertised. */
    fun start() {
        val manager = context.getSystemService(BluetoothManager::class.java) ?: return
        runCatching {
            server = manager.openGattServer(context, callback)?.apply {
                addService(
                    BluetoothGattService(session.service, BluetoothGattService.SERVICE_TYPE_PRIMARY)
                        .apply { addCharacteristic(handed) },
                )
            }
        }.onFailure { AppLog.warn("tap: a Bluetooth service", it) }
    }

    /** Offered no more. */
    fun stop() {
        if (stopped.getAndSet(true)) return
        runCatching { adapter?.bluetoothLeAdvertiser?.stopAdvertising(advertising) }
        runCatching { server?.close() }
        server = null
    }

    private fun drop(device: BluetoothDevice) {
        assemblies.remove(device.address)
        runCatching { server?.cancelConnection(device) }
    }

    @Suppress("DEPRECATION")
    private fun answer(device: BluetoothDevice, ack: ByteArray) {
        val server = server ?: return
        runCatching {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                server.notifyCharacteristicChanged(device, handed, false, ack)
            } else {
                handed.value = ack
                server.notifyCharacteristicChanged(device, handed, false)
            }
        }.onFailure { AppLog.warn("tap: answering", it) }
    }
}

/** What the payer's connection to the payee's phone says, one at a time. */
private sealed interface Said {
    data class Mtu(val mtu: Int) : Said
    data class Found(val ok: Boolean) : Said
    data class Written(val ok: Boolean) : Said
    class Answer(val ack: ByteArray) : Said
    data object Gone : Said
}

/**
 * The payer's side: `blob`, sealed for `session` ([tapSeal]), handed to
 * the payee's phone; what it answered, proved, or none in [DELIVER_MS].
 */
@SuppressLint("MissingPermission")
suspend fun tapDeliver(context: Context, session: TapSession, blob: ByteArray): Int? = runCatching {
    withTimeoutOrNull(DELIVER_MS) {
        val adapter = context.getSystemService(BluetoothManager::class.java)?.adapter ?: return@withTimeoutOrNull null
        if (!adapter.isEnabled) return@withTimeoutOrNull null
        val device = payee(adapter, session) ?: return@withTimeoutOrNull null
        val said = Channel<Said>(Channel.UNLIMITED)
        val callback = object : BluetoothGattCallback() {
            override fun onConnectionStateChange(gatt: BluetoothGatt, status: Int, newState: Int) {
                if (newState == BluetoothProfile.STATE_CONNECTED) gatt.requestMtu(MTU) else said.trySend(Said.Gone)
            }

            override fun onMtuChanged(gatt: BluetoothGatt, mtu: Int, status: Int) {
                said.trySend(Said.Mtu(if (status == BluetoothGatt.GATT_SUCCESS) mtu else 23))
                gatt.discoverServices()
            }

            override fun onServicesDiscovered(gatt: BluetoothGatt, status: Int) {
                said.trySend(Said.Found(status == BluetoothGatt.GATT_SUCCESS))
            }

            override fun onDescriptorWrite(gatt: BluetoothGatt, descriptor: BluetoothGattDescriptor, status: Int) {
                said.trySend(Said.Written(status == BluetoothGatt.GATT_SUCCESS))
            }

            override fun onCharacteristicWrite(gatt: BluetoothGatt, c: BluetoothGattCharacteristic, status: Int) {
                said.trySend(Said.Written(status == BluetoothGatt.GATT_SUCCESS))
            }

            override fun onCharacteristicChanged(gatt: BluetoothGatt, c: BluetoothGattCharacteristic, value: ByteArray) {
                said.trySend(Said.Answer(value))
            }

            @Deprecated("Before Android 13")
            @Suppress("DEPRECATION")
            override fun onCharacteristicChanged(gatt: BluetoothGatt, c: BluetoothGattCharacteristic) {
                said.trySend(Said.Answer(c.value ?: ByteArray(0)))
            }
        }
        val gatt = device.connectGatt(context, false, callback, BluetoothDevice.TRANSPORT_LE)
        try {
            suspend fun <T : Said> next(kind: Class<T>): T? {
                while (true) {
                    val it = said.receive()
                    if (it is Said.Gone) return null
                    if (kind.isInstance(it)) return kind.cast(it)
                }
            }
            val mtu = next(Said.Mtu::class.java)?.mtu ?: return@withTimeoutOrNull null
            if (next(Said.Found::class.java)?.ok != true) return@withTimeoutOrNull null
            val handed = gatt.getService(session.service)?.getCharacteristic(HANDED) ?: return@withTimeoutOrNull null
            gatt.setCharacteristicNotification(handed, true)
            val notify = handed.getDescriptor(CCCD) ?: return@withTimeoutOrNull null
            write(gatt, notify, BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE)
            if (next(Said.Written::class.java)?.ok != true) return@withTimeoutOrNull null
            for (frame in tapFrames(blob, maxOf(20, mtu - 3))) {
                write(gatt, handed, frame)
                if (next(Said.Written::class.java)?.ok != true) return@withTimeoutOrNull null
            }
            next(Said.Answer::class.java)?.let { tapAcked(session, it.ack, blob) }
        } finally {
            runCatching { gatt.disconnect() }
            runCatching { gatt.close() }
        }
    }
}.onFailure { AppLog.warn("tap: handing over by Bluetooth", it) }.getOrNull()

/** The payee's phone offering `session`, as soon as one is heard. */
@SuppressLint("MissingPermission")
private suspend fun payee(adapter: BluetoothAdapter, session: TapSession): BluetoothDevice? {
    val scanner = adapter.bluetoothLeScanner ?: return null
    return suspendCancellableCoroutine { found ->
        val once = AtomicBoolean(false)
        val callback = object : ScanCallback() {
            override fun onScanResult(callbackType: Int, result: ScanResult) {
                if (once.getAndSet(true)) return
                runCatching { scanner.stopScan(this) }
                found.resume(result.device)
            }

            override fun onScanFailed(errorCode: Int) {
                if (once.getAndSet(true)) return
                AppLog.info("tap: no Bluetooth scan ($errorCode)")
                found.resume(null)
            }
        }
        val filter = ScanFilter.Builder().setServiceUuid(ParcelUuid(session.service)).build()
        val settings = ScanSettings.Builder().setScanMode(ScanSettings.SCAN_MODE_LOW_LATENCY).build()
        scanner.startScan(listOf(filter), settings, callback)
        found.invokeOnCancellation { runCatching { scanner.stopScan(callback) } }
    }
}

@Suppress("DEPRECATION")
@SuppressLint("MissingPermission")
private fun write(gatt: BluetoothGatt, descriptor: BluetoothGattDescriptor, value: ByteArray) {
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        gatt.writeDescriptor(descriptor, value)
    } else {
        descriptor.value = value
        gatt.writeDescriptor(descriptor)
    }
}

@Suppress("DEPRECATION")
@SuppressLint("MissingPermission")
private fun write(gatt: BluetoothGatt, characteristic: BluetoothGattCharacteristic, value: ByteArray) {
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        gatt.writeCharacteristic(characteristic, value, BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT)
    } else {
        characteristic.writeType = BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT
        characteristic.value = value
        gatt.writeCharacteristic(characteristic)
    }
}
