//! What other libraries make of [`Proxy::url`]. `reqwest` drops an address that it can't
//! read and connects directly, so every address has to be one that it reads.

use std::sync::Arc;
use std::time::Duration;

use tokio::net::TcpListener;
use tokio::time::timeout;

use super::Computer;

/// The proxy's address for a connection when this value stands in the variable.
fn url(value: &str) -> String {
    let computer = Computer::without_settings(&[("ALL_PROXY", value)]);
    let proxy = computer.settings.for_target("https", "server.example", 443);
    proxy
        .unwrap_or_else(|| panic!("{value:?} went direct"))
        .url()
}

/// Names in Punycode are left out: checking them takes tables that this crate doesn't
/// have.
#[test]
fn every_address_is_one_that_reqwest_can_read() {
    let pieces = [
        "", "0", "7", "010", "255", "256", "999", "0x", "0X1f", "0xg", "a", "Z9", "-", "_", "a-",
        ".", "[", "]", ":", "::", "%", "é", " ", "\u{ad}", "*", "!", "'", "|", "^",
    ];
    let mut usable = 0;
    for a in pieces {
        for b in pieces {
            for c in pieces {
                for host in [
                    format!("{a}{b}{c}"),
                    format!("{a}.{b}.{c}"),
                    format!("1.{a}.{b}.{c}"),
                ] {
                    for value in [
                        format!("http://{host}"),
                        format!("socks5://u{a}:{b}@{host}:8080"),
                    ] {
                        let computer = Computer::without_settings(&[("ALL_PROXY", &value)]);
                        let proxy = computer.settings.for_target("https", "server.example", 443);
                        let url = proxy
                            .unwrap_or_else(|| panic!("{value:?} went direct"))
                            .url();
                        assert!(
                            reqwest::Url::parse(&url).is_ok(),
                            "{value:?} became {url:?}"
                        );
                        assert!(url.parse::<http::Uri>().is_ok(), "{value:?} became {url:?}");
                        usable += usize::from(!url.contains("unusable-proxy-setting"));
                    }
                }
            }
        }
    }
    assert!(usable > 1000, "{usable}");
}

#[tokio::test]
async fn reqwest_never_goes_around_a_mistyped_proxy() {
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target = format!("http://{}/", server.local_addr().unwrap());
    for value in [
        "http://203.0.113.999:8080",
        "http://proxy.0x1f",
        "http://[2001:db8::1",
        "http://p.example:port",
        "socks4://p.example",
    ] {
        let proxy = url(value);
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let client = reqwest::Client::builder()
            .use_preconfigured_tls(crate::client_config(provider).unwrap())
            .proxy(reqwest::Proxy::custom(move |_| Some(proxy.clone())))
            .build()
            .unwrap();
        tokio::select! {
            answer = client.get(&target).send() => assert!(answer.is_err(), "{value}"),
            _ = server.accept() => panic!("{value} went direct"),
        }
    }
    // The connection may arrive after the client has given up.
    let late = timeout(Duration::from_millis(200), server.accept()).await;
    assert!(late.is_err());
}
