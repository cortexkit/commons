# cortexkit-tls

> [!WARNING]
> **Alpha.** cortexkit-tls is in early development and is not yet released for general use.
> Breaking changes will happen between versions, including changes to its settings,
> stored data and interfaces. Pin an exact version if you depend on it.

Some antivirus programs and company networks open encrypted connections and close them again with a certificate of their own, which the administrator put on the computer's list. A program that knows only the built-in list of `webpki-roots` refuses every connection there; with this crate it also asks the computer's list, but only when it has to.

Add to `Cargo.toml`:

```toml
[dependencies]
cortexkit-tls = "0.1.0"
```

The crate brings no crypto provider. You pass the one that your program uses.

| Function | What it gives |
|---|---|
| `client_config(provider)` | Complete rustls settings: the provider's default protocol versions, no client certificate, no ALPN. |
| `verifier(provider)` | The certificate check alone, for your own settings. |
| `all_roots()` | Both lists as one, for libraries that only take a list. |
| `used_computer_list()` | Whether a connection of this process was accepted only because of the computer's list. |

## The rules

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

## Two warnings

**Only for ordinary connections to the internet.** Never use it for signatures, pinned servers or local connections. Whoever administers the computer can add to its list, and anything signed by an authority on it is accepted.

**`SSL_CERT_FILE` and `SSL_CERT_DIR` replace the system's list.** `rustls-native-certs` reads these variables, and if one of them is set, it doesn't ask the operating system. The built-in list isn't affected.
