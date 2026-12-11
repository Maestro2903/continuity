package com.continuity.app.vdm

import android.graphics.Rect
import android.os.IBinder
import android.util.Log

/**
 * Shizuku UserService running in uid 2000 (shell) with MANAGE_ACTIVITY_TASKS.
 * Resizes tasks in-place on VirtualDisplays via IActivityTaskManager.resizeTask.
 */
class TaskResizeUserService : ITaskResizeService.Stub() {
    companion object {
        private const val TAG = "TaskResizeUserService"
    }

    private val atm: Any? by lazy {
        try {
            val sm = Class.forName("android.os.ServiceManager")
            val binder = sm.getMethod("getService", String::class.java)
                .invoke(null, "activity_task") as? IBinder ?: return@lazy null
            val stub = Class.forName("android.app.IActivityTaskManager\$Stub")
            stub.getMethod("asInterface", IBinder::class.java).invoke(null, binder)
        } catch (e: Throwable) {
            Log.e(TAG, "Failed to get IActivityTaskManager", e)
            null
        }
    }

    private val wm: Any? by lazy {
        try {
            val sm = Class.forName("android.os.ServiceManager")
            val binder = sm.getMethod("getService", String::class.java)
                .invoke(null, "window") as? IBinder ?: return@lazy null
            val stub = Class.forName("android.view.IWindowManager\$Stub")
            stub.getMethod("asInterface", IBinder::class.java).invoke(null, binder)
        } catch (e: Throwable) {
            Log.e(TAG, "Failed to get IWindowManager", e)
            null
        }
    }

    override fun setDisplayFullscreen(displayId: Int): Boolean {
        val windowManager = wm ?: return false
        return try {
            windowManager.javaClass
                .getMethod("setWindowingMode", Int::class.javaPrimitiveType, Int::class.javaPrimitiveType)
                .invoke(windowManager, displayId, 1)
            Log.i(TAG, "setWindowingMode(display=$displayId, FULLSCREEN) ok")
            true
        } catch (e: Throwable) {
            val root = if (e is java.lang.reflect.InvocationTargetException) e.cause ?: e else e
            Log.w(TAG, "setDisplayFullscreen($displayId) failed: ${root.message}")
            false
        }
    }

    override fun resizeDisplayTask(displayId: Int, width: Int, height: Int): Boolean {
        val service = atm ?: return false
        val bounds = Rect(0, 0, width, height)
        return try {
            val taskIds = findTaskIdsOnDisplay(service, displayId, removeBlocked = true)
            if (taskIds.isEmpty()) {
                Log.w(TAG, "No tasks found on displayId=$displayId")
                return false
            }
            val setModeMethod = runCatching {
                service.javaClass.getMethod(
                    "setTaskWindowingMode",
                    Int::class.javaPrimitiveType,
                    Int::class.javaPrimitiveType,
                    Boolean::class.javaPrimitiveType
                )
            }.getOrNull()
            val resizeMethod = service.javaClass.getMethod(
                "resizeTask",
                Int::class.javaPrimitiveType,
                Rect::class.java,
                Int::class.javaPrimitiveType
            )
            var resizedAny = false
            for (tid in taskIds) {
                try {
                    runCatching { setModeMethod?.invoke(service, tid, 1, false) }
                    resizeMethod.invoke(service, tid, bounds, 0)
                    resizedAny = true
                    Log.i(TAG, "resizeTask(taskId=$tid, display=$displayId, $bounds) ok")
                } catch (e: Throwable) {
                    val root = if (e is java.lang.reflect.InvocationTargetException) e.cause ?: e else e
                    Log.w(TAG, "resizeTask(taskId=$tid) failed: ${root.message}")
                }
            }
            resizedAny
        } catch (e: Throwable) {
            val root = if (e is java.lang.reflect.InvocationTargetException) e.cause ?: e else e
            Log.e(TAG, "resizeDisplayTask($displayId) failed", root)
            false
        }
    }

