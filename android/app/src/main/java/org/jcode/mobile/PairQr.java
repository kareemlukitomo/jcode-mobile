package org.jcode.mobile;

import android.app.Activity;
import android.content.ActivityNotFoundException;
import android.content.ClipData;
import android.content.ContentResolver;
import android.content.Intent;
import android.net.Uri;
import android.os.Build;
import android.provider.MediaStore;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.IOException;
import java.io.InputStream;

/**
 * One picture for the pairing QR code: a screenshot from the gallery or a
 * photo from the system camera app. The bytes go to Rust, which decodes the
 * QR code on the phone without a network request and without Google Play
 * services. The camera app owns camera access, so this app asks for no camera
 * permission and the camera opens only when the user taps the scan button.
 */
final class PairQr {
    /** Result codes shared with crate::qr_pairing. */
    static final int OK = 0, CANCELLED = 2, UNREADABLE = 3, TOO_LARGE = 4;
    // Reserve an activity-result range distinct from permission codes and media.
    private static final int REQUEST_BASE = 0x5100;
    private static final int MAX_BYTES = 24 * 1024 * 1024;
    private final Activity activity;
    private final AndroidServices services;
    private long request;
    private int resultCode = -1;
    private Uri cameraUri;
    private File cameraFile;

    PairQr(Activity activity, AndroidServices services) {
        this.activity = activity;
        this.services = services;
    }

    /** A screenshot from the gallery. Uses the system photo picker on Android 13 and newer. */
    boolean pick(long id) {
        Intent intent;
        if (Build.VERSION.SDK_INT >= 33) {
            intent = new Intent(MediaStore.ACTION_PICK_IMAGES).setType("image/*");
            if (intent.resolveActivity(activity.getPackageManager()) == null) intent = documentIntent();
        } else {
            intent = documentIntent();
        }
        if (intent.resolveActivity(activity.getPackageManager()) == null) return false;
        return launch(id, intent);
    }

    private static Intent documentIntent() {
        return new Intent(Intent.ACTION_OPEN_DOCUMENT).setType("image/*").addCategory(Intent.CATEGORY_OPENABLE);
    }

    /** One photo from the system camera app, into a private cache file. */
    boolean capture(long id) {
        try {
            if (new Intent(MediaStore.ACTION_IMAGE_CAPTURE).resolveActivity(activity.getPackageManager()) == null) return false;
            File cache = activity.getCacheDir();
            if (cache == null) return false;
            File directory = new File(cache, "camera");
            if (!directory.isDirectory() && !directory.mkdirs()) return false;
            cameraFile = File.createTempFile("camera-", ".jpg", directory);
            cameraUri = new Uri.Builder().scheme("content").authority(activity.getPackageName() + ".attachments").appendPath(cameraFile.getName()).build();
            Intent intent = new Intent(MediaStore.ACTION_IMAGE_CAPTURE);
            intent.putExtra(MediaStore.EXTRA_OUTPUT, cameraUri);
            intent.setClipData(ClipData.newRawUri("camera", cameraUri));
            intent.addFlags(Intent.FLAG_GRANT_WRITE_URI_PERMISSION | Intent.FLAG_GRANT_READ_URI_PERMISSION);
            return launch(id, intent);
        } catch (IOException | RuntimeException e) {
            cleanup();
            android.util.Log.w("jcode", "Pairing QR camera failed: " + e.getClass().getSimpleName());
            return false;
        }
    }

    private boolean launch(long id, Intent intent) {
        // One picture at a time. A repeated tap must not orphan a request.
        if (request != 0) return false;
        request = id;
        resultCode = REQUEST_BASE | (int) (id & 0x3ff);
        try {
            activity.startActivityForResult(intent, resultCode);
            return true;
        } catch (ActivityNotFoundException | RuntimeException e) {
            request = 0;
            resultCode = -1;
            cleanup();
            android.util.Log.w("jcode", "Pairing QR picker failed: " + e.getClass().getSimpleName());
            return false;
        }
    }

    boolean result(int requestCode, int result, Intent data) {
        if (request == 0 || requestCode != resultCode) return false;
        resultCode = -1;
        final long id = request;
        request = 0;
        final Uri output = cameraUri;
        cleanup();
        if (result != Activity.RESULT_OK) {
            services.nativeQr(id, CANCELLED, null);
            return true;
        }
        Uri source = output != null ? output : (data != null ? data.getData() : null);
        if (source == null || !ContentResolver.SCHEME_CONTENT.equals(source.getScheme())) {
            services.nativeQr(id, UNREADABLE, null);
            return true;
        }
        new Thread(() -> {
            byte[] bytes = null;
            int status = UNREADABLE;
            try (InputStream in = activity.getContentResolver().openInputStream(source)) {
                if (in != null) {
                    bytes = readBounded(in);
                    status = bytes == null ? TOO_LARGE : OK;
                }
            } catch (Exception | OutOfMemoryError e) {
                android.util.Log.w("jcode", "Pairing QR picture unreadable: " + e.getClass().getSimpleName());
                status = UNREADABLE;
            }
            if (status != OK) bytes = null;
            services.nativeQr(id, status, bytes);
        }, "jcode-pair-qr").start();
        return true;
    }

    void cancel(long id) {
        if (request == 0 || request != id) return;
        int code = resultCode;
        request = 0;
        resultCode = -1;
        cleanup();
        services.nativeQr(id, CANCELLED, null);
        if (code >= 0) {
            try { activity.finishActivity(code); }
            catch (RuntimeException ignored) { /* Late results are fenced by the request id too. */ }
        }
    }

    /** A provider length is not authoritative. Stop one byte past the limit. */
    private static byte[] readBounded(InputStream in) throws IOException {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        byte[] buffer = new byte[16 * 1024];
        int total = 0, count;
        while ((count = in.read(buffer)) != -1) {
            total += count;
            if (total > MAX_BYTES) return null;
            out.write(buffer, 0, count);
        }
        return out.toByteArray();
    }

    private void cleanup() {
        Uri uri = cameraUri;
        cameraUri = null;
        File file = cameraFile;
        cameraFile = null;
        if (uri != null) {
            try { activity.revokeUriPermission(uri, Intent.FLAG_GRANT_WRITE_URI_PERMISSION | Intent.FLAG_GRANT_READ_URI_PERMISSION); }
            catch (RuntimeException ignored) { /* The grant may already be gone. */ }
        }
        if (file != null && file.exists() && !file.delete()) android.util.Log.w("jcode", "Pairing QR camera file cleanup failed");
    }
}
