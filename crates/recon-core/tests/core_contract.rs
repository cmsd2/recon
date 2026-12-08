//! Verifies the protocol-core contract with the smallest protocols that exercise it.

use core::convert::Infallible;
use core::time::Duration;
use rand::{Rng, SeedableRng};
use rand_chacha::ChaCha8Rng;
use recon_core::{
    Cx, Effect, EffectSink, Event, KeyedSeqSlot, KeyedSlot, MemStore, NoNotes, NoStore, NodeId,
    Position, ProtoCx, Protocol, SeqSlot, Slot, Store, Time, TimerId, step, step_in, step_with,
};

const A: NodeId = NodeId::new(1);
const B: NodeId = NodeId::new(2);

fn rng(seed: u64) -> ChaCha8Rng {
    ChaCha8Rng::seed_from_u64(seed)
}

// ---------------------------------------------------------------- Echo: task 2.1

/// The smallest protocol that uses every part of the trait.
#[derive(Default)]
struct Echo {
    seen: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Ping(u32);
#[derive(Debug, Clone, PartialEq, Eq)]
struct Echoed(u32);

impl Protocol for Echo {
    type Cmd = Ping;
    type Ind = Echoed;
    type Msg = Ping;
    type Scope = core::convert::Infallible;
    type Note = core::convert::Infallible;
    /// Keeps nothing durably: a crash loses everything this protocol knows.
    type Meta = core::convert::Infallible;
    type Entry = core::convert::Infallible;

    fn on_cmd(&mut self, Ping(n): Ping, cx: &mut ProtoCx<'_, Self>) {
        cx.send(B, Ping(n));
        cx.set_timer(Duration::from_millis(10));
    }

    fn on_msg(&mut self, _from: NodeId, Ping(n): Ping, cx: &mut ProtoCx<'_, Self>) {
        self.seen += 1;
        cx.indicate(Echoed(n));
    }

    fn on_timer(&mut self, _: TimerId, cx: &mut ProtoCx<'_, Self>) {
        cx.indicate(Echoed(u32::MAX));
    }
}

#[test]
fn a_trivial_protocol_compiles_against_the_trait() {
    let mut p = Echo::default();
    let mut r = rng(1);

    let fx = step(&mut p, Event::Cmd(Ping(7)), Time::ZERO, &mut r);
    assert_eq!(
        fx,
        vec![
            Effect::Send { to: B, msg: Ping(7) },
            Effect::SetTimer { after: Duration::from_millis(10), id: TimerId(0) },
        ]
    );

    let fx = step(&mut p, Event::Msg { from: A, msg: Ping(7) }, Time::ZERO, &mut r);
    assert_eq!(fx, vec![Effect::Indicate(Echoed(7))]);
    assert_eq!(p.seen, 1);

    let fx = step(&mut p, Event::Timer(TimerId(0)), Time::ZERO, &mut r);
    assert_eq!(fx, vec![Effect::Indicate(Echoed(u32::MAX))]);
}

#[test]
fn the_step_helper_reads_as_an_assertion() {
    // Task 2.3: effects are asserted directly, with no runtime and no context construction.
    let mut p = Echo::default();
    assert_eq!(
        step(&mut p, Event::Msg { from: A, msg: Ping(3) }, Time::ZERO, &mut rng(0)),
        [Effect::Indicate(Echoed(3))]
    );
}

// ------------------------------------------------- Randomness and time: task 2.2

/// Picks a peer at random and reports the time it was told.
#[derive(Default)]
struct Chooser;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Choose;
#[derive(Debug, Clone, PartialEq, Eq)]
struct Chose(u32, Time);

impl Protocol for Chooser {
    type Cmd = Choose;
    type Ind = Chose;
    type Msg = ();
    type Scope = core::convert::Infallible;
    type Note = core::convert::Infallible;
    /// Keeps nothing durably: a crash loses everything this protocol knows.
    type Meta = core::convert::Infallible;
    type Entry = core::convert::Infallible;

