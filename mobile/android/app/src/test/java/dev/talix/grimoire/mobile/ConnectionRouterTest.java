package dev.talix.grimoire.mobile;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;
import static org.junit.Assert.fail;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.atomic.AtomicInteger;

import org.junit.Test;

public class ConnectionRouterTest {
    private static final String TOKEN = "tok_0123456789abcdef0123456789abcdef";
    private static final String PIN = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    private static final String WRONG_PIN = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";
    private static final String TS = "http://100.101.102.103:47621";
    private static final String LAN1 = "https://192.168.1.50:47621";
    private static final String LAN2 = "https://10.0.0.12:47621";
    private static final String LAN3 = "https://192.168.1.99:47621";

    private static final class FakeStore implements ConnectionRouter.Store {
        PairingRecord saved;
        int saveCount;
        int clearCount;

        @Override
        public PairingRecord load() {
            return saved;
        }

        @Override
        public void save(PairingRecord record) {
            saved = record;
            saveCount++;
        }

        @Override
        public void clear() {
            saved = null;
            clearCount++;
        }
    }

    private static final class FakeClock implements ConnectionRouter.Clock {
        long now = 1_000L;

        @Override
        public long elapsedRealtimeMs() {
            return now;
        }

        void advance(long ms) {
            now += ms;
        }
    }

    private static final class FakeDiscovery implements ConnectionRouter.DiscoveryControl {
        String activePin;
        boolean active;
        int searchTriggers;
        String lastSearchPin;

        @Override
        public void sync(String lanPin, boolean active) {
            this.activePin = lanPin;
            this.active = active;
        }

        @Override
        public void triggerSearch(String lanPin) {
            this.searchTriggers++;
            this.lastSearchPin = lanPin;
        }
    }

    private record Call(String route, String origin, String method, String path, String token, String body) {}

    private static final class FakeTransport implements ConnectionRouter.Transport {
        boolean lanNetwork = true;
        boolean tailscaleVpn = true;
        final Map<String, String> lanPins = new HashMap<>();
        final Map<String, Long> lanDelaysMs = new HashMap<>();
        final Map<String, Boolean> lanSendFailDispatched = new HashMap<>();
        boolean tailscaleUnreachable;
        int nextStatus = 200;
        boolean nextRemoved;
        String nextToken = TOKEN;

        final List<Call> calls = Collections.synchronizedList(new ArrayList<>());
        final AtomicInteger preflightCount = new AtomicInteger();

        void enableLan(String origin, String pin) {
            lanPins.put(origin, pin);
        }

        void disableLan(String origin) {
            lanPins.remove(origin);
        }

        @Override
        public boolean hasLanNetwork() {
            return lanNetwork;
        }

        @Override
        public boolean preflightLan(String lanOrigin, String lanPin, int timeoutMs)
                throws ConnectionRouter.TransportException {
            preflightCount.incrementAndGet();
            calls.add(new Call("lan-preflight", lanOrigin, "GET", "/api/health", null, null));
            sleepDelay(lanOrigin);
            if (!lanNetwork) {
                throw new ConnectionRouter.TransportException(
                        ConnectionRouter.TransportException.Kind.NO_LAN_NETWORK, false, "no wifi");
            }
            String actualPin = lanPins.get(lanOrigin);
            if (actualPin == null) {
                throw new ConnectionRouter.TransportException(
                        ConnectionRouter.TransportException.Kind.UNREACHABLE, false, "unreachable");
            }
            if (!actualPin.equals(lanPin)) {
                throw new ConnectionRouter.TransportException(
                        ConnectionRouter.TransportException.Kind.PIN_MISMATCH, false, "wrong pin");
            }
            return true;
        }

