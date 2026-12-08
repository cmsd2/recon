## Why

The Multi-Paxos replica's ordered sequence grows with the run, on disk and in memory, and a replica
that falls further behind than the retention window cannot be caught up, because what would help it
is what §4.2's collection discarded. Both module docs name a snapshot as the fix. This is R1b in
`docs/roadmap.md`; R1a supplied the storage operation it needs.

The replica has no application state to snapshot because of a departure: Figure 1's replica is
`Replica(leaders, initial_state)` and applies `op(state)`, and this module replaced that state with
the sequence itself. §4.2 already assumes the state exists and moves: replicas "can learn decisions,
and the application state that results from those decisions, from one another". So the snapshot is
not invented here. It is the page's application state, restored, and the transfer §4.2 describes.

## What Changes

- **The replica takes a state machine as a type parameter.** `MultiPaxosReplica<V, M = Log<V>, L>`
  applies each command to `M`, as Figure 1 applies `op(state)`, and the departure "state is a
  sequence" is withdrawn. `Log<V>` is the machine that keeps the sequence, so the default replica is
  today's log. `Applied` carries what `op` returned, restoring Figure 1's client response.
- **A new port for replicas whose machine is not a log.** A replicated state machine accepts a
  submission and reports each command applied, with its position, originator and result, and reports
  when a snapshot replaced a range of positions. `TotalOrderLog` is implemented only for
  `M = Log<V>`, so the shared log suite and both transcriptions are untouched.
- **Snapshots are taken as compactions.** A replica whose machine takes snapshots compacts every
  `K` applied entries: the record gains the snapshot, and applied entries below it are retired. Losing
  that compaction returns the replica to its previous snapshot and entries, a state it held. `Log`
  takes none, since its snapshot is the whole sequence and bounds nothing.
- **A laggard installs a peer's snapshot, as a counted write.** A peer asked for decisions it no longer
  holds answers with a snapshot of its current state. The laggard writes it before anything reveals
  it, because the §4.2 applied report will reveal it, then compacts its old entries away. A `Log`
  replica can now be caught up from any distance, and replays `Ordered` for the positions the snapshot
  covered; a bounded replica raises `Installed` instead.
- **A snapshot carries what the replica needs to continue**: the slot it covers, the position count,
  the machine's snapshot, and the duplicate filter for the last `RETAIN` slots.
- **The Synod core carries the snapshot** between replicas without interpreting it, as it already
  carries decisions for §4.2's catch-up.
- **BREAKING (within the crate):** `Ind::Ordered` and the replica's internal types change shape;
  `MultiPaxosReplica<u32>` still names the log replica.

## Capabilities

### New Capabilities

- `consensus/replicated-state-machine-port`: what a layer above a replicated state machine may depend
  on: submitting a command, learning each command applied with its result, and learning when a
  snapshot stood in for a range of positions.

### Modified Capabilities

- `consensus/multi-paxos-replica`: the state machine parameter; snapshots taken and installed; the
  space bound restated in terms of the machine; the catch-up that now reaches a replica past the
  retention window; which port each instantiation satisfies.
- `consensus/multi-paxos-synod`: the core carries replica-to-replica traffic it does not interpret.

## Impact

- `recon-protocols`: a new `replicated_state_machine.rs` (port, `StateMachine`, `Log`);
  `multi_paxos_replica.rs` (state machine, snapshot, install, recovery, docs and departures);
  `multi_paxos_synod.rs` (a payload parameter, defaulting to uninhabited, for the snapshot);
  `lib.rs` re-exports.
- Tests: the replica suite (snapshot, install, durability, cost, flat send rate, bounded state for a
  bounded machine); a suite for the new port; the shared log suite runs unchanged.
- `scripts/check-durability-tests.sh`: new tests registered.
- Documents: `README.md` (protocol table, port, suites), `docs/bounded-space.md` (replica row),
  `docs/roadmap.md` (R1b), and the departures in the module.
- No change to `recon-core` or `recon-sim`.
