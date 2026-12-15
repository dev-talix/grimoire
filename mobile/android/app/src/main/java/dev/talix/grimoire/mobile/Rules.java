package dev.talix.grimoire.mobile;

import java.util.Locale;

/** Checks for what the page asks of the app. Plain Java, so unit tests run without Android. */
final class Rules {
    static final int PORT = 47621;
    static final int MAX_LAN_ORIGINS = 16;
    static final String NSD_SERVICE_TYPE = "_grimoire._tcp.";
    static final String MODE_AUTO = "auto";
    static final String MODE_LAN = "lan";
    static final String MODE_TAILSCALE = "tailscale";
    private static final char[] HEX = "0123456789abcdef".toCharArray();

    private Rules() {}

    /**
     * The canonical origin for a literal Tailscale address on the companion port, or null. Takes
     * "http://100.101.102.103:47621" or "http://[fd7a:115c:a1e0::1]:47621", with one optional
     * trailing slash. Names are refused, so nothing is looked up in DNS.
     */
    static String macOrigin(String value) {
        if (value == null || !value.startsWith("http://")) return null;
        String rest = value.substring("http://".length());
        if (rest.endsWith("/")) rest = rest.substring(0, rest.length() - 1);
        String host;
        String port;
        if (rest.startsWith("[")) {
            int close = rest.indexOf(']');
            if (close < 0 || close + 1 >= rest.length() || rest.charAt(close + 1) != ':') return null;
            int[] groups = ipv6(rest.substring(1, close));
            if (groups == null || groups[0] != 0xfd7a || groups[1] != 0x115c || groups[2] != 0xa1e0) return null;
            StringBuilder b = new StringBuilder("[");
            for (int i = 0; i < 8; i++) b.append(i == 0 ? "" : ":").append(Integer.toHexString(groups[i]));
            host = b.append(']').toString();
            port = rest.substring(close + 2);
        } else {
            int colon = rest.indexOf(':');
            if (colon < 0) return null;
            int[] octets = ipv4(rest.substring(0, colon));
            // 100.64.0.0/10 is Tailscale's CGNAT range.
            if (octets == null || octets[0] != 100 || (octets[1] & 0xc0) != 64) return null;
            host = octets[0] + "." + octets[1] + "." + octets[2] + "." + octets[3];
            port = rest.substring(colon + 1);
        }
        if (!port.equals(String.valueOf(PORT))) return null;
        return "http://" + host + ":" + PORT;
    }

    static boolean tailnet(String host) {
        if (host == null) return false;
        String literal = host.contains(":") ? "[" + host + "]" : host;
        return macOrigin("http://" + literal + ":" + PORT) != null;
    }

    /** True for RFC1918 private IPv4 octets: 10/8, 172.16/12, or 192.168/16. */
    static boolean isPrivateIpv4(int[] octets) {
        if (octets == null || octets.length != 4) return false;
        if (octets[0] == 10) return true;
        if (octets[0] == 172 && octets[1] >= 16 && octets[1] <= 31) return true;
        return octets[0] == 192 && octets[1] == 168;
    }

    /**
     * Strict canonical LAN origin: https://<RFC1918_IPv4>:47621 only. No trailing slash, path,
     * hostnames, IPv6, public IPs, or other ports.
     */
    static String lanOrigin(String value) {
        if (value == null || !value.startsWith("https://")) return null;
        String rest = value.substring("https://".length());
        int colon = rest.indexOf(':');
        if (colon < 0) return null;
        String port = rest.substring(colon + 1);
        if (!port.equals(String.valueOf(PORT))) return null;
        int[] octets = ipv4(rest.substring(0, colon));
        if (!isPrivateIpv4(octets)) return null;
        return "https://" + octets[0] + "." + octets[1] + "." + octets[2] + "." + octets[3] + ":" + PORT;
    }

    /** Canonical LAN origin from a resolved host string and port, restricted to private IPv4. */
    static String lanOriginFromHostPort(String host, int port) {
        if (host == null || port != PORT) return null;
        int[] octets = ipv4(host);
        if (!isPrivateIpv4(octets)) return null;
        return "https://" + octets[0] + "." + octets[1] + "." + octets[2] + "." + octets[3] + ":" + PORT;
    }

