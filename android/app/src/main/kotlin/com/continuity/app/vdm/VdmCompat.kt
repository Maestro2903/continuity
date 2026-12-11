package com.continuity.app.vdm

import android.companion.virtual.VirtualDeviceManager
import android.content.Context
import android.hardware.display.DisplayManager
import android.hardware.display.VirtualDisplay
import android.hardware.display.VirtualDisplayConfig
import android.os.Handler
import android.view.Surface
import java.util.concurrent.Executor
import java.util.function.IntConsumer

/**
 * Reflection wrapper around @SystemApi VirtualDeviceManager / VirtualDevice /
 * VirtualTouchscreen / VirtualKeyboard APIs on Android 14 (API 34).
 */
object VdmCompat {
    private const val VIRTUAL_DISPLAY_FLAG_TRUSTED = 1 shl 10

    fun createVirtualDevice(
        vdm: VirtualDeviceManager,
        associationId: Int,
        name: String,
        blockedActivities: Set<android.content.ComponentName> = emptySet()
    ): Any {
        val paramsBuilderCls = Class.forName("android.companion.virtual.VirtualDeviceParams\$Builder")
        val builder = paramsBuilderCls.getConstructor().newInstance()
        paramsBuilderCls.getMethod("setName", String::class.java).invoke(builder, name)
        if (blockedActivities.isNotEmpty()) {
            try {
                paramsBuilderCls.getMethod("setBlockedActivities", Set::class.java)
                    .invoke(builder, blockedActivities)
            } catch (_: Exception) {
            }
        }
        try {
            // LOCK_STATE_ALWAYS_UNLOCKED = 1 so VirtualDisplay stays unlocked when phone screen locks.
            paramsBuilderCls.getMethod("setLockState", Int::class.javaPrimitiveType).invoke(builder, 1)
        } catch (_: Exception) {
        }
        try {
            // POLICY_TYPE_RECENTS = 2, DEVICE_POLICY_CUSTOM = 1
            paramsBuilderCls.getMethod(
                "setDevicePolicy",
                Int::class.javaPrimitiveType,
                Int::class.javaPrimitiveType
            ).invoke(builder, 2, 1)
        } catch (_: Exception) {
        }
        val params = paramsBuilderCls.getMethod("build").invoke(builder)

        val paramsCls = Class.forName("android.companion.virtual.VirtualDeviceParams")
        val createMethod = vdm.javaClass.getMethod(
            "createVirtualDevice",
            Int::class.javaPrimitiveType,
            paramsCls
        )
        val vd = createMethod.invoke(vdm, associationId, params)!!
        try {
            vd.javaClass.getMethod("setShowPointerIcon", Boolean::class.javaPrimitiveType)
                .invoke(vd, false)
        } catch (_: Exception) {
        }
        return vd
    }

    fun closeVirtualDevice(virtualDevice: Any) {
        virtualDevice.javaClass.getMethod("close").invoke(virtualDevice)
    }

    fun getVirtualDeviceId(virtualDevice: Any): Int {
        return runCatching {
            virtualDevice.javaClass.getMethod("getDeviceId").invoke(virtualDevice) as Int
        }.getOrDefault(-1)
    }

    fun getVirtualDeviceClipboard(virtualDevice: Any): android.content.ClipboardManager? {
        return runCatching {
            val ctx = virtualDevice.javaClass.getMethod("createContext").invoke(virtualDevice) as Context
            ctx.getSystemService(android.content.ClipboardManager::class.java)
        }.getOrNull()
    }

