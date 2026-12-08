//! The Multi-Paxos replica of *Paxos Made Moderately Complex* Figure 1, against its own claims.
//!
//! The shared port suite in `tests/total_order_log.rs` holds this module to the same properties as
//! the other two logs. What is here is what only this implementation shows: slots that decide
//! independently and out of order, a window that stops proposals, a command that loses its slot and
//! comes back, and the fourth liveness violation with its one decision dropped rather than a lossy
//! link switched on.
//!
//! Two sources of schedule, as the Synod suite has. The simulator gives breadth. [`Hand`] gives
//! "lose exactly this message and nothing else", which the simulator cannot: one wire, one link.

use core::time::Duration;
use rand::SeedableRng;
use rand_chacha::ChaCha8Rng;
use recon_core::{
    Effect, Event, MemStore, NodeId, Position, SessionEvent, Store, Time, TimerId, step_noting,
};
use recon_protocols::multi_paxos_replica::{
    Carried, Cmd, Command, Config as Membership, Durable, Entry, Ind, MultiPaxosReplica, Op,
    RequestId, Tagged,
};
use recon_protocols::multi_paxos_synod::{Slot, SynodMsg, Wire};
use recon_protocols::session_link::SessionLink;
use recon_protocols::{Log, Note, Timing};
use recon_sim::{Config, Sim};
use std::collections::BTreeMap;

const A: NodeId = NodeId::new(1);
const B: NodeId = NodeId::new(2);
const C: NodeId = NodeId::new(3);
const D: NodeId = NodeId::new(4);
const E: NodeId = NodeId::new(5);
const FIVE: [NodeId; 5] = [A, B, C, D, E];
const THREE: [NodeId; 3] = [A, B, C];

const BOUND: Duration = Duration::from_millis(20);

fn timing() -> Timing {
    Timing { retransmit: Duration::from_millis(10), heartbeat: BOUND * 2, detect_after: BOUND * 6 }
}

type Replica = MultiPaxosReplica<u32, Log<u32>, SessionLink<Carried<u32>>>;
type Msg = Tagged<Wire<Carried<u32>>>;
/// What a log replica writes: its record, with the log machine's snapshot, and its entries.
type LogStore = MemStore<Durable<u32, Vec<(NodeId, u32)>>, Entry<u32>>;

fn replica_over(members: &'static [NodeId]) -> impl Fn(NodeId) -> Replica {
    move |me| MultiPaxosReplica::new(me, members.iter().copied(), timing())
}

fn sim_of(members: &'static [NodeId], config: Config) -> Sim<Replica> {
    let mut s: Sim<Replica> = Sim::new(config.sessions(), members, replica_over(members));
    // Three of this module's decisions produce no effect at all — a window that stopped a
    // proposal, a command put back, a slot asked for again — so the narration is the only place
    // they land. Recording it for every test costs nothing and is what those tests read.
    s.record_notes();
    s.deliver_session_events();
    s
}

fn synchronous(seed: u64) -> Config {
    Config::default().seed(seed).synchronous(BOUND).max_steps(10_000_000)
}

/// Long enough for a leadership change and a re-proposal, which is what the slowest legitimate
/// path here costs. Not a sequencing device: every test that depends on an *order* of events steps.
fn settle(s: &mut Sim<Replica>) {
    s.run_for(Duration::from_millis(2000));
}

/// The sequence `node` ordered, from its own indications.
fn ordered_at(s: &Sim<Replica>, node: NodeId) -> Vec<u32> {
    s.trace()
        .indications_at(node)
        .filter_map(|i| match i {
            Ind::Ordered { value, .. } => Some(*value),
            _ => None,
        })
        .collect()
}

/// The positions `node` reported, in the order it reported them.
fn positions_at(s: &Sim<Replica>, node: NodeId) -> Vec<Position> {
    s.trace()
        .indications_at(node)
        .filter_map(|i| match i {
            Ind::Ordered { position, .. } => Some(*position),
            _ => None,
        })
        .collect()
}

fn notes_at(s: &Sim<Replica>, node: NodeId) -> Vec<Note> {
    s.trace().notes().filter(|(n, _)| *n == node).map(|(_, note)| note.clone()).collect()
}

// ---------------------------------------------------------------- task 3: the command

#[test]
fn a_command_names_who_asked_and_which_request_of_theirs_it_is() {
    // `c = ⟨κ, cid, op⟩`. Both identifying halves earn their place: `from` is what the port's
    // `Ordered` reports, and `cid` is what keeps two appends of the same value from collapsing into
    // one entry under `perform`'s already-applied check.
    let first = RequestId { incarnation: 0, seq: 0 };
    let second = RequestId { incarnation: 0, seq: 1 };
    let one = Command { from: A, cid: first, op: Op::App(7u32) };
    let two = Command { from: A, cid: second, op: Op::App(7u32) };
    let other = Command { from: B, cid: first, op: Op::App(7u32) };
    let reborn = Command { from: A, cid: RequestId { incarnation: 1, seq: 0 }, op: Op::App(7u32) };
    assert_ne!(one, two, "two appends of the same value at one process must differ");
    assert_ne!(one, other, "the same value at two processes must differ");
    assert_ne!(one, reborn, "and the same request number after a restart must differ too");
}

#[test]
fn two_appends_of_the_same_value_take_two_positions() {
    // The consequence of `cid`, end to end. `perform` skips a command it has already applied, so
    // without a request identifier the second append would silently become nothing.
    let mut s = sim_of(&FIVE, synchronous(1));
    s.command(A, Cmd::Append(7));
    s.command(A, Cmd::Append(7));
    settle(&mut s);

    for node in FIVE {
        assert_eq!(ordered_at(&s, node), vec![7, 7], "{node} lost one of two identical appends");
    }
}

#[test]
fn the_wire_survives_encoding() {
    let mut s = sim_of(&FIVE, synchronous(2));
    s.enable_codec_check();
    s.command(E, Cmd::Append(42));
    settle(&mut s);
    // The codec check panics inside the sim on a round trip that does not match, so reaching here
    // with traffic having flowed is the assertion. The floor keeps it from passing vacuously.
    assert!(s.trace().send_count() > 0, "nothing was encoded, so nothing was checked");
    assert!(!ordered_at(&s, E).is_empty(), "and nothing was ordered, so no command was encoded");
}

// ---------------------------------------------------------------- task 4: the replica

#[test]
fn a_request_appended_at_a_process_that_does_not_lead_is_proposed_by_the_one_that_does() {
    // §4.4's colocation, seen from above: a replica hands its proposal to the leader on its own
    // machine, and that leader forwards it to the one Ω trusts. Ω trusts the highest rank from the
    // first heartbeat, so A is passive for the whole run and its append still has to be ordered —
    // by E, under E's ballot.
    let mut s = sim_of(&FIVE, synchronous(3));
    s.command(A, Cmd::Append(11));
    s.step_now();
    assert!(ordered_at(&s, A).is_empty(), "nothing can have been ordered in the same instant");

    settle(&mut s);
    assert!(!s.at(A).synod().is_trusted(), "A must be passive, or the forward is not what ran");
    assert!(s.at(E).synod().is_trusted(), "and E must be the one that leads");
    for node in FIVE {
        assert_eq!(ordered_at(&s, node), vec![11], "{node} never ordered the passive append");
    }
}

#[test]
fn positions_are_contiguous_and_track_the_slots_applied() {
    // `Position` and `Slot` are both `u64` and are not interchangeable — the mix-up the types
    // cannot catch. Positions count entries actually ordered and start at `Position::START`; slots
    // count consensus instances and start at 1. They diverge by exactly the number of commands
    // decided in more than one slot, and this asserts that count is zero for a run through this
    // port.
    //
    // **A duplicate is not reachable through this port as it stands, and that is why this asserts
    // the equality rather than a divergence.** A command is minted at exactly one replica, carries
    // that replica's `cid`, and occupies at most one slot at a time — displaced, it is re-queued
    // and proposed for a later slot, and R1 keeps the slot it lost from ever deciding it. The
    // source's duplicate comes from a *client* retrying a request to several replicas, which is a
    // vocabulary above this port. `perform`'s already-applied arm is kept because it is the page's
    // and because that deployment reaches it; what is asserted here is the invariant it maintains.
    let mut s = sim_of(&FIVE, synchronous(4));
    for (i, node) in FIVE.iter().enumerate() {
        s.command(*node, Cmd::Append(i as u32 + 1));
    }
    settle(&mut s);

    for node in FIVE {
        let seen = positions_at(&s, node);
        assert_eq!(seen.len(), FIVE.len(), "{node} did not order everything: {seen:?}");
        for (i, p) in seen.iter().enumerate() {
            assert_eq!(*p, Position(i as u64), "{node}'s positions are not contiguous: {seen:?}");
        }
        let r = s.at(node);
        assert_eq!(
            r.slot_out() - 1,
            r.len() as u64,
            "{node} applied {} slots and took {} positions, so a command was decided twice",
            r.slot_out() - 1,
            r.len(),
        );
    }
}

#[test]
fn a_command_that_loses_its_slot_is_proposed_again_and_still_reaches_the_sequence() {
    // Figure 1's `if c'' ≠ c' then requests := requests ∪ {c''}`. Every replica starts at
    // `slot_in = 1`, so appending at all five in the same instant makes five commands compete for
    // slot 1 and four of them lose it. Losing must not lose the append.
    let mut s = sim_of(&FIVE, synchronous(5));
    for (i, node) in FIVE.iter().enumerate() {
        s.command(*node, Cmd::Append(100 + i as u32));
    }
    settle(&mut s);

    for node in FIVE {
        let seq = ordered_at(&s, node);
        for i in 0..FIVE.len() {
            assert!(seq.contains(&(100 + i as u32)), "{node} lost a displaced command: {seq:?}");
        }
    }
    // Non-vacuity, and it is the whole point of the test: somebody really was displaced. Without
    // this the run could have handed each replica its own slot and proved nothing.
    let displaced: usize = FIVE
        .iter()
        .map(|n| {
            notes_at(&s, *n).iter().filter(|x| matches!(x, Note::ProposalDisplaced { .. })).count()
        })
        .sum();
    assert!(displaced > 0, "no command ever lost its slot, so nothing was put back");
}

