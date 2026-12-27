package dev.talix.grimoire.mobile;

import java.util.ArrayList;
import java.util.Collections;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Set;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Future;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicReference;

/**
 * Pure-Java routing, preflight, failover, cooldown, and switch-back state machine for talking to
 * the paired Mac over pinned LAN HTTPS and/or Tailscale HTTP.
 *
 * Key invariants:
 * - LAN traffic always uses exact DER leaf cert pinning (never system CAs).
 * - Preflight uses unauthenticated GET /api/health (never sends pairing codes or Bearer tokens).
 * - POST is never replayed after dispatch to a transport.
 * - GET may fail over cleanly between LAN and Tailscale in auto mode.
 */
final class ConnectionRouter {
    static final int LAN_PREFLIGHT_TIMEOUT_MS = 1_200;
    static final int LAN_CONNECT_TIMEOUT_MS = 1_500;
    static final int TAILSCALE_CONNECT_TIMEOUT_MS = 10_000;
    // /api/events holds a request for up to 25 seconds.
    static final int READ_TIMEOUT_MS = 45_000;

    static final long[] LAN_COOLDOWNS_MS = {15_000L, 30_000L, 60_000L, 120_000L};
    private static final int PARALLEL_PREFLIGHT_BATCH = 4;

    static final String NOT_PAIRED =
            "This phone isn't paired. Pair it again from Grimoire's settings on your Mac.";

    enum Route {
        LAN("lan"),
        TAILSCALE("tailscale");

        final String wire;

        Route(String wire) {
            this.wire = wire;
        }
    }

    /** A failure the page shows as is. */
    static final class Refused extends Exception {
        private static final long serialVersionUID = 1L;

        Refused(String message) {
            super(message);
        }
    }

    /** Transport-level error returned by the HTTP/TLS layer. */
    static final class TransportException extends Exception {
        private static final long serialVersionUID = 1L;

        enum Kind {
            UNREACHABLE,
            PIN_MISMATCH,
            NO_VPN,
            NO_LAN_NETWORK,
            PROTOCOL
        }

        final Kind kind;
        /** True once bytes of the request may have been written to the peer. */
        final boolean dispatched;

        TransportException(Kind kind, boolean dispatched, String message) {
            super(message);
            this.kind = kind;
            this.dispatched = dispatched;
        }
    }

    /** {@code removed} means the Mac says it removed this phone. Any other 401 may come from another copy of Grimoire on it. */
    record RawResponse(int status, Object body, String extractedToken, String extractedMac, boolean removed) {
        RawResponse(int status, Object body, String extractedToken) {
            this(status, body, extractedToken, null, false);
        }
    }

    record PairLanInput(List<String> origins, String pin) {}

    record ConnectionStatus(String mode, String route, boolean hasLan, boolean hasTailscale) {
        String toJson() {
            String routeJson = route == null ? "null" : "\"" + route + "\"";
            return "{\"mode\":\"" + mode + "\",\"route\":" + routeJson
                    + ",\"hasLan\":" + hasLan + ",\"hasTailscale\":" + hasTailscale + "}";
        }
    }

    interface Store {
        PairingRecord load();

        void save(PairingRecord record) throws Exception;

        void clear();
    }

    interface Transport {
        boolean hasLanNetwork();

        boolean preflightLan(String lanOrigin, String lanPin, int timeoutMs) throws TransportException;

        RawResponse sendLan(
                String lanOrigin,
                String lanPin,
                String method,
                String path,
                String token,
                String bodyJson,
                int connectTimeoutMs,
                int readTimeoutMs) throws TransportException;

        RawResponse sendTailscale(
                String tailscaleOrigin,
                String method,
                String path,
                String token,
                String bodyJson,
                int connectTimeoutMs,
                int readTimeoutMs) throws TransportException;
    }

    interface Clock {
        long elapsedRealtimeMs();
    }

    interface DiscoveryControl {
        void sync(String lanPin, boolean active);

        void triggerSearch(String lanPin);
    }

    static final DiscoveryControl NO_DISCOVERY = new DiscoveryControl() {
        @Override
        public void sync(String lanPin, boolean active) {}

        @Override
        public void triggerSearch(String lanPin) {}
    };

    private final Store store;
    private final Transport transport;
    private final Clock clock;
    private final DiscoveryControl discovery;
    private final ExecutorService probeExecutor;
    private final boolean backgroundProbesEnabled;

    private boolean loaded;
    private PairingRecord pairing;
    // Bumped whenever the pairing changes (pair/forget/unpair/removed), so replies from older pairings drop.
    private long generation;

    private Route activeRoute;
    private String activeLanOrigin;
    private final List<String> discoveredLanOrigins = new ArrayList<>();
    private int lanFailureStreak;
    private long lanCooldownUntilMs;
    private boolean foreground = true;
    private final AtomicBoolean backgroundProbeInFlight = new AtomicBoolean();

    ConnectionRouter(
            Store store,
            Transport transport,
            Clock clock,
            DiscoveryControl discovery,
            ExecutorService probeExecutor,
            boolean backgroundProbesEnabled) {
        this.store = store;
        this.transport = transport;
        this.clock = clock;
        this.discovery = discovery == null ? NO_DISCOVERY : discovery;
        this.probeExecutor = probeExecutor;
        this.backgroundProbesEnabled = backgroundProbesEnabled;
    }