    fun createVirtualDisplay(
        virtualDevice: Any,
        name: String,
        width: Int,
        height: Int,
        dpi: Int,
        surface: Surface?,
        executor: Executor,
        fps: Int = 60
    ): VirtualDisplay {
        // Omit VIRTUAL_DISPLAY_FLAG_PUBLIC so Android never spawns SecondaryDisplayLauncher.
        val flags = DisplayManager.VIRTUAL_DISPLAY_FLAG_OWN_CONTENT_ONLY or
            (1 shl 7) or // VIRTUAL_DISPLAY_FLAG_ROTATES_WITH_CONTENT
            VIRTUAL_DISPLAY_FLAG_TRUSTED or
            (1 shl 13) // VIRTUAL_DISPLAY_FLAG_TOUCH_FEEDBACK_DISABLED

        val cfgBuilder = VirtualDisplayConfig.Builder(name, width, height, dpi)
            .setFlags(flags)
        if (surface != null) {
            cfgBuilder.setSurface(surface)
        }
        try {
            VirtualDisplayConfig.Builder::class.java
                .getMethod("setRequestedRefreshRate", Float::class.javaPrimitiveType)
                .invoke(cfgBuilder, fps.coerceAtLeast(30).toFloat())
        } catch (_: Exception) {
        }
        val config = cfgBuilder.build()

        val cbClass = VirtualDisplay.Callback::class.java
        val method = virtualDevice.javaClass.getMethod(
            "createVirtualDisplay",
            VirtualDisplayConfig::class.java,
            Executor::class.java,
            cbClass
        )
        return method.invoke(virtualDevice, config, executor, null) as VirtualDisplay
    }

    fun launchPendingIntent(
        virtualDevice: Any,
        displayId: Int,
        pendingIntent: android.app.PendingIntent,
        executor: Executor,
        onResult: (Int) -> Unit
    ) {
        val method = virtualDevice.javaClass.getMethod(
            "launchPendingIntent",
            Int::class.javaPrimitiveType,
            android.app.PendingIntent::class.java,
            Executor::class.java,
            IntConsumer::class.java
        )
        method.invoke(virtualDevice, displayId, pendingIntent, executor, IntConsumer { code ->
            onResult(code)
        })
    }

    fun createVirtualTouchscreen(
        virtualDevice: Any,
        displayId: Int,
        width: Int,
        height: Int,
        name: String = "continuity-touch"
    ): Any {
        val cfgBuilderCls = Class.forName("android.hardware.input.VirtualTouchscreenConfig\$Builder")
        val builder = cfgBuilderCls.getConstructor(
            Int::class.javaPrimitiveType,
            Int::class.javaPrimitiveType
        ).newInstance(width, height)
        cfgBuilderCls.getMethod("setAssociatedDisplayId", Int::class.javaPrimitiveType)
            .invoke(builder, displayId)
        cfgBuilderCls.getMethod("setInputDeviceName", String::class.java)
            .invoke(builder, name)
        runCatching {
            cfgBuilderCls.getMethod("setLanguageTag", String::class.java).invoke(builder, "en-US")
            cfgBuilderCls.getMethod("setLayoutType", String::class.java).invoke(builder, "qwerty")
        }
        val cfg = cfgBuilderCls.getMethod("build").invoke(builder)

        val cfgCls = Class.forName("android.hardware.input.VirtualTouchscreenConfig")
        return virtualDevice.javaClass.getMethod("createVirtualTouchscreen", cfgCls)
            .invoke(virtualDevice, cfg)!!
    }

    fun sendTouchEvent(
        touchscreen: Any,
        pointerId: Int,
        action: Int,
        x: Float,
        y: Float,
        pressure: Float
    ) {
        val evBuilderCls = Class.forName("android.hardware.input.VirtualTouchEvent\$Builder")
        val builder = evBuilderCls.getConstructor().newInstance()
        // VirtualTouchEvent requires pointerId >= 1 and non-zero pressure on DOWN/MOVE (0 on UP/CANCEL)
        // so InputDispatcher treats it as an active touch rather than a hover event.
        evBuilderCls.getMethod("setPointerId", Int::class.javaPrimitiveType)
            .invoke(builder, if (pointerId <= 0) 1 else pointerId)
        evBuilderCls.getMethod("setToolType", Int::class.javaPrimitiveType).invoke(builder, 1) // TOOL_TYPE_FINGER
        evBuilderCls.getMethod("setAction", Int::class.javaPrimitiveType).invoke(builder, action)
        evBuilderCls.getMethod("setX", Float::class.javaPrimitiveType).invoke(builder, x)
        evBuilderCls.getMethod("setY", Float::class.javaPrimitiveType).invoke(builder, y)
        val effectivePressure = if (action == 0 || action == 2) {
            if (pressure > 0f) pressure * 255f else 255f
        } else {
            0f
        }
        evBuilderCls.getMethod("setPressure", Float::class.javaPrimitiveType)
            .invoke(builder, effectivePressure.coerceIn(0f, 255f))
        val ev = evBuilderCls.getMethod("build").invoke(builder)

        val evCls = Class.forName("android.hardware.input.VirtualTouchEvent")
        touchscreen.javaClass.getMethod("sendTouchEvent", evCls).invoke(touchscreen, ev)
    }

