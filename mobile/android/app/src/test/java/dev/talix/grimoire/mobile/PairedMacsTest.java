package dev.talix.grimoire.mobile;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotEquals;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;
import static org.junit.Assert.fail;

import java.util.ArrayList;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.TimeUnit;

import org.junit.Test;

public class PairedMacsTest {
    private static final String TOKEN_A = "tok_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    private static final String TOKEN_B = "tok_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    private static final String TOKEN_C = "tok_cccccccccccccccccccccccccccccccc";
    private static final String PIN_A = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    private static final String PIN_B = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    private static final String TS_A = "http://100.101.102.1:47621";
    private static final String TS_B = "http://100.101.102.2:47621";
    private static final String TS_C = "http://100.101.102.3:47621";
    private static final String LAN_A = "https://192.168.1.10:47621";
    private static final String LAN_B = "https://192.168.1.20:47621";
    private static final String PAIR_BODY = "{\"code\":\"123456\",\"name\":\"Pixel\"}";

    private static final class FakeStore implements PairedMacs.Store {
        final Map<String, PairingRecord> saved = new LinkedHashMap<>();

        @Override
        public synchronized List<String> ids() {
            return new ArrayList<>(saved.keySet());
        }

        @Override
        public synchronized PairingRecord load(String id) {
            return saved.get(id);
        }

        @Override
        public synchronized void save(String id, PairingRecord record) {
            saved.put(id, record);
        }

        @Override
        public synchronized void remove(String id) {
            saved.remove(id);
        }
    }

    private static final class Mac {
        final String pin;
        final String token;
        final String name;
        volatile CountDownLatch gate;

        Mac(String pin, String token, String name) {
            this.pin = pin;
            this.token = token;
            this.name = name;
        }
    }

    /** Each origin is one Mac that answers pairing with its own token and name. */
    private static final class FakeTransport implements ConnectionRouter.Transport {
        final Map<String, Mac> macs = new ConcurrentHashMap<>();
        final List<String> calls = Collections.synchronizedList(new ArrayList<>());
        volatile boolean lanNetwork;

        @Override
        public boolean hasLanNetwork() {
            return lanNetwork;
        }

        @Override
        public boolean preflightLan(String lanOrigin, String lanPin, int timeoutMs)
                throws ConnectionRouter.TransportException {
            Mac mac = macs.get(lanOrigin);
            if (mac == null) {
                throw new ConnectionRouter.TransportException(
                        ConnectionRouter.TransportException.Kind.UNREACHABLE, false, "unreachable");
            }
            if (!mac.pin.equals(lanPin)) {
                throw new ConnectionRouter.TransportException(
                        ConnectionRouter.TransportException.Kind.PIN_MISMATCH, false, "wrong pin");
            }
            return true;
        }

        @Override
        public ConnectionRouter.RawResponse sendLan(
                String lanOrigin, String lanPin, String method, String path, String token, String bodyJson,
                int connectTimeoutMs, int readTimeoutMs) throws ConnectionRouter.TransportException {
            preflightLan(lanOrigin, lanPin, connectTimeoutMs);
            return answer(lanOrigin, method, path, token);
        }

        @Override
        public ConnectionRouter.RawResponse sendTailscale(
                String tailscaleOrigin, String method, String path, String token, String bodyJson,
                int connectTimeoutMs, int readTimeoutMs) throws ConnectionRouter.TransportException {
            return answer(tailscaleOrigin, method, path, token);
        }

        private ConnectionRouter.RawResponse answer(String origin, String method, String path, String token)
                throws ConnectionRouter.TransportException {
            Mac mac = macs.get(origin);
            if (mac == null) {
                throw new ConnectionRouter.TransportException(
                        ConnectionRouter.TransportException.Kind.UNREACHABLE, false, "unreachable");
            }
            calls.add(origin + " " + method + " " + path + " " + token);
            CountDownLatch gate = mac.gate;
            if (gate != null) {
                try {
                    gate.await(5, TimeUnit.SECONDS);
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                }
            }
            if ("/api/pair".equals(path)) {
                return new ConnectionRouter.RawResponse(200, "{}", mac.token, mac.name, false);
            }
            boolean known = mac.token.equals(token);
            return new ConnectionRouter.RawResponse(known ? 200 : 401, "{}", null, null, !known);
        }
    }

    private static final class FakeDiscovery implements ConnectionRouter.DiscoveryControl {
        volatile String activePin;
        volatile boolean active;

        @Override
        public void sync(String lanPin, boolean active) {
            this.activePin = lanPin;
            this.active = active;
        }

        @Override
        public void triggerSearch(String lanPin) {}
    }

