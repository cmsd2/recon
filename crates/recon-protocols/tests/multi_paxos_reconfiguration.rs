//! Reconfiguring Multi-Paxos: the survey's `isreconfig` branch, a configuration taking effect
//! `WINDOW` slots after the slot that decides it, one Synod instance per configuration, and the
//! processes that join and leave.
//!
//! van Renesse, R. and Altinbuken, D. (2015) 'Paxos Made Moderately Complex', *ACM Computing
//! Surveys*, 47(3), §2.1 and Figure 1; Liu, Chand & Stoller (2019) for new leaders with new
//! acceptors.

use core::time::Duration;
use rand::SeedableRng;
use rand_chacha::ChaCha8Rng;
use recon_core::{
    Effect, Event, MemStore, NodeId, Position, SessionEvent, Store, Time, step_noting,
};
use recon_protocols::multi_paxos_replica::{
    Carried, Cmd, Command, Config as Membership, Durable, Entry, Ind, MultiPaxosReplica, Op,
    RequestId, Tagged, WINDOW,
};
use recon_protocols::multi_paxos_synod::{Slot, SynodMsg, Wire};
use recon_protocols::session_link::SessionLink;
use recon_protocols::{Log, Note, Timing};
use recon_sim::{Config, Sim};
use std::collections::BTreeSet;

const A: NodeId = NodeId::new(1);
const B: NodeId = NodeId::new(2);
const C: NodeId = NodeId::new(3);
const D: NodeId = NodeId::new(4);
const E: NodeId = NodeId::new(5);
const F: NodeId = NodeId::new(6);
const FIVE: [NodeId; 5] = [A, B, C, D, E];
const SIX: [NodeId; 6] = [A, B, C, D, E, F];
const THREE: [NodeId; 3] = [A, B, C];

const BOUND: Duration = Duration::from_millis(20);

fn timing() -> Timing {
    Timing { retransmit: Duration::from_millis(10), heartbeat: BOUND * 2, detect_after: BOUND * 6 }
}

type Replica = MultiPaxosReplica<u32, Log<u32>, SessionLink<Carried<u32>>>;
type Msg = Tagged<Wire<Carried<u32>>>;
/// What a log replica writes: its record, with the log machine's snapshot, and its entries.
type LogStore = MemStore<Durable<u32, Vec<(NodeId, u32)>>, Entry<u32>>;

fn synchronous(seed: u64) -> Config {
    Config::default().seed(seed).synchronous(BOUND).max_steps(10_000_000)
}

fn members(of: &[NodeId]) -> BTreeSet<NodeId> {
    of.iter().copied().collect()
}

/// Five members of configuration zero, and `F` waiting to join configuration one as `joining`.
fn sim_with(seed: u64, config: Config, joining: Option<Membership>) -> Sim<Replica> {
    sim_retaining(seed, config, joining, recon_protocols::multi_paxos_replica::RETAIN)
}

/// As [`sim_with`], with every replica keeping decisions for only `retain` slots.
fn sim_retaining(
    _seed: u64,
    config: Config,
    joining: Option<Membership>,
    retain: Slot,
) -> Sim<Replica> {
    let nodes: &'static [NodeId] = if joining.is_some() { &SIX } else { &FIVE };
    let mut s: Sim<Replica> = Sim::new(config.sessions(), nodes, move |me| {
        match (&joining, me) {
            (Some(config), F) => MultiPaxosReplica::joining(me, config.clone(), timing()),
            _ => MultiPaxosReplica::new(me, FIVE, timing()),
        }
        .with_retain(retain)
    });
    s.record_notes();
    s.deliver_session_events();
    s
}

fn settle(s: &mut Sim<Replica>) {
    s.run_for(Duration::from_millis(2000));
}

/// The values `node` reported applied, in order.
fn ordered_at(s: &Sim<Replica>, node: NodeId) -> Vec<u32> {
    s.trace()
        .indications_at(node)
        .filter_map(|i| match i {
            Ind::Ordered { value, .. } => Some(*value),
            _ => None,
        })
        .collect()
}

fn configured_at(s: &Sim<Replica>, node: NodeId) -> Vec<u64> {
    s.trace()
        .indications_at(node)
        .filter_map(|i| match i {
            Ind::Configured { epoch, .. } => Some(*epoch),
            _ => None,
        })
        .collect()
}

