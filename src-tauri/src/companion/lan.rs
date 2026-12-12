//! Local phone transport. The QR code authenticates the TLS leaf. Bonjour only locates it.
use super::{Companion, SecretStore, PORT};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{collections::HashMap, net::{IpAddr, Ipv4Addr}, sync::Arc, time::Duration};
use tokio::{net::TcpListener, task::AbortHandle};
use tokio_rustls::{rustls::{pki_types::PrivatePkcs8KeyDer, ServerConfig}, TlsAcceptor};

const IDENTITY: &str = "companion:lan-identity-v1";
const INVALID: &str = "Can't read the local pairing certificate in Keychain. Tailscale is still available.";

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Route {
    pub origins: Vec<String>,
    pub pin: String,
}

struct Identity {
    tls: TlsAcceptor,
    pin: String,
}

impl Identity {
    fn load(store: &dyn SecretStore) -> Result<Self, String> {
        let (cert, key) = if let Some(entry) = store.get(IDENTITY)? {
            let (cert, key) = entry.split_once('.').ok_or(INVALID)?;
            (STANDARD.decode(cert).map_err(|_| INVALID)?, STANDARD.decode(key).map_err(|_| INVALID)?)
        } else {
            let pair = rcgen::generate_simple_self_signed(vec!["grimoire.local".into()])
                .map_err(|_| "Couldn't make a certificate for local pairing.")?;
            let cert = pair.cert.der().to_vec();
            let key = pair.signing_key.serialize_der();
            store.set(IDENTITY, &format!("{}.{}", STANDARD.encode(&cert), STANDARD.encode(&key)))?;
            (cert, key)
        };
        let pin = Sha256::digest(&cert).iter().map(|b| format!("{b:02x}")).collect();
        let config = ServerConfig::builder().with_no_client_auth()
            .with_single_cert(vec![cert.into()], PrivatePkcs8KeyDer::from(key).into()).map_err(|_| INVALID)?;
        Ok(Self { tls: TlsAcceptor::from(Arc::new(config)), pin })
    }
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
struct Address {
    ip: Ipv4Addr,
    mask: Ipv4Addr,
    interface: u32,
}

impl Address {
    fn permits(self, remote: IpAddr) -> bool {
        matches!(remote, IpAddr::V4(ip) if ip.is_private() && (ip & self.mask) == (self.ip & self.mask))
    }
}

fn addresses() -> Result<Vec<Address>, String> {
    let mut addresses = Vec::new();
    for iface in if_addrs::get_if_addrs().map_err(|_| "Couldn't check this Mac's local addresses.")? {
        // macOS names physical Wi-Fi and Ethernet interfaces en0, en1, etc. Skip VPNs and bridges.
        if !iface.is_oper_up() || iface.is_p2p() || iface.name.strip_prefix("en").is_none_or(|n| n.parse::<u32>().is_err()) {
            continue;
        }
        if let (if_addrs::IfAddr::V4(v4), Some(index)) = (iface.addr, iface.index) {
            if v4.ip.is_private() && !v4.netmask.is_unspecified() && index != 0 {
                addresses.push(Address { ip: v4.ip, mask: v4.netmask, interface: index });
            }
        }
    }
    addresses.sort_by_key(|addr| (addr.interface, addr.ip));
    addresses.truncate(8);
    Ok(addresses)
}

struct Listener {
    task: AbortHandle,
    advertisement: Option<Bonjour>,
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[derive(Default)]
pub(super) struct Local {
    identity: Option<Identity>,
    listeners: HashMap<Address, Listener>,
}

impl Local {
    pub async fn refresh(&mut self, owner: &Arc<Companion>, wanted: bool) -> Result<Option<Route>, String> {
        if !wanted {
            self.listeners.clear();
            self.identity = None;
            return Ok(None);
        }
        let found = addresses().inspect_err(|_| self.listeners.clear())?;
        self.listeners.retain(|addr, listener| found.contains(addr) && !listener.task.is_finished());
        if found.is_empty() {
            return Ok(None);
        }
        if self.identity.is_none() {
            self.identity = Some(Identity::load(owner.secrets.as_ref())?);
        }
        let identity = self.identity.as_ref().ok_or(INVALID)?;
        let mut origins = Vec::new();
        for address in found {
            let entry = match self.listeners.entry(address) {
                std::collections::hash_map::Entry::Occupied(item) => item.into_mut(),
                std::collections::hash_map::Entry::Vacant(item) => {
                    let Ok(socket) = TcpListener::bind((address.ip, PORT)).await else { continue };
                    let task = tokio::spawn(serve(owner.clone(), address, socket, identity.tls.clone())).abort_handle();
                    item.insert(Listener { task, advertisement: None })
                }
            };
            if entry.advertisement.is_none() {
                entry.advertisement = Bonjour::register(address.interface, &identity.pin);
            }
            origins.push(format!("https://{}:{PORT}", address.ip));
        }
        if origins.is_empty() {
            return Err(format!("Couldn't listen for nearby phones on port {PORT}. Check the Mac's network settings."));
        }
        Ok(Some(Route { origins, pin: identity.pin.clone() }))
    }
}

async fn serve(owner: Arc<Companion>, address: Address, listener: TcpListener, tls: TlsAcceptor) {
    let host = format!("{}:{PORT}", address.ip);
    loop {
        let Ok((stream, peer)) = listener.accept().await else { break };
        if !address.permits(peer.ip()) {
            continue;
        }
        let Ok(permit) = owner.lan_connections.clone().try_acquire_owned() else { continue };
        let (owner, host, tls) = (owner.clone(), host.clone(), tls.clone());
        tokio::spawn(async move {
            let _permit = permit;
            if let Ok(Ok(stream)) = tokio::time::timeout(Duration::from_secs(4), tls.accept(stream)).await {
                owner.answer(stream, Some(&host)).await;
            }
        });
    }
}

#[cfg(target_os = "macos")]
use bonjour::Bonjour;

#[cfg(target_os = "macos")]
mod bonjour {
    use super::PORT;
    use std::{ffi::{c_char, c_void, CString}, ptr::{null, null_mut, NonNull}};

