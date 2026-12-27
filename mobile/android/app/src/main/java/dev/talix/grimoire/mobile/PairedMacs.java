package dev.talix.grimoire.mobile;

import java.security.SecureRandom;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ExecutorService;

/**
 * Every Mac saved on this phone. Each has its own ConnectionRouter, so routes, cooldowns, NSD
 * discovery, and pairing generations stay apart and requests to different Macs run side by side.
 * Pairing always adds a new Mac. A call names its Mac by profile id; with none it goes to the only
 * saved Mac. An id this phone doesn't hold is refused.
 */
final class PairedMacs {
    interface Store {
        /** Saved Mac ids in pairing order. */
        List<String> ids();

        /** The saved pairing, or null. */
        PairingRecord load(String id);

        void save(String id, PairingRecord record) throws Exception;

        void remove(String id);
    }

    interface DiscoveryFactory {
        ConnectionRouter.DiscoveryControl create();
    }

    record Profile(String id, String name) {}

    /** A request's answer, with the new Mac's id when it was a successful pairing. */
    record Answer(ConnectionRouter.RawResponse response, String pairedId) {}

    private record Picked(String id, ConnectionRouter router) {}

    static final String UNKNOWN_MAC =
            "That Mac isn't paired with this phone. Pair it again from Grimoire's settings on your Mac.";
    static final String CHOOSE_MAC = "Choose which Mac to use.";

    private static final SecureRandom RANDOM = new SecureRandom();

    private final Store store;
    private final Object pairingLock = new Object();
    private final ConnectionRouter.Transport transport;
    private final ConnectionRouter.Clock clock;
    private final DiscoveryFactory discoveries;
    private final ExecutorService probeExecutor;
    private final boolean backgroundProbesEnabled;

    private final Map<String, ConnectionRouter> routers = new LinkedHashMap<>();
    private boolean loaded;
    private volatile boolean foreground = true;

    PairedMacs(
            Store store,
            ConnectionRouter.Transport transport,
            ConnectionRouter.Clock clock,
            DiscoveryFactory discoveries,
            ExecutorService probeExecutor,
            boolean backgroundProbesEnabled) {
        this.store = store;
        this.transport = transport;
        this.clock = clock;
        this.discoveries = discoveries == null ? () -> ConnectionRouter.NO_DISCOVERY : discoveries;
        this.probeExecutor = probeExecutor;
        this.backgroundProbesEnabled = backgroundProbesEnabled;
    }

    /** A new opaque id for a saved Mac. */
    static String newProfileId() {
        byte[] bytes = new byte[16];
        RANDOM.nextBytes(bytes);
        return Rules.encodeHex(bytes);
    }

    /** Saved Macs with their display names, in pairing order. Never includes secrets. */
    List<Profile> profiles() {
        List<Profile> out = new ArrayList<>();
        for (Map.Entry<String, ConnectionRouter> entry : snapshot().entrySet()) {
            String name = entry.getValue().macName();
            if (name == null) {
                dropIfUnpaired(entry.getKey(), entry.getValue());
            } else {
                out.add(new Profile(entry.getKey(), name));
            }
        }
        return out;
    }

    /** Implements the "connection" bridge action for the chosen Mac. */
    ConnectionRouter.ConnectionStatus connection(String profileId, String mode) throws ConnectionRouter.Refused {
        Picked picked = pick(profileId);
        if (picked == null) {
            if (mode == null) return new ConnectionRouter.ConnectionStatus(Rules.MODE_AUTO, null, false, false);
            if (Rules.connectionMode(mode) == null) {
                throw new ConnectionRouter.Refused("mode must be auto, lan, or tailscale.");
            }
            throw new ConnectionRouter.Refused(ConnectionRouter.NOT_PAIRED);
        }
        return picked.router().connection(mode);
    }

    /** Implements the "request" bridge action. POST /api/pair saves a new Mac next to the others. */
    Answer request(
            String profileId,
            String method,
            String path,
            String bodyJson,
            String origin,
            ConnectionRouter.PairLanInput lan,
            String mode) throws ConnectionRouter.Refused {
        if (path != null && "/api/pair".equals(Rules.route(path))) {
            if (profileId != null) {
                throw new ConnectionRouter.Refused("Pairing adds a new Mac, so it takes no profileId.");
            }
            synchronized (pairingLock) {
                return pair(method, path, bodyJson, origin, lan, mode);
            }
        }
        Picked picked = pick(profileId);
        if (picked == null) throw new ConnectionRouter.Refused(ConnectionRouter.NOT_PAIRED);
        try {
            return new Answer(picked.router().request(method, path, bodyJson, origin, lan, mode), null);
        } finally {
            // A removal or an unpair forgets only this Mac.
            dropIfUnpaired(picked.id(), picked.router());
        }
    }

