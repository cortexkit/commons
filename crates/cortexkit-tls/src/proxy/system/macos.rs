//! Reads the proxy settings of macOS from its configuration service.

use system_configuration::core_foundation::array::CFArray;
use system_configuration::core_foundation::base::{CFType, TCFType};
use system_configuration::core_foundation::dictionary::CFDictionary;
use system_configuration::core_foundation::number::CFNumber;
use system_configuration::core_foundation::string::CFString;
use system_configuration::dynamic_store::SCDynamicStoreBuilder;

use super::{MacSettings, Reading};

type Dictionary = CFDictionary<CFString, CFType>;

pub(super) fn read() -> Reading {
    let store = SCDynamicStoreBuilder::new("cortexkit-tls")
        .build()
        .ok_or("the configuration service can't be reached")?;
    let settings = store
        .get_proxies()
        .ok_or("the configuration service gave none")?;
    Ok(from_dictionary(&settings).into())
}

/// The keys are those of `SCSchemaDefinitions.h`.
fn from_dictionary(settings: &Dictionary) -> MacSettings {
    let proxy = |kind: &str| {
        if !is_on(settings, &format!("{kind}Enable")) {
            return None;
        }
        let host = value(settings, &format!("{kind}Proxy"))?
            .downcast::<CFString>()?
            .to_string();
        let port = number(settings, &format!("{kind}Port")).and_then(|port| port.try_into().ok());
        Some((host, port.filter(|port| *port != 0)))
    };
    MacSettings {
        http: proxy("HTTP"),
        https: proxy("HTTPS"),
        socks: proxy("SOCKS"),
        exceptions: value(settings, "ExceptionsList")
            .and_then(|list| list.downcast::<CFArray>())
            .map(|list| texts(&list))
            .unwrap_or_default(),
        exclude_simple_names: is_on(settings, "ExcludeSimpleHostnames"),
        script_address: is_on(settings, "ProxyAutoConfigEnable"),
        script_detection: is_on(settings, "ProxyAutoDiscoveryEnable"),
    }
}

fn value(settings: &Dictionary, key: &str) -> Option<CFType> {
    settings.find(CFString::new(key)).map(|value| value.clone())
}

fn number(settings: &Dictionary, key: &str) -> Option<i64> {
    value(settings, key)?.downcast::<CFNumber>()?.to_i64()
}

fn is_on(settings: &Dictionary, key: &str) -> bool {
    number(settings, key).is_some_and(|number| number != 0)
}

/// The texts of the list; anything else in it is left out.
#[allow(unsafe_code)]
fn texts(list: &CFArray) -> Vec<String> {
    list.iter()
        .filter_map(|item| {
            // SAFETY: the values of a system dictionary are Core Foundation objects,
            // and so are the items of a list in it. `list` keeps the item alive while
            // this takes a reference of its own.
            let item = unsafe { CFType::wrap_under_get_rule(*item) };
            Some(item.downcast::<CFString>()?.to_string())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dictionary(entries: &[(&str, CFType)]) -> Dictionary {
        let entries: Vec<_> = entries
            .iter()
            .map(|(key, value)| (CFString::new(key), value.clone()))
            .collect();
        CFDictionary::from_CFType_pairs(&entries)
    }

    fn text(text: &str) -> CFType {
        CFString::new(text).as_CFType()
    }

    fn number(number: i32) -> CFType {
        CFNumber::from(number).as_CFType()
    }

    #[test]
    fn dictionary_of_macos_is_read_with_all_its_parts() {
        let exceptions =
            CFArray::from_CFTypes(&[text("*.corp.example"), number(7), text("169.254/16")]);
        let settings = from_dictionary(&dictionary(&[
            ("HTTPEnable", number(1)),
            ("HTTPProxy", text("web.example")),
            ("HTTPSEnable", number(1)),
            ("HTTPSProxy", text("secure.example")),
            ("HTTPSPort", number(8443)),
            // Switched off, but macOS keeps the address.
            ("SOCKSEnable", number(0)),
            ("SOCKSProxy", text("socks.example")),
            ("SOCKSPort", number(1080)),
            ("ExceptionsList", exceptions.into_untyped().as_CFType()),
            ("ExcludeSimpleHostnames", number(1)),
            ("ProxyAutoConfigEnable", number(1)),
            ("ProxyAutoDiscoveryEnable", number(1)),
            ("FTPPassive", number(1)),
        ]));
        assert_eq!(
            settings,
            MacSettings {
                http: Some(("web.example".into(), None)),
                https: Some(("secure.example".into(), Some(8443))),
                socks: None,
                exceptions: vec!["*.corp.example".into(), "169.254/16".into()],
                exclude_simple_names: true,
                script_address: true,
                script_detection: true,
            }
        );
        assert_eq!(from_dictionary(&dictionary(&[])), MacSettings::default());
    }
}