    synchronized boolean paired() {
        return current() != null;
    }

    /** The paired Mac's display name, or null when unpaired. */
    synchronized String macName() {
        PairingRecord now = current();
        return now == null ? null : now.name;
    }

    synchronized boolean matches(String origin, String pin) {
        PairingRecord now = current();
        return now != null && ((pin != null && pin.equals(now.lanPin))
                || (origin != null && origin.equals(now.tailscaleOrigin)));
    }

    synchronized void forget() {
        dropLocked();
    }

    synchronized void onForeground() {
        foreground = true;
        current();
        syncDiscoveryLocked();
        if (shouldBackgroundProbeLocked()) {
            scheduleBackgroundLanProbe();
        }
    }

    synchronized void onBackground() {
        foreground = false;
        discovery.sync(null, false);
    }

    /** Called by ConnectivityManager when Wi-Fi/Ethernet comes up or its link properties change. */
    synchronized void onLanNetworkChanged() {
        lanFailureStreak = 0;
        lanCooldownUntilMs = 0L;
        current();
        syncDiscoveryLocked();
        if (shouldBackgroundProbeLocked()) {
            scheduleBackgroundLanProbe();
        }
    }

    /** Called by ConnectivityManager when all local Wi-Fi/Ethernet networks disappear. */
    synchronized void onLanNetworkLost() {
        if (activeRoute == Route.LAN) {
            activeRoute = null;
        }
        activeLanOrigin = null;
        syncDiscoveryLocked();
    }

    /** Called by Android NSD when Grimoire-<pin16> resolves to a private IPv4 origin. */
    synchronized void onLanOriginDiscovered(String pin, String origin) {
        String canonical = Rules.lanOrigin(origin);
        if (canonical == null || pin == null) return;
        PairingRecord now = current();
        if (now == null || !pin.equals(now.lanPin)) return;
        discoveredLanOrigins.remove(canonical);
        discoveredLanOrigins.add(0, canonical);
        while (discoveredLanOrigins.size() > Rules.MAX_LAN_ORIGINS) {
            discoveredLanOrigins.remove(discoveredLanOrigins.size() - 1);
        }
        lanFailureStreak = 0;
        lanCooldownUntilMs = 0L;
        if (shouldBackgroundProbeLocked()
                || (foreground && !Rules.MODE_TAILSCALE.equals(now.mode) && !canonical.equals(activeLanOrigin))) {
            scheduleBackgroundLanProbe();
        }
    }

    /** Implements the "connection" bridge action. Persists mode when non-null. */
    synchronized ConnectionStatus connection(String requestedMode) throws Refused {
        PairingRecord now = current();
        if (requestedMode != null) {
            String canonicalMode = Rules.connectionMode(requestedMode);
            if (canonicalMode == null) {
                throw new Refused("mode must be auto, lan, or tailscale.");
            }
            if (now == null) throw new Refused(NOT_PAIRED);
            if (Rules.MODE_LAN.equals(canonicalMode) && !now.hasLan()) {
                throw new Refused("This pairing has no nearby LAN setup. Pair again near your Mac to use LAN.");
            }
            if (Rules.MODE_TAILSCALE.equals(canonicalMode) && !now.hasTailscale()) {
                throw new Refused("This pairing has no Tailscale address. Pair again with Tailscale to use Tailscale.");
            }
            if (!canonicalMode.equals(now.mode)) {
                PairingRecord updated = now.withMode(canonicalMode);
                try {
                    store.save(updated);
                } catch (Exception e) {
                    throw new Refused("Couldn't save the connection mode on this phone.");
                }
                pairing = updated;
                now = updated;
                if (Rules.MODE_LAN.equals(canonicalMode)) {
                    if (activeRoute == Route.TAILSCALE) activeRoute = null;
                    lanFailureStreak = 0;
                    lanCooldownUntilMs = 0L;
                } else if (Rules.MODE_TAILSCALE.equals(canonicalMode)) {
                    if (activeRoute == Route.LAN) activeRoute = null;
                    activeLanOrigin = null;
                } else {
                    lanFailureStreak = 0;
                    lanCooldownUntilMs = 0L;
                }
                syncDiscoveryLocked();
                if (shouldBackgroundProbeLocked()) {
                    scheduleBackgroundLanProbe();
                }
            }
        }
        if (now == null) {
            return new ConnectionStatus(Rules.MODE_AUTO, null, false, false);
        }
        String routeWire = null;
        if (activeRoute == Route.LAN && now.hasLan() && !Rules.MODE_TAILSCALE.equals(now.mode)) {
            routeWire = Route.LAN.wire;
        } else if (activeRoute == Route.TAILSCALE && now.hasTailscale() && !Rules.MODE_LAN.equals(now.mode)) {
            routeWire = Route.TAILSCALE.wire;
        }
        return new ConnectionStatus(now.mode, routeWire, now.hasLan(), now.hasTailscale());
    }