    fun closeInputDevice(device: Any) {
        try {
            device.javaClass.getMethod("close").invoke(device)
        } catch (_: Exception) {
        }
    }

    fun createVirtualKeyboard(
        virtualDevice: Any,
        displayId: Int,
        name: String = "continuity-kbd"
    ): Any {
        val cfgBuilderCls = Class.forName("android.hardware.input.VirtualKeyboardConfig\$Builder")
        val builder = cfgBuilderCls.getConstructor().newInstance()
        cfgBuilderCls.getMethod("setAssociatedDisplayId", Int::class.javaPrimitiveType)
            .invoke(builder, displayId)
        cfgBuilderCls.getMethod("setInputDeviceName", String::class.java)
            .invoke(builder, name)
        runCatching {
            cfgBuilderCls.getMethod("setLanguageTag", String::class.java).invoke(builder, "en-US")
            cfgBuilderCls.getMethod("setLayoutType", String::class.java).invoke(builder, "qwerty")
        }
        val cfg = cfgBuilderCls.getMethod("build").invoke(builder)

        val cfgCls = Class.forName("android.hardware.input.VirtualKeyboardConfig")
        return virtualDevice.javaClass.getMethod("createVirtualKeyboard", cfgCls)
            .invoke(virtualDevice, cfg)!!
    }

    fun sendKeyEvent(keyboard: Any, keyCode: Int, down: Boolean) {
        val evBuilderCls = Class.forName("android.hardware.input.VirtualKeyEvent\$Builder")
        val builder = evBuilderCls.getConstructor().newInstance()
        val action = if (down) 0 else 1 // ACTION_DOWN=0, ACTION_UP=1
        evBuilderCls.getMethod("setAction", Int::class.javaPrimitiveType).invoke(builder, action)
        evBuilderCls.getMethod("setKeyCode", Int::class.javaPrimitiveType).invoke(builder, keyCode)
        val ev = evBuilderCls.getMethod("build").invoke(builder)

        val evCls = Class.forName("android.hardware.input.VirtualKeyEvent")
        keyboard.javaClass.getMethod("sendKeyEvent", evCls).invoke(keyboard, ev)
    }

    fun createVirtualMouse(
        virtualDevice: Any,
        displayId: Int,
        name: String = "continuity-mouse"
    ): Any {
        val cfgBuilderCls = Class.forName("android.hardware.input.VirtualMouseConfig\$Builder")
        val builder = cfgBuilderCls.getConstructor().newInstance()
        cfgBuilderCls.getMethod("setAssociatedDisplayId", Int::class.javaPrimitiveType)
            .invoke(builder, displayId)
        cfgBuilderCls.getMethod("setInputDeviceName", String::class.java)
            .invoke(builder, name)
        runCatching {
            cfgBuilderCls.getMethod("setLanguageTag", String::class.java).invoke(builder, "en-US")
            cfgBuilderCls.getMethod("setLayoutType", String::class.java).invoke(builder, "qwerty")
        }
        val cfg = cfgBuilderCls.getMethod("build").invoke(builder)

        val cfgCls = Class.forName("android.hardware.input.VirtualMouseConfig")
        return virtualDevice.javaClass.getMethod("createVirtualMouse", cfgCls)
            .invoke(virtualDevice, cfg)!!
    }

