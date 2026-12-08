//! The Multi-Paxos replica: slots become positions, and each decided command is applied to a state
//! machine.
//!
//! **Status: implementation. Space: the bookkeeping is bounded — `decisions` and `performed` by a
//! retention window, `requests` and `proposals` by `WINDOW` — and the application state is the
//! machine's. A replica whose machine takes snapshots is bounded by its machine: in memory the
//! machine's state, on disk its latest snapshot and at most the snapshot interval's worth of applied
//! entries after it, plus the core's accepts above its watermark and whatever was retired within the
//! collection delay. The default machine, [`Log`], is the ordered sequence, takes no snapshot, and
//! grows with the run for that reason and no other. Membership changes by reconfiguration, and the
//! consensus instances and schedule a replica holds are bounded by the configurations still in use,
//! not by how many there have been.**
//!
//! §4.2 is applied, and it is worth being clear which half. The section separates state that is
//! *unnecessary* — the leader's and acceptor's, collected below a watermark once `f + 1` replicas
//! have applied past it, which is [`crate::multi_paxos_synod`]'s — from state that is
//! **unavoidable**, which is this module's:
//!
//! > because commands may be decided in multiple slots, replicas each maintain a set of all
//! > decisions to filter out such duplicates. In practice, it is often sufficient if such
//! > information is only kept for a certain amount of time, making the probability of duplicate
//! > execution negligible.
//!
//! So the filter is bounded by a **retention window** rather than by the watermark beneath it, and
//! the reason is worth stating because using the watermark is the obvious wrong move: that
//! watermark says `f + 1` replicas have *applied* up to a slot, which says nothing whatever about
//! whether a command decided below it may be decided again above it. A duplicate filter has to
//! outlive every slot a duplicate could span, and no watermark bounds that.
//!
//! **What that weakens, stated rather than discovered.** "A command decided in two slots takes one
//! position" holds *within the retention window*. A duplicate arriving more than [`RETAIN`] slots
//! after the first would take a second position. As things stand that is a weakening of something
//! unreachable — a command is minted at one replica and occupies one slot at a time, so a duplicate
//! needs the client-retry deployment this port does not have — but it is the honest bound and it is
//! in the specification.
//!
//! **The application state is the machine's, and the log machine is exempt.** A log grows with what
//! is appended to it; that is the data, and a log that discarded its entries would not be one. Any
//! other machine is bounded by snapshots — see the section on them below.
//!
//! # Source
//!
//! van Renesse, R. and Altinbuken, D. (2015) 'Paxos Made Moderately Complex', *ACM Computing
//! Surveys*, 47(3), pp. 1–36 — §2.1 and **Figure 1**, "Pseudocode for a replica", page 42:6.
//!
//! **Not** van Renesse, R. (2011), the Cornell technical report of the same title. The two differ
//! here more than anywhere else in the algorithm: the report's replica keeps a single `slot num`
//! and its `propose(p)` searches for the lowest slot not already proposed or decided, with no
//! window at all. The survey splits that into `slot_in` and `slot_out` and adds `WINDOW`, which is
//! the version transcribed below. A reader checking this code against a page needs to know which
//! page.
//!
//! ```text
//! process Replica(leaders, initial_state)
//!   var state := initial_state, slot_in := 1, slot_out := 1;
//!   var requests := ∅, proposals := ∅, decisions := ∅;
//!
//!   function propose()
//!     while slot_in < slot_out + WINDOW ∧ ∃c : c ∈ requests do
//!       if ∃op : ⟨slot_in − WINDOW, ⟨·, ·, op⟩⟩ ∈ decisions ∧ isreconfig(op) then
//!         leaders := op.leaders;
//!       end if
//!       if ∄c' : ⟨slot_in, c'⟩ ∈ decisions then
//!         requests := requests \ {c};
//!         proposals := proposals ∪ {⟨slot_in, c⟩};
//!         ∀λ ∈ leaders : send(λ, ⟨propose, slot_in, c⟩);
//!       end if
//!       slot_in := slot_in + 1;
//!     end while
//!   end function
//!
//!   function perform(⟨κ, cid, op⟩)
//!     if (∃s : s < slot_out ∧ ⟨s, ⟨κ, cid, op⟩⟩ ∈ decisions) ∨ isreconfig(op) then
//!       slot_out := slot_out + 1;
//!     else
//!       ⟨next, result⟩ := op(state);
//!       atomic
//!         state := next; slot_out := slot_out + 1;
//!       end atomic
//!       send(κ, ⟨response, cid, result⟩);
//!     end if
//!   end function
//!
//!   for ever
//!     switch receive()
//!       case ⟨request, c⟩ :
//!         requests := requests ∪ {c};
//!       end case
//!       case ⟨decision, s, c⟩ :
//!         decisions := decisions ∪ {⟨s, c⟩};
//!         while ∃c' : ⟨slot_out, c'⟩ ∈ decisions do
//!           if ∃c'' : ⟨slot_out, c''⟩ ∈ proposals then
//!             proposals := proposals \ {⟨slot_out, c''⟩};
//!             if c'' ≠ c' then
//!               requests := requests ∪ {c''};
//!             end if
//!           end if
//!           perform(c');
//!         end while
//!       end case
//!     end switch
//!     propose();
//!   end for
//! end process
//! ```
//!
//! # The invariants, quoted
//!
//! - **R1**: "There are no two different commands decided for the same slot:
//!   `∀s, ρ1, ρ2, c1, c2 : ⟨s, c1⟩ ∈ ρ1.decisions ∧ ⟨s, c2⟩ ∈ ρ2.decisions ⇒ c1 = c2`." Held by the
//!   child, not here: it is the Synod protocol's S1, and this layer relies on it rather than
//!   enforcing it. What this layer does is not break it — `decisions` never
//!   replaces an entry.
//! - **R2**: "All commands up to `slot out` are in the set of decisions:
//!   `∀ρ, s : 1 ≤ s < ρ.slot out ⇒ ∃c : ⟨s, c⟩ ∈ ρ.decisions`." Held because `slot_out` advances
//!   only inside `perform`, which the drain loop calls only for a slot that has a decision.
//! - **R3**: "For all replicas ρ, `ρ.state` is the result of applying the commands
//!   `⟨s, cs⟩ ∈ ρ.decisions` to `initial state` for all `s` up to `slot out`, in order of slot
//!   number." Here `state` is the ordered sequence — see the departures — so R3 is the statement
//!   that the sequence is exactly the decided commands below `slot_out`, in slot order, minus the
//!   ones `perform` skipped as already applied.
//! - **R4**: "For each ρ, the variable `ρ.slot out` cannot decrease over time." Structural: the
//!   only assignment is `+= 1`.
//! - **R5**: "A replica proposes commands only for slots for which it knows the configuration:
//!   `∀ρ : ρ.slot in < ρ.slot out + WINDOW`." The `while` guard in `propose`, kept although the
//!   reason for it is not — see below.
//!
//!   **The formula and the sentence beside it do not say quite the same thing, and the code
//!   follows the sentence.** `propose`'s loop tests `slot_in < slot_out + WINDOW` at the top and
//!   increments `slot_in` at the bottom, so an exit with requests still queued leaves
//!   `slot_in = slot_out + WINDOW` exactly — the strict inequality does not hold of the variable
//!   between the loop ending and `slot_out` next advancing. What does hold, always, is the English:
//!   every slot ever *proposed for* is below `slot_out + WINDOW` at the moment of proposing, since
//!   the guard is checked before the slot is used. The suite asserts that form over
//!   [`MultiPaxosReplica::proposed_slots`] and the loop's own `≤` over the variable, rather than
//!   asserting a formula the page's own pseudocode breaks.
//!
//! # Where each part of Figure 1 went
//!
//! | Figure 1 | Here |
//! |---|---|
//! | `Replica(leaders, initial_state)`, `var state := initial_state` | the type parameter `M`: a [`StateMachine`], whose `Default` is `initial_state`; [`Log`] by default |
//! | `slot_in`, `slot_out` | fields, counting slots |
//! | `requests`, `proposals`, `decisions` | fields; `decisions` is append-only, as the page has it |
//! | `function propose()` | `transfer` plus the send loop in `pump` |
//! | the `isreconfig` branch in `propose()` | the schedule: `config_of(slot_in)` names the configuration whose leaders the page would switch to; see the section on reconfiguration |
//! | `function perform()` | `perform`; `op(state)` is [`StateMachine::apply`] |
//! | `case ⟨request, c⟩` | [`Cmd::Append`], the port's own |
//! | `case ⟨decision, s, c⟩` | the child's [`crate::multi_paxos_synod::Ind::Decision`] |
//! | `∀λ ∈ leaders : send(λ, ⟨propose, …⟩)` | a call into the child, per §4.4 |
//! | `send(κ, ⟨response, cid, result⟩)` | [`Ind::Ordered`]'s `out`, at every replica, with `from` naming `κ` |
//!
//! # Departures from the page
//!
//! - **Withdrawn: "`state` is a sequence, and there is no `op(state)`".** This module used to
//!   replace Figure 1's application state with the ordered sequence, because the only port it
//!   satisfied was a log. It now takes the application as a type parameter, as the page's
//!   `Replica(leaders, initial_state)` does, and applies `op(state)` in `perform`. The log is the
//!   default machine, so a replica named without one is the log it was, and only that replica
//!   satisfies [`crate::total_order_log::TotalOrderLog`]; every replica satisfies
//!   [`ReplicatedStateMachine`]. §4.2 had assumed the state all along: "replicas can learn
//!   decisions, and the application state that results from those decisions, from one another".
//!
//! - **`∀λ ∈ leaders : send(λ, ⟨propose, s, c⟩)` is a call into the child.** §4.4: "each machine
//!   that runs a replica also runs a leader… the replica can send a proposal for a particular slot
//!   to its local leader". So `leaders` is not a set here, it is one child, and the fan-out to
//!   remote leaders is the child's forwarding rather than this layer's broadcast. That is what lets
//!   this module hold no link, no broadcast and no wire of its own; the cost is in
//!   [`crate::multi_paxos_synod`]'s own documentation, and it is that proposal *delivery* now rests
//!   on the leader detector.
//!
//! - **The already-decided check is indexed rather than scanned.** The page writes
//!   `∃s : s < slot_out ∧ ⟨s, ⟨κ, cid, op⟩⟩ ∈ decisions`, a scan of every decision below
//!   `slot_out`. `performed` is exactly that set — `perform` runs once per slot in slot order, so
//!   what it has seen *is* `{decisions[s] : s < slot_out}` — and membership answers the same
//!   question in log time. It grows the same unbounded way `decisions` does, so it changes nothing
//!   about the space statement above.
//!
//! - **`requests` is a queue, where the page says "any command".** `∃c : c ∈ requests` picks an
//!   arbitrary member. FIFO is a refinement rather than a departure in the strict sense, but it is
//!   worth naming because it is what stops a command being passed over for ever while later ones
//!   are proposed — the page leaves that to whoever implements the choice.
//!
//! - **`WINDOW` has both of its reasons.** In the source the window exists because a
//!   reconfiguration decided in slot `s` takes effect at `s + WINDOW`, so a replica may not propose
//!   past the last slot whose configuration it knows. That reason now applies, and it is the safety
//!   argument for reconfiguration below. The guard also caps how far the pipeline runs ahead.
//!
//! - **§4.2's periodic report, and the catch-up that pays for collecting.** A replica tells the
//!   consensus beneath it how far it has applied, periodically and not as a consequence of doing
//!   work — a replica applying nothing is the one whose position others most need, and a report
//!   riding its own traffic would fall silent exactly then.
//!
//!   Collecting at `f + 1` means `f` correct replicas may be behind, and what would have helped
//!   them is what was collected. §4.2's own remedy is that "replicas can learn decisions […] from
//!   one another", so a replica whose proposal is refused as collected asks a peer, and the peer
//!   answers from *its* `decisions` — the one place that still holds them. A replica further behind
//!   than [`RETAIN`] used to be stranded there, because nobody holds those decisions any more; it
//!   is now answered with a snapshot instead — see below.
//!
//! - **The fourth liveness violation, and its fix.** Liu, Y.A., Chand, S. and Stoller, S.D. (2019)
//!   'Moderately Complex Paxos Made Simple', PPDP '19, is the cross-check this module's source is
//!   read against. Its fourth liveness violation is this layer's: if no decision arrives for a
//!   slot, `slot_out` stops moving, `WINDOW` fills, `slot_in` stops advancing and the replica
//!   wedges — with nothing on the page to get it out, because Figure 1 acts only on messages that
//!   arrive. The fix has two halves, and the other one is the leader's: a proposal outstanding
//!   longer than `repropose_after` is proposed **again for the same slot**,
//!   and a leader that has seen the slot decided answers with the decision rather than dropping
//!   the repeat. Re-proposing into a *new* slot instead would leave the old one unfilled for ever,
//!   which is the wedge itself.
//!
//!   The replica does not try to tell why a decision has not come. The proposal may have been
//!   forwarded to a process that has crashed, the decision may have been lost at a session ending,
//!   or consensus for the slot may simply still be running. Every case is answered by the same
//!   message and none is made unsafe by asking: where the slot is open the leader's `∄c'` guard
//!   drops the repeat, where the proposal was lost the repeat is the first the leader hears of it,
//!   and where the slot is decided the leader answers. So the threshold can be generous and wrong
//!   without being unsafe. The one thing it must not be is absent.
//!
//! # A position is not a slot
//!
//! [`Position`] and [`Slot`] are both `u64` and are **not** interchangeable. Slots count from 1;
//! `Position::START` is 0. More importantly `perform` skips a command already applied at a lower
//! slot, so a slot can pass without a position being taken — the two diverge by exactly the number
//! of commands decided more than once. `Position(slot)` is right until the first duplicate and then
//! silently wrong, which is why `a_command_decided_in_two_slots_takes_one_position` drives that case
//! deliberately rather than waiting for a run to produce it.
//!
//! # Scope
//!
//! This layer bridges nothing. A session ending reaches it from the child and is propagated in its
//! own indications: its redundancy is the child's, and the child's is the other processes rather
//! than anything that outlives a session. See `docs/conditional-guarantees.md`.
//!
//! # §4.3: the sequence survives a restart
//!
//! A process that returns with every write its storage acknowledged resumes the sequence it had
//! served: each applied entry is appended to the durable sequence **before** `Ordered` is
//! indicated, so a read after a restart extends what was served before it and never shortens it.
//! Each configuration's consensus core's record is a keyed part of this one — a [`KeyedSlot`] for its
//! rewritten half and a [`KeyedSeqSlot`] for its appended accepts — so there is one record and one
//! sequence beneath all of them, a crash cannot land between the parent's write and a child's, and the
//! order between an applied entry and an accept is the store's rather than one reconstructed at
//! recovery.
//!
//! Recovery derives `slot_out` from the last applied entry, rebuilds the duplicate filter and
//! `decisions` from the retained tail, writes a new **incarnation**, and — once the core beneath
//! reports that every member has answered its announcement — asks a peer for what was decided
//! meanwhile, through the catch-up §4.2 already needed. A slot the replica *skipped* as a duplicate
//! after its last applied entry leaves no record, so `slot_out` may come back low by that many;
//! the decisions for those slots are fetched again and skipped again, within the retention window,
//! which is stated rather than fixed because a record per skip would be a write per duplicate.
//!
//! **The request identifier is scoped by the incarnation.** `cid` is `(incarnation, seq)`, where
//! the incarnation is written once at each recovery and `seq` is a volatile counter. The append
//! path carries no write for the identifier, and a recovered replica cannot mint one a peer's
//! duplicate filter has seen — which would drop its genuinely new append as a repeat. This is the
//! audit's recurring bug, a durable filter keyed by a volatile counter, closed here.
//!
//! **The core compacts through this record.** Each watermark advance beneath is one compaction of
//! this replica's store: the core's part of the record replaced, its accepts below the watermark
//! retired, and every applied entry kept, since the core cannot name an entry that is not its own.
//! A compaction is not a write this process announces, and losing one returns the core to the
//! watermark and accepts it held before, which this layer's recovery reads exactly as it reads any
//! other restart. The applied entries are this layer's, and are bounded by its own snapshots.
//!
//! What this layer cannot bridge, it propagates: a storage scope ending raised by the core beneath
//! — a member witnessed a write this process no longer has — is raised again as
//! [`Ind::StorageScopeEnded`], and this replica applies nothing further. A gap larger than any peer
//! retains is closed by installing a peer's snapshot.
//!
//! # Reconfiguration: the `isreconfig` branch, and one Synod instance per configuration
//!
//! The survey: "a client can propose a special reconfiguration command, which is decided in a slot
//! just like any other command. However, if s is the index of the slot in which a new configuration
//! is decided, it does not take effect until slot s + WINDOW." A configuration here is a set of
//! members, each colocated as §4.4 has it — replica, leader and acceptor — and Liu, Chand & Stoller
//! (2019) note that "the new leaders can be set up with a new set of acceptors". So each
//! configuration runs its **own** Synod instance, with fresh acceptors, ballots, watermark and Ω, and
//! the replica sends each proposal to the instance of the configuration owning its slot.
//!
//! **Why that is safe, which is the window.** `propose()` proposes for `slot_in` only while
//! `slot_in < slot_out + WINDOW`. A reconfiguration decided at `s ≤ slot_in − WINDOW` is then below
//! `slot_out`, so this replica has applied it and knows `slot_in`'s configuration. No proposal for a
//! slot a new configuration owns ever reaches the old one, so no slot is decided by two instances,
//! and no intersection between their acceptor sets is needed. `two_configurations_never_decide_one_slot`
//! holds back one decision to build the schedule this rules out, and the safety guard's
//! `replica-reconfigure-at-once` shows the same schedule deciding one slot twice without the window.
//!
//! **Filling the window.** Until slots `s + 1 … s + WINDOW − 1` are decided the new configuration
//! cannot take effect, and a quiet run may never decide them. The replica colocated with the active
//! leader of the configuration owning `slot_out` proposes a no-op for each empty one — when the
//! reconfiguration is applied, and on every sweep, because that leader may crash inside the window.
//! No-ops and reconfigurations take a slot and no position, and the machine never sees them.
//!
//! **Retiring.** An old configuration's instance is dropped, and its record and accepts retired by
//! compaction, once this replica has applied its last slot and a collection watermark — its own, or
//! a later configuration's — has passed it, so that `f + 1` replicas hold every decision it made.
//!
//! **What retiring obliges.** Up to `f` members may still be behind, and one that missed the
//! reconfiguration's own decision knows no other configuration to speak. So a request received in a
//! configuration this process has retired — a re-proposal or a catch-up — is answered with the
//! decisions still held, or a snapshot, which carries the schedule, through a link of this layer's
//! own tagged with the retired epoch. And a replica holding a decision above a slot it has not heard
//! decided asks a peer on its sweep, since inside one configuration the next leader's phase one would
//! have recovered that slot, and once it is retired everywhere else nobody will. Both were found by
//! seeded tests that crashed the old leader inside the window.
//!
//! **Joining and leaving.** A joiner is started with the configuration it joins, asks its members for
//! a snapshot, and takes part from then on. A process in no configuration it still serves — after a
//! reconfiguration that omits it, once its old configuration is retired — raises [`Ind::Left`], the
//! end of its membership scope, and applies nothing further.
//!
//! **What it cannot do.** Deciding a reconfiguration needs the old configuration's majority, so a
//! configuration that has already lost its majority cannot be reconfigured. And a member gone for good
//! keeps a recovering one a learner in the old configuration's instance until a reconfiguration
//! removes it — which is the remedy: the new instance waits only for its own members.
//!
//! # Snapshots: §4.2's application state, written down and sent
//!
//! The source names the state that moves between replicas and leaves its form open. Here it is a
//! [`Snapshot`]: the slot it covers, the position count (positions and slots differ by the commands
//! decided twice), the machine's [`StateMachine::Snapshot`], and the decisions for the [`RETAIN`]
//! slots below it — the duplicate filter, without which a command decided again just above the
//! snapshot would be applied twice by a replica that never saw it applied the first time.
//!
//! **Taken, as a compaction.** A replica whose machine takes snapshots
//! ([`StateMachine::SNAPSHOTS`]) records one every [`SNAPSHOT_EVERY`] applied entries and retires the
//! applied entries it covers, in one compaction that changes nothing in the record but the snapshot.
//! Losing it leaves the previous snapshot and the entries after it — a state this replica held — so
//! it is safe to lose, which is the obligation a compaction carries. [`Log`] takes none: its
//! snapshot is the whole sequence, so taking one would rewrite everything and bound nothing.
//!
//! **Installed, as a write.** A replica asked for decisions from below everything it still holds
//! answers with a snapshot of its *current* state, carried by the core beneath as cargo it does not
//! read, then the decisions above it. The replica that receives it writes it into its record as an
//! acknowledged write, *then* retires its own applied entries below it by compaction. The install
//! is a write and not a compaction because the periodic report of how far this replica has applied
//! will reveal the jump: leaders counting it among the `f + 1` that hold a slot must be able to rely
//! on that after a restart. Losing the retiring compaction is harmless, since recovery skips applied
//! entries below the snapshot. A snapshot at or below how far this replica has applied is ignored.
//!
//! **What the layer above is told.** A log replica replays an `Ordered` for every position the
//! snapshot covered, from the commands it holds, so a reader of the log port still sees every
//! position. Any other replica raises [`Ind::Installed`] naming the first position after it: the
//! positions it covered arrive as state, and continuing silently from a later position would absorb
//! the end of the guarantee that every position is reported.
//!
//! **One more weakening, in the same scope as the duplicate filter.** A proposal of this replica's
//! still outstanding for a slot below an installed snapshot was decided one way or the other, and
//! this replica will never hear which. If its command is in the snapshot's duplicate filter it is
//! done; otherwise it is put back and proposed again, as Figure 1 puts back a displaced command. A
//! command applied more than [`RETAIN`] slots below the snapshot is not in the filter and would be
//! applied a second time — the retention window's existing scope, extended to this path, and stated
//! here rather than discovered.
//!
//! **Its size is stated, not bounded.** A snapshot is one message. For a bounded machine that is
//! small; for [`Log`] it is the whole sequence, sent only to a replica that fell past the retention
//! window. Measuring it is R3 in `docs/roadmap.md`, and limiting it R7.

