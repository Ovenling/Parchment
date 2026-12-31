package ing.ovenl.parchment;

import android.content.ClipData;
import android.content.ContentResolver;
import android.graphics.Bitmap;
import android.graphics.ImageDecoder;
import android.graphics.RectF;
import android.net.Uri;
import android.os.Looper;
import android.view.DragAndDropPermissions;
import android.view.DragEvent;
import android.view.View;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputContentInfo;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.nio.ByteBuffer;
import java.util.UUID;
import org.json.JSONArray;

/** Hold a one-shot read grant until the native worker finishes. The input
 * queue carries only an opaque handle and the intended composer, never pixels. */
final class ImageInput implements View.OnDragListener {
    private final ParchmentActivity owner;
    private final RectF bounds = new RectF();
    private int generation;
    private boolean focused;
    private volatile Pending pending;

    private static final class Pending {
        final String key = UUID.randomUUID().toString();
        final Uri[] uris;
        final Runnable release;

        Pending(Uri[] uris, Runnable release) {
            this.uris = uris;
            this.release = release;
        }
    }

    ImageInput(ParchmentActivity activity) { owner = activity; }

    boolean focused() { return focused; }

    // Coordinates are physical pixels in the NativeActivity content view.
    void target(JSONArray target) {
        generation = target.optInt(0);
        focused = target.optBoolean(1);
        if (target.length() == 6) {
            bounds.set((float) target.optDouble(2), (float) target.optDouble(3),
                    (float) target.optDouble(4), (float) target.optDouble(5));
        } else {
            bounds.setEmpty();
        }
    }

    void close() {
        bounds.setEmpty();
        focused = false;
        if (pending != null) release(pending.key);
    }

    void release(String key) {
        Pending current = pending;
        if (current != null && current.key.equals(key)) {
            pending = null;
            if (current.release != null) current.release.run();
        }
    }

    private static boolean allowed(Uri uri) {
        return uri != null && ContentResolver.SCHEME_CONTENT.equals(uri.getScheme())
                && uri.getAuthority() != null
                && !Documents.AUTHORITY.equals(uri.getHost());
    }

    private Uri[] selection(ClipData data) {
        if (data == null || data.getItemCount() == 0
                || !data.getDescription().hasMimeType("image/*")) return null;
        if (data.getItemCount() > 4) {
            owner.event("imageError", "Attach up to four images per message.");
            return null;
        }
        Uri[] uris = new Uri[data.getItemCount()];
        for (int i = 0; i < uris.length; i++) {
            uris[i] = data.getItemAt(i).getUri();
            if (!allowed(uris[i])) return null;
        }
        return uris;
    }

    private boolean submit(Uri[] uris, Runnable release, int x, int y) {
        if (pending != null) {
            if (release != null) release.run();
            owner.event("imageError", "Finish importing the current images first.");
            return false;
        }
        Pending job = new Pending(uris, release);
        pending = job;
        owner.event("images", new JSONArray().put(job.key).put(generation)
                .put(uris.length).put(x).put(y).toString());
        return true;
    }

    boolean paste(ClipData data) {
        if (!focused) return false;
        Uri[] uris = selection(data);
        if (uris == null) return false;
        submit(uris, null, -1, -1);
        return true;
    }

    boolean commit(InputContentInfo content, int flags) {
        if (!focused || !content.getDescription().hasMimeType("image/*")
                || !allowed(content.getContentUri())) return false;
        boolean grant = (flags & InputConnection.INPUT_CONTENT_GRANT_READ_URI_PERMISSION) != 0;
        try {
            if (grant) content.requestPermission();
        } catch (SecurityException e) {
            owner.event("imageError", "Couldn’t access this keyboard image.");
            return false;
        }
        return submit(new Uri[]{content.getContentUri()},
                grant ? content::releasePermission : null, -1, -1);
    }

    @Override public boolean onDrag(View view, DragEvent event) {
        switch (event.getAction()) {
            case DragEvent.ACTION_DRAG_STARTED:
                return !bounds.isEmpty() && event.getClipDescription() != null
                        && event.getClipDescription().hasMimeType("image/*");
            case DragEvent.ACTION_DROP:
                if (!bounds.contains(event.getX(), event.getY())) return false;
                Uri[] uris = selection(event.getClipData());
                if (uris == null) return false;
                DragAndDropPermissions grant = owner.requestDragAndDropPermissions(event);
                if (grant == null) {
                    owner.event("imageError", "The source app didn’t share access to this image.");
                    return false;
                }
                return submit(uris, grant::release, (int) event.getX(), (int) event.getY());
            default:
                return true;
        }
    }

    // Use the filled part of the stream without duplicating up to 32 MiB.
    private static final class Encoded extends ByteArrayOutputStream {
        ByteBuffer buffer() { return ByteBuffer.wrap(buf, 0, count); }
    }

    // Called only from a native worker. ImageDecoder handles EXIF rotation
    // and decodes straight to a bounded software bitmap on Android 9+.
    int[] read(String key, int index) throws IOException {
        Pending job = pending;
        if (Looper.myLooper() == Looper.getMainLooper() || job == null
                || !job.key.equals(key) || index < 0 || index >= job.uris.length) {
            throw new IOException("Image request expired");
        }
        Uri uri = job.uris[index];
        ContentResolver resolver = owner.getContentResolver();
        String type = resolver.getType(uri);
        if (type != null && !type.startsWith("image/")) throw new IOException("Expected image");
        Encoded data = new Encoded();
        try (InputStream in = resolver.openInputStream(uri)) {
            Documents.copy(in, data, 32L * 1024 * 1024);
        }
        if (pending != job) throw new IOException("Image request expired");
        ImageDecoder.Source source = ImageDecoder.createSource(data.buffer());
        Bitmap image = ImageDecoder.decodeBitmap(source, (decoder, info, input) -> {
            int w = info.getSize().getWidth(), h = info.getSize().getHeight();
            if (w <= 0 || h <= 0 || Math.max(w, h) > 16384 || (long) w * h > 32L * 1024 * 1024) {
                throw new IllegalArgumentException("Invalid image dimensions");
            }
            int side = Math.max(w, h);
            if (side > 1536) {
                decoder.setTargetSize(Math.max(1, w * 1536 / side), Math.max(1, h * 1536 / side));
            }
            decoder.setAllocator(ImageDecoder.ALLOCATOR_SOFTWARE);
        });
        try {
            int w = image.getWidth(), h = image.getHeight();
            if (w > 1536 || h > 1536) throw new IOException("Image decode exceeded target");
            int[] result = new int[2 + w * h];
            result[0] = w;
            result[1] = h;
            image.getPixels(result, 2, w, 0, 0, w, h);
            return result;
        } finally {
            image.recycle();
        }
    }
}
