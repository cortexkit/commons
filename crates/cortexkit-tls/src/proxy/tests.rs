//! The rules against variables and settings that each test makes up. No test here
//! reads or changes the environment or the settings of the computer that runs it.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Barrier, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use super::exceptions::Exceptions;
use super::system::{MacSettings, Reading, SystemProxies, SystemSettings, WindowsSettings};
use super::variables::Variables;
use super::{
    ProxyKind, ProxyScript, ProxySetting, ProxySource, ProxyStatus, Settings, System, Target,
};
use crate::tests::support::Log;

#[cfg(feature = "tokio")]
mod connecting;
#[cfg(feature = "tokio")]
mod dialing;
mod exchanging;
mod libraries;
mod provided;

/// Long enough that no reading of a test reaches it on a busy machine.
const NEVER_REACHED: Duration = Duration::from_secs(60);

/// One process on one computer, as far as the code under test can see.
struct Computer {
    settings: Settings,
    readings: Arc<AtomicUsize>,
    passed: Arc<Mutex<Duration>>,
    log: Log,
}

impl Computer {
    /// `read` gets the number of the reading, starting with 1.
    fn new(
        variables: &[(&str, &str)],
        limit: Duration,
        read: impl Fn(usize) -> Reading + Send + Sync + 'static,
    ) -> Self {
        let mut computer = Self::without_settings(variables);
        let (log, readings) = (computer.log.clone(), computer.readings.clone());
        let reader = move || {
            // The warnings come from the thread that reads.
            log.attach();
            read(readings.fetch_add(1, Ordering::SeqCst) + 1)
        };
        let (start, passed) = (Instant::now(), computer.passed.clone());
        let clock = move || start + *passed.lock().unwrap();
        computer.settings.system = System::Native(Some(SystemSettings::new(
            Box::new(reader),
            Box::new(clock),
            limit,
        )));
        computer
    }

    /// A system that has no proxy settings, such as Linux.
    fn without_settings(variables: &[(&str, &str)]) -> Self {
        let log = Log::default();
        log.attach();
        let variables: Vec<(String, String)> = variables
            .iter()
            .map(|(name, value)| ((*name).into(), (*value).into()))
            .collect();
        let variable = move |name: &str| {
            let (_, value) = variables.iter().find(|(known, _)| known == name)?;
            Some(value.clone())
        };
        Self {
            settings: Settings {
                variable: Box::new(variable),
                system: System::Native(None),
            },
            readings: Arc::default(),
            passed: Arc::default(),
            log,
        }
    }

    fn mac(settings: impl Fn() -> MacSettings + Send + Sync + 'static) -> Self {
        Self::new(&[], NEVER_REACHED, move |_| Ok(settings().into()))
    }

    fn windows(proxy: &'static str, exceptions: &'static str) -> Self {
        Self::new(&[], NEVER_REACHED, move |_| Ok(windows(proxy, exceptions)))
    }

    /// The proxy's address for `scheme://host:port`, or `direct`.
    fn way(&self, scheme: &str, host: &str, port: u16) -> String {
        match self.settings.for_target(scheme, host, port) {
            Some(proxy) => proxy.address().to_string(),
            None => "direct".into(),
        }
    }

    fn https(&self, host: &str) -> String {
        self.way("https", host, 443)
    }

    fn readings(&self) -> usize {
        self.readings.load(Ordering::SeqCst)
    }

    fn pass(&self, seconds: u64) {
        *self.passed.lock().unwrap() += Duration::from_secs(seconds);
    }

    fn wait_until_read(&self, readings: u64) {
        let System::Native(Some(system)) = &self.settings.system else {
            panic!("a system reader is required");
        };
        let start = Instant::now();
        while system.readings() < readings {
            assert!(start.elapsed() < NEVER_REACHED, "the reading never ended");
            thread::sleep(Duration::from_millis(5));
        }
    }
}

fn windows(proxy: &str, exceptions: &str) -> SystemProxies {
    WindowsSettings {
        proxy: proxy.into(),
        exceptions: exceptions.into(),
        ..WindowsSettings::default()
    }
    .into()
}

fn mac_proxy(host: &str, port: u16) -> Option<(String, Option<u16>)> {
    Some((host.into(), Some(port)))
}

/// Address and source of a proxy in the status.
#[track_caller]
fn shown(setting: ProxySetting) -> (String, ProxySource) {
    match setting {
        ProxySetting::Proxy { address, source } => (address.to_string(), source),
        other => panic!("no proxy: {other:?}"),
    }
}

