package dev.talix.grimoire.mobile;

import java.io.IOException;
import java.net.InetAddress;
import java.net.Socket;
import java.security.GeneralSecurityException;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.security.cert.Certificate;
import java.security.cert.CertificateEncodingException;
import java.security.cert.CertificateException;
import java.security.cert.X509Certificate;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.ConcurrentHashMap;

import javax.net.SocketFactory;
import javax.net.ssl.HostnameVerifier;
import javax.net.ssl.SSLContext;
import javax.net.ssl.SSLEngine;
import javax.net.ssl.SSLPeerUnverifiedException;
import javax.net.ssl.SSLSession;
import javax.net.ssl.SSLSocket;
import javax.net.ssl.SSLSocketFactory;
import javax.net.ssl.TrustManager;
import javax.net.ssl.X509ExtendedTrustManager;

/**
 * Exact DER leaf certificate SHA-256 pinning at the TLS handshake layer. No system CA fallback.
 * Plain Java so handshake and wrong-pin tests run without Android.
 */
final class CertPinning {
    static final class PinMismatchException extends CertificateException {
        private static final long serialVersionUID = 1L;

        PinMismatchException(String message) {
            super(message);
        }
    }

    private CertPinning() {}

    static byte[] sha256Der(Certificate cert) throws CertificateException {
        if (cert == null) throw new PinMismatchException("Missing peer certificate.");
        try {
            MessageDigest digest = MessageDigest.getInstance("SHA-256");
            return digest.digest(cert.getEncoded());
        } catch (NoSuchAlgorithmException e) {
            throw new CertificateException("SHA-256 unavailable.", e);
        } catch (CertificateEncodingException e) {
            throw new PinMismatchException("Couldn't encode peer certificate.");
        }
    }

    static String pinOf(Certificate cert) throws CertificateException {
        return Rules.encodeHex(sha256Der(cert));
    }

    static boolean matchesPin(Certificate cert, byte[] expectedPin) {
        if (cert == null || expectedPin == null || expectedPin.length != 32) return false;
        try {
            return MessageDigest.isEqual(sha256Der(cert), expectedPin);
        } catch (CertificateException e) {
            return false;
        }
    }

    /** True when the failure was caused by a rejected certificate pin. */
    static boolean isPinFailure(Throwable error) {
        for (Throwable cur = error; cur != null; cur = cur.getCause()) {
            if (cur instanceof PinMismatchException || cur instanceof SSLPeerUnverifiedException) return true;
        }
        return false;
    }

    /** Builds a reusable pinned TLS context for a validated 64-hex SHA-256 leaf pin. */
    static PinnedTls forPin(String pin) throws GeneralSecurityException {
        byte[] expected = Rules.decodeHex32(pin);
        if (expected == null) throw new GeneralSecurityException("Invalid certificate pin.");
        PinTrustManager trust = new PinTrustManager(expected);
        SSLContext context = SSLContext.getInstance("TLS");
        context.init(null, new TrustManager[] {trust}, null);
        return new PinnedTls(pin, expected, context);
    }

    static final class PinTrustManager extends X509ExtendedTrustManager {
        private final byte[] expectedPin;

        PinTrustManager(byte[] expectedPin) {
            this.expectedPin = Arrays.copyOf(expectedPin, expectedPin.length);
        }

        private void verifyChain(X509Certificate[] chain) throws CertificateException {
            if (chain == null || chain.length == 0 || chain[0] == null) {
                throw new PinMismatchException("The Mac presented no certificate.");
            }
            byte[] actual = sha256Der(chain[0]);
            if (!MessageDigest.isEqual(actual, expectedPin)) {
                throw new PinMismatchException("The Mac's certificate didn't match the paired pin.");
            }
        }

        @Override
        public void checkClientTrusted(X509Certificate[] chain, String authType) throws CertificateException {
            throw new CertificateException("Client authentication is not supported.");
        }

        @Override
        public void checkClientTrusted(X509Certificate[] chain, String authType, Socket socket) throws CertificateException {
            throw new CertificateException("Client authentication is not supported.");
        }

        @Override
        public void checkClientTrusted(X509Certificate[] chain, String authType, SSLEngine engine) throws CertificateException {
            throw new CertificateException("Client authentication is not supported.");
        }

        @Override
        public void checkServerTrusted(X509Certificate[] chain, String authType) throws CertificateException {
            verifyChain(chain);
        }

        @Override
        public void checkServerTrusted(X509Certificate[] chain, String authType, Socket socket) throws CertificateException {
            verifyChain(chain);
        }

        @Override
        public void checkServerTrusted(X509Certificate[] chain, String authType, SSLEngine engine) throws CertificateException {
            verifyChain(chain);
        }

        /** Reflective domain-aware hook used by Android Conscrypt when invoked directly. */
        public List<X509Certificate> checkServerTrusted(X509Certificate[] chain, String authType, String host)
                throws CertificateException {
            verifyChain(chain);
            return Collections.singletonList(chain[0]);
        }

        @Override
        public X509Certificate[] getAcceptedIssuers() {
            return new X509Certificate[0];
        }
    }