#[test]
fn the_window_stops_proposals_and_an_advancing_sequence_releases_them() {
    // R5, in the form that actually holds. The page writes `∀ρ : ρ.slot in < ρ.slot out + WINDOW`
    // and the sentence beside it says "a replica proposes commands only for slots for which it
    // knows the configuration"; the loop tests before using the slot and increments after, so it
    // exits at `slot_in = slot_out + WINDOW` exactly whenever requests remain. The sentence is what
    // the code follows and what this asserts — see the module.
    const WINDOW: Slot = 3;
    let config = synchronous(6).sessions();
    let mut s: Sim<Replica> = Sim::new(config, &THREE, |me| {
        MultiPaxosReplica::new(me, THREE, timing()).with_window(WINDOW)
    });
    s.record_notes();
    s.deliver_session_events();

    // Ten appends at one replica, against a window of three.
    for i in 0..10u32 {
        s.command(A, Cmd::Append(i));
    }
    s.step_now();
    assert!(s.at(A).waiting() > 0, "requests really were held back");
    assert!(
        notes_at(&s, A).iter().any(|n| matches!(n, Note::WindowFull { .. })),
        "the window is what held them, and it must say so",
    );

    // Both forms are standing invariants, so they are checked after every event rather than at the
    // end. The second is the substantive one: nothing is ever *proposed for* a slot the window does
    // not reach.
    for _ in 0..40_000 {
        if !s.step() {
            break;
        }
        for node in THREE {
            let r = s.at(node);
            assert!(
                r.slot_in() <= r.slot_out() + WINDOW,
                "{node} ran past the loop's own bound: slot_in {} against slot_out {}",
                r.slot_in(),
                r.slot_out(),
            );
            for slot in r.proposed_slots() {
                assert!(
                    slot < r.slot_out() + WINDOW,
                    "{node} proposed for slot {slot}, outside the window at slot_out {}",
                    r.slot_out(),
                );
            }
        }
    }
    settle(&mut s);

    // And the sequence advancing is what released them.
    assert_eq!(ordered_at(&s, A).len(), 10, "the window must let go as `slot_out` advances");
    assert_eq!(s.at(A).waiting(), 0, "nothing is left waiting for a slot");
    assert!(s.at(A).slot_out() > WINDOW, "and `slot_out` really ran past one window's worth");
}

#[test]
fn decisions_out_of_order_and_twice_extend_the_sequence_only_in_order() {
    // Figure 1's `while ∃c' : ⟨slot_out, c'⟩ ∈ decisions` — the loop that makes `decisions` a
    // *held* set rather than a stream. A decision for a slot above `slot_out` is kept and acted on
    // when the slots below it decide; a decision that arrives twice adds nothing; and the sequence
    // only ever grows.
    //
    // Driven by hand because nothing in this stack produces the case on its own: the session link
    // beneath delivers in order within a session, so a leader announcing slots 1 to 3 has them
    // arrive in that order. `tests/total_order_log.rs` asserts that, so it is a schedule this suite
    // has to construct rather than wait for.
    let mut h = Hand::new(&THREE);
    h.settle_until_active(C);

    // Three appends at the leader, so three slots are commanded under one ballot at once.
    for v in [10u32, 20, 30] {
        h.append(C, v);
    }
    // Everything runs except that A hears no decision at all.
    let hide = |_: NodeId, to: NodeId, msg: &Msg| {
        !(to == A && matches!(msg.msg, Wire::Synod(SynodMsg::Decision { .. })))
    };
    h.pump(3, hide);
    assert_eq!(ordered_at_hand(&h, C), vec![10, 20, 30], "the leader has all three");
    assert!(ordered_at_hand(&h, A).is_empty(), "and A has none — the precondition");

    // Now hand A the three decisions in reverse. Only the last of them can extend anything.
    let mut held: Vec<(NodeId, Msg)> = h
        .dropped
        .drain(..)
        .filter(|(_, to, m)| *to == A && matches!(m.msg, Wire::Synod(SynodMsg::Decision { .. })))
        .map(|(from, _, m)| (from, m))
        .collect();
    // Deduplicate by slot: the leader answers a re-proposal as well as announcing, so the same slot
    // can be in here more than once, and this test wants to control the repetition itself.
    let mut seen = std::collections::BTreeSet::new();
    held.retain(|(_, m)| match &m.msg {
        Wire::Synod(SynodMsg::Decision { slot, .. }) => seen.insert(*slot),
        _ => false,
    });
    assert_eq!(held.len(), 3, "three slots were decided and withheld: {held:?}");
    held.reverse();

    let mut lengths = Vec::new();
    for msg in held.clone() {
        h.deliver(A, msg);
        lengths.push(ordered_at_hand(&h, A).len());
    }
    assert_eq!(lengths, vec![0, 0, 3], "held until the slot below decided, then all three at once");
    assert_eq!(ordered_at_hand(&h, A), vec![10, 20, 30], "and in slot order, not arrival order");

    // Every one of them again, and the sequence must neither grow nor shrink.
    for msg in held {
        h.deliver(A, msg);
        assert_eq!(ordered_at_hand(&h, A), vec![10, 20, 30], "a repeated decision changed the log");
    }
    assert_eq!(h.at(A).slot_out(), 4, "and `slot_out` did not move either");
}

// ---------------------------------------------------------------- task 5: liveness

#[test]
fn a_replica_does_not_act_on_the_childs_timers() {
    // A timer is named by an opaque handle the driver issues and an expiry is offered to *every*
    // layer, so a layer that registered one must compare before acting. Nothing in the type system
    // enforces that; this does. The child registers its retry sweep at `⟨ Init ⟩`, the detector
    // beneath it registers its own, the replica registers a third, and the replica must act on
    // exactly the one it registered.
    //
    // Fired one handle at a time, deliberately. The first draft fired them all at once and counted
    // one re-proposal, and a replica that swept on *every* expiry passed it: the first sweep
    // re-proposed and reset the clock, so the second found nothing due. Breaking the comparison
    // and requiring the red is what found that.
    let mut h = Hand::new(&THREE);
    h.make_active_leader(A);
    h.append(A, 1);
    h.settle(|_, _, _| false); // every message lost, so the slot stays open and stays due
    assert_eq!(h.at(A).outstanding(), 1, "a proposal is outstanding");

    // Round one: fire each handle on its own and see which one the replica acts on. Whatever that
    // handler registers in response is the replica's *next* handle, and the only one it may act
    // on next time.
    h.advance(timing().detect_after * 4);
    let mut owned_next = None;
    for id in h.take_timers(A) {
        let before = h.notes_at(A).count();
        let registered = h.fire(A, id);
        let swept = h.notes_at(A).skip(before).any(|n| matches!(n, Note::SlotReproposed { .. }));
        if swept {
            assert!(owned_next.is_none(), "two different handles made the replica sweep");
            assert_eq!(registered.len(), 1, "the sweep re-arms exactly one timer");
            owned_next = Some(registered[0]);
        }
    }
    let mine =
        owned_next.expect("one handle must have made the replica sweep, or the fix is absent");

    // Round two: the slot is due again. Every handle that is not the replica's fires first, and
    // none of them may move it; then the replica's own does, once.
    h.advance(timing().detect_after * 4);
    let ids = h.take_timers(A);
    assert!(ids.contains(&mine), "the replica's re-armed handle is among those registered");
    let before = h.notes_at(A).count();
    for id in ids.iter().copied().filter(|id| *id != mine) {
        h.fire(A, id);
    }
    assert!(
        !h.notes_at(A).skip(before).any(|n| matches!(n, Note::SlotReproposed { .. })),
        "the replica acted on a handle it did not register",
    );
    h.fire(A, mine);
    let swept =
        h.notes_at(A).skip(before).filter(|n| matches!(n, Note::SlotReproposed { .. })).count();
    assert_eq!(swept, 1, "and on its own handle, once");
}

