## 1. Store: compaction in recon-core

- [x] 1.1 Add `compact(meta, keep: &dyn Fn(&Entry) -> bool)` and `compactions()` to `Store`, with documentation stating that a compaction retires rather than deletes, that positions are stable, that a protocol cannot collect, and the forgettable obligation; verify `cargo build --workspace` fails only at the implementations not yet updated
- [x] 1.2 Rework `MemStore` to hold entries in an ordered map by position with a live/retired mark and a separate `end`; `read_from` skips retired entries; verify existing `core_contract` tests still pass
- [x] 1.3 Add `Undo::Compact { meta, retired }`, make `writes()` count only writes and `compactions()` count compactions, and make `truncate(n)` take back a compaction by restoring its metadata and un-retiring what is still held, reporting whether it reached past a collection and how many writes and compactions it took back; verify with new `core_contract` tests for each `protocol-core` scenario
- [x] 1.4 Add the driver-side `MemStore` operations the simulator needs, to collect a compaction's retired entries and to report entries physically held; verify with a unit test that collection removes exactly the retired entries and that a truncation after it reports reaching past the collection
- [x] 1.5 Implement `compact` for `NoStore`, `Slot`, `SeqSlot`, `KeyedSlot` and `FullSlotStore` per design D6, so a child's compaction is one compaction of the parent with every parent entry kept; verify with `core_contract` tests for "a child's compaction keeps the parent's entries" and "carries the parent's metadata across"

## 2. Simulator: deferred collection and the fault

- [x] 2.1 Add `WriteKind::Compact` and route `FaultyStore::compact` through `allow`, so `crash_on_next_write` lands or drops a compaction whole; verify with a sim test across many seeds that an interrupted compaction is all or nothing and the counts agree with what is present
- [x] 2.2 Add `Config::collect_after` (default one second, zero allowed) with documentation that the defence holds only for truncations within it; verify the config builder test and docs build
- [x] 2.3 Schedule a collection item per compaction at `compacted_at + collect_after`, run it only while the process is `Running` (re-checked on restart otherwise), and record `TraceEvent::Collected { at, node, entries }`; verify with sim tests for nothing-before-the-delay, collected-after, crashed-collects-nothing, and zero-collects-at-once
- [x] 2.4 Extend `Lost` so a truncated restart reports writes and compactions taken back and whether it reached past a collection; make `Trace::writes` and `Trace::writes_lost` exclude compactions and add `Trace::compactions`; verify with sim tests for "taking back an uncollected compaction restores what it retired" and "taking back a collected compaction is recorded as reaching past it"
- [x] 2.5 Expose how many entries a process's store physically holds through `Sim`; verify with a sim test that the figure counts retired entries until collection
- [x] 2.6 Check the new capability against `docs/conditional-guarantees.md` (can collection lose something without the event that says so?) and record the answer in the simulator's documentation; verify the doc states it

## 3. Synod: the watermark advance becomes a compaction

- [x] 3.1 Change `collect` to compact the record as last written with only `collected` replaced, keeping accepts at or above the new watermark, before the in-memory discard (design D7); verify the existing `multi_paxos_synod` suite passes
- [x] 3.2 Update the cost identity tests: writes no longer count watermark advances, and compactions equal watermark advances, at both membership sizes, with the idle window asserting neither count rises; verify the suite passes
- [x] 3.3 Add a test that a watermark advance is one compaction, does not raise the write count, and leaves no accept below the watermark readable; verify it passes
- [x] 3.4 Add a test that a compaction carries a peer's storage count as last written, not a higher one seen since; verify it passes, and that it fails if `collect` builds the record from memory
- [x] 3.5 Add the disk-bound test: two runs of different length, enough members reporting, each run continued past `collect_after`, asserting entries held per acceptor are bounded by the same figure and that collections occurred; verify it passes
- [x] 3.6 Add the lost-compaction test with deferral: crash in the compaction's instant (stepping by event), assert the compaction was the last record, drain in-flight traffic, partition, restart truncating one record, then assert the earlier watermark and accepts are back, the handshake passes, the acceptor votes again, and agreement holds; verify it passes
- [x] 3.7 Add the same schedule with `collect_after` zero, asserting the recovered state is the earlier watermark without the accepts above it and that the trace records reaching past a collection; verify it passes, and that it fails if collection is deferred
- [x] 3.8 Rewrite the module's space statement and §4.3 table for disk (live accepts between watermark and frontier, plus those retired within `collect_after`), state what each compaction holds and why losing it is safe, and correct the header's on-disk claim; verify `cargo doc` builds and the text matches the specs

## 4. Replica: passing the compaction through

- [x] 4.1 Add a test that a core compaction leaves every applied entry readable in the replica's store and retires only accepts below the watermark; verify it passes
- [x] 4.2 Add a test that a replica recovers after its core's last compaction is truncated, extends the sequence it served, and orders a value appended afterwards at every process; verify it passes with the redundancies removed (drain, partition, then restart)
- [x] 4.3 Update the replica's cost identity test so compactions are all the core's and the replica's net write count is unchanged; verify it passes
- [x] 4.4 Update the module documentation: the core compacts through this record, and the applied entries still grow until the snapshot; verify `cargo doc` builds

## 5. Guards, documents, and the gate

- [x] 5.1 Run `./scripts/check-durability-tests.sh` and register every new test it reports as detecting storage loss; verify the guard passes with the new names listed
- [x] 5.2 Run `./scripts/check-safety-tests.sh`; verify every mutation still turns its registered tests red
- [x] 5.3 Update `docs/bounded-space.md` (the Synod row's disk bound and its condition), `docs/roadmap.md` (R1 split into R1a, built, and R1b, open), `README.md` (the Synod row's space and the suite counts from `cargo test --workspace`), and `CLAUDE.md` (a convention: a compaction retires and never collects, and holds only what is safe to lose); verify each link resolves
- [x] 5.4 Run `./scripts/check.sh`; verify it passes in full
