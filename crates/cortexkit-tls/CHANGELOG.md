# Changelog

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
