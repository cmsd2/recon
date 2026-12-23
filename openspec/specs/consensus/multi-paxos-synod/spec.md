# consensus/multi-paxos-synod Specification

## Purpose

The Synod protocol of *Paxos Made Moderately Complex* §2: what ballots, acceptors, scouts and
commanders guarantee about which proposal can be chosen for a slot, and what they deliberately do
not guarantee about progress. The consensus core Multi-Paxos is built on, and the layer beneath the
replica that turns per-slot agreement into a log.

## Requirements

### Requirement: At most one proposal is ever chosen for a slot

Where two processes each learn that a proposal has been chosen for the same slot, those proposals
SHALL be equal. This SHALL hold whatever the schedule, whatever the ballots in flight, and whatever
processes have crashed — it is not conditional on a leader settling, on the network behaving, or on
the failure detector being right.

This is the whole of what the Synod protocol claims, and everything else about the algorithm exists
to keep it. A proposal is chosen when a majority of acceptors have accepted it under one ballot;
what makes two such majorities agree is that they intersect, and that a process taking up a higher
ballot first learns what the previous majority accepted and adopts it as its own proposal.

#### Scenario: Two leaders competing for a slot cannot split it

- **WHEN** two processes each run a ballot for the same slot with different proposals, and both
  ballots reach acceptors
- **THEN** at most one proposal is chosen, and every process that learns of a choice for that slot
  learns the same one

#### Scenario: A later ballot adopts what an earlier majority accepted

- **WHEN** a proposal has been accepted by a majority of acceptors under some ballot, and a process
  subsequently succeeds in taking up a higher ballot
- **THEN** the proposal it makes for that slot is the one already accepted, rather than the one it
  set out to propose

#### Scenario: Safety survives a minority crashing

- **WHEN** a run chooses proposals while fewer than half the acceptors crash
- **THEN** no two processes learn different proposals for any slot

#### Scenario: Running phase one again under the same ballot commands nothing new for a slot

- **WHEN** a leader has sent a proposal for a slot under its ballot, and then runs phase one again
  under that same ballot, and the majority that answers holds a different proposal for the slot
  under a lower ballot but not the leader's own
- **THEN** the leader proposes for that slot, under that ballot, only what it already sent, so no
  two different proposals are ever sent under one ballot for one slot

### Requirement: A chosen proposal is one that some process proposed

Where a process learns that a proposal has been chosen for a slot, some process SHALL have proposed
it. The protocol SHALL NOT invent a proposal, and SHALL NOT choose one for a slot nobody proposed
for.

#### Scenario: Nothing is chosen that was not proposed

- **WHEN** a process learns of a choice for a slot
- **THEN** the proposal it learns was proposed by some process in the run

#### Scenario: A slot nobody proposed for stays empty

- **WHEN** a run proposes for some slots and not others
- **THEN** no choice is ever learned for a slot nobody proposed for

### Requirement: An acceptor's promise is monotonic

An acceptor SHALL take up strictly increasing ballots, and SHALL accept a proposal only under the
ballot it has currently taken up. Having taken up a ballot, it SHALL NOT afterwards accept anything
under a lower one. Taking up MAY happen in the same transition as accepting: an acceptor offered a
proposal under a ballot at least as high as its own takes that ballot up and accepts under it, so a
process that missed a ballot's first phase still answers usefully in its second.

This is what makes the intersection argument work: a majority that has taken up ballot `b` is a
majority that can no longer accept anything below `b`, so a proposal chosen below `b` must already
be visible to whoever holds `b`.

#### Scenario: A stale ballot is refused

- **WHEN** an acceptor that has taken up a ballot receives a request under a lower one
- **THEN** it does not accept it, and reports the ballot it has taken up instead

#### Scenario: The refusal names the ballot that beat it

- **WHEN** a process is refused because a higher ballot exists
- **THEN** it is told which ballot, so that it can take up a higher one rather than retrying the
  same one

#### Scenario: An acceptor that missed phase 1 still counts in phase 2

- **WHEN** an acceptor receives a proposal under a ballot at least as high as the one it holds,
  having never received that ballot's phase 1 request
- **THEN** it takes the ballot up, accepts the proposal under it, and its answer counts toward the
  majority

### Requirement: A decision reaches every process, not only the one that counted the majority

Where a majority of acceptors accept a proposal under one ballot, **every** process SHALL learn that
the proposal is chosen for that slot, rather than only the process whose commander collected the
majority.

