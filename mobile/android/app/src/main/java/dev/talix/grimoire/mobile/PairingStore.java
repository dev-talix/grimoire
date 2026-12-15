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
import java.util.ArrayList;
import java.util.List;

import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;

/**
 * Keeps each saved Mac's connection details (Tailscale origin, LAN origins + cert pin, mode, name)
 * and bearer token, encrypted with an AES-GCM key that never leaves the Android Keystore. Each Mac
 * has its own entry, sealed with its id as associated data, and a plain list of ids keeps their
 * order. A pairing saved before multiple Macs (v2, or legacy v1 Tailscale-only) moves into its own
 * entry on first read. Call it off the main thread.
 */
final class PairingStore implements PairedMacs.Store {
    private static final String KEYSTORE = "AndroidKeyStore";
    private static final String ALIAS = "grimoire-pairing";
    private static final String ENTRY_V1 = "pairing.v1";
    private static final String ENTRY_V2 = "pairing.v2";
    private static final String INDEX = "macs";
    private static final String ENTRY_MAC = "mac.";
    private static final byte[] AAD_V1 = "grimoire pairing v1".getBytes(StandardCharsets.UTF_8);
    private static final byte[] AAD_V2 = "grimoire pairing v2".getBytes(StandardCharsets.UTF_8);

    private final SharedPreferences prefs;

    PairingStore(Context context) {
        prefs = context.getSharedPreferences("pairing", Context.MODE_PRIVATE);
    }

    @Override
    public synchronized List<String> ids() {
        List<String> ids = readIndex();
        return ids.isEmpty() ? migrateLegacy() : ids;
    }

    /** The saved pairing, or null. A pairing that no longer decrypts or validates is dropped. */
    @Override
    public synchronized PairingRecord load(String id) {
        String saved = prefs.getString(ENTRY_MAC + id, null);
        if (saved == null) {
            if (readIndex().contains(id)) remove(id);
            return null;
        }
        try {
            PairingRecord record = PairingRecord.decodeV2(decrypt(saved, aad(id)));
            if (record == null) throw new GeneralSecurityException("bad pairing");
            return record;
        } catch (GeneralSecurityException | RuntimeException e) {
            remove(id);
            return null;
        }
    }

    @Override
    public synchronized void save(String id, PairingRecord pairing) throws GeneralSecurityException {
        if (!Rules.profileId(id)) throw new GeneralSecurityException("Bad Mac id.");
        if (prefs.contains(ENTRY_V1) || prefs.contains(ENTRY_V2)) {
            throw new GeneralSecurityException("The existing pairing could not be migrated.");
        }
        List<String> ids = readIndex();
        if (!ids.contains(id)) ids.add(id);
        if (!prefs.edit().putString(ENTRY_MAC + id, seal(id, pairing)).putString(INDEX, String.join(",", ids)).commit()) {
            throw new GeneralSecurityException("Couldn't save the pairing.");
        }
    }

    /** Forgets one Mac. The key goes with the last one. */
    @Override
    public synchronized void remove(String id) {
        List<String> ids = readIndex();
        if (!ids.remove(id)) return;
        SharedPreferences.Editor edit = prefs.edit().remove(ENTRY_MAC + id);
        if (ids.isEmpty()) {
            edit.remove(INDEX).commit();
            deleteKey();
        } else {
            edit.putString(INDEX, String.join(",", ids)).commit();
        }
    }

    private List<String> readIndex() {
        List<String> ids = new ArrayList<>();
        for (String id : prefs.getString(INDEX, "").split(",")) {
            if (Rules.profileId(id) && !ids.contains(id)) ids.add(id);
        }
        return ids;
    }

    /** Moves a pairing saved before multiple Macs into its own entry, in one commit. */
    private List<String> migrateLegacy() {
        PairingRecord legacy = loadLegacy();
        if (legacy == null) return new ArrayList<>();
        String id = PairedMacs.newProfileId();
        try {
            if (prefs.edit()
                    .putString(ENTRY_MAC + id, seal(id, legacy))
                    .putString(INDEX, id)
                    .remove(ENTRY_V2)
                    .remove(ENTRY_V1)
                    .commit()) {
                List<String> ids = new ArrayList<>();
                ids.add(id);
                return ids;
            }
        } catch (GeneralSecurityException | RuntimeException ignored) {
            // The old entry stays, so the next launch tries again.
        }
        return new ArrayList<>();
    }

    private PairingRecord loadLegacy() {
        String savedV2 = prefs.getString(ENTRY_V2, null);
        String savedV1 = prefs.getString(ENTRY_V1, null);
        if (savedV2 == null && savedV1 == null) return null;
        try {
            PairingRecord record = savedV2 != null
                    ? PairingRecord.decodeV2(decrypt(savedV2, AAD_V2))
                    : PairingRecord.decodeV1(decrypt(savedV1, AAD_V1));
            if (record == null) throw new GeneralSecurityException("bad pairing");
            return record;
        } catch (GeneralSecurityException | RuntimeException e) {
            prefs.edit().remove(ENTRY_V2).remove(ENTRY_V1).commit();
            deleteKey();
            return null;
        }
    }

    private static byte[] aad(String id) {
        return ("grimoire pairing v3 " + id).getBytes(StandardCharsets.UTF_8);
    }

    private static String seal(String id, PairingRecord pairing) throws GeneralSecurityException {
        Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
        cipher.init(Cipher.ENCRYPT_MODE, key(true));
        cipher.updateAAD(aad(id));
        byte[] sealed = cipher.doFinal(PairingRecord.encodeV2(pairing).getBytes(StandardCharsets.UTF_8));
        return Base64.encodeToString(cipher.getIV(), Base64.NO_WRAP)
                + ":"
                + Base64.encodeToString(sealed, Base64.NO_WRAP);
    }

    private static void deleteKey() {
        try {
            KeyStore store = KeyStore.getInstance(KEYSTORE);
            store.load(null);
            store.deleteEntry(ALIAS);
        } catch (Exception ignored) {
            // Without a saved entry the key opens nothing, and the next save makes a new one.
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
