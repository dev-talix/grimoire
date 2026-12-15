package dev.talix.grimoire.mobile;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import java.util.Arrays;

import org.junit.Test;

public class RulesTest {
    @Test
    public void acceptsLiteralTailscaleAddressesOnTheCompanionPort() {
        assertEquals("http://100.101.102.103:47621", Rules.macOrigin("http://100.101.102.103:47621"));
        assertEquals("http://100.64.0.1:47621", Rules.macOrigin("http://100.64.0.1:47621/"));
        assertEquals("http://100.127.255.255:47621", Rules.macOrigin("http://100.127.255.255:47621"));
        assertEquals("http://[fd7a:115c:a1e0:0:0:0:0:1]:47621", Rules.macOrigin("http://[fd7a:115c:a1e0::1]:47621"));
        assertEquals("http://[fd7a:115c:a1e0:ab12:4843:cd96:6258:b240]:47621",
                Rules.macOrigin("http://[FD7A:115C:A1E0:AB12:4843:CD96:6258:B240]:47621"));
    }

    @Test
    public void requiresATailnetAddressOnTheVpn() {
        assertTrue(Rules.tailnet("100.93.9.17"));
        assertTrue(Rules.tailnet("fd7a:115c:a1e0:0:0:0:0:7"));
        assertFalse(Rules.tailnet("10.0.0.2"));
        assertFalse(Rules.tailnet("fe80::7"));
        assertFalse(Rules.tailnet(null));
    }

    @Test
    public void refusesEverythingElse() {
        String[] bad = {
            null, "", "https://100.101.102.103:47621", "http://100.101.102.103", "http://100.101.102.103:47622",
            "http://100.101.102.103:047621", "http://100.101.102.103:47621/api", "http://100.101.102.103:47621//",
            "http://100.63.255.255:47621", "http://100.128.0.1:47621", "http://10.0.0.1:47621", "http://127.0.0.1:47621",
            "http://100.064.0.1:47621", "http://100.64.0:47621", "http://100.64.0.1.2:47621", "http://user@100.64.0.1:47621",
            "http://studio.tail1234.ts.net:47621", "http://studio:47621", "http://100.64.0.1.evil.com:47621",
            "http://[fd7a:115c:a1e1::1]:47621", "http://[fd7a:115c::1]:47621", "http://[::1]:47621",
            "http://[fd7a:115c:a1e0::1%wlan0]:47621", "http://[fd7a:115c:a1e0::1]", "http://[fd7a:115c:a1e0::1]:47621x",
            "http://[fd7a:115c:a1e0::1::2]:47621", "http://[fd7a:115c:a1e0:1:2:3:4:5:6]:47621", "http://[fd7a:115c:a1e0::100.64.0.1]:47621",
            "http://100.64.0.1:47621?x", "http://100.64.0.1:47621#x", " http://100.64.0.1:47621",
        };
        for (String value : bad) assertNull(value, Rules.macOrigin(value));
    }

    @Test
    public void allowsApiPaths() {
        for (String path : new String[] {
            "/api/pair", "/api/inbox/answer", "/api/drafts/d%2F1/send", "/api/familiars/a-1/messages?limit=50",
            "/api/events?after=12&wait=25", "/api/events",
        }) {
            assertTrue(path, Rules.apiPath(path));
        }
    }

    @Test
    public void refusesOtherPaths() {
        for (String path : new String[] {
            null, "", "/", "/phone.html", "/apix/pair", "api/pair", "/api/", "/api//inbox", "/api/../secret",
            "/api/%2e%2E/x", "/api/./inbox", "/api/inbox#x", "/api/inbox x", "/api/inbox\n", "/api/inbox\\x",
            "/api/%zz", "/api/%2", "/api/caf\u00e9", "/api/x/", "//evil.example/api/x",
        }) {
            assertFalse(String.valueOf(path), Rules.apiPath(path));
        }
        assertEquals("/api/events", Rules.route("/api/events?after=1"));
    }