/// The status of a computer without a proxy, where both kinds say the same.
fn both(setting: ProxySetting) -> ProxyStatus {
    ProxyStatus {
        http: setting.clone(),
        https: setting,
    }
}

// ---- Variables first, then the system.

#[test]
fn variables_count_in_all_spellings_and_in_their_order() {
    const ORDER: [(&str, &str); 4] = [
        ("HTTPS_PROXY", "http://a.example:1"),
        ("https_proxy", "http://b.example:2"),
        ("ALL_PROXY", "http://c.example:3"),
        ("all_proxy", "http://d.example:4"),
    ];
    for (at, (_, expected)) in ORDER.iter().enumerate() {
        let computer = Computer::without_settings(&ORDER[at..]);
        assert_eq!(computer.https("server.example"), *expected);
        assert_eq!(computer.way("wss", "server.example", 443), *expected);
    }

    const HTTP_ORDER: [(&str, &str); 4] = [
        ("HTTP_PROXY", "http://a.example:1"),
        ("http_proxy", "http://b.example:2"),
        ("ALL_PROXY", "http://c.example:3"),
        ("all_proxy", "http://d.example:4"),
    ];
    for (at, (_, expected)) in HTTP_ORDER.iter().enumerate() {
        let computer = Computer::without_settings(&HTTP_ORDER[at..]);
        assert_eq!(computer.way("http", "server.example", 80), *expected);
        assert_eq!(computer.way("WS", "server.example", 80), *expected);
    }

    // An empty variable is one that isn't set.
    let computer = Computer::without_settings(&[
        ("HTTPS_PROXY", ""),
        ("https_proxy", " "),
        ("ALL_PROXY", "http://c.example:3"),
    ]);
    assert_eq!(computer.https("server.example"), "http://c.example:3");
}

/// Going direct because of a variable for the other kind of connection would lead past
/// the computer's proxy.
#[test]
fn variable_replaces_the_computers_setting_only_for_its_kind() {
    const WEB: &str = "http://web.system.example:1";
    const SECURE: &str = "http://secure.system.example:2";
    const HTTP: (&str, &str) = ("HTTP_PROXY", "http://a.example:3");
    const HTTPS: (&str, &str) = ("https_proxy", "http://b.example:4");
    const ALL: (&str, &str) = ("ALL_PROXY", "http://c.example:5");

    for (variables, http, https) in [
        (&[][..], WEB, SECURE),
        (&[HTTP], HTTP.1, SECURE),
        (&[HTTPS], WEB, HTTPS.1),
        (&[HTTP, HTTPS], HTTP.1, HTTPS.1),
        (&[ALL], ALL.1, ALL.1),
        (&[HTTP, ALL], HTTP.1, ALL.1),
        (&[HTTPS, ALL], ALL.1, HTTPS.1),
        (&[HTTP, HTTPS, ALL], HTTP.1, HTTPS.1),
        (&[("HTTP_PROXY", ""), HTTPS], WEB, HTTPS.1),
    ] {
        let mut variables = variables.to_vec();
        variables.push(("NO_PROXY", "nowhere.example"));
        let computer = Computer::new(&variables, NEVER_REACHED, |_| {
            Ok(windows(
                "http=web.system.example:1;https=secure.system.example:2",
                "left-out.example",
            ))
        });
        let status = computer.settings.status();
        for (scheme, port, expected, setting) in [
            ("http", 80, http, status.http),
            ("https", 443, https, status.https),
        ] {
            let way = |host| computer.way(scheme, host, port);
            let is_system = expected == WEB || expected == SECURE;
            assert_eq!(way("server.example"), expected, "{scheme} {variables:?}");
            // The computer's exceptions are for its own proxies, `NO_PROXY` for all.
            let left_out = if is_system { "direct" } else { expected };
            assert_eq!(way("left-out.example"), left_out, "{scheme} {variables:?}");
            assert_eq!(way("nowhere.example"), "direct", "{scheme} {variables:?}");

            let source = if is_system {
                ProxySource::System
            } else {
                ProxySource::Variables
            };
            assert_eq!(shown(setting), (expected.to_owned(), source));
        }
        // Nobody waits for settings that don't count.
        let needs_system = http == WEB || https == SECURE;
        assert_eq!(
            computer.readings(),
            usize::from(needs_system),
            "{variables:?}"
        );
    }

    // The computer has none for the other kind either.
    let read = |_| Ok(windows("http=web.system.example:1", ""));
    let computer = Computer::new(&[HTTP], NEVER_REACHED, read);
    assert_eq!(computer.way("http", "server.example", 80), HTTP.1);
    assert_eq!(computer.readings(), 0);
    assert_eq!(computer.https("server.example"), "direct");
    assert_eq!(computer.settings.status().https, ProxySetting::NotSet);
}