#[test]
fn a_lost_decision_wedges_the_replica_and_the_re_proposal_unwedges_it() {
    // Liu et al.'s fourth liveness violation, with one decision dropped rather than a lossy link
    // switched on. C leads — it is the highest rank, so Ω trusts it from the start and nothing is
    // starved. B is the replica that never hears, and a decision addressed to B is the only thing
    // this run refuses to deliver.
    let drop_decisions_to_b = |_: NodeId, to: NodeId, msg: &Msg| {
        !(to == B && matches!(msg.msg, Wire::Synod(SynodMsg::Decision { .. })))
    };

    let mut h = Hand::new(&THREE);
    h.settle_until_active(C);

    // B appends. §4.4's forward is what puts it on the wire at all: B does not lead, so its own
    // leader hands the proposal to C's.
    h.append(B, 77);
    assert!(
        h.synod_from(B, C).iter().any(|m| matches!(m, SynodMsg::Propose { .. })),
        "the append must reach the leader as a forwarded proposal: {:?}",
        h.synod_from(B, C),
    );
    // C commands it, and everyone is told except B.
    h.pump(2, drop_decisions_to_b);
    assert_eq!(ordered_at_hand(&h, C), vec![77], "the leader applied it");
    assert_eq!(ordered_at_hand(&h, A), vec![77], "and so did the other process that was told");
    assert!(ordered_at_hand(&h, B).is_empty(), "and B was never told — the precondition");
    assert!(
        h.dropped
            .iter()
            .any(|(_, to, m)| *to == B && matches!(m.msg, Wire::Synod(SynodMsg::Decision { .. }))),
        "a decision for B must really have been sent and dropped, or nothing was withheld",
    );

    // Wedged. `slot_out` cannot pass an undecided slot, so the window fills behind it and B stops
    // proposing at all — while the sweep keeps asking and the leader keeps answering into the void.
    //
    // Forty rounds of a heartbeat each, against a default threshold of `detect_after * 3`. The
    // threshold is not a free number: it must exceed the slowest legitimate wait for a decision,
    // whose worst case is a leadership change — `detect_after` for Ω to move, then phase one, then
    // phase two — and it must be far below what filling a `WINDOW` of eight slots costs, or the
    // wedge outlives the fix. `detect_after * 3` clears the first with room and is nowhere near the
    // second, and being wrong in either direction is safe rather than merely tolerable: see the
    // module on why the replica does not try to tell why a decision has not arrived.
    let stuck = h.at(B).slot_out();
    for i in 0..12u32 {
        h.append(B, 200 + i);
    }
    h.pump(40, drop_decisions_to_b);
    assert_eq!(h.at(B).slot_out(), stuck, "`slot_out` cannot pass an undecided slot");
    assert!(h.at(B).waiting() > 0, "and the window filled behind it");
    assert!(
        h.notes_at(B).any(|n| matches!(n, Note::WindowFull { .. })),
        "which is the wedge, and it says so",
    );
    assert!(
        h.notes_at(B).any(|n| matches!(n, Note::SlotReproposed { .. })),
        "the sweep must have re-proposed the stalled slot rather than giving up",
    );
    assert!(ordered_at_hand(&h, B).is_empty(), "and B has still ordered nothing");

    // The answers were there all along: the leader's commander for that slot exited the instant it
    // decided, so nothing re-announces, and every one of these is a reply to B's asking.
    let answers = h
        .dropped
        .iter()
        .filter(|(from, to, m)| {
            *from == C && *to == B && matches!(m.msg, Wire::Synod(SynodMsg::Decision { .. }))
        })
        .count();
    assert!(
        answers > 1,
        "only {answers} answers, so the leader was not answering the re-proposals"
    );

    // Deliver them, and that is the whole of the recovery.
    h.pump(40, |_, _, _| true);
    assert!(h.at(B).slot_out() > stuck, "`slot_out` moved");
    assert_eq!(
        ordered_at_hand(&h, B).len(),
        13,
        "the whole backlog must drain once the answer gets through: {:?}",
        ordered_at_hand(&h, B),
    );
    assert_eq!(ordered_at_hand(&h, B)[0], 77, "starting with the entry that was stuck");
}

#[test]
fn re_proposing_against_a_healthy_run_orders_nothing_twice() {
    // The threshold can be generous and wrong without being unsafe, which is the reason the replica
    // does not try to tell why a decision has not arrived. Here it is deliberately far too short —
    // shorter than a round trip — so every slot is re-proposed while its consensus is still
    // running, and the leader's `∄c'` guard is what makes that harmless.
    let config = synchronous(7).sessions();
    let mut s: Sim<Replica> = Sim::new(config, &FIVE, |me| {
        MultiPaxosReplica::new(me, FIVE, timing()).with_repropose_after(Duration::from_millis(1))
    });
    s.record_notes();
    s.deliver_session_events();
    for (i, node) in FIVE.iter().enumerate() {
        s.command(*node, Cmd::Append(i as u32 + 1));
    }
    settle(&mut s);

    let repeats: usize = FIVE
        .iter()
        .map(|n| {
            notes_at(&s, *n).iter().filter(|x| matches!(x, Note::SlotReproposed { .. })).count()
        })
        .sum();
    assert!(repeats > 5, "only {repeats} re-proposals, so the harmlessness is untested");

    let first = ordered_at(&s, A);
    assert_eq!(first.len(), FIVE.len(), "everything must still be ordered exactly once: {first:?}");
    for node in FIVE {
        assert_eq!(ordered_at(&s, node), first, "{node} disagreed under re-proposal");
    }
}

// ---------------------------------------------------------------- task 6: the port

#[test]
fn a_read_at_a_process_whose_slot_is_undecided_returns_the_shorter_prefix() {
    // The port's own claim: a read is served from the reading process's own copy and says so rather
    // than waiting. Here B is cut off from the decision for a slot A has already applied.
    let mut h = Hand::new(&THREE);
    h.make_active_leader(A);
    h.append(A, 5);
    h.settle(|_, to, msg| {
        !(to == B && matches!(msg.msg, Wire::Synod(SynodMsg::Decision { .. })))
            && !(to == A && matches!(msg.msg, Wire::Detector(_)))
    });

    h.event(A, Event::Cmd(Cmd::Read { from: Position::START }));
    h.event(B, Event::Cmd(Cmd::Read { from: Position::START }));
    assert_eq!(reads_at_hand(&h, A), vec![vec![5]], "A serves what it applied");
    assert_eq!(reads_at_hand(&h, B), vec![Vec::<u32>::new()], "B serves the shorter prefix");
    assert!(!ordered_at_hand(&h, A).is_empty(), "and A really had something to be ahead by");
}

#[test]
fn the_survivors_keep_ordering_after_a_minority_crashes_for_good() {
    // Crash-stop, which is what this module claims: a crashed replica is not restarted, because a
    // returning one would report a shortened sequence and a total order that shortens is not one.
    // Two of five go, and the survivors must order something appended *after* they went.
    let mut s = sim_of(&FIVE, synchronous(8));
    s.command(A, Cmd::Append(1));
    settle(&mut s);
    let before = ordered_at(&s, A);
    assert_eq!(before, vec![1], "something must be ordered before the crash");

    s.crash(D);
    s.crash(E);
    assert!(
        s.is_stopped(D) && s.is_stopped(E),
        "the crashes really happened, and before the append that depends on them",
    );

    s.command(A, Cmd::Append(2));
    settle(&mut s);
    let survivors = [A, B, C];
    for node in survivors {
        let seq = ordered_at(&s, node);
        assert!(seq.contains(&2), "{node} never ordered the append after the crash: {seq:?}");
    }
    let seqs: Vec<Vec<u32>> = survivors.iter().map(|n| ordered_at(&s, *n)).collect();
    for seq in &seqs {
        assert_eq!(*seq, seqs[0], "the survivors diverged: {seqs:?}");
    }
}

// ---------------------------------------------------------------- task 7: scope and space

#[test]
fn a_session_ending_reaches_the_layer_above() {
    // This layer bridges nothing: its redundancy is the child's, and the child's is the other
    // processes rather than anything that outlives a session. So the ending is propagated.
    let mut s = sim_of(&FIVE, synchronous(9));
    s.command(E, Cmd::Append(1));
    s.run_for(Duration::from_millis(300));
    s.break_session(E, A);
    s.deliver_session_events();
    s.run_for(Duration::from_millis(300));

    let ended =
        s.trace().indications().filter(|(_, i)| matches!(i, Ind::SessionEnded { .. })).count();
    assert!(ended > 0, "a session ended and nothing above was told — the cardinal sin");
    let established = s
        .trace()
        .indications()
        .filter(|(_, i)| matches!(i, Ind::SessionEstablished { .. }))
        .count();
    assert!(established > 0, "an establishment is the moment a resend is possible; it must arrive");
}

#[test]
fn the_send_rate_is_flat_once_the_work_is_done() {
    // The transcription's space statement, checked where the trace can check it. The collections do
    // grow with commands handled — that is the page, and the module says so — but nothing re-sends
    // more as time passes. The re-proposal timer is the thing that could make it not: it sweeps for
    // ever, and it must find nothing once every slot is decided.
    let mut s = sim_of(&FIVE, synchronous(10));
    for (i, node) in FIVE.iter().enumerate() {
        s.command(*node, Cmd::Append(i as u32));
    }
    settle(&mut s);
    assert_eq!(ordered_at(&s, A).len(), FIVE.len(), "decided first, so the rate measured is idle");
    assert_eq!(s.at(A).outstanding(), 0, "and nothing is outstanding for the sweep to find");
    common::assert_send_rate_flat!(s, Duration::from_millis(400), 4);
}

#[test]
fn the_state_grows_with_commands_and_the_module_says_so() {
    // A transcription measures what it does not bound, so that converting it later has a number to
    // beat. `decisions` is one entry per slot decided, and nothing collects it: §4.2's watermark is
    // the change that does.
    let mut s = sim_of(&FIVE, synchronous(11));
    for i in 0..4u32 {
        s.command(A, Cmd::Append(i));
    }
    settle(&mut s);
    let small = s.at(A).decisions_held();

    for i in 0..12u32 {
        s.command(A, Cmd::Append(100 + i));
    }
    settle(&mut s);
    let large = s.at(A).decisions_held();

    assert!(
        large > small,
        "decisions must grow with commands handled — it is unbounded, and the module says so",
    );
    assert_eq!(large, 16, "one entry per slot decided, and sixteen commands were appended");
    assert_eq!(s.at(A).slot_out() as usize - 1, large, "and every one of them was applied");
}

// ---------------------------------------------------------------- task 4.2: garbage collection

/// What every process is holding, so a bound can be asserted over all of them rather than one.
fn held(s: &Sim<Replica>) -> Vec<(usize, usize, usize)> {
    FIVE.iter()
        .filter(|n| !s.is_stopped(**n))
        .map(|n| {
            let r = s.at(*n);
            (r.synod().accepted_count(), r.synod().decided_count(), r.decisions_held())
        })
        .collect()
}

#[test]
fn state_does_not_grow_with_the_slots_handled() {
    // The claim `docs/bounded-space.md` marked ❌ and §4.2 fixes, asserted rather than described.
    // Two runs, one four times the other: what each process holds must be bounded by the same
    // figure in both, rather than by the slots decided.
    let measure = |entries: u32, seed: u64| {
        let mut s = sim_of(&FIVE, synchronous(seed));
        for i in 0..entries {
            s.command(A, Cmd::Append(i));
        }
        settle(&mut s);
        settle(&mut s);
        assert_eq!(ordered_at(&s, A).len(), entries as usize, "everything must be ordered first");
        // Non-vacuity, and it is the one that matters: a bound holds trivially over a run that
        // never collected. Assert the watermark moved before asserting what it bounded.
        assert!(
            s.at(A).synod().collected_below() > 0,
            "nothing was collected, so the bound below is satisfied by a run that did not collect",
        );
        held(&s)
    };
    let small = measure(10, 111);
    let large = measure(40, 111);

    let worst = |v: &[(usize, usize, usize)]| {
        v.iter().map(|(a, d, _)| *a.max(d)).max().expect("five processes")
    };
    assert!(
        worst(&large) <= worst(&small).max(FIVE.len()),
        "the consensus state grew with the slots handled: {} at ten entries, {} at forty — \
         {small:?} against {large:?}",
        worst(&small),
        worst(&large),
    );
}