This is the source's Figure 6(a) as written — a commander's last act before exiting is to send the
decision to every replica. The previous form of this capability omitted it because there was no
replica to address, and stated the omission; there is one now, and a log above this capability
cannot be built from a decision that only one process ever learns.

A process MAY learn a decision for a slot more than once, because a later ballot can command a slot
that has already been decided, and because a leader answers a re-proposal for a decided slot with
the decision again. Invariant A5 makes the command the same one, so the repetition is safe, and the
layer above SHALL be idempotent rather than this capability suppressing it. Every process does keep
what it has learned decided — the answering requirement below needs it — but suppressing a repeat
with that record would make the layer above's recovery depend on this layer's volatile memory, and
the repetition is anyway inherent in a later ballot re-commanding.

#### Scenario: Every process learns a chosen proposal

- **WHEN** a majority of acceptors accept a proposal under one ballot
- **THEN** every correct process that can be reached learns that the proposal is chosen for that
  slot, including processes running no commander for it

#### Scenario: A repeated decision names the same command

- **WHEN** a process learns a decision for a slot it has already learned one for
- **THEN** the command is the same, and the layer above may discard the repetition

### Requirement: A proposal for a decided slot is answered with the decision

Where a process receives a forwarded proposal for a slot it knows to be decided, it SHALL answer
the asker with the decision for that slot, rather than ignoring the request.

This is the leader-side half of the re-proposal fix, and the half without which the other cannot
work. A decision is broadcast once, by the commander that counted the majority; a process the
broadcast never reached learns of the decision by asking, and re-proposal is how it asks. A leader
that silently ignores a proposal for a known slot leaves the asker re-proposing for ever: no new
commander starts, no decision is re-sent, and nothing else in this capability retransmits a
decision once its commander has exited. The source of the fix is the cross-check paper, which states
it directly: a leader "can then work on deciding for that slot if a decision for it has not been
made; otherwise, it can send back the decision for that slot".

The answer goes to the asker alone — one message, not a fan-out — and it SHALL carry the decided
command as the answerer learned it — from its own commander counting a majority, or from another
process's announcement — and NOT the answerer's own proposal for the slot. The two differ for a
leader that commanded something else for the slot, was preempted, and never adopted again: nothing
rewrites its proposal, the announcement still marks the slot decided, and answering from the
proposal would hand the asker a command that was never chosen.

#### Scenario: The answer is the decision, not the answerer's proposal

- **WHEN** a process commanded one command for a slot, was preempted before any acceptor took it,
  and learned by announcement that a different command was decided for that slot
- **THEN** its answer to a forwarded proposal for that slot carries the decided command

#### Scenario: A re-proposal for a decided slot is answered

- **WHEN** a leader that has learned a slot's decision receives a proposal for that slot
- **THEN** it sends the decision for that slot to the asker, and starts no commander

#### Scenario: A proposal for an undecided known slot is not answered with anything

- **WHEN** a leader receives a proposal for a slot it has proposed but not yet decided
- **THEN** it neither answers with a decision nor starts a second commander, and the attempt
  already in flight is what fills the slot

### Requirement: A leader that cannot act on a proposal forwards it to the one that can

Where a process is asked to propose a command for a slot and is not itself in a position to
command it, it SHALL forward the request to the process the eventual leader detector currently
trusts, rather than holding it until it is trusted itself.

This is §4.4's colocation: a replica hands its proposal to the leader on its own machine, and a
passive leader "monitoring another leader λ′ forwards the proposal to λ′". Without it, a proposal
made at a process the detector never trusts is never acted on at all, so a log above this capability
could only make progress at one of its members.

A forwarded request SHALL NOT be forwarded again. Two processes that disagree about who leads would
otherwise pass one back and forth for as long as they disagree, and the request would occupy the
network rather than waiting. Where the second process also cannot act, the request is dropped and
the layer above is responsible for asking again.

A process that is neither active nor trusted SHALL forward even for a slot it remembered a proposal
for while it was trusted, and SHALL forget what it remembered. A proposal remembered for an adoption
that never came is not a commander, so the one-proposal-per-slot guard — which exists for
commanders — has nothing to protect there; holding to it would drop every later request for that
slot from the process's own replica, and nothing else would ever fill it.

#### Scenario: A yielded leader forwards what it once remembered

- **WHEN** a process remembered a proposal for a slot while trusted, was preempted before adopting,
  is no longer trusted, and is asked to propose for that slot again
- **THEN** it forwards the request to the process the detector now trusts

