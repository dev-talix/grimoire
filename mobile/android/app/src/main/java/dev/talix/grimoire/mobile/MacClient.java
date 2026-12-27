package dev.talix.grimoire.mobile;

import android.content.Context;
import android.net.ConnectivityManager;
import android.net.LinkProperties;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.net.NetworkRequest;
import android.net.nsd.NsdManager;
import android.os.SystemClock;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;
import org.json.JSONTokener;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.CookieHandler;
import java.net.HttpURLConnection;
import java.net.InetAddress;
import java.net.Proxy;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.util.ArrayList;
import java.util.List;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

import javax.net.ssl.HttpsURLConnection;
import javax.net.ssl.SSLSocketFactory;

/**
 * Android transport adapter for talking to the paired Macs over pinned LAN HTTPS and/or Tailscale
 * HTTP. No proxies, no redirects, no cookies, no system CA fallback on LAN. Tokens stay here; the
 * page never sees them. Every request method blocks, so call off the main thread.
 */
final class MacClient {
    /** A failure the page shows as is. */
    static final class Refused extends Exception {
        private static final long serialVersionUID = 1L;

        Refused(String message) {
            super(message);
        }
    }

    private static final int BODY_LIMIT = 6 << 20;
    private static final int RESPONSE_LIMIT = 16 << 20;
    private static final int PREFLIGHT_DRAIN_LIMIT = 4096;

    private final ConnectivityManager connectivity;
    private final ExecutorService probeExecutor;
    private final PairedMacs macs;
    private final Set<Network> lanNetworks = ConcurrentHashMap.newKeySet();
    private final List<ConnectivityManager.NetworkCallback> networkCallbacks = new ArrayList<>();

    private final ConcurrentHashMap<String, CertPinning.PinnedTls> tlsByPin = new ConcurrentHashMap<>();
    private final ConcurrentHashMap<BoundKey, SSLSocketFactory> boundFactories = new ConcurrentHashMap<>();

    private record BoundKey(Network network, String pin) {}

    MacClient(Context appContext, PairingStore store, ConnectivityManager connectivity) {
        this.connectivity = connectivity;
        CookieHandler.setDefault(null);
        // Unbounded: a background probe waits on parallel preflights, and several Macs can probe at once.
        this.probeExecutor = Executors.newCachedThreadPool(runnable -> {
            Thread t = new Thread(runnable, "grimoire-probe");
            t.setDaemon(true);
            return t;
        });
        NsdManager nsd = appContext == null ? null : appContext.getSystemService(NsdManager.class);
        this.macs = new PairedMacs(
                store,
                new AndroidTransport(),
                SystemClock::elapsedRealtime,
                () -> new LanDiscovery(nsd, probeExecutor, this::onLanOriginDiscovered),
                probeExecutor,
                true);
        registerLanNetworkCallbacks();
    }

    private void onLanOriginDiscovered(String pin, String origin) {
        macs.onLanOriginDiscovered(pin, origin);
    }

    /** Runs the "state" bridge action: {paired, platform, profiles: [{id, name}]}, without secrets. */
    String state() {
        JSONArray profiles = new JSONArray();
        try {
            for (PairedMacs.Profile profile : macs.profiles()) {
                profiles.put(new JSONObject().put("id", profile.id()).put("name", profile.name()));
            }
            return new JSONObject()
                    .put("paired", profiles.length() > 0)
                    .put("platform", "android")
                    .put("profiles", profiles)
                    .toString();
        } catch (JSONException e) {
            throw new IllegalStateException(e);
        }
    }

    void forget(String profileId) throws Refused {
        try {
            macs.forget(profileId);
        } catch (ConnectionRouter.Refused e) {
            throw new Refused(e.getMessage());
        }
    }

    void onForeground() {
        probeExecutor.execute(macs::onForeground);
    }

    void onBackground() {
        macs.onBackground();
    }

    void close() {
        // Stops every saved Mac's discovery.
        macs.onBackground();
        if (connectivity != null) {
            for (ConnectivityManager.NetworkCallback cb : networkCallbacks) {
                try {
                    connectivity.unregisterNetworkCallback(cb);
                } catch (RuntimeException ignored) {}
            }
        }
        networkCallbacks.clear();
        lanNetworks.clear();
        boundFactories.clear();
        tlsByPin.clear();
        probeExecutor.shutdownNow();
    }

