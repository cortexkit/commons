# Changelog

## 0.4.2

- `watch` selects keys like the NATS backend: a prefix without a trailing dot is
  one whole key, so `module` no longer matches `module.a` or `modules.a`. Use
  `module.` to watch everything below it.
- Dropped register watches no longer stay in memory until one of their keys is
  written.
- After `InMemoryRegisterWatch::disconnect`, `next` always reports the lost
  connection. Before, it first delivered the updates that were already waiting,
  even without a snapshot.
- `InMemoryConformance` fails the watch property after ten seconds if a watch
  loses an update. Before, the run hung. The Tokio runtime that you run it on
  needs its timer (`enable_time` or `enable_all`).

## 0.4.1

- Accepts cortexkit-bus-naming 0.5.

## 0.4.0

- Adopt bus-naming 0.4 for reader-token event subjects and declared module KV
  buckets. Callers sharing naming types must update their direct dependency.

## 0.3.2

- Adopt bus-naming 0.3 and bus-trait 0.3.1 to keep workspace backend dependencies
  aligned. No breaking public items or backend behavior changes; callers using
  naming directly should update that dependency to 0.3 and use its constructors.

## 0.3.1

- Use a bus-local simulated delivery clock in the in-progress conformance probe,
  so scheduler delays cannot make an extended ack wait appear to expire. Normal
  delivery clocks and real-bus probes are unchanged.

## 0.3.0

- **Breaking:** publishing now returns `cortexkit_bus_trait::PublishReceipt`.
  Callers must distinguish a stored message from an idempotent retry or an id
  collision using `duplicate()`; `stream_sequence()` replaces `ack.stream_seq`.
- Emulate JetStream message-id deduplication per stream (one `InMemoryBus`,
  shared by clones). A duplicate returns the original sequence and creates no
  delivery, queue entry, or published event, even when its subject or digest differs.
- Default the deduplication window to two minutes. Configure it with
  `InMemoryConfig::with_deduplication_window` to match the production stream.
  Duplicates do not extend the original window, and expired ids can be stored again.
- Add `InMemoryBus::new_with_deduplication_clock` for deterministic expiry tests
  without sleeps; delivery leases and queue delays retain their real-time clock.
- Released together with `cortexkit-bus-trait` and `cortexkit-bus-nats` 0.3.0.
