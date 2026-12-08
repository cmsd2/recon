## Why

The Synod module claims its disk holds "one appended record per accept between the watermark and
the frontier". It holds every accept the process has ever made. `Store` has no operation that
removes anything, so §4.2's collection discards accepts in memory and leaves them on disk, and
recovery reads the whole sequence and skips what is below the watermark. The disk grows with the
run, and the space statement describes what recovery uses rather than what is kept.

Removing records is where disks fail worst. Firmware acknowledges writes it has not persisted, and
can persist a deletion while losing the write that superseded what was deleted. A compaction that
deletes in the same step as it writes turns that into lost state. This is R1a in
`docs/roadmap.md`: the defensive store operation both halves of R1 need, applied first where it
raises no design question. The replica's snapshot (R1b) follows and builds on it.

## What Changes

- **A compaction operation on `Store`.** It writes one record holding new metadata and naming which
  entries survive. The entries it drops become *retired*: invisible to reads, still on disk.
  Positions are stable, so a surviving entry keeps the position it was appended at.
- **Collection is deferred, and belongs to the driver.** Retired entries are physically removed a
  configured time after the compaction that retired them, and only while the process runs. A
  protocol compacts and never collects. How long firmware may lie is a property of the disk, so the
  delay is the driver's setting rather than the protocol's.
- **A compaction is forgettable, and does not count as an acknowledged write.** Losing a compaction
  inside the retention delay returns the store to the state before it, which the protocol held and
  can recover from. So it is excluded from the acknowledged-write count that §4.3's handshake
  announces: counting it would make a lost compaction look like a lost promise, and stop a process
  whose recovered state is valid. Compactions get their own count for the cost identity.
- **The simulator models what deferral defends against.** `MemStore` journals a compaction so a
  truncated restart can take it back. Taking it back restores the retired entries if they have not
  been collected, and cannot if they have, which is the firmware fault with immediate deletion. The
  trace records collections and says when a truncation reached past one.
- **The Synod acceptor compacts at each watermark advance.** The rewrite of the record that carries
  the new watermark becomes a compaction retiring the accepts below it. Its disk is then bounded by
  the accepts between the watermark and the frontier, plus those retired within the retention
  delay, and the module's space statement says so.
- **The replica passes the core's compaction through as one compaction of the shared store**, never
  retiring an entry of its own. Its own applied entries still grow until R1b.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `protocol-core`: the store gains a compaction operation with stable positions and retired entries;
  the acknowledged-write count excludes compactions, which get their own count; a composed child's
  compaction is one compaction of the parent's record.
- `simulation`: retired entries persist until a configured collection delay elapses while the
  process runs; a truncated restart can take back a compaction, restoring what was retired only if
  it was not yet collected; collections and truncations past a collection are in the trace.
- `consensus/multi-paxos-synod`: the watermark advance becomes a compaction; the disk is bounded and
  the bound is asserted; a lost compaction recovers to a valid earlier state; the cost identity
  counts compactions separately.
- `consensus/multi-paxos-replica`: the core's compaction passes through without retiring applied
  entries, and recovery after a lost compaction resumes the sequence.

## Impact

- `recon-core`: `store.rs` (`Store`, `MemStore`, `Slot`, `SeqSlot`, `KeyedSlot`, `FullSlotStore`,
  `NoStore`). Every `Store` implementation gains the operation; those with uninhabited entries treat
  it as the identity on entries.
- `recon-sim`: `FaultyStore` (a compaction is one atomic write under `crash_on_next_write`), the
  collection schedule, `Config`, trace events, and `Trace::writes_lost`.
- `recon-protocols`: `multi_paxos_synod.rs` (`collect`, recovery, module documentation and space
  statement), `multi_paxos_replica.rs` (composition and documentation), their suites, and the
  shared cost assertions in `tests/common`.
- `scripts/check-durability-tests.sh`: new durability tests registered.
- Documents: `docs/bounded-space.md` (Synod row), `docs/roadmap.md` (R1 split into R1a and R1b),
  `README.md` (status and space for the Synod row), `CLAUDE.md` (a convention: a compaction does
  not collect).
- No wire change. No change to the total-order log port.