        @Override
        public ConnectionRouter.RawResponse sendLan(
                String lanOrigin,
                String lanPin,
                String method,
                String path,
                String token,
                String bodyJson,
                int connectTimeoutMs,
                int readTimeoutMs) throws ConnectionRouter.TransportException {
            sleepDelay(lanOrigin);
            String actualPin = lanPins.get(lanOrigin);
            if (actualPin == null) {
                throw new ConnectionRouter.TransportException(
                        ConnectionRouter.TransportException.Kind.UNREACHABLE, false, "unreachable");
            }
            if (!actualPin.equals(lanPin)) {
                throw new ConnectionRouter.TransportException(
                        ConnectionRouter.TransportException.Kind.PIN_MISMATCH, false, "wrong pin");
            }
            calls.add(new Call("lan", lanOrigin, method, path, token, bodyJson));
            if (Boolean.TRUE.equals(lanSendFailDispatched.get(lanOrigin))) {
                throw new ConnectionRouter.TransportException(
                        ConnectionRouter.TransportException.Kind.UNREACHABLE, true, "dropped after dispatch");
            }
            return new ConnectionRouter.RawResponse(nextStatus, "{}", "/api/pair".equals(path) ? nextToken : null, null, nextRemoved);
        }

        @Override
        public ConnectionRouter.RawResponse sendTailscale(
                String tailscaleOrigin,
                String method,
                String path,
                String token,
                String bodyJson,
                int connectTimeoutMs,
                int readTimeoutMs) throws ConnectionRouter.TransportException {
            if (!tailscaleVpn) {
                throw new ConnectionRouter.TransportException(
                        ConnectionRouter.TransportException.Kind.NO_VPN, false, "vpn off");
            }
            calls.add(new Call("tailscale", tailscaleOrigin, method, path, token, bodyJson));
            if (tailscaleUnreachable) {
                throw new ConnectionRouter.TransportException(
                        ConnectionRouter.TransportException.Kind.UNREACHABLE, true, "tailscale unreachable");
            }
            return new ConnectionRouter.RawResponse(nextStatus, "{}", "/api/pair".equals(path) ? nextToken : null, null, nextRemoved);
        }

        private void sleepDelay(String origin) {
            Long delay = lanDelaysMs.get(origin);
            if (delay != null && delay > 0) {
                try {
                    Thread.sleep(delay);
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                }
            }
        }

        long countRoute(String route) {
            synchronized (calls) {
                return calls.stream().filter(c -> route.equals(c.route())).count();
            }
        }
    }

    @Test
    public void pairsNearbyOverEncryptedLanWithoutTailscale() throws Exception {
        FakeStore store = new FakeStore();
        FakeTransport transport = new FakeTransport();
        FakeClock clock = new FakeClock();
        FakeDiscovery discovery = new FakeDiscovery();
        transport.tailscaleVpn = false;
        transport.enableLan(LAN1, PIN);

        ConnectionRouter router = new ConnectionRouter(store, transport, clock, discovery, null, false);
        ConnectionRouter.RawResponse res = router.request(
                "POST", "/api/pair", "{\"code\":\"123456\",\"name\":\"Pixel\"}",
                "", new ConnectionRouter.PairLanInput(Collections.singletonList(LAN1), PIN), null);

        assertEquals(200, res.status());
        assertTrue(router.paired());
        assertEquals(1, transport.preflightCount.get());
        assertEquals(1, transport.countRoute("lan"));
        assertEquals(0, transport.countRoute("tailscale"));

        // Verify preflight carried no token and no body.
        Call pre = transport.calls.get(0);
        assertEquals("lan-preflight", pre.route());
        assertEquals("/api/health", pre.path());
        assertNull(pre.token());
        assertNull(pre.body());

        ConnectionRouter.ConnectionStatus status = router.connection(null);
        assertEquals("auto", status.mode());
        assertEquals("lan", status.route());
        assertTrue(status.hasLan());
        assertFalse(status.hasTailscale());
        String json = status.toJson();
        assertFalse(json.contains(TOKEN));
        assertFalse(json.contains(PIN));
        assertFalse(json.contains("192.168"));
    }