    @Test
    public void checksTokensTabsAndIds() {
        assertTrue(Rules.token("abcdefghijklmnopqrstuvwxyz012345"));
        assertFalse(Rules.token("short"));
        assertFalse(Rules.token("abcdefghijklmnop qrstuvwxyz"));
        assertFalse(Rules.token("abcdefghijklmnopqrst\r\nX-Evil: 1"));
        assertEquals("inbox", Rules.tab("inbox"));
        assertEquals("drafts", Rules.tab("drafts"));
        assertEquals("chat", Rules.tab("chat"));
        assertNull(Rules.tab("settings"));
        assertNull(Rules.tab(null));
        assertTrue(Rules.messageId(7));
        assertTrue(Rules.messageId(7.0));
        assertTrue(Rules.messageId(9007199254740991L));
        assertFalse(Rules.messageId(1.5));
        assertFalse(Rules.messageId(Double.NaN));
        assertFalse(Rules.messageId(9007199254740993.0));
        assertFalse(Rules.messageId("7"));
    }

    @Test
    public void quotesJavaScriptStringsSafely() {
        assertEquals("null", Rules.jsString(null));
        assertEquals("\"{\\\"a\\\":1}\"", Rules.jsString("{\"a\":1}"));
        assertEquals("\"\\u003c/script\\u003e\\\\\\u000a\\u2028\\u2029\"", Rules.jsString("</script>\\\n\u2028\u2029"));
        assertEquals("\"caf\\u00e9 \\ud83d\\ude00\"", Rules.jsString("caf\u00e9 \ud83d\ude00"));
    }

    @Test
    public void distinguishesMissingSpeechDataFromUnsupportedLanguages() {
        assertTrue(Listening.describe(13).contains("Download offline speech"));
        assertFalse(Listening.describe(12).contains("Download"));
    }

    @Test
    public void splitsLongTextForSpeech() {
        assertEquals(Arrays.asList("one two", "three"), Rules.chunks("one two three", 8));
        assertEquals(Arrays.asList("abcd", "efgh"), Rules.chunks("abcdefgh", 4));
        assertEquals(Arrays.asList("ab", "\ud83d\ude00"), Rules.chunks("ab\ud83d\ude00", 3));
        assertTrue(Rules.chunks("   ", 10).isEmpty());
    }

    @Test
    public void acceptsStrictPrivateIpv4LanOriginsOnly() {
        assertEquals("https://10.0.0.1:47621", Rules.lanOrigin("https://10.0.0.1:47621"));
        assertEquals("https://10.255.255.254:47621", Rules.lanOrigin("https://10.255.255.254:47621"));
        assertEquals("https://172.16.0.1:47621", Rules.lanOrigin("https://172.16.0.1:47621"));
        assertEquals("https://172.31.255.254:47621", Rules.lanOrigin("https://172.31.255.254:47621"));
        assertEquals("https://192.168.0.1:47621", Rules.lanOrigin("https://192.168.0.1:47621"));
        assertEquals("https://192.168.1.42:47621", Rules.lanOrigin("https://192.168.1.42:47621"));

        String[] bad = {
            null, "", "http://192.168.1.42:47621", "https://192.168.1.42:47621/",
            "https://192.168.1.42:47621/api", "https://192.168.1.42:47622", "https://192.168.1.42",
            "https://192.168.01.42:47621", "https://100.64.0.1:47621", "https://127.0.0.1:47621",
            "https://169.254.1.1:47621", "https://172.15.0.1:47621", "https://172.32.0.1:47621",
            "https://8.8.8.8:47621", "https://mac.local:47621", "https://[fe80::1]:47621",
            "https://[fd7a:115c:a1e0::1]:47621", "https://user@192.168.1.42:47621",
            "https://192.168.1.42:47621?x", "https://192.168.1.42:47621#x",
            " https://192.168.1.42:47621", "https://192.168.1.42:047621",
        };
        for (String value : bad) assertNull(String.valueOf(value), Rules.lanOrigin(value));
    }

