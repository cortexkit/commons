//! Certificates made for one test, handshakes in memory, and a subscriber that
//! sorts log lines by the thread that wrote them.

use std::cell::RefCell;
use std::fmt;
use std::sync::{Arc, Mutex, Once};

use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, DnType, ExtendedKeyUsagePurpose, IsCa,
    KeyPair,
};
use rustls::crypto::{ring, CryptoProvider};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use rustls::{
    ClientConfig, ClientConnection, ServerConfig, ServerConnection, SupportedProtocolVersion,
};
use tracing::field::{Field, Visit};

pub const SERVER: &str = "server.example";

pub fn provider() -> Arc<CryptoProvider> {
    Arc::new(ring::default_provider())
}

/// A certificate authority that signs the certificates of one test.
pub struct Authority(CertifiedIssuer<'static, KeyPair>);

impl Authority {
    pub fn new(name: &str) -> Self {
        let mut params = CertificateParams::default();
        params.distinguished_name.push(DnType::CommonName, name);
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let key = KeyPair::generate().unwrap();
        Self(CertifiedIssuer::self_signed(params, key).unwrap())
    }

    pub fn certificate(&self) -> CertificateDer<'static> {
        self.0.der().clone()
    }

    #[allow(dead_code)] // Not every test program that has this file needs it.
    pub fn pem(&self) -> String {
        self.0.pem()
    }

    /// A server with a valid certificate for [`SERVER`].
    pub fn server(&self) -> Server {
        self.server_with(|_| {})
    }

    /// A server whose certificate differs from the valid one by `change`.
    pub fn server_with(&self, change: impl FnOnce(&mut CertificateParams)) -> Server {
        let mut params = CertificateParams::new([SERVER.to_owned()]).unwrap();
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        change(&mut params);
        let key = KeyPair::generate().unwrap();
        Server {
            certificate: params.signed_by(&key, &self.0).unwrap().der().clone(),
            key: PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
        }
    }
}

pub struct Server {
    pub certificate: CertificateDer<'static>,
    pub key: PrivateKeyDer<'static>,
}

#[derive(Debug)]
struct Always(Arc<CertifiedKey>);

impl ResolvesServerCert for Always {
    fn resolve(&self, _: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(self.0.clone())
    }
}

/// One complete handshake with `server` over an in-memory pipe, on this thread.
pub fn connect(client: &Arc<ClientConfig>, server: &Server) -> Result<(), rustls::Error> {
    connect_with(client, server, rustls::DEFAULT_VERSIONS)
}

/// The same with only these protocol versions on the server's side.
pub fn connect_with(
    client: &Arc<ClientConfig>,
    server: &Server,
    versions: &[&'static SupportedProtocolVersion],
) -> Result<(), rustls::Error> {
    let provider = provider();
    // rustls refuses a key that doesn't belong to the certificate when the server
    // is set up normally. A resolver lets a test send such a pair.
    let key = provider
        .key_provider
        .load_private_key(server.key.clone_key())
        .unwrap();
    let key = CertifiedKey::new(vec![server.certificate.clone()], key);
    let config = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(versions)
        .unwrap()
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(Always(Arc::new(key))));
    let mut server = ServerConnection::new(Arc::new(config)).unwrap();
    let name = ServerName::try_from(SERVER).unwrap();
    let mut client = ClientConnection::new(client.clone(), name).unwrap();

    while client.is_handshaking() || server.is_handshaking() {
        let mut pipe = Vec::new();
        while client.wants_write() {
            client.write_tls(&mut pipe).unwrap();
        }
        let mut pipe = pipe.as_slice();
        while !pipe.is_empty() {
            server.read_tls(&mut pipe).unwrap();
            server.process_new_packets()?;
        }

        let mut pipe = Vec::new();
        while server.wants_write() {
            server.write_tls(&mut pipe).unwrap();
        }
        let mut pipe = pipe.as_slice();
        while !pipe.is_empty() {
            client.read_tls(&mut pipe).unwrap();
            client.process_new_packets()?;
        }
    }
    Ok(())
}

/// The log lines of the threads that write into it.
#[derive(Clone, Default)]
pub struct Log(Arc<Mutex<Vec<String>>>);

thread_local! {
    static LOG: RefCell<Option<Log>> = const { RefCell::new(None) };
}

impl Log {
    /// Collects what this thread logs from now on. The subscriber serves the whole
    /// test program, because tracing can lose events when parallel tests each set
    /// one for their own thread.
    pub fn attach(&self) {
        static SUBSCRIBER: Once = Once::new();
        SUBSCRIBER.call_once(|| tracing::subscriber::set_global_default(ByThread).unwrap());
        LOG.with_borrow_mut(|log| *log = Some(self.clone()));
    }

    /// `LEVEL message` for every line so far.
    pub fn lines(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
}

struct ByThread;

impl tracing::Subscriber for ByThread {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.target().starts_with("cortexkit_tls")
    }

    fn event(&self, event: &tracing::Event<'_>) {
        struct Fields(String);
        impl Visit for Fields {
            fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
                if field.name() == "message" {
                    self.0.push_str(&format!(" {value:?}"));
                } else {
                    self.0.push_str(&format!(" {field}={value:?}"));
                }
            }
        }

        let mut line = Fields(event.metadata().level().to_string());
        event.record(&mut line);
        LOG.with_borrow(|log| {
            if let Some(log) = log {
                log.0.lock().unwrap().push(line.0);
            }
        });
    }

    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}