    private fun findTaskIdsOnDisplay(service: Any, displayId: Int, removeBlocked: Boolean = false): List<Int> {
        val result = mutableListOf<Int>()
        try {
            val m = service.javaClass.getMethod(
                "getAllRootTaskInfosOnDisplay",
                Int::class.javaPrimitiveType
            )
            val removeTaskMethod = if (removeBlocked) {
                runCatching {
                    service.javaClass.getMethod("removeTask", Int::class.javaPrimitiveType)
                }.getOrNull()
            } else null
            val list = m.invoke(service, displayId) as? List<*>
            if (list != null) {
                for (info in list) {
                    if (info == null) continue
                    val topCn = runCatching {
                        info.javaClass.getField("topActivity").get(info) as? android.content.ComponentName
                    }.getOrNull()
                    val isBlocked = topCn != null && (
                        topCn.packageName == "android" ||
                            topCn.className.contains("BlockedApp", ignoreCase = true)
                        )
                    val childIds = runCatching {
                        info.javaClass.getField("childTaskIds").get(info) as? IntArray
                    }.getOrNull()
                    val tids = if (childIds != null && childIds.isNotEmpty()) {
                        childIds.filter { it > 0 }
                    } else {
                        val tid = runCatching {
                            info.javaClass.getField("taskId").getInt(info)
                        }.getOrDefault(-1)
                        if (tid > 0) listOf(tid) else emptyList()
                    }
                    if (isBlocked) {
                        if (removeTaskMethod != null) {
                            for (tid in tids) {
                                runCatching { removeTaskMethod.invoke(service, tid) }
                                    .onSuccess { Log.i(TAG, "Removed blocked taskId=$tid ($topCn) on display=$displayId") }
                            }
                        }
                        continue
                    }
                    result.addAll(tids)
                }
            }
        } catch (e: Throwable) {
            Log.w(TAG, "getAllRootTaskInfosOnDisplay($displayId) failed: ${e.message}")
        }
        return result.distinct()
    }

    override fun hasTasksOnDisplay(displayId: Int): Boolean {
        val service = atm ?: return true
        return try {
            val m = service.javaClass.getMethod(
                "getAllRootTaskInfosOnDisplay",
                Int::class.javaPrimitiveType
            )
            val list = m.invoke(service, displayId) as? List<*> ?: return false
            list.any { info ->
                if (info == null) return@any false
                // Ignore the system SecondaryDisplayLauncher (ACTIVITY_TYPE_HOME = 2).
                val activityType = runCatching {
                    info.javaClass.getMethod("getActivityType").invoke(info) as Int
                }.getOrElse {
                    runCatching { info.javaClass.getField("topActivityType").getInt(info) }.getOrDefault(1)
                }
                if (activityType == 2) return@any false
                val topPkg = runCatching {
                    (info.javaClass.getField("topActivity").get(info) as? android.content.ComponentName)?.packageName
                }.getOrNull()
                if (topPkg == "com.android.launcher3" || topPkg == "android") return@any false
                val visible = runCatching {
                    info.javaClass.getField("visible").getBoolean(info)
                }.getOrElse {
                    runCatching {
                        info.javaClass.getMethod("isVisible").invoke(info) as Boolean
                    }.getOrDefault(true)
                }
                val numActivities = runCatching {
                    info.javaClass.getField("numActivities").getInt(info)
                }.getOrDefault(0)
                visible && numActivities > 0
            }
        } catch (e: Throwable) {
            Log.w(TAG, "hasTasksOnDisplay($displayId) failed: ${e.message}")
            true
        }
    }

    @Volatile private var audioRunning = false
    private var activeAudioPolicy: Any? = null
    private var activeAudioRecord: android.media.AudioRecord? = null
    private var activeAudioManager: android.media.AudioManager? = null

