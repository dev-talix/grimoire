package dev.talix.grimoire.mobile;

import android.net.ConnectivityManager;
import android.net.LinkProperties;
import android.net.Network;
import android.net.NetworkCapabilities;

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

/**
 * Talks to the paired Mac. Only literal Tailscale addresses on the companion port, only /api/
 * paths, no proxy, no redirects, no cookies. The token stays here; the page never sees it.
 * Every method blocks, so call them off the main thread.
 */
final class MacClient {
    /** A failure the page shows as is. */
    static final class Refused extends Exception {
        private static final long serialVersionUID = 1L;

        Refused(String message) {
            super(message);
        }
    }

    private static final int CONNECT_TIMEOUT_MS = 10_000;
    // /api/events holds a request for up to 25 seconds.
    private static final int READ_TIMEOUT_MS = 45_000;
    private static final int BODY_LIMIT = 6 << 20;
    private static final int RESPONSE_LIMIT = 16 << 20;
    private static final String NOT_PAIRED = "This phone isn't paired. Pair it again from Grimoire's settings on your Mac.";

    private final PairingStore store;
    private final ConnectivityManager connectivity;
    private boolean loaded;
    private PairingStore.Pairing pairing;
    // Bumped whenever the pairing changes, so a reply that started under an older one is dropped.
    private long generation;

    MacClient(PairingStore store, ConnectivityManager connectivity) {
        this.connectivity = connectivity;
        this.store = store;
        CookieHandler.setDefault(null);
    }

    synchronized boolean paired() {
        return current() != null;
    }

    synchronized void forget() {
        drop();
    }

    /** Runs a "request" action and returns {status, body} as JSON text. */
    String request(String method, String path, JSONObject body, String origin) throws Refused {
        if (!"GET".equals(method) && !"POST".equals(method)) throw new Refused("Only GET and POST are allowed.");
        if (!Rules.apiPath(path)) throw new Refused("That path isn't part of Grimoire's API.");
        if ("GET".equals(method) && body != null) throw new Refused("A GET request can't have a body.");
        String route = Rules.route(path);
        boolean pair = "/api/pair".equals(route);
        if (pair && (!"POST".equals(method) || !"/api/pair".equals(path))) throw new Refused("Pairing is POST /api/pair.");
        if (pair && body == null) throw new Refused("Pairing needs a code.");

        String target;
        String token;
        long started;
        synchronized (this) {
            started = generation;
            if (pair) {
                target = Rules.macOrigin(origin);
                if (target == null) {
                    throw new Refused("Pair with your Mac's Tailscale address, like http://100.101.102.103:" + Rules.PORT + ".");
                }
                token = null;
            } else {
                if (origin != null) throw new Refused("Only pairing takes an origin.");
                PairingStore.Pairing now = current();
                if (now == null) throw new Refused(NOT_PAIRED);
                target = now.origin;
                token = now.token;
            }
        }

        Response result = exchange(target + path, method, token, body);
        int status = result.status();
        Object parsed = result.body();
        if (pair && status == 200) {
            String newToken = parsed instanceof JSONObject ? ((JSONObject) parsed).optString("token", null) : null;
            if (!Rules.token(newToken)) throw new Refused("The Mac's pairing answer had no usable token.");
            boolean saved = false;
            try {
                synchronized (this) {
                    if (generation != started) throw new Refused("This phone's pairing changed while pairing.");
                    try {
                        PairingStore.Pairing next = new PairingStore.Pairing(target, newToken);
                        store.save(next);
                        pairing = next;
                        loaded = true;
                        generation++;
                        saved = true;
                    } catch (GeneralSecurityException | RuntimeException e) {
                        drop();
                        throw new Refused("Couldn't store the pairing securely on this phone.");
                    }
                }
            } finally {
                if (!saved) {
                    try {
                        exchange(target + "/api/unpair", "POST", newToken, null);
                    } catch (Refused | RuntimeException ignored) {
                        // A phone that lost its connection can still be removed on the Mac.
                    }
                }
            }
        } else synchronized (this) {
            if (generation != started) throw new Refused("This phone was paired again or forgotten while that request ran.");
            if ((!pair && status == 401) || ("/api/unpair".equals(route) && "POST".equals(method) && status >= 200 && status < 300)) drop();
        }
        if (parsed instanceof JSONObject) ((JSONObject) parsed).remove("token");
        try {
            return new JSONObject().put("status", status).put("body", parsed).toString();
        } catch (JSONException e) {
            throw new Refused("The Mac sent an answer this app can't read.");
        }
    }

