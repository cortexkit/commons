# Changelog

## 0.7.6

- Add `HubLogin` for modules that want to open and close their own hub
  connections. It shares and renews the hub credential without opening a NATS
  connection itself.

## 0.7.5

- Add `BucketPosition::is_in_same_bucket`, for a decision that rests on several keys of a hub bucket.

## 0.7.4

- `BucketItem::CaughtUp` never comes before an entry that the bucket already had when the watch was
  opened. This could happen, in module buckets and in the hub's, when the server sent the bucket's
  last entries before it confirmed the watch. A program that takes a missing key as deleted could
  then drop entries that exist.

## 0.7.3

- A bucket watch notices a change that got lost on its way within five seconds.
  This can happen when a computer's own message bus restarts and reconnects to
  the hub. Before, the watch learned of the loss only from the next change to the
  bucket or from the next credential renewal, minutes later. A log line now says
  when a watch lost a delivery.

## 0.7.2

- Add `HubBucket::read`, which returns a key's value together with a
  `BucketPosition`, and `update_at`, `create_at` and `delete_at`, which write only
  if the key is still as that position saw it. A position names the hub, the
  creation of the bucket and the key's revision, also for a key that was absent.
  Before, a module could replace a value it had never read, because `update`
  compares only a revision number, and those numbers start again when a bucket is
  deleted and recreated and are unrelated on another hub.
- `Error::BucketReplaced` means the bucket is not the one that was read: read
  again and decide again. A changed key is still `Error::WrongLastRevision`.
- `Error::WriteOutcomeUnknown` means the reply to one of these writes was lost.
  The value may or may not be stored, and the client does not repeat the write.
- `Error::NoBucketIdentity` means the bucket can't be told apart from another one
  with the same name: ck-bus is too old to name the hub, or the bucket is a mirror.
- If the network connection drops while one of these writes is in flight, the hub
  client opens a new connection instead of resuming the old one, so the write
  can't reach another hub. Calls waiting on the old connection fail, and
  `connection_changes()` reports the replacement.
- `get`, `create`, `create_or_same` and `update` work as before. Their
  documentation now says what they don't protect against.

## 0.7.1

- A hub permission refusal logs at WARN with its subject instead of ERROR;
  callers still get `BusError::Denied`.

## 0.7.0

- Hub KV operations now return `Error::Bus(BusError::Denied)` with the refused
  subject when the server reports a matching permission violation. This includes
  watch rebinding and does not change `HubUnavailable` during credential recovery.

## 0.6.2

- Accept `subc-client-rs` 0.51 and 0.52 (the fleet-settings and
  `config.show` `through: "fleet"` releases) alongside the earlier supported
  versions. No API change.

## 0.6.1

- Add `BucketWatch::report_missing()` so module and hub watches can opt in to
  one `BucketItem::Missing` per disappearance while waiting for the bucket to
  return.

## 0.6.0

- Add `HubClient::bucket` for hub KV gets, puts, conditional creates and updates,
  and watches. `create_or_same` compares existing bytes without overwriting
  them. `watch` can filter to a dotted key namespace and resumes after the last
  delivered revision.

## 0.5.6

- Accept `subc-client-rs` 0.50 (`>=0.47.1, <0.51`), so consumers on 0.50.x can use the bus client. Tests use
  `cortexkit-bus-testkit` 0.14.

## 0.5.5

- Add `EventReader::pending()` to tell when a durable has no unread or
  unacknowledged messages, without waiting for the next event.

## 0.5.4

- Accept `subc-client-rs` 0.49, `subc-protocol` 0.40, `subc-transport` 0.20, and `cortexkit-bus-testkit` 0.13 alongside the previously supported versions.

## 0.5.3

- A client that can't reach the bus when it starts now logs one ERROR for the
  first failed attempt and one "restored" line when it connects, the same as a
  reconnect. Before, every retry while starting logged its own ERROR (one per
  backoff step during a daemon restart).

