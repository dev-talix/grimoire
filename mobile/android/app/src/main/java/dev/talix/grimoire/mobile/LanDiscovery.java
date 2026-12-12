package dev.talix.grimoire.mobile;

import android.net.nsd.NsdManager;
import android.net.nsd.NsdServiceInfo;
import android.os.Build;

import java.net.Inet4Address;
import java.net.InetAddress;
import java.util.ArrayDeque;
import java.util.List;
import java.util.concurrent.Executor;

/**
 * Discovers the paired Mac on the local network using Android NSD (Bonjour _grimoire._tcp.).
 * Matches only instance Grimoire-<first 16 lowercase hex of pin> and resolves only private IPv4
 * addresses on the companion port. Discovered origins are never trusted until pinned TLS succeeds.
 */
final class LanDiscovery implements ConnectionRouter.DiscoveryControl {
    interface Listener {
        void onOriginDiscovered(String pin, String origin);
    }

    private final NsdManager nsd;
    private final Executor executor;
    private final Listener listener;

    private String activePin;
    private NsdManager.DiscoveryListener discoveryListener;
    private NsdManager.ServiceInfoCallback serviceInfoCallback;
    private final ArrayDeque<NsdServiceInfo> legacyResolveQueue = new ArrayDeque<>();
    private boolean legacyResolving;

    LanDiscovery(NsdManager nsd, Executor executor, Listener listener) {
        this.nsd = nsd;
        this.executor = executor;
        this.listener = listener;
    }

    @Override
    public synchronized void sync(String lanPin, boolean active) {
        if (!active || !Rules.certPin(lanPin) || nsd == null) {
            stopLocked();
            return;
        }
        if (lanPin.equals(activePin) && discoveryListener != null) {
            return;
        }
        startLocked(lanPin);
    }

    @Override
    public synchronized void triggerSearch(String lanPin) {
        if (!Rules.certPin(lanPin) || nsd == null) return;
        // Restart discovery so mdnsd issues a fresh query when the Mac's IP may have changed.
        startLocked(lanPin);
    }

    synchronized void stop() {
        stopLocked();
    }

    private void startLocked(String pin) {
        stopLocked();
        activePin = pin;
        NsdManager.DiscoveryListener dl = new NsdManager.DiscoveryListener() {
            @Override
            public void onDiscoveryStarted(String serviceType) {}

            @Override
            public void onServiceFound(NsdServiceInfo serviceInfo) {
                if (serviceInfo == null) return;
                if (!Rules.isGrimoireServiceType(serviceInfo.getServiceType())) return;
                if (!Rules.matchesNsdInstance(serviceInfo.getServiceName(), pin)) return;
                onMatchedServiceFound(pin, serviceInfo);
            }

            @Override
            public void onServiceLost(NsdServiceInfo serviceInfo) {}

            @Override
            public void onDiscoveryStopped(String serviceType) {}

            @Override
            public void onStartDiscoveryFailed(String serviceType, int errorCode) {
                synchronized (LanDiscovery.this) {
                    if (discoveryListener == this) {
                        discoveryListener = null;
                    }
                }
            }

            @Override
            public void onStopDiscoveryFailed(String serviceType, int errorCode) {}
        };
        discoveryListener = dl;
        try {
            nsd.discoverServices(Rules.NSD_SERVICE_TYPE, NsdManager.PROTOCOL_DNS_SD, dl);
        } catch (RuntimeException e) {
            discoveryListener = null;
        }
    }

    private void stopLocked() {
        activePin = null;
        legacyResolveQueue.clear();
        legacyResolving = false;
        if (nsd != null && discoveryListener != null) {
            NsdManager.DiscoveryListener dl = discoveryListener;
            discoveryListener = null;
            try {
                nsd.stopServiceDiscovery(dl);
            } catch (RuntimeException ignored) {
                // NsdManager throws if discovery never finished starting or already stopped.
            }
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE
                && nsd != null && serviceInfoCallback != null) {
            NsdManager.ServiceInfoCallback cb = serviceInfoCallback;
            serviceInfoCallback = null;
            try {
                nsd.unregisterServiceInfoCallback(cb);
            } catch (RuntimeException ignored) {
                // Already unregistered.
            }
        }
    }

    private synchronized void onMatchedServiceFound(String pin, NsdServiceInfo info) {
        if (!pin.equals(activePin) || nsd == null) return;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            registerApi34CallbackLocked(pin, info);
        } else {
            legacyResolveQueue.addLast(info);
            drainLegacyResolveLocked(pin);
        }
    }

    private void registerApi34CallbackLocked(String pin, NsdServiceInfo info) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.UPSIDE_DOWN_CAKE) return;
        if (serviceInfoCallback != null) {
            try {
                nsd.unregisterServiceInfoCallback(serviceInfoCallback);
            } catch (RuntimeException ignored) {}
            serviceInfoCallback = null;
        }
        NsdManager.ServiceInfoCallback cb = new NsdManager.ServiceInfoCallback() {
            @Override
            public void onServiceInfoCallbackRegistrationFailed(int errorCode) {}

            @Override
            public void onServiceUpdated(NsdServiceInfo resolved) {
                if (resolved == null) return;
                if (!Rules.matchesNsdInstance(resolved.getServiceName(), pin)) return;
                int port = resolved.getPort();
                List<InetAddress> addresses = resolved.getHostAddresses();
                if (addresses == null) return;
                for (InetAddress address : addresses) {
                    emitIfPrivateIpv4(pin, address, port);
                }
            }

            @Override
            public void onServiceLost() {}

            @Override
            public void onServiceInfoCallbackUnregistered() {}
        };
        serviceInfoCallback = cb;
        try {
            nsd.registerServiceInfoCallback(info, executor, cb);
        } catch (RuntimeException e) {
            serviceInfoCallback = null;
        }
    }

    @SuppressWarnings("deprecation")
    private void drainLegacyResolveLocked(String pin) {
        if (legacyResolving || !pin.equals(activePin) || nsd == null) return;
        NsdServiceInfo next = legacyResolveQueue.pollFirst();
        if (next == null) return;
        legacyResolving = true;
        try {
            nsd.resolveService(next, new NsdManager.ResolveListener() {
                @Override
                public void onResolveFailed(NsdServiceInfo serviceInfo, int errorCode) {
                    synchronized (LanDiscovery.this) {
                        legacyResolving = false;
                        drainLegacyResolveLocked(pin);
                    }
                }

                @Override
                public void onServiceResolved(NsdServiceInfo resolved) {
                    if (resolved != null && Rules.matchesNsdInstance(resolved.getServiceName(), pin)) {
                        InetAddress host = resolved.getHost();
                        int port = resolved.getPort();
                        executor.execute(() -> emitIfPrivateIpv4(pin, host, port));
                    }
                    synchronized (LanDiscovery.this) {
                        legacyResolving = false;
                        drainLegacyResolveLocked(pin);
                    }
                }
            });
        } catch (RuntimeException e) {
            legacyResolving = false;
        }
    }

    private void emitIfPrivateIpv4(String pin, InetAddress address, int port) {
        if (!(address instanceof Inet4Address)) return;
        String origin = Rules.lanOriginFromHostPort(address.getHostAddress(), port);
        if (origin != null) {
            listener.onOriginDiscovered(pin, origin);
        }
    }
}
