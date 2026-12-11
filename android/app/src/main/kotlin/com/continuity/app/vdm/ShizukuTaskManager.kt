package com.continuity.app.vdm

import android.content.ComponentName
import android.content.Context
import android.content.ServiceConnection
import android.content.pm.PackageManager
import android.os.IBinder
import android.util.Log
import rikka.shizuku.Shizuku
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

object ShizukuTaskManager {
    private const val TAG = "ShizukuTaskManager"
    private const val REQ_CODE = 2001

    @Volatile
    private var service: ITaskResizeService? = null
    @Volatile
    private var initialized = false
    @Volatile
    private var packageName: String = "com.continuity.app"
    private val clientDeathToken = android.os.Binder()

    data class ClipPayload(
        val mimeType: String,
        val text: String,
        val htmlText: String,
        val data: ByteArray
    )

    var onStatusChanged: (() -> Unit)? = null
    @Volatile
    private var clipboardListener: (() -> Unit)? = null
    private val clipboardBinderCallback = object : IClipboardCallback.Stub() {
        override fun onClipboardChanged() {
            clipboardListener?.invoke()
        }
    }

    private val userServiceArgs by lazy {
        Shizuku.UserServiceArgs(
            ComponentName(packageName, TaskResizeUserService::class.java.name)
        )
            .daemon(false)
            .processNameSuffix("task_resize")
            .debuggable(true)
            .version(1)
    }

    private val serviceConnection = object : ServiceConnection {
        override fun onServiceConnected(name: ComponentName?, binder: IBinder?) {
            service = if (binder != null && binder.pingBinder()) {
                ITaskResizeService.Stub.asInterface(binder).also { svc ->
                    runCatching { svc.registerClientDeath(clientDeathToken) }
                    if (clipboardListener != null) {
                        runCatching { svc.registerClipboardCallback(clipboardBinderCallback) }
                    }
                }
            } else {
                null
            }
            Log.i(TAG, "TaskResizeUserService connected=${service != null}")
            onStatusChanged?.invoke()
        }

        override fun onServiceDisconnected(name: ComponentName?) {
            service = null
            Log.i(TAG, "TaskResizeUserService disconnected")
            onStatusChanged?.invoke()
        }
    }

    private val binderReceivedListener = Shizuku.OnBinderReceivedListener {
        Log.i(TAG, "Shizuku binder received")
        if (hasPermission()) {
            bindUserService()
        }
        onStatusChanged?.invoke()
    }

    private val binderDeadListener = Shizuku.OnBinderDeadListener {
        Log.w(TAG, "Shizuku binder dead")
        service = null
        onStatusChanged?.invoke()
    }

    private val permissionListener = Shizuku.OnRequestPermissionResultListener { requestCode, grantResult ->
        if (requestCode == REQ_CODE && grantResult == PackageManager.PERMISSION_GRANTED) {
            Log.i(TAG, "Shizuku permission granted")
            bindUserService()
        }
        onStatusChanged?.invoke()
    }

    @Synchronized
    fun init(context: Context) {
        packageName = context.packageName
        if (initialized) return
        initialized = true
        Shizuku.addBinderReceivedListenerSticky(binderReceivedListener)
        Shizuku.addBinderDeadListener(binderDeadListener)
        Shizuku.addRequestPermissionResultListener(permissionListener)
    }

    fun isBinderAlive(): Boolean = runCatching { Shizuku.pingBinder() }.getOrDefault(false)

    fun hasPermission(): Boolean {
        if (!isBinderAlive()) return false
        return runCatching {
            !Shizuku.isPreV11() && Shizuku.checkSelfPermission() == PackageManager.PERMISSION_GRANTED
        }.getOrDefault(false)
    }

    fun requestPermissionIfNeeded() {
        if (!isBinderAlive()) return
        if (!hasPermission()) {
            runCatching { Shizuku.requestPermission(REQ_CODE) }
        } else {
            bindUserService()
        }
    }

    fun statusString(): String {
        return when {
            !isBinderAlive() -> "NOT RUNNING"
            !hasPermission() -> "PERMISSION NEEDED"
            service != null -> "CONNECTED"
            else -> "READY (BINDING)"
        }
    }

    private fun bindUserService() {
        if (!hasPermission()) return
        if (service?.asBinder()?.isBinderAlive == true) return
        runCatching {
            Shizuku.bindUserService(userServiceArgs, serviceConnection)
        }.onFailure {
            Log.w(TAG, "bindUserService failed: ${it.message}")
        }
    }

    fun setDisplayFullscreen(displayId: Int): Boolean {
        if (!hasPermission()) return false
        val svc = getOrBindService() ?: return false
        return try {
            svc.setDisplayFullscreen(displayId)
        } catch (e: Throwable) {
            Log.w(TAG, "setDisplayFullscreen IPC failed: ${e.message}")
            service = null
            false
        }
    }

    private fun getOrBindService(): ITaskResizeService? {
        var svc = service
        if (svc == null || !svc.asBinder().isBinderAlive) {
            val latch = CountDownLatch(1)
            val prev = onStatusChanged
            onStatusChanged = {
                prev?.invoke()
                if (service != null) latch.countDown()
            }
            bindUserService()
            latch.await(1500, TimeUnit.MILLISECONDS)
            onStatusChanged = prev
            svc = service
        }
        return svc
    }

    fun hasTasksOnDisplay(displayId: Int): Boolean {
        if (!hasPermission()) return true
        val svc = getOrBindService() ?: return true
        return try {
            svc.hasTasksOnDisplay(displayId)
        } catch (e: Throwable) {
            Log.w(TAG, "hasTasksOnDisplay IPC failed: ${e.message}")
            service = null
            true
        }
    }

