# salsa 0.28.7, patched for Folio

This is the crates.io release of `salsa` 0.28.7
(https://crates.io/crates/salsa/0.28.7), unpacked as published, with
Folio's patch applied. Folio uses it through `[patch.crates-io]` in its root
`Cargo.toml`. Its licence is unchanged: Apache-2.0 OR MIT
(`LICENSE-APACHE`, `LICENSE-MIT`).

salsa is Folio's query database. When a cancellation unwinds a query, the
release lets the queries waiting for it on other threads go as if it had
panicked, unless the cancellation is a local one, so a waiting build saw
`Cancelled::PropagatedPanic` for an edit and Folio could not tell a panic
from a cancellation (Folio's #486, decision D-486-1, SPEC §12.2). Each
changed place carries a comment that starts with `Folio:`.

- `src/cancelled.rs`: a thread-local flag, set when the thread throws a
  `Local` or `PendingWrite` cancellation and cleared when it claims a query,
  read through `Cancelled::unwinding_cancelled`.
- `src/function/sync.rs`: a claim that unwinds while the flag is set
  releases its waiters with `WaitResult::Cancelled`, so they retry and meet
  the cancellation themselves; each new claim clears the flag
  (`ClaimGuard::claimed`).

The whole change is `third_party/patches/salsa.patch` in Folio's
repository; `scripts/patch-third-party.sh` rebuilds this directory from the
release and the patch, and `third_party/README.md` says how to move to a new
release.
