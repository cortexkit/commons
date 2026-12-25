use std::sync::{Arc, Mutex};

use super::{both, mac_proxy, shown, Computer, MacSettings};
use crate::proxy::{
    Provided, ProxyErrorCode, ProxyKind, ProxySetting, ProxySource, Settings, System,
};

const HOST: &str = "server.example";

fn android(variables: &[(&str, &str)]) -> Arc<Settings> {
    let mut settings = Computer::without_settings(variables).settings;
    settings.system = System::Provided(Mutex::default());
    Arc::new(settings)
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn not_told_yet_is_not_a_direct_connection() {
    use std::time::{Duration, Instant};

    use crate::proxy::ConnectOptions;

    let settings = android(&[]);
    assert!(!settings.setting_known());
    assert_eq!(settings.status(), both(ProxySetting::NotProvided));
    assert!(settings.for_target("https", HOST, 443).is_none());
    let error = ConnectOptions::new()
        .deadline(Instant::now() + Duration::from_secs(3))
        .connect_with_settings(settings, "https", "127.1", 443)
        .await
        .unwrap_err();
    assert_eq!(error.code(), ProxyErrorCode::SettingNotProvided);
    assert_eq!(error.code().as_str(), "setting_not_provided");
    assert_eq!(
        error.to_string(),
        "The app hasn't provided the proxy setting yet."
    );
    assert!(error.proxy().is_none());
}

#[test]
fn explicitly_none_means_direct() {
    let settings = android(&[]);
    settings.provide(Provided::None).unwrap();
    assert!(settings.setting_known());
    assert_eq!(settings.status(), both(ProxySetting::NotSet));
    for scheme in ["http", "wss"] {
        assert!(settings.select(scheme, HOST, 443).unwrap().is_none());
    }
}

#[test]
fn newest_setting_counts_at_once() {
    let settings = android(&[]);
    settings
        .provide(Provided::http("one.example", 8080, ""))
        .unwrap();
    let previous = settings.select("https", HOST, 443).unwrap().unwrap();
    assert_eq!(previous.url(), "http://one.example:8080");

    let app = settings.clone();
    std::thread::spawn(move || {
        for port in 8081..8084 {
            app.provide(Provided::http("two.example", port, ""))
                .unwrap();
        }
    })
    .join()
    .unwrap();

    let status = settings.status();
    for (scheme, setting) in [("http", status.http), ("https", status.https)] {
        let proxy = settings.select(scheme, HOST, 443).unwrap().unwrap();
        assert_eq!(proxy.url(), "http://two.example:8083");
        assert_eq!(
            shown(setting),
            ("http://two.example:8083".into(), ProxySource::Provided)
        );
    }
    settings.provide(Provided::None).unwrap();
    assert!(settings.select("https", HOST, 443).unwrap().is_none());
    assert_eq!(previous.url(), "http://one.example:8080");
}

#[test]
fn android_exceptions_are_exact_names_or_end_wildcards() {
    let settings = android(&[]);
    settings
        .provide(Provided::http(
            "proxy.example",
            8080,
            " ExAcT.Example , *.WiLD.Example, 203.0.113.*, 10.*, .suffix.example, \
             bad*middle.example, 198.51.100.0/24, port.example:443, <local> ",
        ))
        .unwrap();
    for host in [
        "eXACT.example",
        "x.y.WILD.example",
        "203.0.113.21",
        "10.service.example",
    ] {
        assert!(
            settings.select("https", host, 443).unwrap().is_none(),
            "{host}"
        );
    }
    for host in [
        "x.exact.example",
        "wild.example",
        "notwild.example",
        "203.0.114.21",
        "x10.service.example",
        "x.suffix.example",
        "bad-x-middle.example",
        "198.51.100.2",
        "port.example",
        "intranet",
    ] {
        assert!(
            settings.select("https", host, 443).unwrap().is_some(),
            "{host}"
        );
    }
}

#[test]
fn accepts_proxy_hosts_as_names_and_addresses() {
    let settings = android(&[]);
    for (host, expected) in [
        ("proxy.example", "http://proxy.example:8080"),
        ("localhost", "http://localhost:8080"),
        ("127.0.0.1", "http://127.0.0.1:8080"),
        ("2001:db8::1", "http://[2001:db8::1]:8080"),
        ("[2001:db8::1]", "http://[2001:db8::1]:8080"),
    ] {
        settings.provide(Provided::http(host, 8080, "")).unwrap();
        let proxy = settings.select("wss", HOST, 443).unwrap().unwrap();
        assert_eq!(proxy.address().kind(), ProxyKind::Http);
        assert_eq!(proxy.url(), expected);
        assert!(proxy.credentials().is_none());
    }
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn localhost_proxy_is_used_and_open_connections_stay() {
    use std::time::{Duration, Instant};

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use crate::proxy::ConnectOptions;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut client, _) = listener.accept().await.unwrap();
        let request = b"CONNECT server.example:443 HTTP/1.1\r\nHost: server.example:443\r\n\r\n";
        let mut received = [0; 128];
        client
            .read_exact(&mut received[..request.len()])
            .await
            .unwrap();
        assert_eq!(&received[..request.len()], request);
        client.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
        let byte = client.read_u8().await.unwrap();
        client.write_u8(byte).await.unwrap();
    });
    let settings = android(&[]);
    settings
        .provide(Provided::http("localhost", address.port(), ""))
        .unwrap();
    let mut connection = ConnectOptions::new()
        .deadline(Instant::now() + Duration::from_secs(5))
        .connect_with_settings(settings.clone(), "https", HOST, 443)
        .await
        .unwrap();
    assert_eq!(connection.tcp_stream().peer_addr().unwrap(), address);
    settings.provide(Provided::None).unwrap();
    connection.write_u8(42).await.unwrap();
    assert_eq!(connection.read_u8().await.unwrap(), 42);
    server.await.unwrap();
}