    @Test
    public void preservesLegacyTailscaleStoreAndRejectsLanModeWithoutLanConfig() throws Exception {
        FakeStore store = new FakeStore();
        store.saved = PairingRecord.decodeV1(TS + "\n" + TOKEN);
        FakeTransport transport = new FakeTransport();
        FakeClock clock = new FakeClock();
        ConnectionRouter router = new ConnectionRouter(store, transport, clock, new FakeDiscovery(), null, false);

        ConnectionRouter.RawResponse res = router.request("GET", "/api/today", null, null, null, null);
        assertEquals(200, res.status());
        assertEquals(0, transport.preflightCount.get());
        assertEquals(1, transport.countRoute("tailscale"));

        ConnectionRouter.ConnectionStatus status = router.connection(null);
        assertEquals("auto", status.mode());
        assertEquals("tailscale", status.route());
        assertFalse(status.hasLan());
        assertTrue(status.hasTailscale());

        try {
            router.connection("lan");
            fail("Expected refusal when switching Tailscale-only pairing to lan mode");
        } catch (ConnectionRouter.Refused expected) {
            assertTrue(expected.getMessage().contains("LAN"));
        }
    }

    @Test
    public void autoModePrefersLanFallsBackToTailscaleHonorsCooldownAndSwitchesBack() throws Exception {
        FakeStore store = new FakeStore();
        FakeTransport transport = new FakeTransport();
        FakeClock clock = new FakeClock();
        FakeDiscovery discovery = new FakeDiscovery();
        transport.enableLan(LAN1, PIN);

        ConnectionRouter router = new ConnectionRouter(store, transport, clock, discovery, null, false);
        router.request(
                "POST", "/api/pair", "{\"code\":\"123456\",\"name\":\"Pixel\"}",
                TS, new ConnectionRouter.PairLanInput(Collections.singletonList(LAN1), PIN), "auto");
        transport.calls.clear();
        transport.preflightCount.set(0);

        // Steady-state GET on LAN skips preflight completely (0 extra round-trips).
        router.request("GET", "/api/today", null, null, null, null);
        assertEquals(0, transport.preflightCount.get());
        assertEquals(1, transport.countRoute("lan"));
        assertEquals("lan", router.connection(null).route());

        // LAN drops: GET fails over cleanly to Tailscale and enters 15s cooldown.
        transport.disableLan(LAN1);
        router.request("GET", "/api/inbox", null, null, null, null);
        assertEquals("tailscale", router.connection(null).route());
        assertEquals(1, transport.countRoute("tailscale"));
        assertEquals(1, discovery.searchTriggers);

        // Within 15s cooldown, subsequent GETs go directly to Tailscale with ZERO LAN probes.
        transport.calls.clear();
        transport.preflightCount.set(0);
        clock.advance(10_000L);
        router.request("GET", "/api/drafts", null, null, null, null);
        router.request("GET", "/api/familiars", null, null, null, null);
        assertEquals(0, transport.preflightCount.get());
        assertEquals(0, transport.countRoute("lan"));
        assertEquals(2, transport.countRoute("tailscale"));

        // Cooldown expires while LAN still down -> single probe fails -> backs off to 30s.
        clock.advance(6_000L);
        router.request("GET", "/api/today", null, null, null, null);
        assertEquals(1, transport.preflightCount.get());
        assertEquals("tailscale", router.connection(null).route());

        // Within 30s backoff, still 0 probes.
        clock.advance(20_000L);
        router.request("GET", "/api/today", null, null, null, null);
        assertEquals(1, transport.preflightCount.get());

        // Return to LAN and pass cooldown -> switches back to LAN automatically.
        transport.enableLan(LAN1, PIN);
        clock.advance(15_000L);
        router.request("GET", "/api/today", null, null, null, null);
        assertEquals("lan", router.connection(null).route());
        assertEquals(1, transport.countRoute("lan"));
    }

    @Test
    public void wifiReconnectResetsCooldownForImmediateSwitchBack() throws Exception {
        FakeStore store = new FakeStore();
        store.saved = new PairingRecord(TS, Collections.singletonList(LAN1), PIN, "auto", TOKEN);
        FakeTransport transport = new FakeTransport();
        FakeClock clock = new FakeClock();
        ConnectionRouter router = new ConnectionRouter(store, transport, clock, new FakeDiscovery(), null, false);

        // Cold start fails LAN -> falls back to Tailscale in cooldown.
        router.request("GET", "/api/today", null, null, null, null);
        assertEquals("tailscale", router.connection(null).route());

        // Return home: Wi-Fi connects before cooldown expires.
        transport.enableLan(LAN1, PIN);
        router.onLanNetworkChanged();
        router.request("GET", "/api/today", null, null, null, null);
        assertEquals("lan", router.connection(null).route());
    }

