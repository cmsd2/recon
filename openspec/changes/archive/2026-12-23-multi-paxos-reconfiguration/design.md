## Context

See `proposal.md` for why. The state this design starts from (after R1b):

- `MultiPaxosReplica<V, M, L>` holds one `Child<Synod>`, built with a fixed acceptor set from which
  the Synod builds its Ω (`multi_paxos_synod.rs:1065`). Majorities, the §4.2 quorum and the §4.3
  handshake all read that set.
- `propose()`'s `WINDOW` guard is kept and documented as a pipeline cap whose reconfiguration
  reason is deferred; the `isreconfig` branch is absent.
- The replica's record holds the core's record through a `Slot`, its accepts through a `SeqSlot`,
  and the latest snapshot. `KeyedSlot` composes a family of children that keep metadata only.
- R1b's catch-up answers a laggard with a snapshot carried as Synod cargo.

The source: van Renesse & Altinbuken (2015) §2.1 and Figure 1's `isreconfig` branch: "if s is the
index of the slot in which a new configuration is decided, it does not take effect until slot
s + WINDOW". Liu, Chand & Stoller (2019): "the new leaders can be set up with a new set of
acceptors".

## Goals / Non-Goals

**Goals:**

- Membership that changes by a decided command, safe by the window argument, with fresh acceptors
  per configuration.
- Replacing a dead member, releasing a recovering learner; joining through a snapshot; leaving
  reported as a scope ending.
- Space bounded by the configurations in use, not by how many there have been.

**Non-Goals:**

- Reconfiguring a configuration that has lost its majority. Deciding the reconfiguration needs that
  majority; the module states this limit.
- Joint consensus (Raft) or an external configuration master (Vertical Paxos). Both are departures
  from the source, recorded as alternatives.
- Changing `WINDOW` at run time.

## Decisions

### D1. A configuration is an epoch and a set of colocated members

`Config { epoch: u64, members: BTreeSet<NodeId> }`. Under §4.4 every member runs a replica, a leader
and an acceptor, so one set describes all three. The replica keeps a durable schedule,
`Vec<(Config, first_slot)>`, in its record and in its snapshot, so a joiner and a recovering process
learn it from either.

*Alternative:* the survey's configuration as leaders only, with acceptors fixed. Rejected: it cannot
replace a dead acceptor, which is the gap this change exists to close.

### D2. Commands gain an operation kind

`Command { from, cid, op: Op<V> }` with `Op::App(V)`, `Op::Reconfigure(BTreeSet<NodeId>)` and
`Op::Noop`. `perform` applies `App` to the machine and takes a position; `Reconfigure` appends to the
schedule (a write, before anything reveals it) and takes no position; `Noop` takes no position.
The duplicate filter keys on the whole command, so all three are filtered alike.

### D3. One Synod instance per configuration, and the wire says which

The replica holds `BTreeMap<Epoch, Child<Synod>>`. Its wire gains one field,
`Configured { epoch, msg }`: the instance is per-hop state, so it is the one wire field this layer
adds. A message for an epoch this process has no instance for is dropped with a note. Every message
that matters is retried by its sender, either by the Synod's retransmission or the replica's sweep,
so the drop delays and does not lose. Scope events go to every instance.

Each instance carries its own session link and Ω, as today. During an overlap a pair of processes
runs two links over one session, each tracking the session events it is handed.

*Alternative:* one Synod whose acceptor set is a function of the slot. Rejected: ballots, the
watermark and the handshake would all need a configuration dimension inside one instance, and the
source's argument would become a quorum-intersection argument it does not make.

### D4. A keyed sequence slot in the core

`KeyedSeqSlot<En, CEn, K> { wrap: fn(&K, CEn) -> En, project: fn(&En, &K) -> Option<&CEn> }`, a keyed
store combining `KeyedSlot`'s metadata half with it, `Cx::with_keyed_durable_child`, and
`Child::run_keyed_appending`. Compaction through it keeps every entry not projected to the key, as
`FullSlotStore` does for one child. The replica's record holds `synod: BTreeMap<Epoch, synod::Durable>`
and its sequence `Entry::Synod { epoch, accepted }`.

### D5. Routing, and why the window is enough

A proposal for slot `t` goes to the instance of the configuration owning `t`. `propose()` already
stops at `slot_out + WINDOW`. A reconfiguration decided at `s ≤ t − WINDOW` lies below `slot_out`
whenever `t < slot_out + WINDOW`, so it has been applied and `t`'s configuration is known. No new
guard is needed; the module states the argument.