## 0.5.2

- Accept `subc-client-rs` 0.48 as well as 0.47 (`">=0.47.1, <0.49"`), so a module
  on 0.48 can pass its one `SubcConsumer` to the bus client. Nothing the bus
  client calls changed between the two lines.

## 0.5.1

- After a computer wakes or a VM resumes, the client tries to renew an expired
  bus credential within about 30 seconds instead of waiting up to 10 minutes.

## 0.5.0

- **Breaking:** move to `subc-client-rs` 0.47 (`">=0.47.1, <0.48"`), with
  `subc-transport` 0.19.0 and `cortexkit-bus-testkit` 0.11.0 in tests. The
  `subc-transport` 0.18.5 and 0.18.6 releases are yanked, so a module moving
  off them takes this line. `subc-protocol` stays on 0.39. Consumers that pass
  `subc-client-rs` types through this crate's API move with it, so a module
  keeps one client copy.

## 0.4.0

- **Breaking:** move to the `subc-protocol` 0.39 line. Requires
  `subc-protocol = "0.39"` and `subc-client-rs = ">=0.46, <0.47"`, with
  `subc-transport` 0.18.6 and `cortexkit-bus-testkit` 0.10.0 in tests. Protocol
  0.39 adds the optional `summary` sentence to a module's health answer.
  Consumers that pass `subc-protocol` or `subc-client-rs` types through this
  crate's API move with the 0.39 line, so a module keeps one protocol copy.

## 0.3.0

- Retry the first NATS connection when the server is unreachable, so modules
  can start before the bus. `BusClientOptions::startup_grace` defaults to 60
  seconds. Authentication, authorization, and hub availability errors do not
  enter the retry loop.

## 0.2.3

- Accepts `subc-client-rs` 0.44 and 0.45 (the range is now `>=0.40, <0.46`), so a
  module using `subc-client-rs` 0.45 (`subc-protocol` 0.37.12) has only one
  `subc-client-rs` version in its dependency tree. No API change.

## 0.2.2

- `HubClient::hub()` now follows the installed connection, not the latest
  credential. This prevents modules from marking a new hub as seeded while
  still writing to the old one.

## 0.2.1

- Add `HubClient::hub()` and `HubRef` to identify the hub named by the current
  credential. The `ckbus.hub_credential` reply may include
  `"hub": {"id": "<64 lowercase hex>", "generation": "<decimal string>"}`.
  The id is the SHA-256 pin of the listener certificate's Subject Public Key
  Info (SPKI); older issuance replies that omit `hub` leave it unknown. A
  renewal that changes the hub reference replaces the connection and notifies
  `connection_changes()` once it is ready.
- Add `HubClient::connection_state()` to watch hub disconnects and reconnects.

## 0.2.0

- **Breaking:** `Error::HubUnavailable` now carries a `HubUnavailableReason`.
  Change patterns that ignore the reason to `Error::HubUnavailable(_)`. Missing
  or unknown reasons map to `Unreachable`.
- Watch `BusClient::connection_state()` for disconnects and recoveries. The
  outage start timestamp stays fixed across retries so modules can report
  prolonged outages.

## 0.1.21

- Use the latest JWT for the same key when a credential renews while NATS nonce signing is in flight.

## 0.1.20

- A disconnect immediately after `User Authentication Expired` and a recovery within 60 seconds log at
  debug, not WARN and INFO. NATS closes the old connection so the client can redial with the renewed
  credential. Other disconnects and recoveries keep their usual levels, and long outages still report at
  ERROR with the failed retry count.

## 0.1.19

- The server closing a connection because its credential expired (`User Authentication Expired`) logs at debug,
  not ERROR. ck-bus renews each credential before it expires, but NATS cannot re-authenticate a live connection,
  so the server ends it and the client redials with the renewed credential within milliseconds. Every other
  server error still logs at ERROR.
