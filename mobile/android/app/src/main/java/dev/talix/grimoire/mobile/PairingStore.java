package dev.talix.grimoire.mobile;

import android.content.Context;
import android.content.SharedPreferences;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.util.Base64;

import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.security.Key;
import java.security.KeyStore;

import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;

/**
 * Keeps the paired Mac's origin and token, encrypted with an AES-GCM key that never leaves the
 * Android Keystore. Call it off the main thread.
 */
final class PairingStore {
    static final class Pairing {
        final String origin;
        final String token;

        Pairing(String origin, String token) {
            this.origin = origin;
            this.token = token;
        }
    }

    private static final String KEYSTORE = "AndroidKeyStore";
    private static final String ALIAS = "grimoire-pairing";
    private static final String ENTRY = "pairing.v1";
    private static final byte[] AAD = "grimoire pairing v1".getBytes(StandardCharsets.UTF_8);

    private final SharedPreferences prefs;

    PairingStore(Context context) {
        prefs = context.getSharedPreferences("pairing", Context.MODE_PRIVATE);
    }

    /** The saved pairing, or null. A pairing that no longer decrypts is dropped. */
    Pairing load() {
        String saved = prefs.getString(ENTRY, null);
        if (saved == null) return null;
        try {
            String[] parts = saved.split(":", 2);
            byte[] iv = Base64.decode(parts[0], Base64.NO_WRAP);
            byte[] sealed = Base64.decode(parts[1], Base64.NO_WRAP);
            Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
            cipher.init(Cipher.DECRYPT_MODE, key(false), new GCMParameterSpec(128, iv));
            cipher.updateAAD(AAD);
            String plain = new String(cipher.doFinal(sealed), StandardCharsets.UTF_8);
            String[] fields = plain.split("\n", 2);
            String origin = Rules.macOrigin(fields[0]);
            if (fields.length != 2 || origin == null || !Rules.token(fields[1])) throw new GeneralSecurityException("bad pairing");
            return new Pairing(origin, fields[1]);
        } catch (GeneralSecurityException | RuntimeException e) {
            clear();
            return null;
        }
    }

    void save(Pairing pairing) throws GeneralSecurityException {
        Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
        cipher.init(Cipher.ENCRYPT_MODE, key(true));
        cipher.updateAAD(AAD);
        byte[] sealed = cipher.doFinal((pairing.origin + "\n" + pairing.token).getBytes(StandardCharsets.UTF_8));
        String value = Base64.encodeToString(cipher.getIV(), Base64.NO_WRAP) + ":" + Base64.encodeToString(sealed, Base64.NO_WRAP);
        if (!prefs.edit().putString(ENTRY, value).commit()) throw new GeneralSecurityException("Couldn't save the pairing.");
    }

    /** Forgets the pairing and deletes its key. */
    void clear() {
        prefs.edit().remove(ENTRY).commit();
        try {
            KeyStore store = KeyStore.getInstance(KEYSTORE);
            store.load(null);
            store.deleteEntry(ALIAS);
        } catch (Exception ignored) {
            // Without the saved entry the key opens nothing, and the next save makes a new one.
        }
    }

    private static SecretKey key(boolean create) throws GeneralSecurityException {
        KeyStore store = KeyStore.getInstance(KEYSTORE);
        try {
            store.load(null);
        } catch (java.io.IOException e) {
            throw new GeneralSecurityException(e);
        }
        Key existing = store.getKey(ALIAS, null);
        if (existing instanceof SecretKey) return (SecretKey) existing;
        if (!create) throw new GeneralSecurityException("No pairing key.");
        KeyGenerator generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE);
        generator.init(new KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build());
        return generator.generateKey();
    }
}
