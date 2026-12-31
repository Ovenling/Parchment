package ing.ovenl.parchment;

import android.os.Bundle;
import android.text.InputType;
import android.view.KeyEvent;
import android.view.View;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputContentInfo;
import android.view.inputmethod.InputMethodManager;
import org.json.JSONArray;

/** A focus target above the native surface, never a second copy of the note. */
final class EditorInput extends View {
    private final ParchmentActivity owner;
    private String mode = "hide";
    private Connection current;

    EditorInput(ParchmentActivity activity) {
        super(activity);
        owner = activity;
        setFocusableInTouchMode(true);
        setImportantForAutofill(IMPORTANT_FOR_AUTOFILL_NO);
    }

    void keyboard(String next) {
        current = null;
        mode = next;
        InputMethodManager manager = owner.getSystemService(InputMethodManager.class);
        if (mode.equals("hide")) {
            manager.hideSoftInputFromWindow(getWindowToken(), 0);
            clearFocus();
        } else {
            requestFocus();
            manager.restartInput(this);
            showKeyboard();
        }
    }

    void refreshContentTypes() {
        if (current != null) owner.getSystemService(InputMethodManager.class).restartInput(this);
    }

    void showKeyboard() {
        owner.getSystemService(InputMethodManager.class)
                .showSoftInput(this, InputMethodManager.SHOW_IMPLICIT);
    }

    void finishComposition() {
        if (current != null) current.finishComposingText();
    }

    @Override public boolean onCheckIsTextEditor() { return !mode.equals("hide"); }

    @Override public InputConnection onCreateInputConnection(EditorInfo info) {
        if (!onCheckIsTextEditor()) return null;
        info.inputType = InputType.TYPE_CLASS_TEXT | (mode.equals("password")
                ? InputType.TYPE_TEXT_VARIATION_PASSWORD
                : InputType.TYPE_TEXT_FLAG_MULTI_LINE | InputType.TYPE_TEXT_FLAG_CAP_SENTENCES);
        if (mode.equals("pin")) {
            info.inputType = InputType.TYPE_CLASS_NUMBER | InputType.TYPE_NUMBER_VARIATION_PASSWORD;
        }
        info.imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI | EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
                | (mode.equals("text") ? EditorInfo.IME_ACTION_NONE : EditorInfo.IME_ACTION_DONE);
        if (mode.equals("text") && owner.images.focused()) {
            info.contentMimeTypes = new String[]{"image/*"};
        }
        info.initialSelStart = info.initialSelEnd = 0;
        current = new Connection();
        return current;
    }

    private final class Connection extends BaseInputConnection {
        private String composing = "";

        Connection() { super(EditorInput.this, true); }

        @Override public boolean setComposingText(CharSequence text, int cursor) {
            if (this != current) return false;
            composing = text.toString();
            owner.event("preedit", composing);
            return true;
        }

        @Override public boolean finishComposingText() {
            if (this == current && !composing.isEmpty()) commitText(composing, 1);
            return true;
        }

        @Override public boolean commitText(CharSequence text, int cursor) {
            if (this != current) return false;
            boolean pending = !composing.isEmpty();
            composing = "";
            if ("\n".contentEquals(text)) {
                owner.event("key", "Enter");
            } else {
                owner.event(pending ? "commit" : "text", text.toString());
            }
            return true;
        }

        @Override public boolean deleteSurroundingText(int before, int after) {
            if (before == 1 && after == 0) owner.event("key", "Backspace");
            else owner.event("delete", new JSONArray().put(before).put(after).toString());
            return true;
        }

        @Override public boolean deleteSurroundingTextInCodePoints(int before, int after) {
            return deleteSurroundingText(before, after);
        }

        @Override public boolean performEditorAction(int action) {
            finishComposingText();
            owner.event("key", "Enter");
            return true;
        }

        @Override public boolean sendKeyEvent(KeyEvent event) {
            if (event.getAction() != KeyEvent.ACTION_DOWN) return true;
            switch (event.getKeyCode()) {
                case KeyEvent.KEYCODE_DEL: owner.event("key", "Backspace"); break;
                case KeyEvent.KEYCODE_ENTER: return performEditorAction(EditorInfo.IME_ACTION_DONE);
                case KeyEvent.KEYCODE_DPAD_LEFT: owner.event("key", "ArrowLeft"); break;
                case KeyEvent.KEYCODE_DPAD_RIGHT: owner.event("key", "ArrowRight"); break;
                default:
                    int c = event.getUnicodeChar();
                    if (c > 0) owner.event("text", new String(Character.toChars(c)));
            }
            return true;
        }

        @Override public boolean commitContent(InputContentInfo content, int flags, Bundle opts) {
            return this == current && mode.equals("text") && owner.images.commit(content, flags);
        }

        @Override public boolean performContextMenuAction(int id) {
            switch (id) {
                case android.R.id.cut: owner.event("cut", ""); return true;
                case android.R.id.copy: owner.event("copy", ""); return true;
                case android.R.id.paste: owner.paste(); return true;
                default: return false;
            }
        }
    }
}