#[test]
fn collection_stalls_when_too_few_members_remain_to_report() {
    // §4.2's own caveat: "if there are fewer than 2f + 1 replicas, the crash of f replicas would
    // leave fewer than f + 1 replicas to send periodic updates and no garbage collection could be
    // done". A run that stops collecting after `f` crashes is behaving as specified. This test
    // exists so that nobody later reads the stall as a defect and 'fixes' it.
    //
    // Five members, so `f` is two and `f + 1` is three. Crash three, leaving two — one short.
    let mut s = sim_of(&FIVE, synchronous(112));
    for i in 0..6u32 {
        s.command(A, Cmd::Append(i));
    }
    settle(&mut s);
    let collected_before = s.at(A).synod().collected_below();
    assert!(collected_before > 0, "collection must be working before it is taken away");

    s.crash(C);
    s.crash(D);
    s.crash(E);
    assert!(
        s.is_stopped(C) && s.is_stopped(D) && s.is_stopped(E),
        "the crashes really happened, and before the assertion that depends on them",
    );
    settle(&mut s);
    settle(&mut s);

    assert_eq!(
        s.at(A).synod().collected_below(),
        collected_before,
        "with two of five reporting, the watermark cannot move — and must not",
    );
}

#[test]
fn the_duplicate_filter_is_bounded_by_the_retention_window() {
    // §4.2's *other* half, and a different mechanism from the watermark beneath: the decisions a
    // replica keeps to filter duplicates are bounded by time — here by slots — because no watermark
    // bounds them. `f + 1` replicas having applied up to a slot says nothing about whether a
    // command decided below it may be decided again above it.
    const RETAIN: Slot = 4;
    let config = synchronous(113).sessions();
    let mut s: Sim<Replica> = Sim::new(config, &FIVE, |me| {
        MultiPaxosReplica::new(me, FIVE, timing()).with_retain(RETAIN)
    });
    s.record_notes();
    s.deliver_session_events();

    for i in 0..20u32 {
        s.command(A, Cmd::Append(i));
    }
    settle(&mut s);
    settle(&mut s);
    assert_eq!(ordered_at(&s, A).len(), 20, "everything must be ordered");

    for node in FIVE {
        let r = s.at(node);
        assert!(
            r.decisions_held() as u64 <= RETAIN + 1,
            "{node} kept {} decisions against a window of {RETAIN}",
            r.decisions_held(),
        );
    }
    // And the sequence is **not** collected — it is the data, not the bookkeeping.
    assert_eq!(
        s.at(A).len(),
        20,
        "the ordered sequence must survive the window: it is the log, and a log that discarded \
         its entries would not be one",
    );
}

#[test]
fn the_ordered_sequence_is_read_back_in_full_after_collection() {
    // The exemption, end to end and through the port rather than through an accessor: a reader asks
    // for the sequence from the start long after everything beneath it has been collected.
    let mut s = sim_of(&FIVE, synchronous(114));
    for i in 0..30u32 {
        s.command(A, Cmd::Append(i));
    }
    settle(&mut s);
    settle(&mut s);
    assert!(s.at(A).synod().collected_below() > 0, "the run must have collected");

    s.command(A, Cmd::Read { from: Position::START });
    s.step_now();
    let read = s
        .trace()
        .indications_at(A)
        .filter_map(|i| match i {
            Ind::Contents { entries, .. } => Some(entries.clone()),
            _ => None,
        })
        .last()
        .expect("the read must be answered");
    assert_eq!(read.len(), 30, "a read after collection must still serve the whole sequence");
    assert_eq!(read, (0..30u32).collect::<Vec<_>>(), "and in order");
}

#[test]
fn a_replica_stranded_by_a_collection_catches_up_from_a_peer() {
    // **The case that made replica-to-replica transfer part of this change rather than a later
    // one.** Collecting at `f + 1` means `f` correct replicas may be behind, and everything that
    // could have helped them is exactly what was collected: the consensus layer no longer holds the
    // decision, and the leader's answer to a re-proposal needs that record.
    //
    // §4.2's own justification is the remedy: "replicas can learn decisions, and the application
    // state that results from those decisions, from one another". Without it a correct process that
    // missed one decision is stranded for ever, which is what this drove before the transfer
    // existed — measured at `B slot_out=1` with the leader holding zero decisions.
    let drop_decisions_to_b = |_: NodeId, to: NodeId, msg: &Msg| {
        !(to == B && matches!(msg.msg, Wire::Synod(SynodMsg::Decision { .. })))
    };
    let mut h = Hand::new(&THREE);
    h.settle_until_active(C);

    // B appends, and is the one process never told the answer.
    h.append(B, 77);
    h.pump(2, drop_decisions_to_b);
    assert!(ordered_at_hand(&h, B).is_empty(), "B was never told — the precondition");

    // A and C run on and apply past it, so two of three is `f + 1` and everything for B's slot is
    // collected everywhere — including at the leader that would otherwise have answered B.
    for v in 0..8u32 {
        h.append(C, 200 + v);
    }
    h.pump(30, drop_decisions_to_b);
    assert!(
        h.at(C).synod().collected_below() > 1,
        "the leader must have collected past B's slot, or the strand does not arise",
    );
    assert_eq!(
        h.at(C).synod().decided_count(),
        0,
        "and must hold no decision record — which is what used to leave B with nowhere to ask",
    );
    assert!(ordered_at_hand(&h, B).is_empty(), "B is still stranded at this point");

    // Now let everything through. B's re-proposal is refused as collected, it asks a peer, and the
    // peer teaches it from the decisions the *replica* still holds.
    h.pump(40, |_, _, _| true);
    assert_eq!(
        ordered_at_hand(&h, B).first(),
        Some(&77),
        "B must catch up from a peer: {:?}",
        ordered_at_hand(&h, B),
    );
    assert!(
        h.notes_at(B).any(|n| matches!(n, Note::CaughtUpFrom { .. })),
        "and it must be the catch-up that did it, not luck",
    );
    // And it catches up in full, not just past the one slot it missed — converging on what the
    // process that never fell behind holds.
    h.pump(40, |_, _, _| true);
    assert_eq!(
        ordered_at_hand(&h, B),
        ordered_at_hand(&h, C),
        "B must converge on the leader's sequence, not merely unstick",
    );
    assert!(ordered_at_hand(&h, B).len() >= 9, "and that sequence must be the whole run's");
}

// ---------------------------------------------------------------- the hand-driven harness

/// Several processes, one timer-identity source, and a wire the test decides what to do with.
///
/// The same instrument as the Synod suite's, pointed at the layer above: the simulator delivers or
/// loses by its own rules, which is right for breadth and wrong for "lose exactly this decision and
/// nothing else".
struct Hand {
    nodes: BTreeMap<NodeId, Replica>,
    stores: BTreeMap<NodeId, LogStore>,
    timers: BTreeMap<NodeId, Vec<TimerId>>,
    wire: Vec<(NodeId, NodeId, Msg)>,
    /// What `settle` refused to deliver. A test that drops one message needs to know the message
    /// was really there to drop, or the precondition it set up is that nothing was ever sent.
    dropped: Vec<(NodeId, NodeId, Msg)>,
    inds: Vec<(NodeId, Ind<u32>)>,
    notes: Vec<(NodeId, Note)>,
    rng: ChaCha8Rng,
    ids: u64,
    now: Time,
}

impl Hand {
    fn new(members: &'static [NodeId]) -> Self {
        let mut h = Hand {
            nodes: members.iter().map(|&n| (n, replica_over(members)(n))).collect(),
            stores: members.iter().map(|&n| (n, MemStore::default())).collect(),
            timers: members.iter().map(|&n| (n, Vec::new())).collect(),
            wire: Vec::new(),
            dropped: Vec::new(),
            inds: Vec::new(),
            notes: Vec::new(),
            rng: ChaCha8Rng::seed_from_u64(11),
            ids: 0,
            now: Time::ZERO,
        };
        for &n in members {
            h.event(n, Event::Init);
        }
        h
    }

    fn event(&mut self, node: NodeId, event: Event<Cmd<u32>, Msg, SessionEvent>) {
        let proto = self.nodes.get_mut(&node).expect("a member");
        let store = self.stores.get_mut(&node).expect("a member");
        // One identity source for the whole harness: two layers each starting at zero would each
        // accept the other's expiry, which is exactly what one of these tests is about.
        let mut narrated: Vec<Note> = Vec::new();
        let effects =
            step_noting(proto, event, self.now, &mut self.rng, store, &mut self.ids, &mut narrated);
        for e in effects {
            match e {
                Effect::Send { to, msg } => self.wire.push((node, to, msg)),
                Effect::Indicate(ind) => self.inds.push((node, ind)),
                Effect::SetTimer { id, .. } => {
                    self.timers.get_mut(&node).expect("a member").push(id)
                }
            }
        }
        for n in narrated {
            self.notes.push((node, n));
        }
    }

    fn append(&mut self, node: NodeId, value: u32) {
        self.event(node, Event::Cmd(Cmd::Append(value)));
    }

    fn notes_at(&self, node: NodeId) -> impl Iterator<Item = &Note> {
        self.notes.iter().filter(move |(n, _)| *n == node).map(|(_, note)| note)
    }

    /// Every handle this node currently holds, taken: firing one is the caller's business.
    fn take_timers(&mut self, node: NodeId) -> Vec<TimerId> {
        core::mem::take(self.timers.get_mut(&node).expect("a member"))
    }