    fun startAudioCapture(uid: Int, sampleRate: Int = 48000, channels: Int = 2): android.os.ParcelFileDescriptor? {
        if (!hasPermission()) return null
        val svc = getOrBindService() ?: return null
        return try {
            svc.startAudioCapture(uid, sampleRate, channels)
        } catch (e: Throwable) {
            Log.w(TAG, "startAudioCapture IPC failed: ${e.message}")
            service = null
            null
        }
    }

    fun stopAudioCapture() {
        val svc = service ?: return
        try {
            svc.stopAudioCapture()
        } catch (_: Throwable) {
        }
    }

    fun getShowImeWithHardKeyboard(): Int {
        if (!hasPermission()) return -1
        val svc = getOrBindService() ?: return -1
        return try {
            svc.getShowImeWithHardKeyboard()
        } catch (_: Throwable) {
            -1
        }
    }

    fun setShowImeWithHardKeyboard(value: Int): Boolean {
        if (!hasPermission()) return false
        val svc = getOrBindService() ?: return false
        return try {
            svc.setShowImeWithHardKeyboard(value)
        } catch (_: Throwable) {
            false
        }
    }

    fun focusDisplay(displayId: Int): Boolean {
        if (!hasPermission()) return false
        val svc = getOrBindService() ?: return false
        return try {
            svc.focusDisplay(displayId)
        } catch (_: Throwable) {
            false
        }
    }

    fun resizeDisplayTask(displayId: Int, width: Int, height: Int): Boolean {
        if (!hasPermission()) return false
        val svc = getOrBindService() ?: return false
        return try {
            svc.resizeDisplayTask(displayId, width, height)
        } catch (e: Throwable) {
            Log.w(TAG, "resizeDisplayTask IPC failed: ${e.message}")
            service = null
            false
        }
    }

    fun setClipboardObserver(listener: (() -> Unit)?) {
        clipboardListener = listener
        if (listener != null && hasPermission()) {
            val svc = service ?: getOrBindService()
            runCatching { svc?.registerClipboardCallback(clipboardBinderCallback) }
        }
    }

    fun getClipboardPayload(): ClipPayload? {
        if (!hasPermission()) return null
        val svc = getOrBindService() ?: return null
        return try {
            val bundle = svc.getClipboardPayload() ?: return null
            val mime = bundle.getString("mime") ?: return null
            val text = bundle.getString("text") ?: ""
            val html = bundle.getString("html") ?: ""
            @Suppress("DEPRECATION")
            val fd = bundle.getParcelable<android.os.ParcelFileDescriptor>("fd")
            val data = if (fd != null) {
                android.os.ParcelFileDescriptor.AutoCloseInputStream(fd).use { it.readBytes() }
            } else {
                ByteArray(0)
            }
            ClipPayload(mime, text, html, data)
        } catch (e: Throwable) {
            Log.w(TAG, "getClipboardPayload IPC failed: ${e.message}")
            null
        }
    }

    fun setClipboardClip(
        mimeType: String,
        text: String?,
        htmlText: String?,
        uriString: String?
    ): Boolean {
        if (!hasPermission()) {
            Log.w(TAG, "setClipboardClip: no Shizuku permission")
            return false
        }
        val svc = getOrBindService() ?: run {
            Log.w(TAG, "setClipboardClip: TaskResizeUserService not bound")
            return false
        }
        return try {
            svc.setClipboardClip(mimeType, text, htmlText, uriString)
        } catch (e: Throwable) {
            Log.w(TAG, "setClipboardClip IPC failed: ${e.message}")
            false
        }
    }

    private var fsPfd: android.os.ParcelFileDescriptor? = null
    private var fsIn: java.io.DataInputStream? = null
    private var fsOut: java.io.DataOutputStream? = null
    private val fsLock = Any()

    fun handleFsRequest(reqBytes: ByteArray): ByteArray? {
        if (!hasPermission()) return null
        val svc = getOrBindService() ?: return null
        synchronized(fsLock) {
            for (attempt in 0..1) {
                try {
                    if (fsPfd == null) {
                        val pfd = svc.openFsSocket() ?: return null
                        fsPfd = pfd
                        fsIn = java.io.DataInputStream(java.io.BufferedInputStream(java.io.FileInputStream(pfd.fileDescriptor)))
                        fsOut = java.io.DataOutputStream(java.io.BufferedOutputStream(java.io.FileOutputStream(pfd.fileDescriptor)))
                    }
                    val out = fsOut!!
                    val inp = fsIn!!
                    out.writeInt(reqBytes.size)
                    out.write(reqBytes)
                    out.flush()
                    val respLen = inp.readInt()
                    if (respLen < 0 || respLen > 8 * 1024 * 1024) {
                        throw java.io.IOException("Invalid FS response len: $respLen")
                    }
                    val resp = ByteArray(respLen)
                    if (respLen > 0) inp.readFully(resp)
                    return resp
                } catch (e: Throwable) {
                    Log.w(TAG, "FS socket attempt $attempt failed: ${e.message}")
                    runCatching { fsPfd?.close() }
                    fsPfd = null
                    fsIn = null
                    fsOut = null
                }
            }
            return null
        }
    }

    fun getWifiSsid(): String {
        if (!hasPermission()) return ""
        val svc = getOrBindService() ?: return ""
        return runCatching { svc.getWifiSsid().orEmpty() }.getOrDefault("")
    }
}
