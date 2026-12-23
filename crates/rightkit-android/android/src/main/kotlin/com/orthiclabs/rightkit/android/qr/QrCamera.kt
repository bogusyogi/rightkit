package com.orthiclabs.rightkit.android.qr

import android.content.Context
import androidx.camera.core.CameraSelector
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.Preview
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.view.PreviewView
import androidx.core.content.ContextCompat
import androidx.lifecycle.LifecycleOwner
import java.util.concurrent.Executors

/**
 * The back camera reading QR codes: a preview view for the host's screen and a [QrCodeReader] over its frames.
 * [onCode] is called at most once. The host holds the camera permission before calling [preview] and calls
 * [close] when the screen goes away.
 */
public class QrCamera(
    context: Context,
    prefix: String,
    onCode: (String) -> Unit,
) {
    private val executor = Executors.newSingleThreadExecutor()
    private val reader = QrCodeReader(prefix = prefix, onCode = onCode)
    private val providerFuture = ProcessCameraProvider.getInstance(context)

    /** A new preview view; the camera binds to [owner] once the provider is ready. */
    public fun preview(context: Context, owner: LifecycleOwner): PreviewView {
        val view = PreviewView(context)
        providerFuture.addListener({
            val provider = providerFuture.get()
            val preview = Preview.Builder().build().also { it.surfaceProvider = view.surfaceProvider }
            val analysis = ImageAnalysis.Builder()
                .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
                .build()
            analysis.setAnalyzer(executor) { proxy -> reader.analyze(proxy) }
            runCatching {
                provider.unbindAll()
                provider.bindToLifecycle(owner, CameraSelector.DEFAULT_BACK_CAMERA, preview, analysis)
            }
        }, ContextCompat.getMainExecutor(context))
        return view
    }

    public fun close() {
        runCatching { providerFuture.get().unbindAll() }
        reader.close()
        executor.shutdown()
    }
}