fn is_prefix(a: &[u32], b: &[u32]) -> bool {
    a.len() <= b.len() && a.iter().zip(b).all(|(x, y)| x == y)
}

/// Agreement, from the trace: every two processes' applied sequences are prefixes of one another.
/// The streams only grow, so if two processes had ever disagreed at a position, their final streams
/// would still disagree there: checking the end is checking after every event.
fn assert_agreement(s: &Sim<Replica>, nodes: &[NodeId]) {
    for &a in nodes {
        for &b in nodes {
            let (x, y) = (ordered_at(s, a), ordered_at(s, b));
            assert!(is_prefix(&x, &y) || is_prefix(&y, &x), "{a} and {b} diverged: {x:?} vs {y:?}");
        }
    }
}

// ------------------------------------------------- one replica, driven by hand

/// One log replica among three, its decisions and messages handed to it by the test.
struct Lone {
    replica: Replica,
    store: LogStore,
    rng: ChaCha8Rng,
    ids: u64,
    inds: Vec<Ind<u32>>,
    notes: Vec<Note>,
    sent: Vec<(NodeId, Msg)>,
}

impl Lone {
    fn new() -> Self {
        let mut lone = Lone {
            replica: MultiPaxosReplica::new(A, THREE, timing()),
            store: MemStore::default(),
            rng: ChaCha8Rng::seed_from_u64(5),
            ids: 0,
            inds: Vec::new(),
            notes: Vec::new(),
            sent: Vec::new(),
        };
        lone.event(Event::Init);
        lone
    }

    fn event(&mut self, event: Event<Cmd<u32>, Msg, SessionEvent>) {
        let effects = step_noting(
            &mut self.replica,
            event,
            Time::ZERO,
            &mut self.rng,
            &mut self.store,
            &mut self.ids,
            &mut self.notes,
        );
        for e in effects {
            match e {
                Effect::Indicate(ind) => self.inds.push(ind),
                Effect::Send { to, msg } => self.sent.push((to, msg)),
                Effect::SetTimer { .. } => {}
            }
        }
    }

    fn to(&mut self, epoch: u64, from: NodeId, msg: Carried<u32>) {
        self.event(Event::Msg { from, msg: Tagged { epoch, msg: Wire::Synod(msg) } });
    }

    fn decide(&mut self, epoch: u64, slot: Slot, command: Command<u32>) {
        self.to(epoch, B, SynodMsg::Decision { slot, command });
    }

    /// Reconfigure to `members` at `slot`, then fill the window with no-ops, so the new
    /// configuration owns the slots from `slot + WINDOW`.
    fn reconfigure_at(&mut self, slot: Slot, members: BTreeSet<NodeId>) {
        self.decide(0, slot, command(B, 100, Op::Reconfigure(members)));
        for t in slot + 1..slot + WINDOW {
            self.decide(0, t, command(B, 100 + t, Op::Noop));
        }
    }
}

fn command(from: NodeId, seq: u64, op: Op<u32>) -> Command<u32> {
    Command { from, cid: RequestId { incarnation: 0, seq }, op }
}

#[test]
fn a_message_for_an_unknown_epoch_is_dropped_and_its_retry_lands_once_the_instance_exists() {
    let mut lone = Lone::new();
    let later = command(C, 0, Op::App(7));
    lone.decide(1, WINDOW + 1, later.clone());
    assert!(
        lone.notes.iter().any(|n| matches!(n, Note::UnknownEpoch { from: B, epoch: 1 })),
        "dropped, and said so"
    );
    assert!(lone.replica.decision(WINDOW + 1).is_none(), "nothing was taken from it");

    lone.decide(0, 1, command(B, 0, Op::Reconfigure(members(&THREE))));
    assert_eq!(lone.replica.instances().collect::<Vec<_>>(), vec![0, 1], "a member starts epoch 1");
    lone.decide(1, WINDOW + 1, later.clone());
    assert_eq!(lone.replica.decision(WINDOW + 1), Some(&later), "the retry landed");
}