#[test]
fn no_proxy_alone_adds_to_the_computers_exceptions() {
    let read = |_| Ok(windows("system.example:8080", "b.example"));
    let computer = Computer::new(&[("NO_PROXY", "a.example")], NEVER_REACHED, read);
    assert_eq!(computer.https("a.example"), "direct");
    assert_eq!(computer.https("b.example"), "direct");
    assert_eq!(computer.https("c.example"), "http://system.example:8080");

    let computer = Computer::new(&[("no_proxy", "*")], NEVER_REACHED, read);
    assert_eq!(computer.https("c.example"), "direct");
}

#[test]
fn no_proxy_knows_names_suffixes_addresses_ranges_ports_and_the_star() {
    for (list, inside, outside) in [
        // A name includes those below it, with and without a dot in front.
        ("corp.example", "corp.example", "notcorp.example"),
        ("corp.example", "a.b.corp.example", "corp.example.org"),
        (".corp.example", "corp.example", "notcorp.example"),
        (".corp.example", "a.corp.example", "example"),
        ("*.corp.example", "a.corp.example", "corp.example"),
        ("Corp.Example", "CORP.example", "other.example"),
        ("corp.example.", "corp.example", "other.example"),
        ("corp.example", "corp.example.", "other.example."),
        ("intranet", "intranet", "intranet.example"),
        // Addresses and ranges.
        ("203.0.113.5", "203.0.113.5", "203.0.113.50"),
        ("203.0.113.0/24", "203.0.113.77", "203.0.114.1"),
        ("203.0.113.128/25", "203.0.113.128", "203.0.113.127"),
        ("0.0.0.0/0", "203.0.113.5", "2001:db8::1"),
        ("2001:db8::1", "[2001:db8:0::1]", "2001:db8::2"),
        ("[2001:db8::1]", "2001:db8::1", "2001:db8::2"),
        ("2001:db8::/33", "2001:db8:7fff::1", "2001:db8:8000::1"),
        ("203.0.113.5", "::ffff:203.0.113.5", "::ffff:203.0.113.6"),
        // The end of an address isn't a domain.
        ("5,113.5", "a.5", "203.0.113.5"),
        // Several, with whatever stands between them.
        ("a.example, b.example", "b.example", "c.example"),
        ("a.example b.example", "b.example", "c.example"),
        (",,a.example,", "a.example", "c.example"),
    ] {
        let computer =
            Computer::without_settings(&[("ALL_PROXY", "p.example:1"), ("NO_PROXY", list)]);
        assert_eq!(computer.https(inside), "direct", "{list}: {inside}");
        assert_eq!(
            computer.https(outside),
            "http://p.example:1",
            "{list}: {outside}"
        );
    }

    for list in ["*", "a.example,*"] {
        let computer =
            Computer::without_settings(&[("ALL_PROXY", "p.example:1"), ("NO_PROXY", list)]);
        assert_eq!(computer.https("server.example"), "direct");
        assert_eq!(computer.https("203.0.113.5"), "direct");
    }

    for (list, host) in [
        ("server.example:8443", "server.example"),
        ("203.0.113.5:8443", "203.0.113.5"),
        ("[2001:db8::1]:8443", "2001:db8::1"),
    ] {
        let computer =
            Computer::without_settings(&[("ALL_PROXY", "p.example:1"), ("NO_PROXY", list)]);
        assert_eq!(computer.way("https", host, 8443), "direct", "{list}");
        assert_eq!(
            computer.way("https", host, 443),
            "http://p.example:1",
            "{list}"
        );
    }
}

#[test]
fn proxy_addresses_are_read_in_all_forms() {
    for (value, expected) in [
        ("p.example", "http://p.example:80"),
        ("p.example:3128", "http://p.example:3128"),
        ("http://p.example:3128/", "http://p.example:3128"),
        ("HTTP://p.example/ignored?x", "http://p.example:80"),
        ("https://p.example", "https://p.example:443"),
        ("socks5://p.example", "socks5://p.example:1080"),
        ("socks5h://p.example:9", "socks5://p.example:9"),
        ("socks://203.0.113.5:9", "socks5://203.0.113.5:9"),
        ("[2001:db8::1]:3128", "http://[2001:db8::1]:3128"),
        ("http://2001:db8::1", "http://[2001:db8::1]:80"),
        ("http://name:secret@p.example:3128", "http://p.example:3128"),
        (
            "http://name:sec@ret/@p.example:3128",
            "http://p.example:3128",
        ),
    ] {
        let computer = Computer::without_settings(&[("ALL_PROXY", value)]);
        assert_eq!(computer.https("server.example"), expected, "{value}");
    }
}