    /** Executes a validated "request" bridge action and returns the raw response. */
    RawResponse request(
            String method,
            String path,
            String bodyJson,
            String origin,
            PairLanInput lan,
            String mode) throws Refused {
        if (!"GET".equals(method) && !"POST".equals(method)) {
            throw new Refused("Only GET and POST are allowed.");
        }
        if (!Rules.apiPath(path)) {
            throw new Refused("That path isn't part of Grimoire's API.");
        }
        if ("GET".equals(method) && bodyJson != null) {
            throw new Refused("A GET request can't have a body.");
        }
        String route = Rules.route(path);
        boolean pair = "/api/pair".equals(route);
        if (pair) {
            if (!"POST".equals(method) || !"/api/pair".equals(path)) {
                throw new Refused("Pairing is POST /api/pair.");
            }
            if (bodyJson == null) {
                throw new Refused("Pairing needs a code.");
            }
            return executePair(bodyJson, origin, lan, mode);
        }
        if (origin != null || lan != null || mode != null) {
            throw new Refused("Only pairing takes an origin, lan config, or mode.");
        }
        return executeAuthenticated(method, path, route, bodyJson);
    }

    private RawResponse executePair(String bodyJson, String rawOrigin, PairLanInput rawLan, String rawMode)
            throws Refused {
        String tailscaleOrigin = null;
        if (rawOrigin != null && !rawOrigin.isEmpty()) {
            tailscaleOrigin = Rules.macOrigin(rawOrigin);
            if (tailscaleOrigin == null) {
                throw new Refused("Pair with your Mac's Tailscale address, like http://100.101.102.103:"
                        + Rules.PORT + ".");
            }
        }
        String lanPin = null;
        List<String> lanOrigins = Collections.emptyList();
        if (rawLan != null) {
            if (!Rules.certPin(rawLan.pin())) {
                throw new Refused("Pairing LAN pin must be a 64-character lowercase SHA-256 hex digest.");
            }
            lanPin = rawLan.pin();
            if (rawLan.origins() == null) {
                throw new Refused("Pairing LAN origins must be a list.");
            }
            Set<String> seen = new LinkedHashSet<>();
            List<String> clean = new ArrayList<>();
            for (String candidate : rawLan.origins()) {
                String canonical = Rules.lanOrigin(candidate);
                if (canonical == null) {
                    throw new Refused("Pairing LAN origins must be strict https://<private-IPv4>:"
                            + Rules.PORT + " addresses.");
                }
                if (seen.add(canonical)) {
                    if (seen.size() > Rules.MAX_LAN_ORIGINS) {
                        throw new Refused("Too many LAN addresses in pairing data.");
                    }
                    clean.add(canonical);
                }
            }
            lanOrigins = clean;
        }
        String mode = rawMode == null ? Rules.MODE_AUTO : Rules.connectionMode(rawMode);
        if (mode == null) {
            throw new Refused("mode must be auto, lan, or tailscale.");
        }
        if (tailscaleOrigin == null && lanPin == null) {
            throw new Refused("Pair with your Mac's nearby LAN info or Tailscale address.");
        }
        if (Rules.MODE_LAN.equals(mode) && lanPin == null) {
            throw new Refused("LAN mode requires nearby LAN pairing info.");
        }
        if (Rules.MODE_TAILSCALE.equals(mode) && tailscaleOrigin == null) {
            throw new Refused("Tailscale mode requires a Tailscale address.");
        }
        if (tailscaleOrigin == null && lanOrigins.isEmpty()) {
            throw new Refused("Pairing needs at least one reachable LAN or Tailscale address.");
        }

        long started;
        synchronized (this) {
            current();
            started = generation;
        }

        // Preflight selects a single route before dispatching POST /api/pair (no replay after dispatch).
        Route chosenRoute;
        String chosenLanOrigin = null;
        if (Rules.MODE_TAILSCALE.equals(mode)) {
            chosenRoute = Route.TAILSCALE;
        } else if (Rules.MODE_LAN.equals(mode)) {
            if (lanOrigins.isEmpty()) {
                throw new Refused("Pairing in LAN mode needs at least one LAN address.");
            }
            if (!transport.hasLanNetwork()) {
                throw new Refused("Connect this phone to Wi-Fi on the same network as your Mac to pair over LAN.");
            }
            PreflightResult pre = preflightCandidates(lanOrigins, lanPin);
            if (pre.winner == null) {
                throw lanFailureError(pre.sawPinMismatch, true);
            }
            chosenRoute = Route.LAN;
            chosenLanOrigin = pre.winner;
        } else {
            // Auto mode: prefer LAN when available, fall back to Tailscale if preflight can't reach LAN.
            PreflightResult pre = PreflightResult.none(false);
            if (lanPin != null && !lanOrigins.isEmpty() && transport.hasLanNetwork()) {
                pre = preflightCandidates(lanOrigins, lanPin);
            }
            if (pre.winner != null) {
                chosenRoute = Route.LAN;
                chosenLanOrigin = pre.winner;
            } else if (tailscaleOrigin != null) {
                chosenRoute = Route.TAILSCALE;
            } else if (!transport.hasLanNetwork()) {
                throw new Refused("Connect this phone to Wi-Fi on the same network as your Mac to pair nearby.");
            } else {
                throw lanFailureError(pre.sawPinMismatch, true);
            }
        }

        RawResponse result;
        try {
            if (chosenRoute == Route.LAN) {
                result = transport.sendLan(
                        chosenLanOrigin, lanPin, "POST", "/api/pair", null, bodyJson,
                        LAN_CONNECT_TIMEOUT_MS, READ_TIMEOUT_MS);
            } else {
                result = transport.sendTailscale(
                        tailscaleOrigin, "POST", "/api/pair", null, bodyJson,
                        TAILSCALE_CONNECT_TIMEOUT_MS, READ_TIMEOUT_MS);
            }
        } catch (TransportException e) {
            throw describeTransportError(e, chosenRoute == Route.LAN, tailscaleOrigin != null);
        }

        if (result.status() == 200) {
            String newToken = result.extractedToken();
            if (!Rules.token(newToken)) {
                throw new Refused("The Mac's pairing answer had no usable token.");
            }
            List<String> orderedLan = lanOrigins;
            if (chosenLanOrigin != null && !lanOrigins.isEmpty() && !chosenLanOrigin.equals(lanOrigins.get(0))) {
                List<String> reordered = new ArrayList<>(lanOrigins.size());
                reordered.add(chosenLanOrigin);
                for (String o : lanOrigins) {
                    if (!chosenLanOrigin.equals(o)) reordered.add(o);
                }
                orderedLan = reordered;
            }
            boolean saved = false;
            try {
                synchronized (this) {
                    if (generation != started) {
                        throw new Refused("This phone's pairing changed while pairing.");
                    }
                    try {
                        PairingRecord next = new PairingRecord(
                                tailscaleOrigin, orderedLan, lanPin, mode, newToken, result.extractedMac());
                        store.save(next);
                        pairing = next;
                        loaded = true;
                        generation++;
                        discoveredLanOrigins.clear();
                        activeRoute = chosenRoute;
                        activeLanOrigin = chosenRoute == Route.LAN ? chosenLanOrigin : null;
                        lanFailureStreak = 0;
                        lanCooldownUntilMs = 0L;
                        syncDiscoveryLocked();
                        saved = true;
                    } catch (Exception e) {
                        dropLocked();
                        throw new Refused("Couldn't store the pairing securely on this phone.");
                    }
                }
            } finally {
                if (!saved) {
                    try {
                        if (chosenRoute == Route.LAN) {
                            transport.sendLan(
                                    chosenLanOrigin, lanPin, "POST", "/api/unpair", newToken, null,
                                    LAN_CONNECT_TIMEOUT_MS, READ_TIMEOUT_MS);
                        } else {
                            transport.sendTailscale(
                                    tailscaleOrigin, "POST", "/api/unpair", newToken, null,
                                    TAILSCALE_CONNECT_TIMEOUT_MS, READ_TIMEOUT_MS);
                        }
                    } catch (TransportException | RuntimeException ignored) {
                        // A phone that lost its connection can still be removed on the Mac.
                    }
                }
            }
        } else {
            synchronized (this) {
                if (generation != started) {
                    throw new Refused("This phone was paired again or forgotten while that request ran.");
                }
            }
        }
        return result;
    }