#[test]
fn a_refused_setting_keeps_the_old_one() {
    let settings = android(&[]);
    let set = |host, port| settings.provide(Provided::http(host, port, ""));
    assert_eq!(
        set("", 80).unwrap_err().code(),
        ProxyErrorCode::InvalidSetting
    );
    assert!(!settings.setting_known());
    set("good.example", 8080).unwrap();

    for (host, port) in [
        ("", 80),
        (" ", 80),
        ("good.example", 0),
        ("http://user:password@bad.example", 80),
        ("bad.example:80", 80),
        ("[bad.example]", 80),
        ("[::1", 80),
        ("203.0.113.999", 80),
        ("bad..example", 80),
    ] {
        let error = set(host, port).unwrap_err();
        assert_eq!(
            error.code(),
            ProxyErrorCode::InvalidSetting,
            "{host}:{port}"
        );
        assert!(!error.to_string().contains("password"));
        let proxy = settings.select("https", HOST, 443).unwrap().unwrap();
        assert_eq!(proxy.url(), "http://good.example:8080");
    }
}

#[test]
fn always_direct_targets_and_no_proxy_stay_direct() {
    let settings = android(&[("NO_PROXY", "bypass.example")]);
    let check = || {
        for host in [
            "localhost",
            "127.0.0.1",
            "[::1]",
            "10.1.2.3",
            "169.254.1.2",
            "a.local",
            "bypass.example",
        ] {
            assert!(
                settings.select("https", host, 443).unwrap().is_none(),
                "{host}"
            );
        }
    };
    check();
    settings
        .provide(Provided::http("proxy.example", 8080, ""))
        .unwrap();
    check();
}

#[test]
fn environment_keeps_precedence_by_scheme() {
    let settings = android(&[("HTTP_PROXY", "http://env.example:8081")]);
    let status = settings.status();
    assert_eq!(
        shown(status.http),
        ("http://env.example:8081".into(), ProxySource::Variables)
    );
    assert_eq!(status.https, ProxySetting::NotProvided);
    let http = || settings.select("http", HOST, 80).unwrap().unwrap().url();
    assert_eq!(http(), "http://env.example:8081");
    settings
        .provide(Provided::http("proxy.example", 8080, HOST))
        .unwrap();
    assert_eq!(http(), "http://env.example:8081");
    assert!(settings.select("https", HOST, 443).unwrap().is_none());

    let settings = android(&[("ALL_PROXY", "http://all.example:8082")]);
    settings
        .provide(Provided::http("proxy.example", 8080, ""))
        .unwrap();
    for scheme in ["http", "https"] {
        let proxy = settings.select(scheme, HOST, 443).unwrap().unwrap();
        assert_eq!(proxy.url(), "http://all.example:8082");
    }
}

#[test]
fn provided_settings_do_not_change_native_selection() {
    let linux = Computer::without_settings(&[]);
    let mac = Computer::mac(|| MacSettings {
        https: mac_proxy("mac.example", 8081),
        ..MacSettings::default()
    });
    let windows = Computer::windows("win.example:8082", "");
    for (computer, expected) in [
        (linux, "direct"),
        (mac, "http://mac.example:8081"),
        (windows, "http://win.example:8082"),
    ] {
        let before = computer.settings.status();
        assert!(computer.settings.setting_known());
        computer
            .settings
            .provide(Provided::http("ignored.example", 8080, ""))
            .unwrap();
        assert_eq!(computer.https(HOST), expected);
        assert_eq!(computer.settings.status(), before);
    }
}

#[cfg(not(target_os = "android"))]
#[test]
fn this_platform_does_not_use_the_app_setting() {
    assert!(matches!(Settings::of_process().system, System::Native(_)));
    crate::proxy::provide(Provided::http("ignored.example", 8080, "")).unwrap();
    assert!(crate::proxy::setting_known());
}