    override fun startAudioCapture(uid: Int, sampleRate: Int, channels: Int): android.os.ParcelFileDescriptor? {
        stopAudioCapture()
        val ident = android.os.Binder.clearCallingIdentity()
        return try {
            val atCls = Class.forName("android.app.ActivityThread")
            val at = atCls.getMethod("currentActivityThread").invoke(null)
            val sysCtx = atCls.getMethod("getSystemContext").invoke(at) as android.content.Context
            val ctx = runCatching { sysCtx.createPackageContext("com.android.shell", 0) }.getOrDefault(sysCtx)
            val am = ctx.getSystemService(android.media.AudioManager::class.java)
                ?: return null

            val ruleCls = Class.forName("android.media.audiopolicy.AudioMixingRule")
            val ruleMatchUid = ruleCls.getField("RULE_MATCH_UID").getInt(null)
            val ruleBuilderCls = Class.forName("android.media.audiopolicy.AudioMixingRule\$Builder")
            val ruleBuilder = ruleBuilderCls.getConstructor().newInstance()
            ruleBuilderCls.getMethod(
                "addMixRule",
                Int::class.javaPrimitiveType,
                Any::class.java
            ).invoke(ruleBuilder, ruleMatchUid, Integer.valueOf(uid))
            val rule = ruleBuilderCls.getMethod("build").invoke(ruleBuilder)

            val chMask = if (channels == 1) {
                android.media.AudioFormat.CHANNEL_OUT_MONO
            } else {
                android.media.AudioFormat.CHANNEL_OUT_STEREO
            }
            val fmt = android.media.AudioFormat.Builder()
                .setSampleRate(sampleRate)
                .setEncoding(android.media.AudioFormat.ENCODING_PCM_16BIT)
                .setChannelMask(chMask)
                .build()

            val mixCls = Class.forName("android.media.audiopolicy.AudioMix")
            val routeLoopBack = mixCls.getField("ROUTE_FLAG_LOOP_BACK").getInt(null)
            val mixBuilderCls = Class.forName("android.media.audiopolicy.AudioMix\$Builder")
            val mixBuilder = mixBuilderCls.getConstructor(ruleCls).newInstance(rule)
            mixBuilderCls.getMethod("setFormat", android.media.AudioFormat::class.java).invoke(mixBuilder, fmt)
            mixBuilderCls.getMethod("setRouteFlags", Int::class.javaPrimitiveType).invoke(mixBuilder, routeLoopBack)
            val mix = mixBuilderCls.getMethod("build").invoke(mixBuilder)

            val policyBuilderCls = Class.forName("android.media.audiopolicy.AudioPolicy\$Builder")
            val policyBuilder = policyBuilderCls.getConstructor(android.content.Context::class.java).newInstance(ctx)
            runCatching {
                policyBuilderCls.getMethod("setLooper", android.os.Looper::class.java)
                    .invoke(policyBuilder, android.os.Looper.getMainLooper())
            }
            policyBuilderCls.getMethod("addMix", mixCls).invoke(policyBuilder, mix)
            val policy = policyBuilderCls.getMethod("build").invoke(policyBuilder)

            val regRes = am.javaClass.getMethod("registerAudioPolicy", Class.forName("android.media.audiopolicy.AudioPolicy"))
                .invoke(am, policy) as Int
            if (regRes != 0) {
                Log.w(TAG, "registerAudioPolicy(uid=$uid) failed: $regRes")
                return null
            }

            val sink = policy.javaClass.getMethod("createAudioRecordSink", mixCls)
                .invoke(policy, mix) as? android.media.AudioRecord
            val reg = runCatching { mixCls.getMethod("getRegistration").invoke(mix) as? String ?: "" }.getOrDefault("")
            val record = sink ?: run {
                if (reg.isEmpty()) {
                    Log.w(TAG, "createAudioRecordSink(uid=$uid) returned null and registration is empty")
                    stopAudioCapture()
                    return null
                }
                val attrBuilderCls = android.media.AudioAttributes.Builder::class.java
                val attrBuilder = android.media.AudioAttributes.Builder()
                attrBuilderCls.getMethod("setInternalCapturePreset", Int::class.javaPrimitiveType)
                    .invoke(attrBuilder, android.media.MediaRecorder.AudioSource.REMOTE_SUBMIX)
                attrBuilderCls.getMethod("addTag", String::class.java)
                    .invoke(attrBuilder, "addr=$reg")
                val attrs = attrBuilder.build()

                val chIn = if (channels == 1) android.media.AudioFormat.CHANNEL_IN_MONO else android.media.AudioFormat.CHANNEL_IN_STEREO
                val inFmt = android.media.AudioFormat.Builder()
                    .setSampleRate(sampleRate)
                    .setEncoding(android.media.AudioFormat.ENCODING_PCM_16BIT)
                    .setChannelMask(chIn)
                    .build()
                val minBuf = android.media.AudioRecord.getMinBufferSize(
                    sampleRate, chIn, android.media.AudioFormat.ENCODING_PCM_16BIT
                ).coerceAtLeast(8192)
                val recBuilder = android.media.AudioRecord.Builder()
                    .setAudioFormat(inFmt)
                    .setBufferSizeInBytes(minBuf)
                android.media.AudioRecord.Builder::class.java
                    .getMethod("setAudioAttributes", android.media.AudioAttributes::class.java)
                    .invoke(recBuilder, attrs)
                val rec = recBuilder.build()
                rec
            }
            val submixDev = if (reg.isNotEmpty()) {
                am.getDevices(android.media.AudioManager.GET_DEVICES_INPUTS).firstOrNull { dev ->
                    dev.type == android.media.AudioDeviceInfo.TYPE_REMOTE_SUBMIX && dev.address == reg
                }
            } else null
            if (submixDev != null) {
                record.setPreferredDevice(submixDev)
            }

            val pipe = android.os.ParcelFileDescriptor.createPipe()
            val readFd = pipe[0]
            val writeFd = pipe[1]

            activeAudioManager = am
            activeAudioPolicy = policy
            activeAudioRecord = record
            audioRunning = true
            record.startRecording()

            Thread({
                val out = android.os.ParcelFileDescriptor.AutoCloseOutputStream(writeFd)
                val buf = ByteArray(1920)
                try {
                    while (audioRunning) {
                        val n = record.read(buf, 0, buf.size)
                        if (n > 0) {
                            out.write(buf, 0, n)
                        } else if (n < 0) {
                            break
                        }
                    }
                } catch (_: Throwable) {
                } finally {
                    try { out.close() } catch (_: Throwable) {}
                    if (audioRunning) {
                        stopAudioCapture()
                    }
                }
            }, "ShizukuAudioCap-$uid").start()

            Log.i(
                TAG,
                "Started Shizuku AudioPolicy capture for uid=$uid reg='$reg' routedType=${record.routedDevice?.type} routedAddr='${record.routedDevice?.address}' recState=${record.recordingState}"
            )
            readFd
        } catch (e: Throwable) {
            val root = if (e is java.lang.reflect.InvocationTargetException) e.cause ?: e else e
            Log.e(TAG, "startAudioCapture(uid=$uid) failed", root)
            stopAudioCapture()
            null
        } finally {
            android.os.Binder.restoreCallingIdentity(ident)
        }
    }