use core::fmt::Debug;
use core::time::Duration;
use recon_core::{
    Child, KeyedSeqSlot, KeyedSlot, NodeId, Position, ProtoCx, Protocol, Time, TimerId,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::Timing;
use crate::link::{Boundary, LinkInd, VolatileLink};
use crate::multi_paxos_synod::{self as synod, Accepted, MultiPaxosSynod, Slot, SynodMsg};
use crate::replicated_state_machine::{
    Installed, Log, ReplicatedStateMachine, RsmInd, StateMachine,
};
use crate::session_link::SessionLink;
use crate::total_order_log::{LogInd, TotalOrderLog};

/// How many decided slots a replica keeps for the duplicate filter — §4.2's retention window.
///
/// Generously more than [`WINDOW`], because the filter has to outlive every slot a duplicate could
/// span and the window only bounds how far ahead proposals may run. See
/// `MultiPaxosReplica::retain`.
pub const RETAIN: Slot = 64;

/// How far `slot_in` may run ahead of `slot_out` — the source's `WINDOW`, and how many slots after
/// the one deciding it a reconfiguration takes effect.
///
/// Large enough that several commanders run at once, which is what makes out-of-order decisions
/// ordinary rather than incidental, and small enough that a stalled slot is visibly a stall.
pub const WINDOW: Slot = 8;

/// How many entries a replica whose machine takes snapshots applies between them, by default.
///
/// Half of [`RETAIN`]. The interval bounds the applied entries on disk; it does not constrain
/// catch-up, because a replica answers a laggard with a snapshot of its *current* state rather than
/// its last one taken.
pub const SNAPSHOT_EVERY: u64 = 32;

/// A configuration's number. The first is zero; each reconfiguration's is one more than the one it
/// replaces.
pub type Epoch = u64;

/// The members of a configuration, each colocated as §4.4 has it: a replica, a leader and an
/// acceptor. One set describes all three.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Config {
    pub epoch: Epoch,
    pub members: BTreeSet<NodeId>,
}