    @Test
    public void neverReplaysPostAfterDispatchEvenInAutoMode() throws Exception {
        FakeStore store = new FakeStore();
        store.saved = new PairingRecord(TS, Collections.singletonList(LAN1), PIN, "auto", TOKEN);
        FakeTransport transport = new FakeTransport();
        transport.enableLan(LAN1, PIN);
        transport.lanSendFailDispatched.put(LAN1, true); // preflight succeeds, POST drops mid-flight!
        FakeClock clock = new FakeClock();

        ConnectionRouter router = new ConnectionRouter(store, transport, clock, new FakeDiscovery(), null, false);
        try {
            router.request("POST", "/api/drafts/d1/send", "{\"text\":\"hi\"}", null, null, null);
            fail("Expected error after dispatched POST dropped on LAN");
        } catch (ConnectionRouter.Refused expected) {
            assertTrue(expected.getMessage().contains("local network"));
        }
        assertEquals(1, transport.preflightCount.get());
        assertEquals(1, transport.countRoute("lan"));
        assertEquals(0, transport.countRoute("tailscale")); // MUST NOT REPLAY!
    }

    @Test
    public void postPreflightsWithoutSecretsAndRoutesOnceToTailscaleWhenLanDown() throws Exception {
        FakeStore store = new FakeStore();
        store.saved = new PairingRecord(TS, Collections.singletonList(LAN1), PIN, "auto", TOKEN);
        FakeTransport transport = new FakeTransport();
        // LAN is down
        ConnectionRouter router = new ConnectionRouter(store, transport, new FakeClock(), new FakeDiscovery(), null, false);

        ConnectionRouter.RawResponse res = router.request(
                "POST", "/api/inbox/answer", "{\"id\":\"1\",\"kind\":\"ask\",\"answer\":\"yes\"}", null, null, null);
        assertEquals(200, res.status());
        assertEquals(1, transport.preflightCount.get());
        assertEquals(0, transport.countRoute("lan"));
        assertEquals(1, transport.countRoute("tailscale"));
        // Preflight sent zero credentials.
        assertNull(transport.calls.get(0).token());
        assertNull(transport.calls.get(0).body());
    }

    @Test
    public void wrongCertPinBlocksSecretsInLanModeAndFallsBackSafelyInAutoMode() throws Exception {
        FakeStore store = new FakeStore();
        store.saved = new PairingRecord(TS, Collections.singletonList(LAN1), PIN, "lan", TOKEN);
        FakeTransport transport = new FakeTransport();
        transport.enableLan(LAN1, WRONG_PIN); // Impostor cert on LAN!
        ConnectionRouter router = new ConnectionRouter(store, transport, new FakeClock(), new FakeDiscovery(), null, false);

        // In LAN-only mode: rejected at preflight, zero secrets transmitted, zero Tailscale calls.
        try {
            router.request("POST", "/api/inbox/answer", "{\"id\":\"1\"}", null, null, null);
            fail("Expected pin mismatch refusal in lan mode");
        } catch (ConnectionRouter.Refused expected) {
            assertTrue(expected.getMessage().contains("certificate"));
        }
        assertEquals(1, transport.preflightCount.get());
        assertEquals(0, transport.countRoute("lan"));
        assertEquals(0, transport.countRoute("tailscale"));

        // Switch to auto mode: impostor on LAN rejected before secrets, safely uses Tailscale tunnel.
        router.connection("auto");
        transport.calls.clear();
        transport.preflightCount.set(0);
        ConnectionRouter.RawResponse res = router.request("GET", "/api/today", null, null, null, null);
        assertEquals(200, res.status());
        assertEquals(1, transport.preflightCount.get());
        assertEquals(0, transport.countRoute("lan"));
        assertEquals(1, transport.countRoute("tailscale"));
    }