    fn on_cmd(&mut self, Choose: Choose, cx: &mut ProtoCx<'_, Self>) {
        let pick: u32 = cx.rng().random_range(0..1_000_000);
        let now = cx.now();
        cx.indicate(Chose(pick, now));
    }
    fn on_msg(&mut self, _: NodeId, _: (), _: &mut ProtoCx<'_, Self>) {}
    fn on_timer(&mut self, _: TimerId, _: &mut ProtoCx<'_, Self>) {}
}

#[test]
fn the_same_seed_makes_the_same_choice() {
    let run = |seed: u64| {
        let mut p = Chooser;
        step(&mut p, Event::Cmd(Choose), Time::from_millis(5), &mut rng(seed))
    };
    assert_eq!(run(42), run(42), "same seed must reproduce the same choice");
}

#[test]
fn different_seeds_may_choose_differently() {
    let run = |seed: u64| {
        let mut p = Chooser;
        step(&mut p, Event::Cmd(Choose), Time::ZERO, &mut rng(seed))
    };
    // Not a guarantee for any particular pair, but over this range it must vary somewhere.
    let all_same = (0..16).all(|s| run(s) == run(0));
    assert!(!all_same, "a seeded source that ignores its seed is not a source");
}

#[test]
fn time_is_supplied_not_read() {
    let mut p = Chooser;
    let fx = step(&mut p, Event::Cmd(Choose), Time::from_millis(1234), &mut rng(0));
    match &fx[0] {
        Effect::Indicate(Chose(_, t)) => assert_eq!(*t, Time::from_millis(1234)),
        other => panic!("unexpected effect: {other:?}"),
    }
}

#[test]
fn identical_event_sequences_produce_identical_effects() {
    // The determinism requirement of protocol-core, stated directly.
    let drive = || {
        let mut p = Echo::default();
        let mut r = rng(9);
        let mut all = Vec::new();
        all.extend(step(&mut p, Event::Cmd(Ping(1)), Time::ZERO, &mut r));
        all.extend(step(
            &mut p,
            Event::Msg { from: A, msg: Ping(2) },
            Time::from_millis(1),
            &mut r,
        ));
        all.extend(step(&mut p, Event::Timer(TimerId(0)), Time::from_millis(2), &mut r));
        (all, p.seen)
    };
    assert_eq!(drive(), drive());
}

// ------------------------------------------------------- Composition: task 2.4

/// A parent that owns `Echo` and re-wraps everything it emits.
///
/// Note what is absent: no scratch buffer field, no `mem::take`, no drain loop. Each handler
/// is one call.
struct Wrapper {
    child: Echo,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum WrapMsg {
    Inner(Ping),
}
#[derive(Debug, Clone, PartialEq, Eq)]
enum WrapInd {
    FromChild(Echoed),
}

impl Protocol for Wrapper {
    type Cmd = Ping;
    type Ind = WrapInd;
    type Msg = WrapMsg;
    type Scope = core::convert::Infallible;
    type Note = core::convert::Infallible;
    /// Keeps nothing durably: a crash loses everything this protocol knows.
    type Meta = core::convert::Infallible;
    type Entry = core::convert::Infallible;

    fn on_cmd(&mut self, cmd: Ping, cx: &mut ProtoCx<'_, Self>) {
        let child = &mut self.child;
        cx.with_child(WrapMsg::Inner, WrapInd::FromChild, |ccx| child.on_cmd(cmd, ccx));
    }

    fn on_msg(&mut self, from: NodeId, WrapMsg::Inner(inner): WrapMsg, cx: &mut ProtoCx<'_, Self>) {
        let child = &mut self.child;
        cx.with_child(WrapMsg::Inner, WrapInd::FromChild, |ccx| child.on_msg(from, inner, ccx));
    }

    fn on_timer(&mut self, id: TimerId, cx: &mut ProtoCx<'_, Self>) {
        let child = &mut self.child;
        cx.with_child(WrapMsg::Inner, WrapInd::FromChild, |ccx| child.on_timer(id, ccx));
    }
}

#[test]
fn child_effects_surface_re_wrapped() {
    let mut w = Wrapper { child: Echo::default() };
    let mut r = rng(0);

    // A composition, so the identities must run on across calls rather than restart at each.
    let mut ids = 0;
    let mut st = MemStore::default();

    let fx = step_with(&mut w, Event::Cmd(Ping(5)), Time::ZERO, &mut r, &mut st, &mut ids);
    let registered = match fx.as_slice() {
        [Effect::Send { to: B, msg: WrapMsg::Inner(Ping(5)) }, Effect::SetTimer { after, id }]
            if *after == Duration::from_millis(10) =>
        {
            *id
        }
        other => panic!("the child's message wrapped, its timer untouched: {other:?}"),
    };

    let ev = Event::Msg { from: A, msg: WrapMsg::Inner(Ping(5)) };
    let fx = step_with(&mut w, ev, Time::ZERO, &mut r, &mut st, &mut ids);
    assert_eq!(fx, vec![Effect::Indicate(WrapInd::FromChild(Echoed(5)))]);

    // The handle the child was given comes back to it unchanged: the parent supplied no mapping,
    // so there is nothing for it to unwrap.
    let ev = Event::Timer(registered);
    let fx = step_with(&mut w, ev, Time::ZERO, &mut r, &mut st, &mut ids);
    assert_eq!(fx, vec![Effect::Indicate(WrapInd::FromChild(Echoed(u32::MAX)))]);
}

/// Two levels of nesting, to confirm mapping composes rather than only working once.
struct Outer {
    inner: Wrapper,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum OuterMsg {
    Down(WrapMsg),
}
#[derive(Debug, Clone, PartialEq, Eq)]
enum OuterInd {
    Up(WrapInd),
}

impl Protocol for Outer {
    type Cmd = Ping;
    type Ind = OuterInd;
    type Msg = OuterMsg;
    type Scope = core::convert::Infallible;
    type Note = core::convert::Infallible;
    /// Keeps nothing durably: a crash loses everything this protocol knows.
    type Meta = core::convert::Infallible;
    type Entry = core::convert::Infallible;

    fn on_cmd(&mut self, cmd: Ping, cx: &mut ProtoCx<'_, Self>) {
        let inner = &mut self.inner;
        cx.with_child(OuterMsg::Down, OuterInd::Up, |ccx| inner.on_cmd(cmd, ccx));
    }
    fn on_msg(&mut self, from: NodeId, OuterMsg::Down(m): OuterMsg, cx: &mut ProtoCx<'_, Self>) {
        let inner = &mut self.inner;
        cx.with_child(OuterMsg::Down, OuterInd::Up, |ccx| inner.on_msg(from, m, ccx));
    }
    fn on_timer(&mut self, id: TimerId, cx: &mut ProtoCx<'_, Self>) {
        let inner = &mut self.inner;
        cx.with_child(OuterMsg::Down, OuterInd::Up, |ccx| inner.on_timer(id, ccx));
    }
}

#[test]
fn mapping_composes_through_two_layers() {
    let mut o = Outer { inner: Wrapper { child: Echo::default() } };
    let mut ids = 0;
    let mut st = MemStore::default();
    let fx = step_with(&mut o, Event::Cmd(Ping(2)), Time::ZERO, &mut rng(0), &mut st, &mut ids);
    // Messages nest twice over. The timer nests not at all: inserting a layer leaves the timers
    // beneath it exactly as they were, which is the point of naming one by a handle.
    assert_eq!(
        fx,
        vec![
            Effect::Send { to: B, msg: OuterMsg::Down(WrapMsg::Inner(Ping(2))) },
            Effect::SetTimer { after: Duration::from_millis(10), id: TimerId(0) },
        ]
    );
}

// ------------------------------------------- The core imposes no allocation policy

/// A sink that allocates nothing at all — the shape a `no_std` driver would use.
#[derive(Default)]
struct CountingSink {
    sends: usize,
    indications: usize,
    timers: usize,
}

impl<M, I> EffectSink<M, I> for CountingSink {
    fn emit(&mut self, effect: Effect<M, I>) {
        match effect {
            Effect::Send { .. } => self.sends += 1,
            Effect::Indicate(_) => self.indications += 1,
            Effect::SetTimer { .. } => self.timers += 1,
        }
    }
}

#[test]
fn a_protocol_runs_against_a_non_allocating_sink() {
    // Same protocol, same code path, no Vec anywhere.
    let mut sink = CountingSink::default();
    let mut r = rng(0);
    {
        let mut none = NoStore;
        let mut ids = 0;
        let mut quiet = NoNotes;
        let mut cx = Cx::new(&mut sink, Time::ZERO, &mut r, &mut none, &mut ids, &mut quiet);
        let mut p = Echo::default();
        p.on_cmd(Ping(1), &mut cx);
        p.on_msg(A, Ping(1), &mut cx);
    }
    assert_eq!((sink.sends, sink.indications, sink.timers), (1, 1, 1));
}

#[test]
fn composition_works_against_a_non_allocating_sink() {
    // The mapping adapter must not depend on the parent's sink being a Vec.
    let mut sink = CountingSink::default();
    let mut r = rng(0);
    {
        let mut none = NoStore;
        let mut ids = 0;
        let mut quiet = NoNotes;
        let mut cx = Cx::new(&mut sink, Time::ZERO, &mut r, &mut none, &mut ids, &mut quiet);
        let mut w = Wrapper { child: Echo::default() };
        w.on_cmd(Ping(1), &mut cx);
    }
    assert_eq!((sink.sends, sink.timers), (1, 1));
}

#[test]
fn a_reused_buffer_settles_its_capacity() {
    // The ordinary driver case: one Vec, reused, so allocation is amortised to nothing.
    let mut buf: Vec<Effect<WrapMsg, WrapInd>> = Vec::new();
    let mut r = rng(0);
    let mut w = Wrapper { child: Echo::default() };

    for _ in 0..4 {
        buf.clear();
        let mut none = NoStore;
        let mut ids = 0;
        let mut quiet = NoNotes;
        let mut cx = Cx::new(&mut buf, Time::ZERO, &mut r, &mut none, &mut ids, &mut quiet);
        w.on_cmd(Ping(1), &mut cx);
    }
    let settled = buf.capacity();
    for _ in 0..200 {
        buf.clear();
        let mut none = NoStore;
        let mut ids = 0;
        let mut quiet = NoNotes;
        let mut cx = Cx::new(&mut buf, Time::ZERO, &mut r, &mut none, &mut ids, &mut quiet);
        w.on_cmd(Ping(1), &mut cx);
    }
    assert_eq!(buf.capacity(), settled, "a reused buffer must not regrow per event");
}

// ------------------------------------------------------------ Effect::map is total

#[test]
fn mapping_preserves_effect_shape() {
    let e: Effect<u8, u8> = Effect::Send { to: A, msg: 1 };
    assert_eq!(e.map(|m| m + 1, |i| i), Effect::Send { to: A, msg: 2 });

    let e: Effect<u8, u8> = Effect::Indicate(1);
    assert_eq!(e.map(|m| m, |i| i + 1), Effect::Indicate(2));

    // A timer passes through untouched: there is nothing in it belonging to one layer, so there
    // is no mapper for it to be given.
    let e: Effect<u8, u8> = Effect::SetTimer { after: Duration::ZERO, id: TimerId(1) };
    assert_eq!(e.map(|m| m, |i| i), Effect::SetTimer { after: Duration::ZERO, id: TimerId(1) });
}

// ------------------------------- Scopes: tasks 1.1 to 1.3

/// A protocol whose guarantee lapses when a named condition ends.
#[derive(Default)]
struct Scoped {
    lapses: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WindowClosed(u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Lapsed(u32);

impl Protocol for Scoped {
    type Cmd = ();
    type Ind = Lapsed;
    type Msg = ();
    type Scope = WindowClosed;
    type Note = core::convert::Infallible;
    /// Keeps nothing durably: a crash loses everything this protocol knows.
    type Meta = core::convert::Infallible;
    type Entry = core::convert::Infallible;

    fn on_cmd(&mut self, _: (), _: &mut ProtoCx<'_, Self>) {}
    fn on_msg(&mut self, _: NodeId, _: (), _: &mut ProtoCx<'_, Self>) {}
    fn on_timer(&mut self, _: TimerId, _: &mut ProtoCx<'_, Self>) {}

    fn on_scope_event(&mut self, WindowClosed(n): WindowClosed, cx: &mut ProtoCx<'_, Self>) {
        self.lapses += 1;
        cx.indicate(Lapsed(n));
    }
}

#[test]
fn a_protocol_with_a_scope_handles_its_ending() {
    let mut p = Scoped::default();
    let fx = step(&mut p, Event::ScopeEvent(WindowClosed(7)), Time::ZERO, &mut rng(0));
    assert_eq!(fx, vec![Effect::Indicate(Lapsed(7))]);
    assert_eq!(p.lapses, 1);
}

/// A protocol that keeps something durably: a counter that survives a crash.
///
/// Deliberately tiny. What it exercises is the shape — store the whole durable value, get it back
/// on recovery, and be able to emit effects while recovering.
#[derive(Debug, Default)]
struct Counter {
    total: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Total(u32);

impl Protocol for Counter {
    type Cmd = u32;
    type Ind = Total;
    type Msg = ();
    type Scope = Infallible;
    type Note = core::convert::Infallible;
    /// Rewritten each time; a running total does not accumulate.
    type Meta = Total;
    /// One entry per bump, appended.
    type Entry = u32;

    fn on_cmd(&mut self, add: u32, cx: &mut ProtoCx<'_, Self>) {
        self.total += add;
        // Durable before announced, and one append rather than a rewrite of every bump so far.
        cx.storage().append(add);
        cx.storage().set(Total(self.total));
        cx.indicate(Total(self.total));
    }

    fn on_msg(&mut self, _from: NodeId, _msg: (), _cx: &mut ProtoCx<'_, Self>) {}
    fn on_timer(&mut self, _: TimerId, _cx: &mut ProtoCx<'_, Self>) {}

    fn on_init(&mut self, cx: &mut ProtoCx<'_, Self>) {
        // First-start-only: a later restart then recovers rather than beginning again.
        cx.storage().set(Total(self.total));
    }

    fn on_recovery(&mut self, cx: &mut ProtoCx<'_, Self>) {
        // Read, not handed over. Recovering emits an effect, which is why it is an event.
        self.total = cx.storage().get().map(|Total(t)| *t).unwrap_or(0);
        cx.indicate(Total(self.total));
    }
}

#[test]
fn a_protocol_with_no_durable_state_cannot_write() {
    // `Echo` declares both durable types uninhabited, so `set` and `append` take an argument that
    // cannot be constructed. Checked by the compiler, not trusted.
    fn _absurd_meta(m: <Echo as Protocol>::Meta) -> ! {
        match m {}
    }
    fn _absurd_entry(e: <Echo as Protocol>::Entry) -> ! {
        match e {}
    }

    // Reading stays callable and finds nothing, which is harmless.
    let mut st: MemStore<Infallible, Infallible> = MemStore::default();
    assert!(st.get().is_none());
    let mut p = Echo::default();
    let fx =
        step_in(&mut p, Event::Msg { from: A, msg: Ping(1) }, Time::ZERO, &mut rng(0), &mut st);
    assert_eq!(fx, vec![Effect::Indicate(Echoed(1))]);
}

#[test]
fn a_write_is_durable_when_it_returns() {
    let mut st = MemStore::default();
    let mut p = Counter::default();
    step_in(&mut p, Event::Cmd(3), Time::ZERO, &mut rng(0), &mut st);

    assert_eq!(st.get(), Some(&Total(3)), "readable at once, and already durable");
    assert_eq!(st.len(), 1, "one append, not a rewrite of everything so far");

    step_in(&mut p, Event::Cmd(4), Time::ZERO, &mut rng(0), &mut st);
    assert_eq!(st.get(), Some(&Total(7)));
    assert_eq!(st.len(), 2, "still one append per bump");
}

#[test]
fn a_protocol_reads_back_what_it_wrote() {
    let mut st = MemStore::default();
    let mut p = Counter::default();
    for n in 1..=3 {
        step_in(&mut p, Event::Cmd(n), Time::ZERO, &mut rng(0), &mut st);
    }
    let all: Vec<u32> = st.read_from(Position::START).into_iter().copied().collect();
    assert_eq!(all, vec![1, 2, 3]);
    assert_eq!(st.read_from(Position(1)).len(), 2, "a suffix, from a recorded position");
    assert_eq!(st.end(), Position(3));
}

#[test]
fn a_recovered_protocol_reads_what_survived_and_may_act_on_it() {
    let mut st = MemStore::default();
    st.set(Total(7));

    // A fresh instance, as a crash would produce: volatile state empty.
    let mut p = Counter::default();
    assert_eq!(p.total, 0);

    let fx = step_in(&mut p, Event::Recovery, Time::ZERO, &mut rng(0), &mut st);
    assert_eq!(p.total, 7, "read from the store, not handed over");
    assert_eq!(fx, vec![Effect::Indicate(Total(7))], "and recovering emitted an effect");
}

#[test]
fn exactly_one_of_init_and_recovery_runs_and_init_can_write() {
    // A first start must be able to do what a restart must not: writing an initial value down.
    // Repeating it on recovery would overwrite what was just read.
    let mut fresh = MemStore::default();
    step_in(&mut Counter::default(), Event::Init, Time::ZERO, &mut rng(0), &mut fresh);
    assert_eq!(fresh.get(), Some(&Total(0)), "the initial write has somewhere to happen");

    let mut existing = MemStore::default();
    existing.set(Total(9));
    let mut p = Counter::default();
    step_in(&mut p, Event::Recovery, Time::ZERO, &mut rng(0), &mut existing);
    assert_eq!(existing.get(), Some(&Total(9)), "recovering did not write over what it read");
    assert_eq!(p.total, 9);
}

#[test]
fn a_first_start_is_distinguishable_from_a_recovery() {
    let mut fresh = MemStore::default();
    assert!(fresh.is_empty(), "nothing written: this is a first start");
    step_in(&mut Counter::default(), Event::Init, Time::ZERO, &mut rng(0), &mut fresh);
    assert!(!fresh.is_empty(), "and afterwards a restart would recover");
}

#[test]
fn a_protocol_with_no_scopes_cannot_be_given_an_ending() {
    // `Echo` declares `type Scope = Infallible`, and an uninhabited type has no values — so
    // `Event::ScopeEvent(..)` cannot be constructed for it. The absence is checked by the compiler
    // rather than trusted, which is what a `#[allow]` or a runtime panic would not give.
    //
    // The nearest expressible statement is that any such value would be absurd:
    fn _absurd(s: <Echo as Protocol>::Scope) -> ! {
        match s {}
    }

    // And that the default handler, being unreachable, leaves the protocol untouched.
    let mut p = Echo::default();
    assert_eq!(p.seen, 0);
    let fx = step(&mut p, Event::Msg { from: A, msg: Ping(1) }, Time::ZERO, &mut rng(0));
    assert_eq!(fx, vec![Effect::Indicate(Echoed(1))]);
}

/// A parent that *bridges*: it handles its child's scope ending and restores the guarantee, so
/// the layer above hears nothing about it.
struct Bridger {
    child: Scoped,
    repaired: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BridgerScope {
    Child(WindowClosed),
}

impl Protocol for Bridger {
    type Cmd = ();
    type Ind = ();
    type Msg = ();
    type Scope = BridgerScope;
    type Note = core::convert::Infallible;
    /// Keeps nothing durably: a crash loses everything this protocol knows.
    type Meta = core::convert::Infallible;
    type Entry = core::convert::Infallible;

    fn on_cmd(&mut self, _: (), _: &mut ProtoCx<'_, Self>) {}
    fn on_msg(&mut self, _: NodeId, _: (), _: &mut ProtoCx<'_, Self>) {}
    fn on_timer(&mut self, _: TimerId, _: &mut ProtoCx<'_, Self>) {}

    fn on_scope_event(&mut self, BridgerScope::Child(w): BridgerScope, cx: &mut ProtoCx<'_, Self>) {
        // Route down. The child's indications are consumed, not forwarded — this parent repairs
        // the lapse itself and says nothing upward.
        let child = &mut self.child;
        let mut inbox: Vec<Lapsed> = Vec::new();
        cx.with_child_consuming(|_: ()| (), &mut inbox, |ccx| child.on_scope_event(w, ccx));
        self.repaired += inbox.len() as u32;
    }
}

/// A parent that *propagates*: it cannot restore the guarantee, so it reports one of its own.
struct Propagator {
    child: Scoped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PropagatorScope {
    Child(WindowClosed),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MyGuaranteeLapsed(u32);

impl Protocol for Propagator {
    type Cmd = ();
    type Ind = MyGuaranteeLapsed;
    type Msg = ();
    type Scope = PropagatorScope;
    type Note = core::convert::Infallible;
    /// Keeps nothing durably: a crash loses everything this protocol knows.
    type Meta = core::convert::Infallible;
    type Entry = core::convert::Infallible;

    fn on_cmd(&mut self, _: (), _: &mut ProtoCx<'_, Self>) {}
    fn on_msg(&mut self, _: NodeId, _: (), _: &mut ProtoCx<'_, Self>) {}
    fn on_timer(&mut self, _: TimerId, _: &mut ProtoCx<'_, Self>) {}

    fn on_scope_event(
        &mut self,
        PropagatorScope::Child(w): PropagatorScope,
        cx: &mut ProtoCx<'_, Self>,
    ) {
        let child = &mut self.child;
        let mut inbox: Vec<Lapsed> = Vec::new();
        cx.with_child_consuming(|_: ()| (), &mut inbox, |ccx| child.on_scope_event(w, ccx));
        // Re-stated in this layer's own terms rather than forwarded verbatim.
        for Lapsed(n) in inbox {
            cx.indicate(MyGuaranteeLapsed(n));
        }
    }
}

#[test]
fn a_parent_that_bridges_absorbs_the_ending() {
    let mut p = Bridger { child: Scoped::default(), repaired: 0 };
    let fx = step(
        &mut p,
        Event::ScopeEvent(BridgerScope::Child(WindowClosed(3))),
        Time::ZERO,
        &mut rng(0),
    );
    assert_eq!(fx, vec![], "a parent that repairs the lapse says nothing upward");
    assert_eq!(p.repaired, 1, "but it did see it");
    assert_eq!(p.child.lapses, 1);
}

#[test]
fn a_parent_that_cannot_bridge_propagates_in_its_own_terms() {
    let mut p = Propagator { child: Scoped::default() };
    let fx = step(
        &mut p,
        Event::ScopeEvent(PropagatorScope::Child(WindowClosed(3))),
        Time::ZERO,
        &mut rng(0),
    );
    assert_eq!(
        fx,
        vec![Effect::Indicate(MyGuaranteeLapsed(3))],
        "reported as this layer's own lapse, not as the child's"
    );
}

#[test]
fn scope_endings_route_downward_like_messages() {
    // The routing shape: a parent matches its own scope enum and calls the child, exactly as
    // on_msg and on_timer do. No new composition primitive was needed for the downward path.
    let mut p = Propagator { child: Scoped::default() };
    for i in 0..3 {
        step(
            &mut p,
            Event::ScopeEvent(PropagatorScope::Child(WindowClosed(i))),
            Time::ZERO,
            &mut rng(0),
        );
    }
    assert_eq!(p.child.lapses, 3);
}

// ------------------------------------------------- a durable child inside a durable parent

/// A child that keeps a record of its own, and is composed by one that does too.
#[derive(Debug, Default)]
struct Kept {
    seen: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct KeptMeta {
    seen: u32,
}

impl Protocol for Kept {
    type Cmd = u32;
    type Ind = u32;
    type Msg = u32;
    type Scope = Infallible;
    type Note = core::convert::Infallible;
    type Meta = KeptMeta;
    type Entry = Infallible;

    fn on_cmd(&mut self, add: u32, cx: &mut ProtoCx<'_, Self>) {
        self.seen += add;
        cx.storage().set(KeptMeta { seen: self.seen });
        cx.send(NodeId::new(9), self.seen);
        cx.indicate(self.seen);
    }

    fn on_msg(&mut self, _from: NodeId, _msg: u32, _cx: &mut ProtoCx<'_, Self>) {}
    fn on_timer(&mut self, _: TimerId, _cx: &mut ProtoCx<'_, Self>) {}

    fn on_recovery(&mut self, cx: &mut ProtoCx<'_, Self>) {
        self.seen = cx.storage().get().map(|m| m.seen).unwrap_or(0);
    }
}

/// What the parent keeps: something of its own, and the child's slot.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct HolderMeta {
    mine: u32,
    child: Option<KeptMeta>,
}

const CHILD_SLOT: Slot<HolderMeta, KeptMeta> = Slot {
    read: |p| p.child.as_ref(),
    write: |p, c| HolderMeta { child: Some(c), ..p.cloned().unwrap_or_default() },
};

#[derive(Debug, Default)]
struct Holder {
    mine: u32,
    child: Kept,
    inbox: Vec<u32>,
}

impl Protocol for Holder {
    type Cmd = u32;
    type Ind = u32;
    type Msg = u32;
    type Scope = Infallible;
    type Note = core::convert::Infallible;
    type Meta = HolderMeta;
    type Entry = Infallible;

    fn on_cmd(&mut self, add: u32, cx: &mut ProtoCx<'_, Self>) {
        // The parent writes its own part first, then the child writes through the slot. Neither
        // erases the other, which is the whole point of the slot.
        self.mine += add;
        let kept = cx.storage().get().and_then(|m| m.child.clone());
        cx.storage().set(HolderMeta { mine: self.mine, child: kept });

        let mut inbox = core::mem::take(&mut self.inbox);
        {
            let child = &mut self.child;
            cx.with_durable_child_consuming(
                core::convert::identity,
                &mut inbox,
                CHILD_SLOT,
                |ccx| child.on_cmd(add, ccx),
            );
        }
        for seen in inbox.drain(..) {
            cx.indicate(seen);
        }
        self.inbox = inbox;
    }

    fn on_msg(&mut self, _from: NodeId, _msg: u32, _cx: &mut ProtoCx<'_, Self>) {}
    fn on_timer(&mut self, _: TimerId, _cx: &mut ProtoCx<'_, Self>) {}

    fn on_recovery(&mut self, cx: &mut ProtoCx<'_, Self>) {
        self.mine = cx.storage().get().map(|m| m.mine).unwrap_or(0);
        let mut inbox = core::mem::take(&mut self.inbox);
        {
            let child = &mut self.child;
            cx.with_durable_child_consuming(
                core::convert::identity,
                &mut inbox,
                CHILD_SLOT,
                |ccx| child.on_recovery(ccx),
            );
        }
        inbox.clear();
        self.inbox = inbox;
    }
}

#[test]
fn a_durable_child_writes_through_its_slot() {
    let mut st = MemStore::default();
    let mut p = Holder::default();
    step_in(&mut p, Event::Cmd(3), Time::ZERO, &mut rng(0), &mut st);

    assert_eq!(
        st.get(),
        Some(&HolderMeta { mine: 3, child: Some(KeptMeta { seen: 3 }) }),
        "one record holding both parts"
    );
}

#[test]
fn neither_the_parent_nor_the_child_erases_the_other() {
    // The failure this exists to prevent: two protocols sharing one store, each `set` overwriting
    // the other's record, and nothing saying so until a recovery reads back half of what it wrote.
    let mut st = MemStore::default();
    let mut p = Holder::default();
    for n in 1..=4 {
        step_in(&mut p, Event::Cmd(n), Time::ZERO, &mut rng(0), &mut st);
    }
    assert_eq!(st.get(), Some(&HolderMeta { mine: 10, child: Some(KeptMeta { seen: 10 }) }));
}

#[test]
fn a_child_reads_back_what_it_wrote_and_the_parent_reads_back_its_own() {
    let mut st = MemStore::default();
    step_in(&mut Holder::default(), Event::Cmd(7), Time::ZERO, &mut rng(0), &mut st);

    // A fresh pair, recovering from that record.
    let mut recovered = Holder::default();
    step_in(&mut recovered, Event::Recovery, Time::ZERO, &mut rng(0), &mut st);
    assert_eq!(recovered.mine, 7, "the parent read its own part back");
    assert_eq!(recovered.child.seen, 7, "the child read its own part back");
}

#[test]
fn a_child_whose_slot_is_empty_reads_nothing() {
    // A parent may write before its child ever does, and the child must not read the parent's
    // record as though it were its own.
    let mut st: MemStore<HolderMeta, Infallible> = MemStore::default();
    st.set(HolderMeta { mine: 5, child: None });

    let mut p = Holder::default();
    step_in(&mut p, Event::Recovery, Time::ZERO, &mut rng(0), &mut st);
    assert_eq!(p.mine, 5);
    assert_eq!(p.child.seen, 0, "the child had written nothing and found nothing");
}

#[test]
fn a_child_writing_first_creates_the_parents_record() {
    // `Slot::write` takes an `Option` because the child may be the first thing in the run to
    // write. What it writes has to be a whole parent record, built from the parent's default.
    let mut st: MemStore<HolderMeta, Infallible> = MemStore::default();
    assert!(st.get().is_none());

    let mut child = Kept::default();
    let mut inbox = Vec::new();
    let mut sink: Vec<Effect<u32, u32>> = Vec::new();
    let mut r = rng(0);
    let mut timers = 0;
    let mut quiet = NoNotes;
    let mut cx: Cx<'_, u32, u32, Infallible, HolderMeta, Infallible> =
        Cx::new(&mut sink, Time::ZERO, &mut r, &mut st, &mut timers, &mut quiet);
    cx.with_durable_child_consuming(core::convert::identity, &mut inbox, CHILD_SLOT, |ccx| {
        child.on_cmd(2, ccx)
    });

    assert_eq!(st.get(), Some(&HolderMeta { mine: 0, child: Some(KeptMeta { seen: 2 }) }));
}

#[test]
fn a_durable_childs_effects_are_re_wrapped_like_any_other_childs() {
    // The store is the only thing that changes. Sends still travel out through the mapper and
    // indications are still collected, exactly as `with_child_consuming` does them.
    let mut st = MemStore::default();
    let mut p = Holder::default();
    let fx = step_in(&mut p, Event::Cmd(3), Time::ZERO, &mut rng(0), &mut st);
    assert_eq!(
        fx,
        vec![Effect::Send { to: NodeId::new(9), msg: 3 }, Effect::Indicate(3)],
        "the child's send went out and its indication came back through the parent"
    );
}

// ------------------------------------------------------------ narration

/// A child's decision reaches the run without the parent restating it.
///
/// The point of a note's vocabulary belonging to the run rather than to a layer: composition takes
/// no mapper for one, exactly as it takes none for a timer, and a parent letting a child's note
/// through is not endorsing it — the decision was the child's.
#[test]
fn a_childs_note_passes_through_composition_untouched() {
    #[derive(Debug, PartialEq, Eq)]
    enum Said {
        Child(u32),
        Parent(u32),
    }

    struct Speaker;
    impl Protocol for Speaker {
        type Cmd = u32;
        type Ind = u32;
        type Msg = u32;
        type Scope = Infallible;
        type Note = Said;
        type Meta = Infallible;
        type Entry = Infallible;
        fn on_cmd(&mut self, n: u32, cx: &mut ProtoCx<'_, Self>) {
            cx.note(Said::Child(n));
        }
        fn on_msg(&mut self, _: NodeId, _: u32, _: &mut ProtoCx<'_, Self>) {}
        fn on_timer(&mut self, _: TimerId, _: &mut ProtoCx<'_, Self>) {}
    }

    struct Above {
        child: Speaker,
    }
    impl Protocol for Above {
        type Cmd = u32;
        type Ind = u32;
        type Msg = u32;
        type Scope = Infallible;
        type Note = Said;
        type Meta = Infallible;
        type Entry = Infallible;
        fn on_cmd(&mut self, n: u32, cx: &mut ProtoCx<'_, Self>) {
            cx.note(Said::Parent(n));
            let child = &mut self.child;
            let mut inbox = Vec::new();
            cx.with_child_consuming(core::convert::identity, &mut inbox, |ccx| {
                child.on_cmd(n, ccx)
            });
        }
        fn on_msg(&mut self, _: NodeId, _: u32, _: &mut ProtoCx<'_, Self>) {}
        fn on_timer(&mut self, _: TimerId, _: &mut ProtoCx<'_, Self>) {}
    }

    let mut effects: Vec<Effect<u32, u32>> = Vec::new();
    let mut heard: Vec<Said> = Vec::new();
    let mut r = rng(0);
    let mut none = NoStore;
    let mut ids = 0;
    {
        let mut cx = Cx::new(&mut effects, Time::ZERO, &mut r, &mut none, &mut ids, &mut heard);
        Above { child: Speaker }.on_cmd(9, &mut cx);
    }

    assert_eq!(heard, vec![Said::Parent(9), Said::Child(9)]);
}

/// Narration is output-only, so no behaviour can depend on it.
///
/// A protocol handed a real audience and one handed none must emit the same effects, from the same
/// state, drawing the same values from the generator. This is what makes a run reproducible whether
/// or not anybody watched.
#[test]
fn a_protocol_cannot_tell_whether_anything_is_listening() {
    struct Chatty;
    impl Protocol for Chatty {
        type Cmd = u32;
        type Ind = u32;
        type Msg = u32;
        type Scope = Infallible;
        type Note = u32;
        type Meta = Infallible;
        type Entry = Infallible;
        fn on_cmd(&mut self, n: u32, cx: &mut ProtoCx<'_, Self>) {
            cx.note(n);
            let drawn = rand::RngCore::next_u32(cx.rng());
            cx.note(drawn);
            cx.indicate(drawn);
            cx.send(A, n);
        }
        fn on_msg(&mut self, _: NodeId, _: u32, _: &mut ProtoCx<'_, Self>) {}
        fn on_timer(&mut self, _: TimerId, _: &mut ProtoCx<'_, Self>) {}
    }

    let run = |listening: bool| -> Vec<Effect<u32, u32>> {
        let mut effects = Vec::new();
        let mut heard: Vec<u32> = Vec::new();
        let mut quiet = NoNotes;
        let mut r = rng(7);
        let mut none = NoStore;
        let mut ids = 0;
        {
            let sink: &mut dyn recon_core::NoteSink<u32> =
                if listening { &mut heard } else { &mut quiet };
            let mut cx = Cx::new(&mut effects, Time::ZERO, &mut r, &mut none, &mut ids, sink);
            Chatty.on_cmd(4, &mut cx);
        }
        assert_eq!(heard.is_empty(), !listening);
        effects
    };

    assert_eq!(run(true), run(false));
    assert_eq!(run(true).len(), 2, "and the run being compared is not an empty one");
}

// ---------------------------------------------------------------- the store's write count

#[test]
fn every_write_that_returns_is_counted_once() {
    // Replacements and appends alike: `Counter` does one of each per bump.
    let mut st = MemStore::default();
    let mut p = Counter::default();
    assert_eq!(st.writes(), 0, "nothing written, nothing counted");
    for n in 1..=3 {
        step_in(&mut p, Event::Cmd(n), Time::ZERO, &mut rng(0), &mut st);
    }
    assert_eq!(st.writes(), 6, "one append and one replacement per bump, each counted once");
    assert_eq!(st.len(), 3, "and the count is not the length of the sequence");
}

#[test]
fn a_child_sees_the_parents_count() {
    // One store beneath both, so the child's writes are the parent's and the count it reads is the
    // parent's — a child that kept its own count would say "one" after a run in which the record it
    // lives in had been written a dozen times.
    let mut st: MemStore<HolderMeta, Infallible> = MemStore::default();
    st.set(HolderMeta { mine: 5, child: None });

    let mut child = Kept::default();
    let mut inbox = Vec::new();
    let mut sink: Vec<Effect<u32, u32>> = Vec::new();
    let mut r = rng(0);
    let mut timers = 0;
    let mut quiet = NoNotes;
    let mut cx: Cx<'_, u32, u32, Infallible, HolderMeta, Infallible> =
        Cx::new(&mut sink, Time::ZERO, &mut r, &mut st, &mut timers, &mut quiet);
    cx.with_durable_child_consuming(core::convert::identity, &mut inbox, CHILD_SLOT, |ccx| {
        assert_eq!(ccx.storage().writes(), 1, "the parent's write, seen through the slot");
        child.on_cmd(2, ccx);
        assert_eq!(ccx.storage().writes(), 2, "and the child's own, counted on the same store");
    });
    assert_eq!(st.writes(), 2, "what the parent reads is what the child read");
}

#[test]
fn a_protocol_that_keeps_nothing_reads_zero() {
    // A child handed `NoStore` reads zero whatever its parent has written: the count belongs to a
    // store, and a protocol with no store has no count to report.
    assert_eq!(NoStore.writes(), 0);

    let mut st = MemStore::default();
    step_in(&mut Counter::default(), Event::Cmd(4), Time::ZERO, &mut rng(0), &mut st);
    assert!(st.writes() > 0, "the parent has written, so the zero below is not vacuous");

    let mut sink: Vec<Effect<(), Total>> = Vec::new();
    let mut r = rng(0);
    let mut timers = 0;
    let mut quiet = NoNotes;
    let mut cx: Cx<'_, (), Total, Infallible, Total, u32> =
        Cx::new(&mut sink, Time::ZERO, &mut r, &mut st, &mut timers, &mut quiet);
    cx.with_child(|(): ()| (), |t: Total| t, |ccx| assert_eq!(ccx.storage().writes(), 0));
}

// ---------------------------------------------------------------- compaction

/// Three appends and a record, then a compaction keeping only the even entries.
fn compacted() -> MemStore<u32, u32> {
    let mut st = MemStore::default();
    st.set(1);
    for e in [10, 11, 12] {
        st.append(e);
    }
    st.compact(2, &|e| e % 2 == 0);
    st
}

#[test]
fn a_compaction_hides_what_it_retires_and_keeps_what_survives() {
    let st = compacted();
    assert_eq!(st.read_from(Position::START), vec![&10, &12], "the odd entry is retired");
    assert_eq!(st.read_from(Position(1)), vec![&12], "and survivors keep their positions");
    assert_eq!(st.get(), Some(&2), "the metadata is the compaction's");
    assert_eq!(st.held(), 3, "retired, not deleted: all three are still on disk");
    assert_eq!(st.len(), 2);
}

#[test]
fn appending_after_a_compaction_continues_the_sequence() {
    let mut st = compacted();
    assert_eq!(st.end(), Position(3), "a compaction does not move the end");
    assert_eq!(st.append(13), Position(3), "the next append takes the position it always would");
}

#[test]
fn a_compaction_is_counted_apart() {
    let mut st: MemStore<u32, u32> = MemStore::default();
    st.set(1);
    st.compact(2, &|_| true);
    st.append(3);
    assert_eq!(st.writes(), 2, "a write, a compaction, a write: two writes");
    assert_eq!(st.compactions(), 1, "and one compaction");
}

#[test]
fn a_protocol_cannot_collect() {
    // The interface a protocol sees is `Store`; collection is `MemStore`'s, and only a driver holds
    // one. Asserted by what compiles: every collecting call below is on the concrete store.
    fn through_the_interface(s: &mut dyn Store<u32, u32>) {
        s.compact(3, &|_| false);
    }
    let mut st = compacted();
    through_the_interface(&mut st);
    assert_eq!(st.held(), 3, "compacting through the interface retired, and removed nothing");
    let numbers: Vec<u64> = st.uncollected().collect();
    let removed: u64 = numbers.into_iter().map(|n| st.collect(n)).sum();
    assert_eq!(removed, 3, "the driver's collection is what removes them");
    assert_eq!(st.held(), 0);
}

#[test]
fn collection_removes_exactly_what_was_retired() {
    let mut st = compacted();
    let n = st.uncollected().next().expect("the compaction retired something");
    assert_eq!(st.collect(n), 1);
    assert_eq!(st.held(), 2, "the survivors stay");
    assert_eq!(st.read_from(Position::START), vec![&10, &12]);
    assert_eq!(st.collect(n), 0, "collecting twice removes nothing more");
}

#[test]
fn taking_back_an_uncollected_compaction_restores_what_it_retired() {
    let mut st = compacted();
    let taken = st.truncate(1);
    assert_eq!(taken.compactions, 1);
    assert_eq!(taken.writes, 0);
    assert!(!taken.past_collection);
    assert_eq!(st.get(), Some(&1), "the metadata before the compaction");
    assert_eq!(st.read_from(Position::START), vec![&10, &11, &12], "and every entry");
    assert_eq!((st.writes(), st.compactions()), (4, 0), "the write count is unchanged");
    assert_eq!(st.uncollected().count(), 0, "nothing is left for the driver to collect");
}

#[test]
fn taking_back_a_collected_compaction_reports_reaching_past_it() {
    let mut st = compacted();
    let n = st.uncollected().next().unwrap();
    st.collect(n);
    let taken = st.truncate(1);
    assert!(taken.past_collection, "the retired entry was already gone");
    assert_eq!(st.get(), Some(&1), "the metadata reverts");
    assert_eq!(
        st.read_from(Position::START),
        vec![&10, &12],
        "without the entry: a state this store never held"
    );
}

#[test]
fn truncation_counts_writes_and_compactions_as_records() {
    let mut st = compacted();
    st.append(13);
    let taken = st.truncate(3);
    assert_eq!((taken.writes, taken.compactions), (2, 1), "an append, the compaction, an append");
    assert_eq!(st.read_from(Position::START), vec![&10, &11], "a prefix of what was written");
    assert_eq!(st.end(), Position(2));
}

/// The parent's sequence: its own entries and its child's, in one.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Both {
    Mine(u32),
    Childs(u32),
}

const BOTH: SeqSlot<Both, u32> = SeqSlot {
    wrap: Both::Childs,
    project: |e| match e {
        Both::Childs(c) => Some(c),
        Both::Mine(_) => None,
    },
};

#[test]
fn a_childs_compaction_keeps_the_parents_entries_and_carries_its_metadata() {
    let mut st: MemStore<HolderMeta, Both> = MemStore::default();
    st.set(HolderMeta { mine: 5, child: None });
    st.append(Both::Mine(1));

    let mut inbox: Vec<u32> = Vec::new();
    let mut sink: Vec<Effect<u32, u32>> = Vec::new();
    let mut r = rng(0);
    let mut timers = 0;
    let mut quiet = NoNotes;
    let mut cx: Cx<'_, u32, u32, Infallible, HolderMeta, Both> =
        Cx::new(&mut sink, Time::ZERO, &mut r, &mut st, &mut timers, &mut quiet);
    cx.with_durable_child(core::convert::identity, &mut inbox, CHILD_SLOT, BOTH, |ccx| {
        ccx.storage().append(7);
        ccx.storage().append(8);
        ccx.storage().compact(KeptMeta { seen: 9 }, &|_| false);
        assert!(ccx.storage().read_from(Position::START).is_empty(), "the child's are retired");
    });
    st.append(Both::Mine(2));

    assert_eq!(
        st.read_from(Position::START),
        vec![&Both::Mine(1), &Both::Mine(2)],
        "every parent entry kept, none of the child's"
    );
    assert_eq!(
        st.get(),
        Some(&HolderMeta { mine: 5, child: Some(KeptMeta { seen: 9 }) }),
        "the child's part replaced, the parent's own unchanged"
    );
    assert_eq!(st.compactions(), 1, "one compaction, not two");
}

#[test]
fn a_metadata_only_child_compacts_without_retiring_anything() {
    let mut st: MemStore<HolderMeta, Infallible> = MemStore::default();
    let mut inbox: Vec<u32> = Vec::new();
    let mut sink: Vec<Effect<u32, u32>> = Vec::new();
    let mut r = rng(0);
    let mut timers = 0;
    let mut quiet = NoNotes;
    let mut cx: Cx<'_, u32, u32, Infallible, HolderMeta, Infallible> =
        Cx::new(&mut sink, Time::ZERO, &mut r, &mut st, &mut timers, &mut quiet);
    cx.with_durable_child_consuming(core::convert::identity, &mut inbox, CHILD_SLOT, |ccx| {
        ccx.storage().compact(KeptMeta { seen: 4 }, &|_| false);
    });
    assert_eq!(st.get(), Some(&HolderMeta { mine: 0, child: Some(KeptMeta { seen: 4 }) }));
    assert_eq!((st.writes(), st.compactions()), (0, 1));
}

// ---------------------------------------------------------------- a family of appending children

/// A parent holding one record per member of a family, and something of its own.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct FamilyMeta {
    mine: u32,
    members: std::collections::BTreeMap<u32, KeptMeta>,
}

/// The parent's sequence: its own entries, and each member's under its key.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Family {
    Mine(u32),
    Member { key: u32, entry: u32 },
}

const MEMBER: KeyedSlot<FamilyMeta, KeptMeta, u32> = KeyedSlot {
    read: |p, k| p.members.get(k),
    write: |p, k, c| {
        let mut whole = p.cloned().unwrap_or_default();
        whole.members.insert(*k, c);
        whole
    },
};

const MEMBER_ENTRIES: KeyedSeqSlot<Family, u32, u32> = KeyedSeqSlot {
    wrap: |k, entry| Family::Member { key: *k, entry },
    project: |e, k| match e {
        Family::Member { key, entry } if key == k => Some(entry),
        _ => None,
    },
};

/// Run `f` as the member keyed `key`, over `st`.
fn as_member(
    st: &mut MemStore<FamilyMeta, Family>,
    key: u32,
    f: impl FnOnce(&mut dyn Store<KeptMeta, u32>),
) {
    let mut inbox: Vec<u32> = Vec::new();
    let mut sink: Vec<Effect<u32, u32>> = Vec::new();
    let mut r = rng(0);
    let mut timers = 0;
    let mut quiet = NoNotes;
    let mut cx: Cx<'_, u32, u32, Infallible, FamilyMeta, Family> =
        Cx::new(&mut sink, Time::ZERO, &mut r, st, &mut timers, &mut quiet);
    cx.with_keyed_durable_child(
        core::convert::identity,
        &mut inbox,
        MEMBER,
        MEMBER_ENTRIES,
        key,
        |ccx| f(ccx.storage()),
    );
}

#[test]
fn two_members_of_a_family_read_back_only_their_own_entries() {
    let mut st: MemStore<FamilyMeta, Family> = MemStore::default();
    st.set(FamilyMeta { mine: 7, members: Default::default() });
    st.append(Family::Mine(0));
    as_member(&mut st, 1, |s| {
        s.append(10);
        s.set(KeptMeta { seen: 1 });
    });
    as_member(&mut st, 2, |s| {
        s.append(20);
        s.append(21);
    });
    as_member(&mut st, 1, |s| {
        s.append(11);
        assert_eq!(s.read_from(Position::START), vec![&10, &11], "member 1 sees its own, in order");
        assert_eq!(s.get(), Some(&KeptMeta { seen: 1 }));
    });
    as_member(&mut st, 2, |s| {
        assert_eq!(s.read_from(Position::START), vec![&20, &21], "and member 2 its own");
        assert_eq!(s.read_from(Position(3)), vec![&21], "at the parent's positions");
        assert!(s.get().is_none(), "member 2 wrote no record");
    });
    assert_eq!(st.get().map(|m| m.mine), Some(7), "the parent's own part untouched");
}

#[test]
fn a_members_compaction_retires_only_its_own_entries() {
    let mut st: MemStore<FamilyMeta, Family> = MemStore::default();
    st.set(FamilyMeta { mine: 7, members: Default::default() });
    st.append(Family::Mine(0));
    as_member(&mut st, 1, |s| {
        s.append(10);
        s.append(11);
    });
    as_member(&mut st, 2, |s| {
        s.set(KeptMeta { seen: 2 });
        s.append(20);
    });
    as_member(&mut st, 1, |s| s.compact(KeptMeta { seen: 9 }, &|_| false));

    assert_eq!(
        st.read_from(Position::START),
        vec![&Family::Mine(0), &Family::Member { key: 2, entry: 20 }],
        "the parent's own and the other member's are all still readable"
    );
    let meta = st.get().unwrap();
    assert_eq!(meta.mine, 7);
    assert_eq!(
        meta.members.get(&1),
        Some(&KeptMeta { seen: 9 }),
        "the compacting member's new part"
    );
    assert_eq!(meta.members.get(&2), Some(&KeptMeta { seen: 2 }), "the other's unchanged");
    assert_eq!(st.compactions(), 1, "one compaction");
}