#[test]
fn a_reconfiguration_takes_a_slot_and_no_position_and_owns_the_slots_a_window_later() {
    let mut lone = Lone::new();
    lone.decide(0, 1, command(B, 0, Op::App(5)));
    lone.reconfigure_at(2, members(&THREE));
    let schedule = lone.replica.schedule();
    assert_eq!(schedule.last().map(|(c, from)| (c.epoch, *from)), Some((1, 2 + WINDOW)));
    assert_eq!(lone.replica.len(), 1, "only the application command took a position");
    assert_eq!(lone.replica.slot_out(), 2 + WINDOW, "every slot of the window was applied");
    assert!(
        lone.inds.iter().any(|i| matches!(i, Ind::Configured { epoch: 1, .. })),
        "and configuration one now owns the slots"
    );
}

// ------------------------------------------------- reconfiguring a running cluster

/// Submit a reconfiguration at `by` and run until every process in `at` has seen it take effect.
fn reconfigure(s: &mut Sim<Replica>, by: NodeId, to: &[NodeId], at: &[NodeId], epoch: u64) {
    s.command(by, Cmd::Reconfigure(members(to)));
    for _ in 0..40 {
        s.run_for(Duration::from_millis(100));
        if at.iter().all(|&n| configured_at(s, n).contains(&epoch)) {
            return;
        }
    }
    panic!("configuration {epoch} never took effect everywhere in {at:?}");
}

#[test]
fn every_member_agrees_on_the_new_configuration_and_where_it_begins() {
    let mut s = sim_with(200, synchronous(200), None);
    s.command(E, Cmd::Append(1));
    settle(&mut s);
    reconfigure(&mut s, E, &FIVE, &FIVE, 1);
    let schedules: Vec<_> = FIVE.iter().map(|&n| s.at(n).schedule().last().cloned()).collect();
    assert!(
        schedules.windows(2).all(|w| w[0] == w[1]),
        "the same schedule everywhere: {schedules:?}"
    );
    assert_eq!(schedules[0].as_ref().map(|(c, _)| c.epoch), Some(1));
}

#[test]
fn a_configuration_taking_effect_is_reported_between_the_old_commands_and_the_new() {
    let mut s = sim_with(201, synchronous(201), None);
    for v in [1, 2, 3] {
        s.command(E, Cmd::Append(v));
    }
    settle(&mut s);
    reconfigure(&mut s, E, &FIVE, &FIVE, 1);
    for v in [4, 5] {
        s.command(E, Cmd::Append(v));
    }
    settle(&mut s);
    for node in FIVE {
        let order: Vec<String> = s
            .trace()
            .indications_at(node)
            .filter_map(|i| match i {
                Ind::Ordered { value, .. } => Some(format!("{value}")),
                Ind::Configured { epoch, .. } => Some(format!("c{epoch}")),
                _ => None,
            })
            .collect();
        assert_eq!(order, ["1", "2", "3", "c1", "4", "5"], "{node}'s indications in slot order");
    }
}

#[test]
fn a_reconfiguration_in_a_quiet_run_takes_effect_by_filling_the_window_with_no_ops() {
    let mut s = sim_with(202, synchronous(202), None);
    settle(&mut s);
    reconfigure(&mut s, E, &FIVE, &FIVE, 1);
    let at_e = s.at(E);
    let noops = (1..at_e.slot_out())
        .filter(|t| at_e.decision(*t).is_some_and(|c| c.op == Op::Noop))
        .count();
    assert_eq!(noops as u64, WINDOW - 1, "exactly the window, less the reconfiguration's own slot");
    assert!(FIVE.iter().all(|&n| ordered_at(&s, n).is_empty()), "and no application command");
}

#[test]
fn a_reconfiguration_survives_a_restart() {
    let mut s = sim_with(203, synchronous(203), None);
    settle(&mut s);
    reconfigure(&mut s, E, &FIVE, &FIVE, 1);
    let before = s.at(A).schedule().to_vec();
    s.crash(A);
    let rest: Vec<NodeId> = FIVE.iter().copied().filter(|n| *n != A).collect();
    s.partition(&[&[A], &rest]);
    s.run_for(Duration::from_millis(200));
    s.restart(A);
    assert_eq!(s.at(A).schedule().last(), before.last(), "the configuration came back from disk");
    s.deliver_session_events();
    s.heal();
    s.deliver_session_events();
    s.command(E, Cmd::Append(9));
    settle(&mut s);
    assert_eq!(ordered_at(&s, A).last(), Some(&9), "and A takes part in it");
}

