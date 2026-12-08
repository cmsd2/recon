## 1. The port and the machines

- [x] 1.1 Add `replicated_state_machine.rs` with `StateMachine<V>` (D1), `Log<V>`, the `ReplicatedStateMachine<V, M>` port and `RsmInd`, with module documentation quoting Figure 1's `op(state)` and §4.2's state transfer; verify `cargo build` and a `compile_fail` doctest that a protocol not declaring the port is rejected
- [x] 1.2 Add a counter machine in the test suites and a unit test that `Log` replays its entries with their originators and declares `SNAPSHOTS = false`; verify the tests pass

## 2. The Synod core carries cargo

- [x] 2.1 Add the `X = Infallible` parameter, `SynodMsg::Cargo`, `Cmd::Ship` and `Ind::Cargo` (D4), transmitting once and retaining nothing; verify the Synod suite passes unchanged and the wire still round-trips
- [x] 2.2 Add Synod tests that cargo reaches only the named peer and that a session ending loses it with no resend by the core; verify they pass

## 3. The replica over a state machine

- [x] 3.1 Parameterise `MultiPaxosReplica` by `M` (default `Log<V>`), replace `sequence` with the machine and a position count, apply in `perform` with the originator, and add `out` to `Ordered`; verify the replica suite and the shared log suite pass with `MultiPaxosReplica<u32>` unchanged
- [x] 3.2 Implement `TotalOrderLog` only for `M = Log<V>` and `ReplicatedStateMachine` for every `M`; verify with a `compile_fail` doctest that a counter replica is not a `TotalOrderLog`
- [x] 3.3 Add tests that every replica over the counter reaches the same state with the same results, and that a command decided twice is applied once; verify they pass

## 4. Snapshots taken

- [x] 4.1 Add `Snapshot` to `Durable` (D2) and take one every `K` entries as a compaction carrying the rest of the record as last written (D3); verify a test that one compaction per `K` entries is made, no write, and no applied entry below it is readable
- [x] 4.2 Recover from the snapshot plus later entries (D6); verify a test that a counter replica restarted after a snapshot holds its pre-crash state
- [x] 4.3 Add the lost-snapshot test: crash in the compaction's instant, isolate and drain, restart truncating it before collection, and assert the earlier state and a passed handshake; verify it passes and goes red if the compaction builds the record from memory
- [x] 4.4 Add the bounded-space test for the counter machine at two run lengths past the collection delay, asserting memory and disk held are the same figure and that snapshots were taken; and a test that the log machine compacts nothing of its own; verify both pass

## 5. Snapshots installed

- [x] 5.1 Answer a catch-up below the retained decisions with a snapshot of the current state (D5) and install a received snapshot in D5's order; verify the existing stranded-replica test still passes
- [x] 5.2 Add the stranded-replica durability test for both machines: crash, drain, partition while peers pass `RETAIN` and collect, restart, heal, then assert the install happened (`Installed` for the counter, replayed `Ordered` for the log), state equals the peers', and later commands apply; verify it passes and goes red when installing is disabled
- [x] 5.3 Add tests that an installed snapshot survives a restart, and that a command decided again just above the snapshot point is skipped by the installer; verify they pass
- [x] 5.4 Add a test that an outstanding proposal below an installed snapshot whose command is not in the duplicate filter is requeued and applied once; verify it passes

## 6. Cost and send rate

- [x] 6.1 Extend the replica's cost identity: one append per applied entry, one write per install, one compaction per snapshot taken or installed; verify it passes for both machines
- [x] 6.2 Add the flat-send-rate test for a counter replica, and assert a settled run sends no cargo; verify it passes

## 7. Documents, guards, and the gate

- [x] 7.1 Rewrite the replica module's header, space statement, the "state is a sequence" departure (withdrawn), the stranded-replica limitation (closed), and the duplicate-filter weakening (extended to requeued proposals); verify `cargo doc` builds
- [x] 7.2 Update `README.md` (protocol table, the new port, suite counts from `cargo test --workspace`), `docs/bounded-space.md` (replica row), and `docs/roadmap.md` (R1b built); verify each link resolves
- [x] 7.3 Run `./scripts/check-durability-tests.sh` and register every new durability test; run `./scripts/check-safety-tests.sh`; verify both pass
- [x] 7.4 Run `./scripts/check.sh`; verify it passes in full
