## Context

See `proposal.md` for why. The state this design starts from:

- `MultiPaxosReplica<V, L>` keeps `sequence: Vec<Command<V>>` in memory and appends
  `Entry::Applied { slot, command }` per applied entry; `Cmd::Read` serves from `sequence`. Its
  `Durable` record holds the incarnation and the core's part.
- §4.2's catch-up: a replica whose proposal is refused as collected sends `synod::Cmd::CatchUp`;
  the core asks the peer most ahead; that peer's core raises `Ind::CatchUpWanted { peer, from_slot }`
  and its replica answers with one `Cmd::Teach` per decision it still holds, which arrive as ordinary
  `Decision`s. A replica further behind than `RETAIN` gets an answer that starts too late and stays
  behind; the module says so.
- R1a gave `Store::compact`, which retires entries and is not an acknowledged write, and the rule
  that a compaction holds only what is safe to lose.
- `TotalOrderLog` is used outside the module only by the shared suite, as `MultiPaxosReplica<u32>`.

## Goals / Non-Goals

**Goals:**

- Restore Figure 1's application state as a type parameter, with the log as the default machine.
- Bound a bounded machine's replica in memory and on disk, and catch up a replica from any distance.
- Keep the shared log suite and both transcriptions untouched.

**Non-Goals:**

- Reconfiguration (R2).
- Measuring or limiting a snapshot's size on the wire (R3, R7). The size is stated, not bounded.
- Reads of a bounded machine's state through the port. A layer above learns state from results and
  installations; a read is a command it submits.
- Chunked transfer. A snapshot is one message.

## Decisions

### D1. `StateMachine<V>`: apply with the originator, snapshot, restore

```
trait StateMachine<V>: Default {
    type Out;                         // Figure 1's `result`
    type Snapshot: Clone + Eq + Serialize + DeserializeOwned;
    const SNAPSHOTS: bool;            // whether taking one bounds anything
    fn apply(&mut self, from: NodeId, value: &V) -> Self::Out;
    fn snapshot(&self) -> Self::Snapshot;
    fn restore(snapshot: Self::Snapshot) -> Self;
}
```