    override fun stopAudioCapture() {
        val ident = android.os.Binder.clearCallingIdentity()
        try {
            audioRunning = false
        try {
            activeAudioRecord?.stop()
        } catch (_: Throwable) {
        }
        try {
            activeAudioRecord?.release()
        } catch (_: Throwable) {
        }
        activeAudioRecord = null
        val am = activeAudioManager
        val policy = activeAudioPolicy
        if (am != null && policy != null) {
            try {
                am.javaClass.getMethod("unregisterAudioPolicy", Class.forName("android.media.audiopolicy.AudioPolicy"))
                    .invoke(am, policy)
            } catch (_: Throwable) {
            }
        }
        activeAudioPolicy = null
        activeAudioManager = null
        } finally {
            android.os.Binder.restoreCallingIdentity(ident)
        }
    }

    override fun getShowImeWithHardKeyboard(): Int {
        return try {
            val atCls = Class.forName("android.app.ActivityThread")
            val at = atCls.getMethod("currentActivityThread").invoke(null)
            val sysCtx = atCls.getMethod("getSystemContext").invoke(at) as android.content.Context
            val ctx = runCatching { sysCtx.createPackageContext("com.android.shell", 0) }.getOrDefault(sysCtx)
            android.provider.Settings.Secure.getInt(ctx.contentResolver, "show_ime_with_hard_keyboard", 0)
        } catch (e: Throwable) {
            Log.w(TAG, "getShowImeWithHardKeyboard failed: ${e.message}")
            -1
        }
    }