#### Scenario: A proposal made at a passive process reaches the leader

- **WHEN** a process that is not leading is asked to propose a command for a slot, and the detector
  trusts another process
- **THEN** the request reaches that process, which proposes the command under its own ballot

#### Scenario: A forwarded proposal is not forwarded on

- **WHEN** a forwarded request arrives at a process that also cannot act on it
- **THEN** it is not forwarded again

#### Scenario: A process that is trusted keeps its own proposal

- **WHEN** a process the detector trusts is asked to propose a command
- **THEN** it proposes the command itself and forwards nothing

### Requirement: Progress is conditional on a leader settling, and the module says so

Progress SHALL be claimed only for runs in which the eventual leader detector settles on one correct
process. Where two processes both believe themselves leader, the protocol MAY preempt each ballot
with the next indefinitely and choose nothing, and this SHALL be documented in the module as the
source documents it rather than presented as a defect.

The source is explicit that its Synod protocol "does not guarantee this, even in the absence of any
failure whatsoever", and adds a failure detector in a later section to obtain progress. This
capability composes the eventual leader detector already in this repository instead, which is a
departure and SHALL be stated as one. The condition inherits everything the detector's own condition
rests on, stated at each link rather than collapsed into one claim.

**The delivery of a proposal now rests on the detector too, and this SHALL be stated rather than
left as a consequence.** Because a process that cannot act on a proposal forwards it to the one the
detector trusts, a request handed to a process whose detector names a leader that has crashed or
become unreachable is lost. Nothing in this capability recovers it: the layer above SHALL ask again.
Before colocation, a proposal reached every leader, so an inaccurate detector cost nothing for
delivery; it now costs a request, and the suite SHALL contain a run in which the detector is wrong
and a forwarded proposal is lost.

#### Scenario: A settled leader gets its proposals chosen

- **WHEN** the detector settles on one correct process and proposals are made
- **THEN** each proposed slot eventually has a proposal chosen

#### Scenario: Duelling leaders are permitted to make no progress

- **WHEN** two processes each believe themselves leader and keep preempting one another
- **THEN** the run may choose nothing, and this capability is satisfied

#### Scenario: A leader that loses the detector's trust stops competing

- **WHEN** a process that has been leading is no longer trusted by the detector
- **THEN** it stops starting new ballots, so that the process now trusted can make progress

#### Scenario: A proposal forwarded to a process that has crashed is lost

- **WHEN** the detector names a process that has crashed, and a proposal is forwarded to it
- **THEN** no proposal is chosen for that slot on account of that request, and the layer above must
  ask again for it to be acted on

### Requirement: A process that returns with its state is slow, and one that returns without it stops

Safety SHALL be claimed for runs in which a process may stop and return **with every write its
storage acknowledged**. Such a process is, in the source's words, "not theoretically considered
crashed — it is simply slow for a while", and the capability SHALL treat it so: it resumes as the
same acceptor and the same leader, under the same identity, with nothing it promised or accepted
forgotten.

A process that returns **without** an acknowledged write is the source's other case — "only a
process that suffers a permanent disk failure would be considered crashed" — and this capability
SHALL NOT tolerate it, because it cannot: an accept that was counted toward a majority and is then
forgotten lets a later phase one read the slot as empty at the one acceptor where two majorities
meet, and no rule local to the returning process recovers what was lost. What the capability SHALL do
is detect the case wherever a witness is reachable, stop the process, and propagate the ending of
its storage scope as an indication. The module SHALL state this boundary, why it is where it is, and
that a replaced server rejoins under a new identity through reconfiguration, which is the replica's.

Swapping an identity underneath a fixed configuration remains unsafe for the reason the previous
form of this requirement gave: majorities of two different acceptor sets need not intersect.

#### Scenario: A process that restarts with its state is the same acceptor

- **WHEN** an acceptor promises a ballot, crashes with every write acknowledged, and restarts
- **THEN** it refuses every ballot below the one it promised, exactly as it would had it not crashed

#### Scenario: A process that restarts with its state is the same leader

- **WHEN** a leader takes up a ballot, crashes with every write acknowledged, restarts, and is
  trusted again
- **THEN** every ballot it takes up afterwards is above every ballot it took up before, and no
  acceptor ever holds two different proposals under one ballot and slot

#### Scenario: The module states the boundary and what crosses it