/// Rule 4 also for a setting that can't be used: a library that got it would ignore
/// it and connect directly.
#[test]
fn proxy_that_cant_be_used_is_not_a_direct_connection() {
    for (value, shown) in [
        (
            "socks4://p.example:9",
            "p.example:9 (of an unsupported kind)",
        ),
        ("gopher://p.example", "p.example (of an unsupported kind)"),
        (
            "http://p.example:port",
            "(an address that can't be understood)",
        ),
        (
            "http://p.example:0",
            "(an address that can't be understood)",
        ),
        ("name:secret", "(an address that can't be understood)"),
        (
            "http://203.0.113.999:8080",
            "(an address that can't be understood)",
        ),
        ("203.0.113:8080", "(an address that can't be understood)"),
        ("proxy.0x1f:8080", "(an address that can't be understood)"),
        ("http://", "(an address that can't be understood)"),
        (
            "http://p.example\r\nx:1",
            "(an address that can't be understood)",
        ),
    ] {
        let computer = Computer::without_settings(&[("ALL_PROXY", value)]);
        let proxy = computer.settings.for_target("https", "server.example", 443);
        let proxy = proxy.unwrap_or_else(|| panic!("{value:?} went direct"));
        assert_eq!(proxy.address().kind(), ProxyKind::Unsupported);
        assert_eq!(proxy.address().to_string(), shown);
        assert_eq!(proxy.url(), "http://unusable-proxy-setting.invalid:80");
    }
}

// ---- Always direct.

#[test]
fn this_computer_link_local_dot_local_and_private_addresses_go_direct() {
    let read = |_| Ok(windows("system.example:8080", ""));
    for computer in [
        Computer::without_settings(&[("ALL_PROXY", "p.example:1")]),
        Computer::new(&[], NEVER_REACHED, read),
    ] {
        for host in [
            "localhost",
            "LOCALHOST.",
            "app.localhost",
            "127.0.0.1",
            "127.9.9.9",
            "::1",
            "[::1]",
            "::ffff:127.0.0.1",
            "0.0.0.0",
            "169.254.1.1",
            "fe80::1",
            "[fe80::1%en0]",
            "printer.local",
            "Printer.Local.",
            "10.1.2.3",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.20",
            "fd00::20",
        ] {
            assert_eq!(computer.https(host), "direct", "{host}");
        }
        assert_eq!(computer.readings(), 0);

        for host in [
            "172.32.0.1",
            "11.0.0.1",
            "local",
            "notlocalhost",
            "localhost.example",
            "2001:db8::1",
            // Names stay names, wherever they lead.
            "10.0.0.1.example",
        ] {
            assert_ne!(computer.https(host), "direct", "{host}");
        }
    }
}

// ---- The exceptions of macOS and Windows.

/// What macOS 27 itself answered for these lists and hosts, through
/// `CFNetworkCopyProxiesForURL` with made-up settings.
#[test]
fn exceptions_of_macos_leave_out_what_macos_leaves_out() {
    for (exception, host, is_direct) in [
        ("example.com", "example.com", true),
        ("example.com", "EXAMPLE.com", true),
        ("example.com", "example.com.", true),
        ("example.com", "a.example.com", false),
        ("example.com", "notexample.com", false),
        (".example.com", "a.example.com", true),
        (".example.com", "example.com", false),
        ("*.example.com", "a.example.com", true),
        ("*.example.com", "a.b.example.com", true),
        ("*.example.com", "example.com", false),
        ("*.EXAMPLE.com", "a.example.com", true),
        ("example.*", "example.com", true),
        ("intranet", "intranet", true),
        ("intranet", "a.intranet", false),
        ("intranet", "intranet.example.com", false),
        ("com", "example.com", false),
        ("203.0/16", "203.0.113.5", true),
        ("203.0/16", "203.1.113.5", false),
        ("203.0.113.0/24", "203.0.113.5", true),
        ("203.0.113.0/24", "203.0.114.5", false),
        ("203.0.113.5", "203.0.113.5", true),
        ("203.0.113.5", "203.0.113.50", false),
        ("203.0.113.*", "203.0.113.5", true),
        ("203.0.113.*", "203.0.114.5", false),
        ("203.0.113", "203.0.113.5", false),
        ("2001:db8::1", "[2001:db8::1]", true),
    ] {
        let computer = Computer::mac(move || MacSettings {
            https: mac_proxy("p.example", 8080),
            // The first two stand there on every Mac.
            exceptions: vec!["*.local".into(), "169.254/16".into(), exception.into()],
            ..MacSettings::default()
        });
        let expected = if is_direct {
            "direct"
        } else {
            "http://p.example:8080"
        };
        assert_eq!(computer.https(host), expected, "{exception}: {host}");
    }
}

