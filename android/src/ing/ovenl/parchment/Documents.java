package ing.ovenl.parchment;

import android.app.Activity;
import android.content.ClipData;
import android.content.ContentProvider;
import android.content.ContentResolver;
import android.content.ContentValues;
import android.content.Context;
import android.content.Intent;
import android.database.Cursor;
import android.database.MatrixCursor;
import android.net.Uri;
import android.os.Looper;
import android.os.ParcelFileDescriptor;
import android.provider.OpenableColumns;
import android.webkit.MimeTypeMap;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileNotFoundException;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.List;
import java.util.Locale;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ExecutionException;

/** System document picker. Only the activity and its result callback run on the UI thread. */
public final class Documents {
    private static final int REQUEST = 0x5044;
    static final String AUTHORITY = "ing.ovenl.parchment.attachments";
    private static final String BINARY = "application/octet-stream";

    // Accessed only on the main thread.
    private CompletableFuture<Intent> pending;
    private boolean closed;

    String call(Activity activity, String payload) throws Exception {
        if (Looper.myLooper() == Looper.getMainLooper()) {
            throw new IllegalStateException("Run document operations on a worker");
        }
        JSONObject request = new JSONObject(payload);
        switch (request.getString("action")) {
            case "cache":
                return activity.getCacheDir().getAbsolutePath();
            case "open":
                return open(activity, request);
            case "save":
                return save(activity, request);
            case "view":
                File directory = staging(activity, new File(request.getString("directory")));
                String name = safeName(request.getString("name"));
                Uri uri = new Uri.Builder().scheme("content").authority(AUTHORITY)
                        .appendPath(directory.getName()).appendPath(name).build();
                Intent view = new Intent(Intent.ACTION_VIEW)
                        .setDataAndType(uri, mime(name))
                        .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
                launch(activity, view, false);
                return "";
            default:
                throw new IllegalArgumentException("Unknown document operation");
        }
    }

    private Intent launch(Activity activity, Intent intent, boolean forResult) throws Exception {
        CompletableFuture<Intent> reply = new CompletableFuture<>();
        activity.runOnUiThread(() -> {
            if (closed || activity.isFinishing() || activity.isDestroyed()) {
                reply.complete(null);
            } else if (pending != null) {
                reply.completeExceptionally(new IOException("Finish the current file selection first"));
            } else {
                try {
                    if (forResult) {
                        pending = reply;
                        activity.startActivityForResult(intent, REQUEST);
                    } else {
                        activity.startActivity(intent);
                        reply.complete(null);
                    }
                } catch (RuntimeException e) {
                    pending = null;
                    reply.completeExceptionally(e);
                }
            }
        });
        try {
            return reply.get();
        } catch (ExecutionException e) {
            throw new IOException(e.getCause().getMessage(), e.getCause());
        }
    }

    boolean onActivityResult(int requestCode, int resultCode, Intent data) {
        if (requestCode != REQUEST || pending == null) return false;
        CompletableFuture<Intent> reply = pending;
        pending = null;
        if (reply != null) {
            if (resultCode == Activity.RESULT_CANCELED) {
                reply.complete(null);
            } else if (resultCode != Activity.RESULT_OK || data == null) {
                reply.completeExceptionally(new IOException("File picker returned no document"));
            } else {
                reply.complete(data);
            }
        }
        return true;
    }

    void close() {
        closed = true;
        if (pending != null) pending.complete(null);
        pending = null;
    }

    private static File staging(Context context, File directory) throws IOException {
        File canonical = directory.getCanonicalFile();
        if (!context.getCacheDir().getCanonicalFile().equals(canonical.getParentFile())
                || !canonical.getName().startsWith("parchment-") || !canonical.isDirectory()) {
            throw new IOException("Invalid transfer directory");
        }
        return canonical;
    }

    private static Uri document(Uri uri) throws IOException {
        if (uri == null || !"content".equals(uri.getScheme()) || AUTHORITY.equals(uri.getAuthority())) {
            throw new IOException("Choose a document from the system file picker");
        }
        return uri;
    }

    private static String safeName(String original) {
        String name = original.replaceAll("[/\\\\\\p{Cntrl}]", "_").trim();
        if (name.isEmpty() || name.equals(".") || name.equals("..")) return "attachment";
        return name;
    }

    private static String mime(String name) {
        String extension = name.substring(name.lastIndexOf('.') + 1).toLowerCase(Locale.ROOT);
        String type = MimeTypeMap.getSingleton().getMimeTypeFromExtension(extension);
        return type == null ? BINARY : type;
    }

    private static final class Metadata {
        String name;
        long size = -1;

        Metadata(ContentResolver resolver, Uri uri, String fallback) {
            name = fallback;
            String[] columns = {OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE};
            try (Cursor rows = resolver.query(uri, columns, null, null, null)) {
                if (rows == null || !rows.moveToFirst()) return;
                int filename = rows.getColumnIndex(OpenableColumns.DISPLAY_NAME);
                int length = rows.getColumnIndex(OpenableColumns.SIZE);
                if (filename >= 0 && !rows.isNull(filename)) name = safeName(rows.getString(filename));
                if (length >= 0 && !rows.isNull(length)) size = rows.getLong(length);
            } catch (RuntimeException ignored) {
                // A provider may support streaming without exposing metadata.
            }
        }
    }

    static long copy(InputStream in, OutputStream out, long limit) throws IOException {
        if (in == null || out == null) throw new IOException("Document provider unavailable");
        byte[] buffer = new byte[64 * 1024];
        long copied = 0;
        for (int count; (count = in.read(buffer)) != -1;) {
            if (count > limit - copied) {
                throw new IOException("Selection exceeds the allowed size");
            }
            out.write(buffer, 0, count);
            copied += count;
        }
        return copied;
    }