    override fun setShowImeWithHardKeyboard(value: Int): Boolean {
        return try {
            val atCls = Class.forName("android.app.ActivityThread")
            val at = atCls.getMethod("currentActivityThread").invoke(null)
            val sysCtx = atCls.getMethod("getSystemContext").invoke(at) as android.content.Context
            val ctx = runCatching { sysCtx.createPackageContext("com.android.shell", 0) }.getOrDefault(sysCtx)
            android.provider.Settings.Secure.putInt(ctx.contentResolver, "show_ime_with_hard_keyboard", value)
        } catch (e: Throwable) {
            Log.w(TAG, "setShowImeWithHardKeyboard($value) failed: ${e.message}")
            false
        }
    }

    override fun focusDisplay(displayId: Int): Boolean {
        val service = atm ?: return false
        return try {
            val taskIds = findTaskIdsOnDisplay(service, displayId, removeBlocked = true)
            val tid = taskIds.firstOrNull() ?: return false
            service.javaClass.getMethod("setFocusedRootTask", Int::class.javaPrimitiveType)
                .invoke(service, tid)
            true
        } catch (e: Throwable) {
            Log.w(TAG, "focusDisplay($displayId) failed: ${e.message}")
            false
        }
    }

    @Volatile
    private var clipboardCallback: IClipboardCallback? = null
    @Volatile
    private var clipListenerRegistered = false

    private val iclipboard: Any? by lazy {
        try {
            val sm = Class.forName("android.os.ServiceManager")
            val binder = sm.getMethod("getService", String::class.java)
                .invoke(null, "clipboard") as? IBinder ?: return@lazy null
            val stub = Class.forName("android.content.IClipboard\$Stub")
            stub.getMethod("asInterface", IBinder::class.java).invoke(null, binder)
        } catch (e: Throwable) {
            Log.e(TAG, "Failed to get IClipboard", e)
            null
        }
    }

    private fun buildClipboardArgs(
        params: Array<Class<*>>,
        clip: android.content.ClipData? = null,
        listenerProxy: Any? = null
    ): Array<Any?> {
        var strIdx = 0
        return Array(params.size) { idx ->
            val p = params[idx]
            when {
                clip != null && p == android.content.ClipData::class.java -> clip
                listenerProxy != null && p.isInstance(listenerProxy) -> listenerProxy
                p == String::class.java -> {
                    strIdx++
                    if (strIdx == 1) "com.android.shell" else null
                }
                p == Int::class.javaPrimitiveType || p == Int::class.java -> 0
                p == Boolean::class.javaPrimitiveType || p == Boolean::class.java -> false
                else -> null
            }
        }
    }

    private fun shellContext(): android.content.Context? {
        return try {
            val atCls = Class.forName("android.app.ActivityThread")
            val at = atCls.getMethod("currentActivityThread").invoke(null)
            val sysCtx = atCls.getMethod("getSystemContext").invoke(at) as android.content.Context
            try {
                sysCtx.createPackageContext("com.android.shell", android.content.Context.CONTEXT_IGNORE_SECURITY)
            } catch (e: Throwable) {
                Log.w(TAG, "createPackageContext(com.android.shell) failed: ${e.message}")
                sysCtx
            }
        } catch (e: Throwable) {
            Log.w(TAG, "shellContext failed: ${e.message}")
            null
        }
    }

