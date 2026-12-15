package dev.talix.grimoire.mobile;

import java.util.ArrayList;
import java.util.Collections;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Set;

/**
 * Immutable pairing state persisted inside PairingStore. Plain Java so v1/v2 codecs and mode
 * transitions can be unit-tested without Android Keystore.
 */
final class PairingRecord {
    final String tailscaleOrigin;
    final List<String> lanOrigins;
    final String lanPin;
    final String mode;
    final String token;
    /** The Mac's display name from its pairing answer, or "Mac" for pairings saved before names. */
    final String name;

    PairingRecord(String tailscaleOrigin, List<String> lanOrigins, String lanPin, String mode, String token) {
        this(tailscaleOrigin, lanOrigins, lanPin, mode, token, null);
    }

    PairingRecord(String tailscaleOrigin, List<String> lanOrigins, String lanPin, String mode, String token, String name) {
        String canonicalTs = tailscaleOrigin == null ? null : Rules.macOrigin(tailscaleOrigin);
        if (tailscaleOrigin != null && canonicalTs == null) {
            throw new IllegalArgumentException("Invalid Tailscale origin.");
        }
        String canonicalPin = lanPin == null ? null : (Rules.certPin(lanPin) ? lanPin : null);
        if (lanPin != null && canonicalPin == null) {
            throw new IllegalArgumentException("Invalid LAN certificate pin.");
        }
        String canonicalMode = Rules.connectionMode(mode);
        if (canonicalMode == null) {
            throw new IllegalArgumentException("Invalid connection mode.");
        }
        if (!Rules.token(token)) {
            throw new IllegalArgumentException("Invalid pairing token.");
        }
        List<String> cleanLan = new ArrayList<>();
        if (lanOrigins != null && !lanOrigins.isEmpty()) {
            if (canonicalPin == null) {
                throw new IllegalArgumentException("LAN origins require a certificate pin.");
            }
            Set<String> seen = new LinkedHashSet<>();
            for (String raw : lanOrigins) {
                String canonical = Rules.lanOrigin(raw);
                if (canonical == null) throw new IllegalArgumentException("Invalid LAN origin.");
                if (seen.add(canonical)) {
                    if (seen.size() > Rules.MAX_LAN_ORIGINS) {
                        throw new IllegalArgumentException("Too many LAN origins.");
                    }
                    cleanLan.add(canonical);
                }
            }
        }
        if (canonicalTs == null && canonicalPin == null) {
            throw new IllegalArgumentException("Pairing requires Tailscale or LAN details.");
        }
        if (Rules.MODE_LAN.equals(canonicalMode) && canonicalPin == null) {
            throw new IllegalArgumentException("LAN mode requires LAN pairing details.");
        }
        if (Rules.MODE_TAILSCALE.equals(canonicalMode) && canonicalTs == null) {
            throw new IllegalArgumentException("Tailscale mode requires a Tailscale origin.");
        }
        this.tailscaleOrigin = canonicalTs;
        this.lanOrigins = Collections.unmodifiableList(cleanLan);
        this.lanPin = canonicalPin;
        this.mode = canonicalMode;
        this.token = token;
        this.name = Rules.macName(name);
    }

    boolean hasLan() {
        return lanPin != null;
    }

    boolean hasTailscale() {
        return tailscaleOrigin != null;
    }

    PairingRecord withMode(String nextMode) {
        return new PairingRecord(tailscaleOrigin, lanOrigins, lanPin, nextMode, token, name);
    }

    /** Returns a pairing with the verified LAN origin moved/added to the front, or this if unchanged. */
    PairingRecord withPreferredLanOrigin(String origin) {
        if (!hasLan()) return this;
        String canonical = Rules.lanOrigin(origin);
        if (canonical == null) return this;
        if (!lanOrigins.isEmpty() && canonical.equals(lanOrigins.get(0))) return this;
        List<String> next = new ArrayList<>(Math.min(lanOrigins.size() + 1, Rules.MAX_LAN_ORIGINS));
        next.add(canonical);
        for (String existing : lanOrigins) {
            if (!canonical.equals(existing) && next.size() < Rules.MAX_LAN_ORIGINS) {
                next.add(existing);
            }
        }
        return new PairingRecord(tailscaleOrigin, next, lanPin, mode, token, name);
    }

    /** Decodes legacy pairing.v1 plaintext ("<tailscaleOrigin>\n<token>"), or returns null. */
    static PairingRecord decodeV1(String plain) {
        if (plain == null) return null;
        String[] fields = plain.split("\n", -1);
        if (fields.length != 2) return null;
        String origin = Rules.macOrigin(fields[0]);
        if (origin == null || !Rules.token(fields[1])) return null;
        return new PairingRecord(origin, Collections.emptyList(), null, Rules.MODE_AUTO, fields[1]);
    }

    /** Encodes pairing plaintext for AES-GCM storage. The name has no control characters; the rest is ASCII. */
    static String encodeV2(PairingRecord record) {
        StringBuilder out = new StringBuilder();
        out.append("mode=").append(record.mode).append('\n');
        out.append("token=").append(record.token).append('\n');
        out.append("name=").append(record.name).append('\n');
        if (record.tailscaleOrigin != null) {
            out.append("tailscale=").append(record.tailscaleOrigin).append('\n');
        }
        if (record.lanPin != null) {
            out.append("pin=").append(record.lanPin).append('\n');
            for (String lan : record.lanOrigins) {
                out.append("lan=").append(lan).append('\n');
            }
        }
        return out.toString();
    }

    /** Decodes pairing.v2 plaintext strictly, returning null on any malformed or unknown field. */
    static PairingRecord decodeV2(String plain) {
        if (plain == null || plain.isEmpty()) return null;
        String mode = null;
        String token = null;
        String name = null;
        String tailscale = null;
        String pin = null;
        List<String> lans = new ArrayList<>();
        String[] lines = plain.split("\n", -1);
        for (int i = 0; i < lines.length; i++) {
            String line = lines[i];
            if (line.isEmpty() && i == lines.length - 1) continue;
            int eq = line.indexOf('=');
            if (eq <= 0) return null;
            String key = line.substring(0, eq);
            String value = line.substring(eq + 1);
            switch (key) {
                case "mode":
                    if (mode != null) return null;
                    mode = value;
                    break;
                case "token":
                    if (token != null) return null;
                    token = value;
                    break;
                case "name":
                    if (name != null) return null;
                    name = value;
                    break;
                case "tailscale":
                    if (tailscale != null) return null;
                    tailscale = value;
                    break;
                case "pin":
                    if (pin != null) return null;
                    pin = value;
                    break;
                case "lan":
                    if (lans.size() >= Rules.MAX_LAN_ORIGINS) return null;
                    lans.add(value);
                    break;
                default:
                    return null;
            }
        }
        try {
            return new PairingRecord(tailscale, lans, pin, mode, token, name);
        } catch (IllegalArgumentException e) {
            return null;
        }
    }
}
