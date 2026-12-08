//! The replicated state machine port: what a layer above a replica that applies commands to a state
//! machine may depend on, and the whole of what it may.
//!
//! van Renesse, R. and Altinbuken, D. (2015) 'Paxos Made Moderately Complex', *ACM Computing
//! Surveys*, 47(3), pp. 1–36. Figure 1's replica is `Replica(leaders, initial_state)`, and its
//! `perform` applies a command to the application state and answers the client with the result:
//!
//! ```text
//! ⟨next, result⟩ := op(state);
//! atomic
//!   state := next; slot_out := slot_out + 1;
//! end atomic
//! send(κ, ⟨response, cid, result⟩);
//! ```
//!
//! [`StateMachine`] is `initial_state` (its `Default`) and `op` (its `apply`). §4.2 assumes the state
//! exists and moves between replicas: "replicas can learn decisions, and the application state that
//! results from those decisions, from one another". [`StateMachine::snapshot`] and
//! [`StateMachine::restore`] are that state, in a form that can be written down and sent.
//!
//! # Two ports, because a bounded machine is not a log
//!
//! [`crate::total_order_log::TotalOrderLog`] promises a read of the sequence from any position. A
//! replica whose machine is a [`Log`] keeps that promise; one whose machine is a counter or a map has
//! taken snapshots and no longer holds the commands below them, so it cannot. Widening the log port
//! to admit it would withdraw the promise from every implementation behind that port. So this is a
//! second port: a submission, each command applied with its result, and — the one thing a log never
//! needs to say — that a snapshot stood in for positions the layer above will never see as commands.

use core::fmt::Debug;
use recon_core::{NodeId, Position, Protocol};
use serde::{Serialize, de::DeserializeOwned};

use crate::link::Boundary;

/// Figure 1's application: `initial_state` is the machine's `Default`, `op(state)` is `apply`.
///
/// **Deterministic, or nothing here holds.** Every replica applies the same commands in the same
/// order and must reach the same state and return the same results; a machine that reads a clock
/// or a random number breaks that, and nothing can detect it.
pub trait StateMachine<V>: Default {
    /// What applying a command returns — Figure 1's `result`, sent back to `κ`.
    type Out: Clone + Debug + PartialEq + Eq;
    /// The machine's state, in a form that can be written down and sent to another replica.
    type Snapshot: Clone + Debug + PartialEq + Eq + Serialize + DeserializeOwned;
    /// Whether taking a snapshot bounds anything. A machine whose snapshot grows with every command
    /// — [`Log`], whose state is the sequence — gains nothing from taking one and pays a rewrite of
    /// everything each time. It can still be *installed* from a peer.
    const SNAPSHOTS: bool;
    /// Where a read starts. [`Position`] for [`Log`]; [`NoRead`] for a machine that is not a log, so
    /// that a read of it cannot be constructed — the type, not a comment, says a counter has no
    /// sequence to read.
    type ReadFrom: Clone + Debug + PartialEq + Eq;
    /// What the layer above is told when a peer's snapshot replaces positions it never saw.
    /// [`NoInstall`] for [`Log`], which replays the positions instead, so a log replica's port
    /// classification stays total without an arm that cannot happen.
    type Install: Clone + Debug + PartialEq + Eq;

    /// Apply the command `value`, submitted by `from`. The originator is part of Figure 1's command
    /// `⟨κ, cid, op⟩`, and [`Log`] needs it to replay what a snapshot covered.
    fn apply(&mut self, from: NodeId, value: &V) -> Self::Out;
    /// The state as it stands.
    fn snapshot(&self) -> Self::Snapshot;
    /// The machine whose state `snapshot` is.
    fn restore(snapshot: Self::Snapshot) -> Self;
    /// The sequence from `from`, and the position it starts at.
    fn read(&self, from: &Self::ReadFrom) -> (Position, Vec<V>);
    /// Become the machine `snapshot` describes, having reported `reported` positions so far, and
    /// say what the layer above must be told about the positions in between.
    fn install(
        &mut self,
        snapshot: Self::Snapshot,
        reported: u64,
    ) -> Installed<V, Self::Out, Self::Install>;
}

/// What installing a snapshot owes the layer above.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Installed<V, O, I> {
    /// Every position the snapshot covered, with its originator and result, to be reported as if
    /// applied — what a log does, since its snapshot holds the commands.
    Replay(Vec<(NodeId, V, O)>),
    /// The positions arrive as state, and this is what to report.
    Report(I),
}

/// A machine with no sequence to read. Uninhabited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoRead {}

/// A machine that never reports an installation, because it replays. Uninhabited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoInstall {}

/// The machine whose state is the ordered sequence itself — what a replica without a machine was.
///
/// Applying appends; the result is nothing. It declares [`StateMachine::SNAPSHOTS`] false: its
/// snapshot is the whole sequence, so taking one would rewrite everything and bound nothing. A
/// replica over it is unbounded for that reason and no other, and says so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Log<V> {
    entries: Vec<(NodeId, V)>,
}

impl<V> Default for Log<V> {
    fn default() -> Self {
        Log { entries: Vec::new() }
    }
}

impl<V> Log<V> {
    /// Every command applied, with its originator, in order.
    pub fn entries(&self) -> &[(NodeId, V)] {
        &self.entries
    }