#[test]
fn agreement_holds_across_a_reconfiguration_under_a_leadership_change_in_the_window() {
    for seed in 0..12u64 {
        let mut s = sim_with(seed, synchronous(seed), None);
        settle(&mut s);
        s.command(E, Cmd::Reconfigure(members(&FIVE)));
        // Proposals in flight from every process while the reconfiguration decides.
        for (i, &n) in FIVE.iter().enumerate() {
            s.command(n, Cmd::Append(10 + i as u32));
        }
        // Step until some process has applied the reconfiguration, then take down the old
        // configuration's leader inside its window.
        let mut crashed = false;
        for _ in 0..200_000 {
            if !s.step() {
                break;
            }
            if FIVE.iter().any(|&n| s.at(n).schedule().len() > 1) {
                s.crash(E);
                crashed = true;
                break;
            }
        }
        assert!(crashed, "seed {seed}: the reconfiguration was applied, and the leader taken down");
        for (i, &n) in [A, B, C, D].iter().enumerate() {
            s.command(n, Cmd::Append(20 + i as u32));
        }
        s.run_for(Duration::from_millis(4000));
        let alive = [A, B, C, D];
        assert_agreement(&s, &alive);
        assert!(
            alive.iter().all(|&n| configured_at(&s, n).contains(&1)),
            "seed {seed}: the new configuration took effect despite the leadership change"
        );
        assert!(
            alive.iter().all(|&n| ordered_at(&s, n).len() >= 8),
            "seed {seed}: and everything submitted was applied"
        );
    }
}

#[test]
fn the_trace_contains_traffic_for_both_epochs_during_an_overlap() {
    let mut s = sim_with(204, synchronous(204), None);
    settle(&mut s);
    reconfigure(&mut s, E, &FIVE, &FIVE, 1);
    let epochs: BTreeSet<u64> = s.trace().sends().map(|(_, _, m)| m.epoch).collect();
    assert!(epochs.contains(&0) && epochs.contains(&1), "two instances ran: {epochs:?}");
}

#[test]
fn a_new_leader_fills_the_window_a_crashed_one_left() {
    // Nothing is submitted but the reconfiguration. The leader that applies it starts filling the
    // window and is taken down in that instant, so whatever it proposed dies with its commanders.
    // Only the old configuration's next leader, filling what is left on its own sweep, can let the
    // new configuration take effect.
    let mut s = sim_with(214, synchronous(214), None);
    settle(&mut s);
    s.command(E, Cmd::Reconfigure(members(&FIVE)));
    loop {
        assert!(s.step(), "the run ended before E applied the reconfiguration");
        if s.at(E).schedule().len() > 1 {
            break;
        }
    }
    s.crash(E);
    s.run_for(Duration::from_millis(4000));
    for node in [A, B, C, D] {
        assert!(configured_at(&s, node).contains(&1), "{node}: configuration one took effect");
    }
}

// ------------------------------------------------- retiring an old configuration

fn applied_report(slot_out: Slot) -> Carried<u32> {
    SynodMsg::Applied { slot_out, writes: 0 }
}

#[test]
fn an_old_configuration_is_kept_until_f_plus_one_members_have_applied_its_last_slot() {
    let mut lone = Lone::new();
    lone.reconfigure_at(1, members(&THREE));
    assert_eq!(
        lone.replica.slot_out(),
        1 + WINDOW,
        "every slot configuration zero owns is applied"
    );
    assert_eq!(
        lone.replica.instances().collect::<Vec<_>>(),
        vec![0, 1],
        "kept: nobody has reported"
    );

    lone.to(0, B, applied_report(1 + WINDOW));
    assert_eq!(
        lone.replica.instances().collect::<Vec<_>>(),
        vec![0, 1],
        "one report of three is not f + 1"
    );
    lone.to(0, C, applied_report(1 + WINDOW));
    assert_eq!(
        lone.replica.instances().collect::<Vec<_>>(),
        vec![1],
        "two of three is, so it is retired"
    );
    let record = lone.store.get().cloned().unwrap();
    assert_eq!(record.retired_below, 1);
    assert!(!record.synod.contains_key(&0), "its record went with it");
    assert!(
        lone.store
            .read_from(Position::START)
            .iter()
            .all(|e| !matches!(e, Entry::Synod { epoch: 0, .. })),
        "and its accepts"
    );
}