/// What a command says. Figure 1's `op`, plus the two operations the replica keeps for itself: the
/// survey's reconfiguration, and the no-op that fills a window so a reconfiguration takes effect
/// in a run with nothing else to say.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Op<V> {
    /// Applied to the state machine, taking a position.
    App(V),
    /// `isreconfig(op)`: a new configuration with these members. Takes a slot and no position, and
    /// the machine never sees it.
    Reconfigure(BTreeSet<NodeId>),
    /// Fills a slot. Takes no position.
    Noop,
}

/// The source's `c = ⟨κ, cid, op⟩`: who asked, which request of theirs it is, and what it says.
///
/// Both identifying halves are load-bearing. `from` is what the port's
/// [`LogInd::Ordered`] reports, and the page carries it for the same reason — the reply goes back
/// to `κ`. `cid` is what keeps two appends of the same value from collapsing into one: `perform`
/// skips a command it has already applied, and without `cid` a client appending `7` twice would see
/// one entry.
///
/// **`cid` is scoped by a durable incarnation.** An identifier that crosses the wire outlives the
/// handler that minted it, so its generator is state with a scope; a volatile counter alone would
/// be re-minted after a restart and a genuinely new request taken for one already applied. The
/// incarnation is written once per recovery — see the module documentation — and the counter within
/// it costs no write at all.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Command<V> {
    /// `κ` — the process that appended it.
    pub from: NodeId,
    /// `cid` — which request of that process's this is, across its restarts.
    pub cid: RequestId,
    /// `op` — what the command says.
    pub op: Op<V>,
}

/// `cid`, as `⟨incarnation, seq⟩`: the incarnation is durable and written once per recovery, the
/// sequence number within it is volatile. Ordered lexicographically, so a later incarnation's
/// requests sort after an earlier one's, which nothing here relies on but which reads correctly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Default)]
pub struct RequestId {
    pub incarnation: u64,
    pub seq: u64,
}

/// The application state at a slot, with what a replica needs to carry on from it.
///
/// `slot` is the first slot it does not cover and `positions` the first position, which differ by
/// the commands decided more than once and by the reconfigurations and no-ops. `dedup` is the
/// decisions for the [`RETAIN`] slots below `slot`: without it a command decided again just above
/// the snapshot would be applied twice by a replica that installed this and never saw the first
/// application. `schedule` is every configuration still owning a slot, with the first slot each
/// owns, so a joiner or a laggard learns the membership with the state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot<V, S> {
    pub slot: Slot,
    pub positions: u64,
    pub state: S,
    pub dedup: Vec<(Slot, Command<V>)>,
    pub schedule: Vec<(Config, Slot)>,
}

/// What a replica over machine `M` ships to a laggard.
pub type Cargo<V, M> = Snapshot<V, <M as StateMachine<V>>::Snapshot>;

/// This replica's rewritten record — §4.3: its incarnation, each configuration's consensus core's
/// record as a keyed part of it, the latest snapshot it took or installed, and how far its old
/// configurations have been retired.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Durable<V, S> {
    /// Written once per recovery, so that a request identifier is never minted twice.
    pub incarnation: u64,
    /// Each configuration's core's record, by epoch. Written by the core, through [`synod_slot`],
    /// and carried across untouched when this layer writes its own part.
    pub synod: BTreeMap<Epoch, synod::Durable>,
    /// The application state as of the last snapshot. Taken ones arrive by compaction; installed
    /// ones by an acknowledged write, because the report of how far this replica has applied
    /// reveals them.
    pub snapshot: Option<Snapshot<V, S>>,
    /// Every configuration below this epoch is retired here: its instance is gone and its records
    /// with it. Written by the compaction that retires one, so losing it brings the instance back,
    /// all of its slots decided, to be retired again.
    pub retired_below: Epoch,
}

impl<V, S> Default for Durable<V, S> {
    fn default() -> Self {
        Durable { incarnation: 0, synod: BTreeMap::new(), snapshot: None, retired_below: 0 }
    }
}

/// One record in the durable sequence: an entry this replica applied, or an accept one of its
/// configurations' cores made. **One sequence**, so the order between them is the store's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Entry<V> {
    /// `perform` applied `command` at `slot`. Appended before anything reveals it — an `Ordered`, a
    /// configuration taking effect.
    Applied { slot: Slot, command: Command<V> },
    /// The accept record of the core of configuration `epoch`, in this layer's vocabulary.
    Synod { epoch: Epoch, accepted: Accepted<Command<V>> },
}

/// Where each configuration's core's rewritten record sits inside this one.
pub fn synod_slot<V: Clone, S: Clone>() -> KeyedSlot<Durable<V, S>, synod::Durable, Epoch> {
    KeyedSlot {
        read: |p, e| p.synod.get(e),
        write: |p, e, c| {
            let mut whole = p.cloned().unwrap_or_default();
            whole.synod.insert(*e, c);
            whole
        },
    }
}

fn wrap_synod<V>(epoch: &Epoch, accepted: Accepted<Command<V>>) -> Entry<V> {
    Entry::Synod { epoch: *epoch, accepted }
}

fn project_synod<'a, V>(entry: &'a Entry<V>, want: &Epoch) -> Option<&'a Accepted<Command<V>>> {
    match entry {
        Entry::Synod { epoch, accepted } if epoch == want => Some(accepted),
        _ => None,
    }
}

/// Where each configuration's core's accept records sit inside this sequence.
pub fn synod_entries<V>() -> KeyedSeqSlot<Entry<V>, Accepted<Command<V>>, Epoch> {
    KeyedSeqSlot { wrap: wrap_synod, project: project_synod }
}

/// What the Synod protocol beneath carries for this layer: commands, and this layer's snapshots as
/// cargo it does not read.
pub type Carried<V, M = Log<V>> = SynodMsg<Command<V>, Cargo<V, M>>;

/// The consensus this layer runs one instance of per configuration. A type alias rather than a
/// parameter: the replica is the half of Multi-Paxos that Figure 1 describes, and the other half is
/// what it is.
pub type Synod<V, M, L> = MultiPaxosSynod<Command<V>, Cargo<V, M>, L>;

/// One configuration's traffic. The epoch is the one wire field this layer adds, and it is per-hop
/// state: which of this process's instances a message is for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tagged<M> {
    pub epoch: Epoch,
    pub msg: M,
}

/// Requests from the layer above.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd<V, R = Position> {
    /// `case ⟨request, c⟩` — submit `value` to be applied everywhere.
    Append(V),
    /// Submit a new configuration with these members, decided like any other command and taking
    /// effect `WINDOW` slots after the slot that decides it.
    Reconfigure(BTreeSet<NodeId>),
    /// Read the ordered sequence from `from` onwards. The page has no such request; see the log
    /// port's documentation. `R` is the machine's [`StateMachine::ReadFrom`], uninhabited for a
    /// machine that is not a log, so a read of one cannot be constructed.
    Read { from: R },
}

/// Indications to the layer above.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ind<V, O = (), I = crate::replicated_state_machine::NoInstall> {
    /// A command took its place in the agreed sequence and was applied, returning `out` — the page's
    /// `op(state)` and the `⟨response, cid, result⟩` it sends `κ`.
    Ordered { position: Position, from: NodeId, value: V, out: O },
    /// A peer's snapshot replaced every position below `through`, and this is what the machine
    /// reports of it. Uninhabited for the log machine, which replays `Ordered` instead.
    Installed { through: Position, install: I },
    /// The answer to a [`Cmd::Read`].
    Contents { from: Position, entries: Vec<V> },
    /// Configuration `epoch` now owns the slots: raised after the last command of the one before it
    /// and before the first of its own.
    Configured { epoch: Epoch, members: BTreeSet<NodeId> },
    /// This process is in no configuration it still serves. The end of its membership scope:
    /// propagated, and nothing further is applied.
    Left { epoch: Epoch },
    /// The scope with `peer` ended at `epoch`, as a Synod instance beneath reported it.
    ///
    /// Propagated rather than absorbed: this layer holds no redundancy that outlives a session.
    SessionEnded { peer: NodeId, epoch: u64 },
    /// A scope with `peer` is in force at `epoch`.
    SessionEstablished { peer: NodeId, epoch: u64 },
    /// `peer`'s storage scope ended: a member witnessed a write it no longer has. If `peer` is this
    /// process, it has stopped. Propagated from the core beneath, never absorbed.
    StorageScopeEnded { peer: NodeId },
}

/// A replica's indication over machine `M`.
pub type IndOf<V, M> = Ind<V, <M as StateMachine<V>>::Out, <M as StateMachine<V>>::Install>;

type SynodCmd<V, M> = synod::Cmd<Command<V>, Cargo<V, M>>;
type SynodInd<V, M> = synod::Ind<Command<V>, Cargo<V, M>>;

/// A replicated state machine built on Multi-Paxos: one consensus instance per configuration, each
/// deciding the slots its configuration owns under a stable leader, applying each decided command
/// to `M`.
#[derive(Debug)]
pub struct MultiPaxosReplica<
    V: Clone + Ord + Debug + Serialize + DeserializeOwned,
    M: StateMachine<V> = Log<V>,
    L: VolatileLink<Carried<V, M>> = SessionLink<Carried<V, M>>,