    override fun getClipboardPayload(): android.os.Bundle? {
        val svc = iclipboard ?: return null
        val ident = android.os.Binder.clearCallingIdentity()
        return try {
            val m = svc.javaClass.methods.firstOrNull { it.name == "getPrimaryClip" } ?: return null
            val args = buildClipboardArgs(m.parameterTypes)
            val clip = m.invoke(svc, *args) as? android.content.ClipData ?: return null
            if (clip.itemCount <= 0) return null
            val item = clip.getItemAt(0)
            val uri = item.uri
            val uriMime = clip.description.filterMimeTypes("image/*")?.firstOrNull()
                ?.takeIf { !it.contains('*') }
                ?: if (uri != null) "image/png" else null

            val out = android.os.Bundle()
            if (uri != null && clip.description.hasMimeType("image/*") && uriMime != null) {
                val pipe = android.os.ParcelFileDescriptor.createPipe()
                val readFd = pipe[0]
                val writeFd = pipe[1]
                Thread({
                    try {
                        val proc = ProcessBuilder("content", "read", "--user", "0", "--uri", uri.toString())
                            .redirectErrorStream(false)
                            .start()
                        proc.inputStream.use { input ->
                            android.os.ParcelFileDescriptor.AutoCloseOutputStream(writeFd).use { output ->
                                val buf = ByteArray(64 * 1024)
                                var total = 0
                                while (total < 16 * 1024 * 1024) {
                                    val n = input.read(buf)
                                    if (n <= 0) break
                                    output.write(buf, 0, n)
                                    total += n
                                }
                            }
                        }
                        proc.waitFor()
                    } catch (e: Throwable) {
                        Log.w(TAG, "Image pipe stream failed: ${e.message}")
                        runCatching { writeFd.close() }
                    }
                }, "clip-img-pipe").start()
                out.putString("mime", uriMime)
                out.putParcelable("fd", readFd)
                return out
            }

            val html = item.htmlText?.takeIf { it.isNotBlank() }
            val txt = item.text?.toString()
                ?: uri?.takeIf { it.scheme == "http" || it.scheme == "https" }?.toString()
                ?: ""
            if (txt.isEmpty() && html.isNullOrEmpty()) return null
            out.putString("mime", if (!html.isNullOrEmpty()) "text/html" else "text/plain")
            out.putString("text", if (txt.length > 1_000_000) txt.substring(0, 1_000_000) else txt)
            if (!html.isNullOrEmpty()) {
                out.putString("html", if (html.length > 1_000_000) html.substring(0, 1_000_000) else html)
            }
            out
        } catch (e: Throwable) {
            val root = if (e is java.lang.reflect.InvocationTargetException) e.cause ?: e else e
            Log.w(TAG, "getClipboardPayload failed: ${root.message}")
            null
        } finally {
            android.os.Binder.restoreCallingIdentity(ident)
        }
    }

    override fun setClipboardClip(
        mimeType: String?,
        text: String?,
        htmlText: String?,
        uriString: String?
    ): Boolean {
        val svc = iclipboard ?: return false
        val mime = mimeType ?: "text/plain"
        val ident = android.os.Binder.clearCallingIdentity()
        return try {
            val clip = when {
                mime.startsWith("image/") && !uriString.isNullOrEmpty() -> {
                    android.content.ClipData(
                        android.content.ClipDescription("Continuity", arrayOf(mime)),
                        android.content.ClipData.Item(android.net.Uri.parse(uriString))
                    )
                }
                mime == "text/html" && !htmlText.isNullOrEmpty() -> {
                    android.content.ClipData.newHtmlText("Continuity", text ?: "", htmlText)
                }
                else -> {
                    android.content.ClipData.newPlainText("Continuity", text ?: "")
                }
            }
            val m = svc.javaClass.methods.firstOrNull { it.name == "setPrimaryClip" } ?: return false
            val args = buildClipboardArgs(m.parameterTypes, clip = clip)
            m.invoke(svc, *args)
            Log.i(TAG, "setClipboardClip ok (mime=$mime, params=${m.parameterCount})")
            true
        } catch (e: Throwable) {
            val root = if (e is java.lang.reflect.InvocationTargetException) e.cause ?: e else e
            Log.w(TAG, "setClipboardClip failed: ${root.message}")
            false
        } finally {
            android.os.Binder.restoreCallingIdentity(ident)
        }
    }

