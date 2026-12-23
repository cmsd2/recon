## 0. Prerequisite

- [x] 0.1 Sync and archive the `multi-paxos-snapshot` change so these deltas apply to its specifications; verify `openspec validate --specs` passes and `openspec list` shows only this change

## 1. Core: a keyed sequence slot

- [x] 1.1 Add `KeyedSeqSlot`, its keyed full store with compaction (D4), `Cx::with_keyed_durable_child` and `Child::run_keyed_appending`; verify with `core_contract` tests for both scenarios of the `protocol-core` delta

## 2. The replica holds a family of instances

- [x] 2.1 Add `Config`, the durable schedule, and epoch 0 built from `new`'s peers; replace the single child with `BTreeMap<Epoch, Child<Synod>>` and the `Configured { epoch, msg }` wire envelope (D3); verify the entire existing replica suite, the shared log suite and the Synod suite pass with one configuration
- [x] 2.2 Route proposals, catch-up and scope events through the family, dropping a message for an unknown epoch with a note; verify a test that a message for an unknown epoch is dropped and its retry delivered once the instance exists

## 3. Reconfiguration as a command

- [x] 3.1 Add `Op<V>` (D2) and apply `Reconfigure` by writing the schedule before revealing it, creating the new instance, and consuming a slot without a position; verify tests that every member agrees on the new configuration and its first slot, and that it survives a restart
- [x] 3.2 Add `reconfigure` to the replicated state machine port, `Configured` and `Left` to both ports and the replica's indications (D9), keeping the transcriptions' classification unchanged; verify the shared log suite runs unchanged and a test that `Configured` is reported in slot order
- [x] 3.3 Flush the window with no-ops from the active leader's replica (D6); verify tests that a reconfiguration takes effect in a run with nothing else submitted and that at most `WINDOW − 1` no-ops are decided

## 4. Safety across a reconfiguration

- [x] 4.1 Add the agreement test under competing leaders during the window, with the checker run after every event; verify it passes
- [x] 4.2 Add the `replica-reconfigure-at-once` mutation and its hand-driven test, and extend `scripts/check-safety-tests.sh` to the replica suite (D10); verify the guard reports the test red under the mutation and green without it

## 5. Retirement

- [x] 5.1 Retire a configuration when this replica and `f + 1` of its members have passed its last slot, compacting its record and accepts (D7); verify tests that retired instances do not accumulate over several reconfigurations and that an instance is kept until `f + 1` have reported
- [x] 5.2 Add a test that a lost retirement compaction brings back an instance that is retired again without harm; verify it passes

## 6. Replacing, joining and leaving

- [x] 6.1 Add the stranded-learner test: a member dead for good, another restarting as a learner, a reconfiguration replacing the dead one; verify the learner votes in the new instance and new slots are decided with it
- [x] 6.2 Add `MultiPaxosReplica::joining` (D8); verify a test that a joiner started with an empty store installs a snapshot, applies everything after it, votes, and matches the other members' state, and one that starts the joiner before the reconfiguration is decided
- [x] 6.3 Indicate `Left` once a removed process's last needed configuration retires; verify a test that a removed live process keeps voting until retirement, then reports leaving and applies nothing further

## 7. Durability, cost and send rate

- [x] 7.1 Add durability tests across a reconfiguration (crash during the window, crash after it) with the redundancies removed; verify they pass and register them in `scripts/check-durability-tests.sh`
- [x] 7.2 Add the reconfiguration cost identity (writes, no-ops, phase ones, compactions) and the flat-send-rate test over several reconfigurations; verify both pass

## 8. Documents and the gate

- [x] 8.1 Rewrite the replica and Synod module docs: the `isreconfig` row, the `WINDOW` departure (its reason now applies), the window argument beside the routing, membership per instance, retirement, joining and leaving, and the limit that a configuration without a majority cannot be reconfigured; verify `cargo doc` builds
- [x] 8.2 Update `README.md` (protocol rows, suites, totals), `docs/bounded-space.md`, `docs/roadmap.md` (R2 built), and `CLAUDE.md` (the real-world set no longer lacks reconfiguration); verify each link resolves
- [x] 8.3 Run `./scripts/check-durability-tests.sh`, `./scripts/check-safety-tests.sh` and `./scripts/check.sh`, reading each one's real exit status; verify all pass
