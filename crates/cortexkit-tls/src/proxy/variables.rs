//! The environment variables that name a proxy.

use super::exceptions::Exceptions;
use super::{Proxies, Proxy, ProxyKind, ProxySource};

pub(super) struct Variables {
    /// A kind of connection that has none here takes the one of the computer's settings.
    pub(super) proxies: Proxies,
    /// `NO_PROXY`. It counts for the computer's settings too, so that somebody can
    /// leave out a server, or with `*` all of them, without naming a proxy.
    pub(super) exceptions: Exceptions,
}

impl Variables {
    /// An empty variable counts as not set. Upper case comes before lower case, and
    /// the variable for one kind of connection before the one for all.
    pub(super) fn read(variable: &dyn Fn(&str) -> Option<String>) -> Self {
        let first = |names: &[&str]| {
            names
                .iter()
                .filter_map(|name| variable(name))
                .find(|value| !value.trim().is_empty())
        };
        let proxy =
            |names: &[&str]| Proxy::parse(&first(names)?, ProxyKind::Http, ProxySource::Variables);
        Self {
            proxies: Proxies {
                http: proxy(&["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"]),
                https: proxy(&["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"]),
            },
            exceptions: Exceptions::from_variable(
                &first(&["NO_PROXY", "no_proxy"]).unwrap_or_default(),
            ),
        }
    }
}