#[test]
fn macos_can_leave_out_simple_names() {
    let settings = |exclude_simple_names| {
        Computer::mac(move || MacSettings {
            https: mac_proxy("p.example", 8080),
            exclude_simple_names,
            ..MacSettings::default()
        })
    };
    let computer = settings(true);
    assert_eq!(computer.https("intranet"), "direct");
    for host in ["intranet.example", "203.0.113.5", "[2001:db8::1]"] {
        assert_eq!(computer.https(host), "http://p.example:8080", "{host}");
    }
    assert_eq!(settings(false).https("intranet"), "http://p.example:8080");
}

#[test]
fn exceptions_of_windows_are_known_in_all_forms() {
    for (list, inside, outside) in [
        ("<local>", "intranet", "intranet.example"),
        ("<LOCAL>", "intranet", "203.0.113.5"),
        ("<local>", "intranet", "2001:db8::1"),
        ("*.corp.example;<local>", "a.corp.example", "corp.example"),
        ("*.corp.example; <local>", "intranet", "server.example"),
        ("*.corp.example <local>", "intranet", "server.example"),
        ("corp.example", "corp.example", "a.corp.example"),
        ("*corp.example", "notcorp.example", "corp.example.org"),
        (
            "web*.corp.example",
            "web12.corp.example",
            "db1.corp.example",
        ),
        ("*.eu.*.example", "a.eu.corp.example", "eu.example"),
        ("203.0.113.*", "203.0.113.5", "203.0.11.3"),
        ("203.*.5", "203.0.113.5", "203.0.113.6"),
        ("203.0.113.0/24", "203.0.113.5", "203.0.114.5"),
        ("[2001:db8::1]", "2001:db8::1", "2001:db8::2"),
        ("*", "server.example", "localhost.example."),
        ("<-loopback>;a.example", "a.example", "b.example"),
    ] {
        let computer = Computer::windows("p.example:8080", list);
        assert_eq!(computer.https(inside), "direct", "{list}: {inside}");
        let expected = if list == "*" {
            "direct"
        } else {
            "http://p.example:8080"
        };
        assert_eq!(computer.https(outside), expected, "{list}: {outside}");
    }

    let computer = Computer::windows(
        "p.example:8080",
        "https://a.example;http://b.example/;c.example:8443;https://*.d.example:444",
    );
    for (scheme, host, port, is_direct) in [
        ("https", "a.example", 443, true),
        ("http", "a.example", 80, false),
        ("http", "b.example", 80, true),
        ("https", "b.example", 443, false),
        ("https", "c.example", 8443, true),
        ("https", "c.example", 443, false),
        ("wss", "x.d.example", 444, true),
        ("https", "x.d.example", 443, false),
    ] {
        let expected = if is_direct {
            "direct"
        } else {
            "http://p.example:8080"
        };
        assert_eq!(
            computer.way(scheme, host, port),
            expected,
            "{scheme} {host} {port}"
        );
    }
    // `<-loopback>` asks Windows to use the proxy for this computer too.
    let computer = Computer::windows("p.example:8080", "<-loopback>");
    assert_eq!(computer.https("localhost"), "direct");
}

#[test]
fn one_star_never_uses_the_same_characters_twice() {
    for (pattern, name, fits) in [
        ("a*a", "a", false),
        ("a*a", "aa", true),
        ("*ab*b", "ab", false),
        ("*ab*b", "abb", true),
        ("*.*", "a.b", true),
        ("**", "a", true),
    ] {
        let target = Target::new("https", name, 443);
        assert_eq!(
            Exceptions::from_system(pattern).contain(&target),
            fits,
            "{pattern} {name}"
        );
    }
}