    private static PairedMacs macs(FakeStore store, FakeTransport transport) {
        return new PairedMacs(store, transport, () -> 1_000L, null, null, false);
    }

    private static String pairTailscale(PairedMacs macs, String origin) throws Exception {
        PairedMacs.Answer answer = macs.request(null, "POST", "/api/pair", PAIR_BODY, origin, null, null);
        assertEquals(200, answer.response().status());
        assertTrue(Rules.profileId(answer.pairedId()));
        return answer.pairedId();
    }

    @Test
    public void keepsAnExistingPairingAsTheOnlyMacNamedMac() throws Exception {
        FakeStore store = new FakeStore();
        String legacyId = PairedMacs.newProfileId();
        store.saved.put(legacyId, PairingRecord.decodeV1(TS_A + "\n" + TOKEN_A));
        FakeTransport transport = new FakeTransport();
        transport.macs.put(TS_A, new Mac(null, TOKEN_A, "Studio"));
        PairedMacs macs = macs(store, transport);

        assertEquals(List.of(new PairedMacs.Profile(legacyId, "Mac")), macs.profiles());
        // A page that doesn't name a Mac still reaches the only one.
        assertEquals(200, macs.request(null, "GET", "/api/today", null, null, null, null).response().status());
        assertEquals(200, macs.request(legacyId, "GET", "/api/today", null, null, null, null).response().status());
        assertEquals("tailscale", macs.connection(null, null).route());
    }

    @Test
    public void pairingSavesANewMacNextToTheOthersAndCallsGoToTheNamedMac() throws Exception {
        FakeStore store = new FakeStore();
        FakeTransport transport = new FakeTransport();
        transport.macs.put(TS_A, new Mac(null, TOKEN_A, "Studio"));
        transport.macs.put(TS_B, new Mac(null, TOKEN_B, "Laptop"));
        PairedMacs macs = macs(store, transport);

        String a = pairTailscale(macs, TS_A);
        String b = pairTailscale(macs, TS_B);
        assertNotEquals(a, b);
        assertEquals(
                List.of(new PairedMacs.Profile(a, "Studio"), new PairedMacs.Profile(b, "Laptop")),
                macs.profiles());
        assertEquals(TOKEN_A, store.saved.get(a).token);
        assertEquals(TOKEN_B, store.saved.get(b).token);

        transport.calls.clear();
        macs.request(b, "GET", "/api/today", null, null, null, null);
        macs.request(a, "POST", "/api/inbox/answer", "{\"id\":\"1\"}", null, null, null);
        assertEquals(List.of(
                TS_B + " GET /api/today " + TOKEN_B,
                TS_A + " POST /api/inbox/answer " + TOKEN_A), transport.calls);

        try {
            pairTailscale(macs, TS_A);
            fail("Expected a duplicate pairing refusal");
        } catch (ConnectionRouter.Refused expected) {
            assertTrue(expected.getMessage().contains("already paired"));
        }
        assertEquals(2, store.saved.size());

        // With two Macs, a call must say which one.
        transport.calls.clear();
        try {
            macs.request(null, "GET", "/api/today", null, null, null, null);
            fail("Expected a refusal without a profileId");
        } catch (ConnectionRouter.Refused expected) {
            assertEquals(PairedMacs.CHOOSE_MAC, expected.getMessage());
        }
        try {
            macs.connection(null, null);
            fail("Expected a refusal without a profileId");
        } catch (ConnectionRouter.Refused expected) {
            assertEquals(PairedMacs.CHOOSE_MAC, expected.getMessage());
        }
        try {
            macs.forget(null);
            fail("Expected a refusal without a profileId");
        } catch (ConnectionRouter.Refused expected) {
            assertEquals(PairedMacs.CHOOSE_MAC, expected.getMessage());
        }
        assertTrue(transport.calls.isEmpty());
        assertEquals(2, store.saved.size());
    }

