package ing.ovenl.parchment;

import android.app.Activity;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.Typeface;
import android.graphics.pdf.PdfDocument;
import android.graphics.pdf.PdfRenderer;
import android.graphics.pdf.content.PdfPageTextContent;
import android.os.Build;
import android.os.Bundle;
import android.os.CancellationSignal;
import android.os.ParcelFileDescriptor;
import android.os.SystemClock;
import android.print.PageRange;
import android.print.PrintAttributes;
import android.print.PrintDocumentAdapter;
import android.print.PrintDocumentInfo;
import android.print.PrintManager;
import android.text.SpannableStringBuilder;
import android.text.Spanned;
import android.text.StaticLayout;
import android.text.TextPaint;
import android.text.TextUtils;
import android.text.style.RelativeSizeSpan;
import android.text.style.StyleSpan;

import org.json.JSONObject;

import java.io.BufferedOutputStream;
import java.io.IOException;
import java.io.InputStreamReader;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.concurrent.FutureTask;

/** Called by the existing page render and text index workers, never the UI thread. */
final class Pdf {
    static String call(Activity activity, String payload) throws Exception {
        JSONObject request = new JSONObject(payload);
        if (request.has("action")) {
            publish(activity, request);
            return "";
        }
        boolean text = request.isNull("page");
        if (text && Build.VERSION.SDK_INT < 35) return "unsupported";

        // Rust owns both descriptors. PdfRenderer and AutoCloseOutputStream
        // take ownership of their own duplicates, including on cancellation.
        try (ParcelFileDescriptor source = ParcelFileDescriptor.fromFd(request.getInt("input"));
             PdfRenderer pdf = new PdfRenderer(source);
             OutputStream out = new BufferedOutputStream(new ParcelFileDescriptor.AutoCloseOutputStream(
                     ParcelFileDescriptor.fromFd(request.getInt("output"))))) {
            int count = pdf.getPageCount();
            if (text) {
                if (count > request.getInt("maxPages")) {
                    throw new IOException("PDF has too many pages to search");
                }
                Text.extract(activity, pdf, out, request.getLong("limit"));
            } else {
                int number = request.getInt("page");
                if (number < 1 || number > count) throw new IOException("Page number outside this PDF");
                try (PdfRenderer.Page page = pdf.openPage(number - 1)) {
                    render(page, out, request.getInt("edge"));
                }
            }
            return Integer.toString(count);
        } catch (SecurityException e) {
            throw new IOException("This PDF is password-protected", e);
        }
    }