    @Test
    public void enforcesLanOnlyAndTailscaleOnlyModesAndPersistsModeChanges() throws Exception {
        FakeStore store = new FakeStore();
        store.saved = new PairingRecord(TS, Collections.singletonList(LAN1), PIN, "auto", TOKEN);
        FakeTransport transport = new FakeTransport();
        transport.enableLan(LAN1, PIN);
        FakeDiscovery discovery = new FakeDiscovery();

        ConnectionRouter router = new ConnectionRouter(store, transport, new FakeClock(), discovery, null, false);
        router.request("GET", "/api/today", null, null, null, null);
        assertEquals("lan", router.connection(null).route());

        // Switch to tailscale-only: persists mode, stops NSD, never touches LAN.
        ConnectionRouter.ConnectionStatus tsStatus = router.connection("tailscale");
        assertEquals("tailscale", tsStatus.mode());
        assertNull(tsStatus.route());
        assertFalse(discovery.active);
        assertEquals("tailscale", store.saved.mode);

        transport.calls.clear();
        transport.preflightCount.set(0);
        router.request("GET", "/api/today", null, null, null, null);
        assertEquals(0, transport.preflightCount.get());
        assertEquals(0, transport.countRoute("lan"));
        assertEquals(1, transport.countRoute("tailscale"));
        assertEquals("tailscale", router.connection(null).route());

        // Switch to lan-only: persists mode, never falls back to Tailscale when LAN dies.
        ConnectionRouter.ConnectionStatus lanStatus = router.connection("lan");
        assertEquals("lan", lanStatus.mode());
        assertNull(lanStatus.route());
        assertTrue(discovery.active);
        assertEquals("lan", store.saved.mode);

        transport.disableLan(LAN1);
        transport.calls.clear();
        try {
            router.request("GET", "/api/today", null, null, null, null);
            fail("Expected failure when LAN is down in lan-only mode");
        } catch (ConnectionRouter.Refused expected) {
            assertTrue(expected.getMessage().contains("local network"));
        }
        assertEquals(0, transport.countRoute("tailscale"));

        // Mode survives app restart (fresh router reading same store).
        ConnectionRouter restarted = new ConnectionRouter(store, transport, new FakeClock(), new FakeDiscovery(), null, false);
        assertEquals("lan", restarted.connection(null).mode());
    }

    @Test
    public void nsdDiscoveredIpRecoversFromDhcpChangeAndOnlyPersistsAfterPinnedVerification() throws Exception {
        FakeStore store = new FakeStore();
        store.saved = new PairingRecord(TS, Collections.singletonList(LAN1), PIN, "lan", TOKEN);
        FakeTransport transport = new FakeTransport();
        FakeClock clock = new FakeClock();
        FakeDiscovery discovery = new FakeDiscovery();
        // Old IP LAN1 is gone; Mac moved to LAN3 via DHCP.
        transport.enableLan(LAN3, PIN);

        ConnectionRouter router = new ConnectionRouter(store, transport, clock, discovery, null, false);
        try {
            router.request("GET", "/api/today", null, null, null, null);
            fail("Expected failure before NSD discovers new IP");
        } catch (ConnectionRouter.Refused expected) {
            assertEquals(1, discovery.searchTriggers);
        }

        // Spoofed/unreachable NSD IP is NOT persisted.
        int savesBefore = store.saveCount;
        router.onLanOriginDiscovered(PIN, LAN2);
        assertEquals(savesBefore, store.saveCount);

        // Real Mac's new IP discovered by NSD -> pinned TLS succeeds -> promoted & persisted!
        router.onLanOriginDiscovered(PIN, LAN3);
        ConnectionRouter.RawResponse res = router.request("GET", "/api/today", null, null, null, null);
        assertEquals(200, res.status());
        assertEquals("lan", router.connection(null).route());
        assertEquals(LAN3, store.saved.lanOrigins.get(0));
    }