    @Test
    public void unknownProfileIdsFailClosed() throws Exception {
        FakeStore store = new FakeStore();
        FakeTransport transport = new FakeTransport();
        transport.macs.put(TS_A, new Mac(null, TOKEN_A, "Studio"));
        PairedMacs macs = macs(store, transport);
        String a = pairTailscale(macs, TS_A);
        transport.calls.clear();

        String unknown = PairedMacs.newProfileId();
        for (String id : List.of(unknown, "", "not-an-id", a.toUpperCase())) {
            try {
                macs.request(id, "GET", "/api/today", null, null, null, null);
                fail("Expected refusal for " + id);
            } catch (ConnectionRouter.Refused expected) {
                assertEquals(PairedMacs.UNKNOWN_MAC, expected.getMessage());
            }
            try {
                macs.connection(id, "tailscale");
                fail("Expected refusal for " + id);
            } catch (ConnectionRouter.Refused expected) {
                assertEquals(PairedMacs.UNKNOWN_MAC, expected.getMessage());
            }
            try {
                macs.forget(id);
                fail("Expected refusal for " + id);
            } catch (ConnectionRouter.Refused expected) {
                assertEquals(PairedMacs.UNKNOWN_MAC, expected.getMessage());
            }
        }
        // Pairing never targets a saved Mac.
        try {
            macs.request(a, "POST", "/api/pair", PAIR_BODY, TS_A, null, null);
            fail("Expected refusal for a profileId on pairing");
        } catch (ConnectionRouter.Refused expected) {
            assertTrue(expected.getMessage().contains("profileId"));
        }
        assertTrue(transport.calls.isEmpty());
        assertEquals(List.of(a), store.ids());
        assertEquals("auto", store.saved.get(a).mode);
    }

    @Test
    public void removalUnpairAndForgetRemoveOnlyThatMac() throws Exception {
        FakeStore store = new FakeStore();
        FakeTransport transport = new FakeTransport();
        transport.macs.put(TS_A, new Mac(null, TOKEN_A, "Studio"));
        transport.macs.put(TS_B, new Mac(null, TOKEN_B, "Laptop"));
        transport.macs.put(TS_C, new Mac(null, TOKEN_C, "Mini"));
        PairedMacs macs = macs(store, transport);
        String a = pairTailscale(macs, TS_A);
        String b = pairTailscale(macs, TS_B);
        String c = pairTailscale(macs, TS_C);

        // Mac B removed this phone.
        transport.macs.put(TS_B, new Mac(null, "tok_revokedrevokedrevokedrevokedrev", "Laptop"));
        assertEquals(401, macs.request(b, "GET", "/api/today", null, null, null, null).response().status());
        assertEquals(List.of(a, c), store.ids());
        assertEquals(List.of(new PairedMacs.Profile(a, "Studio"), new PairedMacs.Profile(c, "Mini")), macs.profiles());

        // Unpairing Mac C forgets it here too.
        assertEquals(200, macs.request(c, "POST", "/api/unpair", null, null, null, null).response().status());
        assertEquals(List.of(a), store.ids());

        try {
            macs.request(b, "GET", "/api/today", null, null, null, null);
            fail("Expected refusal for a forgotten Mac");
        } catch (ConnectionRouter.Refused expected) {
            assertEquals(PairedMacs.UNKNOWN_MAC, expected.getMessage());
        }

        // Mac A is untouched, and is now the only Mac.
        assertEquals(200, macs.request(null, "GET", "/api/today", null, null, null, null).response().status());
        macs.forget(a);
        assertTrue(store.saved.isEmpty());
        assertTrue(macs.profiles().isEmpty());
        macs.forget(null);
        assertEquals("auto", macs.connection(null, null).mode());
        try {
            macs.request(null, "GET", "/api/today", null, null, null, null);
            fail("Expected not paired");
        } catch (ConnectionRouter.Refused expected) {
            assertEquals(ConnectionRouter.NOT_PAIRED, expected.getMessage());
        }
    }

    @Test
    public void failedPairingSavesNothing() throws Exception {
        FakeStore store = new FakeStore();
        FakeTransport transport = new FakeTransport();
        transport.macs.put(TS_A, new Mac(null, TOKEN_A, "Studio"));
        PairedMacs macs = macs(store, transport);
        String a = pairTailscale(macs, TS_A);

        try {
            macs.request(null, "POST", "/api/pair", PAIR_BODY, TS_B, null, null);
            fail("Expected an unreachable Mac to refuse");
        } catch (ConnectionRouter.Refused expected) {
            assertTrue(expected.getMessage().contains("reach"));
        }
        assertEquals(List.of(a), store.ids());
        assertEquals(1, macs.profiles().size());
    }

    @Test
    public void requestsToDifferentMacsRunSideBySide() throws Exception {
        FakeStore store = new FakeStore();
        FakeTransport transport = new FakeTransport();
        Mac slow = new Mac(null, TOKEN_A, "Studio");
        transport.macs.put(TS_A, slow);
        transport.macs.put(TS_B, new Mac(null, TOKEN_B, "Laptop"));
        transport.macs.put(TS_C, new Mac(null, TOKEN_C, "Mini"));
        PairedMacs macs = macs(store, transport);
        String a = pairTailscale(macs, TS_A);
        String b = pairTailscale(macs, TS_B);

        ExecutorService pool = Executors.newSingleThreadExecutor();
        try {
            slow.gate = new CountDownLatch(1);
            Future<PairedMacs.Answer> pending = pool.submit(
                    () -> macs.request(a, "GET", "/api/events", null, null, null, null));
            while (!transport.calls.contains(TS_A + " GET /api/events " + TOKEN_A)) Thread.sleep(5);

            // Mac B answers, a third Mac pairs, and B is forgotten while A's request is still open.
            assertEquals(200, macs.request(b, "GET", "/api/today", null, null, null, null).response().status());
            String c = pairTailscale(macs, TS_C);
            macs.forget(b);

            slow.gate.countDown();
            // Another Mac's pairing or forgetting never voids A's answer.
            assertEquals(200, pending.get(5, TimeUnit.SECONDS).response().status());
            assertEquals(List.of(a, c), store.ids());
        } finally {
            slow.gate.countDown();
            pool.shutdownNow();
        }
    }

