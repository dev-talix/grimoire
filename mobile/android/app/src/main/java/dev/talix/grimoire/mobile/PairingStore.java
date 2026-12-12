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
 * Keeps the paired Mac's connection details (Tailscale origin, LAN origins + cert pin, mode) and
 * bearer token, encrypted with an AES-GCM key that never leaves the Android Keystore. Reads both
 * v2 entries and legacy v1 Tailscale-only entries. Call it off the main thread.
 */
final class PairingStore implements ConnectionRouter.Store {
    private static final String KEYSTORE = "AndroidKeyStore";
    private static final String ALIAS = "grimoire-pairing";
    private static final String ENTRY_V1 = "pairing.v1";
    private static final String ENTRY_V2 = "pairing.v2";
    private static final byte[] AAD_V1 = "grimoire pairing v1".getBytes(StandardCharsets.UTF_8);
    private static final byte[] AAD_V2 = "grimoire pairing v2".getBytes(StandardCharsets.UTF_8);

    private final SharedPreferences prefs;

    PairingStore(Context context) {
        prefs = context.getSharedPreferences("pairing", Context.MODE_PRIVATE);
    }

    /** The saved pairing, or null. A pairing that no longer decrypts or validates is dropped. */
    @Override
    public PairingRecord load() {
        String savedV2 = prefs.getString(ENTRY_V2, null);
        if (savedV2 != null) {
            try {
                String plain = decrypt(savedV2, AAD_V2);
                PairingRecord record = PairingRecord.decodeV2(plain);
                if (record == null) throw new GeneralSecurityException("bad pairing v2");
                return record;
            } catch (GeneralSecurityException | RuntimeException e) {
                clear();
                return null;
            }
        }
        String savedV1 = prefs.getString(ENTRY_V1, null);
        if (savedV1 == null) return null;
        try {
            String plain = decrypt(savedV1, AAD_V1);
            PairingRecord record = PairingRecord.decodeV1(plain);
            if (record == null) throw new GeneralSecurityException("bad pairing v1");
            return record;
        } catch (GeneralSecurityException | RuntimeException e) {
            clear();
            return null;
        }
    }

    @Override
    public void save(PairingRecord pairing) throws GeneralSecurityException {
        Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
        cipher.init(Cipher.ENCRYPT_MODE, key(true));
        cipher.updateAAD(AAD_V2);
        byte[] sealed = cipher.doFinal(PairingRecord.encodeV2(pairing).getBytes(StandardCharsets.UTF_8));
        String value = Base64.encodeToString(cipher.getIV(), Base64.NO_WRAP)
                + ":"
                + Base64.encodeToString(sealed, Base64.NO_WRAP);
        if (!prefs.edit().putString(ENTRY_V2, value).remove(ENTRY_V1).commit()) {
            throw new GeneralSecurityException("Couldn't save the pairing.");
        }
    }

    /** Forgets the pairing and deletes its key. */
    @Override
    public void clear() {
        prefs.edit().remove(ENTRY_V2).remove(ENTRY_V1).commit();
        try {
            KeyStore store = KeyStore.getInstance(KEYSTORE);
            store.load(null);
            store.deleteEntry(ALIAS);
        } catch (Exception ignored) {
            // Without the saved entry the key opens nothing, and the next save makes a new one.
        }
    }

    private static String decrypt(String encoded, byte[] aad) throws GeneralSecurityException {
        String[] parts = encoded.split(":", 2);
        if (parts.length != 2) throw new GeneralSecurityException("corrupt pairing");
        byte[] iv = Base64.decode(parts[0], Base64.NO_WRAP);
        byte[] sealed = Base64.decode(parts[1], Base64.NO_WRAP);
        Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
        cipher.init(Cipher.DECRYPT_MODE, key(false), new GCMParameterSpec(128, iv));
        cipher.updateAAD(aad);
        return new String(cipher.doFinal(sealed), StandardCharsets.UTF_8);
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
        generator.init(new KeyGenParameterSpec.Builder(
                ALIAS, KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build());
        return generator.generateKey();
    }
}