Forwarding (§4.4) stays within an instance: a leader that cannot act forwards to the one its own
instance's Ω trusts.

### D6. Flushing the window

While a later configuration waits for its first slot, the replica whose instance for the
configuration owning `slot_out` is the active leader proposes `Noop` into every slot before that
first slot that it holds no proposal for and has no decision for. It does so on applying the
reconfiguration and on every sweep: the first version did it only on applying, and a seeded test that
crashed the old leader inside the window left the new configuration waiting for ever. Its own
commands keep their slots; only empty ones are filled. At most `WINDOW − 1` no-ops per
reconfiguration in a quiet run.

### D7. Retiring a configuration

An instance for configuration `C`, whose slots end at `e` (the next configuration's first slot), is
retired once `slot_out ≥ e` and its collection watermark is at least `e`, so `f + 1` of `C`'s members
hold every decision `C` made. Retiring drops the child and compacts: the record without `C`'s part,
`C`'s accepts retired. Losing that compaction brings back an instance whose slots are all decided,
which is safe and is retired again. A later configuration's watermark passing `e` is as good as
`C`'s own: found by a test that crashed a member inside the window, whose recovered old instance
heard no report from peers that had retired it and would otherwise have been held for ever.

### D7a. A retired configuration still answers a laggard

Found by the same seeded test: a member of both configurations that missed the reconfiguration's own
decision knows no other configuration, and once `f + 1` members retired the old one, everything it
said was dropped. A replica therefore answers a request in a configuration it has retired — a
re-proposal or a catch-up — with the decisions it still holds from the slot named, or a snapshot,
which carries the schedule. It answers through a link of its own (`tomb`), tagged with the retired
epoch, because the laggard's instance for that epoch is the only thing it can hear. Heartbeats and
reports are not requests and are dropped. The cost is bounded by the laggard's retry rate and ends
when it catches up.

A laggard must also *ask*. Found by a test that crashed the old leader in the instant it applied the
reconfiguration: the session ending took the decision for that slot on its way to one member, which
held the no-ops above it and had no proposal of its own to re-propose. Inside one configuration the
next leader's phase one would recover the slot; once it is retired everywhere else, nobody will. So a
replica holding a decision above a slot it has not heard decided asks a peer on its sweep, which
here reaches the retired-configuration answer above.

### D8. Joining and leaving

`MultiPaxosReplica::joining(me, config, timing)` starts with an instance for `config` and an empty
schedule. Each sweep it asks that instance's members for a catch-up from slot 1 until it installs a
snapshot, which carries the schedule; from then on it is an ordinary member. Its acceptor is fresh in
a fresh instance, so it may vote at once: it has nothing to forget.

A process whose schedule's needed configurations no longer include it, and whose instances are all
retired, indicates `Left { epoch }` and stops, as a storage-scope ending does.

### D9. Ports

`ReplicatedStateMachine` gains `reconfigure(members) -> Cmd`; `RsmInd` gains
`Configured { epoch, members }` and `Left { epoch }`; `LogInd` gains the same two. The transcriptions'
`classify` is untouched because they never produce them. The replica indicates `Configured` when it
applies the last slot of the old configuration, before the first command of the new.

### D10. The safety guard's mutation

`--features replica-reconfigure-at-once` makes a reconfiguration own slots from `s + 1`.
`scripts/check-safety-tests.sh` gains the replica suite and this mutation, registered to a hand-driven
test in which a proposal for slot `s + 1` is in flight to the old configuration's leader when the
reconfiguration is applied. Under the mutation both instances decide `s + 1`, differently.

## Risks / Trade-offs

- [The replica's restructuring is large] → Tasks are ordered so the family of instances lands first
  with a single configuration, and the whole existing suite must stay green before reconfiguration
  begins.
- [Two links per pair during an overlap] → Bounded by the window and retirement; the send-rate test
  covers a run with several reconfigurations.
- [A removed live process keeps serving until its configuration retires] → The price of not shortening
  the old configuration's majority while it still decides; stated.
- [A joiner started long before the reconfiguration is decided] → Its messages for an unknown epoch
  are dropped and retried; stated, and covered by a test that starts the joiner first.

## Migration Plan

None outside the crate. `MultiPaxosReplica::new(me, peers, timing)` keeps its signature and builds
configuration epoch 0 from `peers`.

## Open Questions

- Whether `Configured` should also carry the first slot it owns. Safe to settle in implementation;
  no requirement depends on it.