    static final class PinnedTls {
        private static final int MAX_VERIFIERS = 32;

        final String pin;
        private final byte[] pinBytes;
        private final SSLContext context;
        private final SSLSocketFactory baseFactory;
        private final ConcurrentHashMap<String, HostnameVerifier> verifiers = new ConcurrentHashMap<>();

        PinnedTls(String pin, byte[] pinBytes, SSLContext context) {
            this.pin = pin;
            this.pinBytes = Arrays.copyOf(pinBytes, pinBytes.length);
            this.context = context;
            this.baseFactory = new ModernTlsSocketFactory(context.getSocketFactory(), null);
        }

        SSLSocketFactory socketFactory() {
            return baseFactory;
        }

        /**
         * Returns a pinned TLS factory that routes any non-layered socket creation through the
         * given network-bound SocketFactory (so LAN traffic stays off VPN/cellular).
         */
        SSLSocketFactory socketFactoryFor(SocketFactory underlying) {
            return underlying == null ? baseFactory : new ModernTlsSocketFactory(context.getSocketFactory(), underlying);
        }

        /** Cached per expected literal host so HttpsURLConnection pools can reuse pinned sockets. */
        HostnameVerifier hostnameVerifier(String expectedHost) {
            if (verifiers.size() >= MAX_VERIFIERS && !verifiers.containsKey(expectedHost)) {
                verifiers.clear();
            }
            return verifiers.computeIfAbsent(expectedHost, host -> new PinnedHostnameVerifier(host, pinBytes));
        }

        SSLEngine createClientEngine() {
            SSLEngine engine = context.createSSLEngine();
            engine.setUseClientMode(true);
            String[] modern = modernProtocols(engine.getSupportedProtocols());
            if (modern.length > 0) engine.setEnabledProtocols(modern);
            return engine;
        }
    }

    private static final class PinnedHostnameVerifier implements HostnameVerifier {
        private final String expectedHost;
        private final byte[] expectedPin;

        PinnedHostnameVerifier(String expectedHost, byte[] expectedPin) {
            this.expectedHost = expectedHost;
            this.expectedPin = expectedPin;
        }

        @Override
        public boolean verify(String hostname, SSLSession session) {
            if (expectedHost == null || !expectedHost.equals(hostname) || session == null) return false;
            try {
                Certificate[] peers = session.getPeerCertificates();
                return peers != null && peers.length > 0 && matchesPin(peers[0], expectedPin);
            } catch (SSLPeerUnverifiedException e) {
                return false;
            }
        }
    }

    private static final class ModernTlsSocketFactory extends SSLSocketFactory {
        private final SSLSocketFactory delegate;
        private final SocketFactory underlying;

        ModernTlsSocketFactory(SSLSocketFactory delegate, SocketFactory underlying) {
            this.delegate = delegate;
            this.underlying = underlying;
        }

        private static Socket configure(Socket socket) {
            if (socket instanceof SSLSocket ssl) {
                String[] modern = modernProtocols(ssl.getSupportedProtocols());
                if (modern.length > 0) ssl.setEnabledProtocols(modern);
            }
            return socket;
        }

        @Override
        public String[] getDefaultCipherSuites() {
            return delegate.getDefaultCipherSuites();
        }

        @Override
        public String[] getSupportedCipherSuites() {
            return delegate.getSupportedCipherSuites();
        }

        @Override
        public Socket createSocket(Socket s, String host, int port, boolean autoClose) throws IOException {
            return configure(delegate.createSocket(s, host, port, autoClose));
        }

        @Override
        public Socket createSocket(String host, int port) throws IOException {
            if (underlying != null) {
                Socket plain = underlying.createSocket(host, port);
                return createSocket(plain, host, port, true);
            }
            return configure(delegate.createSocket(host, port));
        }

        @Override
        public Socket createSocket(String host, int port, InetAddress localHost, int localPort) throws IOException {
            if (underlying != null) {
                Socket plain = underlying.createSocket(host, port, localHost, localPort);
                return createSocket(plain, host, port, true);
            }
            return configure(delegate.createSocket(host, port, localHost, localPort));
        }

        @Override
        public Socket createSocket(InetAddress host, int port) throws IOException {
            if (underlying != null) {
                Socket plain = underlying.createSocket(host, port);
                return createSocket(plain, host.getHostAddress(), port, true);
            }
            return configure(delegate.createSocket(host, port));
        }

        @Override
        public Socket createSocket(InetAddress address, int port, InetAddress localAddress, int localPort)
                throws IOException {
            if (underlying != null) {
                Socket plain = underlying.createSocket(address, port, localAddress, localPort);
                return createSocket(plain, address.getHostAddress(), port, true);
            }
            return configure(delegate.createSocket(address, port, localAddress, localPort));
        }
    }

    static String[] modernProtocols(String[] supported) {
        if (supported == null) return new String[0];
        List<String> out = new ArrayList<>(2);
        for (String p : supported) {
            if ("TLSv1.3".equals(p) || "TLSv1.2".equals(p)) out.add(p);
        }
        return out.toArray(new String[0]);
    }
}
