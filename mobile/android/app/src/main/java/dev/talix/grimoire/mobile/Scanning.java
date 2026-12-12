package dev.talix.grimoire.mobile;

import android.app.Activity;

import com.google.mlkit.vision.barcode.common.Barcode;
import com.google.mlkit.vision.codescanner.GmsBarcodeScannerOptions;
import com.google.mlkit.vision.codescanner.GmsBarcodeScanning;

/**
 * QR codes through Google's code scanner. Google Play services shows the camera, so this app needs
 * no camera permission and never sees the frames.
 */
final class Scanning {
    private final Activity activity;
    private Reply pending;

    Scanning(Activity activity) {
        this.activity = activity;
    }

    void scan(Reply reply) {
        if (pending != null) {
            reply.fail("The scanner is already open.");
            return;
        }
        pending = reply;
        GmsBarcodeScannerOptions options = new GmsBarcodeScannerOptions.Builder()
                .setBarcodeFormats(Barcode.FORMAT_QR_CODE)
                .enableAutoZoom()
                .build();
        GmsBarcodeScanning.getClient(activity, options).startScan()
                .addOnSuccessListener(code -> {
                    String raw = code.getRawValue();
                    if (raw == null) done(null, "That QR code has no text in it.");
                    else done(Rules.jsString(raw), null);
                })
                .addOnCanceledListener(() -> done(null, "Scanning was cancelled."))
                .addOnFailureListener(e -> done(null, "The QR scanner isn't available: "
                        + (e.getMessage() == null ? "Google Play services couldn't open it." : e.getMessage())));
    }

    private void done(String json, String error) {
        Reply reply = pending;
        pending = null;
        if (reply == null) return;
        if (error != null) reply.fail(error);
        else reply.ok(json);
    }
}