    /// Fire one handle, and hand back whatever the process registered while handling it — which
    /// is the same layer's next handle, since a layer re-arms in its own expiry.
    fn fire(&mut self, node: NodeId, id: TimerId) -> Vec<TimerId> {
        let before = self.timers.get(&node).map_or(0, Vec::len);
        self.event(node, Event::Timer(id));
        self.timers.get(&node).expect("a member")[before..].to_vec()
    }

    /// Fire every timer this node holds. The protocol compares before acting, so handing it all of
    /// them is what a driver does.
    fn tick(&mut self, node: NodeId) {
        let ids = self.timers.get(&node).cloned().unwrap_or_default();
        self.timers.get_mut(&node).expect("a member").clear();
        for id in ids {
            self.event(node, Event::Timer(id));
        }
    }

    fn tick_all(&mut self) {
        let nodes: Vec<NodeId> = self.nodes.keys().copied().collect();
        for n in nodes {
            self.tick(n);
        }
    }

    /// Deliver everything in flight that `keep` accepts, and discard the rest. Runs to a fixed
    /// point, because a delivery emits sends of its own.
    fn settle(&mut self, keep: impl Fn(NodeId, NodeId, &Msg) -> bool) {
        for _ in 0..64 {
            if self.wire.is_empty() {
                return;
            }
            let batch = core::mem::take(&mut self.wire);
            for (from, to, msg) in batch {
                if keep(from, to, &msg) {
                    self.event(to, Event::Msg { from, msg });
                } else {
                    self.dropped.push((from, to, msg));
                }
            }
        }
    }

    /// Deliver the algorithm's traffic but starve one process of heartbeats, so it keeps trusting
    /// itself. The simulator cannot do this — one wire, one link.
    fn settle_without_heartbeats_to(&mut self, starved: NodeId) {
        self.settle(|_, to, msg| !(to == starved && matches!(msg.msg, Wire::Detector(_))));
    }

    fn advance(&mut self, d: Duration) {
        self.now += d;
    }

    fn at(&self, node: NodeId) -> &Replica {
        self.nodes.get(&node).expect("a member")
    }

    /// The Synod messages in flight from `from` to `to`. Heartbeats share the wire and are never
    /// what a test about the algorithm means.
    fn synod_from(&self, from: NodeId, to: NodeId) -> Vec<Carried<u32>> {
        self.wire
            .iter()
            .filter(|(f, t, _)| *f == from && *t == to)
            .filter_map(|(_, _, m)| match &m.msg {
                Wire::Synod(s) => Some(s.clone()),
                Wire::Detector(_) => None,
            })
            .collect()
    }

    /// Deliver one message a test took off the wire, so it can choose the order — or deliver the
    /// same one twice.
    fn deliver(&mut self, to: NodeId, (from, msg): (NodeId, Msg)) {
        self.event(to, Event::Msg { from, msg });
    }

    /// Advance, fire every timer and deliver what `keep` accepts, `rounds` times. Heartbeats keep
    /// flowing, which is what stops a long advance turning every process into a self-trusting
    /// leader — the failure a single big `advance` produces and this exists to avoid.
    fn pump(&mut self, rounds: usize, keep: impl Fn(NodeId, NodeId, &Msg) -> bool + Copy) {
        for _ in 0..rounds {
            self.advance(timing().heartbeat);
            self.tick_all();
            self.settle(keep);
        }
    }

    /// Drive the run until `node` — the highest rank, so the one Ω trusts from the start — has
    /// completed phase one. Nothing is starved, so every process agrees who leads.
    fn settle_until_active(&mut self, node: NodeId) {
        for _ in 0..20 {
            self.pump(1, |_, _, _| true);
            if self.at(node).synod().is_active() {
                return;
            }
        }
        panic!("{node} never became an active leader");
    }

    /// Drive `node` to the point where Ω trusts it and phase one has completed. Starving it of
    /// heartbeats is what makes it trust itself.
    fn make_active_leader(&mut self, node: NodeId) {
        for _ in 0..8 {
            self.advance(timing().detect_after);
            self.tick_all();
            self.settle_without_heartbeats_to(node);
            if self.at(node).synod().is_trusted() && self.at(node).synod().is_active() {
                return;
            }
        }
        panic!("{node} never became an active leader");
    }
}

fn ordered_at_hand(h: &Hand, node: NodeId) -> Vec<u32> {
    h.inds
        .iter()
        .filter(|(n, _)| *n == node)
        .filter_map(|(_, i)| match i {
            Ind::Ordered { value, .. } => Some(*value),
            _ => None,
        })
        .collect()
}

fn reads_at_hand(h: &Hand, node: NodeId) -> Vec<Vec<u32>> {
    h.inds
        .iter()
        .filter(|(n, _)| *n == node)
        .filter_map(|(_, i)| match i {
            Ind::Contents { entries, .. } => Some(entries.clone()),
            _ => None,
        })
        .collect()
}

// ---------------------------------------------------------------- §4.3: durability

/// Drain a delivery bound's worth of backlog against a dead process, so a recovery after it comes
/// from storage rather than from what a peer is still retransmitting.
const DRAIN: Duration = Duration::from_millis(200);

fn isolate_and_restart(s: &mut Sim<Replica>, node: NodeId) {
    let rest: Vec<NodeId> = FIVE.iter().copied().filter(|n| *n != node).collect();
    s.partition(&[&[node], &rest]);
    s.run_for(DRAIN);
    s.restart(node);
    s.deliver_session_events();
    s.heal();
    s.deliver_session_events();
}

fn is_prefix(a: &[u32], b: &[u32]) -> bool {
    a.len() <= b.len() && a.iter().zip(b).all(|(x, y)| x == y)
}

#[test]
fn the_ordered_sequence_survives_a_restart() {
    let mut s = sim_of(&FIVE, synchronous(60));
    for (i, node) in FIVE.iter().enumerate() {
        s.command(*node, Cmd::Append(i as u32));
    }
    settle(&mut s);
    let before = ordered_at(&s, A);
    assert!(!before.is_empty(), "nothing was ordered, so nothing could survive");

    s.crash(A);
    isolate_and_restart(&mut s, A);
    settle(&mut s);

    assert_eq!(s.trace().recoveries_with_state(), 1, "A recovered from its disk, not afresh");
    let after = ordered_at(&s, A);
    // A read after recovery does not re-emit the old `Ordered`s, so compare the recovered sequence
    // held in state against what it had served.
    let held: Vec<u32> = s.at(A).entries().copied().collect();
    assert!(
        is_prefix(&before, &held),
        "the sequence A served did not survive: {before:?} vs {held:?}"
    );
    let _ = after;
}

#[test]
fn a_recovered_replica_appends_something_new() {
    let mut s = sim_of(&FIVE, synchronous(61));
    for node in FIVE {
        s.command(node, Cmd::Append(1));
    }
    settle(&mut s);
    s.crash(A);
    isolate_and_restart(&mut s, A);
    settle(&mut s);

    // A new append after recovery must take a position everywhere, the recovered process included.
    s.command(E, Cmd::Append(999));
    settle(&mut s);
    for node in FIVE {
        assert!(
            ordered_at(&s, node).contains(&999),
            "{node} never ordered the post-recovery append"
        );
    }
}

#[test]
fn a_recovered_replica_catches_up_on_what_it_missed() {
    let mut s = sim_of(&FIVE, synchronous(62));
    s.command(E, Cmd::Append(1));
    settle(&mut s);
    // A goes down, and entries are ordered while it is away.
    s.crash(A);
    s.partition(&[&[A], &FIVE[1..]]);
    s.run_for(DRAIN);
    for v in [2u32, 3, 4] {
        s.command(E, Cmd::Append(v));
    }
    s.run_for(Duration::from_secs(2));
    // Now bring A back and let it catch up from a peer.
    s.restart(A);
    s.deliver_session_events();
    s.heal();
    s.deliver_session_events();
    s.run_for(Duration::from_secs(3));

    let steady: Vec<u32> = s.at(C).entries().copied().collect();
    let recovered: Vec<u32> = s.at(A).entries().copied().collect();
    assert!(!steady.is_empty());
    assert_eq!(recovered, steady, "A did not catch up to a process that never failed");
}

#[test]
fn dying_inside_the_sequence_write_is_consistent() {
    // A replica armed to die in its next write, applying an entry: either it is in the sequence and
    // was never revealed, or it is absent and comes back on catch-up. Never revealed without a
    // record behind it — agreement over the survivors is what would show it, so consistency is that
    // the recovered sequence is a prefix of a peer's.
    for seed in 0..20u64 {
        let mut s = sim_of(&FIVE, synchronous(seed));
        for node in FIVE {
            s.command(node, Cmd::Append(1));
        }
        s.run_for(Duration::from_millis(1500));
        s.crash_on_next_write(A);
        for node in FIVE {
            s.command(node, Cmd::Append(2));
        }
        settle(&mut s);
        if s.trace().deaths_in_writes() == 0 {
            continue;
        }
        s.partition(&[&[A], &FIVE[1..]]);
        s.run_for(DRAIN);
        s.restart(A);
        s.deliver_session_events();
        s.heal();
        s.deliver_session_events();
        settle(&mut s);
        let recovered: Vec<u32> = s.at(A).entries().copied().collect();
        let steady: Vec<u32> = s.at(C).entries().copied().collect();
        assert!(
            is_prefix(&recovered, &steady) || is_prefix(&steady, &recovered),
            "seed {seed}: the recovered sequence diverged: {recovered:?} vs {steady:?}",
        );
    }
}