    private RawResponse executeAuthenticated(String method, String path, String route, String bodyJson)
            throws Refused {
        PairingRecord snap;
        long started;
        Route startRoute;
        String startLanOrigin;
        List<String> candidates;
        boolean cooldownActive;
        synchronized (this) {
            snap = current();
            if (snap == null) throw new Refused(NOT_PAIRED);
            started = generation;
            startRoute = activeRoute;
            startLanOrigin = activeLanOrigin;
            candidates = candidateLanOriginsLocked(snap);
            cooldownActive = inLanCooldownLocked();
        }

        RawResponse result = "POST".equals(method)
                ? dispatchPost(snap, started, startLanOrigin, candidates, cooldownActive, path, bodyJson)
                : dispatchGet(snap, started, startRoute, startLanOrigin, candidates, cooldownActive, path);

        synchronized (this) {
            if (generation != started) {
                throw new Refused("This phone was paired again or forgotten while that request ran.");
            }
            boolean unpairing = "/api/unpair".equals(route) && "POST".equals(method);
            if ((result.status() == 401 && (result.removed() || unpairing))
                    || (unpairing && result.status() >= 200 && result.status() < 300)) {
                dropLocked();
            }
        }
        return result;
    }

    /**
     * Dispatches an authenticated POST once. Uses unauthenticated pinned GET /api/health preflight
     * before dispatching over LAN so a dead LAN IP never consumes or replays a POST.
     */
    private RawResponse dispatchPost(
            PairingRecord snap,
            long started,
            String startLanOrigin,
            List<String> candidates,
            boolean cooldownActive,
            String path,
            String bodyJson) throws Refused {
        if (Rules.MODE_TAILSCALE.equals(snap.mode)) {
            return sendTailscaleOnce(snap, started, "POST", path, bodyJson);
        }
        if (Rules.MODE_LAN.equals(snap.mode)) {
            if (!transport.hasLanNetwork()) {
                throw new Refused("Connect this phone to Wi-Fi on the same network as your Mac.");
            }
            PreflightResult pre = preflightWithPreferred(startLanOrigin, candidates, snap.lanPin);
            if (pre.winner == null) {
                onLanFailed(started, snap.lanPin);
                throw lanFailureError(pre.sawPinMismatch, false);
            }
            onLanSucceeded(started, pre.winner);
            try {
                return transport.sendLan(
                        pre.winner, snap.lanPin, "POST", path, snap.token, bodyJson,
                        LAN_CONNECT_TIMEOUT_MS, READ_TIMEOUT_MS);
            } catch (TransportException e) {
                onLanFailed(started, snap.lanPin);
                // Never replay POST after dispatch!
                throw describeTransportError(e, true, false);
            }
        }

        // Auto mode
        boolean tryLanFirst = snap.hasLan()
                && transport.hasLanNetwork()
                && (!cooldownActive || !snap.hasTailscale());

        if (tryLanFirst) {
            PreflightResult pre = preflightWithPreferred(startLanOrigin, candidates, snap.lanPin);
            if (pre.winner != null) {
                onLanSucceeded(started, pre.winner);
                try {
                    return transport.sendLan(
                            pre.winner, snap.lanPin, "POST", path, snap.token, bodyJson,
                            LAN_CONNECT_TIMEOUT_MS, READ_TIMEOUT_MS);
                } catch (TransportException e) {
                    onLanFailed(started, snap.lanPin);
                    // Never replay POST after dispatch, even though Tailscale is configured.
                    throw describeTransportError(e, true, snap.hasTailscale());
                }
            }
            onLanFailed(started, snap.lanPin);
            if (snap.hasTailscale()) {
                return sendTailscaleOnce(snap, started, "POST", path, bodyJson);
            }
            throw lanFailureError(pre.sawPinMismatch, false);
        }

        if (snap.hasTailscale()) {
            try {
                RawResponse response = transport.sendTailscale(
                        snap.tailscaleOrigin, "POST", path, snap.token, bodyJson,
                        TAILSCALE_CONNECT_TIMEOUT_MS, READ_TIMEOUT_MS);
                onTailscaleSucceeded(started);
                return response;
            } catch (TransportException e) {
                // Only if ZERO bytes were dispatched to Tailscale (e.g. VPN off while in LAN cooldown)
                // can we safely route the un-dispatched POST to LAN after preflight.
                if (!e.dispatched && snap.hasLan() && transport.hasLanNetwork()) {
                    PreflightResult pre = preflightWithPreferred(startLanOrigin, candidates, snap.lanPin);
                    if (pre.winner != null) {
                        onLanSucceeded(started, pre.winner);
                        try {
                            return transport.sendLan(
                                    pre.winner, snap.lanPin, "POST", path, snap.token, bodyJson,
                                    LAN_CONNECT_TIMEOUT_MS, READ_TIMEOUT_MS);
                        } catch (TransportException lanErr) {
                            onLanFailed(started, snap.lanPin);
                            throw describeTransportError(lanErr, true, true);
                        }
                    }
                    onLanFailed(started, snap.lanPin);
                }
                throw describeTransportError(e, false, true);
            }
        }

        throw new Refused("Connect this phone to Wi-Fi on the same network as your Mac.");
    }