    @Test
    public void forgettingAMacMidRequestDropsOnlyThatAnswer() throws Exception {
        FakeStore store = new FakeStore();
        FakeTransport transport = new FakeTransport();
        Mac slow = new Mac(null, TOKEN_A, "Studio");
        transport.macs.put(TS_A, slow);
        transport.macs.put(TS_B, new Mac(null, TOKEN_B, "Laptop"));
        PairedMacs macs = macs(store, transport);
        String a = pairTailscale(macs, TS_A);
        String b = pairTailscale(macs, TS_B);

        ExecutorService pool = Executors.newSingleThreadExecutor();
        try {
            slow.gate = new CountDownLatch(1);
            Future<PairedMacs.Answer> pending = pool.submit(
                    () -> macs.request(a, "GET", "/api/today", null, null, null, null));
            while (!transport.calls.contains(TS_A + " GET /api/today " + TOKEN_A)) Thread.sleep(5);
            macs.forget(a);
            slow.gate.countDown();
            try {
                pending.get(5, TimeUnit.SECONDS);
                fail("Expected the forgotten Mac's answer to be dropped");
            } catch (java.util.concurrent.ExecutionException expected) {
                assertTrue(expected.getCause() instanceof ConnectionRouter.Refused);
            }
            assertEquals(List.of(b), store.ids());
            assertEquals(200, macs.request(null, "GET", "/api/today", null, null, null, null).response().status());
        } finally {
            slow.gate.countDown();
            pool.shutdownNow();
        }
    }

    @Test
    public void eachLanMacKeepsItsOwnPinnedRouteAndDiscovery() throws Exception {
        FakeStore store = new FakeStore();
        FakeTransport transport = new FakeTransport();
        transport.lanNetwork = true;
        transport.macs.put(LAN_A, new Mac(PIN_A, TOKEN_A, "Studio"));
        transport.macs.put(LAN_B, new Mac(PIN_B, TOKEN_B, "Laptop"));
        List<FakeDiscovery> discoveries = Collections.synchronizedList(new ArrayList<>());
        PairedMacs macs = new PairedMacs(store, transport, () -> 1_000L, () -> {
            FakeDiscovery discovery = new FakeDiscovery();
            discoveries.add(discovery);
            return discovery;
        }, null, false);

        String a = macs.request(null, "POST", "/api/pair", PAIR_BODY, "",
                new ConnectionRouter.PairLanInput(List.of(LAN_A), PIN_A), null).pairedId();
        String b = macs.request(null, "POST", "/api/pair", PAIR_BODY, "",
                new ConnectionRouter.PairLanInput(List.of(LAN_B), PIN_B), null).pairedId();
        assertEquals(2, discoveries.size());
        assertEquals(PIN_A, discoveries.get(0).activePin);
        assertEquals(PIN_B, discoveries.get(1).activePin);

        // Mac B's pin never opens Mac A's address, so a mixed-up discovery result changes nothing.
        macs.onLanOriginDiscovered(PIN_B, LAN_A);
        transport.calls.clear();
        macs.request(a, "GET", "/api/today", null, null, null, null);
        macs.request(b, "GET", "/api/today", null, null, null, null);
        assertEquals(List.of(
                LAN_A + " GET /api/today " + TOKEN_A,
                LAN_B + " GET /api/today " + TOKEN_B), transport.calls);
        assertEquals("lan", macs.connection(a, null).route());
        assertEquals("lan", macs.connection(b, null).route());

        // Forgetting one Mac leaves the other's discovery running.
        macs.forget(a);
        assertFalse(discoveries.get(0).active);
        assertTrue(discoveries.get(1).active);
        assertEquals(PIN_B, discoveries.get(1).activePin);

        macs.onBackground();
        assertFalse(discoveries.get(1).active);
        macs.onForeground();
        assertTrue(discoveries.get(1).active);
        assertNull(discoveries.get(0).activePin);
    }
}