    private static void publish(Activity activity, JSONObject request) throws Exception {
        String title = request.getString("title");
        String name = request.getString("name");
        SpannableStringBuilder text = new SpannableStringBuilder(title);
        text.setSpan(new RelativeSizeSpan(1.85f), 0, title.length(), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        text.setSpan(new StyleSpan(Typeface.BOLD), 0, title.length(), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        text.append("\n\n");
        try (InputStreamReader reader = new InputStreamReader(new ParcelFileDescriptor.AutoCloseInputStream(
                ParcelFileDescriptor.fromFd(request.getInt("input"))), StandardCharsets.UTF_8)) {
            char[] buffer = new char[8192];
            for (int n; (n = reader.read(buffer)) != -1;) text.append(new String(buffer, 0, n));
        }
        PrintAttributes defaults = new PrintAttributes.Builder()
                .setMediaSize(PrintAttributes.MediaSize.ISO_A4)
                .setMinMargins(PrintAttributes.Margins.NO_MARGINS).build();
        if ("print".equals(request.getString("action"))) {
            FutureTask<Void> start = new FutureTask<>(() -> {
                PrintManager service = activity.getSystemService(PrintManager.class);
                if (service == null || service.print(name, new Adapter(name, title, text), defaults) == null) {
                    throw new IOException("Android print service is unavailable");
                }
                return null;
            });
            activity.runOnUiThread(start);
            start.get();
        } else {
            try (OutputStream out = new ParcelFileDescriptor.AutoCloseOutputStream(
                    ParcelFileDescriptor.fromFd(request.getInt("output")))) {
                new Sheets(title, text, defaults).write(out, new PageRange[]{PageRange.ALL_PAGES},
                        new CancellationSignal());
            }
        }
    }

    /** Both Save and Print use the same line boundaries, in PDF points. */
    private static final class Sheets {
        final String title;
        final int width, height, left, top, contentWidth, contentHeight;
        final StaticLayout layout;
        final ArrayList<Integer> breaks = new ArrayList<>();

        Sheets(String title, CharSequence text, PrintAttributes attributes) throws IOException {
            this.title = title;
            PrintAttributes.MediaSize paper = attributes.getMediaSize();
            PrintAttributes.Margins margins = attributes.getMinMargins();
            if (paper == null) paper = PrintAttributes.MediaSize.ISO_A4;
            if (margins == null) margins = PrintAttributes.Margins.NO_MARGINS;
            width = Math.round(paper.getWidthMils() * 0.072f);
            height = Math.round(paper.getHeightMils() * 0.072f);
            left = margin(margins.getLeftMils());
            top = margin(margins.getTopMils());
            contentWidth = width - left - margin(margins.getRightMils());
            contentHeight = height - top - margin(margins.getBottomMils()) - 26;
            if (contentWidth < 72 || contentHeight < 72) throw new IOException("Select a larger paper size");
            TextPaint body = new TextPaint(Paint.ANTI_ALIAS_FLAG);
            body.setColor(0xff202731);
            body.setTextSize(11.5f);
            layout = StaticLayout.Builder.obtain(text, 0, text.length(), body, contentWidth)
                    .setLineSpacing(3, 1).build();
            int start = 0;
            breaks.add(start);
            for (int line = 0; line < layout.getLineCount(); ++line) {
                if (layout.getLineBottom(line) - start > contentHeight) {
                    start = layout.getLineTop(line);
                    breaks.add(start);
                }
            }
            breaks.add(layout.getHeight());
        }

        private static int margin(int mils) { return Math.max(36, (int) Math.ceil(mils * 0.072)); }
        int count() { return breaks.size() - 1; }

        void write(OutputStream out, PageRange[] ranges, CancellationSignal cancel) throws IOException {
            TextPaint footer = new TextPaint(Paint.ANTI_ALIAS_FLAG);
            footer.setColor(0xff596576);
            footer.setTextSize(9);
            String caption = TextUtils.ellipsize(title, footer, contentWidth - 64,
                    TextUtils.TruncateAt.END).toString();
            PdfDocument document = new PdfDocument();
            try {
                for (int i = 0; i < count(); ++i) {
                    cancel.throwIfCanceled();
                    boolean selected = false;
                    for (PageRange range : ranges) {
                        if (range.getStart() <= i && i <= range.getEnd()) selected = true;
                    }
                    if (!selected) continue;
                    PdfDocument.Page page = document.startPage(
                            new PdfDocument.PageInfo.Builder(width, height, i).create());
                    try {
                        Canvas canvas = page.getCanvas();
                        canvas.translate(left, top);
                        canvas.save();
                        canvas.clipRect(0, 0, contentWidth, breaks.get(i + 1) - breaks.get(i));
                        canvas.translate(0, -breaks.get(i));
                        layout.draw(canvas);
                        canvas.restore();
                        String position = (i + 1) + " / " + count();
                        canvas.drawText(caption, 0, contentHeight + 22, footer);
                        canvas.drawText(position, contentWidth - footer.measureText(position),
                                contentHeight + 22, footer);
                    } finally {
                        document.finishPage(page);
                    }
                }
                cancel.throwIfCanceled();
                document.writeTo(out);
            } finally {
                document.close();
            }
        }
    }

    private static final class Adapter extends PrintDocumentAdapter {
        final String name, title;
        final CharSequence text;
        volatile Sheets sheets;

        Adapter(String name, String title, CharSequence text) {
            this.name = name;
            this.title = title;
            this.text = text;
        }

        @Override public void onLayout(PrintAttributes old, PrintAttributes current,
                CancellationSignal cancel, LayoutResultCallback callback, Bundle extras) {
            new Thread(() -> {
                try {
                    cancel.throwIfCanceled();
                    Sheets next = new Sheets(title, text, current);
                    cancel.throwIfCanceled();
                    sheets = next;
                    PrintDocumentInfo info = new PrintDocumentInfo.Builder(name)
                            .setContentType(PrintDocumentInfo.CONTENT_TYPE_DOCUMENT)
                            .setPageCount(next.count()).build();
                    callback.onLayoutFinished(info, !current.equals(old));
                } catch (Exception e) {
                    if (cancel.isCanceled()) callback.onLayoutCancelled();
                    else callback.onLayoutFailed(e.getMessage());
                }
            }, "Parchment print layout").start();
        }

        @Override public void onWrite(PageRange[] ranges, ParcelFileDescriptor destination,
                CancellationSignal cancel, WriteResultCallback callback) {
            Sheets snapshot = sheets;
            new Thread(() -> {
                try (OutputStream out = new ParcelFileDescriptor.AutoCloseOutputStream(destination)) {
                    snapshot.write(out, ranges, cancel);
                } catch (Exception e) {
                    if (cancel.isCanceled()) callback.onWriteCancelled();
                    else callback.onWriteFailed(e.getMessage());
                    return;
                }
                if (cancel.isCanceled()) callback.onWriteCancelled();
                else callback.onWriteFinished(ranges);
            }, "Parchment print output").start();
        }
    }

    private static void render(PdfRenderer.Page page, OutputStream out, int edge) throws IOException {
        int w = page.getWidth(), h = page.getHeight();
        if (w <= 0 || h <= 0 || edge < 1 || edge > 3072) {
            throw new IOException("Invalid PDF page dimensions");
        }
        double scale = (double) edge / Math.max(w, h);
        int width = Math.max(1, (int) Math.round(w * scale));
        int height = Math.max(1, (int) Math.round(h * scale));
        Bitmap image = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888);
        try {
            image.eraseColor(Color.WHITE);
            page.render(image, null, null, PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY);
            if (!image.compress(Bitmap.CompressFormat.PNG, 100, out)) {
                throw new IOException("Could not encode PDF page");
            }
        } finally {
            image.recycle();
        }
    }

    // Keep references to API 35 text classes out of the page renderer on older releases.
    private static final class Text {
        static void extract(Activity activity, PdfRenderer pdf, OutputStream out, long remaining)
                throws IOException {
            long deadline = SystemClock.elapsedRealtime() + 15_000;
            for (int i = 0; i < pdf.getPageCount(); ++i) {
                if (activity.isDestroyed() || SystemClock.elapsedRealtime() > deadline) {
                    throw new IOException("PDF text extraction stopped or timed out");
                }
                try (PdfRenderer.Page page = pdf.openPage(i)) {
                    for (PdfPageTextContent part : page.getTextContents()) {
                        String text = part.getText().replace('\f', ' ');
                        byte[] bytes = text.getBytes(StandardCharsets.UTF_8);
                        remaining -= bytes.length + 1L;
                        if (remaining < 0) throw new IOException("PDF text exceeds the size limit");
                        out.write(bytes);
                        out.write(' ');
                    }
                }
                // Preserve blank sheets so the Rust FTS index uses the viewer's page numbers.
                if (--remaining < 0) throw new IOException("PDF text exceeds the size limit");
                out.write('\f');
            }
        }
    }
}