    override fun registerClipboardCallback(callback: IClipboardCallback?) {
        clipboardCallback = callback
        if (callback == null || clipListenerRegistered) return
        val svc = iclipboard ?: return
        val ident = android.os.Binder.clearCallingIdentity()
        try {
            val ifaceName = "android.content.IOnPrimaryClipChangedListener"
            val listenerClass = Class.forName(ifaceName)
            val binder = object : android.os.Binder() {
                init {
                    attachInterface({ this }, ifaceName)
                }

                override fun onTransact(
                    code: Int,
                    data: android.os.Parcel,
                    reply: android.os.Parcel?,
                    flags: Int
                ): Boolean {
                    if (code == FIRST_CALL_TRANSACTION) {
                        data.enforceInterface(ifaceName)
                        runCatching { clipboardCallback?.onClipboardChanged() }
                        return true
                    }
                    return super.onTransact(code, data, reply, flags)
                }
            }
            val proxy = java.lang.reflect.Proxy.newProxyInstance(
                listenerClass.classLoader,
                arrayOf(listenerClass)
            ) { p, method, args ->
                when (method.name) {
                    "asBinder" -> binder
                    "equals" -> p === args?.firstOrNull()
                    "hashCode" -> System.identityHashCode(p)
                    "toString" -> "IOnPrimaryClipChangedListenerProxy"
                    else -> null
                }
            }
            val m = svc.javaClass.methods.firstOrNull { it.name == "addPrimaryClipChangedListener" }
                ?: return
            val args = when (m.parameterCount) {
                4 -> arrayOf<Any?>(proxy, "com.android.shell", null, 0)
                5 -> arrayOf<Any?>(proxy, "com.android.shell", null, 0, 0)
                3 -> arrayOf<Any?>(proxy, "com.android.shell", 0)
                else -> return
            }
            m.invoke(svc, *args)
            clipListenerRegistered = true
            Log.i(TAG, "Registered IClipboard primary clip listener (uid=2000, params=${m.parameterCount})")
        } catch (e: Throwable) {
            val root = if (e is java.lang.reflect.InvocationTargetException) e.cause ?: e else e
            Log.w(TAG, "registerClipboardCallback failed: ${root.message}")
        } finally {
            android.os.Binder.restoreCallingIdentity(ident)
        }
    }

    override fun handleFsRequest(reqBytes: ByteArray): ByteArray =
        RemoteFsHandler.handle(reqBytes)

    override fun openFsSocket(): android.os.ParcelFileDescriptor? {
        val pair = android.os.ParcelFileDescriptor.createSocketPair()
        RemoteFsHandler.serveSocket(pair[0])
        return pair[1]
    }

    override fun getWifiSsid(): String {
        return try {
            val proc = ProcessBuilder("cmd", "wifi", "status")
                .redirectErrorStream(true)
                .start()
            val out = proc.inputStream.bufferedReader().use { it.readText() }
            proc.waitFor()
            val connectedRegex = Regex("""Wifi is connected to "([^"]+)"""")
            val ssidRegex = Regex("""WifiInfo:\s+SSID:\s+"([^"]+)"""")
            connectedRegex.find(out)?.groupValues?.getOrNull(1)
                ?: ssidRegex.find(out)?.groupValues?.getOrNull(1)
                ?: ""
        } catch (_: Throwable) {
            ""
        }
    }

    override fun registerClientDeath(clientToken: IBinder?) {
        if (clientToken == null) return
        try {
            clientToken.linkToDeath({
                Log.w(TAG, "Client app died; releasing AudioPolicy and exiting")
                stopAudioCapture()
                System.exit(0)
            }, 0)
        } catch (_: Throwable) {
            stopAudioCapture()
            System.exit(0)
        }
    }

    override fun destroy() {
        stopAudioCapture()
        System.exit(0)
    }
}