    @Test
    public void validatesCertPinsNsdInstancesAndModes() {
        String pin = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        assertTrue(Rules.certPin(pin));
        assertEquals(32, Rules.decodeHex32(pin).length);
        assertEquals(pin, Rules.encodeHex(Rules.decodeHex32(pin)));
        assertFalse(Rules.certPin(pin.toUpperCase(java.util.Locale.ROOT)));
        assertFalse(Rules.certPin(pin.substring(0, 63)));
        assertFalse(Rules.certPin(pin + "0"));
        assertFalse(Rules.certPin("g" + pin.substring(1)));
        assertFalse(Rules.certPin(null));

        assertEquals("Grimoire-0123456789abcdef", Rules.nsdInstanceName(pin));
        assertTrue(Rules.matchesNsdInstance("Grimoire-0123456789abcdef", pin));
        assertFalse(Rules.matchesNsdInstance("Grimoire-0123456789ABCDEF", pin));
        assertFalse(Rules.matchesNsdInstance("Grimoire-0123456789abcdef-2", pin));
        assertFalse(Rules.matchesNsdInstance(null, pin));

        assertTrue(Rules.isGrimoireServiceType("_grimoire._tcp."));
        assertTrue(Rules.isGrimoireServiceType("_grimoire._tcp"));
        assertTrue(Rules.isGrimoireServiceType("._grimoire._tcp"));
        assertFalse(Rules.isGrimoireServiceType("_http._tcp."));

        assertEquals("https://192.168.4.5:47621", Rules.lanOriginFromHostPort("192.168.4.5", 47621));
        assertNull(Rules.lanOriginFromHostPort("192.168.4.5", 8080));
        assertNull(Rules.lanOriginFromHostPort("100.64.0.1", 47621));
        assertNull(Rules.lanOriginFromHostPort("8.8.8.8", 47621));
        assertNull(Rules.lanOriginFromHostPort("fe80::1", 47621));

        assertEquals("auto", Rules.connectionMode("auto"));
        assertEquals("lan", Rules.connectionMode("lan"));
        assertEquals("tailscale", Rules.connectionMode("tailscale"));
        assertNull(Rules.connectionMode("AUTO"));
        assertNull(Rules.connectionMode("direct"));
        assertNull(Rules.connectionMode(null));

        assertEquals("192.168.1.5", Rules.hostOfOrigin("https://192.168.1.5:47621"));
        assertEquals("fd7a:115c:a1e0:0:0:0:0:1", Rules.hostOfOrigin("http://[fd7a:115c:a1e0:0:0:0:0:1]:47621"));
        assertEquals(4, Rules.literalAddressBytes("https://192.168.1.5:47621").length);
        assertEquals(16, Rules.literalAddressBytes("http://[fd7a:115c:a1e0:0:0:0:0:1]:47621").length);
    }

    @Test
    public void acceptsOnlyGeneratedProfileIds() {
        assertTrue(Rules.profileId(PairedMacs.newProfileId()));
        assertTrue(Rules.profileId("0123456789abcdef0123456789abcdef"));
        assertFalse(Rules.profileId(null));
        assertFalse(Rules.profileId(""));
        assertFalse(Rules.profileId("0123456789ABCDEF0123456789abcdef"));
        assertFalse(Rules.profileId("0123456789abcdef0123456789abcde"));
        assertFalse(Rules.profileId("0123456789abcdef0123456789abcdeg"));
        assertFalse(Rules.profileId("0123456789abcdef,123456789abcdef"));
    }

    @Test
    public void cleansMacNames() {
        assertEquals("Studio Mac", Rules.macName("  Studio Mac "));
        assertEquals("StudioMac", Rules.macName("Studio\nMac"));
        assertEquals("ab", Rules.macName("a\u2028b"));
        assertEquals("Mac", Rules.macName(null));
        assertEquals("Mac", Rules.macName(42));
        assertEquals("Mac", Rules.macName(" \t\n"));
        assertEquals(64, Rules.macName("x".repeat(100)).length());
        assertEquals(64L, Rules.macName("\uD83D\uDE00".repeat(70)).codePoints().count());
    }
}