    fun sendScrollEvent(mouse: Any, xAxis: Float, yAxis: Float) {
        val evBuilderCls = Class.forName("android.hardware.input.VirtualMouseScrollEvent\$Builder")
        val builder = evBuilderCls.getConstructor().newInstance()
        evBuilderCls.getMethod("setXAxisMovement", Float::class.javaPrimitiveType)
            .invoke(builder, xAxis.coerceIn(-1f, 1f))
        evBuilderCls.getMethod("setYAxisMovement", Float::class.javaPrimitiveType)
            .invoke(builder, yAxis.coerceIn(-1f, 1f))
        val ev = evBuilderCls.getMethod("build").invoke(builder)

        val evCls = Class.forName("android.hardware.input.VirtualMouseScrollEvent")
        mouse.javaClass.getMethod("sendScrollEvent", evCls).invoke(mouse, ev)
    }

    fun sendMouseTo(mouse: Any, targetX: Float, targetY: Float) {
        val pos = mouse.javaClass.getMethod("getCursorPosition").invoke(mouse) as android.graphics.PointF
        val dx = targetX - pos.x
        val dy = targetY - pos.y
        if (dx == 0f && dy == 0f) return

        val evBuilderCls = Class.forName("android.hardware.input.VirtualMouseRelativeEvent\$Builder")
        val builder = evBuilderCls.getConstructor().newInstance()
        evBuilderCls.getMethod("setRelativeX", Float::class.javaPrimitiveType).invoke(builder, dx)
        evBuilderCls.getMethod("setRelativeY", Float::class.javaPrimitiveType).invoke(builder, dy)
        val ev = evBuilderCls.getMethod("build").invoke(builder)

        val evCls = Class.forName("android.hardware.input.VirtualMouseRelativeEvent")
        mouse.javaClass.getMethod("sendRelativeEvent", evCls).invoke(mouse, ev)
    }

    fun sendMouseButtonEvent(mouse: Any, buttonCode: Int, down: Boolean) {
        val evBuilderCls = Class.forName("android.hardware.input.VirtualMouseButtonEvent\$Builder")
        val builder = evBuilderCls.getConstructor().newInstance()
        val action = if (down) 11 else 12 // ACTION_BUTTON_PRESS=11, ACTION_BUTTON_RELEASE=12
        evBuilderCls.getMethod("setAction", Int::class.javaPrimitiveType).invoke(builder, action)
        evBuilderCls.getMethod("setButtonCode", Int::class.javaPrimitiveType).invoke(builder, buttonCode)
        val ev = evBuilderCls.getMethod("build").invoke(builder)

        val evCls = Class.forName("android.hardware.input.VirtualMouseButtonEvent")
        mouse.javaClass.getMethod("sendButtonEvent", evCls).invoke(mouse, ev)
    }

    fun addActivityListener(
        virtualDevice: Any,
        executor: Executor,
        targetDisplayId: Int,
        onTopActivity: (android.content.ComponentName?) -> Unit,
        onDisplayEmpty: () -> Unit
    ): Any? {
        return try {
            val listenerCls = Class.forName("android.companion.virtual.VirtualDeviceManager\$ActivityListener")
            val proxy = java.lang.reflect.Proxy.newProxyInstance(
                listenerCls.classLoader,
                arrayOf(listenerCls)
            ) { _, method, args ->
                val did = (args?.firstOrNull() as? Int) ?: -1
                when (method.name) {
                    "onTopActivityChanged" -> if (did == targetDisplayId) {
                        val cn = args?.getOrNull(1) as? android.content.ComponentName
                        onTopActivity(cn)
                    }
                    "onDisplayEmpty" -> if (did == targetDisplayId) onDisplayEmpty()
                    "equals" -> false
                    "hashCode" -> 0
                    "toString" -> "ContinuityActivityListener($targetDisplayId)"
                }
                null
            }
            virtualDevice.javaClass
                .getMethod("addActivityListener", Executor::class.java, listenerCls)
                .invoke(virtualDevice, executor, proxy)
            proxy
        } catch (_: Throwable) {
            null
        }
    }