    /** Dispatches an authenticated GET. Steady-state LAN skips preflight; failures can fail over. */
    private RawResponse dispatchGet(
            PairingRecord snap,
            long started,
            Route startRoute,
            String startLanOrigin,
            List<String> candidates,
            boolean cooldownActive,
            String path) throws Refused {
        if (Rules.MODE_TAILSCALE.equals(snap.mode)) {
            return sendTailscaleOnce(snap, started, "GET", path, null);
        }
        if (Rules.MODE_LAN.equals(snap.mode)) {
            return dispatchGetLanOnly(snap, started, startLanOrigin, candidates, path);
        }

        // Auto mode
        boolean hasLanNet = transport.hasLanNetwork();

        // Fast path 1: already on LAN — send GET directly (0 extra round-trips), fail over on error.
        if (startRoute == Route.LAN && startLanOrigin != null && snap.hasLan() && hasLanNet) {
            try {
                RawResponse res = transport.sendLan(
                        startLanOrigin, snap.lanPin, "GET", path, snap.token, null,
                        LAN_CONNECT_TIMEOUT_MS, READ_TIMEOUT_MS);
                onLanSucceeded(started, startLanOrigin);
                return res;
            } catch (TransportException firstErr) {
                List<String> others = exclude(candidates, startLanOrigin);
                if (!others.isEmpty() && transport.hasLanNetwork()) {
                    PreflightResult pre = preflightCandidates(others, snap.lanPin);
                    if (pre.winner != null) {
                        try {
                            RawResponse res = transport.sendLan(
                                    pre.winner, snap.lanPin, "GET", path, snap.token, null,
                                    LAN_CONNECT_TIMEOUT_MS, READ_TIMEOUT_MS);
                            onLanSucceeded(started, pre.winner);
                            return res;
                        } catch (TransportException ignored) {
                            // Fall through to Tailscale failover.
                        }
                    }
                }
                onLanFailed(started, snap.lanPin);
                if (snap.hasTailscale()) {
                    return sendTailscaleOnce(snap, started, "GET", path, null);
                }
                throw describeTransportError(firstErr, true, false);
            }
        }

        // Fast path 2: Tailscale-only, off Wi-Fi, or currently on Tailscale during LAN cooldown.
        boolean skipLan = !snap.hasLan()
                || !hasLanNet
                || (startRoute == Route.TAILSCALE && cooldownActive);
        if (skipLan && snap.hasTailscale()) {
            try {
                RawResponse res = transport.sendTailscale(
                        snap.tailscaleOrigin, "GET", path, snap.token, null,
                        TAILSCALE_CONNECT_TIMEOUT_MS, READ_TIMEOUT_MS);
                onTailscaleSucceeded(started);
                return res;
            } catch (TransportException tsErr) {
                // If Tailscale failed while Wi-Fi is actually present, bypass cooldown and try LAN!
                if (snap.hasLan() && transport.hasLanNetwork()) {
                    PreflightResult pre = preflightWithPreferred(startLanOrigin, candidates, snap.lanPin);
                    if (pre.winner != null) {
                        try {
                            RawResponse res = transport.sendLan(
                                    pre.winner, snap.lanPin, "GET", path, snap.token, null,
                                    LAN_CONNECT_TIMEOUT_MS, READ_TIMEOUT_MS);
                            onLanSucceeded(started, pre.winner);
                            return res;
                        } catch (TransportException ignored) {
                            onLanFailed(started, snap.lanPin);
                        }
                    } else {
                        onLanFailed(started, snap.lanPin);
                    }
                }
                throw describeTransportError(tsErr, false, true);
            }
        }

        // Probe path: cold start or switch-back to LAN after cooldown expired.
        if (snap.hasLan() && hasLanNet) {
            PreflightResult pre = preflightWithPreferred(startLanOrigin, candidates, snap.lanPin);
            if (pre.winner != null) {
                try {
                    RawResponse res = transport.sendLan(
                            pre.winner, snap.lanPin, "GET", path, snap.token, null,
                            LAN_CONNECT_TIMEOUT_MS, READ_TIMEOUT_MS);
                    onLanSucceeded(started, pre.winner);
                    return res;
                } catch (TransportException lanErr) {
                    onLanFailed(started, snap.lanPin);
                    if (snap.hasTailscale()) {
                        return sendTailscaleOnce(snap, started, "GET", path, null);
                    }
                    throw describeTransportError(lanErr, true, false);
                }
            }
            onLanFailed(started, snap.lanPin);
            if (snap.hasTailscale()) {
                return sendTailscaleOnce(snap, started, "GET", path, null);
            }
            throw lanFailureError(pre.sawPinMismatch, false);
        }

        throw new Refused("Connect this phone to Wi-Fi on the same network as your Mac.");
    }