    type Reply = unsafe extern "C" fn(*mut c_void, u32, i32, *const c_char, *const c_char, *const c_char, *mut c_void);

    unsafe extern "C" {
        fn DNSServiceRegister(service: *mut *mut c_void, flags: u32, index: u32, name: *const c_char,
            kind: *const c_char, domain: *const c_char, host: *const c_char, port: u16, length: u16,
            txt: *const c_void, callback: Option<Reply>, context: *mut c_void) -> i32;
        fn DNSServiceRefDeallocate(service: *mut c_void);
    }

    pub(super) struct Bonjour(NonNull<c_void>);
    // The registration has no callback or dispatch queue. Only its sole owner can close it.
    unsafe impl Send for Bonjour {}

    impl Bonjour {
        pub fn register(index: u32, pin: &str) -> Option<Self> {
            let name = CString::new(format!("Grimoire-{}", &pin[..16])).ok()?;
            let mut registration = null_mut();
            // dns_sd copies these C strings before returning. No user data or code is advertised.
            let result = unsafe {
                DNSServiceRegister(&mut registration, 0, index, name.as_ptr(), c"_grimoire._tcp".as_ptr(),
                    c"local.".as_ptr(), null(), PORT.to_be(), 0, null(), None, null_mut())
            };
            if result != 0 { return None; }
            NonNull::new(registration).map(Self)
        }
    }

    impl Drop for Bonjour {
        fn drop(&mut self) {
            // The handle came from a successful registration and hasn't been shared.
            unsafe { DNSServiceRefDeallocate(self.0.as_ptr()) }
        }
    }
}

#[cfg(not(target_os = "macos"))]
struct Bonjour;
#[cfg(not(target_os = "macos"))]
impl Bonjour {
    fn register(_: u32, _: &str) -> Option<Self> { None }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::MemoryStore;

    #[test]
    fn only_private_addresses_on_the_same_subnet_reach_the_listener() {
        let address = Address { ip: Ipv4Addr::new(192, 168, 1, 7), mask: Ipv4Addr::new(255, 255, 255, 0), interface: 1 };
        assert!(address.permits("192.168.1.40".parse().unwrap()));
        for ip in ["192.168.2.40", "100.64.0.2", "10.0.0.1", "127.0.0.1", "::1", "8.8.8.8"] {
            assert!(!address.permits(ip.parse().unwrap()));
        }
    }

    #[tokio::test]
    async fn a_tls_client_only_accepts_the_paired_identity() {
        use tokio_rustls::{rustls::{ClientConfig, RootCertStore}, TlsConnector};
        let store = MemoryStore::new();
        let identity = Identity::load(&store).unwrap();
        let entry = store.get(IDENTITY).unwrap().unwrap();
        let cert = STANDARD.decode(entry.split_once('.').unwrap().0).unwrap();
        let mut roots = RootCertStore::empty();
        roots.add(cert.into()).unwrap();
        let config = ClientConfig::builder().with_root_certificates(roots).with_no_client_auth();
        let connect = TlsConnector::from(Arc::new(config));
        for (server, trusted) in [(identity, true), (Identity::load(&MemoryStore::new()).unwrap(), false)] {
            let (client, socket) = tokio::io::duplex(8192);
            let handshake = connect.connect("grimoire.local".try_into().unwrap(), client);
            let (result, _) = tokio::join!(handshake, server.tls.accept(socket));
            assert_eq!(result.is_ok(), trusted);
        }
    }

    #[test]
    fn certificate_is_stable_private_and_never_silently_replaced_on_error() {
        let store = MemoryStore::new();
        let first = Identity::load(&store).unwrap();
        assert_eq!(first.pin.len(), 64);
        assert_eq!(first.pin, Identity::load(&store).unwrap().pin);
        assert_ne!(first.pin, Identity::load(&MemoryStore::new()).unwrap().pin);
        store.set(IDENTITY, "broken").unwrap();
        assert!(Identity::load(&store).is_err());
        assert_eq!(store.get(IDENTITY).unwrap().unwrap(), "broken");
    }
}