// ---- One proxy for each scheme.

#[test]
fn macos_has_a_proxy_for_each_scheme_and_socks_for_the_rest() {
    let both = Computer::mac(|| MacSettings {
        http: mac_proxy("web.example", 8081),
        https: Some(("secure.example".into(), None)),
        socks: mac_proxy("socks.example", 1081),
        ..MacSettings::default()
    });
    assert_eq!(
        both.way("http", "server.example", 80),
        "http://web.example:8081"
    );
    // A proxy for HTTPS is itself asked over HTTP.
    assert_eq!(both.https("server.example"), "http://secure.example:80");

    let socks = Computer::mac(|| MacSettings {
        http: mac_proxy("web.example", 8081),
        socks: mac_proxy("2001:db8::9", 1081),
        ..MacSettings::default()
    });
    assert_eq!(socks.https("server.example"), "socks5://[2001:db8::9]:1081");

    let web_only = Computer::mac(|| MacSettings {
        http: mac_proxy("web.example", 8081),
        ..MacSettings::default()
    });
    assert_eq!(web_only.https("server.example"), "direct");
}

#[test]
fn windows_has_one_proxy_for_all_or_one_for_each_scheme() {
    for (proxy, http, https) in [
        (
            "p.example:8080",
            "http://p.example:8080",
            "http://p.example:8080",
        ),
        (
            "http://p.example:8080",
            "http://p.example:8080",
            "http://p.example:8080",
        ),
        ("p.example", "http://p.example:80", "http://p.example:80"),
        (
            "http=a.example:1;https=b.example:2;ftp=c.example:3;socks=d.example:4",
            "http://a.example:1",
            "http://b.example:2",
        ),
        (
            "HTTP=a.example:1 socks=d.example",
            "http://a.example:1",
            "socks5://d.example:1080",
        ),
        ("http=a.example:1", "http://a.example:1", "direct"),
        ("https=http://b.example:2", "direct", "http://b.example:2"),
        ("ftp=c.example:3", "direct", "direct"),
        (
            "[2001:db8::9]:8080",
            "http://[2001:db8::9]:8080",
            "http://[2001:db8::9]:8080",
        ),
        ("", "direct", "direct"),
    ] {
        let computer = Computer::windows(proxy, "");
        assert_eq!(computer.way("http", "server.example", 80), http, "{proxy}");
        assert_eq!(computer.https("server.example"), https, "{proxy}");
    }
}

// ---- When the settings are read.

#[test]
fn laptop_that_changes_networks_gets_the_new_settings_after_30_seconds() {
    let computer = Computer::new(&[], NEVER_REACHED, |reading| match reading {
        1 => Ok(windows("office.example:8080", "")),
        2 => Ok(windows("", "")),
        _ => Ok(windows("hotel.example:8080", "")),
    });
    assert_eq!(
        computer.https("server.example"),
        "http://office.example:8080"
    );
    computer.pass(30);
    assert_eq!(
        computer.https("server.example"),
        "http://office.example:8080"
    );
    assert_eq!(computer.readings(), 1);
    // Older than that, and the first connection already takes the new way.
    computer.pass(1);
    assert_eq!(computer.https("server.example"), "direct");
    computer.pass(31);
    assert_eq!(
        computer.https("server.example"),
        "http://hotel.example:8080"
    );
    assert_eq!(computer.readings(), 3);
}

#[test]
fn settings_that_nobody_answers_hold_up_many_connections_once() {
    const LIMIT: Duration = Duration::from_secs(1);
    let (release, released) = mpsc::channel::<()>();
    let released = Mutex::new(released);
    let computer = Computer::new(&[], LIMIT, move |_| {
        let _ = released.lock().unwrap().recv();
        Ok(windows("p.example:8080", ""))
    });

    let start = Instant::now();
    let together = Barrier::new(10);
    thread::scope(|scope| {
        for _ in 0..10 {
            scope.spawn(|| {
                computer.log.attach();
                together.wait();
                assert_eq!(computer.https("server.example"), "direct");
            });
        }
    });
    let first = start.elapsed();
    assert!(first >= LIMIT, "{first:?}");
    assert!(first < LIMIT * 5, "{first:?}");

    // The limit is over for this reading, so later connections don't wait again, and
    // hours don't start a second one while it runs.
    let start = Instant::now();
    computer.pass(7200);
    assert_eq!(computer.https("server.example"), "direct");
    assert_eq!(computer.settings.status(), both(ProxySetting::Unreadable));
    assert!(start.elapsed() < LIMIT, "{:?}", start.elapsed());
    assert_eq!(computer.readings(), 1);

    // The late answer still counts.
    release.send(()).unwrap();
    computer.wait_until_read(1);
    assert_eq!(computer.https("server.example"), "http://p.example:8080");
    assert_eq!(computer.readings(), 1);
    assert_eq!(
        computer.log.lines(),
        ["WARN This computer's proxy settings couldn't be read: they didn't answer in time"]
    );
}