- Accept subc-client-rs 0.43, so a module on the 0.43 line needs only one subc-client-rs. 0.40 to 0.42 are
  still accepted.

## 0.1.18

- Accept subc-client-rs 0.42, so a module on the 0.42 line (subc-control 0.43) needs only one subc line. 0.40 and
  0.41 are still accepted.
- The README's `cortexkit-log` example now compiles as a doctest (dev-dependency on cortexkit-log 0.3.7).
- Document how to keep bus outage logs and suppress async-nats reconnect logs
  with `cortexkit-log` 0.3.7 or later.

## 0.1.17

- Report bus outages once when they start and once when they end, with periodic
  errors for longer outages. Export `ASYNC_NATS_LOG_DIRECTIVE` for modules to
  suppress redundant reconnect logs while retaining other NATS warnings and errors.

## 0.1.16

- Report daemon refusals to open a route to ck-bus as `Error::RouteRefused`, with
  the refusal code and optional `expected_back` verdict. Internal retries and
  backoff are unchanged.

## 0.1.15

- `EventReader` discards pull deliveries that do not match its bound EVENT
  stream, durable, and subject filters. It counts them in
  `BusClient::forged_deliveries_dropped()` and fetches again without replying.
  An unfiltered EVENT durable is refused at bind time.

## 0.1.14

- Recover established hub clients from `HubUnavailable` by retrying credential
  reissue and connection replacement with backoff. Report the outage until a
  replacement is ready. Initial connection refusals aren't retried, and
  `HubNotGranted` remains terminal.

## 0.1.13

- Add `HubClient::box_id` to read the computer's box id from its hub credential
  without opening a separate box connection.

## 0.1.12

- Bucket watches warn once and retry with backoff while the bucket is missing.
  A replacement bucket yields `Error::BucketReset`, then its current entries
  and a fresh `CaughtUp` marker instead of resuming from the old revision.
- Add `HubClient::watch_bucket` for named buckets in the hub JetStream domain.
  It uses the same snapshot, reset, and delivery checks as module bucket watches.

## 0.1.11

- Report a NATS connection's retirement once at INFO and log the bus client's
  own remaining diagnostics for the retired connection at DEBUG. The INFO
  line explains the brief, expected errors that async-nats 0.50 can still log
  while the old connection stops retrying. Live connection log levels are unchanged.

## 0.1.10

- Drop forged JetStream push deliveries before live hints or bucket watches
  process their subjects or sequence metadata. Live hints require their exact
  subscribed subject; bucket watches require their own stream and consumer and
  a valid key in the watched bucket. The shared `forged_deliveries_dropped`
  counter reports rejected deliveries without exposing their payloads.

## 0.1.9

- Replace a connection promptly when its credential is re-issued or its NATS
  handler gives up reconnecting, even if renewal is still pending. Waiting
  event readers and bucket watches resume on the replacement.
- A connection with a stale credential skips reconnect delays. It may make a
  burst of short failing attempts before it closes. The client waits briefly
  for it to close before opening a replacement; the retry window for a current
  credential is unchanged.

## 0.1.8

- Add `HubClient` for a separate, on-demand federation-account connection.
  It uses the issued module inbox and the `hub` JetStream domain, and renews
  and replaces its credentials independently of the box connection.
- Report `HubUnavailable` (retry when needed) and `HubNotGranted` (terminal)
  without retrying either refusal in the client.

## 0.1.7

- Accept a credential's `ckdel.{box}.{module}` inbox prefix for hub replies and
  pushed records, while retaining per-credential inboxes for older replies.
  Renewals may omit the prefix, but cannot change it on an existing connection.
- Expose the bus module's box id and the current connection's inbox prefix.
  Per-credential prefixes change on re-issue; module deliver prefixes stay stable.
