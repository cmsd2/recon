## Context

See `proposal.md` for why. The state this design starts from:

- `Store` (`recon-core/src/store.rs`) has `get`, `set`, `append`, `read_from`, `end` and `writes`.
  It is used as `&mut dyn Store`, so anything added must be object-safe.
- `MemStore` journals each write as what undoing it restores (`Undo::Set`, `Undo::Append`), and
  `MemStore::truncate(n)` pops that journal. `writes()` is the journal's length.
- The replica composes the Synod core through `FullSlotStore`: a `Slot` for the core's part of the
  metadata and a `SeqSlot` that wraps the core's accepts into the replica's `Entry`. Applied entries
  and accepts interleave in one sequence.
- The Synod acceptor's `collect` sets `collected := wm`, calls `store` (one `set` of the whole
  record: promise, round, collected, seen), then discards in memory. Recovery reads the whole
  sequence and ignores accepts below the recovered watermark.
- The simulator's `FaultyStore` wraps each write for `crash_on_next_write`, recording a `WriteKind`.

## Goals / Non-Goals

**Goals:**

- A store operation that compacts without deleting, usable through composition.
- A simulator in which immediate deletion visibly loses state and deferred deletion visibly does
  not, under the existing truncation fault.
- The Synod acceptor's disk bounded and its space statement true.

**Non-Goals:**

- Compacting the replica's applied entries. That is the snapshot, R1b, and its model (application
  supplied or a fold) is still open.
- Torn writes. A compaction is atomic in the fault model, as every other write is.
- Out-of-order loss in general. The truncation fault stays a suffix: the newest records go first.
  Deferral is justified against that model, where taking back a compaction whose deletion already
  happened is exactly the reordering firmware produces.

## Decisions

### D1. `compact(meta, keep)`: one record, metadata and a survivor predicate

`fn compact(&mut self, meta: Meta, keep: &dyn Fn(&Entry) -> bool)` on `Store`. `&dyn Fn` keeps the
trait object-safe. Metadata travels with the compaction because the user's framing, and the Synod's
need, is a record that states the new base: for the acceptor that is the watermark, and retiring
accepts without moving the watermark in the same write would leave a recovery reading the old
watermark over an empty range.

*Alternatives.* `truncate_before(position)` cannot work: live accepts above the watermark sit
between applied entries below it, so the cut is not a prefix. A separate `set` then `retire` is two
writes, with a crash between them. Retiring by explicit position list ties the caller to positions
it does not otherwise track.

### D2. Stable positions, retired entries kept in place

`MemStore` holds entries in an ordered map keyed by position, each marked live or retired, and keeps
`end` separately. A read skips retired entries; `end` never moves back on compaction; collection
removes retired entries from the map. An ordered map rather than `HashMap`, per the guard.

*Alternative.* Renumbering survivors would change what `Position` means under a protocol holding
one, and every `read_from(p)` across a compaction would silently shift.

### D3. Collection is the driver's, on a delay, only while the process runs

No `collect` on `Store`. The simulator records each compaction's instant and collects its retired
entries at the first event-loop instant at or after `compacted_at + collect_after` at which the
process is `Running`. `Config::collect_after(Duration)` sets the delay; the default is one second of
virtual time, an order above typical firmware write-back windows and long relative to the suites'
runs, so tests that need collection set it. Zero means collect in the compaction's own instant,
which is the configuration the red test uses.

Collection is scheduled as its own queue item so it appears in the trace in order with everything
else, and so a crash before it simply leaves the item to be re-checked on restart.

*Alternative considered:* keep one previous generation until the next compaction, with no clock.
Rejected because the user asked for a safe *time*, and a generation rule bounds the defence by the
compaction rate rather than by how long the disk may lie.

### D4. The acknowledged-write count excludes compactions; `compactions()` counts them

`writes()` counts journal records that are writes; a new `compactions()` counts compaction records.
The §4.3 handshake keeps announcing `writes()` and is untouched. `FaultyStore` records a new
`WriteKind::Compact`, and `Trace::writes()` / `Trace::writes_lost()` exclude it, with a
`Trace::compactions()` beside them.

*Alternative:* count compactions and teach the handshake to forgive one. Rejected: the handshake
would need to know which writes were compactions, which is the store's knowledge leaking upward.

### D5. Truncation takes back compactions, and collected ones cannot be fully restored

`Undo::Compact { meta, retired: Vec<Position> }`. Taking it back restores `meta` and marks each
retired position live again if it is still in the map. If any was collected, the store records that
the truncation reached past a collection, and the simulator puts it in `Lost` so the trace says so.
`truncate(n)` counts records, writes and compactions alike; `Lost::Last` reports writes and
compactions taken back separately so that `writes_lost` stays a count of acknowledged writes.

### D6. Composition: `FullSlotStore` and `Slot` translate; `SeqSlot` decides ownership

A child's `compact(child_meta, keep)` through `FullSlotStore` becomes
`parent.compact(slot.write(parent.get(), child_meta), &|e| match project(e) { Some(c) => keep(c), None => true })`.
A meta-only child (`Slot`, entries uninhabited) compacts as the parent's compaction with every
parent entry kept: legal, retires nothing, counted as a compaction. `NoStore` and `KeyedSlot` follow
the same rule. The child cannot name a parent entry, so it cannot retire one, which the signature
enforces.

### D7. The Synod compacts the record *as last written*, changing only the watermark

`collect` reads the stored record (`cx.storage().get()`), replaces `collected`, and compacts with
`keep = |a| a.slot >= wm`. It does not build the record from memory, because memory may hold a
higher `seen` count than was last written, and a compaction can be lost. Losing it then loses the
watermark only, and the earlier watermark with the earlier accepts is a state Paxos is safe in:
collection discards what is unnecessary, so holding it again is harmless. A leader that heard the
higher watermark and now hears a lower one skips less, which costs work, not safety.

Recovery already ignores accepts below the recovered watermark, so it reads both views correctly
without change; the change is that the store stops returning the retired ones at all.

### D8. The red test is a configuration, not a mutation

The evidence that deferral is what makes a lost compaction safe is the same schedule run twice:
with `collect_after` positive, the acceptor recovers into its earlier state; with zero, it recovers
into the earlier watermark without the accepts above it, a state it never held. Both are ordinary
tests, since the delay is configuration. The assertion is on the recovered state directly (the
property), not on whether agreement happened to break in that run (a correlate).

## Risks / Trade-offs

- [A disk that lies for longer than `collect_after` defeats the defence] → Stated in the
  simulator's configuration and in the Synod's space statement, and reachable in the simulator: a
  truncation past a collection is in the trace.
- [The lost-compaction test truncates only the compaction, so the compaction must be the last
  record] → The test crashes in the instant of the compaction, using `step` to stop there, and
  asserts the compaction was the last record before truncating, so the order is checked in the
  sequence rather than assumed.
- [A lower watermark after a lost compaction is seen by leaders that heard a higher one] → Safe by
  D7's argument, and the test asserts agreement over a run in which it happens.
- [Disk bound now conditional on running past the delay] → Stated, and the disk-bound test runs past
  it and asserts collections happened (non-vacuity).
- [`MemStore`'s journal still grows with writes] → Unchanged by this change, and documented there
  already as the simulator's history rather than a model of the disk's size. The disk-bound test
  measures entries held, not journal length.

## Migration Plan

No persisted data exists outside the simulator. Every `Store` implementation gains `compact` in the
same commit. Protocols other than the Synod core do not call it.