    fun removeActivityListener(virtualDevice: Any, listener: Any?) {
        if (listener == null) return
        try {
            val listenerCls = Class.forName("android.companion.virtual.VirtualDeviceManager\$ActivityListener")
            virtualDevice.javaClass
                .getMethod("removeActivityListener", listenerCls)
                .invoke(virtualDevice, listener)
        } catch (_: Throwable) {
        }
    }

    fun createVirtualAudioDevice(
        virtualDevice: Any,
        virtualDisplay: VirtualDisplay,
        executor: Executor? = null
    ): Any {
        val cbCls = Class.forName("android.companion.virtual.audio.VirtualAudioDevice\$AudioConfigurationChangeCallback")
        val cbProxy = java.lang.reflect.Proxy.newProxyInstance(
            cbCls.classLoader,
            arrayOf(cbCls)
        ) { _, method, _ ->
            when (method.name) {
                "equals" -> false
                "hashCode" -> 0
                "toString" -> "ContinuityAudioCb"
                else -> null
            }
        }
        val method = virtualDevice.javaClass.getMethod(
            "createVirtualAudioDevice",
            VirtualDisplay::class.java,
            Executor::class.java,
            cbCls
        )
        return method.invoke(virtualDevice, virtualDisplay, executor, cbProxy)!!
    }

    fun startAudioCapture(
        virtualAudioDevice: Any,
        sampleRate: Int = 48000,
        channels: Int = 2
    ): Any {
        val channelMask = if (channels == 1) {
            android.media.AudioFormat.CHANNEL_OUT_MONO
        } else {
            android.media.AudioFormat.CHANNEL_OUT_STEREO
        }
        val fmt = android.media.AudioFormat.Builder()
            .setSampleRate(sampleRate)
            .setEncoding(android.media.AudioFormat.ENCODING_PCM_16BIT)
            .setChannelMask(channelMask)
            .build()
        return virtualAudioDevice.javaClass
            .getMethod("startAudioCapture", android.media.AudioFormat::class.java)
            .invoke(virtualAudioDevice, fmt)!!
    }

    fun startAudioCaptureRecording(audioCapture: Any) {
        audioCapture.javaClass.getMethod("startRecording").invoke(audioCapture)
    }

    fun getAudioCaptureRecordingState(audioCapture: Any): Int {
        return audioCapture.javaClass.getMethod("getRecordingState").invoke(audioCapture) as Int
    }

    fun readAudioCapture(audioCapture: Any, buffer: java.nio.ByteBuffer, sizeInBytes: Int): Int {
        return audioCapture.javaClass.getMethod(
            "read",
            java.nio.ByteBuffer::class.java,
            Int::class.javaPrimitiveType
        ).invoke(audioCapture, buffer, sizeInBytes) as Int
    }

    fun readAudioCaptureNonBlocking(audioCapture: Any, buffer: java.nio.ByteBuffer, sizeInBytes: Int): Int {
        return audioCapture.javaClass.getMethod(
            "read",
            java.nio.ByteBuffer::class.java,
            Int::class.javaPrimitiveType,
            Int::class.javaPrimitiveType
        ).invoke(audioCapture, buffer, sizeInBytes, 1) as Int
    }

    fun stopAudioCapture(audioCapture: Any) {
        try {
            audioCapture.javaClass.getMethod("stop").invoke(audioCapture)
        } catch (_: Exception) {
        }
        try {
            audioCapture.javaClass.getMethod("close").invoke(audioCapture)
        } catch (_: Exception) {
        }
    }

    fun closeVirtualAudioDevice(virtualAudioDevice: Any) {
        try {
            virtualAudioDevice.javaClass.getMethod("close").invoke(virtualAudioDevice)
        } catch (_: Exception) {
        }
    }
}