- Require bus-nats 0.5.4. The bus module must not serve the new prefix until
  readers run bus-client 0.1.7 or later with bus-nats 0.5.4 or later.

## 0.1.6

- `publish_event` sends a non-empty body with its SHA-256 as `Ck-Content-Digest`,
  the same header claim checks carry. A reader can check the bytes it
  received, and a publisher whose event format requires the body, the message
  id and the digest together can use this helper. An empty body is still sent
  without a digest, because an empty payload with a digest is the claim-check
  shape.

## 0.1.5

- Accepts cortexkit-bus-naming 0.5.

## 0.1.4

- Fix a connection leak after a bus restart. A replaced connection used to keep
  reconnecting for the life of the process, opening a socket and logging an
  auth callback error every 4 seconds, because its old credential is refused
  forever. Every connection now gives up after 20 reconnect attempts (about
  36 seconds), which ends a replaced connection and frees its task and socket.
- A bus restart of about 30 seconds still keeps the same connection. If a
  connection stays down longer and ends, the client replaces it the same way as
  a credential re-issue and notifies `connection_changes()`; event readers and
  bucket watches rebind to the replacement.
- Event readers and bucket watches wait for that replacement rather than
  returning errors from the ended connection. If credential maintenance has
  stopped, they return the error instead of waiting.
- Each connection holds one extra subscription under its own inbox, used only
  to notice when the connection has ended.

## 0.1.3

- Add `publish_claim_check` for flow-trigger events: an empty payload with a
  content digest and codec-protected headers. Publishers store the body first
  and serve it through their own `events_get` query under the reader's scope.
- Add declared module KV buckets: owners can put and delete values; owners and
  declared readers can get values and watch current state followed by live changes.
  Undeclared buckets, unauthorized access, oversized values and exhausted watch
  consumer slots have named errors. Watches use only unnamed ephemeral consumers.
- Watches share the event reader's credential rebinding and terminal transport
  error. After reconnecting they resume after the last delivered revision without
  repeating it. A key's latest retained value or delete is never missed, but
  intermediate values overwritten during disconnection are not delivered: readers
  needing every change must use an event stream, not a history-1 bucket.
  Delete markers remain the key's latest entry; owners must use delete, not purge.
- New watches fail immediately when consumer slots are full. Existing watches
  rebinding after credential reissue log once and retry capacity with 1-to-5-second
  backoff for up to 60 seconds, then return the named capacity error if still full.

## 0.1.2

- Accept `subc-client-rs` 0.41 as well as 0.40, so a module on the 0.41 SDK can
  use this crate with one SDK version in its lock. No API change.

## 0.1.1

- Add a body-bearing EVENT reader that only attaches to an existing module-owned
  durable and rebinds it after credential re-issue, leaving the cursor on the
  server and acknowledgements to the caller after their own commit.
- Expose parsed subjects, message ids, bodies, delivery metadata and read-only
  headers (first value wins), with explicit ack, delayed nak and term operations.
- Return malformed records separately with a reason and a term-only handle.
- Refuse event bodies larger than 4 KiB; events carry ids, counters and enums,
  while large content is retrieved through its owner's own call.

## 0.1.0

- Add a shared credential client for connecting Rust modules to the local bus
  through ck-bus without holding a signing seed.
- Renew same-key JWTs and single-flight revoked or superseded re-issues, with
  replacement connection snapshots and a change signal for reopening readers.
- Add stored-event and versioned live-hint helpers using the shared naming rules.
- Warn with the refusal code when terminal renewal failure stops maintenance,
  and document the closed change stream as a reconnect/degraded signal.

### Verification notes

- Linux tests, the opt-in real-bus durable/re-issue test, workspace Clippy and
  Windows GNU Clippy pass.
- ARM64 Windows MSVC is blocked by missing Windows CRT headers on the Linux cross
  host (`ring` cannot find `assert.h`). The native Windows job was refused for
  capacity; native Windows compilation is still owed.