> {
    me: NodeId,
    /// `slot_in` — the next slot this replica will propose for.
    slot_in: Slot,
    /// `slot_out` — the next slot this replica will apply. Never decreases; R4.
    slot_out: Slot,
    /// `requests` — appended and not yet given a slot. A queue rather than a set; see the
    /// departures.
    requests: VecDeque<Command<V>>,
    /// `proposals` — given a slot and not yet applied.
    proposals: BTreeMap<Slot, Command<V>>,
    /// `decisions` — a slot's command never changes, because R1 says there is only one. Bounded by
    /// the retention window below `slot_out`; see `forget_below`.
    decisions: BTreeMap<Slot, Command<V>>,
    /// `state` — Figure 1's application, which every replica drives through the same commands.
    machine: M,
    /// How many application commands have been applied, here or within a snapshot: the next
    /// [`Position`].
    positions: u64,
    /// `{decisions[s] : s < slot_out}` within the retention window, indexed. See the departures.
    performed: BTreeSet<Command<V>>,
    /// Entries applied since the last snapshot this replica took or installed.
    since_snapshot: u64,
    /// How many entries to apply between snapshots, for a machine that takes them.
    snapshot_every: u64,
    /// `cid`'s durable half, written once per recovery — see [`RequestId`].
    incarnation: u64,
    /// `cid`'s volatile half, within the incarnation.
    seq: u64,
    /// `WINDOW`.
    window: Slot,
    /// Recovered, and not yet told by the core beneath that every member has answered; or told,
    /// and still asking a peer for what was decided meanwhile; or joining, and not yet caught up.
    catching_up: bool,
    /// The core beneath reported that a member witnessed a write this process no longer has, or this
    /// process has left. This replica applies nothing further.
    stopped: bool,

    // ---- configurations ----
    /// Every configuration still owning a slot, with the first slot it owns, in order. Empty for a
    /// joiner until its first snapshot.
    schedule: Vec<(Config, Slot)>,
    /// The configuration a joiner was started with, before a snapshot tells it where that
    /// configuration's slots begin.
    joining: Option<Config>,
    /// One consensus instance per configuration this process is a member of and still needs.
    synods: BTreeMap<Epoch, Child<Synod<V, M, L>>>,
    /// Every configuration below this epoch has been retired here.
    retired_below: Epoch,
    /// The latest configuration whose taking effect has been indicated.
    announced: Option<Epoch>,
    /// Commands for an instance, made while applying, for `pump` to deliver.
    outbox: Vec<(Epoch, SynodCmd<V, M>)>,
    /// What a new instance is built with.
    timing: Timing,
    make_link: fn() -> L,
    /// A link of this layer's own, kept only to answer a laggard still speaking a configuration this
    /// process has retired. See `answer_retired`.
    tomb: Child<L>,

    // ---- the fourth liveness violation ----
    /// When each outstanding proposal was last handed to the child.
    proposed_at: BTreeMap<Slot, Time>,
    /// How long a proposal may be outstanding before it is proposed again for the same slot.
    repropose_after: Duration,
    /// How often the outstanding set is swept.
    sweep_every: Duration,
    /// How often this replica tells the consensus beneath how far it has applied — §4.2's periodic
    /// update, which is the only thing that lets anything below collect.
    report_every: Duration,
    /// When it last did.
    last_report: Time,
    /// How many decided slots this replica keeps for the duplicate filter — §4.2's "kept for a
    /// certain amount of time, making the probability of duplicate execution negligible", measured
    /// in slots rather than in seconds.
    ///
    /// Slots rather than time because a duplicate's risk is a function of how far apart two slots
    /// deciding one command can be, not of how long the run has lasted: a fast run and a slow one
    /// with the same slots in flight need the same window, and only the slot count says that.
    retain: Slot,
    /// The sweep's handle. Compared before acting, because an expiry is offered to every layer.
    tick: Option<TimerId>,
}

impl<V, M> MultiPaxosReplica<V, M>
where
    V: Clone + Ord + Debug + Serialize + DeserializeOwned,
    M: StateMachine<V>,
{
    /// A replica among `peers`, over the session link the Synod protocol defaults to. `peers` and
    /// this process are configuration zero, owning every slot from the first.
    ///
    /// The re-proposal threshold is derived rather than passed: it must exceed the time a decision
    /// legitimately takes, whose worst case is a leadership change — `detect_after` for Ω to move,
    /// then phase one, then phase two. `detect_after * 3` clears that with room, and it is far below
    /// what filling a `WINDOW` of eight slots would take.
    pub fn new(me: NodeId, peers: impl IntoIterator<Item = NodeId>, timing: Timing) -> Self {
        let mut members: BTreeSet<NodeId> = peers.into_iter().collect();
        members.insert(me);
        let genesis = Config { epoch: 0, members };
        let mut r = Self::bare(me, timing);
        r.schedule.push((genesis.clone(), 1));
        r.synods.insert(0, Child::new(r.instance(&genesis)));
        r
    }

    /// A process joining configuration `config`, which a reconfiguration already decided or about to
    /// be. It knows the members and not where their slots begin: it asks them for a snapshot, which
    /// carries the schedule, and takes part from then on. Its acceptor is new in a new instance, so
    /// it has nothing to forget and may vote at once.
    pub fn joining(me: NodeId, config: Config, timing: Timing) -> Self {
        let mut r = Self::bare(me, timing);
        r.synods.insert(config.epoch, Child::new(r.instance(&config)));
        r.joining = Some(config);
        r.catching_up = true;
        r
    }

    fn bare(me: NodeId, timing: Timing) -> Self {
        MultiPaxosReplica {
            me,
            slot_in: 1,
            slot_out: 1,
            requests: VecDeque::new(),
            proposals: BTreeMap::new(),
            decisions: BTreeMap::new(),
            machine: M::default(),
            positions: 0,
            performed: BTreeSet::new(),
            since_snapshot: 0,
            snapshot_every: SNAPSHOT_EVERY,
            incarnation: 0,
            seq: 0,
            window: WINDOW,
            catching_up: false,
            stopped: false,
            schedule: Vec::new(),
            joining: None,
            synods: BTreeMap::new(),
            retired_below: 0,
            announced: None,
            outbox: Vec::new(),
            timing,
            make_link: SessionLink::new,
            tomb: Child::new(SessionLink::new()),
            proposed_at: BTreeMap::new(),
            repropose_after: timing.detect_after * 3,
            sweep_every: timing.retransmit,
            report_every: timing.heartbeat,
            last_report: Time::ZERO,
            retain: RETAIN,
            tick: None,
        }
    }

    /// The window, for a test that needs to fill one without driving a hundred slots.
    pub fn with_window(mut self, window: Slot) -> Self {
        self.window = window;
        self
    }

    /// The re-proposal threshold, for a test that needs to reach it inside a settle window.
    pub fn with_repropose_after(mut self, after: Duration) -> Self {
        self.repropose_after = after;
        self
    }

    /// The retention window, for a test that needs to fill one without deciding sixty-four slots.
    pub fn with_retain(mut self, retain: Slot) -> Self {
        self.retain = retain;
        self
    }

    /// How many entries to apply between snapshots. Ignored for a machine that takes none.
    pub fn with_snapshot_every(mut self, every: u64) -> Self {
        self.snapshot_every = every.max(1);
        self
    }
}

impl<V: Clone + Ord + Debug + Serialize + DeserializeOwned, L: VolatileLink<Carried<V>>>
    MultiPaxosReplica<V, Log<V>, L>
{
    /// The ordered sequence as this process holds it.
    pub fn entries(&self) -> impl Iterator<Item = &V> {
        self.machine.entries().iter().map(|(_, v)| v)
    }
}