#[test]
fn a_lost_retirement_brings_back_an_instance_that_is_retired_again() {
    let mut lone = Lone::new();
    lone.reconfigure_at(1, members(&THREE));
    lone.to(0, B, applied_report(1 + WINDOW));
    lone.to(0, C, applied_report(1 + WINDOW));
    assert_eq!(lone.replica.instances().collect::<Vec<_>>(), vec![1]);
    let taken = lone.store.truncate(1);
    assert_eq!((taken.writes, taken.compactions), (0, 1), "the retirement was the last record");

    lone.replica = MultiPaxosReplica::new(A, THREE, timing());
    lone.event(Event::Recovery);
    assert_eq!(lone.store.get().map(|d| d.retired_below), Some(1), "retired again on recovery");
    assert_eq!(
        lone.replica.instances().collect::<Vec<_>>(),
        vec![1],
        "its watermark had already passed"
    );
}

#[test]
fn a_retired_configuration_still_answers_a_laggard() {
    let mut lone = Lone::new();
    lone.reconfigure_at(1, members(&THREE));
    lone.to(0, B, applied_report(1 + WINDOW));
    lone.to(0, C, applied_report(1 + WINDOW));
    assert_eq!(
        lone.replica.instances().collect::<Vec<_>>(),
        vec![1],
        "configuration zero is retired"
    );
    lone.sent.clear();

    // C missed the reconfiguration and re-proposes for slot 1 in the only configuration it knows.
    lone.to(0, C, SynodMsg::Propose { slot: 1, command: command(C, 9, Op::App(3)) });
    let answers: Vec<&Carried<u32>> = lone
        .sent
        .iter()
        .filter(|(to, m)| *to == C && m.epoch == 0)
        .filter_map(|(_, m)| match &m.msg {
            Wire::Synod(inner) => Some(inner),
            Wire::Detector(_) => None,
        })
        .collect();
    assert!(
        answers.iter().any(|m| matches!(
            m,
            SynodMsg::Decision { slot: 1, command } if matches!(command.op, Op::Reconfigure(_))
        )),
        "answered in configuration zero, with the reconfiguration C missed: {answers:?}"
    );

    // A heartbeat is not a request.
    lone.sent.clear();
    lone.to(0, C, applied_report(1));
    assert!(lone.sent.iter().all(|(to, m)| *to != C || m.epoch != 0), "a report draws no answer");
}

#[test]
fn retired_instances_do_not_accumulate_over_several_reconfigurations() {
    let mut s = sim_with(205, synchronous(205).collect_after(Duration::from_millis(100)), None);
    settle(&mut s);
    for epoch in 1..=3 {
        reconfigure(&mut s, E, &FIVE, &FIVE, epoch);
    }
    settle(&mut s);
    for node in FIVE {
        let r = s.at(node);
        assert_eq!(
            r.instances().collect::<Vec<_>>(),
            vec![3],
            "{node} kept only what it still needs"
        );
        assert!(r.schedule().len() <= 2, "{node}'s schedule is bounded: {:?}", r.schedule());
        let st = s.storage(node).unwrap();
        assert!(
            st.read_from(Position::START)
                .iter()
                .all(|e| !matches!(e, Entry::Synod { epoch, .. } if *epoch < 3)),
            "{node} holds no accept of a retired configuration"
        );
        assert_eq!(st.get().map(|d| d.retired_below), Some(3));
    }
}

// ------------------------------------------------- replacing, joining and leaving

fn isolate_and_restart(s: &mut Sim<Replica>, node: NodeId, nodes: &[NodeId]) {
    let rest: Vec<NodeId> = nodes.iter().copied().filter(|n| *n != node).collect();
    s.partition(&[&[node], &rest]);
    s.run_for(Duration::from_millis(200));
    s.restart(node);
    s.deliver_session_events();
    s.heal();
    s.deliver_session_events();
}