    private RawResponse dispatchGetLanOnly(
            PairingRecord snap,
            long started,
            String startLanOrigin,
            List<String> candidates,
            String path) throws Refused {
        if (!transport.hasLanNetwork()) {
            throw new Refused("Connect this phone to Wi-Fi on the same network as your Mac.");
        }
        if (startLanOrigin != null) {
            try {
                RawResponse res = transport.sendLan(
                        startLanOrigin, snap.lanPin, "GET", path, snap.token, null,
                        LAN_CONNECT_TIMEOUT_MS, READ_TIMEOUT_MS);
                onLanSucceeded(started, startLanOrigin);
                return res;
            } catch (TransportException firstErr) {
                List<String> others = exclude(candidates, startLanOrigin);
                if (!others.isEmpty() && transport.hasLanNetwork()) {
                    PreflightResult pre = preflightCandidates(others, snap.lanPin);
                    if (pre.winner != null) {
                        try {
                            RawResponse res = transport.sendLan(
                                    pre.winner, snap.lanPin, "GET", path, snap.token, null,
                                    LAN_CONNECT_TIMEOUT_MS, READ_TIMEOUT_MS);
                            onLanSucceeded(started, pre.winner);
                            return res;
                        } catch (TransportException secondErr) {
                            onLanFailed(started, snap.lanPin);
                            throw describeTransportError(secondErr, true, false);
                        }
                    }
                    onLanFailed(started, snap.lanPin);
                    if (pre.sawPinMismatch) throw lanFailureError(true, false);
                } else {
                    onLanFailed(started, snap.lanPin);
                }
                throw describeTransportError(firstErr, true, false);
            }
        }
        PreflightResult pre = preflightCandidates(candidates, snap.lanPin);
        if (pre.winner == null) {
            onLanFailed(started, snap.lanPin);
            throw lanFailureError(pre.sawPinMismatch, false);
        }
        try {
            RawResponse res = transport.sendLan(
                    pre.winner, snap.lanPin, "GET", path, snap.token, null,
                    LAN_CONNECT_TIMEOUT_MS, READ_TIMEOUT_MS);
            onLanSucceeded(started, pre.winner);
            return res;
        } catch (TransportException lanErr) {
            onLanFailed(started, snap.lanPin);
            throw describeTransportError(lanErr, true, false);
        }
    }

    private RawResponse sendTailscaleOnce(
            PairingRecord snap,
            long started,
            String method,
            String path,
            String bodyJson) throws Refused {
        if (!snap.hasTailscale()) {
            throw new Refused("This pairing has no Tailscale address.");
        }
        try {
            RawResponse response = transport.sendTailscale(
                    snap.tailscaleOrigin, method, path, snap.token, bodyJson,
                    TAILSCALE_CONNECT_TIMEOUT_MS, READ_TIMEOUT_MS);
            onTailscaleSucceeded(started);
            return response;
        } catch (TransportException e) {
            throw describeTransportError(e, false, true);
        }
    }