#[test]
fn a_recovered_replica_new_append_is_not_a_duplicate() {
    // The durable incarnation. A appends a value, restarts, and appends the same value again within
    // the retention window: the second must not be dropped as already applied, which it would be if
    // the request identifier restarted at zero.
    let mut s = sim_of(&FIVE, synchronous(63));
    s.command(A, Cmd::Append(7));
    settle(&mut s);
    assert_eq!(s.at(C).entries().filter(|v| **v == 7).count(), 1, "the first 7 was ordered");
    let inc_before = s.at(A).incarnation();

    s.crash(A);
    isolate_and_restart(&mut s, A);
    settle(&mut s);
    assert!(s.at(A).incarnation() > inc_before, "recovery minted a new incarnation");

    s.command(A, Cmd::Append(7));
    settle(&mut s);
    assert_eq!(
        s.at(C).entries().filter(|v| **v == 7).count(),
        2,
        "the post-restart 7 was dropped as a duplicate — a reused request identifier",
    );
}

#[test]
fn a_storage_scope_ending_is_propagated_and_stops_ordering() {
    // A's disk lied; the core beneath detects it and this layer stops. It orders nothing further and
    // raises the ending upward.
    let mut s = sim_of(&FIVE, synchronous(64));
    for node in FIVE {
        s.command(node, Cmd::Append(1));
    }
    settle(&mut s);
    let before = ordered_at(&s, A).len();

    s.crash(A);
    // Two acknowledged writes, counted back past any compactions on top of them: losing only a
    // compaction is not a storage-scope ending, and is meant not to be detected as one.
    let n = common::records_covering_writes(s.trace().events(), A, 2);
    s.restart_truncated(A, n);
    assert_eq!(s.trace().writes_lost(), 2, "the fault took acknowledged writes, before the check");
    s.deliver_session_events();
    settle(&mut s);

    assert!(s.at(A).is_stopped(), "A's core reported its storage scope ended");
    assert!(
        s.trace()
            .indications_at(A)
            .any(|i| matches!(i, Ind::StorageScopeEnded { peer } if *peer == A)),
        "A propagated the ending upward",
    );
    // Nothing new is ordered at A after it stops.
    s.command(E, Cmd::Append(2));
    settle(&mut s);
    let after = ordered_at(&s, A).len();
    assert_eq!(after, before, "A ordered something after stopping");
}

// ---------------------------------------------------------------- §4.3: the cost of applying

#[test]
fn applying_an_entry_costs_one_appended_record_net_of_the_core() {
    // One append per applied entry, above the core's own accepts. Counted as the difference between
    // total appends and the accepts the core made, which the synod suite measures directly.
    let mut s = sim_of(&FIVE, synchronous(65));
    let entries = 5u32;
    for v in 0..entries {
        s.command(E, Cmd::Append(v));
    }
    settle(&mut s);
    for node in FIVE {
        assert_eq!(ordered_at(&s, node).len(), entries as usize, "{node} ordered every entry");
    }
    // Each of five replicas applies every entry once: five appends per entry, cluster-wide.
    let applied_appends: usize = FIVE.iter().map(|n| s.at(*n).entries().count()).sum();
    assert_eq!(
        applied_appends,
        FIVE.len() * entries as usize,
        "one applied record per replica per entry"
    );
    // And on disk, where the core's compactions run beside them: every applied record is still
    // readable, and every compaction is the core's, one per watermark advance it narrated.
    for node in FIVE {
        let st = s.storage(node).expect("written");
        assert_eq!(applied_on_disk(&s, node), entries as usize, "{node}: every applied record");
        let advances =
            notes_at(&s, node).iter().filter(|n| matches!(n, Note::CollectedBelow { .. })).count();
        assert_eq!(st.compactions() as usize, advances, "{node}: compactions are all the core's");
    }
    assert!(s.trace().compactions() > 0, "the core compacted, so the check above is not vacuous");
}

/// How many applied records `node`'s store returns: what a compaction beneath must never retire.
fn applied_on_disk(s: &Sim<Replica>, node: NodeId) -> usize {
    s.storage(node).map_or(0, |st| {
        st.read_from(Position::START).iter().filter(|e| matches!(e, Entry::Applied { .. })).count()
    })
}

// ------------------------------------------------- the core's compaction, passed through

#[test]
fn a_core_compaction_leaves_the_applied_sequence_whole() {
    let mut s = sim_of(&FIVE, synchronous(66).collect_after(Duration::from_millis(100)));
    for v in 0..6u32 {
        s.command(E, Cmd::Append(v));
    }
    settle(&mut s);
    assert!(s.trace().collections() > 0, "the core compacted and the driver collected");
    for node in FIVE {
        let wm = s.at(node).synod().collected_below();
        assert!(wm > 1, "{node}'s watermark advanced past applied slots");
        assert_eq!(applied_on_disk(&s, node), 6, "{node}: no applied record was retired");
        let st = s.storage(node).unwrap();
        assert!(
            st.read_from(Position::START)
                .iter()
                .all(|e| !matches!(e, Entry::Synod { accepted: a, .. } if a.slot < wm)),
            "{node}: no accept below the watermark is readable"
        );
    }
}

#[test]
fn a_replica_recovers_after_its_cores_compaction_is_lost() {
    let mut s = sim_of(&FIVE, synchronous(67).collect_after(Duration::from_secs(5)));
    for v in 0..3u32 {
        s.command(E, Cmd::Append(v));
    }
    settle(&mut s);
    // Then more work, and step until A's core compacts *past what A has applied*, and stop there:
    // the compaction must be A's last record for taking back one record to take back exactly it,
    // and it must retire accepts for taking it back to restore anything.
    let compactions = |s: &Sim<Replica>| s.storage(A).map_or(0, |st| st.compactions());
    let (c0, wm0) = (compactions(&s), s.at(A).synod().collected_below());
    for v in 3..6u32 {
        s.command(E, Cmd::Append(v));
    }
    while compactions(&s) == c0 {
        assert!(s.step(), "the run ended before A's core compacted again");
    }
    assert!(s.at(A).synod().collected_below() > wm0, "the watermark moved past applied slots");
    let last = s.trace().events().iter().rev().find_map(|e| match e {
        recon_sim::TraceEvent::Wrote { node, kind, .. } if *node == A => Some(*kind),
        _ => None,
    });
    assert_eq!(last, Some(recon_core::WriteKind::Compact), "the compaction is A's last record");
    let before: Vec<u32> = s.at(A).entries().copied().collect();
    assert!(!before.is_empty(), "A had ordered something to extend");
    s.crash(A);

    let rest: Vec<NodeId> = FIVE.iter().copied().filter(|n| *n != A).collect();
    s.partition(&[&[A], &rest]);
    s.run_for(DRAIN);
    s.restart_truncated(A, 1);
    assert_eq!(s.trace().writes_lost(), 0, "only the compaction was taken back");
    assert_eq!(s.trace().truncations_past_collection(), 0);
    let recovered: Vec<u32> = s.at(A).entries().copied().collect();
    assert_eq!(recovered, before, "A's own disk gave back the sequence it served");
    s.deliver_session_events();
    s.heal();
    s.deliver_session_events();
    settle(&mut s);
    assert!(!s.at(A).is_stopped(), "losing a compaction is not a storage-scope ending");

    s.command(E, Cmd::Append(999));
    settle(&mut s);
    let held: Vec<u32> = s.at(A).entries().copied().collect();
    assert!(is_prefix(&before, &held), "A extends what it served");
    for node in FIVE {
        assert!(ordered_at(&s, node).contains(&999), "{node} ordered the append after recovery");
    }
}

// ------------------------------------------------- a replica over a state machine

type Counting = MultiPaxosReplica<u32, common::Counter, SessionLink<Carried<u32, common::Counter>>>;

fn counting_sim(members: &'static [NodeId], config: Config) -> Sim<Counting> {
    let mut s: Sim<Counting> = Sim::new(config.sessions(), members, move |me| {
        MultiPaxosReplica::new(me, members.iter().copied(), timing())
    });
    s.record_notes();
    s.deliver_session_events();
    s
}

/// Every command `node` reported applied, with its result.
fn results_at(s: &Sim<Counting>, node: NodeId) -> Vec<(Position, u32, u64)> {
    s.trace()
        .indications_at(node)
        .filter_map(|i| match i {
            Ind::Ordered { position, value, out, .. } => Some((*position, *value, *out)),
            _ => None,
        })
        .collect()
}

#[test]
fn every_replica_over_a_machine_reaches_the_same_state_with_the_same_results() {
    let mut s = counting_sim(&FIVE, synchronous(120));
    for (i, node) in FIVE.iter().enumerate() {
        s.command(*node, Cmd::Append(i as u32 + 1));
    }
    s.run_for(Duration::from_millis(2000));
    let total: u64 = (1..=5).sum();
    let at_a = results_at(&s, A);
    assert_eq!(at_a.len(), 5, "every submission applied");
    for node in FIVE {
        assert_eq!(s.at(node).machine().total, total, "{node} reached the same state");
        assert_eq!(
            results_at(&s, node),
            at_a,
            "{node} applied the same commands with the same results"
        );
    }
}

/// What `Lone` is handed: a counter replica's commands and messages, and session events.
type CountingEvent = Event<
    Cmd<u32, recon_protocols::replicated_state_machine::NoRead>,
    Tagged<Wire<Carried<u32, common::Counter>>>,
    SessionEvent,
>;

/// One counter replica among three, driven by hand: decisions arrive as the test says.
struct Lone {
    replica: Counting,
    store: MemStore<Durable<u32, u64>, Entry<u32>>,
    rng: ChaCha8Rng,
    ids: u64,
    inds: Vec<Ind<u32, u64, u64>>,
    notes: Vec<Note>,
}

impl Lone {
    fn new() -> Self {
        Self::every(common_snapshot_every())
    }

    fn every(k: u64) -> Self {
        let mut lone = Lone {
            replica: MultiPaxosReplica::new(A, THREE, timing()).with_snapshot_every(k),
            store: MemStore::default(),
            rng: ChaCha8Rng::seed_from_u64(5),
            ids: 0,
            inds: Vec::new(),
            notes: Vec::new(),
        };
        lone.event(Event::Init);
        lone
    }