    @Test
    public void cellularFastPathSkipsLanAndParallelPreflightBeatsSequentialStalls() throws Exception {
        FakeStore store = new FakeStore();
        store.saved = new PairingRecord(TS, Arrays.asList(LAN1, LAN2, LAN3), PIN, "auto", TOKEN);
        FakeTransport transport = new FakeTransport();
        FakeClock clock = new FakeClock();
        ExecutorService pool = Executors.newFixedThreadPool(4);
        try {
            // Cellular only (no Wi-Fi/Ethernet): skips LAN in 0 probes!
            transport.lanNetwork = false;
            ConnectionRouter cellularRouter = new ConnectionRouter(store, transport, clock, new FakeDiscovery(), pool, false);
            cellularRouter.request("GET", "/api/today", null, null, null, null);
            assertEquals(0, transport.preflightCount.get());
            assertEquals("tailscale", cellularRouter.connection(null).route());

            // Multi-interface Wi-Fi: first two IPs stall 250ms each, third responds in 5ms.
            // Parallel preflight must select LAN3 much faster than sequential (>500ms).
            transport.lanNetwork = true;
            transport.lanDelaysMs.put(LAN1, 250L);
            transport.lanDelaysMs.put(LAN2, 250L);
            transport.lanDelaysMs.put(LAN3, 5L);
            transport.enableLan(LAN3, PIN);

            ConnectionRouter parallelRouter = new ConnectionRouter(store, transport, clock, new FakeDiscovery(), pool, false);
            long t0 = System.nanoTime();
            parallelRouter.request("GET", "/api/today", null, null, null, null);
            long elapsedMs = (System.nanoTime() - t0) / 1_000_000L;
            assertEquals("lan", parallelRouter.connection(null).route());
            assertTrue("Expected parallel preflight < 200ms, took " + elapsedMs + "ms", elapsedMs < 200L);
        } finally {
            pool.shutdownNow();
        }
    }

    @Test
    public void rejectsInvalidInputsAndDropsPairingOnlyWhenRemoved() throws Exception {
        FakeStore store = new FakeStore();
        store.saved = new PairingRecord(TS, Collections.singletonList(LAN1), PIN, "auto", TOKEN);
        FakeTransport transport = new FakeTransport();
        transport.enableLan(LAN1, PIN);
        FakeDiscovery discovery = new FakeDiscovery();
        ConnectionRouter router = new ConnectionRouter(store, transport, new FakeClock(), discovery, null, false);

        // Non-pair requests refuse origin, lan, or mode.
        try {
            router.request("GET", "/api/today", null, TS, null, null);
            fail("Expected refusal for origin on non-pair request");
        } catch (ConnectionRouter.Refused ignored) {}
        try {
            router.request("GET", "/api/today", null, null,
                    new ConnectionRouter.PairLanInput(Collections.singletonList(LAN1), PIN), null);
            fail("Expected refusal for lan on non-pair request");
        } catch (ConnectionRouter.Refused ignored) {}
        try {
            router.request("GET", "/api/today", null, null, null, "lan");
            fail("Expected refusal for mode on non-pair request");
        } catch (ConnectionRouter.Refused ignored) {}

        // A plain 401 may come from another copy of Grimoire on that Mac, so the pairing stays.
        transport.nextStatus = 401;
        assertEquals(401, router.request("GET", "/api/today", null, null, null, null).status());
        assertTrue(router.paired());

        // Unpairing drops it here even when the Mac refuses the phone.
        FakeStore other = new FakeStore();
        other.saved = new PairingRecord(TS, Collections.singletonList(LAN1), PIN, "auto", TOKEN);
        ConnectionRouter unpairing = new ConnectionRouter(other, transport, new FakeClock(), new FakeDiscovery(), null, false);
        unpairing.request("POST", "/api/unpair", null, null, null, null);
        assertFalse(unpairing.paired());

        // A removal drops the pairing and stops discovery.
        transport.nextRemoved = true;
        ConnectionRouter.RawResponse unauthorized = router.request("GET", "/api/today", null, null, null, null);
        assertEquals(401, unauthorized.status());
        assertFalse(router.paired());
        assertFalse(discovery.active);
        assertEquals(1, store.clearCount);
    }
}
