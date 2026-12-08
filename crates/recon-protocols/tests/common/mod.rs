//! What the leader-driven family's suites share: five processes, one delivery bound, and the
//! timing every module is configured with.
//!
//! `detect_after` is three heartbeats, and a heartbeat is two bounds, so under `synchronous(BOUND)`
//! the detector is accurate; a noisy configuration withdraws that.

#![allow(dead_code)]

use core::time::Duration;
use recon_core::NodeId;
use recon_protocols::Timing;

pub const A: NodeId = NodeId::new(1);
pub const B: NodeId = NodeId::new(2);
pub const C: NodeId = NodeId::new(3);
pub const D: NodeId = NodeId::new(4);
pub const E: NodeId = NodeId::new(5);
pub const ALL: [NodeId; 5] = [A, B, C, D, E];

/// The simulator's delivery bound in synchronous mode.
pub const BOUND: Duration = Duration::from_millis(20);

pub fn retransmit() -> Duration {
    Duration::from_millis(10)
}
pub fn heartbeat() -> Duration {
    BOUND * 2
}
pub fn timeout() -> Duration {
    heartbeat() * 3
}
pub fn timing() -> Timing {
    Timing { retransmit: retransmit(), heartbeat: heartbeat(), detect_after: timeout() }
}

/// Assert that what a run sends per window of time does not grow with how long it has been running.
///
/// Run the work first, then call this: it measures `windows` successive windows of `window` and
/// requires the last to be no more than a tenth above the first. A stack that answers every
/// redelivery with a fresh stubborn transmission fails this within three windows — that is the
/// defect it was written to catch — while a stack whose stubborn children retransmit a *fixed* set
/// passes, because a fixed set is a flat rate.
///
/// A macro rather than a function because `Sim<P>`'s methods carry bounds each suite satisfies
/// differently.
macro_rules! assert_send_rate_flat {
    ($sim:expr, $window:expr, $windows:expr) => {{
        let mut counts: Vec<usize> = Vec::new();
        let mut prev = $sim.trace().send_count();
        for _ in 0..$windows {
            $sim.run_for($window);
            let now = $sim.trace().send_count();
            counts.push(now - prev);
            prev = now;
        }
        let first = counts[0];
        let last = *counts.last().expect("at least one window");
        assert!(first > 0, "nothing was sent, so there is no rate to be flat");
        assert!(
            last <= first + first / 10,
            "the send rate grew with time — work is bounded by how long the run has been going, \
             not by membership: sends per window {counts:?}"
        );
    }};
}
pub(crate) use assert_send_rate_flat;

/// How many records [`recon_sim::Sim::restart_truncated`] must take from `node` so that exactly
/// `writes` acknowledged writes go.
///
/// A truncation takes records newest first, and a compaction is a record that is not a write: a
/// process whose watermark advanced after its last write has compactions on top. A test that means
/// to lose writes counts back past them, here, from the trace's own account of what was written,
/// rather than guessing a number that a change in write cadence silently turns into "lost only
/// compactions". Assumes no process died inside a write, since the trace does not say whether that
/// write landed.
pub fn records_covering_writes<M, I, N, C>(
    events: &[recon_sim::TraceEvent<M, I, N, C>],
    node: NodeId,
    writes: u64,
) -> u64 {
    let mut records = 0;
    let mut seen = 0;
    for e in events.iter().rev() {
        if seen == writes {
            break;
        }
        if let recon_sim::TraceEvent::Wrote { node: n, kind, .. } = e {
            if *n != node {
                continue;
            }
            records += 1;
            if *kind != recon_core::WriteKind::Compact {
                seen += 1;
            }
        }
    }
    records
}

/// A machine whose state stays one number however many commands it applies: the bounded machine
/// the snapshot suites need. Adds each command to a total and returns the new total.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Counter {
    pub total: u64,
}

impl recon_protocols::StateMachine<u32> for Counter {
    type Out = u64;
    type Snapshot = u64;
    const SNAPSHOTS: bool = true;
    type ReadFrom = recon_protocols::replicated_state_machine::NoRead;
    type Install = u64;

    fn apply(&mut self, _from: NodeId, value: &u32) -> u64 {
        self.total += u64::from(*value);
        self.total
    }

    fn snapshot(&self) -> u64 {
        self.total
    }

    fn restore(snapshot: u64) -> Self {
        Counter { total: snapshot }
    }

    fn read(
        &self,
        from: &recon_protocols::replicated_state_machine::NoRead,
    ) -> (recon_core::Position, Vec<u32>) {
        match *from {}
    }

    fn install(
        &mut self,
        snapshot: u64,
        _reported: u64,
    ) -> recon_protocols::Installed<u32, u64, u64> {
        self.total = snapshot;
        recon_protocols::Installed::Report(snapshot)
    }
}
