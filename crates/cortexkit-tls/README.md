# cortexkit-tls

> [!WARNING]
> **Alpha.** cortexkit-tls is in early development and is not yet released for general use.
> Breaking changes will happen between versions, including changes to its settings,
> stored data and interfaces. Pin an exact version if you depend on it.

Some antivirus programs and company networks open encrypted connections and close them again with a certificate of their own, which the administrator put on the computer's list. A program that knows only the built-in list of `webpki-roots` refuses every connection there; with this crate it also asks the computer's list, but only when it has to.

Other company networks let programs reach the internet only through a proxy that stands in the computer's network settings. The module [`proxy`](#the-proxy-from-the-computers-network-settings) finds it and connects through it.

Add to `Cargo.toml`:

```toml
[dependencies]
cortexkit-tls = "0.1.4"
```

The crate brings no crypto provider. You pass the one that your program uses.

| Function | What it gives |
|---|---|
| `client_config(provider)` | Complete rustls settings: the provider's default protocol versions, no client certificate, no ALPN. |
| `verifier(provider)` | The certificate check alone, for your own settings. |
| `all_roots()` | Both lists as one, for libraries that only take a list. |
| `used_computer_list()` | Whether a connection of this process was accepted only because of the computer's list. |
| `fault(&error)` | [Whose fault](#whose-fault-it-was) a failed connection was: the certificate's or the proxy's. |

## The rules

On Android only the built-in certificate list counts: the system list isn't read.

- **The built-in list decides first.** If it accepts the certificate, the computer's list isn't read at all.
- **Only an unknown issuer leads to a second look.** Every other error is final: wrong name, expired, not yet valid, bad signature, bad encoding, wrong purpose. The computer's list has to pass the same full check. If it fails there for a more useful reason than an unknown issuer, you get that reason.
- **The computer's list is read when it's first needed, on a thread of its own, and for at most 3 seconds.** The operating system's certificate service can hang, so after the limit the connection is refused with `UnknownIssuer`. The reading goes on, and its result counts for the next connection. The 3 seconds count from the start of the reading: while it hangs, later connections are refused at once and don't wait again.
- **It's read again at most once a minute, and only after a refusal** because of an unknown issuer. So a certificate that's added later works without a restart. The minute counts from the end of the last reading. Connections that wait at the same time share one reading.
- **An error or an empty list never accepts anything.** A list with some damaged certificates uses the good ones. If a later reading ends with an error, what it did give is added to the earlier list and nothing is taken away. An empty list counts as an error, because macOS can give one when its certificate service can't be reached. Without an error the new list replaces the earlier one.
- **Signatures are checked by your crypto provider**, through rustls' own `WebPkiServerVerifier`.

The list, the time of the last reading and the answer of `used_computer_list()` belong to the whole process, however many checks you build.

A certificate that's taken off the computer's list counts until the next reading, and there is one only after a refusal. To make the removal count at once, restart the program.

The check is synchronous, as rustls demands. While the list is being read, it holds the thread that runs the handshake, for up to 3 seconds.

The first use of the computer's list is logged once per process with `tracing` at `info`, and the first reading that fails, comes back empty or incomplete, or takes too long at `warn`. Server names, certificates and paths are never logged.

## Use it

`provider` is your program's `Arc<CryptoProvider>`, for example `Arc::new(rustls::crypto::aws_lc_rs::default_provider())`.

`reqwest` 0.12, with one of its rustls features. It takes the settings as they are, so set `alpn_protocols` yourself if you want HTTP/2:

```rust
let config = cortexkit_tls::client_config(provider)?;
let client = reqwest::Client::builder().use_preconfigured_tls(config).build()?;
```

`tokio-tungstenite`:

```rust
let config = cortexkit_tls::client_config(provider)?;
let connector = Connector::Rustls(Arc::new(config));
let (socket, _) = connect_async_tls_with_config(url, None, false, Some(connector)).await?;
```

`async-nats`:

```rust
let config = cortexkit_tls::client_config(provider)?;
let options = async_nats::ConnectOptions::new().require_tls(true).tls_client_config(config);
let client = options.connect(url).await?;
```

`ureq` 3 takes a list only. The list is a snapshot, so this agent doesn't learn of a certificate that's added later:

```rust
let roots = cortexkit_tls::all_roots().iter().map(|der| Certificate::from_der(der).to_owned()).collect();
let tls = TlsConfig::builder().root_certs(RootCerts::Specific(Arc::new(roots))).build();
let agent = ureq::Agent::new_with_config(ureq::Agent::config_builder().tls_config(tls).build());
```

## Which built-in list

Both are Mozilla's list, from the same source. The check uses `webpki-roots`, which has trust anchors: name and key of each authority. `all_roots` has to give whole certificates and takes them from `webpki-root-certs`. A test compares the two, so that they're updated together; do the same in your lock file with `cargo update webpki-roots webpki-root-certs`.

`all_roots` leaves out the built-in authorities that may sign for some domains only (now one, for `.tr`), because a certificate can't carry that limit; if the computer's own list has such an authority, it's in the result.

## The proxy from the computer's network settings

| Function | What it gives |
|---|---|
| `proxy::for_target(scheme, host, port)` | The proxy for one connection, or none for a direct one. Check `setting_known()` first. |
| `proxy::provide(setting)` | Gives the app's proxy setting to the process. Only Android uses it. |
| `proxy::setting_known()` | True except on Android before the app first gives a valid setting. |
| `proxy::connect_over(stream, proxy, host, port)` | Asks the proxy for the connection on a blocking stream that you opened to it. Works over any `Read + Write`. |
| `proxy::connect(scheme, host, port)` | The open connection with Tokio, direct or through the proxy. TLS to the server is yours. Needs the feature `tokio`. |
| `proxy::ConnectOptions` | The same with a deadline, or through an `https://` proxy. Needs the feature `tokio`. |
| `proxy::status()` | What is set for HTTP and for HTTPS, without name and password: a proxy and where it comes from, nothing, only a script, unreadable, or not yet provided. |

There is one feature, `tokio`, and it's off by default. Without it nothing of Tokio is built, and only `connect`, `ConnectOptions` and their stream are missing:

```toml
cortexkit-tls = { version = "0.1.4", features = ["tokio"] }
```

### The rules

- **Variables first, each for its kind of connection.** The proxy is the one from the variable for this kind (`HTTP_PROXY` or `HTTPS_PROXY`), then the one from `ALL_PROXY`, then the one from macOS's or Windows's settings for this account or from the Android app. So with `HTTP_PROXY` alone, HTTPS still takes the computer's proxy. Upper case comes before lower case, and an empty variable counts as not set. `ws` counts as HTTP, every other scheme as HTTPS. On other systems there are only the variables.
- **The exceptions in a setting** count only for the proxies from there.
- **`NO_PROXY` always counts**, for proxies from variables, from the computer's settings, and from the app: names with everything below them (`corp.example`, `.corp.example`), only what's below (`*.corp.example`), addresses, ranges (`203.0.113.0/24`), each with a port if you like, and `*` for everything.
- **Always direct:** `localhost`, loopback, link-local and private addresses written as numbers, and `.local` names. A name is never resolved to find out where it leads. `100.64.0.0/10`, which some VPNs use, isn't among them; put it in `NO_PROXY`.
- **Ask for each new connection.** On macOS and Windows the settings are read again when the last reading is older than 30 seconds, on a thread of its own and for at most 3 seconds, which many connections wait for together and once. Without an answer the last known settings count, and without any the connection goes direct. On Android the new app setting counts at once for each new connection.
- **No way around the proxy.** If it fails, the connection fails. That also goes for a setting that can't be used, such as a SOCKS4 proxy or an address with a typing error.
- **Sign-in:** name and password from the address in a variable. Windows sign-in (NTLM, Kerberos) isn't supported and has an error code of its own. Name and password never stand in an error, a `Debug` output or a log line. Only `Proxy::url()` gives them.
- **Scripts that choose a proxy (PAC, automatic detection) aren't run.** A kind of connection that has nothing else goes direct, and `status()` says `OnlyScript` for it, even if the other kind has a proxy. Windows has the detection switched on out of the box, so `OnlyScript(Detection)` is normal there.

HTTP proxies (`CONNECT`) and SOCKS5 are supported, and the proxy resolves the names. A proxy that is itself reached over TLS (`https://`) needs a crypto provider, so only `ConnectOptions` with `proxy_tls` can use it; the others refuse it with a clear error. `ProxyError::code()` tells apart that the proxy didn't answer, wants a sign-in (407), refused with a status such as 403, and [the other cases](https://docs.rs/cortexkit-tls/latest/cortexkit_tls/proxy/enum.ProxyErrorCode.html). In every case nothing of yours was sent to the server, so you may repeat a request.

**If you start a program and hand it the proxy** in `ALL_PROXY` or `HTTPS_PROXY`, write the whole address with its scheme, and a SOCKS5 proxy as `socks5://host:port`. Node's `EnvHttpProxyAgent` ends the program when it reads `socks5h://` or an address without a scheme. With `socks5://` the proxy resolves the names there, too.

Don't use it for local services, pinned servers or links between devices.

### On Android

When the active network changes, give the setting from `LinkProperties.getHttpProxy()`
to `proxy::provide`. For a proxy, use `proxy::Provided::http(host, port, exceptions)`
with the exceptions joined by commas. With no proxy, use `proxy::Provided::None`.
An invalid host or a zero port returns an error and leaves the previous setting in
place. On macOS, Windows, Linux and other systems the call validates the input but has
no effect on connections.

An exception without `*` matches only that host. `*.example.com` matches names below
`example.com`, not `example.com` itself, and `10.*` matches hosts starting with `10.`.
Case and blanks around entries don't matter. A local HTTP proxy such as Android's
helper for proxy auto-configuration (PAC) scripts can be used; local targets still
go direct.

Before the first successful call, `proxy::connect` fails with `setting_not_provided`
when it would need the app's setting. Always-direct targets and the environment rules
still count. If you open connections using `for_target`, check `setting_known()` first
and don't start requests if it's false: `for_target` can't distinguish an unknown
setting from a direct route. A change doesn't close open connections.

### Use it

The examples using `for_target` assume `setting_known()` is already true.

`reqwest` 0.12, with its feature `socks` for SOCKS5 proxies. It asks for each new connection:

```rust
let proxy = reqwest::Proxy::custom(|url| {
    let proxy = cortexkit_tls::proxy::for_target(url.scheme(), url.host_str()?, url.port_or_known_default()?)?;
    Some(proxy.url())
});
let client = reqwest::Client::builder().proxy(proxy).build()?;
```

`tokio-tungstenite`, with the feature `tokio` here and `connector` from [above](#use-it):

```rust
let stream = cortexkit_tls::proxy::connect("wss", "server.example", 443).await?;
let (socket, _) = client_async_tls_with_config("wss://server.example/", stream, None, Some(connector)).await?;
```

With a deadline for everything together, and for `https://` proxies too:

```rust
let options = ConnectOptions::new()
    .deadline(Instant::now() + Duration::from_secs(20))
    .proxy_tls(provider);
let stream = options.connect("wss", "server.example", 443).await?;
```

`ureq` 3, with its feature `socks-proxy` for SOCKS5 proxies. An agent has one proxy for everything, so make one for each server, and a new one when the network may have changed:

```rust
let proxy = match cortexkit_tls::proxy::for_target("https", "server.example", 443) {
    Some(proxy) => Some(ureq::Proxy::new(&proxy.url())?),
    None => None, // Set it too, or ureq reads the variables itself.
};
let agent = ureq::Agent::new_with_config(ureq::Agent::config_builder().proxy(proxy).build());
```

`ureq` sends name and password as they stand in the address, so a password with characters that an address has to encode doesn't work there.

Your own blocking socket. The timeouts are important, because nothing else ends a read that hangs:

```rust
use cortexkit_tls::proxy::{self, ProxyError};

let stream = match proxy::for_target("https", host, 443) {
    None => TcpStream::connect((host, 443))?,
    Some(proxy) => {
        let mut stream = TcpStream::connect((proxy.address().host(), proxy.address().port()))
            .map_err(|error| ProxyError::not_reached(&proxy, error))?;
        stream.set_read_timeout(Some(Duration::from_secs(30)))?;
        stream.set_write_timeout(Some(Duration::from_secs(30)))?;
        proxy::connect_over(&mut stream, &proxy, host, 443)?;
        stream
    }
}; // Now start TLS on it.
```

## Whose fault it was

`fault(&error)` looks through an error and all of its sources, whether it comes from this crate, from `reqwest` or from another library:

| `Fault` | `as_str()` | What it means |
|---|---|---|
| `Untrusted` | `untrusted` | The server's certificate comes from an unknown authority, or it's refused for another reason than the next two. |
| `Expired` | `expired` | It has expired or isn't valid yet. |
| `WrongHost` | `wrong_host` | It's for another name. |
| `ProxyUnreachable` | `proxy_unreachable` | The proxy can't be reached, doesn't answer, or can't be trusted itself. |
| `ProxyRefused` | `proxy_refused` | The proxy doesn't connect to this server. |
| `ProxyWantsSignIn` | `proxy_wants_sign_in` | The proxy wants a sign-in that it didn't get, such as with the status 407. |
| `Other` | `other` | Something else, or the error doesn't say. |

The errors of rustls and of this crate are known by their types. What a proxy answers to `reqwest` is known only by the exact texts of the crate `hyper-util`, versions 0.1.20 to 0.1.22, because its errors for that aren't public. A test makes each of these texts with a real `reqwest` client, so an update that changes one is noticed here, and until then the answer is `Other`, never a wrong one.

For a sentence that names the proxy, such as "The proxy http://proxy.example:8080 from the environment variables refused the connection to this server.":

```rust
// `error` is from `reqwest`, `proxy` from `for_target`. `None` if it wasn't the proxy's fault.
if let Some(proxy_error) = ProxyError::from_fault(&proxy, fault(&error)) {
    println!("{proxy_error}");
}
```

Two limits with `reqwest`: a proxy whose answer makes no sense counts as `ProxyRefused`, and for an `http://` address a refusal of the proxy is an ordinary response with a status such as 407, not an error.

## Two warnings

**Only for ordinary connections to the internet.** Never use it for signatures, pinned servers or local connections. Whoever administers the computer can add to its list, and anything signed by an authority on it is accepted.

**`SSL_CERT_FILE` and `SSL_CERT_DIR` replace the system's list.** `rustls-native-certs` reads these variables, and if one of them is set, it doesn't ask the operating system. The built-in list isn't affected.
