//! The certificate check: the built-in list first, then the computer's.

use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::WebPkiServerVerifier;
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, ServerName, TrustAnchor, UnixTime};
use rustls::{CertificateError, DigitallySignedStruct, Error, RootCertStore, SignatureScheme};

use crate::computer_list::{ComputerList, Snapshot};

pub(crate) fn built_in_roots() -> RootCertStore {
    webpki_roots::TLS_SERVER_ROOTS.iter().cloned().collect()
}

/// The built-in list as whole certificates, without the authorities that may sign
/// for some domains only. That limit is a part of the trust anchor and not of the
/// certificate, so a library that gets the certificate would trust the authority
/// for every domain.
pub(crate) fn built_in_certificates() -> Vec<CertificateDer<'static>> {
    webpki_root_certs::TLS_SERVER_ROOT_CERTS
        .iter()
        .filter(|certificate| {
            let mut store = RootCertStore::empty();
            // Without an error the store holds exactly this one.
            store.add((*certificate).clone()).is_ok()
                && store.roots.iter().all(may_sign_for_every_domain)
        })
        .cloned()
        .collect()
}

fn may_sign_for_every_domain(authority: &TrustAnchor<'_>) -> bool {
    webpki_roots::TLS_SERVER_ROOTS.iter().any(|anchor| {
        anchor.name_constraints.is_none()
            && anchor.subject == authority.subject
            && anchor.subject_public_key_info == authority.subject_public_key_info
    })
}

#[derive(Debug)]
pub(crate) struct FallbackVerifier {
    built_in: Arc<WebPkiServerVerifier>,
    computer: Arc<ComputerList>,
    provider: Arc<CryptoProvider>,
}

impl FallbackVerifier {
    pub(crate) fn new(
        built_in: RootCertStore,
        computer: Arc<ComputerList>,
        provider: Arc<CryptoProvider>,
    ) -> Result<Self, Error> {
        Ok(Self {
            built_in: webpki_verifier(Arc::new(built_in), &provider)?,
            computer,
            provider,
        })
    }
}

fn webpki_verifier(
    roots: Arc<RootCertStore>,
    provider: &Arc<CryptoProvider>,
) -> Result<Arc<WebPkiServerVerifier>, Error> {
    WebPkiServerVerifier::builder_with_provider(roots, provider.clone())
        .build()
        .map_err(|error| Error::General(error.to_string()))
}

fn is_unknown_issuer(error: &Error) -> bool {
    matches!(
        error,
        Error::InvalidCertificate(CertificateError::UnknownIssuer)
    )
}

impl ServerCertVerifier for FallbackVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let check = |verifier: &WebPkiServerVerifier| {
            verifier.verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now)
        };

        let unknown = match check(&self.built_in) {
            Err(error) if is_unknown_issuer(&error) => error,
            answer => return answer,
        };

        // `None` when this list doesn't know the issuer either, or there is no list.
        let second_look = |list: Snapshot| {
            let roots = list.roots?;
            let answer = webpki_verifier(roots.store.clone(), &self.provider)
                .and_then(|verifier| check(&verifier));
            match answer {
                Ok(accepted) => {
                    self.computer.record_use();
                    Some(Ok(accepted))
                }
                Err(error) if is_unknown_issuer(&error) => None,
                Err(error) => Some(Err(error)),
            }
        };

        let list = self.computer.current();
        let readings = list.readings;
        second_look(list)
            .or_else(|| second_look(self.computer.newer_than(readings)?))
            .unwrap_or(Err(unknown))
    }

    // The two signature checks depend on the provider only, not on a list.
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.built_in.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.built_in.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.built_in.supported_verify_schemes()
    }
}