    /** Forgets the chosen Mac on this phone only. Does nothing when no Mac is saved and none is named. */
    void forget(String profileId) throws ConnectionRouter.Refused {
        Picked picked = pick(profileId);
        if (picked == null) return;
        picked.router().forget();
        dropIfUnpaired(picked.id(), picked.router());
    }

    void onForeground() {
        foreground = true;
        for (ConnectionRouter router : snapshot().values()) router.onForeground();
    }

    void onBackground() {
        foreground = false;
        for (ConnectionRouter router : snapshot().values()) router.onBackground();
    }

    void onLanNetworkChanged() {
        for (ConnectionRouter router : snapshot().values()) router.onLanNetworkChanged();
    }

    void onLanNetworkLost() {
        for (ConnectionRouter router : snapshot().values()) router.onLanNetworkLost();
    }

    /** Each router ignores a pin that isn't its Mac's. */
    void onLanOriginDiscovered(String pin, String origin) {
        for (ConnectionRouter router : snapshot().values()) router.onLanOriginDiscovered(pin, origin);
    }

    private Answer pair(
            String method,
            String path,
            String bodyJson,
            String origin,
            ConnectionRouter.PairLanInput lan,
            String mode) throws ConnectionRouter.Refused {
        String host = Rules.macOrigin(origin);
        for (ConnectionRouter saved : snapshot().values()) {
            if (saved.matches(host, lan == null ? null : lan.pin())) {
                throw new ConnectionRouter.Refused("This Mac is already paired. Forget or unpair it in Settings, then pair again.");
            }
        }
        String id = newProfileId();
        ConnectionRouter router = newRouter(id);
        ConnectionRouter.RawResponse response = router.request(method, path, bodyJson, origin, lan, mode);
        if (!router.paired()) return new Answer(response, null);
        synchronized (this) {
            routers.put(id, router);
        }
        return new Answer(response, id);
    }

    /** The named Mac, the only Mac when none is named, or null when none is saved and none named. */
    private Picked pick(String profileId) throws ConnectionRouter.Refused {
        if (profileId != null) {
            ConnectionRouter router;
            synchronized (this) {
                loadLocked();
                router = routers.get(profileId);
            }
            if (router == null || !router.paired()) {
                if (router != null) dropIfUnpaired(profileId, router);
                throw new ConnectionRouter.Refused(UNKNOWN_MAC);
            }
            return new Picked(profileId, router);
        }
        Picked only = null;
        for (Map.Entry<String, ConnectionRouter> entry : snapshot().entrySet()) {
            if (!entry.getValue().paired()) {
                dropIfUnpaired(entry.getKey(), entry.getValue());
                continue;
            }
            if (only != null) throw new ConnectionRouter.Refused(CHOOSE_MAC);
            only = new Picked(entry.getKey(), entry.getValue());
        }
        return only;
    }

    private synchronized Map<String, ConnectionRouter> snapshot() {
        loadLocked();
        return new LinkedHashMap<>(routers);
    }

    private void loadLocked() {
        if (loaded) return;
        loaded = true;
        for (String id : store.ids()) routers.put(id, newRouter(id));
    }

    private void dropIfUnpaired(String id, ConnectionRouter router) {
        if (router.paired()) return;
        synchronized (this) {
            routers.remove(id, router);
        }
    }

    private ConnectionRouter newRouter(String id) {
        ConnectionRouter router = new ConnectionRouter(
                new ConnectionRouter.Store() {
                    @Override
                    public PairingRecord load() {
                        return store.load(id);
                    }

                    @Override
                    public void save(PairingRecord record) throws Exception {
                        store.save(id, record);
                    }

                    @Override
                    public void clear() {
                        store.remove(id);
                    }
                },
                transport,
                clock,
                discoveries.create(),
                probeExecutor,
                backgroundProbesEnabled);
        if (!foreground) router.onBackground();
        return router;
    }
}