impl<V, M, L> MultiPaxosReplica<V, M, L>
where
    V: Clone + Ord + Debug + Serialize + DeserializeOwned,
    M: StateMachine<V>,
    L: VolatileLink<Carried<V, M>>,
    L::Scope: Clone,
{
    /// The application state as this process holds it.
    pub fn machine(&self) -> &M {
        &self.machine
    }

    /// How many application commands this process has applied, here or within a snapshot — the
    /// next [`Position`], as a count.
    pub fn len(&self) -> usize {
        self.positions as usize
    }

    pub fn is_empty(&self) -> bool {
        self.positions == 0
    }

    /// `slot_out`: the next slot to apply. Diverges from [`MultiPaxosReplica::len`] by the commands
    /// decided in more than one slot, and by the reconfigurations and no-ops.
    pub fn slot_out(&self) -> Slot {
        self.slot_out
    }

    /// `slot_in`: the next slot to propose for. R5 keeps it below `slot_out + WINDOW`.
    pub fn slot_in(&self) -> Slot {
        self.slot_in
    }

    /// How many appends are waiting for a slot.
    pub fn waiting(&self) -> usize {
        self.requests.len()
    }

    /// How many slots this replica has proposed for and not yet applied.
    pub fn outstanding(&self) -> usize {
        self.proposals.len()
    }

    /// The slots this replica has proposed for and not yet applied. R5's substantive form is
    /// asserted over these — see the module's note on where the page's `<` reads as `≤`.
    pub fn proposed_slots(&self) -> impl Iterator<Item = Slot> + '_ {
        self.proposals.keys().copied()
    }

    /// How many decisions this replica holds — bounded by the retention window.
    pub fn decisions_held(&self) -> usize {
        self.decisions.len()
    }

    /// The command decided for `slot`, if this replica has heard and still holds it.
    pub fn decision(&self, slot: Slot) -> Option<&Command<V>> {
        self.decisions.get(&slot)
    }

    /// How far this replica has told the consensus beneath it that it has applied.
    pub fn reported_slot_out(&self) -> Slot {
        self.slot_out
    }

    /// The instance of the newest configuration this process is a member of, for a test that asks
    /// who leads. Panics if it is in none: a test asking that of a process that has left is wrong.
    pub fn synod(&self) -> &Synod<V, M, L> {
        self.synods.values().next_back().map(|c| &**c).expect("a member of some configuration")
    }

    /// The instance for configuration `epoch`, if this process holds one.
    pub fn synod_for(&self, epoch: Epoch) -> Option<&Synod<V, M, L>> {
        self.synods.get(&epoch).map(|c| &**c)
    }

    /// The epochs of the instances this process holds.
    pub fn instances(&self) -> impl Iterator<Item = Epoch> + '_ {
        self.synods.keys().copied()
    }

    /// Every configuration still owning a slot, with the first slot each owns.
    pub fn schedule(&self) -> &[(Config, Slot)] {
        &self.schedule
    }

    /// The configuration that owns `slot`, if this process knows it.
    pub fn config_of(&self, slot: Slot) -> Option<&Config> {
        self.schedule.iter().rev().find(|(_, from)| *from <= slot).map(|(c, _)| c)
    }

    /// The incarnation this replica's request identifiers carry. Zero until a first recovery.
    pub fn incarnation(&self) -> u64 {
        self.incarnation
    }

    /// Whether this replica has stopped: its storage scope ended, or it left.
    pub fn is_stopped(&self) -> bool {
        self.stopped
    }

    /// A consensus instance for `config`, among its members.
    fn instance(&self, config: &Config) -> Synod<V, M, L> {
        MultiPaxosSynod::with_link(
            self.me,
            config.members.iter().copied(),
            self.timing,
            (self.make_link)(),
        )
    }

    /// The first slot configuration `epoch` no longer owns, if a later one has been decided.
    fn end_of(&self, epoch: Epoch) -> Option<Slot> {
        self.schedule.iter().find(|(c, _)| c.epoch == epoch + 1).map(|(_, from)| *from)
    }

    fn mint(&mut self, op: Op<V>) -> Command<V> {
        let cid = RequestId { incarnation: self.incarnation, seq: self.seq };
        self.seq += 1;
        Command { from: self.me, cid, op }
    }

    /// `function propose()`, minus the sending: move what it can from `requests` into `proposals`,
    /// and hand back what the caller must give the instance of each slot's configuration.
    ///
    /// ```text
    /// while slot_in < slot_out + WINDOW ∧ ∃c : c ∈ requests do
    ///   if ∃op : ⟨slot_in − WINDOW, ⟨·, ·, op⟩⟩ ∈ decisions ∧ isreconfig(op) then
    ///     leaders := op.leaders;
    ///   end if
    ///   if ∄c' : ⟨slot_in, c'⟩ ∈ decisions then
    ///     requests := requests \ {c};
    ///     proposals := proposals ∪ {⟨slot_in, c⟩};
    ///     ∀λ ∈ leaders : send(λ, ⟨propose, slot_in, c⟩);
    ///   end if
    ///   slot_in := slot_in + 1;
    /// end while
    /// ```
    ///
    /// The `isreconfig` arm is the schedule: a reconfiguration decided at `slot_in − WINDOW` is one
    /// this replica has applied, since the loop guard keeps `slot_in − WINDOW` below `slot_out`, so
    /// `config_of(slot_in)` already names the configuration whose leaders the page would switch to.
    /// That is R5, and it is the whole safety argument for running configurations with different
    /// acceptors: no proposal for a slot a new configuration owns ever reaches the old one.
    ///
    /// Note where `slot_in` advances: **outside** the `∄c'` arm, so a slot already decided — or
    /// already proposed for, by a no-op flushing a window — is stepped over without spending a
    /// request.
    fn transfer(
        &mut self,
        now: Time,
        cx: &mut ProtoCx<'_, Self>,
    ) -> Vec<(Epoch, Slot, Command<V>)> {
        let mut out = Vec::new();
        // Every slot below `slot_out` is decided and applied, so the page's loop would only step
        // over them; starting at `slot_out` is the same walk, and it never asks the schedule about a
        // configuration it has already forgotten.
        self.slot_in = self.slot_in.max(self.slot_out);
        while !self.stopped && !self.requests.is_empty() {
            if self.slot_in >= self.slot_out + self.window {
                // R5 refusing to go further. Nothing at all reaches the trace from this: a replica
                // holding requests it may not propose for looks exactly like an idle one.
                cx.note(crate::Note::WindowFull { slot_in: self.slot_in, slot_out: self.slot_out });
                break;
            }
            // `leaders := op.leaders`, as the configuration owning this slot. A replica that does not
            // know it, or is not one of its members, has no leader of its own to hand a proposal to.
            let Some(epoch) = self.config_of(self.slot_in).map(|c| c.epoch) else { break };
            if !self.synods.contains_key(&epoch) {
                break;
            }
            if !self.decisions.contains_key(&self.slot_in)
                && !self.proposals.contains_key(&self.slot_in)
            {
                let command = self.requests.pop_front().expect("the loop guard");
                self.proposals.insert(self.slot_in, command.clone());
                self.proposed_at.insert(self.slot_in, now);
                out.push((epoch, self.slot_in, command));
            }
            self.slot_in += 1;
        }
        out
    }

    /// `function perform(⟨κ, cid, op⟩)`, in full.
    ///
    /// ```text
    /// if (∃s : s < slot_out ∧ ⟨s, ⟨κ, cid, op⟩⟩ ∈ decisions) ∨ isreconfig(op) then
    ///   slot_out := slot_out + 1;
    /// else
    ///   ⟨next, result⟩ := op(state);
    ///   atomic
    ///     state := next; slot_out := slot_out + 1;
    ///   end atomic
    ///   send(κ, ⟨response, cid, result⟩);
    /// end if
    /// ```
    ///
    /// The already-decided arm is what makes a position not a slot: the slot passes, the machine is
    /// not touched. A reconfiguration and a no-op pass the same way, taking a slot and no position;
    /// the reconfiguration's effect is on the schedule, which `propose()`'s `isreconfig` arm reads.
    fn perform(&mut self, command: Command<V>, cx: &mut ProtoCx<'_, Self>) {
        if self.performed.contains(&command) {
            self.slot_out += 1;
            self.announce(cx);
            return;
        }
        let slot = self.slot_out;
        // §4.3: the entry is durable before anything reveals it — an `Ordered`, a configuration
        // taking effect. In the handler's own text, and one appended record.
        cx.storage().append(Entry::Applied { slot, command: command.clone() });
        self.performed.insert(command.clone());
        self.since_snapshot += 1;
        let Command { from, op, .. } = command;
        match op {
            Op::App(value) => {
                let position = Position(self.positions);
                let out = self.machine.apply(from, &value);
                self.positions += 1;
                // The page updates `state` and `slot_out` atomically and only then answers. Here the
                // indication is what reveals the entry, so the machine and `slot_out` both move first.
                self.slot_out += 1;
                cx.indicate(Ind::Ordered { position, from, value, out });
            }
            Op::Reconfigure(members) => {
                self.slot_out += 1;
                self.reconfigure(slot, members, cx);
            }
            Op::Noop => self.slot_out += 1,
        }
        self.announce(cx);
        if M::SNAPSHOTS && self.since_snapshot >= self.snapshot_every {
            self.take_snapshot(cx);
        }
    }

    /// `isreconfig(op)`, decided at `slot`: the new configuration owns every slot from
    /// `slot + WINDOW` on. A member starts its instance now, so that it is running — electing a
    /// leader, answering its peers — by the time its first slot comes.
    fn reconfigure(&mut self, slot: Slot, members: BTreeSet<NodeId>, cx: &mut ProtoCx<'_, Self>) {
        let epoch = self.schedule.last().map_or(0, |(c, _)| c.epoch + 1);
        let from = if cfg!(feature = "replica-reconfigure-at-once") {
            // The safety guard's mutation: no window, so the old configuration may already hold
            // proposals for slots the new one now owns.
            slot + 1
        } else {
            slot + self.window
        };
        let config = Config { epoch, members };
        self.schedule.push((config.clone(), from));
        if config.members.contains(&self.me) && !self.synods.contains_key(&epoch) {
            self.start_instance(&config, false, cx);
        }
        self.flush(cx);
    }

    /// Fill the window. The replica colocated with the active leader of the configuration that owns
    /// `slot_out`, while a later configuration is waiting for its first slot, proposes a no-op for
    /// every slot before that one holding neither a proposal nor a decision here, so the new
    /// configuration takes effect in a run with nothing else to say. At most `WINDOW − 1` slots.
    ///
    /// Called when a reconfiguration is applied and again on every sweep, because the leader that
    /// applied it may crash inside the window: whoever leads the old configuration next fills what
    /// is left. Its no-ops may meet commands proposed elsewhere for the same slots; consensus picks
    /// one, and a displaced command goes back to its replica's queue as any displaced command does.
    fn flush(&mut self, cx: &mut ProtoCx<'_, Self>) {
        let Some(epoch) = self.config_of(self.slot_out).map(|c| c.epoch) else { return };
        let Some(until) = self.end_of(epoch) else { return };
        if !self.synods.get(&epoch).is_some_and(|s| s.is_active()) {
            return;
        }
        let now = cx.now();
        for t in self.slot_out..until {
            if self.proposals.contains_key(&t) || self.decisions.contains_key(&t) {
                continue;
            }
            let noop = self.mint(Op::Noop);
            self.proposals.insert(t, noop.clone());
            self.proposed_at.insert(t, now);
            self.outbox.push((epoch, synod::Cmd::Propose { slot: t, command: noop }));
        }
    }

    /// Raise `Configured` when the next slot to apply is a new configuration's first, and retire
    /// what that leaves behind.
    fn announce(&mut self, cx: &mut ProtoCx<'_, Self>) {
        let Some(current) = self.config_of(self.slot_out).cloned() else { return };
        if self.announced.is_none_or(|a| a < current.epoch) {
            // The configuration a run begins with is not news; every later one is, and so is the
            // first a joiner learns of.
            let genesis = self.announced.is_none() && current.epoch == 0;
            self.announced = Some(current.epoch);
            if !genesis {
                cx.indicate(Ind::Configured { epoch: current.epoch, members: current.members });
            }
        }
    }

    /// Retire every old configuration this replica has applied past whose last slot a watermark has
    /// passed too — its own instance's, or a later configuration's — so that `f + 1` replicas hold
    /// every decision it made. Then, if this process is a member of nothing it still serves, it has
    /// left.
    ///
    /// A later configuration's watermark counts because an old instance's may never move again: a
    /// process recovering into an old configuration that everybody else has retired hears no report
    /// in it, and would otherwise hold it for ever.
    fn retire(&mut self, cx: &mut ProtoCx<'_, Self>) {
        while let Some((&epoch, collected)) =
            self.synods.iter().next().map(|(e, _)| {
                (e, self.synods.values().map(|s| s.collected_below()).max().unwrap_or(0))
            })
        {
            let Some(end) = self.end_of(epoch) else { break };
            if self.slot_out < end || collected < end {
                break;
            }
            self.synods.remove(&epoch);
            self.retired_below = epoch + 1;
            // One compaction: the record without this configuration's part, its accepts retired.
            // Losing it brings back an instance whose slots are all decided, to be retired again.
            let mut record = cx.storage().get().cloned().unwrap_or_default();
            record.synod.remove(&epoch);
            record.retired_below = self.retired_below;
            cx.storage().compact(
                record,
                &|e: &Entry<V>| !matches!(e, Entry::Synod { epoch: gone, .. } if *gone == epoch),
            );
        }
        self.prune_schedule();
        let current = self.config_of(self.slot_out).cloned();
        if let Some(current) = current
            && !self.stopped
            && self.synods.is_empty()
            && !current.members.contains(&self.me)
        {
            self.stopped = true;
            self.requests.clear();
            self.proposals.clear();
            self.proposed_at.clear();
            cx.indicate(Ind::Left { epoch: current.epoch });
        }
    }

    /// Forget configurations nothing needs: one whose slots are all applied here and that no instance
    /// this process runs belongs to. The schedule is then bounded by the configurations in use, not
    /// by how many reconfigurations the run has made.
    fn prune_schedule(&mut self) {
        let oldest_held = self.synods.keys().next().copied().unwrap_or(Epoch::MAX);
        while self.schedule.len() > 1 {
            let (first, next_from) = (self.schedule[0].0.epoch, self.schedule[1].1);
            if next_from <= self.slot_out && first < oldest_held {
                self.schedule.remove(0);
            } else {
                break;
            }
        }
    }

    /// The decisions for the retention window below `slot_out`: what a snapshot carries so that a
    /// replica installing it skips a command decided again just above it.
    fn dedup(&self) -> Vec<(Slot, Command<V>)> {
        let from = self.slot_out.saturating_sub(self.retain);
        self.decisions.range(from..self.slot_out).map(|(s, c)| (*s, c.clone())).collect()
    }

    fn current_snapshot(&self) -> Cargo<V, M> {
        Snapshot {
            slot: self.slot_out,
            positions: self.positions,
            state: self.machine.snapshot(),
            dedup: self.dedup(),
            schedule: self.schedule.clone(),
        }
    }

    /// Take a snapshot, as a **compaction**: the record gains it, and every applied entry it covers
    /// is retired. The rest of the record — the cores' parts included — is carried across *as last
    /// written*, so that losing the compaction loses the snapshot and nothing else, and leaves the
    /// previous snapshot and the entries after it: a state this replica held.
    fn take_snapshot(&mut self, cx: &mut ProtoCx<'_, Self>) {
        let snapshot = self.current_snapshot();
        let covers = snapshot.slot;
        let record =
            Durable { snapshot: Some(snapshot), ..cx.storage().get().cloned().unwrap_or_default() };
        cx.storage().compact(record, &|e: &Entry<V>| match e {
            Entry::Applied { slot, .. } => *slot >= covers,
            Entry::Synod { .. } => true,
        });
        self.since_snapshot = 0;
    }

    /// Install a peer's snapshot — §4.2's "the application state that results from those decisions",
    /// learned from another replica.
    ///
    /// **A write, not a compaction.** The periodic report of how far this replica has applied will
    /// reveal the jump, and leaders that count this replica among the `f + 1` holding a slot must be
    /// able to rely on it after a restart. So the snapshot is written before anything reveals it; the
    /// applied entries it makes redundant are then retired by a compaction, whose loss recovery
    /// tolerates by skipping entries below the snapshot.
    fn install(&mut self, snapshot: Cargo<V, M>, cx: &mut ProtoCx<'_, Self>) {
        if self.stopped {
            return;
        }
        if snapshot.slot <= self.slot_out && !self.schedule.is_empty() {
            cx.note(crate::Note::SnapshotIgnored { slot: snapshot.slot });
            return;
        }
        let covers = snapshot.slot;
        let record = Durable {
            snapshot: Some(snapshot.clone()),
            ..cx.storage().get().cloned().unwrap_or_default()
        };
        cx.storage().set(record.clone());

        let reported = self.positions;
        let Snapshot { slot, positions, state, dedup, schedule } = snapshot;
        let installed = self.machine.install(state, reported);
        self.positions = positions;
        self.slot_out = slot;
        self.slot_in = self.slot_in.max(slot);
        self.since_snapshot = 0;
        self.decisions.retain(|s, _| *s >= slot);
        self.performed.clear();
        for (s, command) in dedup {
            self.performed.insert(command.clone());
            self.decisions.insert(s, command);
        }
        self.adopt_schedule(schedule, cx);
        // Proposals below the snapshot have their slots decided, and this replica will never hear
        // which way. One whose command the snapshot applied is done; any other was displaced, and
        // goes back — Figure 1's `requests := requests ∪ {c''}` — or it would be lost in silence.
        let below: Vec<Slot> = self.proposals.range(..slot).map(|(s, _)| *s).collect();
        for s in below {
            let command = self.proposals.remove(&s).expect("listed");
            self.proposed_at.remove(&s);
            if !self.performed.contains(&command) && command.op != Op::Noop {
                cx.note(crate::Note::ProposalDisplaced { slot: s });
                self.requests.push_back(command);
            }
        }
        cx.storage().compact(record, &|e: &Entry<V>| match e {
            Entry::Applied { slot, .. } => *slot >= covers,
            Entry::Synod { .. } => true,
        });

        match installed {
            Installed::Replay(entries) => {
                for (i, (from, value, out)) in entries.into_iter().enumerate() {
                    let position = Position(reported + i as u64);
                    cx.indicate(Ind::Ordered { position, from, value, out });
                }
            }
            Installed::Report(install) => {
                cx.indicate(Ind::Installed { through: Position(positions), install });
            }
        }
        self.announce(cx);
        // Whatever was decided above the snapshot and is already held drains now.
        self.drain(cx);
    }

    /// Take a peer's schedule where it knows more, and start an instance for every configuration in
    /// it this process is a member of and does not yet run.
    fn adopt_schedule(&mut self, schedule: Vec<(Config, Slot)>, cx: &mut ProtoCx<'_, Self>) {
        let known = self.schedule.last().map(|(c, _)| c.epoch);
        if schedule.last().map(|(c, _)| c.epoch) > known || self.schedule.is_empty() {
            self.schedule = schedule;
        }
        self.joining = None;
        let current = self.config_of(self.slot_out).map_or(0, |c| c.epoch);
        let wanted: Vec<Config> = self
            .schedule
            .iter()
            .map(|(c, _)| c.clone())
            .filter(|c| c.epoch >= current && c.members.contains(&self.me))
            .collect();
        for config in wanted {
            if !self.synods.contains_key(&config.epoch) {
                self.start_instance(&config, false, cx);
            }
        }
    }

    /// The drain loop of `case ⟨decision, s, c⟩`: apply every decided slot from `slot_out` on.
    fn drain(&mut self, cx: &mut ProtoCx<'_, Self>) {
        while let Some(decided) = self.decisions.get(&self.slot_out).cloned() {
            if self.stopped {
                break;
            }
            if let Some(mine) = self.proposals.remove(&self.slot_out) {
                self.proposed_at.remove(&self.slot_out);
                if mine != decided && mine.op != Op::Noop {
                    // Somebody else's command took the slot. Ours goes back and is proposed again
                    // at a later one — nothing at all reaches the trace from this decision, and a
                    // replica that dropped it instead would lose an append silently.
                    cx.note(crate::Note::ProposalDisplaced { slot: self.slot_out });
                    self.requests.push_back(mine);
                }
            }
            self.perform(decided, cx);
        }
        self.forget_below();
        self.retire(cx);
    }

    /// `case ⟨decision, s, c⟩`, in full.
    ///
    /// ```text
    /// decisions := decisions ∪ {⟨s, c⟩};
    /// while ∃c' : ⟨slot_out, c'⟩ ∈ decisions do
    ///   if ∃c'' : ⟨slot_out, c''⟩ ∈ proposals then
    ///     proposals := proposals \ {⟨slot_out, c''⟩};
    ///     if c'' ≠ c' then
    ///       requests := requests ∪ {c''};
    ///     end if
    ///   end if
    ///   perform(c');
    /// end while
    /// ```
    ///
    /// The `while` is why a decision arriving out of order is held rather than dropped: slot 4
    /// deciding before slot 3 leaves `slot_out` at 3, and slot 3's decision then drains both.
    fn decided(&mut self, slot: Slot, command: Command<V>, cx: &mut ProtoCx<'_, Self>) {
        if self.stopped || slot < self.slot_out {
            // Below `slot_out` is applied, here or in a snapshot; holding it again would only
            // re-grow what the retention window bounds.
            return;
        }
        // `decisions := decisions ∪ {⟨s, c⟩}` — a union, so a repeat writes nothing. The child
        // announces a decision again whenever a later ballot re-commands the slot, and answers a
        // re-proposal for a decided one deliberately; R1 makes both the same command.
        self.decisions.entry(slot).or_insert(command);
        self.proposed_at.remove(&slot);
        self.drain(cx);
    }

    /// Liu et al.'s fourth violation, swept: anything outstanding past the threshold is proposed
    /// again **for the same slot**, to the instance of the configuration that owns it.
    ///
    /// Undecided slots only. A slot whose decision has arrived is not stalled even if `slot_out`
    /// has not reached it, because the drain loop will pass over it as soon as the slots below
    /// decide.
    fn resweep(&mut self, cx: &mut ProtoCx<'_, Self>) -> Vec<(Epoch, SynodCmd<V, M>)> {
        let now = cx.now();
        let due: Vec<Slot> = self
            .proposed_at
            .iter()
            .filter(|(slot, at)| {
                **at + self.repropose_after <= now && !self.decisions.contains_key(slot)
            })
            .map(|(slot, _)| *slot)
            .collect();
        let mut out = Vec::new();
        for slot in due {
            let Some(command) = self.proposals.get(&slot).cloned() else { continue };
            let Some(epoch) = self.config_of(slot).map(|c| c.epoch) else { continue };
            self.proposed_at.insert(slot, now);
            // The child's `Propose` is a call when this process leads, so a re-proposal can reach
            // the trace as nothing whatever. This is what says it happened.
            cx.note(crate::Note::SlotReproposed { slot });
            out.push((epoch, synod::Cmd::Propose { slot, command }));
        }
        out
    }

    fn arm(&mut self, cx: &mut ProtoCx<'_, Self>) {
        self.tick = Some(cx.set_timer(self.sweep_every));
    }

    /// §4.2's periodic update: tell every instance this process runs how far it has applied, so
    /// that each configuration's leaders and acceptors can discard what enough replicas already
    /// hold — and so that an old configuration can be retired.
    ///
    /// **Periodic, and not a consequence of doing work.** A replica applying nothing is exactly the
    /// one whose position the others most need — a run in which one replica is idle is a run in
    /// which the watermark is pinned by it — and a report carried on this replica's own traffic
    /// would fall silent precisely then. It rides the sweep's timer at its own coarser interval,
    /// so it costs one message per member per `report_every` and nothing per entry: the cost
    /// identity counts it as its own kind for that reason.
    fn maybe_report(&mut self, cx: &mut ProtoCx<'_, Self>) {
        let now = cx.now();
        if self.last_report + self.report_every > now && now != Time::ZERO {
            return;
        }
        self.last_report = now;
        let slot_out = self.slot_out;
        let every: Vec<(Epoch, SynodCmd<V, M>)> =
            self.synods.keys().map(|e| (*e, synod::Cmd::Applied { slot_out })).collect();
        self.pump(Vec::new(), cx, every);
    }

    /// §4.2's retention window on the duplicate filter, which is the *other* half of that section
    /// and a different mechanism from the watermark beneath.
    ///
    /// The source calls this state unavoidable and bounds it by time rather than by a watermark:
    /// "it is often sufficient if such information is only kept for a certain amount of time,
    /// making the probability of duplicate execution negligible".
    ///
    /// **Not the collection watermark, and this is the obvious wrong move.** That watermark says
    /// `f + 1` replicas have *applied* up to a slot, which says nothing whatever about whether a
    /// command decided below it may be decided again above it. A duplicate filter has to outlive
    /// every slot a duplicate could span, and no watermark bounds that.
    ///
    /// What it costs is stated in the module: the no-duplication guarantee is scoped to the window,
    /// and a command decided again more than `retain` slots later would take a second position.
    fn forget_below(&mut self) {
        let keep_from = self.slot_out.saturating_sub(self.retain);
        if keep_from == 0 {
            return;
        }
        let dropped: Vec<Command<V>> =
            self.decisions.range(..keep_from).map(|(_, command)| command.clone()).collect();
        self.decisions.retain(|slot, _| *slot >= keep_from);
        for command in dropped {
            self.performed.remove(&command);
        }
    }

    /// Answer a peer that has fallen behind: the decisions still held from `from_slot` on, or — if
    /// it asks from below everything held — a snapshot of the current state and the decisions above
    /// it. Through the instance the request came by, whose members the asker shares.
    ///
    /// Bounded by the retention window rather than by the proposal window: a capped answer leaves
    /// the asker behind with nothing to ask again *with*, because it asks only when a proposal of
    /// its own is refused and it has no proposal for a slot somebody else filled. Measured — a
    /// `WINDOW`-sized answer left the asker one entry short for ever.
    fn answer_catch_up(
        &mut self,
        epoch: Epoch,
        peer: NodeId,
        from_slot: Slot,
        extra: &mut Vec<(Epoch, SynodCmd<V, M>)>,
    ) {
        if self.schedule.is_empty() {
            // A joiner not yet caught up has nothing to teach.
            return;
        }
        let held_from = self.decisions.keys().next().copied().unwrap_or(self.slot_out);
        let mut teach_from = from_slot;
        if from_slot < held_from && from_slot < self.slot_out {
            // Nobody holds those decisions any more — this is where the stranded replica used to stay
            // stranded. §4.2's other half: the application state, from one replica to another.
            extra.push((epoch, synod::Cmd::Ship { to: peer, cargo: self.current_snapshot() }));
            teach_from = self.slot_out;
        }
        let teach: Vec<(Slot, Command<V>)> = self
            .decisions
            .range(teach_from..)
            .map(|(slot, command)| (*slot, command.clone()))
            .collect();
        for (slot, command) in teach {
            extra.push((epoch, synod::Cmd::Teach { to: peer, slot, command }));
        }
    }

    /// Answer a laggard still speaking configuration `epoch`, which this process has retired or was
    /// never a member of and has applied past.
    ///
    /// Retiring needs `f + 1` of the old configuration's members to have applied its last slot, so up
    /// to `f` may not have — and a member that missed the reconfiguration itself does not know the
    /// new configuration exists, so it can speak only the old one, which everybody else has stopped
    /// running. Dropping its messages would strand it for ever. So a request in a retired
    /// configuration — a re-proposal or a catch-up — is answered as a catch-up is: with the decisions
    /// still held from the slot it names, or with a snapshot, which carries the schedule. Heartbeats
    /// and reports are not requests and are dropped. The answer goes through a link of this layer's
    /// own, tagged with the retired epoch, because the laggard's instance for that epoch is the only
    /// thing it can hear.
    fn answer_retired(
        &mut self,
        epoch: Epoch,
        from: NodeId,
        msg: <Synod<V, M, L> as Protocol>::Msg,
        cx: &mut ProtoCx<'_, Self>,
    ) {
        let synod::Wire::Synod(inner) = msg else { return };
        let inds = self.tomb.run(
            cx,
            move |m| Tagged { epoch, msg: synod::Wire::Synod(m) },
            |l, ccx| l.on_msg(from, inner, ccx),
        );
        let mut asked = None;
        for ind in inds {
            if let LinkInd::Deliver {
                msg: SynodMsg::Propose { slot, .. } | SynodMsg::CatchUp { from_slot: slot },
                ..
            } = L::classify(ind)
            {
                asked = Some(asked.map_or(slot, |a: Slot| a.min(slot)));
            }
        }
        let Some(from_slot) = asked else { return };
        cx.note(crate::Note::UnknownEpoch { from, epoch });
        if self.schedule.is_empty() {
            return;
        }
        let held_from = self.decisions.keys().next().copied().unwrap_or(self.slot_out);
        let mut answers: Vec<Carried<V, M>> = Vec::new();
        let mut teach_from = from_slot;
        if from_slot < held_from && from_slot < self.slot_out {
            answers.push(SynodMsg::Cargo(self.current_snapshot()));
            teach_from = self.slot_out;
        }
        for (slot, command) in self.decisions.range(teach_from..) {
            answers.push(SynodMsg::Decision { slot: *slot, command: command.clone() });
        }
        for answer in answers {
            let inds = self.tomb.run(
                cx,
                move |m| Tagged { epoch, msg: synod::Wire::Synod(m) },
                |l, ccx| l.on_cmd(L::send(from, answer), ccx),
            );
            self.tomb.reclaim(inds);
        }
    }

    /// The newest instance this process runs: where a catch-up is asked, since its members are
    /// the likeliest to be ahead.
    fn newest(&self) -> Option<Epoch> {
        self.synods.keys().next_back().copied()
    }

    /// Start an instance for `config`: exactly one of `on_init` and `on_recovery` before its first
    /// event, as every protocol constructed at run time is owed. Recovery is for an instance whose
    /// record survived; a new one, or one whose record never landed, starts afresh.
    fn start_instance(&mut self, config: &Config, recovering: bool, cx: &mut ProtoCx<'_, Self>) {
        let instance = self.instance(config);
        self.synods.insert(config.epoch, Child::new(instance));
        let has_record = cx.storage().get().is_some_and(|d| d.synod.contains_key(&config.epoch));
        let epoch = config.epoch;
        let inds = if recovering && has_record {
            self.run_instance(epoch, cx, |s, ccx| s.on_recovery(ccx))
        } else {
            self.run_instance(epoch, cx, |s, ccx| s.on_init(ccx))
        };
        let pending = inds.into_iter().map(|i| (epoch, i)).collect();
        self.pump(pending, cx, Vec::new());
    }

    /// Run `f` against instance `epoch` and hand back its indications, unhandled.
    fn run_instance(
        &mut self,
        epoch: Epoch,
        cx: &mut ProtoCx<'_, Self>,
        f: impl FnOnce(&mut Synod<V, M, L>, &mut ProtoCx<'_, Synod<V, M, L>>),
    ) -> Vec<SynodInd<V, M>> {
        let Some(child) = self.synods.get_mut(&epoch) else { return Vec::new() };
        child.run_keyed_appending(
            cx,
            move |msg| Tagged { epoch, msg },
            synod_slot(),
            synod_entries(),
            epoch,
            f,
        )
    }

    /// Run `f` against instance `epoch`, then handle everything that falls out of it.
    fn through_synod(
        &mut self,
        epoch: Epoch,
        cx: &mut ProtoCx<'_, Self>,
        f: impl FnOnce(&mut Synod<V, M, L>, &mut ProtoCx<'_, Synod<V, M, L>>),
    ) {
        let inds = self.run_instance(epoch, cx, f);
        let pending = inds.into_iter().map(|i| (epoch, i)).collect();
        self.pump(pending, cx, Vec::new());
    }

    /// Run `f` against every instance, then handle everything that falls out of them.
    fn through_every_synod(
        &mut self,
        cx: &mut ProtoCx<'_, Self>,
        f: impl Fn(&mut Synod<V, M, L>, &mut ProtoCx<'_, Synod<V, M, L>>),
    ) {
        let epochs: Vec<Epoch> = self.synods.keys().copied().collect();
        let mut pending = Vec::new();
        for epoch in epochs {
            let inds = self.run_instance(epoch, cx, &f);
            pending.extend(inds.into_iter().map(|i| (epoch, i)));
        }
        self.pump(pending, cx, Vec::new());
    }

    /// Handle everything the instances raised, then give each instance what this replica made in
    /// response — including the proposals of `propose()`, which go to the instance of each slot's
    /// configuration — and repeat until nothing more falls out.
    ///
    /// Figure 1 calls `propose()` at the bottom of its `for ever` loop, after every message, and
    /// that is what the tail of this loop is.
    fn pump(
        &mut self,
        mut pending: Vec<(Epoch, SynodInd<V, M>)>,
        cx: &mut ProtoCx<'_, Self>,
        mut extra: Vec<(Epoch, SynodCmd<V, M>)>,
    ) {
        loop {
            for (epoch, ind) in pending.drain(..) {
                match ind {
                    synod::Ind::Decision { slot, command } => self.decided(slot, command, cx),
                    // §4.2: the slot is decided and the consensus beneath has collected it, so it
                    // cannot answer. "Replicas can learn decisions … from one another" — ask one.
                    synod::Ind::Collected { slot } => {
                        cx.note(crate::Note::CaughtUpFrom { slot });
                        extra.push((epoch, synod::Cmd::CatchUp { from_slot: slot }));
                    }
                    // The other side of it. What this replica still holds is what the asker needs,
                    // and it is the only place left that holds it.
                    synod::Ind::CatchUpWanted { peer, from_slot } => {
                        self.answer_catch_up(epoch, peer, from_slot, &mut extra);
                    }
                    // A peer's application state, carried unread by the core beneath.
                    synod::Ind::Cargo { cargo, .. } => self.install(cargo, cx),
                    // The children bridge no session ending and neither does this layer: its
                    // redundancy is the other processes, which a session ending does not restore.
                    synod::Ind::SessionEnded { peer, epoch: session } => {
                        cx.indicate(Ind::SessionEnded { peer, epoch: session });
                    }
                    synod::Ind::SessionEstablished { peer, epoch: session } => {
                        cx.indicate(Ind::SessionEstablished { peer, epoch: session });
                    }
                    // §4.3: every member of this instance answered, none contradicted. Now ask for
                    // what was decided while this process was down.
                    synod::Ind::Recovered => {
                        self.catching_up = true;
                        extra.push((epoch, synod::Cmd::CatchUp { from_slot: self.slot_out }));
                    }
                    // Nobody has reported being ahead of where this replica asked from. With no
                    // reports at all that says nothing and the next sweep asks again; with any, it
                    // says the catch-up is done.
                    synod::Ind::NobodyAhead { from_slot } => {
                        let reports = self.synods.get(&epoch).map_or(0, |s| s.reports_held());
                        if from_slot >= self.slot_out && reports > 1 && !self.schedule.is_empty() {
                            self.catching_up = false;
                        }
                    }
                    // Propagated, never absorbed. If it is this process, it applies nothing further:
                    // state served under an identity whose storage lied is state nobody should read
                    // from again.
                    synod::Ind::StorageScopeEnded { peer } => {
                        if peer == self.me {
                            self.stopped = true;
                            self.requests.clear();
                            self.proposals.clear();
                            self.proposed_at.clear();
                        }
                        cx.indicate(Ind::StorageScopeEnded { peer });
                    }
                }
            }
            // `propose();`
            let now = cx.now();
            let mut outgoing: Vec<(Epoch, SynodCmd<V, M>)> = self
                .transfer(now, cx)
                .into_iter()
                .map(|(epoch, slot, command)| (epoch, synod::Cmd::Propose { slot, command }))
                .collect();
            outgoing.append(&mut self.outbox);
            outgoing.append(&mut extra);
            if outgoing.is_empty() {
                break;
            }
            for (epoch, cmd) in outgoing {
                let inds = self.run_instance(epoch, cx, |s, ccx| s.on_cmd(cmd, ccx));
                pending.extend(inds.into_iter().map(|i| (epoch, i)));
            }
            if pending.is_empty() && self.outbox.is_empty() {
                break;
            }
        }
    }
}

impl<V, M, L> Protocol for MultiPaxosReplica<V, M, L>
where
    V: Clone + Ord + Debug + Serialize + DeserializeOwned,
    M: StateMachine<V>,
    L: VolatileLink<Carried<V, M>>,
    L::Scope: Clone,
{
    type Cmd = Cmd<V, M::ReadFrom>;
    type Ind = IndOf<V, M>;
    /// One configuration's instance's traffic, tagged with its epoch.
    type Msg = Tagged<<Synod<V, M, L> as Protocol>::Msg>;
    /// Whatever the link beneath each instance is conditional on. This layer bridges none of it.
    type Scope = <Synod<V, M, L> as Protocol>::Scope;
    type Note = crate::Note;
    /// The incarnation, each configuration's core's record as a keyed part, the latest snapshot,
    /// and how far old configurations are retired — §4.3.
    type Meta = Durable<V, M::Snapshot>;
    /// The applied entries since the latest snapshot, with every core's accepts in the same order.
    type Entry = Entry<V>;

    fn on_cmd(&mut self, cmd: Self::Cmd, cx: &mut ProtoCx<'_, Self>) {
        match cmd {
            // `case ⟨request, c⟩ : requests := requests ∪ {c};` then `propose()`.
            Cmd::Append(value) => self.submit(Op::App(value), cx),
            Cmd::Reconfigure(members) => self.submit(Op::Reconfigure(members), cx),
            // The departure the log port records. Served from this process's own machine, so it
            // may lag an append that has completed elsewhere; constructible only for a log.
            Cmd::Read { from } => {
                let (from, entries) = self.machine.read(&from);
                cx.indicate(Ind::Contents { from, entries });
            }
        }
    }

    fn on_msg(&mut self, from: NodeId, msg: Self::Msg, cx: &mut ProtoCx<'_, Self>) {
        let Tagged { epoch, msg } = msg;
        let current = self.config_of(self.slot_out).map(|c| c.epoch);
        if !self.synods.contains_key(&epoch) && current.is_some_and(|c| epoch < c) {
            self.answer_retired(epoch, from, msg, cx);
            return;
        }
        if !self.synods.contains_key(&epoch) {
            // An instance this process does not run: one it has retired, one it is not a member of,
            // or one it has not heard of yet. Its sender retries whatever matters.
            cx.note(crate::Note::UnknownEpoch { from, epoch });
            return;
        }
        self.through_synod(epoch, cx, |s, ccx| s.on_msg(from, msg, ccx));
        // A peer's report can be what lets an old configuration's watermark pass its last slot.
        self.retire(cx);
    }

    /// An expiry is offered to every layer, so every instance is given it and this layer acts only
    /// on the handle it registered itself.
    fn on_timer(&mut self, id: TimerId, cx: &mut ProtoCx<'_, Self>) {
        self.through_every_synod(cx, |s, ccx| s.on_timer(id, ccx));
        if self.tick != Some(id) {
            return;
        }
        self.arm(cx);
        self.maybe_report(cx);
        self.flush(cx);
        let mut due = self.resweep(cx);
        // A decision held above a slot this replica has not heard decided: the decision for that
        // slot was lost on its way here — a session ending took it. Inside one configuration the next
        // leader's phase one would find it; when that configuration has since been retired
        // everywhere else, nobody will, so ask.
        let gap = !self.decisions.contains_key(&self.slot_out)
            && self.decisions.range(self.slot_out..).next().is_some();
        if gap {
            self.catching_up = true;
        }
        if self.catching_up {
            // Ask again each sweep until a peer has been asked and nobody is ahead: the first ask
            // after a recovery usually precedes any report, and the core can name no peer to ask.
            if let Some(epoch) = self.newest() {
                due.push((epoch, synod::Cmd::CatchUp { from_slot: self.slot_out }));
            }
        }
        self.pump(Vec::new(), cx, due);
        self.retire(cx);
    }

    /// `⟨ Init ⟩` — arm the sweep, and start every instance, whose own `on_init` starts its leader
    /// detector. A protocol is owed exactly one of `on_init` and `on_recovery` before its first
    /// event, and the detector beneath is the one that has gone without twice.
    fn on_init(&mut self, cx: &mut ProtoCx<'_, Self>) {
        self.arm(cx);
        self.through_every_synod(cx, |s, ccx| s.on_init(ccx));
        self.announce(cx);
    }

    /// `⟨ Recovery ⟩` — §4.3. Read the record, write the new incarnation with the rest carried across
    /// untouched, restore the machine and the schedule from the snapshot and apply the entries
    /// recorded after it, and start every configuration's instance this process still needs. The
    /// catch-up waits for each core's [`synod::Ind::Recovered`]: a process about to be told its
    /// storage lied should not be teaching or learning under that identity.
    fn on_recovery(&mut self, cx: &mut ProtoCx<'_, Self>) {
        let held = cx.storage().get().cloned().unwrap_or_default();
        self.incarnation = held.incarnation + 1;
        // One write, this layer's own part changed and everything else preserved — the mirror of
        // what the slot does for the child's write.
        cx.storage().set(Durable { incarnation: self.incarnation, ..held.clone() });
        self.retired_below = held.retired_below;

        // The constructor's instances are rebuilt below from what was written.
        self.synods.clear();

        if let Some(snapshot) = held.snapshot {
            self.machine = M::restore(snapshot.state);
            self.positions = snapshot.positions;
            self.slot_out = snapshot.slot;
            self.schedule = snapshot.schedule;
            for (slot, command) in snapshot.dedup {
                self.performed.insert(command.clone());
                self.decisions.insert(slot, command);
            }
        }
        // The entries after the snapshot. One below it is one whose retirement was lost with a
        // compaction, already inside the snapshot, and is skipped. `slot_out` is one past the last
        // applied slot; a slot skipped as a duplicate after it leaves no record, and the module
        // documentation says what that costs.
        let applied: Vec<(Slot, Command<V>)> = cx
            .storage()
            .read_from(Position::START)
            .into_iter()
            .filter_map(|e| match e {
                Entry::Applied { slot, command } => Some((*slot, command.clone())),
                Entry::Synod { .. } => None,
            })
            .collect();
        for (slot, command) in applied {
            if slot < self.slot_out {
                continue;
            }
            match &command.op {
                Op::App(value) => {
                    let _ = self.machine.apply(command.from, value);
                    self.positions += 1;
                }
                Op::Reconfigure(members) => {
                    let epoch = self.schedule.last().map_or(0, |(c, _)| c.epoch + 1);
                    let from = if cfg!(feature = "replica-reconfigure-at-once") {
                        slot + 1
                    } else {
                        slot + self.window
                    };
                    self.schedule.push((Config { epoch, members: members.clone() }, from));
                }
                Op::Noop => {}
            }
            self.since_snapshot += 1;
            self.performed.insert(command.clone());
            self.decisions.insert(slot, command);
            self.slot_out = slot + 1;
        }
        self.slot_in = self.slot_out;
        // The duplicate filter and `decisions` are bounded by the retention window, on recovery as
        // at any other time.
        self.forget_below();
        self.announced = self.config_of(self.slot_out).map(|c| c.epoch);

        self.arm(cx);
        // Every configuration this process is a member of and has not retired. A joiner that never
        // caught up has only the configuration it was started with.
        let mut needed: Vec<Config> = self
            .schedule
            .iter()
            .map(|(c, _)| c.clone())
            .filter(|c| c.epoch >= self.retired_below && c.members.contains(&self.me))
            .collect();
        if self.schedule.is_empty() {
            // A joiner that never caught up has only the configuration it was started with, and
            // still has everything to ask for.
            if let Some(config) = self.joining.clone() {
                needed.push(config);
            }
            self.catching_up = true;
        }
        for config in needed {
            self.start_instance(&config, true, cx);
        }
        self.retire(cx);
    }

    /// Hand the boundary to every instance, each of which knows what it means. Leaving it to the
    /// trait's default would take a scope event the driver raised and drop it.
    fn on_scope_event(&mut self, scope: Self::Scope, cx: &mut ProtoCx<'_, Self>) {
        self.through_every_synod(cx, |s, ccx| s.on_scope_event(scope.clone(), ccx));
    }
}

impl<V, M, L> MultiPaxosReplica<V, M, L>
where
    V: Clone + Ord + Debug + Serialize + DeserializeOwned,
    M: StateMachine<V>,
    L: VolatileLink<Carried<V, M>>,
    L::Scope: Clone,
{
    /// `case ⟨request, c⟩`: mint the command, queue it, and `propose()`.
    fn submit(&mut self, op: Op<V>, cx: &mut ProtoCx<'_, Self>) {
        if self.stopped {
            // Nothing at all reaches the trace from a dropped submission, so it is narrated.
            cx.note(crate::Note::AnswerWithheld { from: self.me });
            return;
        }
        let command = self.mint(op);
        self.requests.push_back(command);
        self.pump(Vec::new(), cx, Vec::new());
    }
}

/// Only the log machine's replica is a log: any other cannot serve a read from the start. A replica
/// over a bounded machine is a replicated state machine and nothing more:
///
/// ```
/// # use recon_core::{NodeId, Position};
/// # use recon_protocols::replicated_state_machine::{Installed, NoRead};
/// # use recon_protocols::{StateMachine, ReplicatedStateMachine, MultiPaxosReplica};
/// #[derive(Default)]
/// struct Count(u64);
/// impl StateMachine<u32> for Count {
///     type Out = u64;
///     type Snapshot = u64;
///     const SNAPSHOTS: bool = true;
///     type ReadFrom = NoRead;
///     type Install = u64;
///     fn apply(&mut self, _: NodeId, v: &u32) -> u64 { self.0 += u64::from(*v); self.0 }
///     fn snapshot(&self) -> u64 { self.0 }
///     fn restore(s: u64) -> Self { Count(s) }
///     fn read(&self, from: &NoRead) -> (Position, Vec<u32>) { match *from {} }
///     fn install(&mut self, s: u64, _: u64) -> Installed<u32, u64, u64> {
///         self.0 = s;
///         Installed::Report(s)
///     }
/// }
/// fn requires_a_machine<R: ReplicatedStateMachine<u32, Count>>() {}
/// requires_a_machine::<MultiPaxosReplica<u32, Count>>();
/// ```
///
/// and is rejected where a log is required:
///
/// ```compile_fail
/// # use recon_core::{NodeId, Position};
/// # use recon_protocols::replicated_state_machine::{Installed, NoRead};
/// # use recon_protocols::{StateMachine, TotalOrderLog, MultiPaxosReplica};
/// # #[derive(Default)]
/// # struct Count(u64);
/// # impl StateMachine<u32> for Count {
/// #     type Out = u64;
/// #     type Snapshot = u64;
/// #     const SNAPSHOTS: bool = true;
/// #     type ReadFrom = NoRead;
/// #     type Install = u64;
/// #     fn apply(&mut self, _: NodeId, v: &u32) -> u64 { self.0 += u64::from(*v); self.0 }
/// #     fn snapshot(&self) -> u64 { self.0 }
/// #     fn restore(s: u64) -> Self { Count(s) }
/// #     fn read(&self, from: &NoRead) -> (Position, Vec<u32>) { match *from {} }
/// #     fn install(&mut self, s: u64, _: u64) -> Installed<u32, u64, u64> {
/// #         self.0 = s;
/// #         Installed::Report(s)
/// #     }
/// # }
/// fn requires_a_log<L: TotalOrderLog<u32>>() {}
/// requires_a_log::<MultiPaxosReplica<u32, Count>>();
/// ```
impl<V, L> TotalOrderLog<V> for MultiPaxosReplica<V, Log<V>, L>
where
    V: Clone + Ord + Debug + Serialize + DeserializeOwned,
    L: VolatileLink<Carried<V>>,
    L::Scope: Clone,
{
    fn append(value: V) -> Cmd<V> {
        Cmd::Append(value)
    }

    fn read(from: Position) -> Cmd<V> {
        Cmd::Read { from }
    }

    fn classify(ind: Ind<V>) -> LogInd<V> {
        match ind {
            Ind::Ordered { position, from, value, .. } => LogInd::Ordered { position, from, value },
            // A log replica replays the positions an install covered, so it reports none.
            Ind::Installed { install, .. } => match install {},
            Ind::Contents { from, entries } => LogInd::Contents { from, entries },
            Ind::Configured { epoch, members } => LogInd::Configured { epoch, members },
            Ind::Left { epoch } => LogInd::Left { epoch },
            Ind::SessionEnded { peer, epoch } => LogInd::Boundary(Boundary::Ended { peer, epoch }),
            Ind::SessionEstablished { peer, epoch } => {
                LogInd::Boundary(Boundary::Established { peer, epoch })
            }
            Ind::StorageScopeEnded { peer } => LogInd::StorageScopeEnded { peer },
        }
    }
}

impl<V, M, L> ReplicatedStateMachine<V, M> for MultiPaxosReplica<V, M, L>
where
    V: Clone + Ord + Debug + Serialize + DeserializeOwned,
    M: StateMachine<V>,
    L: VolatileLink<Carried<V, M>>,
    L::Scope: Clone,
{
    fn submit(value: V) -> Self::Cmd {
        Cmd::Append(value)
    }

    fn reconfigure(members: BTreeSet<NodeId>) -> Self::Cmd {
        Cmd::Reconfigure(members)
    }

    fn classify(ind: Self::Ind) -> RsmInd<V, M::Out, M::Install> {
        match ind {
            Ind::Ordered { position, from, value, out } => {
                RsmInd::Applied { position, from, value, out }
            }
            Ind::Installed { through, install } => RsmInd::Installed { through, install },
            // Only a log can be read, and a log's reads answer through the log port. This arm is
            // reached only by a read built by hand and sent to a log replica through this port.
            Ind::Contents { .. } => unreachable!("a read is submitted only through the log port"),
            Ind::Configured { epoch, members } => RsmInd::Configured { epoch, members },
            Ind::Left { epoch } => RsmInd::Left { epoch },
            Ind::SessionEnded { peer, epoch } => RsmInd::Boundary(Boundary::Ended { peer, epoch }),
            Ind::SessionEstablished { peer, epoch } => {
                RsmInd::Boundary(Boundary::Established { peer, epoch })
            }
            Ind::StorageScopeEnded { peer } => RsmInd::StorageScopeEnded { peer },
        }
    }
}