    private record Response(int status, Object body) {}

    private Response exchange(String target, String method, String token, JSONObject body) throws Refused {
        try {
            HttpURLConnection http = connect(new URL(target));
            try {
                http.setInstanceFollowRedirects(false);
                http.setUseCaches(false);
                http.setConnectTimeout(CONNECT_TIMEOUT_MS);
                http.setReadTimeout(READ_TIMEOUT_MS);
                http.setRequestMethod(method);
                http.setRequestProperty("Accept", "application/json");
                if (token != null) http.setRequestProperty("Authorization", "Bearer " + token);
                if (body != null) {
                    byte[] bytes = body.toString().replace("\\/", "/").getBytes(StandardCharsets.UTF_8);
                    if (bytes.length > BODY_LIMIT) throw new Refused("That request is too large.");
                    http.setRequestProperty("Content-Type", "application/json");
                    http.setDoOutput(true);
                    http.setFixedLengthStreamingMode(bytes.length);
                    try (OutputStream out = http.getOutputStream()) {
                        out.write(bytes);
                    }
                } else if ("POST".equals(method)) {
                    http.setDoOutput(true);
                    http.setFixedLengthStreamingMode(0);
                    http.getOutputStream().close();
                }
                int status = http.getResponseCode();
                InputStream in = status >= 400 ? http.getErrorStream() : http.getInputStream();
                return new Response(status, parse(in));
            } finally {
                http.disconnect();
            }
        } catch (IOException e) {
            throw new Refused("Couldn't reach your Mac. Check that Tailscale is on and Grimoire is open on the Mac.");
        }
    }

    // A carrier may use the same address range. Bind the request to the VPN, even if it drops.
    private HttpURLConnection connect(URL url) throws IOException, Refused {
        Network network = connectivity.getActiveNetwork();
        NetworkCapabilities caps = network == null ? null : connectivity.getNetworkCapabilities(network);
        LinkProperties links = network == null ? null : connectivity.getLinkProperties(network);
        InetAddress mac = InetAddress.getByName(url.getHost());
        if (caps == null || !caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN) || links == null
                || links.getRoutes().stream().noneMatch(route -> route.matches(mac))
                || links.getLinkAddresses().stream().noneMatch(link -> Rules.tailnet(link.getAddress().getHostAddress()))) {
            throw new Refused("Connect this phone to Tailscale before contacting your Mac.");
        }
        return (HttpURLConnection) network.openConnection(url, Proxy.NO_PROXY);
    }

    private PairingStore.Pairing current() {
        if (!loaded) {
            pairing = store.load();
            loaded = true;
        }
        return pairing;
    }

    private void drop() {
        store.clear();
        pairing = null;
        loaded = true;
        generation++;
    }

    /** The response as JSON, or JSONObject.NULL when it is empty or not JSON. */
    private static Object parse(InputStream in) throws IOException, Refused {
        if (in == null) return JSONObject.NULL;
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        try (InputStream stream = in) {
            byte[] buffer = new byte[16 * 1024];
            for (int n; (n = stream.read(buffer)) != -1; ) {
                bytes.write(buffer, 0, n);
                if (bytes.size() > RESPONSE_LIMIT) throw new Refused("The Mac's answer was too large.");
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
