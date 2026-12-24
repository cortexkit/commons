//! The public functions with the state of the whole process. A file made by the
//! test stands in for the computer's list, so this program has one test only: the
//! environment and the state belong to all of its threads.

use std::sync::Arc;

use rustls::{CertificateError, ClientConfig, Error};

mod support;

use support::{connect, provider, Authority, Log};

#[test]
fn a_company_certificate_from_the_computers_list_is_accepted() {
    let log = Log::default();
    log.attach();
    let company = Authority::new("Company");
    let file = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("company-{}.pem", std::process::id()));
    std::fs::write(&file, company.pem()).unwrap();
    std::env::remove_var("SSL_CERT_DIR");
    std::env::set_var("SSL_CERT_FILE", &file);

    let config = cortexkit_tls::client_config(provider()).unwrap();
    assert!(config.alpn_protocols.is_empty());
    let config = Arc::new(config);
    let own_settings = ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(cortexkit_tls::verifier(provider()).unwrap())
        .with_no_client_auth();

    assert_eq!(
        connect(&config, &Authority::new("Stranger").server()),
        Err(Error::InvalidCertificate(CertificateError::UnknownIssuer))
    );
    assert!(!cortexkit_tls::used_computer_list());

    // Within the minute, so everything below lives on that one reading.
    std::fs::remove_file(&file).unwrap();

    connect(&config, &company.server()).unwrap();
    connect(&Arc::new(own_settings), &company.server()).unwrap();
    assert!(cortexkit_tls::used_computer_list());
    let lines = log.lines();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].starts_with("INFO "), "{lines:?}");

    let all = cortexkit_tls::all_roots();
    assert!(all.len() > 100, "{}", all.len());
    assert_eq!(all.last(), Some(&company.certificate()));
}