    /** Runs the "connection" bridge action and returns {mode, route, hasLan, hasTailscale} JSON. */
    String connection(String profileId, String requestedMode) throws Refused {
        try {
            return macs.connection(profileId, requestedMode).toJson();
        } catch (ConnectionRouter.Refused e) {
            throw new Refused(e.getMessage());
        }
    }

    /**
     * Runs a "request" bridge action and returns {status, body} as JSON text. A successful pairing's
     * body carries the new Mac's profileId.
     */
    String request(
            String profileId,
            String method,
            String path,
            JSONObject body,
            String origin,
            JSONObject lan,
            String mode) throws Refused {
        String bodyJson = null;
        if (body != null) {
            bodyJson = body.toString().replace("\\/", "/");
            if (bodyJson.getBytes(StandardCharsets.UTF_8).length > BODY_LIMIT) {
                throw new Refused("That request is too large.");
            }
        }
        ConnectionRouter.PairLanInput pairLan = null;
        if (lan != null) {
            Object rawPin = lan.opt("pin");
            if (!(rawPin instanceof String)) {
                throw new Refused("lan.pin must be a string.");
            }
            Object rawOrigins = lan.opt("origins");
            if (!(rawOrigins instanceof JSONArray)) {
                throw new Refused("lan.origins must be an array.");
            }
            JSONArray array = (JSONArray) rawOrigins;
            List<String> origins = new ArrayList<>(array.length());
            for (int i = 0; i < array.length(); i++) {
                Object entry = array.opt(i);
                if (!(entry instanceof String)) {
                    throw new Refused("lan.origins entries must be strings.");
                }
                origins.add((String) entry);
            }
            pairLan = new ConnectionRouter.PairLanInput(origins, (String) rawPin);
        }

        PairedMacs.Answer answer;
        try {
            answer = macs.request(profileId, method, path, bodyJson, origin, pairLan, mode);
        } catch (ConnectionRouter.Refused e) {
            throw new Refused(e.getMessage());
        }
        ConnectionRouter.RawResponse result = answer.response();
        Object parsed = result.body();
        try {
            if (parsed instanceof JSONObject) {
                ((JSONObject) parsed).remove("token");
                if (answer.pairedId() != null) ((JSONObject) parsed).put("profileId", answer.pairedId());
            }
            return new JSONObject().put("status", result.status()).put("body", parsed).toString();
        } catch (JSONException e) {
            throw new Refused("The Mac sent an answer this app can't read.");
        }
    }

    private void registerLanNetworkCallbacks() {
        if (connectivity == null) return;
        registerLanTransportCallback(NetworkCapabilities.TRANSPORT_WIFI);
        registerLanTransportCallback(NetworkCapabilities.TRANSPORT_ETHERNET);
    }