#[test]
fn removing_a_dead_member_releases_a_recovering_acceptor() {
    let mut s = sim_with(206, synchronous(206), None);
    s.command(E, Cmd::Append(1));
    settle(&mut s);
    s.crash(A); // for good
    s.crash(B);
    isolate_and_restart(&mut s, B, &FIVE);
    settle(&mut s);
    assert!(
        s.at(B).synod_for(0).is_some_and(|i| i.is_recovering()),
        "B is a learner: A, gone for good, never answers"
    );

    let survivors = [B, C, D, E];
    reconfigure(&mut s, E, &survivors, &survivors, 1);
    s.command(E, Cmd::Append(2));
    settle(&mut s);
    let ours = s.at(B).synod_for(1).expect("B runs configuration one");
    assert!(!ours.is_recovering(), "a new instance waits for nobody");
    assert!(voted_in(&s, B, 1), "and B voted in it");
    assert_eq!(ordered_at(&s, B).last(), Some(&2), "the new configuration decided with it");
}

/// Whether `node` answered a phase-two request in configuration `epoch`: a vote, from the trace,
/// since collection may already have discarded the accept itself. A leader's own acceptor answers
/// it without the network, so a vote handed to itself counts too.
fn voted_in(s: &Sim<Replica>, node: NodeId, epoch: u64) -> bool {
    let p2b = |m: &Msg| m.epoch == epoch && matches!(m.msg, Wire::Synod(SynodMsg::P2b { .. }));
    s.trace().sends().any(|(from, _, m)| from == node && p2b(m))
        || s.trace().handed_to_self().any(|(at, m)| at == node && p2b(m))
}

fn joining_f() -> Membership {
    Membership { epoch: 1, members: members(&[B, C, D, E, F]) }
}

#[test]
fn a_joiner_catches_up_through_a_snapshot_and_takes_part() {
    // F is started as a joiner from the beginning, before the reconfiguration is decided: its
    // messages for configuration one are dropped by everybody until they apply it, and retried. A
    // narrow retention window means the decisions F needs are no longer held by anyone by the time
    // it asks, so only a snapshot can bring it up.
    let mut s = sim_retaining(207, synchronous(207), Some(joining_f()), 4);
    for v in 1..=10 {
        s.command(E, Cmd::Append(v));
    }
    settle(&mut s);
    s.crash(A);
    reconfigure(&mut s, E, &[B, C, D, E, F], &[B, C, D, E], 1);
    s.command(E, Cmd::Append(11));
    s.run_for(Duration::from_millis(4000));

    assert_eq!(
        ordered_at(&s, F),
        ordered_at(&s, E),
        "F holds the same log, every position reported"
    );
    assert_eq!(ordered_at(&s, F), (1..=11).collect::<Vec<u32>>());
    assert!(
        s.trace()
            .sends()
            .any(|(_, to, m)| to == F && matches!(m.msg, Wire::Synod(SynodMsg::Cargo(_)))),
        "the history before it arrived by snapshot"
    );
    assert!(s.at(F).synod_for(1).is_some(), "F runs configuration one");
    assert!(voted_in(&s, F, 1), "and votes in it");
}

#[test]
fn a_joiner_started_after_the_reconfiguration_catches_up_from_an_empty_store() {
    let mut s = sim_with(208, synchronous(208), Some(joining_f()));
    s.crash(F);
    for v in [1, 2] {
        s.command(E, Cmd::Append(v));
    }
    settle(&mut s);
    reconfigure(&mut s, E, &[B, C, D, E, F], &[B, C, D, E], 1);
    s.command(E, Cmd::Append(3));
    settle(&mut s);
    s.restart_empty(F);
    s.deliver_session_events();
    s.command(E, Cmd::Append(4));
    s.run_for(Duration::from_millis(4000));
    assert_eq!(ordered_at(&s, F), vec![1, 2, 3, 4], "everything F holds came from its peers");
}