- **WHEN** a reader consults the module's documentation
- **THEN** it says a process returning with its acknowledged writes is slow rather than crashed,
  that one returning without them is outside the model, why the loss of an acknowledged accept
  cannot be recovered locally, and that reconfiguration is the way back under a new identity

#### Scenario: Safety is asserted over runs where crashes are permanent

- **WHEN** the suite injects crashes and never restarts the crashed processes
- **THEN** safety is asserted over the survivors, as before this capability kept anything durably

#### Scenario: Safety is asserted over runs with crashes and recoveries

- **WHEN** the suite injects crashes and restarts processes with their state
- **THEN** agreement is asserted over the whole run, restarted processes included, and a
  non-vacuity half asserts that a restarted process voted again after recovering

### Requirement: Acceptor state is durable before it is visible

An acceptor SHALL write its promise before sending the `p1b` that reveals it, and SHALL write an
accepted pvalue before sending the `p2b` that reveals it. A promise or an accept that a peer can have
seen SHALL therefore be one the acceptor finds again on recovery.

The order is in the handler's own text, not left to a driver: the write returns, and only then is
the effect emitted.

Accepted pvalues SHALL be kept by appending one record per accept rather than by rewriting the
set, so that the cost of an accept does not grow with the width of the window; recovery SHALL
rebuild the per-slot map from the records, latest accept per slot, and SHALL ignore records below
the recovered watermark.

When the collection watermark advances, the acceptor SHALL record the new watermark and retire the
accepts below it in **one compaction**, before discarding anything below it in memory. The
compaction is not a promise: losing it returns the acceptor to the watermark and accepts it held
before, which is a state it can recover from and vote from correctly, because collection discards
state that is unnecessary rather than state a peer depends on. Recovery SHALL therefore accept both
views of the store, the compacted one and the one before it.

