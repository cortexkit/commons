# Changelog

## 0.1.0

- First version: verify a signed list of public keys against a root key supplied
  by the caller, refuse older and contradicting lists, and look up which key may
  sign what. The optional `file-store` feature keeps the accepted list in
  owner-only files that several programs on one computer can share.