    fn event(&mut self, event: CountingEvent) {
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
            if let Effect::Indicate(ind) = e {
                self.inds.push(ind);
            }
        }
    }

    fn decide(&mut self, slot: Slot, command: Command<u32>) {
        self.event(Event::Msg {
            from: B,
            msg: Tagged { epoch: 0, msg: Wire::Synod(SynodMsg::Decision { slot, command }) },
        });
    }

    fn ship(&mut self, snapshot: recon_protocols::multi_paxos_replica::Snapshot<u32, u64>) {
        self.event(Event::Msg {
            from: B,
            msg: Tagged { epoch: 0, msg: Wire::Synod(SynodMsg::Cargo(snapshot)) },
        });
    }

    fn applied(&self) -> Vec<(Position, u32, u64)> {
        self.inds
            .iter()
            .filter_map(|i| match i {
                Ind::Ordered { position, value, out, .. } => Some((*position, *value, *out)),
                _ => None,
            })
            .collect()
    }
}

/// Configuration zero among three, owning every slot: what `Lone`'s peers would ship.
fn genesis() -> Vec<(Membership, Slot)> {
    vec![(Membership { epoch: 0, members: THREE.into_iter().collect() }, 1)]
}

fn command(from: NodeId, seq: u64, value: u32) -> Command<u32> {
    Command { from, cid: RequestId { incarnation: 0, seq }, op: Op::App(value) }
}

#[test]
fn a_command_decided_twice_is_applied_to_the_machine_once() {
    let mut lone = Lone::new();
    let c = command(B, 0, 5);
    lone.decide(1, c.clone());
    lone.decide(2, c);
    lone.decide(3, command(B, 1, 7));
    assert_eq!(lone.replica.machine().total, 12, "5 once, then 7");
    assert_eq!(
        lone.applied(),
        vec![(Position(0), 5, 5), (Position(1), 7, 12)],
        "the second slot passed without a position or a result"
    );
    assert_eq!(lone.replica.slot_out(), 4, "while every slot was passed");
}

fn common_snapshot_every() -> u64 {
    recon_protocols::multi_paxos_replica::SNAPSHOT_EVERY
}

// ------------------------------------------------- snapshots taken

#[test]
fn a_snapshot_is_one_compaction_retiring_what_it_covers() {
    let mut lone = Lone::every(2);
    for i in 0..4u32 {
        lone.decide(u64::from(i) + 1, command(B, u64::from(i), i + 1));
    }
    assert_eq!(lone.replica.machine().total, 10);
    assert_eq!(lone.store.compactions(), 2, "one per two entries applied");
    assert_eq!(lone.store.writes(), 4, "and the writes are the four applied entries, nothing more");
    let snapshot = lone.store.get().and_then(|d| d.snapshot.clone()).expect("a snapshot");
    assert_eq!((snapshot.slot, snapshot.positions, snapshot.state), (5, 4, 10));
    assert!(
        lone.store
            .read_from(Position::START)
            .iter()
            .all(|e| !matches!(e, Entry::Applied { slot, .. } if *slot < snapshot.slot)),
        "no applied entry below the snapshot is readable"
    );
    assert!(lone.store.held() > lone.store.len(), "retired, not deleted");
}

#[test]
fn a_recovered_replica_restores_its_machine_from_a_snapshot_it_took() {
    let mut lone = Lone::every(2);
    for i in 0..5u32 {
        lone.decide(u64::from(i) + 1, command(B, u64::from(i), i + 1));
    }
    let (total, slot_out, len) =
        (lone.replica.machine().total, lone.replica.slot_out(), lone.replica.len());
    assert_eq!(lone.store.compactions(), 2, "snapshots at two and four entries, then one more");

    // A fresh incarnation over the same store, as a crash and restart would leave it.
    lone.replica = MultiPaxosReplica::new(A, THREE, timing()).with_snapshot_every(2);
    lone.event(Event::Recovery);
    assert_eq!(
        lone.replica.machine().total,
        total,
        "rebuilt from the snapshot and the entry after"
    );
    assert_eq!((lone.replica.slot_out(), lone.replica.len()), (slot_out, len));
}

#[test]
fn the_log_machine_takes_no_snapshot_of_its_own() {
    let config = synchronous(121).sessions();
    let mut s: Sim<Replica> = Sim::new(config, &FIVE, |me| {
        MultiPaxosReplica::new(me, FIVE, timing()).with_snapshot_every(1)
    });
    s.record_notes();
    s.deliver_session_events();
    for i in 0..10u32 {
        s.command(E, Cmd::Append(i));
    }
    settle(&mut s);
    for node in FIVE {
        let st = s.storage(node).unwrap();
        assert!(st.get().and_then(|d| d.snapshot.as_ref()).is_none(), "{node} took a snapshot");
        assert_eq!(applied_on_disk(&s, node), 10, "{node} retired an applied entry");
    }
}

fn counting_sim_with(config: Config, every: u64) -> Sim<Counting> {
    let mut s: Sim<Counting> = Sim::new(config.sessions(), &FIVE, move |me| {
        MultiPaxosReplica::new(me, FIVE, timing()).with_snapshot_every(every)
    });
    s.record_notes();
    s.deliver_session_events();
    s
}

fn snapshot_at(s: &Sim<Counting>, node: NodeId) -> Option<(Slot, u64)> {
    s.storage(node)?.get()?.snapshot.as_ref().map(|sn| (sn.slot, sn.state))
}

fn last_write_at(s: &Sim<Counting>, node: NodeId) -> Option<recon_core::WriteKind> {
    s.trace().events().iter().rev().find_map(|e| match e {
        recon_sim::TraceEvent::Wrote { node: n, kind, .. } if *n == node => Some(*kind),
        _ => None,
    })
}

#[test]
fn a_replica_whose_snapshot_compaction_was_lost_recovers_its_earlier_state() {
    let mut s = counting_sim_with(synchronous(122).collect_after(Duration::from_secs(5)), 3);
    for v in 1..=4u32 {
        s.command(E, Cmd::Append(v));
    }
    s.run_for(Duration::from_millis(2000));
    // Step until A takes a snapshot as its last record, and stop in that instant.
    let mut before = s.storage(A).and_then(|st| st.get().cloned());
    for v in 5..=12u32 {
        s.command(E, Cmd::Append(v));
    }
    loop {
        assert!(s.step(), "the run ended before A took a snapshot as its last record");
        let now = s.storage(A).and_then(|st| st.get().cloned());
        let changed = now.as_ref().and_then(|d| d.snapshot.as_ref())
            != before.as_ref().and_then(|d| d.snapshot.as_ref());
        if changed && last_write_at(&s, A) == Some(recon_core::WriteKind::Compact) {
            let (b, n) = (before.unwrap(), now.unwrap());
            assert_eq!(n.synod, b.synod, "the core's part is carried across as last written");
            assert_eq!(n.incarnation, b.incarnation);
            break;
        }
        before = now;
    }
    let total = s.at(A).machine().total;
    s.crash(A);

    let rest: Vec<NodeId> = FIVE.iter().copied().filter(|n| *n != A).collect();
    s.partition(&[&[A], &rest]);
    s.run_for(DRAIN);
    s.restart_truncated(A, 1);
    assert!(
        s.trace().events().iter().any(|e| matches!(
            e,
            recon_sim::TraceEvent::Recovered { node, lost: recon_sim::Lost::Last(t), .. }
                if *node == A && t.compactions == 1 && t.writes == 0
        )),
        "the restart took back the snapshot and nothing else"
    );
    assert_eq!(
        s.at(A).machine().total,
        total,
        "the earlier snapshot and entries give the same state"
    );
    s.deliver_session_events();
    s.heal();
    s.deliver_session_events();
    s.run_for(Duration::from_millis(2000));
    assert!(!s.at(A).is_stopped(), "losing a snapshot is not a storage-scope ending");

    s.command(E, Cmd::Append(100));
    s.run_for(Duration::from_millis(2000));
    let everyone = s.at(E).machine().total;
    assert_eq!(s.at(A).machine().total, everyone, "A applies what comes after, with everyone");
}

#[test]
fn a_bounded_machines_replica_does_not_grow_with_commands_handled() {
    let after = |commands: u32| {
        let mut s =
            counting_sim_with(synchronous(123).collect_after(Duration::from_millis(100)), 4);
        for v in 0..commands {
            s.command(E, Cmd::Append(v));
        }
        s.run_for(Duration::from_millis(4000));
        assert!(
            FIVE.iter().all(|&n| s.at(n).machine().total == (0..u64::from(commands)).sum::<u64>()),
            "commands={commands}: every replica applied everything"
        );
        assert!(
            FIVE.iter().all(|&n| snapshot_at(&s, n).is_some()),
            "commands={commands}: every replica took snapshots"
        );
        assert!(s.trace().collections() > 0, "commands={commands}: retired entries were collected");
        let disk = FIVE.iter().map(|&n| s.held(n)).max().unwrap();
        let memory = FIVE.iter().map(|&n| s.at(n).decisions_held()).max().unwrap();
        (disk, memory)
    };
    let (short_disk, short_memory) = after(20);
    let (long_disk, long_memory) = after(80);
    assert_eq!(short_disk, long_disk, "on disk, the same figure at either length");
    assert!(long_memory <= recon_protocols::multi_paxos_replica::RETAIN as usize + 1);
    assert!(short_memory <= recon_protocols::multi_paxos_replica::RETAIN as usize + 1);
}

// ------------------------------------------------- snapshots installed

use recon_protocols::multi_paxos_replica::Snapshot;

/// The state of a run A missed: ten slots, seven commands, a total of fifty, and the decision at
/// slot 9 still inside the duplicate filter.
fn missed(dedup: Vec<(Slot, Command<u32>)>) -> Snapshot<u32, u64> {
    Snapshot { slot: 10, positions: 7, state: 50, dedup, schedule: genesis() }
}