#[test]
fn a_removed_member_serves_its_old_configuration_then_leaves() {
    let mut s = sim_with(209, synchronous(209), None);
    s.command(E, Cmd::Append(1));
    settle(&mut s);
    let rest = [B, C, D, E];
    reconfigure(&mut s, E, &rest, &rest, 1);
    s.run_for(Duration::from_millis(2000));
    let from = s.at(E).schedule().last().map(|(_, from)| *from).unwrap();
    assert!(s.at(A).is_stopped(), "A left");
    assert!(
        s.trace().indications_at(A).any(|i| matches!(i, Ind::Left { epoch: 1 })),
        "and said so"
    );
    assert!(s.at(A).slot_out() >= from, "but only after applying every slot it served");
    let before = ordered_at(&s, A).len();
    s.command(E, Cmd::Append(2));
    settle(&mut s);
    assert_eq!(ordered_at(&s, A).len(), before, "it applies nothing further");
    assert_eq!(ordered_at(&s, E).last(), Some(&2), "while the others carry on");
}

// ------------------------------------------------- durability, cost and send rate

#[test]
fn a_member_that_crashes_inside_the_window_recovers_into_the_new_configuration() {
    let mut s = sim_with(210, synchronous(210), None);
    settle(&mut s);
    s.command(E, Cmd::Reconfigure(members(&FIVE)));
    // Step until A has applied the reconfiguration and not yet seen it take effect.
    loop {
        assert!(s.step(), "the run ended first");
        if s.at(A).schedule().len() > 1 && configured_at(&s, A).is_empty() {
            break;
        }
    }
    s.crash(A);
    isolate_and_restart(&mut s, A, &FIVE);
    assert_eq!(s.at(A).schedule().last().map(|(c, _)| c.epoch), Some(1), "from its own disk");
    s.command(E, Cmd::Append(5));
    s.run_for(Duration::from_millis(3000));
    assert!(configured_at(&s, A).contains(&1));
    assert_eq!(ordered_at(&s, A).last(), Some(&5), "and does something new in it");
    assert_eq!(
        s.at(A).instances().collect::<Vec<_>>(),
        vec![1],
        "and the old instance it recovered is retired, though nobody else reports in it any more"
    );
}

#[test]
fn a_member_that_crashes_after_a_reconfiguration_recovers_into_it() {
    let mut s = sim_with(211, synchronous(211), None);
    settle(&mut s);
    reconfigure(&mut s, E, &FIVE, &FIVE, 1);
    s.command(E, Cmd::Append(1));
    settle(&mut s);
    s.crash(A);
    isolate_and_restart(&mut s, A, &FIVE);
    assert_eq!(
        s.at(A).instances().last(),
        Some(1),
        "configuration one's instance, from its own disk"
    );
    s.command(E, Cmd::Append(2));
    settle(&mut s);
    assert_eq!(ordered_at(&s, A).last(), Some(&2));
}

#[test]
fn a_reconfiguration_costs_what_the_algorithm_needs() {
    let mut s = sim_with(212, synchronous(212), None);
    settle(&mut s);
    reconfigure(&mut s, E, &FIVE, &FIVE, 1);
    settle(&mut s);
    for node in FIVE {
        let st = s.storage(node).unwrap();
        let window_entries = st
            .read_from(Position::START)
            .iter()
            .filter(|e| matches!(e, Entry::Applied { command, .. } if !matches!(command.op, Op::App(_))))
            .count();
        assert_eq!(
            window_entries as u64, WINDOW,
            "{node}: the reconfiguration and its no-ops, one record each"
        );
        assert_eq!(
            st.get().map(|d| d.retired_below),
            Some(1),
            "{node}: configuration zero retired"
        );
    }
    let ballots: BTreeSet<String> = s
        .trace()
        .sends()
        .filter(|(_, _, m)| m.epoch == 1)
        .filter_map(|(_, _, m)| match &m.msg {
            Wire::Synod(SynodMsg::P1a { ballot, .. }) => Some(format!("{ballot:?}")),
            _ => None,
        })
        .collect();
    assert_eq!(ballots.len(), 1, "one phase one for the new configuration: {ballots:?}");
}

#[test]
fn the_send_rate_is_flat_after_several_reconfigurations() {
    let mut s = sim_with(213, synchronous(213), None);
    settle(&mut s);
    for epoch in 1..=3 {
        reconfigure(&mut s, E, &FIVE, &FIVE, epoch);
    }
    settle(&mut s);
    common::assert_send_rate_flat!(s, Duration::from_millis(400), 4);
}

mod common;
