#![cfg(feature = "causes")]

use std::collections::BTreeSet;

use cortexkit_causes::{Cause, CauseList, Value, ValueType};
use cortexkit_tls::{causes, Fault, CAUSES_JSON};

#[test]
fn tls_causes_match_the_published_list_in_both_directions() {
    let list = causes::LIST.to_list();
    assert_eq!(list.to_json(), CAUSES_JSON);
    assert_eq!(CauseList::parse(CAUSES_JSON).unwrap(), list);
    for row in &list.causes {
        let [host] = row.values.as_slice() else {
            panic!("{} must declare exactly one value", row.code);
        };
        assert_eq!(host.name, "host");
        assert_eq!(host.value_type, ValueType::Name);
        assert!(host.optional);
    }

    let origin = "server.example";
    let proxy = "[2001:db8::1]:8080";
    let mut emitted = BTreeSet::new();
    for (cause, code, host) in [
        (
            Fault::Untrusted.cause(Some(origin)),
            "certificate_not_trusted",
            origin,
        ),
        (
            Fault::Expired.cause(Some(origin)),
            "certificate_expired",
            origin,
        ),
        (
            Fault::WrongHost.cause(Some(origin)),
            "certificate_wrong_address",
            origin,
        ),
        (
            Fault::ProxyUnreachable.cause(Some(proxy)),
            "proxy_unreachable",
            proxy,
        ),
        (
            Fault::ProxyRefused.cause(Some(proxy)),
            "proxy_refused",
            proxy,
        ),
        (
            Fault::ProxyWantsSignIn.cause(Some(proxy)),
            "proxy_needs_sign_in",
            proxy,
        ),
        (
            Fault::Other.cause(Some(origin)),
            "no_secure_connection",
            origin,
        ),
        (
            causes::proxy_not_usable(Some("proxy.example")),
            "proxy_not_usable",
            "proxy.example",
        ),
    ] {
        assert_eq!(
            cause,
            Cause::new(code, "connection")
                .with_module("cortexkit-tls")
                .with_value("host", Value::name(host))
        );
        list.allows(&cause).unwrap();
        assert!(emitted.insert(cause.code));
    }
    assert_eq!(
        emitted,
        list.causes.into_iter().map(|row| row.code).collect()
    );
}

#[test]
fn tls_causes_only_include_known_hosts_not_whole_settings() {
    let list = causes::LIST.to_list();
    let long = "a".repeat(401);
    for host in [
        None,
        Some(""),
        Some("host\n"),
        Some("name:password@proxy.example:8080"),
        Some("https://proxy.example:8080"),
        Some("proxy.example:8080/path"),
        Some("proxy.example:"),
        Some(&long),
    ] {
        for cause in [
            Fault::Expired.cause(host),
            Fault::ProxyRefused.cause(host),
            causes::proxy_not_usable(host),
        ] {
            assert!(cause.values.is_empty(), "{host:?}: {cause:?}");
            list.allows(&cause).unwrap();
        }
    }
    assert!(Fault::Expired
        .cause(Some("server.example:443"))
        .values
        .is_empty());
    assert!(Fault::ProxyRefused
        .cause(Some("proxy.example"))
        .values
        .is_empty());
    assert_eq!(
        Fault::Expired.cause(Some("2001:db8::")).values["host"],
        Value::name("2001:db8::")
    );
    assert_eq!(
        causes::proxy_not_usable(Some("proxy.example:8080")).values["host"],
        Value::name("proxy.example:8080")
    );
}