    private record PreflightResult(String winner, boolean sawPinMismatch) {
        static PreflightResult none(boolean pinMismatch) {
            return new PreflightResult(null, pinMismatch);
        }
    }

    private PreflightResult preflightWithPreferred(String preferred, List<String> candidates, String pin) {
        if (preferred != null) {
            boolean sawPinMismatch = false;
            try {
                if (transport.preflightLan(preferred, pin, LAN_PREFLIGHT_TIMEOUT_MS)) {
                    return new PreflightResult(preferred, false);
                }
            } catch (TransportException e) {
                if (e.kind == TransportException.Kind.PIN_MISMATCH) sawPinMismatch = true;
            }
            List<String> others = exclude(candidates, preferred);
            if (others.isEmpty()) return PreflightResult.none(sawPinMismatch);
            PreflightResult rest = preflightCandidates(others, pin);
            return new PreflightResult(rest.winner, sawPinMismatch || rest.sawPinMismatch);
        }
        return preflightCandidates(candidates, pin);
    }

    private PreflightResult preflightCandidates(List<String> candidates, String pin) {
        if (candidates == null || candidates.isEmpty() || pin == null) {
            return PreflightResult.none(false);
        }
        if (candidates.size() == 1 || probeExecutor == null) {
            boolean sawPinMismatch = false;
            for (String origin : candidates) {
                try {
                    if (transport.preflightLan(origin, pin, LAN_PREFLIGHT_TIMEOUT_MS)) {
                        return new PreflightResult(origin, false);
                    }
                } catch (TransportException e) {
                    if (e.kind == TransportException.Kind.PIN_MISMATCH) sawPinMismatch = true;
                }
            }
            return PreflightResult.none(sawPinMismatch);
        }

        boolean sawPinMismatch = false;
        for (int start = 0; start < candidates.size(); start += PARALLEL_PREFLIGHT_BATCH) {
            int end = Math.min(candidates.size(), start + PARALLEL_PREFLIGHT_BATCH);
            List<String> batch = candidates.subList(start, end);
            PreflightResult res = preflightBatchParallel(batch, pin);
            if (res.winner != null) return res;
            if (res.sawPinMismatch) sawPinMismatch = true;
        }
        return PreflightResult.none(sawPinMismatch);
    }

    private PreflightResult preflightBatchParallel(List<String> batch, String pin) {
        AtomicReference<String> winner = new AtomicReference<>();
        AtomicBoolean pinMismatch = new AtomicBoolean();
        CountDownLatch finished = new CountDownLatch(batch.size());
        CountDownLatch decided = new CountDownLatch(1);
        List<Future<?>> futures = new ArrayList<>(batch.size());

        for (String origin : batch) {
            futures.add(probeExecutor.submit(() -> {
                try {
                    if (winner.get() != null) return;
                    if (transport.preflightLan(origin, pin, LAN_PREFLIGHT_TIMEOUT_MS)) {
                        if (winner.compareAndSet(null, origin)) {
                            decided.countDown();
                        }
                    }
                } catch (TransportException e) {
                    if (e.kind == TransportException.Kind.PIN_MISMATCH) pinMismatch.set(true);
                } catch (RuntimeException ignored) {
                    // Treat unexpected probe error as unreachable.
                } finally {
                    finished.countDown();
                    if (finished.getCount() == 0) decided.countDown();
                }
            }));
        }

        try {
            decided.await();
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        } finally {
            for (Future<?> f : futures) {
                f.cancel(true);
            }
        }
        return new PreflightResult(winner.get(), pinMismatch.get());
    }

    private void scheduleBackgroundLanProbe() {
        if (!backgroundProbesEnabled || probeExecutor == null) return;
        if (!backgroundProbeInFlight.compareAndSet(false, true)) return;
        try {
            probeExecutor.execute(() -> {
                try {
                    PairingRecord snap;
                    long started;
                    List<String> candidates;
                    synchronized (ConnectionRouter.this) {
                        snap = current();
                        if (snap == null || !snap.hasLan() || Rules.MODE_TAILSCALE.equals(snap.mode) || !foreground) {
                            return;
                        }
                        started = generation;
                        candidates = candidateLanOriginsLocked(snap);
                    }
                    if (!transport.hasLanNetwork() || candidates.isEmpty()) return;
                    PreflightResult pre = preflightCandidates(candidates, snap.lanPin);
                    if (pre.winner != null) {
                        onLanSucceeded(started, pre.winner);
                    }
                } finally {
                    backgroundProbeInFlight.set(false);
                }
            });
        } catch (RuntimeException e) {
            backgroundProbeInFlight.set(false);
        }
    }

    private boolean shouldBackgroundProbeLocked() {
        return backgroundProbesEnabled
                && foreground
                && pairing != null
                && pairing.hasLan()
                && !Rules.MODE_TAILSCALE.equals(pairing.mode)
                && activeRoute != Route.LAN
                && transport.hasLanNetwork();
    }

