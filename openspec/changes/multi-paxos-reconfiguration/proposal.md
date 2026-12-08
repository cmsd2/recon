## Why

Multi-Paxos's membership is fixed for the run. A member that is gone for good stays in every
majority count and every recovery handshake, so a recovering acceptor waiting for that member's
answer stays a learner for ever, and the only way to replace a dead machine is to stop the cluster.
The survey's replica carries the mechanism, the `isreconfig` branch of `propose()` and the `WINDOW`
it is guarded by, and this module kept the guard and omitted the branch. This is R2 in
`docs/roadmap.md`, and the last stated gap in the real-world set's Multi-Paxos.

## What Changes

- **A reconfiguration is a command.** It names the members of a new configuration, is decided in a
  slot `s` like any other command, and takes effect at `s + WINDOW`, as the survey has it. The layer
  above submits it through the replicated state machine port; the machine never sees it.
- **Each configuration runs its own Synod instance.** A configuration is a set of member processes,
  each colocated as §4.4 has it: replica, leader and acceptor. The replica holds one Synod instance
  per configuration still in use and routes every slot to its configuration's instance. New members
  get fresh acceptors, as Liu et al. note the source permits. This is safe because R5 means no
  proposal for a slot from `s + WINDOW` on ever reaches the old configuration, so no slot is shared.
- **The window is flushed.** When a reconfiguration is applied, the replica colocated with the old
  configuration's active leader proposes no-ops for the empty slots before `s + WINDOW`, so the new
  configuration takes effect without waiting for traffic that may never come. A no-op and a
  reconfiguration consume a slot and take no position.
- **An old configuration is retired** once this replica has applied past its last slot and its §4.2
  watermark has passed it. Its instance is dropped and its durable state retired through R1a's
  compaction.
- **Joining and leaving.** A process started as a joiner knows the configuration it is joining,
  catches up through R1b's snapshot from the members of that configuration, and takes part from
  `s + WINDOW`. A process absent from every configuration still in use has left: it reports that as
  an ending of its membership scope, and applies nothing further.
- **The recovery handshake waits for members of the configurations a process votes in**, so
  removing a dead member is what releases a recovering acceptor.
- **Both ports report membership.** A configuration taking effect, and this process leaving, are
  indications on the replicated state machine port and the log port.
- **A keyed sequence slot in the core**, so a family of children that each append, one Synod instance
  per configuration, can share the parent's one record and one sequence.
- **BREAKING (within the crate):** the replica's command, wire and durable types change shape; the
  Synod instance is a family rather than one child; `MultiPaxosReplica<u32>` still names the log
  replica, started with an initial configuration.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `consensus/multi-paxos-replica`: reconfiguration as a command; one Synod instance per
  configuration; window flushing; retirement; joining and leaving; the handshake scoped to the
  configurations a process votes in; cost and send-rate identities for a reconfiguration.
- `consensus/multi-paxos-synod`: the fixed-membership requirement is replaced by membership fixed
  per instance, with the instance's lifetime owned by the replica.
- `consensus/replicated-state-machine-port`: submitting a reconfiguration; reporting a configuration
  taking effect and this process leaving.
- `consensus/total-order-log-port`: reporting a configuration taking effect and this process
  leaving; the transcriptions never raise either.
- `protocol-core`: a keyed sequence slot, for a family of children that append.

## Impact

- `recon-core`: `store.rs` (`KeyedSeqSlot`, its store, compaction through it), `cx.rs` (composing a
  keyed appending child), `Child`.
- `recon-protocols`: `multi_paxos_replica.rs` (substantially), `multi_paxos_synod.rs` (membership per
  instance, documentation), `replicated_state_machine.rs` and `total_order_log.rs` (membership
  indications), the transcriptions' `classify` (unchanged behaviour, new variants unreachable).
- Tests: the replica suite (reconfiguration safety under competing leaders, the stranded learner
  released, joining through a snapshot, leaving, the window flushed, retirement, durability across a
  reconfiguration, cost, send rate); the core contract; the shared log suite unchanged.
- `scripts/check-durability-tests.sh`, `scripts/check-safety-tests.sh` (a mutation removing the
  `WINDOW` delay, which must break agreement).
- Documents: `README.md`, `docs/bounded-space.md`, `docs/roadmap.md`, `CLAUDE.md` (real-world set),
  module departures.
- Ordering: the R1b change (`multi-paxos-snapshot`) must be synced and archived before this one,
  since these deltas are written against the specifications it produces.
