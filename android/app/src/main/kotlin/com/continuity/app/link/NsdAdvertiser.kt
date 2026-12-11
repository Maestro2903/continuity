package com.continuity.app.link

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.os.Build
import android.util.Log

class NsdAdvertiser(context: Context) {
    private val nsdManager = context.getSystemService(NsdManager::class.java)
    private var listener: NsdManager.RegistrationListener? = null

    companion object {
        private const val TAG = "ContinuityNsd"
        const val SERVICE_TYPE = "_continuity._tcp."
    }

    fun register(port: Int, deviceId: String, fpPrefix: String, quicPort: Int = 0) {
        unregister()
        val serviceInfo = NsdServiceInfo().apply {
            serviceName = "Continuity-${Build.MODEL.replace(" ", "-")}"
            serviceType = SERVICE_TYPE
            setPort(port)
            setAttribute("id", deviceId)
            setAttribute("name", Build.MODEL)
            setAttribute("proto", "1")
            setAttribute("fp", fpPrefix)
            if (quicPort > 0) {
                setAttribute("qport", quicPort.toString())
            }
        }

        val regListener = object : NsdManager.RegistrationListener {
            override fun onServiceRegistered(info: NsdServiceInfo) {
                Log.i(TAG, "Registered mDNS service: ${info.serviceName} on port $port")
            }

            override fun onRegistrationFailed(info: NsdServiceInfo, errorCode: Int) {
                Log.e(TAG, "mDNS registration failed: $errorCode")
            }

            override fun onServiceUnregistered(info: NsdServiceInfo) {
                Log.i(TAG, "Unregistered mDNS service: ${info.serviceName}")
            }

            override fun onUnregistrationFailed(info: NsdServiceInfo, errorCode: Int) {
                Log.e(TAG, "mDNS unregistration failed: $errorCode")
            }
        }
        listener = regListener
        nsdManager.registerService(serviceInfo, NsdManager.PROTOCOL_DNS_SD, regListener)
    }

    fun unregister() {
        listener?.let {
            try {
                nsdManager.unregisterService(it)
            } catch (e: Exception) {
                Log.w(TAG, "Failed to unregister NSD: ${e.message}")
            }
        }
        listener = null
    }
}