#[test]
fn limit_of_the_process_is_3_seconds() {
    // Settings that hang, with everything else as in a real process.
    let settings = SystemSettings::new(
        Box::new(|| loop {
            thread::park();
        }),
        Box::new(Instant::now),
        super::system::LIMIT,
    );
    let start = Instant::now();
    assert!(settings.current().is_none());
    let waited = start.elapsed();
    assert!(waited >= Duration::from_secs(3), "{waited:?}");
    assert!(waited < Duration::from_secs(10), "{waited:?}");
}

#[test]
fn last_known_settings_count_when_a_later_reading_fails_or_hangs() {
    const LIMIT: Duration = Duration::from_millis(300);
    let (_keep, released) = mpsc::channel::<()>();
    let released = Mutex::new(released);
    let computer = Computer::new(&[], LIMIT, move |reading| match reading {
        1 => Ok(windows("p.example:8080", "")),
        2 => Err("the service is gone".into()),
        3 => panic!("the test wants it"),
        _ => {
            let _ = released.lock().unwrap().recv();
            Err("the test is over".into())
        }
    });
    for reading in 1..=4 {
        assert_eq!(computer.https("server.example"), "http://p.example:8080");
        assert_eq!(computer.readings(), reading);
        computer.pass(31);
    }
    assert_eq!(
        shown(computer.settings.status().https),
        ("http://p.example:8080".into(), ProxySource::System)
    );
    assert_eq!(
        computer.log.lines(),
        ["WARN This computer's proxy settings couldn't be read: the service is gone"]
    );
}

#[test]
fn settings_that_were_never_readable_mean_direct() {
    let computer = Computer::new(&[], NEVER_REACHED, |_| Err("no service".into()));
    assert_eq!(computer.https("server.example"), "direct");
    assert_eq!(computer.settings.status(), both(ProxySetting::Unreadable));
    // An error isn't tried again for each connection either.
    assert_eq!(computer.readings(), 1);
}

// ---- Scripts, and what `status` says.

#[test]
fn script_alone_means_direct_and_status_says_so() {
    for (address, detection, script) in [
        (true, false, ProxyScript::Address),
        (false, true, ProxyScript::Detection),
        (true, true, ProxyScript::Address),
    ] {
        let mac = Computer::mac(move || MacSettings {
            script_address: address,
            script_detection: detection,
            ..MacSettings::default()
        });
        let windows = Computer::new(&[], NEVER_REACHED, move |_| {
            Ok(WindowsSettings {
                script_address: address,
                script_detection: detection,
                ..WindowsSettings::default()
            }
            .into())
        });
        for computer in [mac, windows] {
            assert_eq!(computer.https("server.example"), "direct");
            assert_eq!(
                computer.settings.status(),
                both(ProxySetting::OnlyScript(script))
            );
        }
    }

    // Beside a script a proxy still counts, from wherever it is. The other kind of
    // connection goes direct, so its script stays visible.
    let script = |proxy: Option<(String, Option<u16>)>, variables: &[(&str, &str)]| {
        Computer::new(variables, NEVER_REACHED, move |_| {
            Ok(MacSettings {
                https: proxy.clone(),
                script_address: true,
                ..MacSettings::default()
            }
            .into())
        })
    };
    for (computer, source) in [
        (
            script(mac_proxy("p.example", 8080), &[]),
            ProxySource::System,
        ),
        (
            script(None, &[("HTTPS_PROXY", "p.example:8080")]),
            ProxySource::Variables,
        ),
    ] {
        assert_eq!(computer.https("server.example"), "http://p.example:8080");
        assert_eq!(computer.way("http", "server.example", 80), "direct");
        let status = computer.settings.status();
        assert_eq!(
            shown(status.https),
            ("http://p.example:8080".into(), source)
        );
        assert_eq!(status.http, ProxySetting::OnlyScript(ProxyScript::Address));
    }
}