    private void onLanSucceeded(long expectedGen, String origin) {
        PairingRecord toPersist = null;
        synchronized (this) {
            if (generation != expectedGen || pairing == null || Rules.MODE_TAILSCALE.equals(pairing.mode)) return;
            lanFailureStreak = 0;
            lanCooldownUntilMs = 0L;
            activeRoute = Route.LAN;
            activeLanOrigin = origin;
            if (pairing.hasLan()) {
                PairingRecord promoted = pairing.withPreferredLanOrigin(origin);
                if (promoted != pairing) {
                    toPersist = promoted;
                }
            }
        }
        if (toPersist != null) {
            synchronized (this) {
                if (generation != expectedGen || pairing == null) return;
                PairingRecord latest = pairing.withPreferredLanOrigin(origin);
                if (latest != pairing) {
                    try {
                        store.save(latest);
                        pairing = latest;
                    } catch (Exception ignored) {
                        // In-memory route promotion still works even if disk persistence hiccups.
                    }
                }
            }
        }
    }

    private void onLanFailed(long expectedGen, String pin) {
        boolean shouldSearch = false;
        synchronized (this) {
            if (generation != expectedGen) return;
            int idx = Math.min(lanFailureStreak, LAN_COOLDOWNS_MS.length - 1);
            lanCooldownUntilMs = clock.elapsedRealtimeMs() + LAN_COOLDOWNS_MS[idx];
            lanFailureStreak = Math.min(lanFailureStreak + 1, LAN_COOLDOWNS_MS.length);
            activeLanOrigin = null;
            if (activeRoute == Route.LAN) activeRoute = null;
            shouldSearch = foreground && pin != null && pairing != null
                    && !Rules.MODE_TAILSCALE.equals(pairing.mode) && transport.hasLanNetwork();
        }
        if (shouldSearch) {
            discovery.triggerSearch(pin);
        }
    }

    private void onTailscaleSucceeded(long expectedGen) {
        synchronized (this) {
            if (generation != expectedGen || pairing == null || Rules.MODE_LAN.equals(pairing.mode)) return;
            // An older poll can return after Wi-Fi has reconnected.
            if (activeRoute == Route.LAN && Rules.MODE_AUTO.equals(pairing.mode) && transport.hasLanNetwork()) return;
            activeRoute = Route.TAILSCALE;
        }
    }

    private boolean inLanCooldownLocked() {
        return lanCooldownUntilMs > 0L && clock.elapsedRealtimeMs() < lanCooldownUntilMs;
    }

    private List<String> candidateLanOriginsLocked(PairingRecord snap) {
        if (!snap.hasLan()) return Collections.emptyList();
        Set<String> ordered = new LinkedHashSet<>();
        if (activeLanOrigin != null) ordered.add(activeLanOrigin);
        ordered.addAll(discoveredLanOrigins);
        ordered.addAll(snap.lanOrigins);
        return new ArrayList<>(ordered);
    }

    private static List<String> exclude(List<String> list, String value) {
        List<String> out = new ArrayList<>(list.size());
        for (String item : list) {
            if (!item.equals(value)) out.add(item);
        }
        return out;
    }

    private PairingRecord current() {
        if (!loaded) {
            pairing = store.load();
            loaded = true;
            syncDiscoveryLocked();
        }
        return pairing;
    }

    private void dropLocked() {
        store.clear();
        pairing = null;
        loaded = true;
        generation++;
        activeRoute = null;
        activeLanOrigin = null;
        discoveredLanOrigins.clear();
        lanFailureStreak = 0;
        lanCooldownUntilMs = 0L;
        discovery.sync(null, false);
    }

    private void syncDiscoveryLocked() {
        boolean active = foreground
                && pairing != null
                && pairing.hasLan()
                && !Rules.MODE_TAILSCALE.equals(pairing.mode)
                && transport.hasLanNetwork();
        discovery.sync(active ? pairing.lanPin : null, active);
    }

    private static Refused lanFailureError(boolean sawPinMismatch, boolean pairingFlow) {
        if (sawPinMismatch) {
            return new Refused("The device on your local network didn't match your Mac's security certificate.");
        }
        return new Refused(pairingFlow
                ? "Couldn't reach your Mac on the local network. Check that both devices are on the same Wi-Fi and Grimoire is open on your Mac."
                : "Couldn't reach your Mac on the local network. Check that both devices are on the same Wi-Fi and Grimoire is open.");
    }

    private static Refused describeTransportError(TransportException e, boolean wasLan, boolean hasTailscale) {
        if (e.kind == TransportException.Kind.PIN_MISMATCH) {
            return new Refused("The device on your local network didn't match your Mac's security certificate.");
        }
        if (e.kind == TransportException.Kind.NO_VPN) {
            return new Refused("Connect this phone to Tailscale before contacting your Mac.");
        }
        if (e.kind == TransportException.Kind.NO_LAN_NETWORK) {
            return new Refused("Connect this phone to Wi-Fi on the same network as your Mac.");
        }
        if (e.kind == TransportException.Kind.PROTOCOL && e.getMessage() != null) {
            return new Refused(e.getMessage());
        }
        if (wasLan) {
            return new Refused(hasTailscale
                    ? "Lost connection to your Mac on the local network. Try again."
                    : "Couldn't reach your Mac on the local network. Check that both devices are on the same Wi-Fi and Grimoire is open.");
        }
        return new Refused("Couldn't reach your Mac. Check that Tailscale is on and Grimoire is open on the Mac.");
    }
}
