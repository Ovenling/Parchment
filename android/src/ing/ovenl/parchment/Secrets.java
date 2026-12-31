package ing.ovenl.parchment;

import android.content.Context;
import android.content.SharedPreferences;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.util.Base64;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.security.KeyStore;
import java.security.MessageDigest;
import java.util.Arrays;

import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;

/** Only ciphertext and opaque slot names enter the app's private preferences. */
final class Secrets {
    private static final String PROVIDER = "AndroidKeyStore";
    private static final String ALIAS = "ing.ovenl.parchment.secrets.v1";
    private static final String CIPHER = "AES/GCM/NoPadding";
    private static final int IV_BYTES = 12;
    private static final int TAG_BITS = 128;

    private Secrets() {}

    private static SecretKey key(boolean create) throws GeneralSecurityException, IOException {
        KeyStore store = KeyStore.getInstance(PROVIDER);
        store.load(null);
        SecretKey key = (SecretKey) store.getKey(ALIAS, null);
        if (key != null) return key;
        if (!create) throw new GeneralSecurityException("Device key unavailable");
        KeyGenerator generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, PROVIDER);
        generator.init(new KeyGenParameterSpec.Builder(ALIAS,
                KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                .setKeySize(256)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setRandomizedEncryptionRequired(true)
                .build());
        return generator.generateKey();
    }

    private static String slot(byte[] name) throws GeneralSecurityException {
        return Base64.encodeToString(MessageDigest.getInstance("SHA-256").digest(name), Base64.NO_WRAP);
    }

    private static String seal(byte[] name, String value) throws GeneralSecurityException, IOException {
        Cipher cipher = Cipher.getInstance(CIPHER);
        // AndroidKeyStore generates a fresh random IV on each encryption.
        cipher.init(Cipher.ENCRYPT_MODE, key(true));
        cipher.updateAAD(name);
        byte[] iv = cipher.getIV();
        if (iv.length != IV_BYTES) throw new GeneralSecurityException("Invalid device key IV");
        byte[] clear = value.getBytes(StandardCharsets.UTF_8);
        try {
            byte[] encrypted = cipher.doFinal(clear);
            byte[] record = Arrays.copyOf(iv, IV_BYTES + encrypted.length);
            System.arraycopy(encrypted, 0, record, IV_BYTES, encrypted.length);
            return Base64.encodeToString(record, Base64.NO_WRAP);
        } finally {
            Arrays.fill(clear, (byte) 0);
        }
    }

    private static String open(byte[] name, String encoded) throws GeneralSecurityException, IOException {
        byte[] record = Base64.decode(encoded, Base64.NO_WRAP);
        if (record.length < IV_BYTES + TAG_BITS / 8) {
            throw new GeneralSecurityException("Invalid encrypted record");
        }
        Cipher cipher = Cipher.getInstance(CIPHER);
        cipher.init(Cipher.DECRYPT_MODE, key(false), new GCMParameterSpec(TAG_BITS, record, 0, IV_BYTES));
        cipher.updateAAD(name);
        byte[] clear = cipher.doFinal(record, IV_BYTES, record.length - IV_BYTES);
        try {
            return JSONObject.quote(new String(clear, StandardCharsets.UTF_8));
        } finally {
            Arrays.fill(clear, (byte) 0);
        }
    }

    // Serialize initial key creation and make writes durable before the Rust
    // caller commits a dependent PIN configuration or reports success.
    static synchronized String call(Context context, String method, String payload) throws Exception {
        SharedPreferences prefs = context.getSharedPreferences("secrets_v1", Context.MODE_PRIVATE);
        if ("secret.get".equals(method)) {
            byte[] name = payload.getBytes(StandardCharsets.UTF_8);
            String stored = prefs.getString(slot(name), null);
            return stored == null ? "null" : open(name, stored);
        }
        if (!"secret.set".equals(method)) throw new IllegalArgumentException("Unknown secret operation");
        JSONArray pair;
        try {
            pair = new JSONArray(payload);
        } catch (JSONException error) {
            // JSON parser diagnostics can contain the original payload.
            throw new IllegalArgumentException("Invalid secret request");
        }
        if (pair.length() != 2 || !(pair.opt(0) instanceof String)
                || (!pair.isNull(1) && !(pair.opt(1) instanceof String))) {
            throw new IllegalArgumentException("Invalid secret request");
        }
        byte[] name = pair.getString(0).getBytes(StandardCharsets.UTF_8);
        SharedPreferences.Editor editor = prefs.edit();
        if (pair.isNull(1)) editor.remove(slot(name));
        else editor.putString(slot(name), seal(name, pair.getString(1)));
        if (!editor.commit()) throw new IOException("Could not save the device secret");
        return "";
    }
}