    private void registerLanTransportCallback(int transportType) {
        NetworkRequest request = new NetworkRequest.Builder()
                .addTransportType(transportType)
                .addCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)
                .build();
        ConnectivityManager.NetworkCallback cb = new ConnectivityManager.NetworkCallback() {
            @Override
            public void onAvailable(Network network) {
                lanNetworks.add(network);
                probeExecutor.execute(macs::onLanNetworkChanged);
            }

            @Override
            public void onLinkPropertiesChanged(Network network, LinkProperties linkProperties) {
                lanNetworks.add(network);
                probeExecutor.execute(macs::onLanNetworkChanged);
            }

            @Override
            public void onLost(Network network) {
                lanNetworks.remove(network);
                boundFactories.keySet().removeIf(key -> key.network().equals(network));
                if (lanNetworks.isEmpty()) {
                    probeExecutor.execute(macs::onLanNetworkLost);
                }
            }
        };
        try {
            connectivity.registerNetworkCallback(request, cb);
            networkCallbacks.add(cb);
        } catch (RuntimeException ignored) {
            // Fall back to direct ConnectivityManager queries if callback registration fails.
        }
    }

    private CertPinning.PinnedTls tlsForPin(String pin) throws ConnectionRouter.TransportException {
        CertPinning.PinnedTls current = tlsByPin.get(pin);
        if (current != null) return current;
        try {
            CertPinning.PinnedTls created = CertPinning.forPin(pin);
            tlsByPin.put(pin, created);
            return created;
        } catch (GeneralSecurityException e) {
            throw new ConnectionRouter.TransportException(
                    ConnectionRouter.TransportException.Kind.PROTOCOL, false, "Invalid LAN certificate pin.");
        }
    }

    private SSLSocketFactory boundSocketFactory(Network network, CertPinning.PinnedTls tls) {
        return boundFactories.computeIfAbsent(
                new BoundKey(network, tls.pin), key -> tls.socketFactoryFor(network.getSocketFactory()));
    }

    private final class AndroidTransport implements ConnectionRouter.Transport {
        @Override
        public boolean hasLanNetwork() {
            return findLanNetwork(null) != null;
        }

        @Override
        public boolean preflightLan(String lanOrigin, String lanPin, int timeoutMs)
                throws ConnectionRouter.TransportException {
            InetAddress target = literalAddress(lanOrigin);
            Network network = findLanNetwork(target);
            if (network == null) {
                throw new ConnectionRouter.TransportException(
                        ConnectionRouter.TransportException.Kind.NO_LAN_NETWORK, false, "No Wi-Fi or Ethernet network.");
            }
            CertPinning.PinnedTls tls = tlsForPin(lanPin);
            String host = Rules.hostOfOrigin(lanOrigin);
            HttpURLConnection http = null;
            boolean keepAlive = false;
            try {
                URL url = new URL(lanOrigin + "/api/health");
                HttpURLConnection raw = (HttpURLConnection) network.openConnection(url, Proxy.NO_PROXY);
                if (!(raw instanceof HttpsURLConnection https)) {
                    raw.disconnect();
                    throw new ConnectionRouter.TransportException(
                            ConnectionRouter.TransportException.Kind.PROTOCOL, false, "LAN requires HTTPS.");
                }
                http = https;
                https.setSSLSocketFactory(boundSocketFactory(network, tls));
                https.setHostnameVerifier(tls.hostnameVerifier(host));
                https.setInstanceFollowRedirects(false);
                https.setUseCaches(false);
                https.setConnectTimeout(timeoutMs);
                https.setReadTimeout(timeoutMs);
                https.setRequestMethod("GET");
                https.setRequestProperty("Accept", "application/json");
                https.connect();
                int status = https.getResponseCode();
                InputStream in = status >= 400 ? https.getErrorStream() : https.getInputStream();
                boolean drained = drainUpTo(in, PREFLIGHT_DRAIN_LIMIT);
                if (status == 200 && drained) {
                    keepAlive = true;
                    return true;
                }
                return false;
            } catch (IOException e) {
                if (CertPinning.isPinFailure(e)) {
                    throw new ConnectionRouter.TransportException(
                            ConnectionRouter.TransportException.Kind.PIN_MISMATCH, false, "Certificate pin mismatch.");
                }
                throw new ConnectionRouter.TransportException(
                        ConnectionRouter.TransportException.Kind.UNREACHABLE, false, "LAN health check failed.");
            } finally {
                if (http != null && !keepAlive) {
                    http.disconnect();
                }
            }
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
            InetAddress target = literalAddress(lanOrigin);
            Network network = findLanNetwork(target);
            if (network == null) {
                throw new ConnectionRouter.TransportException(
                        ConnectionRouter.TransportException.Kind.NO_LAN_NETWORK, false, "No Wi-Fi or Ethernet network.");
            }
            CertPinning.PinnedTls tls = tlsForPin(lanPin);
            String host = Rules.hostOfOrigin(lanOrigin);
            HttpURLConnection http = null;
            boolean keepAlive = false;
            boolean dispatched = false;
            try {
                URL url = new URL(lanOrigin + path);
                HttpURLConnection raw = (HttpURLConnection) network.openConnection(url, Proxy.NO_PROXY);
                if (!(raw instanceof HttpsURLConnection https)) {
                    raw.disconnect();
                    throw new ConnectionRouter.TransportException(
                            ConnectionRouter.TransportException.Kind.PROTOCOL, false, "LAN requires HTTPS.");
                }
                http = https;
                https.setSSLSocketFactory(boundSocketFactory(network, tls));
                https.setHostnameVerifier(tls.hostnameVerifier(host));
                configure(https, method, token, bodyJson, connectTimeoutMs, readTimeoutMs);
                // Complete TCP + pinned TLS handshake BEFORE sending codes, tokens, or request body.
                https.connect();
                dispatched = true;
                ConnectionRouter.RawResponse res = finishExchange(https, method, bodyJson);
                keepAlive = true;
                return res;
            } catch (ConnectionRouter.TransportException e) {
                throw e;
            } catch (IOException e) {
                if (CertPinning.isPinFailure(e)) {
                    throw new ConnectionRouter.TransportException(
                            ConnectionRouter.TransportException.Kind.PIN_MISMATCH, false, "Certificate pin mismatch.");
                }
                throw new ConnectionRouter.TransportException(
                        ConnectionRouter.TransportException.Kind.UNREACHABLE, dispatched, "LAN request failed.");
            } finally {
                if (http != null && !keepAlive) {
                    http.disconnect();
                }
            }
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
            InetAddress target = literalAddress(tailscaleOrigin);
            Network vpn = findTailscaleVpn(target);
            if (vpn == null) {
                throw new ConnectionRouter.TransportException(
                        ConnectionRouter.TransportException.Kind.NO_VPN, false,
                        "Connect this phone to Tailscale before contacting your Mac.");
            }
            HttpURLConnection http = null;
            boolean keepAlive = false;
            boolean dispatched = false;
            try {
                URL url = new URL(tailscaleOrigin + path);
                http = (HttpURLConnection) vpn.openConnection(url, Proxy.NO_PROXY);
                configure(http, method, token, bodyJson, connectTimeoutMs, readTimeoutMs);
                http.connect();
                dispatched = true;
                ConnectionRouter.RawResponse res = finishExchange(http, method, bodyJson);
                keepAlive = true;
                return res;
            } catch (ConnectionRouter.TransportException e) {
                throw e;
            } catch (IOException e) {
                throw new ConnectionRouter.TransportException(
                        ConnectionRouter.TransportException.Kind.UNREACHABLE, dispatched, "Tailscale request failed.");
            } finally {
                if (http != null && !keepAlive) {
                    http.disconnect();
                }
            }
        }
    }

    private static void configure(
            HttpURLConnection http,
            String method,
            String token,
            String bodyJson,
            int connectTimeoutMs,
            int readTimeoutMs) throws IOException {
        http.setInstanceFollowRedirects(false);
        http.setUseCaches(false);
        http.setConnectTimeout(connectTimeoutMs);
        http.setReadTimeout(readTimeoutMs);
        http.setRequestMethod(method);
        http.setRequestProperty("Accept", "application/json");
        if (token != null) http.setRequestProperty("Authorization", "Bearer " + token);
        if (bodyJson != null) {
            byte[] bytes = bodyJson.getBytes(StandardCharsets.UTF_8);
            http.setRequestProperty("Content-Type", "application/json");
            http.setDoOutput(true);
            http.setFixedLengthStreamingMode(bytes.length);
        } else if ("POST".equals(method)) {
            http.setDoOutput(true);
            http.setFixedLengthStreamingMode(0);
        }
    }

    private static ConnectionRouter.RawResponse finishExchange(
            HttpURLConnection http, String method, String bodyJson)
            throws IOException, ConnectionRouter.TransportException {
        if (bodyJson != null) {
            byte[] bytes = bodyJson.getBytes(StandardCharsets.UTF_8);
            try (OutputStream out = http.getOutputStream()) {
                out.write(bytes);
            }
        } else if ("POST".equals(method)) {
            http.getOutputStream().close();
        }
        int status = http.getResponseCode();
        InputStream in = status >= 400 ? http.getErrorStream() : http.getInputStream();
        Object parsed = parse(in);
        String extractedToken = null;
        String extractedMac = null;
        boolean removed = false;
        if (parsed instanceof JSONObject obj) {
            Object rawTok = obj.opt("token");
            if (rawTok instanceof String s) extractedToken = s;
            Object rawMac = obj.opt("mac");
            if (rawMac instanceof String s) extractedMac = s;
            removed = Boolean.TRUE.equals(obj.opt("removed"));
        }
        return new ConnectionRouter.RawResponse(status, parsed, extractedToken, extractedMac, removed);
    }

    private Network findLanNetwork(InetAddress target) {
        if (connectivity == null) return null;
        Network fallback = null;
        for (Network net : lanNetworks) {
            if (!isQualifyingLanNetwork(net)) {
                lanNetworks.remove(net);
                continue;
            }
            if (target != null && hasDirectRouteTo(net, target)) return net;
            if (fallback == null) fallback = net;
        }
        if (fallback != null) return fallback;

        // Cold-start fallback before NetworkCallback delivers initial networks.
        Network[] all = allNetworks();
        for (Network net : all) {
            if (!isQualifyingLanNetwork(net)) continue;
            lanNetworks.add(net);
            if (target != null && hasDirectRouteTo(net, target)) return net;
            if (fallback == null) fallback = net;
        }
        return fallback;
    }

    private boolean isQualifyingLanNetwork(Network net) {
        if (net == null || connectivity == null) return false;
        NetworkCapabilities caps = connectivity.getNetworkCapabilities(net);
        if (caps == null || caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN)) return false;
        return caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)
                || caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET);
    }

    private boolean hasDirectRouteTo(Network net, InetAddress target) {
        LinkProperties links = connectivity.getLinkProperties(net);
        return links != null && links.getRoutes().stream().anyMatch(
                route -> route.getDestination().getPrefixLength() > 0 && route.matches(target));
    }

    // A carrier may use the same 100.64.0.0/10 range. Bind Tailscale traffic to the VPN only.
    private Network findTailscaleVpn(InetAddress mac) {
        if (connectivity == null) return null;
        Network active = connectivity.getActiveNetwork();
        if (isQualifyingTailscaleVpn(active, mac)) return active;
        for (Network net : allNetworks()) {
            if (net != null && !net.equals(active) && isQualifyingTailscaleVpn(net, mac)) {
                return net;
            }
        }
        return null;
    }

    private boolean isQualifyingTailscaleVpn(Network network, InetAddress mac) {
        if (network == null || connectivity == null) return false;
        NetworkCapabilities caps = connectivity.getNetworkCapabilities(network);
        LinkProperties links = connectivity.getLinkProperties(network);
        return caps != null
                && caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN)
                && links != null
                && links.getRoutes().stream().anyMatch(route -> route.matches(mac))
                && links.getLinkAddresses().stream()
                        .anyMatch(link -> Rules.tailnet(link.getAddress().getHostAddress()));
    }

    @SuppressWarnings("deprecation")
    private Network[] allNetworks() {
        Network[] nets = connectivity.getAllNetworks();
        return nets == null ? new Network[0] : nets;
    }

    private static InetAddress literalAddress(String origin) throws ConnectionRouter.TransportException {
        byte[] raw = Rules.literalAddressBytes(origin);
        if (raw == null) {
            throw new ConnectionRouter.TransportException(
                    ConnectionRouter.TransportException.Kind.PROTOCOL, false, "Invalid Mac address.");
        }
        try {
            return InetAddress.getByAddress(raw);
        } catch (IOException e) {
            throw new ConnectionRouter.TransportException(
                    ConnectionRouter.TransportException.Kind.PROTOCOL, false, "Invalid Mac address.");
        }
    }

    private static boolean drainUpTo(InputStream in, int maxBytes) throws IOException {
        if (in == null) return true;
        try (InputStream stream = in) {
            byte[] buf = new byte[512];
            int total = 0;
            for (int n; (n = stream.read(buf)) != -1; ) {
                total += n;
                if (total > maxBytes) return false;
            }
            return true;
        }
    }

    /** The response as JSON, or JSONObject.NULL when it is empty or not JSON. */
    private static Object parse(InputStream in) throws IOException, ConnectionRouter.TransportException {
        if (in == null) return JSONObject.NULL;
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        try (InputStream stream = in) {
            byte[] buffer = new byte[16 * 1024];
            for (int n; (n = stream.read(buffer)) != -1; ) {
                bytes.write(buffer, 0, n);
                if (bytes.size() > RESPONSE_LIMIT) {
                    throw new ConnectionRouter.TransportException(
                            ConnectionRouter.TransportException.Kind.PROTOCOL, true,
                            "The Mac's answer was too large.");
                }
            }
        }
        String text = bytes.toString("UTF-8").trim();
        if (text.isEmpty()) return JSONObject.NULL;
        try {
            JSONTokener tokener = new JSONTokener(text);
            Object value = tokener.nextValue();
            if (tokener.more()) return JSONObject.NULL;
            // JSONTokener is lenient; a bare word comes back as a string.
            return value instanceof String && !text.startsWith("\"") ? JSONObject.NULL : value;
        } catch (JSONException e) {
            return JSONObject.NULL;
        }
    }
}
