package com.orthiclabs.rightkit.android.qr

import androidx.camera.core.ExperimentalGetImage
import androidx.camera.core.ImageProxy
import com.google.mlkit.vision.barcode.BarcodeScannerOptions
import com.google.mlkit.vision.barcode.BarcodeScanning
import com.google.mlkit.vision.barcode.common.Barcode
import com.google.mlkit.vision.common.InputImage
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Reads QR codes from camera frames and reports the first one whose text starts with [prefix].
 * [onCode] is called at most once per reader. Call [analyze] from the camera's analysis executor and
 * [close] when the camera stops.
 */
public class QrCodeReader(
    private val prefix: String,
    private val onCode: (String) -> Unit,
) {
    private val scanner = BarcodeScanning.getClient(
        BarcodeScannerOptions.Builder().setBarcodeFormats(Barcode.FORMAT_QR_CODE).build()
    )
    private val done = AtomicBoolean(false)

    @OptIn(ExperimentalGetImage::class)
    public fun analyze(proxy: ImageProxy) {
        val media = proxy.image
        if (media == null || done.get()) {
            proxy.close()
        } else {
            scanner.process(InputImage.fromMediaImage(media, proxy.imageInfo.rotationDegrees))
                .addOnSuccessListener { codes ->
                    val hit = codes.firstNotNullOfOrNull { it.rawValue?.takeIf { v -> v.startsWith(prefix) } }
                    if (hit != null && done.compareAndSet(false, true)) onCode(hit)
                }
                .addOnCompleteListener { proxy.close() }
        }
    }

    public fun close() {
        scanner.close()
    }
}