#[test]
fn an_install_is_a_write_and_then_a_compaction_and_survives_a_restart() {
    let mut lone = Lone::every(100);
    lone.decide(1, command(B, 0, 4));
    let (w, c) = (lone.store.writes(), lone.store.compactions());
    lone.ship(missed(vec![]));
    assert_eq!(lone.replica.machine().total, 50, "installed");
    assert_eq!((lone.replica.slot_out(), lone.replica.len()), (10, 7));
    assert_eq!(lone.store.writes(), w + 1, "one acknowledged write: the report will reveal it");
    assert_eq!(lone.store.compactions(), c + 1, "and one compaction retiring what it covers");
    assert!(
        lone.inds.iter().any(|i| matches!(i, Ind::Installed { through: Position(7), install: 50 })),
        "the layer above was told, naming the first position after it"
    );

    lone.replica = MultiPaxosReplica::new(A, THREE, timing()).with_snapshot_every(100);
    lone.event(Event::Recovery);
    assert_eq!(lone.replica.machine().total, 50, "the installed state came back from disk");
    assert_eq!((lone.replica.slot_out(), lone.replica.len()), (10, 7));
}

#[test]
fn a_command_decided_again_just_above_an_installed_snapshot_is_skipped() {
    let mut lone = Lone::every(100);
    let c = command(C, 3, 9);
    lone.ship(missed(vec![(9, c.clone())]));
    let before = lone.applied().len();
    lone.decide(10, c);
    assert_eq!(lone.replica.machine().total, 50, "applied below the snapshot, so not again");
    assert_eq!(lone.applied().len(), before, "no position, no result");
    assert_eq!(lone.replica.slot_out(), 11, "while the slot passed");
}

#[test]
fn an_outstanding_proposal_below_an_installed_snapshot_is_requeued_and_applied_once() {
    let mut lone = Lone::every(100);
    lone.event(Event::Cmd(Cmd::Append(3)));
    let mine: Vec<Slot> = lone.replica.proposed_slots().collect();
    assert_eq!(mine, vec![1], "A's command took slot 1");
    lone.ship(missed(vec![]));
    assert!(
        lone.notes.iter().any(|n| matches!(n, Note::ProposalDisplaced { slot: 1 })),
        "the snapshot covered slot 1 without A's command, so it was put back"
    );
    let again: Vec<Slot> = lone.replica.proposed_slots().collect();
    assert_eq!(again, vec![10], "and proposed again at the first slot above the snapshot");

    let requeued = command(A, 0, 3);
    lone.decide(10, requeued);
    assert_eq!(lone.replica.machine().total, 53, "applied once");
}

#[test]
fn a_proposal_the_snapshot_already_applied_is_not_requeued() {
    let mut lone = Lone::every(100);
    lone.event(Event::Cmd(Cmd::Append(3)));
    lone.ship(missed(vec![(1, command(A, 0, 3))]));
    assert_eq!(lone.replica.proposed_slots().count(), 0, "done, not proposed again");
    assert_eq!(lone.replica.waiting(), 0);
}

#[test]
fn a_stale_snapshot_is_ignored_and_says_so() {
    let mut lone = Lone::every(100);
    lone.ship(missed(vec![]));
    let w = lone.store.writes();
    lone.ship(Snapshot { slot: 8, positions: 5, state: 30, dedup: vec![], schedule: genesis() });
    assert_eq!(lone.replica.machine().total, 50, "nothing went backwards");
    assert_eq!(lone.store.writes(), w, "and nothing was written");
    assert!(lone.notes.iter().any(|n| matches!(n, Note::SnapshotIgnored { slot: 8 })));
}

/// Crash `node`, drain, and keep it partitioned while the others run `commands` appends past a
/// narrow retention window and collect; then restart and heal it.
fn strand_and_return<P>(
    s: &mut Sim<P>,
    node: NodeId,
    by: NodeId,
    commands: u32,
    append: impl Fn(u32) -> P::Cmd,
) where
    P: recon_core::Protocol,
    P::Cmd: Clone,
    P::Msg: Clone + PartialEq,
    P::Ind: Clone,
    P::Meta: Clone,
    P::Entry: Clone,
    P::Scope: From<recon_core::SessionEvent>,
{
    s.crash(node);
    let rest: Vec<NodeId> = FIVE.iter().copied().filter(|n| *n != node).collect();
    s.partition(&[&[node], &rest]);
    s.run_for(DRAIN);
    for v in 0..commands {
        s.command(by, append(v + 1));
    }
    s.run_for(Duration::from_millis(4000));
    s.restart(node);
    s.deliver_session_events();
    s.heal();
    s.deliver_session_events();
    s.run_for(Duration::from_millis(4000));
}

#[test]
fn a_stranded_counter_replica_is_caught_up_through_a_snapshot() {
    let config = synchronous(124).sessions();
    let mut s: Sim<Counting> =
        Sim::new(config, &FIVE, |me| MultiPaxosReplica::new(me, FIVE, timing()).with_retain(4));
    s.record_notes();
    s.deliver_session_events();
    s.command(E, Cmd::Append(1));
    s.run_for(Duration::from_millis(2000));
    strand_and_return(&mut s, A, E, 30, Cmd::Append);

    assert!(
        s.trace().indications_at(A).any(|i| matches!(i, Ind::Installed { .. })),
        "A installed a peer's snapshot: nothing else held what it missed"
    );
    assert_eq!(s.at(A).machine().total, s.at(E).machine().total, "and holds its peers' state");
    s.command(E, Cmd::Append(1000));
    s.run_for(Duration::from_millis(2000));
    assert_eq!(s.at(A).machine().total, s.at(E).machine().total, "and applies what follows");
    assert!(!s.at(A).is_stopped());
}

#[test]
fn a_stranded_log_replica_is_caught_up_and_replays_every_position() {
    let config = synchronous(125).sessions();
    let mut s: Sim<Replica> =
        Sim::new(config, &FIVE, |me| MultiPaxosReplica::new(me, FIVE, timing()).with_retain(4));
    s.record_notes();
    s.deliver_session_events();
    s.command(E, Cmd::Append(1));
    settle(&mut s);
    strand_and_return(&mut s, A, E, 30, Cmd::Append);

    let peers: Vec<u32> = s.at(E).entries().copied().collect();
    assert_eq!(peers.len(), 31, "the run the others made");
    assert_eq!(s.at(A).entries().copied().collect::<Vec<_>>(), peers, "A holds the same log");
    let positions = positions_at(&s, A);
    assert_eq!(
        positions,
        (0..positions.len() as u64).map(Position).collect::<Vec<_>>(),
        "every position reported, the snapshot's included: a log replica replays"
    );
    assert_eq!(ordered_at(&s, A), peers, "with the same values, in order");
    assert!(
        s.trace()
            .sends()
            .any(|(_, to, m)| to == A && matches!(m.msg, Wire::Synod(SynodMsg::Cargo(_)))),
        "and it came by snapshot, not by decisions nobody held"
    );
}

#[test]
fn a_settled_run_sends_no_snapshot() {
    let mut s = counting_sim_with(synchronous(126), 4);
    for v in 0..20u32 {
        s.command(E, Cmd::Append(v));
    }
    s.run_for(Duration::from_millis(4000));
    let cargo = s
        .trace()
        .sends()
        .filter(|(_, _, m)| matches!(m.msg, Wire::Synod(SynodMsg::Cargo(_))))
        .count();
    assert_eq!(cargo, 0, "nobody was behind, so nobody was sent a snapshot");
    common::assert_send_rate_flat!(s, Duration::from_millis(400), 4);
}

#[test]
fn a_bounded_machine_compacts_once_per_snapshot_interval_net_of_the_core() {
    let mut s = counting_sim_with(synchronous(127), 4);
    for v in 0..10u32 {
        s.command(E, Cmd::Append(v));
    }
    s.run_for(Duration::from_millis(3000));
    for node in FIVE {
        let st = s.storage(node).unwrap();
        let core =
            s.trace().notes_at(node).filter(|n| matches!(n, Note::CollectedBelow { .. })).count()
                as u64;
        assert_eq!(
            st.compactions() - core,
            10 / 4,
            "{node}: one of its own per four entries applied"
        );
        assert_eq!(s.at(node).len(), 10, "{node} applied all ten, and installed nothing");
    }
    assert!(
        s.trace().events().iter().any(|e| matches!(
            e,
            recon_sim::TraceEvent::Wrote { kind: recon_core::WriteKind::Compact, .. }
        )),
        "compactions happened, so the identity is not vacuous"
    );
}

// ------------------------------------------------- the window is what keeps two configurations apart

#[test]
fn two_configurations_never_decide_one_slot() {
    // The schedule the window exists for. C leads and proposes a reconfiguration for slot 1 and its
    // own command `50` for slot 2, both to configuration zero. A's command `7` loses slot 1 to the
    // reconfiguration and goes back to A's queue. Configuration zero's decision for slot 2 is kept
    // from A. With the window, slot 2 still belongs to configuration zero, so A can only propose `7`
    // there again and is refused: nothing is decided twice. Without it — the safety guard's
    // `replica-reconfigure-at-once` — slot 2 belongs to configuration one at A as soon as A applies
    // the reconfiguration, configuration one decides `7` for it, and A and C apply different
    // commands at one slot.
    let mut h = Hand::new(&THREE);
    h.settle_until_active(C);
    h.event(C, Event::Cmd(Cmd::Reconfigure(THREE.into_iter().collect())));
    h.append(C, 50);
    h.append(A, 7);
    let hide = |_: NodeId, to: NodeId, msg: &Msg| {
        !(to == A
            && msg.epoch == 0
            && matches!(msg.msg, Wire::Synod(SynodMsg::Decision { slot: 2, .. })))
    };
    h.pump(40, hide);

    let (at_a, at_c) = (ordered_at_hand(&h, A), ordered_at_hand(&h, C));
    assert!(at_c.contains(&50), "configuration zero decided C's command, so the schedule ran");
    assert!(
        is_prefix(&at_a, &at_c) || is_prefix(&at_c, &at_a),
        "two configurations decided one slot: A applied {at_a:?}, C applied {at_c:?}"
    );
}

mod common;