The compaction SHALL change nothing in the record but the watermark. Everything else the record
holds (the promise, the round, and what has been seen of each peer's storage) SHALL be carried
across exactly as last written, so that losing the compaction loses the watermark and nothing else.
In particular a peer's storage count seen since the last write SHALL NOT ride in a compaction: it is
the evidence the recovery handshake depends on, and evidence that can be lost is not evidence.

#### Scenario: A compaction carries the rest of the record as last written

- **WHEN** an acceptor has seen a higher storage count from a peer since it last wrote its record,
  and its watermark then advances
- **THEN** the record the compaction writes holds the new watermark and the peer's count as last
  written, not the higher one

#### Scenario: A promise survives a crash between the write and the send

- **WHEN** an acceptor is armed to die inside its next write, receives a `p1a`, and restarts
- **THEN** either it holds the promise and its peers may hold the `p1b`, or it holds no promise and
  no peer holds the `p1b`; never a `p1b` without a promise

#### Scenario: An accept survives a crash between the write and the send

- **WHEN** an acceptor is armed to die inside its next write, receives a `p2a`, and restarts
- **THEN** either it holds the pvalue and its peers may hold the `p2b`, or it holds no pvalue and
  no peer holds the `p2b`; never a `p2b` without a record

#### Scenario: A recovered acceptor answers phase one with what it accepted

- **WHEN** an acceptor accepts a pvalue for a slot, crashes with every write acknowledged, restarts,
  and receives a `p1a` under a higher ballot
- **THEN** its `p1b` carries that pvalue, and a leader whose majority meets the old majority only at
  this acceptor proposes that pvalue's command

#### Scenario: An accept costs one appended record

- **WHEN** an acceptor accepts pvalues for many slots under one ballot
- **THEN** the store's acknowledged-write count rises by one per accept, however wide the window

#### Scenario: A watermark advance is one compaction

- **WHEN** the collection watermark advances past slots this acceptor accepted for
- **THEN** the store's compaction count rises by one, its acknowledged-write count does not rise,
  and a read of the store returns no accept below the new watermark

### Requirement: A leader's ballot round is durable before it is used

A leader SHALL write the round of a ballot before sending the first `p1a` under it, and on recovery
SHALL take up no ballot whose round is at or below the last one written. A ballot that any acceptor
can have seen SHALL therefore never be minted again by the same leader.

Everything else a leader holds — proposals, scouts, commanders, its record of decided slots — is
scoped to the incarnation and is not written. A restarted leader is passive until trusted; what it
was proposing is re-proposed by the layer above, and what it had learned decided is re-learned
through catch-up.

#### Scenario: A recovered leader mints above everything it used before

- **WHEN** a leader takes up several ballots, crashes with every write acknowledged, restarts, and
  is trusted again
- **THEN** the first ballot it takes up afterwards has a round above every round it used before

#### Scenario: Taking up a ballot costs one rewritten record

- **WHEN** a leader takes up a ballot
- **THEN** the store's acknowledged-write count rises by one, and does not rise again as that
  ballot decides entries

### Requirement: A recovered process announces its storage and does not vote until every member has answered

On recovery, and again whenever a session with a member is established, a process SHALL announce
the number of writes its storage has acknowledged. Every member SHALL keep the highest count it has
seen from each peer — always in memory, and in its own durable record whenever it writes that record
for any other reason — and SHALL answer an announcement with the count it holds for the announcer.

A recovered process SHALL NOT answer a `p1a` or a `p2a`, and SHALL NOT take up a ballot, until every
member of the instance's configuration has answered its announcement. Until then it receives and
learns, and answers catch-up requests from what it holds.

The wait is for every member and not a majority because the only witness to a lost write may be a
single leader that holds this process's promise or accept and has not yet completed a majority with
it. A member that never answers keeps the recovered process a learner in that instance; the module
SHALL state that a member gone for good while another recovers costs that recovery its vote until a
reconfiguration removes the member, and that the replica's reconfiguration is the remedy.

#### Scenario: A recovered process with an honest store resumes after one round of answers

- **WHEN** a process restarts with every write acknowledged and every member answers its
  announcement with a count at or below its own
- **THEN** it resumes voting, having answered nothing in between

#### Scenario: A recovered process does not vote before the answers arrive

- **WHEN** a process restarts and a `p2a` reaches it before some member has answered its
  announcement
- **THEN** it does not answer the `p2a`, and answers it once every member has

#### Scenario: A member gone for good keeps a recovered process a learner

- **WHEN** one member has crashed for good and another restarts
- **THEN** the restarted process never votes in that instance, the survivors still decide if they
  are a majority without it, and the module documents this as the stated cost and its remedy

#### Scenario: A member's memory of a peer's count survives its own restart

- **WHEN** a member has seen a count from a peer, then written its own record for any reason, then
  crashed and restarted with its state
- **THEN** the count it answers the peer with is at least the one it had written

### Requirement: A process whose acknowledged writes are missing is detected and stops

When a member answers an announcement with a count higher than the one announced, the announcing
process has lost a write its storage acknowledged. It SHALL stop: it SHALL answer nothing further
under its identity, and SHALL raise an indication that its storage scope has ended. The member that
detected it SHALL raise the same indication naming the peer.

The indication is propagated, not absorbed: nothing in this capability can bridge a storage scope
ending, and a layer above must know that the process it is running on is no longer a member.

Detection is complete only when a witness is reachable before the recovered process votes, which
is what the previous requirement's wait provides. The module SHALL state what the handshake cannot
catch: a witness that has itself lost its memory of the count.

#### Scenario: A truncated store is detected by a witness

- **WHEN** a process accepts a pvalue, its `p2b` is received by a leader, it restarts with that
  write gone from its storage, and it announces its count
- **THEN** the leader answers with the higher count, the process raises the ending of its storage
  scope, and it never votes again under that identity

#### Scenario: An empty store under a known identity is detected

- **WHEN** a process that has promised and accepted restarts with nothing in storage and announces
  a count of zero
- **THEN** every member that has seen it answers with a higher count, and the process stops

#### Scenario: A detected process does not break agreement

- **WHEN** a process restarts with an acknowledged accept gone, in a schedule where a new leader's
  majority meets the old one only at that process
- **THEN** no second proposal is chosen for the slot, because the process never answers the new
  leader's phase one

#### Scenario: Without the wait, the same schedule breaks agreement

- **WHEN** the same schedule is run with the recovered process voting before its announcement is
  answered
- **THEN** two proposals are chosen for one slot, which is what the safety-evidence guard compiles
  this mutation to demonstrate

### Requirement: The cost of durability is an identity

The writes a run makes SHALL be a stated function of what it did: one append per accept, one
rewrite per promise, one per ballot taken up, one per recovery. The compactions it makes SHALL be a
stated function too: one per watermark advance. Both functions SHALL be asserted rather than
described, at two membership sizes.

#### Scenario: A settled run writes exactly what the algorithm needs

- **WHEN** leadership settles and a known number of entries is decided over a run that loses nothing
- **THEN** each process's acknowledged-write count equals the stated function of its role, the
  entries, and the leadership changes, and its compaction count equals the number of times its
  watermark advanced

#### Scenario: An idle run writes nothing

- **WHEN** a run has decided everything proposed and nothing further is proposed
- **THEN** no process's acknowledged-write count or compaction count rises during the idle window

### Requirement: A scope ending is propagated, not absorbed

Where the link beneath reports that a scope it depended on has ended, this capability SHALL raise
that to the layer above rather than absorb it.

Nothing here bridges a session ending. What a process learns of a ballot lives in memory that a
crash takes, and the redundancy this protocol has is the other processes rather than a resend across
an ending. A layer above may need to know that an answer it was waiting for will not arrive.

#### Scenario: A session ending reaches the layer above

- **WHEN** the link reports a session with a peer has ended
- **THEN** this capability raises it, rather than treating the peer as merely slow

### Requirement: The membership is fixed for the instance

The set of acceptors SHALL be fixed when an instance is created, and this capability SHALL NOT add or
remove one. Majorities are counted over that set, and the argument that two majorities intersect is
what makes one proposal per slot hold.

Membership changes by creating a new instance, not by changing one. The replica above creates an
instance per configuration and routes each slot to the instance of the configuration that owns it,
so a slot is only ever decided by one instance and no intersection between two instances' acceptor
sets is needed. The module SHALL state that its membership is the instance's and that changing it
is the replica's, through reconfiguration.

#### Scenario: The acceptor set does not change

- **WHEN** an instance runs, with or without crashes
- **THEN** the set of acceptors majorities are counted over is the one it was created with

#### Scenario: Two instances with different acceptors run side by side

- **WHEN** a process holds instances for two configurations, each deciding its own slots
- **THEN** each counts majorities over its own acceptors, and neither receives a proposal for a slot
  the other owns

### Requirement: The state is bounded, and this is an implementation

The state SHALL NOT grow with the number of slots handled. An acceptor keeps one proposal per slot
between the collection watermark and the frontier; a leader keeps one proposal and one decision
record per slot in the same range; and the report of how far each member has applied is one entry
per member.

Every one of those is bounded by the membership and by how far the frontier is allowed to run ahead
of what has been applied, which the layer above caps. None is bounded by how many slots the run has
handled, which is what `docs/bounded-space.md` requires of an implementation and what the source's §2
does not do — §4 opens by saying "the described protocol is not practical", and §4.1 and §4.2 are its
two reductions. Both are applied.

**The disk is bounded too.** The accepts an acceptor's store physically holds SHALL be those between
the watermark and the frontier, plus those retired by compactions within the collection delay. That
is a bound by a window in time as well as in slots, and the module SHALL say so.

The module SHALL state the bound, and SHALL carry a test that its state does not grow with the slots
handled: run a growing number of slots and require the bound to hold, in memory and on disk. It
SHALL also state what the bound is conditional on — collection needs `f + 1` members reporting, so a
run with too few stalls and grows, which is the source's own caveat rather than a defect, and the
disk's bound needs the process to run long enough after a compaction for its collection.

#### Scenario: The module states its own space bound

- **WHEN** a reader consults the module's documentation
- **THEN** it says the state is bounded, by what, and what the bound is conditional on, for memory
  and for disk separately

#### Scenario: State does not grow with the slots handled

- **WHEN** a run decides many more slots than another, and enough members report their progress
- **THEN** the state held by each process is bounded by the same figure in both, rather than growing
  with the slots decided

#### Scenario: The disk does not grow with the slots handled

- **WHEN** a run decides many more slots than another, enough members report their progress, and
  each run continues past the collection delay
- **THEN** the entries each acceptor's store physically holds are bounded by the same figure in
  both

#### Scenario: The bound is asserted over a run that actually collected

- **WHEN** a test asserts the bound
- **THEN** it also asserts that collection happened, that the watermark advanced, and that the
  store collected retired entries, so that the bound is not satisfied by a run in which nothing was
  ever collected

### Requirement: The cost of a run is an identity, not an upper bound

The messages a run puts on the wire SHALL be a stated function of the membership, the number of
entries decided and the number of leadership changes, and that function SHALL be asserted rather
than described.

Phase one costs one request and one reply per acceptor **per leadership change**; phase two costs
one request and one reply per acceptor **per entry**, and one decision to every other process. Phase
one being amortised across every entry a leader decides is the whole difference between this
capability and one consensus instance per entry, so it SHALL be visible in the assertion rather than
folded into an average over a run.

An upper bound does not discharge this. A capability sending several times what it needs at a
constant rate satisfies both "the send rate does not grow" and any bound loose enough to hold under
retransmission, which is how sending three times too much went unnoticed.

#### Scenario: A settled run costs exactly what the algorithm needs

- **WHEN** leadership settles and a known number of entries is decided over a run that loses nothing
- **THEN** the count of each message kind equals the stated function of the membership, the entries
  and the leadership changes

#### Scenario: Phase one is paid per leadership change and not per entry

- **WHEN** one leader decides many entries
- **THEN** the number of phase-one exchanges is a function of the leadership changes alone, and does
  not grow with the entries decided

### Requirement: Retransmission is timed against the delivery bound and prompted by the scope

A request SHALL NOT be resent before the time in which an answer could have arrived has passed. The
interval at which outstanding work is swept SHALL NOT by itself determine how often a request is
resent.

Retransmitting sooner than an answer can arrive spends messages on a fault that has not happened.
Over a link that does not lose messages within a session, that is most of what a fixed tick does:
the tick was a stubborn link's idiom, where the network may drop anything at any time, and this
capability does not run over one.

Where the link reports that a scope with a peer has been **established**, outstanding requests to
that peer SHALL be resent at once, and only to that peer. A session ending is the only way this
stack loses a message and the establishment that follows is the only moment a resend can succeed, so
it is the event that recovery is owed to. Waiting out a timeout instead makes recovery slower than
the information available, and it is why the timeout may otherwise be generous.

The threshold SHALL exceed one round trip and SHALL remain below the point at which an attempt is
escalated, and the module SHALL state both bounds. An escalation that fires before a retransmission
has been tried restarts a phase for a message that was merely in flight.

#### Scenario: Nothing is resent before an answer could have arrived

- **WHEN** a request is outstanding for less than the time a round trip takes
- **THEN** it is not resent, however often outstanding work is swept

#### Scenario: A session establishment resends what that peer owes

- **WHEN** a scope with a peer ends while a request to it is outstanding, and a scope with that peer
  is then established
- **THEN** the request is resent to that peer at once, and to no other peer

#### Scenario: Recovery from a lost request does not wait out the timeout

- **WHEN** a request is lost at a scope ending and a scope is established again well before the
  retransmission threshold would elapse
- **THEN** the exchange completes without waiting for the threshold

### Requirement: A message a process addresses to itself is not a message

Where this capability would send to the process it is running on, it SHALL invoke the handler
directly rather than putting the message on the wire.

The roles are co-located — one process holds both the acceptor and the leader — so a request from a
leader to its own acceptor is a function call that the wire has no part in. Counting it as a message
overstates what a deployment costs.

It also removes a fault that cannot happen: a message on the wire can be lost when a scope ends, and
a process cannot fail to deliver a message to itself. A run in which one is dropped is exercising
something no deployment can do.

#### Scenario: Nothing a process sends to itself reaches the wire

- **WHEN** a run decides entries and changes leadership
- **THEN** no message in the run is addressed by a process to itself

#### Scenario: A process still acts on what it addresses to itself

- **WHEN** a leader commands a slot and is itself one of the acceptors
- **THEN** its own acceptor takes up the ballot and answers, and its answer counts toward the
  majority exactly as a remote acceptor's would

### Requirement: Leaders and acceptors collect what enough replicas have already applied

Where a process learns that at least `f + 1` of the `2 f + 1` members have applied every decision up
to some slot, it SHALL discard the state it holds for slots below that one: the proposals it holds
as a leader, the pvalues it holds as an acceptor, and its record of which slots are decided.

This is the source's §4.2. The state is unnecessary rather than unavoidable, and the reason is that
discarding it moves the information rather than destroying it: "replicas can learn decisions, and
the application state that results from those decisions, from one another". A slot whose decision
`f + 1` replicas hold is one the consensus layer no longer has to be able to reconstruct.

Members SHALL report how far they have applied on their own schedule, rather than only when they
answer something. A process that is currently answering nothing is exactly the one whose progress
the others most need to hear about, and a report carried on an existing reply would stop when the
work did.

#### Scenario: State below the watermark is discarded

- **WHEN** at least `f + 1` members have applied every decision up to a slot, and have said so
- **THEN** every process discards the proposals, accepted proposals and decision records it holds
  for lower slots

#### Scenario: State is not discarded before enough members have applied it

- **WHEN** fewer than `f + 1` members have reported applying up to a slot
- **THEN** nothing below that slot is discarded

#### Scenario: Collection stalls, correctly, when too few members remain

- **WHEN** `f` of `2 f + 1` members have crashed, leaving fewer than `f + 1` to report
- **THEN** no collection happens, and this is the specified behaviour rather than a failure

### Requirement: An acceptor says how far it has collected, and a leader skips below it

An acceptor SHALL keep the slot below which it has discarded its accepted proposals, and SHALL
report it in its answer to a phase-one request. A leader taking up a ballot SHALL NOT propose for
any slot below the highest such value reported by the acceptors that answered it; it SHALL skip
those slots.

**This is the clause the safety of the collection rests on.** Before collection, an acceptor
reporting nothing for a slot meant nothing had been accepted for it. Afterwards it means one of two
things, and the reported slot is the only thing that tells them apart. The source is explicit that
this is the hazard: "we must prevent other leaders from mistakenly concluding that the acceptors
have not accepted any pvalues for the garbage-collected slots".

A leader that read a collected slot as free would propose a command for a slot already decided, and
could get it chosen — two commands chosen for one slot, which is what this capability's first
requirement forbids.

The **highest** value reported, not the lowest. A slot collected at any acceptor of the answering
majority is a slot whose decision `f + 1` members hold, so it is settled whoever else still holds a
pvalue for it; taking the lowest would be safe and would waste most of the collection.

#### Scenario: A phase-one answer says how far the acceptor has collected

- **WHEN** an acceptor that has discarded state below a slot answers a phase-one request
- **THEN** its answer carries that slot

#### Scenario: A leader does not propose for a collected slot

- **WHEN** a leader takes up a ballot and an acceptor in its majority reports having collected below
  some slot
- **THEN** the leader proposes for no slot below that one, and starts no commander for one

#### Scenario: Agreement holds across a collection

- **WHEN** a proposal is chosen for a slot, every process's state for that slot is later collected,
  and a new leader then takes up a higher ballot
- **THEN** no different proposal is ever chosen for that slot

### Requirement: A lost compaction recovers to a state the acceptor held

An acceptor whose last compaction is taken back by a truncated restart, before its retired accepts
were collected, SHALL recover with the watermark and accepts it held before the compaction, SHALL
pass the recovery handshake with its peers rather than be stopped by it, and SHALL vote again
without breaking agreement.

The same schedule with the collection delay set to zero SHALL be shown to recover into a state the
acceptor never held: the earlier watermark with the accepts above it gone. That is the evidence that
deferral, and not something else, is what makes losing a compaction safe.

#### Scenario: An acceptor whose compaction was lost votes again from its earlier state

- **WHEN** an acceptor's watermark advances, it crashes, and it is restarted with that compaction
  truncated before the collection delay elapses
- **THEN** it recovers holding the accepts below the new watermark again, every member's answer to
  its announcement is at or below its count, it resumes voting, and no slot has two proposals
  chosen

#### Scenario: Without deferral, the same schedule recovers a state never held

- **WHEN** the same schedule runs with the collection delay set to zero
- **THEN** the acceptor recovers with the earlier watermark and without the accepts that watermark
  says it should hold, and the trace records that the truncation reached past a collection

#### Scenario: Recovery after a lost compaction is tested with the other redundancies removed

- **WHEN** the lost-compaction test runs
- **THEN** it crashes the acceptor, drains what is in flight to it, partitions it, and only then
  restarts it, so that what it recovers is shown to come from its own store

### Requirement: The core carries a replica's snapshot without interpreting it

The consensus core SHALL carry a snapshot from the replica on one process to the replica on a named
peer, over the same link as its own messages, and SHALL hand it to the replica there unchanged. The
core SHALL NOT read, retain or retransmit a snapshot: it is the replicas' traffic, colocated on the
core's link as §4.4 colocates proposals, and a core that kept one would hold application state.

A snapshot lost at a session ending SHALL be lost whole. The replica that asked asks again; the core
does not resend.

#### Scenario: A snapshot reaches the named peer's replica

- **WHEN** a replica hands the core a snapshot for a peer, and the session holds
- **THEN** the peer's replica receives that snapshot, and no other process does

#### Scenario: A snapshot lost at a session ending is not resent by the core

- **WHEN** a session ends while a snapshot is in flight on it
- **THEN** the core sends nothing on its own account, and the asking replica's next request is what
  produces another

#### Scenario: A core with no snapshot type carries none

- **WHEN** the core is instantiated without a snapshot type, as the Synod suite does
- **THEN** its wire and behaviour are unchanged