    /** Lowercase 64-hex SHA-256 of the Mac's DER leaf certificate. */
    static boolean certPin(String value) {
        if (value == null || value.length() != 64) return false;
        for (int i = 0; i < 64; i++) {
            char c = value.charAt(i);
            boolean hex = (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f');
            if (!hex) return false;
        }
        return true;
    }

    static byte[] decodeHex32(String hex64) {
        if (!certPin(hex64)) return null;
        byte[] out = new byte[32];
        for (int i = 0; i < 32; i++) {
            int hi = Character.digit(hex64.charAt(i * 2), 16);
            int lo = Character.digit(hex64.charAt(i * 2 + 1), 16);
            out[i] = (byte) ((hi << 4) | lo);
        }
        return out;
    }

    static String encodeHex(byte[] bytes) {
        if (bytes == null) return null;
        char[] out = new char[bytes.length * 2];
        for (int i = 0; i < bytes.length; i++) {
            int v = bytes[i] & 0xff;
            out[i * 2] = HEX[v >>> 4];
            out[i * 2 + 1] = HEX[v & 0x0f];
        }
        return new String(out);
    }

    /** Expected Bonjour instance name for a paired Mac: Grimoire-<first 16 hex of pin>. */
    static String nsdInstanceName(String pin) {
        return certPin(pin) ? "Grimoire-" + pin.substring(0, 16) : null;
    }

    static boolean matchesNsdInstance(String serviceName, String pin) {
        String expected = nsdInstanceName(pin);
        return expected != null && expected.equals(serviceName);
    }

    /** Android NsdManager varies leading/trailing dots on reported service types across OS versions. */
    static boolean isGrimoireServiceType(String serviceType) {
        if (serviceType == null) return false;
        String s = serviceType.toLowerCase(Locale.ROOT);
        while (s.startsWith(".")) s = s.substring(1);
        while (s.endsWith(".")) s = s.substring(0, s.length() - 1);
        return "_grimoire._tcp".equals(s);
    }

    /** Canonical connection mode ("auto", "lan", or "tailscale"), or null. */
    static String connectionMode(String value) {
        if (MODE_AUTO.equals(value) || MODE_LAN.equals(value) || MODE_TAILSCALE.equals(value)) return value;
        return null;
    }

    /** Literal host string extracted from a canonical Tailscale or LAN origin, without brackets. */
    static String hostOfOrigin(String origin) {
        if (origin == null) return null;
        String rest;
        if (origin.startsWith("http://")) rest = origin.substring("http://".length());
        else if (origin.startsWith("https://")) rest = origin.substring("https://".length());
        else return null;
        String suffix = ":" + PORT;
        if (!rest.endsWith(suffix)) return null;
        String host = rest.substring(0, rest.length() - suffix.length());
        if (host.startsWith("[") && host.endsWith("]")) host = host.substring(1, host.length() - 1);
        return host.isEmpty() ? null : host;
    }

    /** Raw IPv4 (4 bytes) or IPv6 (16 bytes) for a canonical origin, avoiding any DNS lookup. */
    static byte[] literalAddressBytes(String origin) {
        String host = hostOfOrigin(origin);
        if (host == null) return null;
        int[] v4 = ipv4(host);
        if (v4 != null) {
            return new byte[] {(byte) v4[0], (byte) v4[1], (byte) v4[2], (byte) v4[3]};
        }
        int[] v6 = ipv6(host);
        if (v6 != null) {
            byte[] out = new byte[16];
            for (int i = 0; i < 8; i++) {
                out[i * 2] = (byte) ((v6[i] >>> 8) & 0xff);
                out[i * 2 + 1] = (byte) (v6[i] & 0xff);
            }
            return out;
        }
        return null;
    }

    static int[] ipv4(String s) {
        String[] parts = s.split("\\.", -1);
        if (parts.length != 4) return null;
        int[] out = new int[4];
        for (int i = 0; i < 4; i++) {
            String p = parts[i];
            if (p.isEmpty() || p.length() > 3 || (p.length() > 1 && p.charAt(0) == '0')) return null;
            for (int j = 0; j < p.length(); j++) if (p.charAt(j) < '0' || p.charAt(j) > '9') return null;
            out[i] = Integer.parseInt(p);
            if (out[i] > 255) return null;
        }
        return out;
    }

    /** Eight 16-bit groups, or null. No zone ids and no embedded IPv4. */
    static int[] ipv6(String s) {
        if (s.isEmpty() || s.length() > 39) return null;
        int gap = s.indexOf("::");
        if (gap >= 0 && s.indexOf("::", gap + 1) >= 0) return null;
        String head = gap >= 0 ? s.substring(0, gap) : s;
        String tail = gap >= 0 ? s.substring(gap + 2) : "";
        int[] a = groups(head);
        int[] b = groups(tail);
        if (a == null || b == null) return null;
        if (gap < 0 ? a.length != 8 : a.length + b.length > 7) return null;
        int[] out = new int[8];
        System.arraycopy(a, 0, out, 0, a.length);
        System.arraycopy(b, 0, out, 8 - b.length, b.length);
        return out;
    }

    private static int[] groups(String s) {
        if (s.isEmpty()) return new int[0];
        String[] parts = s.split(":", -1);
        int[] out = new int[parts.length];
        for (int i = 0; i < parts.length; i++) {
            String p = parts[i];
            if (p.isEmpty() || p.length() > 4) return null;
            for (int j = 0; j < p.length(); j++) if (Character.digit(p.charAt(j), 16) < 0) return null;
            out[i] = Integer.parseInt(p, 16);
        }
        return out;
    }

    /**
     * True for a path under /api/ on the Mac: printable URL characters only, valid percent escapes,
     * no empty, "." or ".." segments, and no fragment.
     */
    static boolean apiPath(String path) {
        if (path == null || path.length() > 2048 || !path.startsWith("/api/")) return false;
        int query = path.indexOf('?');
        String part = query < 0 ? path : path.substring(0, query);
        for (int i = 0; i < path.length(); i++) {
            char c = path.charAt(i);
            boolean ok = (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') || "-._~!$&'()*+,;=:@/?%".indexOf(c) >= 0;
            if (!ok) return false;
            if (c == '%' && (i + 2 >= path.length() || Character.digit(path.charAt(i + 1), 16) < 0 || Character.digit(path.charAt(i + 2), 16) < 0)) return false;
        }
        String[] segments = part.substring(1).split("/", -1);
        for (String segment : segments) {
            String plain = segment.toLowerCase(Locale.ROOT).replace("%2e", ".");
            if (segment.isEmpty() || plain.equals(".") || plain.equals("..")) return false;
        }
        return true;
    }

    /** The path without its query. */
    static String route(String path) {
        int query = path.indexOf('?');
        return query < 0 ? path : path.substring(0, query);
    }

    /** A pairing token safe to put in a header: 16 to 512 visible ASCII characters. */
    static boolean token(String token) {
        if (token == null || token.length() < 16 || token.length() > 512) return false;
        for (int i = 0; i < token.length(); i++) if (token.charAt(i) <= ' ' || token.charAt(i) > '~') return false;
        return true;
    }

    /** True for a saved Mac's id: 32 lowercase hex characters. */
    static boolean profileId(String id) {
        if (id == null || id.length() != 32) return false;
        for (int i = 0; i < id.length(); i++) {
            char c = id.charAt(i);
            if (!((c >= '0' && c <= '9') || (c >= 'a' && c <= 'f'))) return false;
        }
        return true;
    }

    /** The Mac's display name without control characters, at most 64 characters, or "Mac". */
    static String macName(Object value) {
        if (!(value instanceof String)) return "Mac";
        StringBuilder b = new StringBuilder();
        ((String) value).codePoints()
                .filter(c -> !Character.isISOControl(c) && Character.getType(c) != Character.LINE_SEPARATOR
                        && Character.getType(c) != Character.PARAGRAPH_SEPARATOR)
                .limit(64)
                .forEach(b::appendCodePoint);
        String name = b.toString().trim();
        return name.isEmpty() ? "Mac" : name;
    }

    /** The tab a push notification may open, or null. */
    static String tab(String value) {
        return "inbox".equals(value) || "drafts".equals(value) || "chat".equals(value) ? value : null;
    }

    /** True for a whole number JavaScript can hold exactly. */
    static boolean messageId(Object value) {
        if (!(value instanceof Number)) return false;
        double d = ((Number) value).doubleValue();
        return d == Math.rint(d) && Math.abs(d) <= 9007199254740991.0;
    }

    /** A JavaScript string literal that is safe to splice into evaluateJavascript. */
    static String jsString(String s) {
        if (s == null) return "null";
        StringBuilder b = new StringBuilder(s.length() + 2).append('"');
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            if (c == '"') b.append("\\\"");
            else if (c == '\\') b.append("\\\\");
            else if (c >= 0x20 && c < 0x7f && c != '<' && c != '>') b.append(c);
            else b.append(String.format(Locale.ROOT, "\\u%04x", (int) c));
        }
        return b.append('"').toString();
    }

    /** Pieces of text no longer than max characters, split at whitespace when possible. */
    static java.util.List<String> chunks(String text, int max) {
        java.util.List<String> out = new java.util.ArrayList<>();
        String rest = text.trim();
        while (rest.length() > max) {
            int cut = rest.lastIndexOf(' ', max);
            if (cut <= 0) cut = Character.isHighSurrogate(rest.charAt(max - 1)) ? max - 1 : max;
            out.add(rest.substring(0, cut));
            rest = rest.substring(cut).trim();
        }
        if (!rest.isEmpty()) out.add(rest);
        return out;
    }
}
