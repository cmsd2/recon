//! Distributed algorithms, written as sans-IO protocols.
//!
//! Each module is one abstraction from Cachin, Guerraoui & Rodrigues, *Introduction to
//! Reliable and Secure Distributed Programming* — transcribed so that the code can be read
//! against the page. The pseudocode each one implements is quoted in its module documentation.
//!
//! The bottom abstraction, fair-loss links, is not here: it is what the simulator provides.

pub mod best_effort_broadcast;
pub mod consensus_based_total_order_broadcast;
pub mod detector;
pub mod epoch_change;
pub mod epoch_consensus;
pub mod eventual_leader_detector;
pub mod eventually_perfect_failure_detector;
pub mod fair_loss_link;
pub mod flooding_consensus;
pub mod lazy_probabilistic_broadcast;
pub mod leader_driven_consensus;
pub mod link;
pub mod logged_epoch_change;
pub mod logged_epoch_consensus;
pub mod logged_leader_driven_consensus;
pub mod logged_link;
pub mod logged_uniform_reliable_broadcast;
pub mod logged_uniform_total_order_broadcast;
pub mod majority_ack_uniform_reliable_broadcast;
pub mod multi_paxos_replica;
pub mod multi_paxos_synod;
pub mod note;
pub mod perfect_failure_detector;
pub mod perfect_link;
pub mod probabilistic_broadcast;
pub mod reliable_broadcast;
pub mod replicated_state_machine;
pub mod session_link;
pub mod stacks;
pub mod stubborn_broadcast;
pub mod stubborn_link;
pub mod timing;
pub mod total_order_log;
pub mod uniform_reliable_broadcast;

pub use best_effort_broadcast::BestEffortBroadcast;
pub use consensus_based_total_order_broadcast::ConsensusBasedTotalOrderBroadcast;
pub use detector::{Detector, DetectorInd};
pub use eventually_perfect_failure_detector::EventuallyPerfectFailureDetector;
pub use fair_loss_link::FairLossLink;
pub use flooding_consensus::FloodingConsensus;
pub use logged_epoch_change::LoggedEpochChange;
pub use logged_epoch_consensus::LoggedEpochConsensus;
pub use logged_leader_driven_consensus::LoggedLeaderDrivenConsensus;
pub use logged_link::LoggedLink;
pub use logged_uniform_reliable_broadcast::LoggedUniformReliableBroadcast;
pub use logged_uniform_total_order_broadcast::LoggedUniformTotalOrderBroadcast;
pub use majority_ack_uniform_reliable_broadcast::MajorityAckUniformReliableBroadcast;
pub use multi_paxos_replica::MultiPaxosReplica;
pub use multi_paxos_synod::MultiPaxosSynod;
pub use note::{Note, Refusal};
pub use perfect_failure_detector::PerfectFailureDetector;
pub use perfect_link::PerfectLink;
pub use reliable_broadcast::ReliableBroadcast;
pub use replicated_state_machine::{Installed, Log, ReplicatedStateMachine, RsmInd, StateMachine};
pub use session_link::SessionLink;
pub use stubborn_broadcast::StubbornBroadcast;
pub use stubborn_link::StubbornLink;
pub use timing::Timing;
pub use total_order_log::{LogInd, TotalOrderLog};
pub use uniform_reliable_broadcast::UniformReliableBroadcast;
