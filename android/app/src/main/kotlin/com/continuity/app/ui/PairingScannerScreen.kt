package com.continuity.app.ui

import android.Manifest
import android.content.pm.PackageManager
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.camera.core.CameraSelector
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.ImageProxy
import androidx.camera.core.Preview
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.view.PreviewView
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.content.ContextCompat
import androidx.lifecycle.LifecycleOwner
import com.google.zxing.BinaryBitmap
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.ReaderException
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader
import java.util.concurrent.Executors

@Composable
internal fun PairComputerControls(pin: String, status: String?, onPair: () -> Unit) {
    Column {
        Button(onClick = onPair) { Text("Pair a computer") }
        if (pin.isNotEmpty()) {
            Text("Or enter PIN")
            Text(pin, fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.titleLarge)
        }
        status?.let { Text(it) }
    }
}

@Composable
internal fun PairingScannerScreen(
    lifecycleOwner: LifecycleOwner,
    onClose: () -> Unit,
    onScan: (String) -> String?
) {
    val context = LocalContext.current
    var granted by remember {
        mutableStateOf(ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) ==
            PackageManager.PERMISSION_GRANTED)
    }
    var denied by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val scan by rememberUpdatedState(onScan)
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {
        granted = it
        denied = !it
    }
    LaunchedEffect(Unit) {
        if (!granted) launcher.launch(Manifest.permission.CAMERA)
    }
    BackHandler(onBack = onClose)

    Surface(Modifier.fillMaxSize()) {
        Column(Modifier.safeDrawingPadding().padding(16.dp)) {
            Text("Scan the QR code on the computer", style = MaterialTheme.typography.titleLarge)
            TextButton(onClick = onClose) { Text("Use PIN or go back") }
            if (denied) Text("Camera permission is required to scan the QR code.")
            error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            if (granted) {
                val view = remember(context) {
                    PreviewView(context).apply { implementationMode = PreviewView.ImplementationMode.COMPATIBLE }
                }
                AndroidView(factory = { view }, modifier = Modifier.fillMaxWidth().weight(1f))
                DisposableEffect(view, lifecycleOwner) {
                    val camera = ProcessCameraProvider.getInstance(context)
                    val main = ContextCompat.getMainExecutor(context)
                    val executor = Executors.newSingleThreadExecutor()
                    val reader = QRCodeReader()
                    val preview = Preview.Builder().build()
                    val analysis = ImageAnalysis.Builder()
                        .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
                        .build()
                    var provider: ProcessCameraProvider? = null
                    var active = true
                    analysis.setAnalyzer(executor) { image ->
                        val decoded = try {
                            decodeQr(image, reader)
                        } finally {
                            image.close()
                        }
                        if (decoded != null) main.execute {
                            if (active) {
                                error = scan(decoded)
                                if (error == null) active = false
                            }
                        }
                    }
                    camera.addListener({
                        if (active) {
                            try {
                                val available = camera.get()
                                provider = available
                                preview.setSurfaceProvider(view.surfaceProvider)
                                available.bindToLifecycle(
                                    lifecycleOwner, CameraSelector.DEFAULT_BACK_CAMERA, preview, analysis
                                )
                            } catch (_: Exception) {
                                error = "Could not open the camera. Close the scanner and try again."
                            }
                        }
                    }, main)
                    onDispose {
                        active = false
                        analysis.clearAnalyzer()
                        provider?.unbind(preview, analysis)
                        executor.shutdown()
                    }
                }
            }
        }
    }
}

private fun decodeQr(image: ImageProxy, reader: QRCodeReader): String? {
    val plane = image.planes[0]
    val buffer = plane.buffer
    val width = image.width
    val height = image.height
    val stride = plane.rowStride
    if (plane.pixelStride != 1 || stride < width ||
        buffer.remaining() < stride * (height - 1) + width
    ) return null
    val luminance = ByteArray(buffer.remaining())
    buffer.get(luminance)
    val source = PlanarYUVLuminanceSource(luminance, stride, height, 0, 0, width, height, false)
    return try {
        reader.decode(BinaryBitmap(HybridBinarizer(source))).text
    } catch (_: ReaderException) {
        null
    }
}