    /// How many commands have been applied.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl<V> StateMachine<V> for Log<V>
where
    V: Clone + Debug + PartialEq + Eq + Serialize + DeserializeOwned,
{
    type Out = ();
    type Snapshot = Vec<(NodeId, V)>;
    const SNAPSHOTS: bool = false;
    type ReadFrom = Position;
    type Install = NoInstall;

    fn apply(&mut self, from: NodeId, value: &V) {
        self.entries.push((from, value.clone()));
    }

    fn snapshot(&self) -> Vec<(NodeId, V)> {
        self.entries.clone()
    }

    fn restore(snapshot: Vec<(NodeId, V)>) -> Self {
        Log { entries: snapshot }
    }

    fn read(&self, from: &Position) -> (Position, Vec<V>) {
        (*from, self.entries.iter().skip(from.0 as usize).map(|(_, v)| v.clone()).collect())
    }

    /// Replays: the snapshot holds the commands, so every position it covered is reported as one.
    fn install(
        &mut self,
        snapshot: Vec<(NodeId, V)>,
        reported: u64,
    ) -> Installed<V, (), NoInstall> {
        let replay =
            snapshot.iter().skip(reported as usize).map(|(n, v)| (*n, v.clone(), ())).collect();
        self.entries = snapshot;
        Installed::Replay(replay)
    }
}

/// What a layer above a replicated state machine may depend on, and the whole of what it may.
///
/// Satisfying the port is a decision, as it is for [`crate::total_order_log::TotalOrderLog`]; a
/// protocol that has not made it is rejected when the project is built:
///
/// ```compile_fail
/// # struct NotAMachine;
/// # #[derive(Debug, Clone, PartialEq, Eq)]
/// # struct Whatever;
/// # impl recon_core::Protocol for NotAMachine {
/// #     type Cmd = Whatever;
/// #     type Ind = Whatever;
/// #     type Msg = Whatever;
/// #     type Scope = core::convert::Infallible;
/// #     type Note = recon_protocols::Note;
/// #     type Meta = core::convert::Infallible;
/// #     type Entry = core::convert::Infallible;
/// #     fn on_cmd(&mut self, _: Whatever, _: &mut recon_core::ProtoCx<'_, Self>) {}
/// #     fn on_msg(&mut self, _: recon_core::NodeId, _: Whatever,
/// #               _: &mut recon_core::ProtoCx<'_, Self>) {}
/// #     fn on_timer(&mut self, _: recon_core::TimerId,
/// #                 _: &mut recon_core::ProtoCx<'_, Self>) {}
/// # }
/// use recon_protocols::replicated_state_machine::{Log, ReplicatedStateMachine};
/// fn requires_a_machine<R: ReplicatedStateMachine<u32, Log<u32>>>() {}
/// requires_a_machine::<NotAMachine>();
/// ```
pub trait ReplicatedStateMachine<V, M: StateMachine<V>>: Protocol<Note = crate::Note> {
    /// The request that submits `value` for every replica to apply.
    fn submit(value: V) -> Self::Cmd;

    /// The request that submits a new configuration with these members, decided like any other
    /// command. The machine never sees it.
    fn reconfigure(members: std::collections::BTreeSet<NodeId>) -> Self::Cmd;

    /// What this indication means to the layer above. Total, as every port's classification is: an
    /// indication a layer above could not classify is one it could only drop.
    fn classify(ind: Self::Ind) -> RsmInd<V, M::Out, M::Install>;
}

/// What an indication from any replicated state machine amounts to, in the port's own vocabulary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RsmInd<V, O, I> {
    /// The command `value`, submitted by `from`, was applied at `position` and returned `out`.
    Applied { position: Position, from: NodeId, value: V, out: O },
    /// A snapshot stood in for every position below `through`: the layer above will not see those
    /// as commands, and `install` is what the machine reports of the state they produced. Reported
    /// before the command at `through`. Silently continuing from a later position would absorb the
    /// end of the guarantee that every position is reported.
    Installed { through: Position, install: I },
    /// A scope that part of this replica's guarantee held within has changed.
    Boundary(Boundary),
    /// `peer`'s storage scope ended: a member witnessed a write `peer`'s storage had acknowledged and
    /// no longer has. If `peer` is this process, it applies nothing further under this identity.
    StorageScopeEnded { peer: NodeId },
    /// Configuration `epoch`, with these members, now owns the slots: reported after the last
    /// command of the one before it and before the first of its own.
    Configured { epoch: u64, members: std::collections::BTreeSet<NodeId> },
    /// This process is in no configuration it still serves: the end of its membership scope.
    Left { epoch: u64 },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_replays_its_entries_with_their_originators() {
        let (a, b) = (NodeId::new(1), NodeId::new(2));
        let mut log: Log<u32> = Log::default();
        log.apply(a, &7);
        log.apply(b, &8);
        let restored = Log::<u32>::restore(log.snapshot());
        assert_eq!(restored.entries(), &[(a, 7), (b, 8)]);
        assert_eq!(restored, log);
    }

    #[test]
    fn installing_into_a_log_replays_what_it_had_not_reported() {
        let (a, b) = (NodeId::new(1), NodeId::new(2));
        let mut ahead: Log<u32> = Log::default();
        for (n, v) in [(a, 1), (b, 2), (a, 3)] {
            ahead.apply(n, &v);
        }
        let mut behind: Log<u32> = Log::default();
        behind.apply(a, &1);
        let replay = behind.install(ahead.snapshot(), 1);
        assert_eq!(replay, Installed::Replay(vec![(b, 2, ()), (a, 3, ())]));
        assert_eq!(behind, ahead);
        assert_eq!(behind.read(&Position(1)), (Position(1), vec![2, 3]));
    }

    #[test]
    fn the_log_takes_no_snapshot_of_its_own() {
        const { assert!(!<Log<u32> as StateMachine<u32>>::SNAPSHOTS) };
    }
}
