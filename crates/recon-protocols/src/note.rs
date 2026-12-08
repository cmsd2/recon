//! What a protocol says about a decision it took.
//!
//! The simulator's trace records what happened *to* a protocol — what it sent, what was delivered,
//! what it wrote. It cannot record what the protocol **decided**, and it is completely silent about
//! a decision whose outcome was to do nothing. That is the case that has cost this project the most:
//! a leader trusted by everyone that announced nothing left no trace event at all, and finding it
//! meant bisecting the whole stack by hand.
//!
//! # A note earns its place only where the trace cannot say it
//!
//! The rule, and it is the one that keeps narration from decaying. A note beside
//! `cx.indicate(Ind::StartEpoch { ts, leader })` restating the same thing adds nothing a reader
//! could not already see, and the two can now disagree — which is exactly how the docstring that
//! quoted a deadlocking resend clause its own comment said a test had replaced went wrong.
//!
//! Three things qualify:
//!
//! - a decision that produced no effect at all — a message refused, a candidate already passed;
//! - *why* an effect was produced, where the effect alone is ambiguous — `epoch_change` sends the
//!   same `NACK` on the wire whether it is refusing an announcement or volunteering how far it has
//!   reached, and a reader of the trace cannot tell those apart;
//! - nothing else, yet. The vocabulary grows one narrated module at a time.
//!
//! # One vocabulary per run
//!
//! A note's type belongs to the run rather than to a layer, exactly as a `TimerId` does: a composed
//! stack narrates in one vocabulary, and a note passes through composition untouched, with no
//! mapper and nothing for a parent to re-wrap. A parent letting a child's note through is not
//! endorsing it — the decision was the child's.
//!
//! That is why every protocol in this crate declares `type Note = Note`, including the twenty-five
//! that narrate nothing. The alternative — each layer naming its own vocabulary and parents
//! converting — was built and discarded: it put a `where` clause relating two type parameters on
//! every layer generic over a port, to express something no layer actually wanted to do.

use recon_core::NodeId;

/// A decision a protocol took, in the vocabulary this stack narrates in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Note {
    /// An announcement of a new epoch was refused. The trace holds the refusal that went back on
    /// the wire; it does not hold what was wrong with the announcement.
    EpochRefused { from: NodeId, ts: u64, why: Refusal },
    /// A peer's report of how far it had reached was not acted on. **Nothing at all reaches the
    /// trace from this decision** — it is the shape of silence that cost the most to diagnose.
    ReportIgnored { from: NodeId, nts: u64, why: Refusal },
    /// This process volunteered how far it had reached to a leader that may never have been told it
    /// had become one. The same `NACK` as a refusal goes on the wire, so the trace cannot tell the
    /// two decisions apart; this says which it was.
    ReachReported { leader: NodeId, nts: u64 },
    /// A leader was preempted by a higher ballot and did **not** take up another, because Ω no
    /// longer trusts it. **Nothing at all reaches the trace from this decision** — a leader that
    /// stops competing sends no message, sets no timer and raises no indication, so a run in which
    /// it correctly stood down and one in which it was never told apart look identical.
    LeadershipYielded { to: NodeId, round: u64 },
    /// A proposal was dropped because this leader already had one for the slot — Figure 7's
    /// `if ∄c' : ⟨s, c'⟩ ∈ proposals`, which is what keeps at most one commander per slot. The
    /// decision produces no effect whatever.
    ProposalIgnored { slot: u64 },
    /// A replica held requests it was not allowed to propose for, because `slot_in` had reached
    /// `slot_out + WINDOW` — Invariant R5. **Nothing at all reaches the trace from this decision**:
    /// a replica whose window is full sends nothing and looks exactly like one with nothing to do,
    /// which is the shape the fourth liveness violation wears.
    WindowFull { slot_in: u64, slot_out: u64 },
    /// A proposal outstanding past its threshold was proposed **again for the same slot** — the
    /// replica's half of Liu et al.'s fourth liveness fix. Where the leader is on this machine the
    /// proposal is a function call, so the repeat can reach the trace as nothing whatever; this
    /// says it happened, and the trace cannot tell it from a first proposal in any case.
    SlotReproposed { slot: u64 },
    /// A replica's own command lost its slot to somebody else's and went back into `requests` —
    /// Figure 1's `if c'' ≠ c' then requests := requests ∪ {c''}`. The decision produces no effect
    /// until the command is proposed again at a later slot, and a replica that dropped it instead
    /// would lose an append in silence.
    ProposalDisplaced { slot: u64 },
    /// State for every slot below `slot` was discarded, because enough replicas have applied it —
    /// the source's §4.2. **Nothing at all reaches the trace from this decision**: collecting sends
    /// no message, sets no timer and raises no indication, so a run that collects and one that has
    /// stopped collecting look identical from outside. Which matters, because stopping is the
    /// specified behaviour when too few replicas remain to report.
    CollectedBelow { slot: u64 },
    /// A replica asked a peer for the decisions from `slot` onwards, because the consensus beneath
    /// it has collected them and can no longer answer. **Nothing at all reaches the trace from the
    /// decision itself**, and the request that follows is indistinguishable on the wire from any
    /// other; this says why it was made.
    CaughtUpFrom { slot: u64 },
    /// A `p1a` or `p2a` from `from` went unanswered, because this process is recovering and not
    /// every member has yet answered its announcement, or because it has stopped. §4.3 in
    /// `multi_paxos_synod`; nothing else reaches the trace from a withheld vote.
    AnswerWithheld { from: NodeId },
    /// `witness` answered this process's announcement with a count above its own: a write its
    /// storage acknowledged is gone, and it stops. The indication says the scope ended; this says
    /// who saw it and what they saw.
    StorageScopeEnded { witness: NodeId, seen: u64 },
    /// A peer's snapshot through `slot` arrived and was not installed, because this replica had
    /// already applied that far — a second answer to one request, or a stale one. **Nothing at all
    /// reaches the trace from the decision**; this says the snapshot was seen and why it changed
    /// nothing.
    SnapshotIgnored { slot: u64 },
    /// A message from `from` for configuration `epoch` was dropped, because this process runs no
    /// instance for it: retired, never a member, or not heard of yet. **Nothing at all reaches the
    /// trace from the drop**; the sender's retry is what delivers anything that mattered.
    UnknownEpoch { from: NodeId, epoch: u64 },
}

/// Why something was refused or ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The sender is not the process this one currently trusts.
    NotTrusted { trusted: NodeId },
    /// The timestamp offered is not above what this process has already reached.
    NotAhead { reached: u64 },
    /// This process does not trust itself, so acting on the report is not its business.
    NotLeader { trusted: NodeId },
}
