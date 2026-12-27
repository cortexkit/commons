//! The rustls certificate check for ordinary connections to the internet.
//!
//! Some antivirus programs and company networks open encrypted connections and
//! close them again with a certificate of their own, which the administrator put
//! on the computer's list. A program that knows only a built-in list refuses
//! every such connection. This crate asks the built-in list first, and the
//! computer's list only when the built-in one doesn't know the issuer.
//! On Android only the built-in list counts: the system certificate list isn't read.
//!
//! [`client_config`] gives complete settings, [`verifier`] the check alone, and
//! [`all_roots`] one list for libraries that take nothing else.
//!
//! [`proxy`] finds the proxy from the computer's network settings, for networks where
//! nothing else leads to the internet. On Android the app gives the setting with
//! [`proxy::provide`].
//!
//! [`fault`] says whose fault a failed connection was: the certificate's or the proxy's.
//!
//! Don't use the check for signatures, pinned servers or local connections: whoever
//! administers the computer can add to the list that it trusts.
// Only the two files that ask macOS and Windows for their proxy settings allow it.
#![deny(unsafe_code)]
#![warn(missing_docs)]

use std::sync::Arc;

use rustls::client::danger::ServerCertVerifier;
use rustls::crypto::CryptoProvider;
use rustls::pki_types::CertificateDer;
use rustls::ClientConfig;

#[cfg(feature = "causes")]
pub mod causes;
mod computer_list;
mod fault;
pub mod proxy;
#[cfg(test)]
mod tests;
mod verifier;

pub use fault::{fault, Fault};

/// The published list of facts about certificate and proxy failures as JSON.
#[cfg(feature = "causes")]
pub const CAUSES_JSON: &str = include_str!("../causes-cortexkit-tls.json");

use computer_list::ComputerList;
use verifier::{built_in_certificates, built_in_roots, FallbackVerifier};

/// The client settings for connections to the internet.
///
/// They use the provider's default protocol versions, no client certificate and
/// no ALPN protocols. A caller that wants HTTP/2 sets `alpn_protocols` itself.
///
/// # Errors
///
/// The provider has no cipher suite for any default protocol version.
pub fn client_config(provider: Arc<CryptoProvider>) -> Result<ClientConfig, rustls::Error> {
    let verifier = verifier(provider.clone())?;
    Ok(ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth())
}

/// The check alone, for a caller that builds its own settings.
///
/// The check is synchronous, as rustls demands. The first certificate that the
/// built-in list doesn't know can hold the calling thread for up to 3 seconds
/// while the computer's list is being read. On Android there is no second look.
///
/// # Errors
///
/// rustls refuses to build the check on the built-in list.
pub fn verifier(
    provider: Arc<CryptoProvider>,
) -> Result<Arc<dyn ServerCertVerifier>, rustls::Error> {
    let verifier = FallbackVerifier::new(built_in_roots(), ComputerList::of_process(), provider)?;
    Ok(Arc::new(verifier))
}

/// Both lists as one, for libraries that only take a list, such as ureq. Reads the
/// computer's list now, within the same limit. Without an answer or on Android,
/// it is the built-in list.
///
/// A built-in authority that may sign for some domains only is left out, because a
/// certificate can't carry that limit. If the computer's list has it, it's there.
///
/// If this process already has the computer's list, that one is used and nothing is
/// read. Certificates that rustls can't use are left out, and no certificate comes
/// twice. The result is a snapshot: it doesn't learn of a certificate added later,
/// and connections made with it don't change [`used_computer_list`].
pub fn all_roots() -> Vec<CertificateDer<'static>> {
    ComputerList::of_process().with_built_in(&built_in_certificates())
}

/// Whether a connection of this process was accepted only because of the computer's list.
/// Always false on Android.
pub fn used_computer_list() -> bool {
    ComputerList::of_process().was_used()
}
