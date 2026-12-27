# Changelog

## 0.1.5

- **For callers:** the optional `causes` feature gives `Fault::cause` and the
  published certificate and proxy cause list. Existing fault codes and error
  messages are unchanged.

## 0.1.4

- On Android the app gives the current network's proxy to `proxy::provide`. Until
  it does, `proxy::connect` won't go direct if the app's setting is needed. A new
  setting counts for the next connection. On other systems the app's setting is
  ignored.
- On Android only the built-in certificate list counts. The computer's list isn't
  read.

## 0.1.3

- `ProxyError::from_fault` gives a program that connects through `reqwest` or another
  library the same sentences about its proxy as `proxy::connect`.

## 0.1.2

- `proxy::connect` and `ConnectOptions` no longer wait 10 seconds for an address that
  doesn't answer. After 250 ms they try the next one beside it, IPv6 and IPv4 in turns,
  and take the first that opens. Before, a network that loses IPv6 packets made every
  connection wait for each IPv6 address of the server in turn.
- A proxy address such as `http://203.0.113.999:8080` counts as a setting that can't be
  used, and connections fail. Before, `for_target` took it for a name, `reqwest`
  couldn't read it and connected without the proxy.
- README: how to hand a SOCKS5 proxy to a Node program.

## 0.1.1

- New module `proxy` for networks where programs reach the internet only through a
  proxy. `for_target` finds the one for a connection in the variables or in the
  settings of macOS and Windows, `connect_over` asks it for the connection on a
  blocking stream, and `status` says what is set for HTTP and for HTTPS and where,
  without name and password.
- New feature `tokio`, off by default: `proxy::connect` opens the connection too.
  `proxy::ConnectOptions` adds a deadline and `https://` proxies.
- New function `fault`: whether an error of this crate, of `reqwest` or of another
  library was the certificate's fault or the proxy's.
- Nothing that was there before has changed.

## 0.1.0

- First version: `client_config`, `verifier`, `all_roots` and
  `used_computer_list`. The built-in list decides first; the computer's list is
  read only when the built-in one doesn't know the issuer.