#[test]
fn status_tells_what_is_set_when_there_is_no_proxy_for_a_kind() {
    let not_set = both(ProxySetting::NotSet);
    let computer = Computer::without_settings(&[("NO_PROXY", "a.example")]);
    assert_eq!(computer.settings.status(), not_set);
    let computer = Computer::windows("", "a.example");
    assert_eq!(computer.settings.status(), not_set);

    // A system without such settings.
    let computer = Computer::without_settings(&[("HTTP_PROXY", "socks5://a.example")]);
    let status = computer.settings.status();
    assert_eq!(
        shown(status.http),
        ("socks5://a.example:1080".into(), ProxySource::Variables)
    );
    assert_eq!(status.https, ProxySetting::NotSet);

    // Settings that can't be read concern only the kind without a variable.
    let variables = [("HTTP_PROXY", "a.example:1")];
    let computer = Computer::new(&variables, NEVER_REACHED, |_| Err("no service".into()));
    let status = computer.settings.status();
    assert_eq!(
        shown(status.http),
        ("http://a.example:1".into(), ProxySource::Variables)
    );
    assert_eq!(status.https, ProxySetting::Unreadable);
}

// ---- Name and password. `ProxyError` and `ProxyStream` have theirs in `exchanging`
// and `connecting`.

/// Names of all addresses here, so that a leak shows wherever it comes from.
#[track_caller]
fn assert_hidden(text: &str) {
    assert!(!text.contains("some") && !text.contains("cret"), "{text}");
}

#[test]
fn proxy_shows_name_and_password_only_in_its_url() {
    let computer = Computer::without_settings(&[
        ("HTTPS_PROXY", "http://some%40one:se%3Acret!@p.example:3128"),
        ("HTTP_PROXY", "socks5://someone@p.example"),
    ]);
    let proxy = computer
        .settings
        .for_target("https", "server.example", 443)
        .unwrap();
    assert_eq!(proxy.source(), ProxySource::Variables);
    assert_eq!(proxy.url(), "http://some%40one:se%3Acret!@p.example:3128");
    assert_hidden(&format!("{proxy:?} {proxy:#?}"));
    let proxy = computer
        .settings
        .for_target("http", "server.example", 80)
        .unwrap();
    assert_eq!(proxy.url(), "socks5h://someone@p.example:1080");

    // The computer's settings don't hold one. If somebody wrote it there, it isn't sent.
    let computer = Computer::windows("http://someone:secret@p.example:3128", "");
    let proxy = computer
        .settings
        .for_target("https", "server.example", 443)
        .unwrap();
    assert_eq!(proxy.source(), ProxySource::System);
    assert_eq!(proxy.url(), "http://p.example:3128");
}

#[test]
fn proxy_address_never_has_name_and_password() {
    for value in [
        "http://someone:secret@p.example:3128",
        "someone:secret@p.example",
        "socks4://someone:secret@p.example",
        "gopher://someone:se/cret@p.example:port",
        "http:/someone:secret@p.example",
        "http://someone:se@cret@p.example",
        "someone:secret",
    ] {
        let computer = Computer::without_settings(&[("ALL_PROXY", value)]);
        let proxy = computer
            .settings
            .for_target("https", "server.example", 443)
            .unwrap();
        let address = proxy.address();
        assert_hidden(&format!("{address} {address:?} {}", address.host()));
        assert_hidden(&format!("{proxy:?}"));
    }
}

#[test]
fn status_never_has_name_and_password() {
    let value = "http://someone:secret@p.example:3128";
    let variables = Computer::without_settings(&[("ALL_PROXY", value)]);
    let system = Computer::windows("http://someone:secret@p.example:3128", "");
    for computer in [variables, system] {
        let status = computer.settings.status();
        let text = format!("{status:?}");
        assert!(text.contains("p.example"), "{text}");
        assert_hidden(&text);
    }
}

#[test]
fn inner_types_and_the_log_never_have_name_and_password() {
    let value = "http://someone:secret@p.example:3128";
    let variables = Variables::read(&|_| Some(value.into()));
    assert_hidden(&format!("{:?}", variables.proxies));
    assert_hidden(&format!("{:?}", windows(value, "")));

    let computer = Computer::new(&[], NEVER_REACHED, move |reading| match reading {
        1 => Ok(windows(value, "")),
        _ => Err("no service".into()),
    });
    let _ = computer.https("server.example");
    computer.pass(31);
    let _ = computer.https("server.example");
    let lines = computer.log.lines();
    assert_eq!(lines.len(), 1);
    assert_hidden(&lines[0]);
}
