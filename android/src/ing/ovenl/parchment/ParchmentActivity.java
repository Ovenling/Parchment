package ing.ovenl.parchment;

import android.app.NativeActivity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Intent;
import android.media.AudioAttributes;
import android.media.AudioFormat;
import android.media.AudioTrack;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.system.Os;
import android.util.Base64;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowInsets;
import android.view.WindowManager;
import android.widget.Toast;
import java.util.concurrent.ConcurrentLinkedQueue;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import org.json.JSONArray;

/** Activity, document and keyboard callbacks run on the main thread. Forward
 * them to the native event loop without sharing mutable notebook state. */
public final class ParchmentActivity extends NativeActivity {
    private static native void wake();
    private final ConcurrentLinkedQueue<JSONArray> events = new ConcurrentLinkedQueue<>();
    private final Documents documents = new Documents();
    final ImageInput images = new ImageInput(this);
    private EditorInput input;
    private volatile CountDownLatch paused;
    private volatile int suspension;

    void event(String kind, String value) {
        events.add(new JSONArray().put(kind).put(value));
        wake();
    }

    @Override protected void onCreate(Bundle state) {
        try {
            String files = getFilesDir().getAbsolutePath();
            Os.setenv("HOME", files, true);
            Os.setenv("XDG_DATA_HOME", files, true);
            Os.setenv("XDG_CONFIG_HOME", files + "/config", true);
            Os.setenv("TMPDIR", getCacheDir().getAbsolutePath(), true);
        } catch (android.system.ErrnoException error) {
            throw new IllegalStateException("Could not initialize private storage", error);
        }
        System.loadLibrary("parchment");
        super.onCreate(state);
        input = new EditorInput(this);
        findViewById(android.R.id.content).setOnDragListener(images);
        addContentView(input, new ViewGroup.LayoutParams(1, 1));
        if (Build.VERSION.SDK_INT >= 30) {
            getWindow().setDecorFitsSystemWindows(false);
            getWindow().setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_NOTHING);
            View decor = getWindow().getDecorView();
            decor.setOnApplyWindowInsetsListener((view, insets) -> {
                android.graphics.Insets safe = insets.getInsets(WindowInsets.Type.systemBars()
                        | WindowInsets.Type.displayCutout() | WindowInsets.Type.ime());
                event("insets", new JSONArray().put(safe.left).put(safe.top)
                        .put(safe.right).put(safe.bottom).toString());
                return insets;
            });
            decor.requestApplyInsets();
        }
        if (Build.VERSION.SDK_INT >= 33) {
            setRecentsScreenshotEnabled(false);
            getOnBackInvokedDispatcher().registerOnBackInvokedCallback(
                    android.window.OnBackInvokedDispatcher.PRIORITY_DEFAULT, this::onBackPressed);
        }
    }

    @Override public void onBackPressed() { event("back", ""); }

    @Override protected void onResume() {
        super.onResume();
        event("resume", "");
    }

    @Override protected void onPause() {
        // Give the renderer a chance to drain edits before NativeActivity
        // suspends rendering. Never block the system on a slow database.
        CountDownLatch done = new CountDownLatch(1);
        input.finishComposition();
        images.close();
        paused = done;
        event("pause", Integer.toString(++suspension));
        try {
            done.await(450, TimeUnit.MILLISECONDS);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        }
        paused = null;
        super.onPause();
    }

    @Override protected void onDestroy() {
        images.close();
        documents.close();
        Reminders.clearSession(this);
        super.onDestroy();
    }

    @Override protected void onActivityResult(int request, int result, Intent data) {
        if (!documents.onActivityResult(request, result, data)) {
            super.onActivityResult(request, result, data);
        }
    }

    @Override public void onRequestPermissionsResult(int code, String[] permissions, int[] grants) {
        super.onRequestPermissionsResult(code, permissions, grants);
        Reminders.permissionsChanged(this, code);
        SyncSession.permissionsChanged(this, code, grants);
    }

    @Override public boolean dispatchKeyEvent(KeyEvent event) {
        if (images.focused() && (event.getKeyCode() == KeyEvent.KEYCODE_PASTE
                || (event.isCtrlPressed() && event.getKeyCode() == KeyEvent.KEYCODE_V))) {
            if (event.getAction() == KeyEvent.ACTION_DOWN && event.getRepeatCount() == 0) paste();
            return true;
        }
        return super.dispatchKeyEvent(event);
    }

    void paste() {
        ClipData data = getSystemService(ClipboardManager.class).getPrimaryClip();
        if (data == null || data.getItemCount() == 0 || images.paste(data)) return;
        CharSequence text = data.getItemAt(0).getText();
        if (text != null && text.length() > 0) event("paste", text.toString());
    }

    public int[] readImage(String key, int index) {
        try {
            return images.read(key, index);
        } catch (java.io.IOException | RuntimeException e) {
            return new int[0];
        }
    }

    private void open(String url) {
        Uri uri = Uri.parse(url);
        String scheme = uri.getScheme();
        if (!"https".equalsIgnoreCase(scheme) && !"http".equalsIgnoreCase(scheme)
                && !"mailto".equalsIgnoreCase(scheme)) return;
        try {
            startActivity(new Intent(Intent.ACTION_VIEW, uri).addCategory(Intent.CATEGORY_BROWSABLE));
        } catch (android.content.ActivityNotFoundException e) {
            Toast.makeText(this, "No app can open this link", Toast.LENGTH_SHORT).show();
        }
    }

    private static void play(String samples) {
        byte[] pcm = Base64.decode(samples, Base64.DEFAULT);
        AudioTrack track = new AudioTrack.Builder()
                .setAudioAttributes(new AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_ASSISTANCE_SONIFICATION)
                    .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION).build())
                .setAudioFormat(new AudioFormat.Builder().setSampleRate(48000)
                    .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                    .setChannelMask(AudioFormat.CHANNEL_OUT_MONO).build())
                .setTransferMode(AudioTrack.MODE_STREAM)
                .setBufferSizeInBytes(Math.max(4096, AudioTrack.getMinBufferSize(48000,
                    AudioFormat.CHANNEL_OUT_MONO, AudioFormat.ENCODING_PCM_16BIT))).build();
        try {
            track.play();
            track.write(pcm, 0, pcm.length);
            track.stop();
        } finally {
            track.release();
        }
    }

    // Called via JNI on the Rust render thread and background workers.
    public String call(String method, String payload) throws Exception {
        if (method.startsWith("sync.")) return SyncJob.call(this, method, payload);
        switch (method) {
            case "files": return getFilesDir().getAbsolutePath();
            case "poll":
                if (events.isEmpty()) return "[]";
                JSONArray batch = new JSONArray();
                JSONArray item;
                while ((item = events.poll()) != null) batch.put(item);
                return batch.toString();
            case "paused":
                CountDownLatch latch = paused;
                if (latch != null && payload.equals(Integer.toString(suspension))) latch.countDown();
                break;
            case "background": runOnUiThread(() -> moveTaskToBack(true)); break;
            case "copy":
                runOnUiThread(() -> getSystemService(ClipboardManager.class)
                        .setPrimaryClip(ClipData.newPlainText("Parchment", payload)));
                break;
            case "paste": runOnUiThread(this::paste); break;
            case "imageTarget":
                JSONArray target = new JSONArray(payload);
                runOnUiThread(() -> {
                    boolean wasFocused = images.focused();
                    images.target(target);
                    if (wasFocused != images.focused()) input.refreshContentTypes();
                });
                break;
            case "releaseImages": runOnUiThread(() -> images.release(payload)); break;
            case "url": runOnUiThread(() -> open(payload)); break;
            case "keyboard": runOnUiThread(() -> input.keyboard(payload)); break;
            case "showKeyboard": runOnUiThread(input::showKeyboard); break;
            case "secret.get": case "secret.set": return Secrets.call(this, method, payload);
            case "documents": return documents.call(this, payload);
            case "pdf": return Pdf.call(this, payload);
            case "reminders": return Reminders.call(this, payload);
            case "sound": play(payload); break;
            case "error":
                runOnUiThread(() -> Toast.makeText(this, payload, Toast.LENGTH_LONG).show());
                break;
            default: throw new IllegalArgumentException("Unknown Android request");
        }
        return "";
    }
}