    private String open(Activity activity, JSONObject request) throws Exception {
        File directory = staging(activity, new File(request.getString("directory")));
        int maxCount = request.getInt("count");
        long maxFile = request.getLong("max_file");
        long remaining = request.getLong("max_batch");
        JSONArray types = request.getJSONArray("types");
        Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE)
                .setType(types.length() == 1 ? types.getString(0) : "*/*")
                .putExtra(Intent.EXTRA_ALLOW_MULTIPLE, maxCount > 1);
        if (types.length() > 1) {
            String[] filters = new String[types.length()];
            for (int i = 0; i < filters.length; ++i) filters[i] = types.getString(i);
            intent.putExtra(Intent.EXTRA_MIME_TYPES, filters);
        }
        Intent result = launch(activity, intent, true);
        if (result == null) return "";
        ClipData clip = result.getClipData();
        int count = clip == null ? 1 : clip.getItemCount();
        if (count < 1 || count > maxCount) {
            throw new IOException("Choose between 1 and " + maxCount + " files");
        }
        ContentResolver resolver = activity.getContentResolver();
        JSONArray names = new JSONArray();
        for (int i = 0; i < count; ++i) {
            Uri uri = document(clip == null ? result.getData() : clip.getItemAt(i).getUri());
            Metadata metadata = new Metadata(resolver, uri, "attachment");
            long limit = Math.min(maxFile, remaining);
            if (metadata.size > limit) throw new IOException("Selection exceeds the allowed size");
            // Per-item directories preserve ordering and duplicate display names.
            File item = new File(directory, Integer.toString(i));
            if (!item.mkdir()) throw new IOException("Could not stage the selected file");
            try (InputStream in = resolver.openInputStream(uri);
                 OutputStream out = new FileOutputStream(new File(item, metadata.name))) {
                long bytes = copy(in, out, limit);
                if (metadata.size > 0 && bytes != metadata.size) {
                    throw new IOException("Could not read all of " + metadata.name);
                }
                remaining -= bytes;
            }
            names.put(metadata.name);
        }
        return names.toString();
    }

    private String save(Activity activity, JSONObject request) throws Exception {
        File source = new File(request.getString("path")).getCanonicalFile();
        staging(activity, source.getParentFile());
        if (!source.isFile()) throw new IOException("The file to export is missing");
        String name = safeName(request.getString("name"));
        String type = request.getString("mime");
        Intent intent = new Intent(Intent.ACTION_CREATE_DOCUMENT)
                .addCategory(Intent.CATEGORY_OPENABLE)
                .setType(type.isEmpty() ? mime(name) : type)
                .putExtra(Intent.EXTRA_TITLE, name);
        // Hold the staged file open while the picker is in front. Android may
        // reclaim cache entries while the application is paused.
        try (FileInputStream in = new FileInputStream(source)) {
            long size = in.getChannel().size();
            Intent result = launch(activity, intent, true);
            if (result == null) return "";
            Uri uri = document(result.getData());
            ContentResolver resolver = activity.getContentResolver();
            Metadata target = new Metadata(resolver, uri, name);
            if (target.size > 0) throw new IOException("Choose a new filename for this export");
            try (OutputStream out = resolver.openOutputStream(uri, "w")) {
                if (copy(in, out, size) != size) throw new IOException("Incomplete export");
            }
            return target.name;
        }
    }

    /** Only explicit cache grants are accessible. Attachments remain read-only. */
    public static final class Viewer extends ContentProvider {
        @Override public boolean onCreate() { return true; }

        private File resolve(Uri uri) throws FileNotFoundException {
            List<String> parts = uri.getPathSegments();
            if (!AUTHORITY.equals(uri.getAuthority()) || parts.size() != 2
                    || !safeName(parts.get(0)).equals(parts.get(0))) {
                throw new FileNotFoundException();
            }
            try {
                File root = staging(getContext(), new File(getContext().getCacheDir(), parts.get(0)));
                File file = new File(root, "document");
                if (file.isFile() && file.equals(file.getCanonicalFile())) return file;
            } catch (IOException ignored) {
                // The workspace may have closed while another app was starting.
            }
            throw new FileNotFoundException("The attachment is no longer open");
        }

        @Override public ParcelFileDescriptor openFile(Uri uri, String mode) throws FileNotFoundException {
            File file = resolve(uri);
            if (!"r".equals(mode)) {
                throw new FileNotFoundException("Read only");
            }
            return ParcelFileDescriptor.open(file, ParcelFileDescriptor.parseMode(mode));
        }

        @Override public String getType(Uri uri) {
            String name = uri.getLastPathSegment();
            return name == null ? BINARY : mime(name);
        }

        @Override public Cursor query(Uri uri, String[] projection, String selection,
                                      String[] args, String sortOrder) {
            String[] columns = projection != null ? projection
                    : new String[]{OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE};
            MatrixCursor cursor = new MatrixCursor(columns);
            try {
                File file = resolve(uri);
                MatrixCursor.RowBuilder row = cursor.newRow();
                for (String column : columns) {
                    if (OpenableColumns.DISPLAY_NAME.equals(column)) row.add(uri.getLastPathSegment());
                    else if (OpenableColumns.SIZE.equals(column)) row.add(file.length());
                    else row.add(null);
                }
            } catch (FileNotFoundException ignored) {
                // No matching entry.
            }
            return cursor;
        }

        @Override public Uri insert(Uri uri, ContentValues values) { throw new UnsupportedOperationException(); }
        @Override public int update(Uri uri, ContentValues values, String where, String[] args) {
            throw new UnsupportedOperationException();
        }
        @Override public int delete(Uri uri, String where, String[] args) { throw new UnsupportedOperationException(); }
    }
}
