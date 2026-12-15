package dev.talix.grimoire.mobile;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import java.util.Arrays;
import java.util.Collections;

import org.junit.Test;

public class PairingRecordTest {
    private static final String TOKEN = "tok_0123456789abcdef0123456789abcdef";
    private static final String PIN = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    private static final String TS = "http://100.101.102.103:47621";
    private static final String LAN1 = "https://192.168.1.50:47621";
    private static final String LAN2 = "https://10.0.0.12:47621";

    @Test
    public void decodesLegacyV1TailscalePairing() {
        PairingRecord record = PairingRecord.decodeV1(TS + "\n" + TOKEN);
        assertNotNull(record);
        assertEquals(TS, record.tailscaleOrigin);
        assertEquals(TOKEN, record.token);
        assertEquals("auto", record.mode);
        assertTrue(record.hasTailscale());
        assertFalse(record.hasLan());
        assertTrue(record.lanOrigins.isEmpty());
        assertNull(record.lanPin);
    }

    @Test
    public void rejectsCorruptV1Payloads() {
        assertNull(PairingRecord.decodeV1(null));
        assertNull(PairingRecord.decodeV1(""));
        assertNull(PairingRecord.decodeV1("https://192.168.1.50:47621\n" + TOKEN));
        assertNull(PairingRecord.decodeV1(TS + "\nshort"));
        assertNull(PairingRecord.decodeV1(TS + "\n" + TOKEN + "\nextra"));
    }

    @Test
    public void roundTripsV2DualLanOnlyAndTailscaleOnlyPairings() {
        PairingRecord dual = new PairingRecord(TS, Arrays.asList(LAN1, LAN2, LAN1), PIN, "lan", TOKEN);
        String encodedDual = PairingRecord.encodeV2(dual);
        PairingRecord decodedDual = PairingRecord.decodeV2(encodedDual);
        assertNotNull(decodedDual);
        assertEquals(TS, decodedDual.tailscaleOrigin);
        assertEquals(Arrays.asList(LAN1, LAN2), decodedDual.lanOrigins);
        assertEquals(PIN, decodedDual.lanPin);
        assertEquals("lan", decodedDual.mode);
        assertEquals(TOKEN, decodedDual.token);

        PairingRecord lanOnly = new PairingRecord(null, Collections.singletonList(LAN1), PIN, "auto", TOKEN);
        PairingRecord decodedLan = PairingRecord.decodeV2(PairingRecord.encodeV2(lanOnly));
        assertNotNull(decodedLan);
        assertFalse(decodedLan.hasTailscale());
        assertTrue(decodedLan.hasLan());
        assertEquals(Collections.singletonList(LAN1), decodedLan.lanOrigins);

        PairingRecord tsOnly = new PairingRecord(TS, Collections.emptyList(), null, "tailscale", TOKEN);
        PairingRecord decodedTs = PairingRecord.decodeV2(PairingRecord.encodeV2(tsOnly));
        assertNotNull(decodedTs);
        assertTrue(decodedTs.hasTailscale());
        assertFalse(decodedTs.hasLan());
        assertEquals("tailscale", decodedTs.mode);
    }

    @Test
    public void keepsTheMacNameThroughEncodingAndModeChanges() {
        PairingRecord named = new PairingRecord(TS, Collections.singletonList(LAN1), PIN, "auto", TOKEN, "Studio Mac");
        PairingRecord decoded = PairingRecord.decodeV2(PairingRecord.encodeV2(named));
        assertNotNull(decoded);
        assertEquals("Studio Mac", decoded.name);
        assertEquals("Studio Mac", decoded.withMode("lan").withPreferredLanOrigin(LAN2).name);

        // Pairings saved before names decode as "Mac".
        PairingRecord older = PairingRecord.decodeV2("mode=auto\ntoken=" + TOKEN + "\ntailscale=" + TS + "\n");
        assertNotNull(older);
        assertEquals("Mac", older.name);
        assertEquals("Mac", PairingRecord.decodeV1(TS + "\n" + TOKEN).name);

        // A name can't smuggle in another field.
        PairingRecord sneaky = new PairingRecord(TS, null, null, "auto", TOKEN, "Evil\ntailscale=http://100.64.0.9:47621");
        PairingRecord reread = PairingRecord.decodeV2(PairingRecord.encodeV2(sneaky));
        assertNotNull(reread);
        assertEquals(TS, reread.tailscaleOrigin);
        assertNull(PairingRecord.decodeV2("mode=auto\ntoken=" + TOKEN + "\nname=a\nname=b\ntailscale=" + TS + "\n"));
    }

    @Test
    public void promotesVerifiedLanOriginToFront() {
        PairingRecord record = new PairingRecord(TS, Collections.singletonList(LAN1), PIN, "auto", TOKEN);
        PairingRecord promoted = record.withPreferredLanOrigin(LAN2);
        assertEquals(Arrays.asList(LAN2, LAN1), promoted.lanOrigins);
        assertEquals(promoted, promoted.withPreferredLanOrigin(LAN2));
    }

    @Test
    public void rejectsMalformedOrInconsistentV2Payloads() {
        assertNull(PairingRecord.decodeV2(""));
        assertNull(PairingRecord.decodeV2("mode=auto\ntoken=" + TOKEN + "\n")); // neither LAN nor Tailscale
        assertNull(PairingRecord.decodeV2("mode=lan\ntoken=" + TOKEN + "\ntailscale=" + TS + "\n"));
        assertNull(PairingRecord.decodeV2("mode=tailscale\ntoken=" + TOKEN + "\npin=" + PIN + "\nlan=" + LAN1 + "\n"));
        assertNull(PairingRecord.decodeV2("mode=auto\ntoken=" + TOKEN + "\nlan=" + LAN1 + "\n")); // lan without pin
        assertNull(PairingRecord.decodeV2("mode=auto\ntoken=" + TOKEN + "\ntailscale=" + TS + "\nextra=1\n"));
        assertNull(PairingRecord.decodeV2("mode=auto\nmode=lan\ntoken=" + TOKEN + "\ntailscale=" + TS + "\n"));
    }
}
