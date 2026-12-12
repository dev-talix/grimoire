package dev.talix.grimoire.mobile;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;
import static org.junit.Assert.fail;

import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.math.BigInteger;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.security.KeyPair;
import java.security.KeyPairGenerator;
import java.security.KeyStore;
import java.security.PrivateKey;
import java.security.SecureRandom;
import java.security.Signature;
import java.security.cert.Certificate;
import java.security.cert.CertificateException;
import java.security.cert.CertificateFactory;
import java.security.cert.X509Certificate;
import java.security.spec.ECGenParameterSpec;
import java.util.Arrays;

import javax.net.ssl.KeyManagerFactory;
import javax.net.ssl.SSLContext;
import javax.net.ssl.SSLEngine;
import javax.net.ssl.SSLEngineResult;
import javax.net.ssl.SSLException;

import org.junit.Test;

/**
 * Verifies exact DER leaf certificate SHA-256 pinning using real in-memory TLS handshakes
 * (SSLEngine, zero sockets/servers launched) and freshly generated self-signed X.509 certificates.
 */
public class CertPinningTest {
    private record SelfSigned(PrivateKey key, X509Certificate cert, String pin) {}

    @Test
    public void tlsHandshakeSucceedsForExactLeafPinAndEnforcesHostVerifier() throws Exception {
        SelfSigned mac = generateSelfSigned("Grimoire Mac A");
        CertPinning.PinnedTls clientTls = CertPinning.forPin(mac.pin());
        SSLContext serverCtx = serverContext(mac);

        SSLEngine client = clientTls.createClientEngine();
        SSLEngine server = serverCtx.createSSLEngine();
        server.setUseClientMode(false);

        handshake(client, server);

        assertTrue(clientTls.hostnameVerifier("192.168.1.50").verify("192.168.1.50", client.getSession()));
        assertFalse(clientTls.hostnameVerifier("192.168.1.50").verify("192.168.1.51", client.getSession()));
        assertFalse(clientTls.hostnameVerifier("192.168.1.50").verify("mac.local", client.getSession()));
    }

    @Test
    public void tlsHandshakeRejectsWrongCertPinBeforeAnyApplicationData() throws Exception {
        SelfSigned pairedMac = generateSelfSigned("Grimoire Mac Paired");
        SelfSigned attacker = generateSelfSigned("Grimoire Impostor");
        assertFalse(pairedMac.pin().equals(attacker.pin()));

        CertPinning.PinnedTls clientTls = CertPinning.forPin(pairedMac.pin());
        SSLContext attackerServer = serverContext(attacker);

        SSLEngine client = clientTls.createClientEngine();
        SSLEngine server = attackerServer.createSSLEngine();
        server.setUseClientMode(false);

        try {
            handshake(client, server);
            fail("Expected TLS handshake to fail on wrong certificate pin.");
        } catch (SSLException expected) {
            assertTrue("Expected pin failure in cause chain, got: " + expected, CertPinning.isPinFailure(expected));
        }
    }

    @Test
    public void trustManagerHasNoSystemCaFallbackAndRejectsEmptyOrClientChains() throws Exception {
        SelfSigned mac = generateSelfSigned("Grimoire Mac B");
        SelfSigned other = generateSelfSigned("Other Cert");
        CertPinning.PinTrustManager tm = new CertPinning.PinTrustManager(Rules.decodeHex32(mac.pin()));

        assertEquals(0, tm.getAcceptedIssuers().length);
        tm.checkServerTrusted(new X509Certificate[] {mac.cert()}, "ECDHE_ECDSA");
        assertEquals(1, tm.checkServerTrusted(new X509Certificate[] {mac.cert()}, "ECDHE_ECDSA", "192.168.1.5").size());

        try {
            tm.checkServerTrusted(new X509Certificate[] {other.cert()}, "ECDHE_ECDSA");
            fail("Expected pin mismatch");
        } catch (CertPinning.PinMismatchException expected) {
            assertTrue(CertPinning.isPinFailure(expected));
        }
        try {
            tm.checkServerTrusted(new X509Certificate[0], "ECDHE_ECDSA");
            fail("Expected empty chain failure");
        } catch (CertPinning.PinMismatchException expected) {
            assertTrue(CertPinning.isPinFailure(expected));
        }
        try {
            tm.checkClientTrusted(new X509Certificate[] {mac.cert()}, "ECDHE_ECDSA");
            fail("Expected client auth refusal");
        } catch (CertificateException expected) {
            // expected
        }
    }

    @Test
    public void modernProtocolsFilterDropsLegacyTlsAndSsl() {
        String[] filtered = CertPinning.modernProtocols(
                new String[] {"SSLv3", "TLSv1", "TLSv1.1", "TLSv1.2", "TLSv1.3"});
        assertEquals(Arrays.asList("TLSv1.2", "TLSv1.3"), Arrays.asList(filtered));
    }

    private static SSLContext serverContext(SelfSigned id) throws Exception {
        KeyStore ks = KeyStore.getInstance(KeyStore.getDefaultType());
        ks.load(null, null);
        ks.setKeyEntry("server", id.key(), new char[0], new Certificate[] {id.cert()});
        KeyManagerFactory kmf = KeyManagerFactory.getInstance(KeyManagerFactory.getDefaultAlgorithm());
        kmf.init(ks, new char[0]);
        SSLContext ctx = SSLContext.getInstance("TLS");
        ctx.init(kmf.getKeyManagers(), null, null);
        return ctx;
    }