Two associated types were added during implementation so that the types, not comments, carry the
port split: `ReadFrom` (`Position` for `Log`, an uninhabited `NoRead` otherwise, so a read of a
non-log machine cannot be constructed) and `Install` (an uninhabited `NoInstall` for `Log`, which
replays, so the log port's classification stays total). `install(&mut self, snapshot, reported)`
returns `Installed::Replay(entries)` or `Installed::Report(install)`, and `read(&self, from)` serves
`Cmd::Read`.

`apply` takes the originator because the log machine needs it to replay `Ordered { from, .. }` after
an install, and because Figure 1's command is `⟨κ, cid, op⟩`. `Default` is `initial_state`.
`SNAPSHOTS` is a property of the machine, not of the deployment: for `Log` a snapshot is the whole
sequence. The interval is the deployment's (D3).

`Log<V>` holds `Vec<(NodeId, V)>`, returns `()`, and declares `SNAPSHOTS = false`. It lives with the
port in `replicated_state_machine.rs`. Test machines (a counter) live in the suites.

*Alternative:* the layer above supplies snapshots on request (Raft). Rejected in exploration: it
makes the bound conditional on the caller, and it is not what the source describes.

### D2. The snapshot record

```
struct Snapshot<V, S> { slot: Slot, positions: u64, state: S, dedup: Vec<(Slot, Command<V>)> }
```

`slot` is the first slot not covered; `positions` the first position not covered, which differs from
`slot` by the commands decided twice; `dedup` the decisions for the `RETAIN` slots below `slot`,
which is what stops a command decided again just above the snapshot from being applied twice at a
replica that never saw it applied. The replica's `Durable` gains `snapshot: Option<Snapshot<..>>`;
`Durable` and `Entry` become parameterised accordingly.

### D3. Taking a snapshot every `K` applied entries, as a compaction

`with_snapshot_every(K)`, default 32 (half of `RETAIN`), ignored when `!M::SNAPSHOTS`. After `perform`
has applied `K` entries since the last snapshot, the replica compacts:
`Durable { snapshot: Some(new), ..as_last_written }` and `keep = |e| !matches!(e, Applied { slot, .. }
if *slot < new.slot)`. Core entries are always kept: their retirement is the core's own compaction.
Carrying the rest of the record as last written follows R1a's D7 for the same reason.

`K` does not constrain catch-up, because an answer is a snapshot of the answerer's *current* state
(D5), not its last taken one.

### D4. The snapshot travels as the core's cargo

`MultiPaxosSynod<C, L, X = Infallible>` gains `SynodMsg::Cargo(X)`, `Cmd::Ship { to, cargo }` and
`Ind::Cargo { from, cargo }`. The core transmits cargo once, retains nothing, and hands it up
unchanged. With `X = Infallible` the variants cannot be constructed, so the Synod suite and its wire
are unchanged. The replica instantiates `X = Snapshot<V, M::Snapshot>`.

*Alternatives.* The replica holding a link of its own breaks §4.4's colocation, which is why it has
none. Smuggling the snapshot through the command type `C` would put application state into consensus
values, where an acceptor would store it.

### D5. Answering a catch-up, and installing

On `CatchUpWanted { peer, from_slot }`: if `from_slot` is below the lowest slot this replica still
holds a decision for, it ships a snapshot of its current state (`slot = slot_out`), then teaches the
decisions it holds from `slot_out` on, which is usually none. Otherwise it teaches as today.

On `Cargo { snapshot }` with `snapshot.slot > slot_out`, in this order:

1. `set` the record with the snapshot, an acknowledged write;
2. restore the machine, set `positions`, `slot_out`, `slot_in`, `decisions` and `performed` from it,
   and requeue each outstanding proposal below `snapshot.slot` whose command is not in `dedup`;
3. compact, retiring `Applied` entries below `snapshot.slot`;
4. for `Log`, indicate `Ordered` for each position from the old count to `snapshot.positions`,
   replayed from the machine; otherwise indicate `Installed { through, snapshot }`;
5. continue: the report and any later decisions follow.

A snapshot at or below `slot_out` is ignored, which also handles two peers answering one request.

### D6. Recovery

Restore the machine from `Durable.snapshot` if present (else `Default`), fold `Applied` entries with
`slot >= snapshot.slot` (an entry below it is one whose retirement was lost, and is skipped), derive
`slot_out` and `positions`, and rebuild `performed` and `decisions` from the snapshot's `dedup` and
the entries, bounded by `RETAIN` as now.

### D7. The indications and the ports

`Ind::Ordered` gains `out: M::Out`, and `Ind::Installed { through: Position, snapshot: M::Snapshot }`
is added. `TotalOrderLog` is implemented for `MultiPaxosReplica<V, Log<V>, L>` only, and serves
`Read` from the log machine; it maps `Ordered` and never sees `Installed`, since a log replica
replays. The new `ReplicatedStateMachine<V, M>` port is implemented for every `M`, with
`RsmInd::Applied { position, from, value, out }`, `Installed`, `Boundary` and `StorageScopeEnded`.
`Cmd::Read { from: M::ReadFrom }` cannot be constructed where `M` is not a log, since `ReadFrom` is
then uninhabited: a read of a non-log machine is not a log read, and the type says so.

## Risks / Trade-offs

- [A log replica's snapshot is the whole sequence, in one message] → Stated in the module and in the
  roadmap's R3 and R7; a log replica needs one only after falling past `RETAIN`.
- [A laggard asking every sweep draws a snapshot every sweep until it installs] → Bounded by the
  sweep interval and stopped by the install; the flat-send-rate test runs after the work and sees
  none. Stated.
- [A proposal of the laggard's applied more than `RETAIN` slots below the snapshot is not in `dedup`,
  so requeuing it would apply it twice] → The same scope as the existing duplicate filter: no
  duplication *within the retention window*. Requeuing outstanding proposals is required anyway, or a
  displaced command is lost silently. Stated in the departures, beside the existing weakening.
- [An install lost after the replica reported the new `slot_out`] → It is a write, so losing it is a
  lost acknowledged write and §4.3's handshake stops the replica; that is the intended outcome, and
  the reason it is not a compaction.
- [`Durable` and `Entry` change type] → No persisted data exists outside the simulator.

## Migration Plan

None outside the crate. `MultiPaxosReplica<u32>` keeps meaning the log replica.

## Open Questions

- Whether `K`'s default should scale with `RETAIN` when a test narrows the retention window. Safe to
  settle during implementation, since nothing in the specs depends on the value.