    /** Drives an in-memory TLS handshake between client and server SSLEngines with zero sockets. */
    private static void handshake(SSLEngine client, SSLEngine server) throws Exception {
        client.beginHandshake();
        server.beginHandshake();
        ByteBuffer c2s = ByteBuffer.allocate(64 * 1024);
        ByteBuffer s2c = ByteBuffer.allocate(64 * 1024);
        ByteBuffer appEmpty = ByteBuffer.allocate(0);
        ByteBuffer cApp = ByteBuffer.allocate(64 * 1024);
        ByteBuffer sApp = ByteBuffer.allocate(64 * 1024);

        for (int iter = 0; iter < 64; iter++) {
            SSLEngineResult.HandshakeStatus cs = client.getHandshakeStatus();
            SSLEngineResult.HandshakeStatus ss = server.getHandshakeStatus();
            if ((cs == SSLEngineResult.HandshakeStatus.NOT_HANDSHAKING
                    || cs == SSLEngineResult.HandshakeStatus.FINISHED)
                    && (ss == SSLEngineResult.HandshakeStatus.NOT_HANDSHAKING
                            || ss == SSLEngineResult.HandshakeStatus.FINISHED)) {
                return;
            }
            step(client, appEmpty, c2s, s2c, cApp);
            step(server, appEmpty, s2c, c2s, sApp);
        }
        fail("TLS handshake did not complete within bounded steps.");
    }

    private static void step(
            SSLEngine engine,
            ByteBuffer appOut,
            ByteBuffer netOut,
            ByteBuffer netIn,
            ByteBuffer appIn) throws Exception {
        switch (engine.getHandshakeStatus()) {
            case NEED_TASK:
                for (Runnable task; (task = engine.getDelegatedTask()) != null; ) task.run();
                break;
            case NEED_WRAP:
                engine.wrap(appOut, netOut);
                break;
            case NEED_UNWRAP:
                netIn.flip();
                try {
                    engine.unwrap(netIn, appIn);
                } finally {
                    netIn.compact();
                }
                break;
            default:
                break;
        }
    }

    /** Minimal pure-Java DER X.509v3 self-signed ECDSA (P-256) cert builder for tests. */
    private static SelfSigned generateSelfSigned(String commonName) throws Exception {
        KeyPairGenerator kpg = KeyPairGenerator.getInstance("EC");
        kpg.initialize(new ECGenParameterSpec("secp256r1"), new SecureRandom());
        KeyPair kp = kpg.generateKeyPair();

        // OID 1.2.840.10045.4.3.2 (ecdsa-with-SHA256)
        byte[] sigAlg = derSeq(derOid(new byte[] {0x2a, (byte) 0x86, 0x48, (byte) 0xce, 0x3d, 0x04, 0x03, 0x02}));
        // CN=<commonName>
        byte[] name = derSeq(derSet(derSeq(
                derOid(new byte[] {0x55, 0x04, 0x03}),
                derUtf8(commonName))));
        // Validity: 2024-01-01 to 2035-01-01 (UTCTime)
        byte[] validity = derSeq(derUtcTime("240101000000Z"), derUtcTime("350101000000Z"));
        byte[] serial = derInt(new BigInteger(63, new SecureRandom()).abs().add(BigInteger.ONE));
        byte[] version = derTag(0xa0, derInt(BigInteger.valueOf(2))); // v3
        byte[] spki = kp.getPublic().getEncoded();

        byte[] tbs = derSeq(version, serial, sigAlg, name, validity, name, spki);

        Signature sig = Signature.getInstance("SHA256withECDSA");
        sig.initSign(kp.getPrivate());
        sig.update(tbs);
        byte[] signature = sig.sign();

        byte[] der = derSeq(tbs, sigAlg, derBitString(signature));
        CertificateFactory cf = CertificateFactory.getInstance("X.509");
        X509Certificate cert = (X509Certificate) cf.generateCertificate(new ByteArrayInputStream(der));
        return new SelfSigned(kp.getPrivate(), cert, CertPinning.pinOf(cert));
    }

    private static byte[] derSeq(byte[]... parts) {
        return derTag(0x30, concat(parts));
    }

    private static byte[] derSet(byte[]... parts) {
        return derTag(0x31, concat(parts));
    }

    private static byte[] derOid(byte[] body) {
        return derTag(0x06, body);
    }

    private static byte[] derUtf8(String s) {
        return derTag(0x0c, s.getBytes(StandardCharsets.UTF_8));
    }

    private static byte[] derUtcTime(String s) {
        return derTag(0x17, s.getBytes(StandardCharsets.US_ASCII));
    }

    private static byte[] derInt(BigInteger value) {
        return derTag(0x02, value.toByteArray());
    }

    private static byte[] derBitString(byte[] bytes) {
        byte[] body = new byte[bytes.length + 1];
        body[0] = 0;
        System.arraycopy(bytes, 0, body, 1, bytes.length);
        return derTag(0x03, body);
    }

    private static byte[] derTag(int tag, byte[] body) {
        ByteArrayOutputStream out = new ByteArrayOutputStream(body.length + 6);
        out.write(tag);
        int len = body.length;
        if (len < 128) {
            out.write(len);
        } else if (len < 256) {
            out.write(0x81);
            out.write(len);
        } else {
            out.write(0x82);
            out.write((len >>> 8) & 0xff);
            out.write(len & 0xff);
        }
        out.write(body, 0, body.length);
        return out.toByteArray();
    }

    private static byte[] concat(byte[]... parts) {
        int total = 0;
        for (byte[] p : parts) total += p.length;
        byte[] out = new byte[total];
        int off = 0;
        for (byte[] p : parts) {
            System.arraycopy(p, 0, out, off, p.length);
            off += p.length;
        }
        return out;
    }
}
