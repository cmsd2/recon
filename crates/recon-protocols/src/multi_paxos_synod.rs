//! The Synod protocol of Multi-Paxos: ballots, acceptors, scouts, commanders and leaders.
//!
//! **Status: implementation. Space: bounded by membership and by the distance between the
//! collection watermark and the frontier — see the section on it below, and the condition it
//! carries. On disk: the accepts between the watermark and the frontier, plus those retired by
//! compactions within the collection delay, and one rewritten record for the promise, the round,
//! the watermark and what has been seen of each peer's storage.**
//!
//! van Renesse, R. and Altinbuken, D. (2015) 'Paxos Made Moderately Complex', *ACM Computing
//! Surveys*, 47(3), pp. 1–36, §2. Figures 4, 6 and 7 are quoted above the code that implements
//! them. **The edition matters**: the 2011 Cornell technical report of the same title numbers its
//! figures differently and its acceptor differs materially from this one, so a reader checking the
//! code against the page needs to know which page. See `CLAUDE.md`, Reference material.
//!
//! The cross-check is Liu, Y.A., Chand, S. and Stoller, S.D. (2019) 'Moderately Complex Paxos Made
//! Simple', PPDP '19 — the same algorithm specified in DistAlgo with machine-checked TLA+ safety
//! proofs. It reports four liveness violations in this specification **when messages can be lost**,
//! which is this repository's setting rather than a hypothetical one, and one further issue in the
//! acceptor. Three of the four and the acceptor issue are fixed here; each is cited where it
//! departs from the survey's pseudocode.
//!
//! # What it guarantees, and what it does not
//!
//! ```text
//! S1 [always]           At most one proposal is ever chosen for a slot
//! S2 [always]           A chosen proposal is one some process proposed
//! S3 [Ω settles]        Progress — every proposed slot eventually has a proposal chosen
//! ```
//!
//! S1 and S2 hold whatever the schedule, whatever the ballots in flight and whatever has crashed.
//! S3 does not, and the source is blunt about it: §3 opens by observing that duelling leaders can
//! preempt one another for ever and that the Synod protocol guarantees nothing about progress
//! "even in the absence of any failure whatsoever".
//!
//! # Roles, and where each one lives
//!
//! §4.4 says the roles are co-located on one machine in practice, and that is the shape built here:
//! one protocol per process holding **both** the acceptor and the leader. Neither has a vocabulary
//! the other does not, and both send and receive on the same wire, so composing them as children
//! would buy two wrap functions and a message split that carries nothing.
//!
//! Scouts and commanders are the leader's own bookkeeping rather than child protocols, for the
//! question `link.rs` asks of everything: does this thing have a vocabulary of its own? It does
//! not. What a scout is, concretely, is a `waitfor` set and a union of pvalues; what a commander
//! is, is a `waitfor` set and the pvalue it is responsible for. The source models them as threads
//! because it is written in a language where a thread is the cheapest way to say "wait for a
//! majority". Here they are the leader's own `scout` and `commanders` fields, and the mapping
//! from each figure's `for ever / switch receive` arm to where it went is stated above the
//! handler that took it.
//!
//! The source's constraints on their number are in the types rather than in a comment: at most one
//! scout, "and only for its own ballots", is an `Option`; at most one commander per `⟨ballot,
//! slot⟩` (Invariant C1) is a map keyed by slot, cleared when the ballot changes.
//!
//! # Departure: a `p2b` names its slot
//!
//! Figure 4 answers a `p2a` with `⟨p2b, self(), ballot_num⟩` — no slot. It does not need one:
//! the reply goes to the commander thread that sent the request, and the thread's identity is what
//! routes it. Folding commanders into the leader removes that identity, and a leader running
//! commanders for several slots at once cannot tell from `⟨p2b, α, b⟩` which of them answered. So
//! the slot travels in the message.
//!
//! This is the structural decision above paying for itself, and it is the whole of the price: no
//! guarantee changes, because the slot was already determined by the request the reply answers.
//! `⟨p1b, α, b, r⟩` needs no such addition — a leader runs at most one scout, so its ballot routes
//! it.
//!
//! # Departure: a reply naming a ballot *below* the attempt's is stale, and is discarded
//!
//! The same cause, and it is the half that bites. Figures 6(a) and 6(b) branch on `b' = b` and
//! treat everything else as a preemption, which is sound for a thread: a reply to a request the
//! thread did not send cannot reach it, because the thread that sent that request has exited and
//! the reply is addressed to it. A scout that is a *field* has no such address, so a late answer
//! to the **previous** attempt arrives at the current one.
//!
//! Taking the figure literally there is a liveness bug, and it was measured before this guard
//! existed. A leader is preempted, climbs, and starts a scout for the new ballot; the second
//! acceptor's answer to the *old* ballot then arrives, fails `b' = b`, and takes the `else` arm —
//! which discards the running scout and reports a preemption the leader correctly ignores, because
//! the ballot in it is below the one it now holds. The leader is left with no scout, not active,
//! and nothing in the sweep to restart it. It stops for ever, while Ω goes on trusting it.
//!
//! So a reply is classified against the attempt it reaches: **above** its ballot is a preemption,
//! **equal** is an answer, and **below** is an answer to an attempt that has already exited and is
//! discarded. Under Figure 6's own model the third case cannot arise, which is why the figure does
//! not name it.
//!
//! # Departure: the acceptor accepts under `b ≥ ballot_num`, and adopts what it accepts
//!
//! Figure 4 accepts a pvalue only when `b = ballot_num`, and Figure 6(a)'s commander treats any
//! reply naming a different ballot as a preemption. The two compose only because §2.3 asserts that
//! every `p2b` carries `b' ≥ b`, and **that assertion rests on the acceptor having seen phase 1
//! before phase 2** — which the link beneath this module does not guarantee.
//!
//! The case is concrete rather than theoretical. An acceptor's `p1a` dies at a session ending; the
//! scout completes with a majority that excludes it; the retransmitted `p2a` then reaches an
//! acceptor whose `ballot_num` is below `b`. Under the survey's text that acceptor refuses,
//! answers with its own lower ballot, and the commander reads the mismatch as a preemption and
//! exits — while the leader ignores the preemption, because the ballot in it is *below* its own.
//! The slot then has no commander, so the retry sweep no longer covers it, and nothing moves until
//! the phase-two escalation notices a whole timeout later.
//!
//! So the acceptor here takes the 2011 report's condition — `if b ≥ ballot_num then ballot_num :=
//! b; accepted := accepted ∪ {⟨b,s,c⟩}` — which is also the fix Liu et al. give for what they name
//! the useless-replies issue in this acceptor. Every `p2b` then names a ballot at least as high as
//! the request's, the commander's else-arm is a genuine preemption again, and the property §2.3
//! asserts without support holds here by construction.
//!
//! **Safety is unaffected**, and this is the one place to be sure of it. Invariant A1 — an acceptor
//! adopts strictly increasing ballots — still holds: `ballot_num` only ever moves up. A2 becomes
//! "accepts `⟨b,s,c⟩` only where `b = ballot_num` **after** the adoption in the same transition",
//! which is what the argument in §2.4 actually uses: what matters is that an acceptor which has
//! adopted `b` never afterwards accepts below `b`, and adopting on the way in makes that *more*
//! true rather than less. A4 is unaffected because it is enforced by the leader (C1), not the
//! acceptor.
//!
//! # Departure: liveness comes from Ω, not from the source's pinging
//!
//! §3 has a preempted leader monitor the preempting one by pinging it on a regular basis, backing
//! off with an AIMD timeout, and says outright that "this concept is called failure detection".
//! This module composes [`EventualLeaderDetector`] instead and acts on `Trust`: it starts a scout
//! for its next ballot when trusted, and stays passive otherwise. A preemption moves `ballot_num`
//! past the ballot that beat it but starts no scout unless this process is still trusted, which is
//! what stops the duel §3 opens by describing.
//!
//! What differs: Ω names **one** leader, where the source's scheme lets any correct leader win a
//! race and merely makes the loser wait longer each time. Ω is the stronger assumption and the
//! cheaper mechanism, and it is conditional on everything its own chain is conditional on —
//! stated at each link in `docs/conditional-guarantees.md` rather than collapsed into one claim
//! here. What it costs is that a correct process Ω does not trust will not lead however long it
//! waits.
//!
//! # Colocation: the replica is on this machine, so two messages are this layer's
//!
//! §4.4 describes the deployment this module is built for: "each machine that runs a replica also
//! runs a leader… the replica can send a proposal for a particular slot to its local leader, say λ,
//! rather than broadcasting the request to all leaders. If λ is passive, monitoring another leader
//! λ′, it forwards the proposal to λ′. If λ is active, it will start a commander."
//!
//! Taking that shape puts two messages here that a separated deployment would put above, and one of
//! them is on this layer's own figure:
//!
//! - **A commander announces its decision to every process.** Figure 6(a)'s last line,
//!   `∀ρ ∈ replicas : send(ρ, ⟨decision, s, c⟩)`. Every process raises `Ind::Decision`, not only
//!   the one whose commander counted the majority, because a log above cannot be built from a
//!   decision one process holds. The addressees are the processes of the run: colocation makes the
//!   replica set and the acceptor set one here.
//! - **A leader that cannot act on a proposal forwards it** to the process Ω trusts. Not on any
//!   figure — §4.4's sentence above. Without it a proposal made at a process Ω never trusts is
//!   never acted on at all.
//!
//! **What this costs, and it is not free: the delivery of a proposal now rests on the detector.** A
//! proposal goes to one process where it used to reach every leader, so a request handed to a
//! process whose detector names a leader that has crashed is *lost*. Nothing here recovers it — the
//! layer above must ask again, and `multi_paxos_replica`'s re-proposal timeout is what does. Before
//! colocation an inaccurate detector cost nothing for delivery; it now costs a request, and the
//! suite drives that case rather than assuming it away.
//!
//! **A `Propose` that arrived is never forwarded again.** Two processes whose detectors disagree
//! would otherwise pass one back and forth for as long as they disagree. The message carries no hop
//! count and needs none: an arrived proposal is handled locally or dropped, so the path is at most
//! two hops by construction, and the asker's own timeout is what recovers a drop.
//!
//! # Departure: a leader answers a re-proposal for a decided slot
//!
//! The leader-side half of the fourth liveness fix Liu et al. describe, and the half without which
//! the replica's re-proposal is a loop rather than a recovery. A decision is announced **once**, by
//! the commander that counted the majority, which then exits. A process the announcement never
//! reached has no other way back: nothing here retransmits a decision once its commander is gone,
//! the retry sweep walks the `waitfor` sets of *live* commanders, and the session link does not
//! resend across an ending.
//!
//! So a leader keeps the slots it has seen decided, and answers a `Propose` for one with
//! `⟨decision, s, c⟩` sent to the **asker alone** — one message, where the announcement was a
//! fan-out. Liu et al. put it directly: a leader "can then work on deciding for that slot if a
//! decision for it has not been made; otherwise, it can send back the decision for that slot".
//! Without the answer, a re-proposal for a decided slot meets the `∄c'` guard, is dropped, and the
//! asker re-proposes for ever.
//!
//! **The command in the answer comes from the decision, never from `proposals`.** The first draft
//! took it from `proposals[slot]`, arguing that for a decided slot that is the decided command — it
//! was the commanded value in the ballot that decided, and any later adoption's `pmax` writes it
//! back. That argument holds for the leader that decided and for any leader that adopted afterwards,
//! and it is **false** for the third case: a leader that commanded something else for the slot, was
//! preempted, and never adopted again. Nothing rewrites that leader's `proposals`; the announcement
//! of the real decision still marks the slot decided; and a forwarded re-proposal would then be
//! answered with a command that was never chosen, which a replica whose detector names that process
//! would apply. `the_answer_names_the_decided_command_not_the_answerers_own_stale_proposal` is the
//! schedule. So `decided` keeps the command beside the slot, filled from the same two places every
//! process learns a decision — its own commander counting a majority, and another's announcement —
//! and R1 is what makes either source the right one. A consequence worth having: any process that
//! knows the decision can answer, not only the leader that made it.
//!
//! **A leader that has yielded forwards even for a slot it remembered.** The same root, on the
//! liveness side. A trusted process that has not yet adopted remembers a proposal for `adopted` to
//! command; if it is preempted first and Ω has moved on, it yields with the entry still in
//! `proposals`, and the `∄c'` guard would then drop every later proposal its own replica makes for
//! that slot — never forwarded, never commanded by anyone, the one slot nobody else will propose
//! for, and the re-proposal that exists for exactly this wedge defeated by the process's own memory.
//! So the guard applies only where this process can act, and a passive, untrusted process forwards
//! and forgets: what it remembered is dead weight, and anything a majority accepted comes back
//! through `pmax` if it ever leads again.
//! `a_proposal_remembered_by_a_leader_that_then_yields_is_forwarded_when_asked_again` is that
//! schedule.
//!
//! # Departure: three liveness fixes from the cross-check
//!
//! Each is reachable here because this link loses messages, and each is Liu et al.'s.
//!
//! | Where | What is lost | What happens | What this leader does |
//! |---|---|---|---|
//! | Phase 1 | `p1a` | no `p1b` majority and no preemption ever arrives, so the leader waits for ever | restarts phase one after a timeout |
//! | Phase 2 | `p2b` | no decision for that slot, and if it happens at every leader the layer above stalls too | resends `p2a` for that slot once a round trip has passed |
//! | Phase 2 | `preempt` | a majority has moved to a higher ballot, so `p2a` can never reach one — the leader sends for ever and decides nothing | restarts **phase one** after a timeout |
//!
//! The third is the one a naive design gets wrong. Resending `p2a` cannot help once a majority
//! holds a higher ballot; the leader has to go back to phase 1. A single retransmission sweep over
//! unanswered requests recovers from the first two and loops for ever on the third.
//!
//! # Retransmission: how often it is *asked*, and how often it is *done*
//!
//! One timer, at `Timing::retransmit`, runs the sweep. It used to decide both questions, and that
//! was the mistake: every suite here configures `retransmit` at half the simulator's delivery
//! bound, so a request went out again before an answer to it could possibly have arrived. Measured
//! over ten entries at five processes, phase two cost **3.6× what the algorithm needs** — two
//! thirds of it the protocol talking over itself.
//!
//! So the sweep decides how often the question is asked and `resend_after`
//! decides the answer. **`Timing::retransmit` below the delivery bound is not a tuning choice, it
//! is a mistake** — the same shape as `detect_after`'s own note about exceeding the bound by a
//! margin, and with the same remedy: state what the parameter has to exceed. Here the sweep may be
//! as fine as you like, because it is no longer what sets the rate.
//!
//! A tick-driven resend is a **stubborn link's** idiom in the first place — resend because the
//! network may have dropped it — and this module runs over a session link, which drops nothing
//! while a session holds. The only loss is at a session ending, and the establishment that follows
//! is when a resend can succeed. That event is what `resend_to` acts on, which
//! makes the sweep a backstop rather than the mechanism. This is the first module in the repository
//! to act on `SessionEstablished` rather than merely propagate it; `docs/conditional-guarantees.md`
//! records what that obliges.
//!
//! **Both restarts rerun phase one under the same ballot.** For a lost `p1a` the rerun is
//! idempotent: an acceptor that already adopted the ballot answers again, and the scout recollects.
//! For a lost preemption the rerun is how the leader learns what it missed — acceptors that have
//! moved answer `p1b` naming their higher ballot, the scout reports that as a preemption, and only
//! then does `ballot_num` move. Minting a higher ballot on every timeout would discard phase-two
//! work already accepted under the current ballot and learn nothing a rerun does not.
//!
//! **A rerun under the same ballot owes Invariant C1 something the figure never had to state.** In
//! Figure 7 a ballot is adopted once, so its commanders are spawned once, and "at most one commander
//! per ⟨b, s⟩" follows from the code's shape. A rerun adopts the same ballot a second time, and
//! `pmax` over the second majority need not agree with what the first adoption commanded: if no
//! acceptor in it accepted the leader's own `p2a`, and one holds a lower ballot's command for the
//! slot, `pmax` names that command. Sending it would put two commands under one ⟨b, s⟩, and a later
//! leader that hears both, at equal ballots, keeps whichever answer arrived first — so it can choose
//! a second value for a slot already decided. A fully running leader is shielded by its own
//! acceptor, which accepts each of its `p2a` at once and answers its phase one first; a recovering
//! leader, whose acceptor withholds both, is not.
//!
//! So the leader keeps what it has commanded under its current ballot, cleared only when the ballot
//! changes, and an adoption lays that over `pmax`. That is safe because the first adoption under the
//! ballot already made the commanded value the one the ballot may choose, and by C1 anything accepted
//! under the ballot for the slot is that value. The gap was found by writing the proof of agreement
//! out in full, which takes C1 as a hypothesis and could not discharge it on this path; no mutation
//! could have found it, because the clause it needed did not exist to be removed.
//! `a_leader_rerunning_phase_one_under_its_own_ballot_never_commands_a_second_value_for_a_slot` is
//! the schedule, and `synod-rerun-forgets-commanded` the mutation registered against it.
//!
//! The fourth violation is in the replica: if no decision arrives for a slot, every replica stops
//! applying from that slot, `slot_out` stops moving, `WINDOW` fills and the system wedges. Its fix
//! has two halves. The replica re-proposes after a timeout, which is `multi_paxos_replica`'s; and
//! the leader answers a re-proposal for a decided slot, which is this module's and is the departure
//! above.
//!
//! # Space
//!
//! **Bounded, and this is an implementation.** An acceptor keeps one pvalue per slot between the
//! collection watermark and the frontier; a leader keeps one proposal and one decision record over
//! the same range; and what each member last said it had applied is one entry per member. None of
//! them grows with the slots handled, which is what `docs/bounded-space.md` asks of an
//! implementation.
//!
//! **On disk, bounded by a window in time as well as in slots.** Each watermark advance is a
//! compaction that retires the accepts below it, and the driver removes retired records a
//! configured delay later, so the disk holds the accepts between the watermark and the frontier
//! plus those retired within that delay. Before this the disk held every accept the process had
//! ever made: collection discarded them in memory, recovery skipped them, and nothing removed them.
//! The disk's bound carries one more condition than memory's: the process has to run long enough
//! after a compaction for its collection, since a stopped process collects nothing.
//! `the_disk_does_not_grow_with_the_slots_handled` asserts it, over runs that did collect.
//!
//! Both of the source's reductions are applied. §4 opens by saying "the described protocol is not
//! practical" and gives them: **§4.1**, one pvalue per slot rather than one per `⟨ballot, slot⟩`,
//! is the section below; **§4.2**, collecting below a watermark, is the one after it.
//!
//! **The bound is conditional, and the condition is the source's own.** Collection needs `f + 1` of
//! the `2 f + 1` members reporting their progress, so a run in which `f` have crashed collects
//! nothing and grows again — "no garbage collection could be done", as §4.2 puts it. That is
//! specified behaviour rather than a defect, and
//! `collection_stalls_when_too_few_members_remain_to_report` is there so nobody later reads a stall
//! as one.
//!
//! The set of decided slots grows the same way, and the announcement is work per decision rather
//! than per tick: one fan-out when a commander completes, plus one directed answer per re-proposal
//! for a slot already decided. Both are bounded by membership for a given slot and unbounded in
//! slots, which is the same statement as everything else here.
//!
//! What *is* bounded is the retry sweep, and it is worth stating precisely because the obvious
//! claim is wrong. The sweep visits the outstanding `waitfor` sets: each is bounded by membership,
//! but their number is not — it grows with the slots proposed and not yet decided. So the sweep
//! costs membership times the slots in flight. A decision retires its commander and leaves the
//! sweep, so once the work completes the sweep is empty, which is the window
//! `tests/common::assert_send_rate_flat!` measures. Nothing here resends history.
//!
//! # §4.1: an acceptor keeps only the highest-ballot pvalue per slot
//!
//! The first of the source's reductions, applied. §4.1 gives the reason in one sentence:
//!
//! > First, note that although a leader obtains for each slot a set of all accepted pvalues from a
//! > majority of acceptors, it only needs to know if this set is empty or not, and if not, what the
//! > maximum pvalue is. Thus, a large step toward practicality is that acceptors only maintain the
//! > most recently accepted pvalue for each slot (`⊥` if no pvalue has been accepted) and return
//! > only these pvalues in a `p1b` message to the scout. This gives the leader all information
//! > needed to enforce Invariant C2.
//!
//! So `accepted` is keyed by slot, the scout reduces per slot as it collects, and `p1b` carries one
//! entry per slot. What this removes is growth in the number of *ballots* a run has seen; what it
//! leaves is growth in slots, which is §4.2's and not this section's.
//!
//! **The comparison is the leader's, not the acceptor's**, and the sentence quoted above splits it
//! that way: an acceptor keeps "the most recently accepted pvalue", and the leader is what "needs
//! to know … what the maximum pvalue is". An acceptor writes over its record with no comparison,
//! because its own promise has already ordered the writes — a stored pvalue's ballot became
//! `ballot_num` when it was stored, `ballot_num` never falls, and the `b ≥ ballot_num` arm admits
//! nothing below it. The one case where an arriving ballot is not strictly above the stored one is
//! equality, where A4 makes the command the same. A guard there would be a branch nothing can take.
//!
//! The scout is where the maximum is genuinely taken: two acceptors answering one phase one can
//! report different ballots for one slot, and nothing orders their answers. That is `keep_max`, and
//! it is load-bearing — a scout keeping the last arrival instead of the highest would hand `pmax` a
//! command a lower ballot proposed, which is a split slot. **Nothing in the suite caught that**
//! until this change measured it: the property used to be structural, carried by the old
//! `⟨ballot, slot⟩` key's iteration order rather than by any code, and a structural property is one
//! no test has to name. Moving the reduction to collection time made it code, and code gets a test.
//!
//! **Invariant A4 stops being structural, and does not stop being true.** The old key was
//! `⟨ballot, slot⟩`, which made "at most one command per ballot and slot" the map's own property.
//! A4 was never the acceptor's to enforce: Invariant C1 gives it — at most one commander per
//! `⟨ballot, slot⟩` — and the leader is what holds C1. The old key bought a second, redundant
//! enforcement and cost a dimension of growth.
//!
//! ## The record of a choice may be overwritten while the choice stands
//!
//! The paper raises this against its own reduction, and it is worth stating in full because a
//! reader who assumes otherwise would take a correct run for a broken one:
//!
//! > This optimization leads to a worrisome effect. We know that when a majority of acceptors have
//! > accepted the same pvalue `⟨b, s, c⟩`, then proposal `c` is chosen for slot `s`. Consider now
//! > the following scenario. […] Acceptors `α₁` and `α₂` accept `⟨⟨0, λ⟩, 1, c⟩`, and thus proposal
//! > `c` is chosen for slot 1 by ballot `⟨0, λ⟩`. However, leader `λ` crashes before learning this.
//! > Now leader `λ′` gets acceptors `α₂` and `α₃` to adopt ballot `⟨0, λ′⟩`. After determining the
//! > maximum pvalue among the responses, leader `λ′` has to select proposal `c`. Now suppose that
//! > acceptor `α₂` accepts `⟨⟨0, λ′⟩, 1, c⟩`. At this point, there is no majority of acceptors that
//! > store the same most recently accepted pvalue, and in fact no proof that ballot `⟨0, λ⟩` even
//! > chose proposal `c`, as that part of the history has been overwritten.
//!
//! And the answer: "However, the leader of any ballot `b` after `⟨0, λ⟩` can only select
//! `⟨b, 1, c⟩`. This is by Invariant C2 and because acceptors `α₁` and `α₂` both accepted
//! `⟨⟨0, λ⟩, 1, c⟩` and together form a majority."
//!
//! What the reduction discards is **evidence**, not agreement. The fact outlives the record because
//! every later ballot had to read the maximum from a majority, and any two majorities intersect —
//! so the choice is carried forward by a chain of adoptions rather than by anything still stored.
//! `agreement_survives_the_record_of_it_being_overwritten` drives exactly the paper's scenario and
//! asserts the non-vacuity half from acceptor state: no majority still holds the chosen proposal at
//! the instant the assertion is made.
//!
//! One consequence for the suite, and it is why the checker was built the way it was: **a checker
//! reading acceptor state would now be wrong.** `tests/multi_paxos_synod.rs` feeds its checker from
//! the trace — what was sent, what was indicated — so the reduction does not reach it.
//!
//! # §4.2: collecting what enough replicas already hold
//!
//! The second reduction, and what makes this an implementation. §4.2 separates two things, and only
//! the second is this module's:
//!
//! > In our description of Paxos, much information is kept about slots that have already been
//! > decided. Some of this is unavoidable. For example, because commands may be decided in multiple
//! > slots, replicas each maintain a set of all decisions to filter out such duplicates. […] But
//! > some state, and indeed some work that results from having that state, is unnecessary. The
//! > leader maintains state for each slot in which it has a proposal. […] Similarly, even if the
//! > state reduction of Section 4.1 is implemented, each acceptor maintains state for each slot.
//! > However, once at least `f + 1` replicas have learned about the decision of some slot, it is no
//! > longer necessary for leaders and acceptors to maintain this state — replicas can learn
//! > decisions, and the application state that results from those decisions, from one another.
//!
//! So each replica reports its `slot_out` periodically, every process keeps what it was told, and
//! everything below the highest slot `f + 1` members have applied to is discarded: the acceptor's
//! pvalues, the leader's proposals, the record of which slots are decided. The replica's own
//! duplicate filter is the *unavoidable* half and is bounded by a retention window instead — see
//! [`crate::multi_paxos_replica`], which explains why no watermark bounds it.
//!
//! ## The hazard the section names, and the clause that answers it
//!
//! > However, we must prevent other leaders from mistakenly concluding that the acceptors have not
//! > accepted any pvalues for the garbage-collected slots. To achieve this, the state of an
//! > acceptor can be extended with a new variable that contains a slot number: all pvalues lower
//! > than that slot number have been garbage collected. This slot number must be included in `p1b`
//! > messages so that leaders can skip the lower numbered slots.
//!
//! Before collection, an acceptor reporting nothing for a slot meant nothing had been accepted for
//! it. Afterwards it means one of two things, and `collected` is the only thing that tells them
//! apart. A leader that read a collected slot as free would put a second command up for a slot
//! already decided — a split slot, reached from the opposite direction to `synod-ignore-pmax`.
//!
//! **The skip is in two places, and the second is not on the page.** `adopted` drops proposals
//! below the watermark it was told about, which covers what a leader already held; `on_propose`
//! refuses a slot below the watermark, which covers one arriving *afterwards*. Only the first was
//! written at first, and `agreement_holds_across_a_collection` split a slot on the second: the
//! successor adopted cleanly and was then asked for a different command for a collected slot, and
//! commanded it. The page does not need the second clause because there a `propose` comes from a
//! replica whose `slot_in` never falls below its own `slot_out`; nothing in a *port* guarantees
//! that, and a layer that assumes its caller is well behaved is not one.
//!
//! `synod-skip-collected` is the mutation registered against both.
//!
//! ## What collecting costs, and the transfer that pays for it
//!
//! Collecting at `f + 1` means `f` correct replicas may be behind — and everything that could have
//! helped them is precisely what was discarded. This layer no longer holds the decision, and the
//! leader's answer to a re-proposal needs that record. A correct process that missed one decision
//! would be **stranded for ever**, which is what `a_replica_stranded_by_a_collection_catches_up_
//! from_a_peer` drove before the transfer existed: one replica at `slot_out = 1` with the leader
//! holding zero decisions.
//!
//! The section's own justification is the remedy — "replicas can learn decisions […] from one
//! another" — so this layer carries the ask and the answer without holding either. A refused
//! proposal raises [`Ind::Collected`]; the layer above asks with [`Cmd::CatchUp`]; the peer's layer
//! above answers with [`Cmd::Teach`], from *its* decisions, and the answers arrive as the ordinary
//! `⟨decision, s, c⟩` the replica already handles. A replica further behind than the retention
//! window cannot be caught up at all, because nobody holds those decisions any more; that is where
//! a deployment takes a snapshot, which is outside the paper.
//!
//! # §4.3: keeping state on disk, and the boundary that remains
//!
//! > The Paxos protocol can tolerate a minority of its acceptors failing, and all but one of its
//! > replicas failing. If more than that fail, consistency is still guaranteed but liveness will be
//! > violated. For this reason, one may want to keep the state of acceptors and replicas on disk. A
//! > process that suffers from a power failure but can recover from disk is not theoretically
//! > considered crashed — it is simply slow for a while. Only a process that suffers a permanent
//! > disk failure would be considered crashed.
//!
//! So a process that returns **with every write its storage acknowledged** is the same acceptor and
//! the same leader it was, and the model treats it as slow. What is written, and when:
//!
//! | State | Kept as | Written before |
//! |---|---|---|
//! | the promise, `α.ballot_num` | [`Durable::promise`] | the `p1b` that reveals it |
//! | an accepted pvalue | one appended [`Accepted`] record | the `p2b` that reveals it |
//! | the collection watermark | [`Durable::collected`], by a **compaction** that also retires the accepts below it | anything below it is discarded in memory |
//! | the leader's round | [`Durable::round`] | the first `p1a` under it |
//! | what each peer's storage has kept | [`Durable::seen`] | whenever the record is written anyway |
//!
//! Accepts are **appended, not rewritten**. The accepted set is one pvalue per slot across the
//! window, so rewriting it on every `p2b` would cost `WINDOW` pvalues per accept; one record per
//! accept costs one. Recovery folds the records into the per-slot map, latest accept per slot,
//! ignores what is below the recovered watermark, and takes the promise as the higher of the
//! recorded one and the highest ballot any surviving record was accepted under — an accept implies
//! the promise, which is why a `p2a` that also raises `ballot_num` costs one append and not an
//! append and a rewrite.
//!
//! **The watermark is a compaction, and losing it is safe.** A watermark advance records the new
//! watermark and retires every accept below it in one compaction, which the store keeps apart from
//! the acknowledged writes this process announces. The retired accepts stay on disk until the
//! driver collects them a configured delay later, so a disk that loses the compaction within that
//! delay returns the acceptor to the watermark and accepts it held before. That state is safe to
//! vote from: collection discards what is unnecessary, not what a peer depends on, and holding it
//! again costs a leader that heard the higher watermark some skipped work and nothing else. The
//! compaction changes nothing in the record but the watermark. The rest is carried across *as last
//! written*, not from memory, because a peer's storage count seen since the last write is the
//! evidence the recovery handshake depends on, and evidence that can be lost is not evidence.
//! `an_acceptor_whose_compaction_was_lost_votes_again_from_its_earlier_state` is the test, and
//! `without_deferral_the_same_schedule_recovers_a_state_never_held` is what it would be without the
//! delay.
//!
//! Everything else is scoped to the incarnation and says so. Proposals, the scout, the commanders
//! and the decided map are gone after a restart: a restarted leader is passive until Ω trusts it,
//! what it was proposing is proposed again by the layer above, and what it had learned decided is
//! re-learned through the catch-up. `reported` is re-learned from the periodic reports.
//!
//! ## A process that returns without an acknowledged write is outside the model
//!
//! The survey's last sentence stands, and it is worth saying why it has to. An accept whose `p2b`
//! was counted toward a majority and whose record is then gone lets a later phase one read the
//! slot as empty — at the one acceptor where the old majority and the new one meet, if the schedule
//! is unkind — and the new leader proposes freely for a slot already chosen. No rule local to the
//! returning process recovers what was lost, because the only witness may be a leader holding a
//! promise or a vote it has not yet completed a majority with. The rule from *Paxos Made Live* —
//! stay a learner until a complete instance started after recovery — does not close it: an
//! instance can complete with a majority that excludes the returning process while that leader
//! still holds its stale vote, and the schedule that shows it is in the specification.
//!
//! What this module does instead is **detect** the case wherever a witness is reachable, and stop.
//! A store reports how many writes it has acknowledged; a recovered process announces that count
//! to every member ([`SynodMsg::Hello`]), and again whenever a session is established; and the
//! same count rides on every message a process sends about its own state — `p1a` after the round
//! write, `p1b` after the promise, `p2b` after the accept, the periodic report after whatever the
//! replica wrote — so the leader that counted a vote holds the count it was cast under. Every
//! member keeps the highest count it has seen from each peer and answers an announcement with it
//! ([`SynodMsg::HelloAck`]). **A recovered process answers no `p1a` or `p2a` and takes up no ballot
//! until every member has answered.** A member holding a higher count than the one announced has
//! witnessed a write the announcer no longer has: the announcer stops, raises
//! [`Ind::StorageScopeEnded`] naming itself, and acts no further under that identity; the witness
//! raises the same indication naming the peer. This is the storage analogue of a session ending —
//! propagated, never absorbed — and `docs/conditional-guarantees.md` has the scope.
//!
//! The wait is for every member and not a majority because the sole witness may be the one leader
//! outside any majority the recovered process could assemble. **Its cost is stated**: a member gone
//! for good while another recovers keeps the recovering one a learner in this instance, until a
//! reconfiguration removes the member — which is also the way a replaced server rejoins, under a new
//! identity. Swapping an identity underneath a fixed configuration is unsound for the acceptor role,
//! because majorities of two different acceptor sets need not intersect; the source's own answer is
//! §5's Cheap Paxos, which "reconfigures the system replacing the suspected acceptor with a fresh
//! one", decided in a slot like any other command. So the membership here is **fixed for the
//! instance**: changing it is the replica's, which runs one instance per configuration and routes
//! each slot to the instance owning it — see `multi_paxos_replica`'s section on reconfiguration.
//!
//! What the handshake cannot catch, and says so: a witness that has itself lost its memory of the
//! count. `seen` is written only when the record is written for another reason, so a witness that
//! restarted answers with the count it held at its last promise, ballot or watermark write. And a
//! write nobody was told about — a round write followed by a crash before any message left — has no
//! witness at all. Both lags are in the safe direction: a stale count is lower, so it under-detects
//! and never accuses falsely.
//!
//! # The figures
//!
//! ```text
//! process Acceptor()
//!   var ballot_num := ⊥, accepted := ∅;
//!
//!   for ever
//!     switch receive()
//!       case ⟨p1a, λ, b⟩ :
//!         if b > ballot_num then
//!           ballot_num := b;
//!         end if
//!         send(λ, ⟨p1b, self(), ballot_num, accepted⟩);
//!       end case
//!       case ⟨p2a, λ, ⟨b, s, c⟩⟩ :
//!         if b = ballot_num then
//!           accepted := accepted ∪ {⟨b, s, c⟩};
//!         end if
//!         send(λ, ⟨p2b, self(), ballot_num⟩);
//!       end case
//!     end switch
//!   end for
//! end process
//! ```
//! Figure 4. Pseudocode for an acceptor. The `p2a` arm departs — see above.
//!
//! ```text
//! process Commander(λ, acceptors, replicas, ⟨b, s, c⟩)
//!   var waitfor := acceptors;
//!
//!   ∀α ∈ acceptors : send(α, ⟨p2a, self(), ⟨b, s, c⟩⟩);
//!   for ever
//!     switch receive()
//!       case ⟨p2b, α, b'⟩ :
//!         if b' = b then
//!           waitfor := waitfor − {α};
//!           if |waitfor| < |acceptors|/2 then
//!             ∀ρ ∈ replicas :
//!               send(ρ, ⟨decision, s, c⟩);
//!             exit();
//!           end if
//!         else
//!           send(λ, ⟨preempted, b'⟩);
//!           exit();
//!         end if
//!       end case
//!     end switch
//!   end for
//! end process
//!
//! process Scout(λ, acceptors, b)
//!   var waitfor := acceptors, pvalues := ∅;
//!
//!   ∀α ∈ acceptors : send(α, ⟨p1a, self(), b⟩);
//!   for ever
//!     switch receive()
//!       case ⟨p1b, α, b', r⟩ :
//!         if b' = b then
//!           pvalues := pvalues ∪ r;
//!           waitfor := waitfor − {α};
//!           if |waitfor| < |acceptors|/2 then
//!             send(λ, ⟨adopted, b, pvalues⟩);
//!             exit();
//!           end if
//!         else
//!           send(λ, ⟨preempted, b'⟩);
//!           exit();
//!         end if
//!       end case
//!     end switch
//!   end for
//! end process
//! ```
//! Figure 6. (a) a commander, (b) a scout.
//!
//! ```text
//! process Leader(acceptors, replicas)
//!   var ballot_num = (0, self()), active = false, proposals = ∅;
//!
//!   spawn(Scout(self(), acceptors, ballot_num));
//!   for ever
//!     switch receive()
//!       case ⟨propose, s, c⟩ :
//!         if ∄c' : ⟨s, c'⟩ ∈ proposals then
//!           proposals := proposals ∪ {⟨s, c⟩};
//!           if active then
//!             spawn(Commander(self(), acceptors, replicas, ⟨ballot_num, s, c⟩));
//!           end if
//!         end if
//!       end case
//!       case ⟨adopted, ballot_num, pvals⟩ :
//!         proposals := proposals ◁ pmax(pvals);
//!         ∀⟨s, c⟩ ∈ proposals :
//!           spawn(Commander(self(), acceptors, replicas, ⟨ballot_num, s, c⟩));
//!         active := true;
//!       end case
//!       case ⟨preempted, ⟨r', λ'⟩⟩ :
//!         if ⟨r', λ'⟩ > ballot_num then
//!           active := false;
//!           ballot_num := (r' + 1, self());
//!           spawn(Scout(self(), acceptors, ballot_num));
//!         end if
//!       end case
//!     end switch
//!   end for
//! end process
//! ```
//! Figure 7. Pseudocode skeleton for a leader. The `spawn(Scout(…))` calls depart — see above.

use core::marker::PhantomData;
use core::time::Duration;
use recon_core::{Child, NodeId, Position, ProtoCx, Protocol, Time, TimerId};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

use crate::eventual_leader_detector::{self as eld, EventualLeaderDetector};
use crate::link::{Boundary, LinkInd, VolatileLink};

use crate::perfect_failure_detector::Heartbeat;
use crate::session_link::SessionLink;
use crate::{Note, Timing};

/// A slot number. Orthogonal to a ballot number, as Figure 5 has it: one ballot can decide many
/// slots, and one slot may be targeted by many ballots.
pub type Slot = u64;

/// A ballot number: `⟨round, leader⟩`, ordered lexicographically.
///
/// §2.2 makes ballot numbers "lexicographically ordered pairs of an integer and its leader
/// identifier (consequently, leader identifiers need to be totally ordered)". Two consequences the
/// derived ordering gives for free: any two ballots are comparable, and a ballot names its leader,
/// so it is trivial to see who owns one.
///
/// The source's `⊥` is `Option::<Ballot>::None`, whose derived ordering already places it below
/// every `Some` — which is exactly "ordered before any normal ballot number".
///
/// **The round counter is volatile, and its scope is this incarnation.** See the module
/// documentation on the boundary this module does not cross.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Ballot {
    /// The integer half. Increases when this process is preempted.
    pub round: u64,
    /// The leader half, which makes two processes' ballots distinct however far their rounds drift.
    pub leader: NodeId,
}

impl Ballot {
    /// `(0, self())` — Figure 7's initial ballot number.
    pub fn initial(leader: NodeId) -> Self {
        Ballot { round: 0, leader }
    }

    /// `(r' + 1, self())` — the ballot to take up after being preempted by `beat_by`.
    pub fn above(beat_by: Ballot, me: NodeId) -> Self {
        Ballot { round: beat_by.round + 1, leader: me }
    }
}

impl core::fmt::Display for Ballot {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "({},{})", self.round, self.leader)
    }
}

/// `p = ⟨b, s, c⟩` — a ballot number, a slot number and a command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pvalue<C> {
    pub ballot: Ballot,
    pub slot: Slot,
    pub command: C,
}

/// The pvalues held for a set of slots: **one per slot**, the one carrying the highest ballot.
///
/// The book writes a set and unions into it, and this module first held one — a `BTreeMap` keyed by
/// `⟨ballot, slot⟩`, which made Invariant A4 the map's own property. §4.1 is why it no longer does;
/// see `MultiPaxosSynod::accepted`. A4 is unaffected, because it was never the acceptor's to
/// enforce: Invariant C1 — at most one commander per `⟨ballot, slot⟩` — is what gives it, and the
/// leader is what holds C1. What the old key bought was a second, redundant enforcement at the
/// acceptor; what it cost was a whole dimension of growth.
pub type Pvalues<C> = BTreeMap<Slot, (Ballot, C)>;

/// Union `pvalue` into `into`, keeping the higher ballot for the slot.
///
/// **The scout's, and only the scout's.** §4.1 splits the work in two: an acceptor keeps "the most
/// recently accepted pvalue for each slot", and the leader takes the maximum across the majority
/// that answers it. The acceptor needs no comparison — see `MultiPaxosSynod::on_p2a`, where its
/// own promise already makes the latest acceptance the highest. The scout does, because two
/// acceptors can report different ballots for one slot and nothing orders their answers: they
/// arrive as the network delivers them.
///
/// This is where the safety argument's `pmax` really happens, so it is where a mistake is a split
/// slot rather than a tidiness question. `a_scout_keeps_the_highest_ballot_reported_for_a_slot_not
/// _the_last_one_to_arrive` is the test, and it was written because a mutation showed the whole
/// suite green with this reduced to a plain insert.
fn keep_max<C>(into: &mut Pvalues<C>, ballot: Ballot, slot: Slot, command: C) {
    match into.get(&slot) {
        Some((held, _)) if *held >= ballot => {}
        _ => {
            into.insert(slot, (ballot, command));
        }
    }
}

/// What this layer puts on the wire, beneath the link.
///
/// Figures 4 and 6: the acceptor's two requests, its two replies, and the commander's `decision`.
/// `adopted` and `preempted` are not here — each is a thread reporting to the leader that owns it,
/// which is a function call once the thread is a field.
///
/// [`SynodMsg::Propose`] is not on any figure. It is §4.4's colocation: a replica hands its
/// proposal to the leader on its own machine, and a leader that cannot act on it passes it to the
/// one that can. See the module documentation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SynodMsg<C, X = NoCargo> {
    /// `⟨p1a, λ, b⟩` — phase one, from a scout. `writes` is §4.3's: the sender's storage count after
    /// the round write that precedes this message, so a peer holds the count the ballot was minted
    /// under.
    P1a { ballot: Ballot, writes: u64 },
    /// `⟨p1b, α, ballot_num, accepted⟩` — an acceptor's answer, carrying **one pvalue per slot** it
    /// has accepted for rather than everything it has ever accepted. §4.1; see the module
    /// documentation. This message is what grew fastest in the book's version, because it grew with
    /// the ballots the run had seen as well as with the slots. `writes` is the count after the
    /// promise write this answer follows.
    P1b { ballot: Ballot, accepted: Vec<Pvalue<C>>, collected: Slot, writes: u64 },
    /// `⟨p2a, λ, ⟨b, s, c⟩⟩` — phase two, from a commander.
    P2a { pvalue: Pvalue<C> },
    /// `⟨p2b, α, ballot_num⟩`, **plus the slot it answers for**. Figure 4 has no slot, because the
    /// reply goes to a thread whose identity supplies it; a leader holding its commanders as fields
    /// needs it in the message. See the module documentation. `writes` is the count after the
    /// accept this answer follows, so the leader that counts the vote holds the count it was cast
    /// under.
    P2b { ballot: Ballot, slot: Slot, writes: u64 },
    /// `⟨decision, s, c⟩` — Figure 6(a)'s last line, sent by a commander that has counted a
    /// majority, so that every process learns what was chosen rather than only the one that
    /// counted.
    ///
    /// Also the answer to a [`SynodMsg::Propose`] for a slot already decided, sent to the asker
    /// alone. A decision is announced once and its commander then exits, so a process the
    /// announcement never reached has no other way back; asking is the way, and this is the answer.
    Decision { slot: Slot, command: C },
    /// A request for the decisions from `from_slot` onwards, from a process that has fallen behind
    /// and whose consensus layer has collected them. §4.2's replica-to-replica transfer; see
    /// [`Cmd::CatchUp`].
    CatchUp { from_slot: Slot },
    /// `⟨applied, ρ, s⟩` — how far the replica on the sending machine has applied. Not on any
    /// figure; §4.2's periodic update, which is what makes collection possible at all. `writes` is
    /// §4.3's: periodic, so a witness's knowledge of a peer that has sent nothing else lags by at
    /// most one report.
    Applied { slot_out: Slot, writes: u64 },
    /// A proposal for a slot, from a replica on this machine or from a leader that could not act on
    /// it. Not on any figure — §4.4's colocation; see the module documentation.
    ///
    /// **A `Propose` that arrived is never forwarded again.** Two processes whose detectors
    /// disagree would otherwise pass one back and forth for as long as they disagree.
    Propose { slot: Slot, command: C },
    /// "My storage has acknowledged this many writes." Sent to every member on recovery, and to a
    /// peer whenever a session with it is established; the same count rides on every message a
    /// process sends about its own state, so a witness is rarely more than one message behind. Not
    /// on any figure; §4.3's boundary, see the module documentation.
    Hello { writes: u64 },
    /// "This is the highest count I had seen from you before you said that." The answer to a
    /// [`SynodMsg::Hello`]. A recovered process votes only once every member has answered, and one
    /// answer above its own count is a write it has lost.
    HelloAck { seen: u64 },
    /// The replicas' own traffic, carried on this layer's link and never read here: a replica's
    /// snapshot for a peer that has fallen past what any decision retained could fix. §4.4
    /// colocates the replica with this layer, which is why the replica has no link of its own and
    /// why this layer carries it. Sent once, retained nowhere: a session ending loses it whole, and
    /// the replica that asked asks again.
    Cargo(X),
}

/// The cargo type of a core that carries none. Uninhabited, so [`SynodMsg::Cargo`],
/// [`Cmd::Ship`] and [`Ind::Cargo`] cannot be constructed, and a core instantiated without cargo
/// has exactly the wire it had before cargo existed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum NoCargo {}

/// This process's rewritten record — §4.3. See the module documentation for what is written when.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Durable {
    /// `α.ballot_num`, as last written. Recovery takes the higher of this and the highest ballot
    /// among the surviving [`Accepted`] records, since an accept implies the promise.
    pub promise: Option<Ballot>,
    /// The highest round this process has taken up a ballot with, or `None` if it never has. A
    /// recovered leader takes up nothing at or below it.
    pub round: Option<u64>,
    /// §4.2's watermark. Records below it are dead and are ignored on recovery.
    pub collected: Slot,
    /// The highest acknowledged-write count seen from each peer, as of the last time this record
    /// was written. Lags the in-memory copy, in the safe direction.
    pub seen: BTreeMap<NodeId, u64>,
}

/// One accept, appended — §4.3. Recovery folds these into the per-slot map, latest per slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Accepted<C> {
    pub slot: Slot,
    pub ballot: Ballot,
    pub command: C,
}

/// The wire, multiplexing the leader detector and the Synod protocol itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Wire<M> {
    /// The leader detector's heartbeats.
    Detector(Heartbeat),
    /// The Synod protocol's traffic, as the link beneath wraps it.
    Synod(M),
}

/// Requests from the layer above.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd<C, X = NoCargo> {
    /// `⟨propose, s, c⟩` — propose `command` for `slot`.
    Propose { slot: Slot, command: C },
    /// How far the replica on this machine has applied — §4.2's "each replica periodically updates
    /// leaders and acceptors about its `slot out` variable".
    ///
    /// A command rather than a message, because §4.4 puts the replica on this machine: it tells its
    /// own leader and acceptor by a call, and this layer is what tells everybody else's.
    Applied { slot_out: Slot },
    /// Ask a peer that is ahead for the decisions from `from_slot` onwards.
    ///
    /// §4.2's other half: "replicas can learn decisions, and the application state that results
    /// from those decisions, from one another". Once a slot is collected this layer cannot answer
    /// for it, and a replica that missed it has nowhere else to ask.
    CatchUp { from_slot: Slot },
    /// Answer a peer's catch-up with one decision the replica above still holds.
    ///
    /// The decision comes from the *replica's* store, not this layer's: this layer collected it,
    /// which is what provoked the request.
    Teach { to: NodeId, slot: Slot, command: C },
    /// Carry `cargo` to the replica on `to`, unread. See [`SynodMsg::Cargo`].
    Ship { to: NodeId, cargo: X },
}

/// Indications to the layer above.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ind<C, X = NoCargo> {
    /// `send(ρ, ⟨decision, s, c⟩)` — a majority of acceptors accepted this pvalue, so `command` is
    /// chosen for `slot`. Figure 6(a) addresses this to the replicas; there is no replica here, so
    /// it is raised to whatever is above.
    Decision { slot: Slot, command: C },
    /// A proposal was refused because the slot is below this process's collection watermark: it is
    /// decided, `f + 1` members hold the decision, and this layer no longer does.
    ///
    /// **The layer above must catch up from a peer**, which is what [`Cmd::CatchUp`] asks for.
    /// Without it a correct process that missed one decision is stranded for ever, because the only
    /// other way back — a leader answering a re-proposal — needs the record this layer discarded.
    Collected { slot: Slot },
    /// `peer` has fallen behind and wants the decisions from `from_slot` onwards. The layer above
    /// answers with [`Cmd::Teach`] for what it still holds.
    CatchUpWanted { peer: NodeId, from_slot: Slot },
    /// The scope with `peer` ended at `epoch`. **Propagated, not absorbed**: this layer holds no
    /// redundancy that outlives a session — what it knows of a ballot is in memory a crash takes,
    /// and its redundancy is the other processes rather than a resend across an ending. A layer
    /// above may need to know that an answer it was waiting for will not arrive.
    SessionEnded { peer: NodeId, epoch: u64 },
    /// A scope with `peer` is in force at `epoch`.
    SessionEstablished { peer: NodeId, epoch: u64 },
    /// A [`Cmd::CatchUp`] found no member reporting itself ahead of `from_slot`. With no reports
    /// held at all this says nothing; with any, the asker has caught up.
    NobodyAhead { from_slot: Slot },
    /// Every member has answered this process's announcement, and none contradicted it: it votes
    /// again. The layer above may now ask a peer for what it missed.
    Recovered,
    /// `peer`'s storage scope has ended: a member witnessed a write `peer` no longer has. If `peer`
    /// is this process, it has stopped and will act no further under this identity. Propagated,
    /// never absorbed: nothing here can bridge it.
    StorageScopeEnded { peer: NodeId },
    /// The replica on `from` sent this replica `cargo`, carried unread. See [`SynodMsg::Cargo`].
    Cargo { from: NodeId, cargo: X },
}

/// Figure 6(b)'s scout, as a field rather than a thread.
///
/// `var waitfor := acceptors, pvalues := ∅` is the whole of its state. Its `∀α ∈ acceptors :
/// send(α, ⟨p1a, self(), b⟩)` prologue is in [`MultiPaxosSynod::start_scout`]; its `⟨p1b, α, b',
/// r⟩` arm is in [`MultiPaxosSynod::on_p1b`], whose two branches are the figure's `then` and
/// `else`; and `exit()` is the `Option` becoming `None`.
#[derive(Debug)]
struct Scout<C> {
    /// `b` — the ballot this scout is running phase one for.
    ballot: Ballot,
    /// `waitfor` — the acceptors that have not yet answered.
    waitfor: BTreeSet<NodeId>,
    /// `pvalues` — the union of what the answers carried.
    pvalues: Pvalues<C>,
    /// The highest slot any answering acceptor said it had collected below. §4.2: a leader must
    /// "skip the lower numbered slots", or it reads a collected slot as one nothing was accepted
    /// for. The **highest**, because a slot collected at any acceptor of the answering majority is
    /// one whose decision `f + 1` replicas hold.
    collected: Slot,
    /// When phase one began, for the escalation. Not the figure's: the figure waits for ever.
    started: Time,
    /// When its requests last went out, so a resend is timed against the delivery bound rather than
    /// against how often the sweep happens to run. See `resend_after`.
    last_sent: Time,
}

/// Figure 6(a)'s commander, as a field rather than a thread.
///
/// `var waitfor := acceptors`, plus the pvalue it is responsible for, which the figure passes as a
/// constructor argument. Its prologue is in [`MultiPaxosSynod::start_commander`]; its `⟨p2b, α,
/// b'⟩` arm is in [`MultiPaxosSynod::on_p2b`]; `exit()` is removal from the map.
#[derive(Debug)]
struct Commander<C> {
    /// `b` — the ballot this commander is running phase two under.
    ballot: Ballot,
    /// `c` — the command it is trying to get chosen. Held rather than looked up in `proposals`,
    /// because it is the figure's own constructor argument and because a resend needs it.
    command: C,
    /// `waitfor` — the acceptors that have not yet answered.
    waitfor: BTreeSet<NodeId>,
    /// When phase two began for this slot, for the escalation.
    started: Time,
    /// When its requests last went out. See `resend_after`.
    last_sent: Time,
}

/// `pmax(pvalues) ≡ {⟨s, c⟩ | ∃b : ⟨b, s, c⟩ ∈ pvalues ∧ ∀b', c' : ⟨b', s, c'⟩ ∈ pvalues ⇒ b' ≤ b}`
///
/// For each slot, the command of the pvalue with the maximum ballot number. Invariant A4 makes that
/// command unique — there cannot be two different commands for the same ballot and slot — which is
/// why taking one is well defined rather than a choice.
///
/// **After §4.1 this is the identity on the map's commands**, because the collection that built the
/// map already kept only the maximum per slot — see [`keep_max`]. It stays because what it names is
/// the algorithm's step, Figure 7's `proposals := proposals ◁ pmax(pvals)`, and a reader checking
/// the code against the page needs to find it. Where the maximum is now *taken* is the one thing
/// that moved.
fn pmax<C: Clone>(pvalues: &Pvalues<C>) -> BTreeMap<Slot, C> {
    pvalues.iter().map(|(slot, (_, command))| (*slot, command.clone())).collect()
}

/// `|waitfor| < |acceptors|/2` — the figures' majority test.
///
/// Written as a multiplication because the figures' division is over the reals. In Rust
/// `waitfor.len() < acceptors.len() / 2` truncates: with five acceptors it reads `< 2`, which
/// demands four answers rather than three, so a run losing two acceptors would never adopt or
/// decide. Safety would survive that and liveness would not, silently.
fn is_majority(waitfor: usize, acceptors: usize) -> bool {
    waitfor * 2 < acceptors
}

/// The Synod protocol: acceptor and leader in one process, as §4.4 co-locates them.
///
/// `L` is the link beneath, a parameter rather than a fixed type, and it defaults to
/// [`SessionLink`] rather than to the perfect link. That is deliberate: the real-world set's first
/// obligation is running over a session link, and this is the first module here that can meet it
/// before joining rather than after. A boundary is classified and propagated; this layer bridges
/// nothing.
#[derive(Debug)]
pub struct MultiPaxosSynod<
    C: Clone,
    X: Clone = NoCargo,
    L: VolatileLink<SynodMsg<C, X>> = SessionLink<SynodMsg<C, X>>,
> {
    me: NodeId,
    /// The acceptor set, over which majorities are counted. **Fixed for the run** — see the module
    /// documentation on why changing it without deciding the change is unsound.
    acceptors: BTreeSet<NodeId>,

    // ---- the acceptor, Figure 4 ----
    /// `α.ballot_num`, initially `⊥`.
    ballot_num: Option<Ballot>,
    /// The slot below which this acceptor has discarded its pvalues — §4.2's "new variable that
    /// contains a slot number: all pvalues lower than that slot number have been garbage
    /// collected". Travels in every `p1b`, and only ever rises.
    collected: Slot,
    /// How far each member last said it had applied — §4.2's periodic update. One entry per member,
    /// so bounded by membership by construction.
    reported: BTreeMap<NodeId, Slot>,
    /// `α.accepted`, initially `∅` — **one pvalue per slot**, the one carrying the highest ballot.
    ///
    /// §4.1, quoted in the module documentation. The book keeps every pvalue ever accepted; a
    /// leader reads only the maximum per slot, so everything below it is read by nothing. Still
    /// grows with the slots handled, which is why this is still a transcription; what it no longer
    /// grows with is the ballots the run has seen.
    accepted: Pvalues<C>,

    // ---- the leader, Figure 7 ----
    /// `λ.ballot_num`, initially `(0, self())`.
    leader_ballot: Ballot,
    /// `λ.active`.
    active: bool,
    /// `λ.proposals` — at most one entry per slot, which the map makes structural.
    proposals: BTreeMap<Slot, C>,
    /// The scout, if one is running. `Option` rather than a set, because a leader "starts at most
    /// one of these for any ballot `b`, and only for its own ballots".
    scout: Option<Scout<C>>,
    /// The commanders, keyed by slot **within the current ballot** — Invariant C1. Cleared when the
    /// ballot changes, which is what makes the key a slot rather than a `⟨ballot, slot⟩` pair.
    commanders: BTreeMap<Slot, Commander<C>>,
    /// Every command this leader has sent a `p2a` for under its **current** ballot, by slot —
    /// Invariant C1 across a rerun of phase one. Cleared when the ballot changes, as `commanders`
    /// is; unlike `commanders`, kept when the phase-two escalation clears them and reruns phase one
    /// under the same ballot. `adopted` lays it over `pmax`, so a rerun never commands a second
    /// value for a slot this ballot has already commanded. See the module documentation's section
    /// on the escalation.
    commanded: BTreeMap<Slot, C>,
    /// Every decision this process has learned, so that a `Propose` for a decided slot can be
    /// answered with the decision instead of ignored. Not on any figure; see the module
    /// documentation on why the answer is what makes a re-proposal a recovery rather than a loop,
    /// and on why the command lives here rather than being read back out of `proposals`.
    ///
    /// Grows with slots decided. That is the same growth `proposals` already has, so it changes
    /// nothing about this module's stated bound, and §4.2's watermark collects both.
    decided: BTreeMap<Slot, C>,
    /// Whether Ω currently trusts this process. The departure from §3: a leader is passive by
    /// default and competes only while trusted.
    ///
    /// The **identity** rather than a boolean, because §4.4's forward needs to know *who* to hand a
    /// proposal to, not merely that it is not this process. `None` until Ω first speaks.
    trusted: Option<NodeId>,

    // ---- §4.3 ----
    /// The highest round written as taken up — [`Durable::round`], mirrored so that a scout restart
    /// under the same ballot writes nothing.
    round_written: Option<u64>,
    /// The highest acknowledged-write count seen from each peer. Written into the record whenever
    /// the record is written for another reason.
    seen: BTreeMap<NodeId, u64>,
    /// The members that have not yet answered this process's announcement, while it is recovering.
    /// `None` when it is not: a process that votes.
    recovering: Option<BTreeSet<NodeId>>,
    /// A member witnessed a write this process no longer has. It acts no further.
    stopped: bool,

    // ---- retries ----
    /// The periodic sweep's handle. Compared before acting, since an expiry is offered to every
    /// layer and this one composes two children that register their own.
    tick: Option<TimerId>,
    /// How often the sweep runs, and so how often an unanswered request is resent.
    retry: Duration,
    /// How long an attempt may go without adopting, deciding or being preempted before it restarts
    /// phase one. Taken from the detector's own timeout rather than adding a knob: it is already
    /// configured as "long enough that silence means something is wrong", which is exactly the
    /// question being asked.
    escalate_after: Duration,

    omega: Child<EventualLeaderDetector>,
    link: Child<L>,
    _command: PhantomData<fn() -> C>,
    _cargo: PhantomData<fn() -> X>,
}

impl<C: Clone, X: Clone, L: VolatileLink<SynodMsg<C, X>>> MultiPaxosSynod<C, X, L> {
    /// The Synod protocol among `acceptors`, over a link the caller supplies.
    pub fn with_link(
        me: NodeId,
        acceptors: impl IntoIterator<Item = NodeId>,
        timing: Timing,
        link: L,
    ) -> Self {
        let Timing { retransmit, heartbeat, detect_after } = timing;
        let mut acceptors: BTreeSet<NodeId> = acceptors.into_iter().collect();
        acceptors.insert(me);
        MultiPaxosSynod {
            me,
            omega: Child::new(EventualLeaderDetector::new(
                me,
                acceptors.clone(),
                heartbeat,
                detect_after,
            )),
            acceptors,
            ballot_num: None,
            collected: 0,
            reported: BTreeMap::new(),
            accepted: BTreeMap::new(),
            leader_ballot: Ballot::initial(me),
            active: false,
            proposals: BTreeMap::new(),
            scout: None,
            commanders: BTreeMap::new(),
            commanded: BTreeMap::new(),
            decided: BTreeMap::new(),
            trusted: None,
            round_written: None,
            seen: BTreeMap::new(),
            recovering: None,
            stopped: false,
            tick: None,
            retry: retransmit,
            escalate_after: detect_after,
            link: Child::new(link),
            _command: PhantomData,
            _cargo: PhantomData,
        }
    }

    /// `α.ballot_num` — the ballot this process has adopted as an acceptor, or `⊥`.
    pub fn adopted_ballot(&self) -> Option<Ballot> {
        self.ballot_num
    }

    /// `λ.ballot_num` — the ballot this process is leading with.
    pub fn leader_ballot(&self) -> Ballot {
        self.leader_ballot
    }

    /// `λ.active` — whether phase one has completed for the current ballot.
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Whether Ω currently trusts this process.
    pub fn is_trusted(&self) -> bool {
        self.trusted == Some(self.me)
    }

    /// Who Ω currently trusts, if it has spoken.
    pub fn trusted_leader(&self) -> Option<NodeId> {
        self.trusted
    }

    /// The slots this leader has seen decided. Grows with slots decided, exactly as `proposals`
    /// does; §4.2 collects both.
    pub fn decided_count(&self) -> usize {
        self.decided.len()
    }

    /// How many pvalues this acceptor holds — after §4.1, the number of **slots** it has accepted
    /// for, not the number of `⟨ballot, slot⟩` pairs. Grows with the slots handled, which is the
    /// measurement `docs/bounded-space.md` wants for a transcription.
    pub fn accepted_count(&self) -> usize {
        self.accepted.len()
    }

    /// The slots this leader currently has a commander for.
    pub fn commanded_slots(&self) -> impl Iterator<Item = Slot> + '_ {
        self.commanders.keys().copied()
    }

    /// The pvalue this acceptor holds for `slot`, if any — after §4.1, at most one, carrying the
    /// highest ballot it has accepted for that slot.
    pub fn accepted_for(&self, slot: Slot) -> Option<(Ballot, &C)> {
        self.accepted.get(&slot).map(|(ballot, command)| (*ballot, command))
    }

    /// The slot below which this process has discarded its state — §4.2's watermark, as it has
    /// been acted on. Only ever rises.
    pub fn collected_below(&self) -> Slot {
        self.collected
    }

    /// How many members have said how far they have applied. Bounded by membership; the
    /// measurement `docs/bounded-space.md` wants beside the two that are now bounded.
    pub fn reports_held(&self) -> usize {
        self.reported.len()
    }

    /// Whether a scout is running phase one.
    pub fn is_scouting(&self) -> bool {
        self.scout.is_some()
    }

    /// Whether this process is waiting for every member to answer its announcement, during which
    /// it answers no `p1a` or `p2a` and takes up no ballot.
    pub fn is_recovering(&self) -> bool {
        self.recovering.is_some()
    }

    /// Whether a member witnessed a write this process no longer has, after which it acts no
    /// further under this identity.
    pub fn is_stopped(&self) -> bool {
        self.stopped
    }

    /// The highest acknowledged-write count this process has seen from `peer`.
    pub fn seen_of(&self, peer: NodeId) -> u64 {
        self.seen.get(&peer).copied().unwrap_or(0)
    }

    /// Whether this process may **answer as an acceptor** — the vote whose safety a possibly-lost
    /// record threatens. Not while recovering (the record has not been vouched for), and not once
    /// stopped (it has been contradicted).
    ///
    /// Leading is deliberately *not* gated on recovery. A leader adopts phase one from a majority of
    /// *other* acceptors and counts none of its own votes it withholds here, so a leader with an
    /// unvouched — even a silently truncated — record proposes only what an honest majority already
    /// held. That argument needs Invariant C1 across a rerun of phase one under the same ballot:
    /// withholding its own votes is exactly what stops this leader's acceptor from carrying its own
    /// commands into the rerun's majority, and `commanded` is what carries them instead. Gating
    /// leadership too would deadlock a run in which Ω trusts a process that can never
    /// finish recovering, because a member it waits on is gone for good: the stated cost is that
    /// such a process stays a learner, not that the whole cluster stops.
    fn may_answer(&self) -> bool {
        self.recovering.is_none() && !self.stopped
    }

    /// This process's rewritten record, from what it holds now.
    fn record(&self) -> Durable {
        Durable {
            promise: self.ballot_num,
            round: self.round_written,
            collected: self.collected,
            seen: self.seen.clone(),
        }
    }

    /// Write the record. Called only where something in it changed: a promise, a round, a watermark.
    fn store(&mut self, cx: &mut ProtoCx<'_, Self>) {
        let record = self.record();
        cx.storage().set(record);
    }
}

impl<C: Clone, X: Clone> MultiPaxosSynod<C, X, SessionLink<SynodMsg<C, X>>> {
    /// The Synod protocol among `acceptors`, over the session link this module defaults to.
    pub fn new(me: NodeId, acceptors: impl IntoIterator<Item = NodeId>, timing: Timing) -> Self {
        Self::with_link(me, acceptors, timing, SessionLink::new())
    }
}

impl<C, X, L> MultiPaxosSynod<C, X, L>
where
    C: Clone,
    X: Clone,
    L: VolatileLink<SynodMsg<C, X>>,
{
    // ---------------------------------------------------------------- the acceptor, Figure 4

    /// `case ⟨p1a, λ, b⟩ : if b > ballot_num then ballot_num := b; end if;`
    /// `send(λ, ⟨p1b, self(), ballot_num, accepted⟩);`
    ///
    /// The reply carries `ballot_num` **after** any adoption, so a scout whose ballot was refused is
    /// told which ballot beat it rather than merely that one did.
    fn on_p1a(&mut self, from: NodeId, ballot: Ballot, cx: &mut ProtoCx<'_, Self>) {
        if !self.may_answer() {
            // §4.3: a recovered process answers no phase one until every member has answered it, and
            // a stopped one answers nothing again. No effect at all, so it is narrated.
            cx.note(Note::AnswerWithheld { from });
            return;
        }
        if Some(ballot) > self.ballot_num {
            self.ballot_num = Some(ballot);
            // §4.3: the promise is durable before the `p1b` that reveals it. In the handler's own
            // text — the write returns, and only then is the answer sent.
            self.store(cx);
        }
        // Always `Some` here: either it just adopted, or it already held something at least as
        // high, and a real ballot is above `⊥`.
        let held = self.ballot_num.expect("an acceptor answering p1a has adopted something");
        let writes = cx.storage().writes();
        // §4.1: "return only these pvalues in a p1b message to the scout". One per slot, so this
        // message grows with the slots this acceptor has accepted for and not with the ballots the
        // run has seen.
        let accepted = self
            .accepted
            .iter()
            .map(|(slot, (ballot, command))| Pvalue {
                ballot: *ballot,
                slot: *slot,
                command: command.clone(),
            })
            .collect();
        // §4.2: "This slot number must be included in p1b messages so that leaders can skip the
        // lower numbered slots." Without it a leader reads absence as "nothing was accepted", which
        // after collection is one of two possible meanings and the wrong one.
        let collected = self.collected;
        self.transmit(from, SynodMsg::P1b { ballot: held, accepted, collected, writes }, cx);
    }

    /// `case ⟨p2a, λ, ⟨b, s, c⟩⟩ : if b ≥ ballot_num then ballot_num := b; accepted := accepted ∪
    /// {⟨b, s, c⟩}; end if; send(λ, ⟨p2b, self(), ballot_num⟩);`
    ///
    /// **Departed** from Figure 4's `b = ballot_num`, which does not adopt. The module documentation
    /// gives the failure this repairs, the edition the condition comes from, and why A1 and A2
    /// survive it.
    fn on_p2a(&mut self, from: NodeId, pvalue: Pvalue<C>, cx: &mut ProtoCx<'_, Self>) {
        if !self.may_answer() {
            cx.note(Note::AnswerWithheld { from });
            return;
        }
        let Pvalue { ballot, slot, command } = pvalue;
        // `synod-accept-below-promise` is a mutation the safety-evidence guard compiles: an
        // acceptor that accepts under a ballot it has already superseded, and answers as though it
        // had not. It breaks A2 and nothing else, so a suite that stays green under it is not
        // reading agreement. See `scripts/check-safety-tests.sh`.
        let sabotaged = cfg!(feature = "synod-accept-below-promise");
        let admissible = sabotaged || Some(ballot) >= self.ballot_num;
        if admissible {
            // Still monotonic even under the mutation: A1 is a separate claim and stays true, so
            // exactly one invariant is removed at a time.
            self.ballot_num = Some(self.ballot_num.map_or(ballot, |held| held.max(ballot)));
            // §4.1: "acceptors only maintain the most recently accepted pvalue for each slot".
            // The latest acceptance, written over whatever was there — and no comparison, because
            // the promise has already made the latest the highest. Any stored pvalue's ballot
            // became `ballot_num` when it was stored and `ballot_num` never falls, so
            // `stored ≤ ballot_num ≤ b` for every `b` this arm admits. The one case where `stored`
            // is not strictly below `b` is `stored = ballot_num = b`, and A4 makes that the same
            // command. A guard here would be a branch nothing can take; the comparison that does
            // the work is the leader's, in `keep_max`.
            self.accepted.insert(slot, (ballot, command.clone()));
            // §4.3: the accept is durable before the `p2b` that reveals it — one appended record,
            // not a rewrite of the window. The ballot in it is what lets recovery derive the
            // promise this arm may just have raised, so the adoption costs no second write.
            cx.storage().append(Accepted { slot, ballot, command });
        }
        let held = if sabotaged {
            ballot
        } else {
            self.ballot_num.expect("an acceptor answering p2a has adopted something")
        };
        let writes = cx.storage().writes();
        self.transmit(from, SynodMsg::P2b { ballot: held, slot, writes }, cx);
    }

    // ---------------------------------------------------------------- the scout, Figure 6(b)

    /// `∀α ∈ acceptors : send(α, ⟨p1a, self(), b⟩)`, and the state the figure's `var` line declares.
    ///
    /// Called for a new ballot and again to restart phase one under the same one. Restarting
    /// discards a partial `waitfor` and `pvalues` deliberately: an acceptor that already answered
    /// answers again, and re-collecting from scratch is what makes the restart idempotent.
    fn start_scout(&mut self, ballot: Ballot, cx: &mut ProtoCx<'_, Self>) {
        if Some(ballot.round) > self.round_written {
            // §4.3: the round is durable before the first `p1a` under it, so a recovered leader
            // never mints a ballot any acceptor can have seen. A restart of phase one under the
            // same ballot passes this by and writes nothing.
            self.round_written = Some(ballot.round);
            self.store(cx);
        }
        self.scout = Some(Scout {
            ballot,
            waitfor: self.acceptors.clone(),
            pvalues: BTreeMap::new(),
            collected: 0,
            started: cx.now(),
            last_sent: cx.now(),
        });
        let writes = cx.storage().writes();
        for a in self.acceptors.clone() {
            self.transmit(a, SynodMsg::P1a { ballot, writes }, cx);
        }
    }

    /// `case ⟨p1b, α, b', r⟩` — the figure's `then` branch collects, and its `else` reports a
    /// preemption to the leader. Both are here, because the leader is this same object.
    fn on_p1b(
        &mut self,
        from: NodeId,
        ballot: Ballot,
        accepted: Vec<Pvalue<C>>,
        collected: Slot,
        cx: &mut ProtoCx<'_, Self>,
    ) {
        let Some(scout) = self.scout.as_mut() else { return };
        if ballot < scout.ballot {
            // A late answer to a scout that has already exited. Figure 6(b) never sees one: the
            // reply is addressed to a thread that no longer exists. See the module's departure on
            // what a scout being a field costs.
            return;
        }
        if ballot != scout.ballot {
            // `else send(λ, ⟨preempted, b'⟩); exit();`
            self.scout = None;
            self.preempted(ballot, cx);
            return;
        }
        // `pvalues := pvalues ∪ r; waitfor := waitfor − {α};`
        //
        // The union reduces per slot as it collects, for the same reason §4.1 gives the acceptor: a
        // majority's answers still hold one ballot each for a slot, and keeping them all would put
        // the growth §4.1 took off the acceptor straight back onto the leader.
        for Pvalue { ballot, slot, command } in accepted {
            keep_max(&mut scout.pvalues, ballot, slot, command);
        }
        scout.collected = scout.collected.max(collected);
        scout.waitfor.remove(&from);
        if is_majority(scout.waitfor.len(), self.acceptors.len()) {
            // `send(λ, ⟨adopted, b, pvalues⟩); exit();`
            let scout = self.scout.take().expect("borrowed above");
            self.adopted(scout.ballot, scout.pvalues, scout.collected, cx);
        }
    }

    // ---------------------------------------------------------------- the commander, Figure 6(a)

    /// `∀α ∈ acceptors : send(α, ⟨p2a, self(), ⟨b, s, c⟩⟩)`, and the figure's `var` line.
    fn start_commander(&mut self, slot: Slot, command: C, cx: &mut ProtoCx<'_, Self>) {
        let ballot = self.leader_ballot;
        // Invariant C1: at most one command for ⟨b, s⟩. The map key enforces it among live
        // commanders, the ballot changing clears the map, and `commanded` carries it across the
        // escalation, which clears the commanders without changing the ballot.
        self.commanded.insert(slot, command.clone());
        self.commanders.insert(
            slot,
            Commander {
                ballot,
                command: command.clone(),
                waitfor: self.acceptors.clone(),
                started: cx.now(),
                last_sent: cx.now(),
            },
        );
        for a in self.acceptors.clone() {
            let pvalue = Pvalue { ballot, slot, command: command.clone() };
            self.transmit(a, SynodMsg::P2a { pvalue }, cx);
        }
    }

    /// `case ⟨p2b, α, b'⟩` — collect toward a majority, or report the preemption.
    ///
    /// The slot comes from the message rather than from the thread's identity; see the module
    /// documentation.
    fn on_p2b(&mut self, from: NodeId, ballot: Ballot, slot: Slot, cx: &mut ProtoCx<'_, Self>) {
        let Some(commander) = self.commanders.get_mut(&slot) else { return };
        if ballot < commander.ballot {
            // A late answer to a commander that has already exited — see `on_p1b`.
            return;
        }
        if ballot != commander.ballot {
            // `else send(λ, ⟨preempted, b'⟩); exit();`
            self.commanders.remove(&slot);
            self.preempted(ballot, cx);
            return;
        }
        commander.waitfor.remove(&from);
        if is_majority(commander.waitfor.len(), self.acceptors.len()) {
            // `∀ρ ∈ replicas : send(ρ, ⟨decision, s, c⟩); exit();`
            let commander = self.commanders.remove(&slot).expect("borrowed above");
            self.decide(slot, commander.command, cx);
        }
    }

    /// `∀ρ ∈ replicas : send(ρ, ⟨decision, s, c⟩)`, and the same thing raised here.
    ///
    /// Every process learns what was chosen, not only the one whose commander counted the
    /// majority — which is what a log above this layer needs and what Figure 6(a) says. The
    /// addressees are the processes of the run: §4.4 colocates a replica with every acceptor, so
    /// the two sets are one here.
    fn decide(&mut self, slot: Slot, command: C, cx: &mut ProtoCx<'_, Self>) {
        self.decided.insert(slot, command.clone());
        for peer in self.acceptors.clone() {
            if peer != self.me {
                let command = command.clone();
                self.transmit(peer, SynodMsg::Decision { slot, command }, cx);
            }
        }
        cx.indicate(Ind::Decision { slot, command });
    }

    /// `case ⟨decision, s, c⟩` at a process that did not decide it — the receiving half of the line
    /// above, and the answer to a re-proposal for a slot already decided.
    ///
    /// Raised again if it arrives again: a later ballot can re-command a decided slot, and an
    /// answer repeats one deliberately. Invariant A5 makes the command the same — the test is
    /// `a_slot_decided_twice_is_announced_twice_and_names_one_command` — so **the layer above must
    /// be idempotent per slot**, and it is `multi_paxos_replica`'s `decisions` that makes it so.
    ///
    /// Suppressing the repeat here instead is not free, and the cost is worse than the duplicate.
    /// It needs a set of already-announced slots at every *receiving* process, where `decided` is
    /// kept only by leaders, and it grows the same unbounded way. Worse, it would make the recovery
    /// above depend on this layer's memory: a replica re-proposes for a slot it has not applied,
    /// and the leader's answer is a repeat by construction, so a receiver that dropped repeats
    /// would drop the very message that unwedges it. This layer's set is volatile and the replica's
    /// is what the log is built from; only one of them can decide what "already delivered" means,
    /// and it is not this one.
    /// **A commander still running for the slot is left running**, deliberately. Cancelling it is
    /// safe — Invariant A5 makes its command the decided one — and saves the `p2a` it resends until
    /// its ballot ends. It was written that way first, and `scripts/check-safety-tests.sh` caught
    /// what it costs: two of the six tests registered against `synod-ignore-pmax` stopped going
    /// red, because a second decision under a later ballot is precisely what the cancellation
    /// suppresses. Under the correct clause there is no second decision to suppress; under the
    /// mutation there is, and it is the evidence. Silencing a contradiction is not the same as not
    /// having one.
    fn on_decision(&mut self, slot: Slot, command: C, cx: &mut ProtoCx<'_, Self>) {
        // A union, as the page has it: R1 makes a second arrival the same command, so the first
        // one stays.
        self.decided.entry(slot).or_insert_with(|| command.clone());
        cx.indicate(Ind::Decision { slot, command });
    }

    // ---------------------------------------------------------------- the leader, Figure 7

    /// `case ⟨adopted, ballot_num, pvals⟩`.
    ///
    /// `proposals := proposals ◁ pmax(pvals)` — the update operator replaces this leader's proposal
    /// for a slot with the highest-ballot pvalue any acceptor in the majority reported, and keeps
    /// this leader's own proposal for a slot nobody reported. **This is the step the whole safety
    /// argument rests on**: a proposal already accepted by a majority under a lower ballot is what
    /// the new leader proposes, whatever it set out to propose.
    fn adopted(
        &mut self,
        ballot: Ballot,
        pvalues: Pvalues<C>,
        collected: Slot,
        cx: &mut ProtoCx<'_, Self>,
    ) {
        // "If an `adopted` message arrives for an old ballot number, it is ignored."
        if ballot != self.leader_ballot {
            return;
        }
        // `synod-ignore-pmax` is the guard's other mutation: a leader that proposes what it set
        // out to propose rather than what the majority already accepted. It removes the one step
        // the safety argument rests on and leaves everything else working.
        if !cfg!(feature = "synod-ignore-pmax") {
            for (slot, command) in pmax(&pvalues) {
                self.proposals.insert(slot, command);
            }
        }
        // Invariant C1 across a rerun. An adoption under a ballot this leader has already commanded
        // under — the phase-two escalation reruns phase one without changing the ballot — must not
        // replace what it already sent: an acceptor outside the new majority may hold it, and pmax
        // over a majority that missed it can name a lower ballot's command. The first adoption under
        // this ballot already made the commanded value the safe one for it, and by C1 anything
        // accepted under this ballot for the slot is that value. So what was commanded wins.
        //
        // `synod-rerun-forgets-commanded` is the mutation the safety guard compiles against this.
        if !cfg!(feature = "synod-rerun-forgets-commanded") {
            for (slot, command) in &self.commanded {
                self.proposals.insert(*slot, command.clone());
            }
        }
        self.active = true;
        // §4.2: "This slot number must be included in `p1b` messages so that leaders can skip the
        // lower numbered slots." **This is the clause the collection's safety rests on.** An
        // acceptor that reports nothing for a slot below `collected` has not told us the slot is
        // free — it has told us it no longer remembers, and `f + 1` replicas do. Proposing there
        // would put a second command up for a slot already decided.
        //
        // `synod-skip-collected` is the mutation the safety guard compiles against this line.
        if !cfg!(feature = "synod-skip-collected") {
            self.proposals.retain(|slot, _| *slot >= collected);
            self.commanded.retain(|slot, _| *slot >= collected);
            if collected > self.collected {
                self.collected = collected;
                self.store(cx);
            }
        }
        // `∀⟨s, c⟩ ∈ proposals : spawn(Commander(…))`
        for (slot, command) in self.proposals.clone() {
            self.start_commander(slot, command, cx);
        }
    }

    /// `case ⟨preempted, ⟨r', λ'⟩⟩ : if ⟨r', λ'⟩ > ballot_num then active := false; ballot_num :=
    /// (r' + 1, self()); spawn(Scout(…)); end if;`
    ///
    /// **Departed** in one clause: the scout starts only if Ω still trusts this process. Figure 7
    /// starts one unconditionally, which is the duel §3 opens by describing.
    fn preempted(&mut self, beat_by: Ballot, cx: &mut ProtoCx<'_, Self>) {
        if beat_by <= self.leader_ballot {
            return;
        }
        self.active = false;
        self.leader_ballot = Ballot::above(beat_by, self.me);
        // The ballot changed, so every commander was running under the old one. C1 keys on the
        // ballot; the map keys on the slot, and this is what keeps the two in step.
        self.commanders.clear();
        self.commanded.clear();
        self.scout = None;
        if self.is_trusted() && !self.stopped {
            let ballot = self.leader_ballot;
            self.start_scout(ballot, cx);
        } else {
            // Nothing whatever reaches the trace from here: a leader that stops competing sends no
            // message, sets no timer and raises no indication. That is the shape of silence this
            // repository narrates.
            cx.note(Note::LeadershipYielded { to: beat_by.leader, round: beat_by.round });
        }
    }

    /// `upon event ⟨ Ω, Trust | p ⟩` — the departure §3 is replaced by.
    ///
    /// Figure 7 spawns a scout for its initial ballot at startup, unconditionally. Here a process
    /// scouts when trusted and stays passive otherwise, so a process Ω does not trust starts no
    /// ballot and the duel does not begin.
    fn on_trust(&mut self, leader: NodeId, cx: &mut ProtoCx<'_, Self>) {
        self.trusted = Some(leader);
        self.maybe_scout(cx);
    }

    /// Scout for the current ballot if this process is trusted, allowed to act, and not already
    /// leading — the standing condition `on_trust` and the end of recovery both re-evaluate.
    fn maybe_scout(&mut self, cx: &mut ProtoCx<'_, Self>) {
        if self.is_trusted() && !self.stopped && self.scout.is_none() && !self.active {
            let ballot = self.leader_ballot;
            self.start_scout(ballot, cx);
        }
    }

    /// `case ⟨propose, s, c⟩ : if ∄c' : ⟨s, c'⟩ ∈ proposals then …`
    fn on_propose(
        &mut self,
        from: Option<NodeId>,
        slot: Slot,
        command: C,
        cx: &mut ProtoCx<'_, Self>,
    ) {
        // The answer, and the reason the asker's re-proposal is a recovery rather than a loop: a
        // decision is announced once and its commander then exits, so a process the announcement
        // never reached has no other way back. To the asker alone, where the announcement was a
        // fan-out. Liu et al.: a leader "can then work on deciding for that slot if a decision for
        // it has not been made; otherwise, it can send back the decision for that slot".
        //
        // From `decided`, never from `proposals`: the module documentation has the schedule in
        // which the two differ. Any process that knows the decision may answer.
        if let Some(asker) = from
            && let Some(decided) = self.decided.get(&slot).cloned()
        {
            self.transmit(asker, SynodMsg::Decision { slot, command: decided }, cx);
            return;
        }
        // §4.2's skip, and it has to be here as well as in `adopted`. Filtering at adoption covers
        // the proposals a leader *already held*; it does nothing about one arriving afterwards, and
        // an active leader would command it. `agreement_holds_across_a_collection` split a slot on
        // exactly that: everything for slots 1–4 was collected everywhere, the successor adopted
        // cleanly, and was then asked for a different command for slot 1 — and commanded it.
        //
        // A slot below the watermark is decided and `f + 1` replicas hold the decision. There is
        // nothing to propose for and nothing this layer could safely put there.
        if !cfg!(feature = "synod-skip-collected") && slot < self.collected {
            cx.note(Note::ProposalIgnored { slot });
            // And say so, rather than dropping it silently. The asker is a replica that missed a
            // decision this layer has collected, and the only thing that can help it now is a peer.
            cx.indicate(Ind::Collected { slot });
            return;
        }
        // §4.4: "If λ is active, it will start a commander." An adopted ballot stands until
        // something preempts it, so an active leader commands even where Ω has moved on — standing
        // down means starting no new ballots, not abandoning one a majority already adopted.
        if self.active {
            if self.proposals.contains_key(&slot) {
                // No effect at all: dropped because this leader already has one for the slot,
                // which is what enforces C1 against a second commander. The attempt already in
                // flight is what fills it.
                cx.note(Note::ProposalIgnored { slot });
                return;
            }
            self.proposals.insert(slot, command.clone());
            self.start_commander(slot, command, cx);
            return;
        }
        if self.is_trusted() {
            // Trusted but not yet adopted: remembered, and `adopted` commands it. Figure 7's
            // `if active then` arm doing nothing. Remembered once; a repeat changes nothing.
            if self.proposals.contains_key(&slot) {
                cx.note(Note::ProposalIgnored { slot });
                return;
            }
            self.proposals.insert(slot, command);
            return;
        }
        // §4.4: "If λ is passive, monitoring another leader λ′, it forwards the proposal to λ′."
        // Remembering here would be the same as dropping — this process will not lead — and so is
        // anything it remembered *before* it stopped leading: the `∄c'` guard is C1's, and C1 is
        // about commanders, of which a passive process has none. What it forgets here comes back
        // through `pmax` if a majority accepted it and this process ever leads again.
        //
        // **A `Propose` that arrived is never forwarded again.** Two processes whose detectors
        // disagree would pass one back and forth for as long as they disagree, so the path is at
        // most two hops by construction and the asker's own timeout is what recovers a drop.
        match (from, self.trusted) {
            (None, Some(leader)) if leader != self.me => {
                self.proposals.remove(&slot);
                self.transmit(leader, SynodMsg::Propose { slot, command }, cx);
            }
            _ => cx.note(Note::ProposalIgnored { slot }),
        }
    }

    // ---------------------------------------------------------------- retries and escalation

    /// How long an attempt may go unanswered before its requests are sent again.
    ///
    /// **Not the sweep interval, and the two must not be confused.** The sweep decides how often
    /// this question is *asked*; this decides the answer. Conflating them is what made a resend
    /// happen every `Timing::retransmit`, which every suite configures below the delivery bound —
    /// so a request went out again before an answer to it could possibly have arrived, and two
    /// thirds of phase two was the protocol talking over itself.
    ///
    /// It must **exceed one round trip**, or it resends what is merely in flight, and it must stay
    /// **below `escalate_after`**, or an attempt is escalated before a retransmission has been
    /// tried and a phase restarts for a message that was never lost. Half of `escalate_after`
    /// satisfies both by construction and gives exactly one resend before escalating, which is the
    /// shape worth having: ask once more, then conclude something is wrong.
    ///
    /// The lower bound is a constraint on the *configuration* rather than on this expression:
    /// `escalate_after` must itself be more than twice the delivery bound, which is weaker than
    /// what the detector already needs of `detect_after` and which
    /// `the_resend_threshold_sits_between_a_round_trip_and_the_escalation` pins.
    fn resend_after(&self) -> Duration {
        self.escalate_after / 2
    }

    /// The periodic sweep: resend what is outstanding, and escalate an attempt that has waited too
    /// long. See the module's table of the three liveness fixes.
    fn sweep(&mut self, cx: &mut ProtoCx<'_, Self>) {
        if self.stopped {
            return;
        }
        let now = cx.now();
        let resend_after = self.resend_after();
        if let Some(scout) = self.scout.as_ref() {
            let ballot = scout.ballot;
            if now - scout.started >= self.escalate_after {
                // Phase 1, lost `p1a`: neither adopted nor preempted. Restart, same ballot.
                self.start_scout(ballot, cx);
            } else if now - scout.last_sent >= self.resend_after() {
                // Long enough that an answer would have arrived. Anything sooner would be
                // resending what is still in flight.
                let waiting = scout.waitfor.clone();
                if let Some(scout) = self.scout.as_mut() {
                    scout.last_sent = now;
                }
                let writes = cx.storage().writes();
                for a in waiting {
                    self.transmit(a, SynodMsg::P1a { ballot, writes }, cx);
                }
            }
            return;
        }
        if !self.active {
            return;
        }
        let stalled = self
            .commanders
            .values()
            .any(|commander| now - commander.started >= self.escalate_after);
        if stalled {
            // Phase 2, lost `preempt`: a majority may hold a higher ballot, in which case no `p2a`
            // can ever reach one and resending is a loop. Go back to phase one, same ballot — the
            // `p1b` answers are how the higher ballot is learnt. `commanded` is kept: the rerun's
            // adoption must command again what this ballot already commanded (Invariant C1).
            self.active = false;
            self.commanders.clear();
            let ballot = self.leader_ballot;
            self.start_scout(ballot, cx);
            return;
        }
        // Phase 2, lost `p2b`: resend the pvalue to whoever has not answered — but only for a
        // commander that has waited longer than an answer could take.
        let outstanding: Vec<(Slot, Ballot, C, Vec<NodeId>)> = self
            .commanders
            .iter_mut()
            .filter(|(_, c)| now - c.last_sent >= resend_after)
            .map(|(slot, c)| {
                c.last_sent = now;
                (*slot, c.ballot, c.command.clone(), c.waitfor.iter().copied().collect())
            })
            .collect();
        for (slot, ballot, command, waitfor) in outstanding {
            for a in waitfor {
                let pvalue = Pvalue { ballot, slot, command: command.clone() };
                self.transmit(a, SynodMsg::P2a { pvalue }, cx);
            }
        }
    }

    /// Send again, to one peer, what that peer has not answered — because a session with it has
    /// just been established.
    ///
    /// **The event this repository documents and nothing acted on.** `session_link.rs` calls an
    /// establishment "the moment on which anything that must be resent can be", and until this
    /// every module over a session link propagated it and did nothing else. A session ending is the
    /// only way this stack loses a message, so the establishment that follows is the only moment a
    /// resend can succeed; waiting out the threshold instead makes recovery slower than the
    /// information already available, and it is why that threshold can afford to be generous.
    ///
    /// To the peer the event names, and to nobody else. A fan-out on every establishment would cost
    /// membership squared as a cluster reconnects, for a peer that is owed nothing.
    ///
    /// `last_sent` is deliberately **not** reset. It belongs to the attempt rather than to a peer,
    /// so moving it here would delay the sweep's resends to peers whose sessions never broke. The
    /// cost is that one peer may be asked twice in quick succession after an ending, which is
    /// bounded by how often sessions end and is the cheaper mistake.
    fn resend_to(&mut self, peer: NodeId, cx: &mut ProtoCx<'_, Self>) {
        if let Some(scout) = self.scout.as_ref() {
            if scout.waitfor.contains(&peer) {
                let ballot = scout.ballot;
                let writes = cx.storage().writes();
                self.transmit(peer, SynodMsg::P1a { ballot, writes }, cx);
            }
            // A leader in phase one has no commanders: `preempted` clears them and `adopted` is
            // what starts them. Nothing below applies.
            return;
        }
        if !self.active {
            return;
        }
        let owed: Vec<Pvalue<C>> = self
            .commanders
            .iter()
            .filter(|(_, c)| c.waitfor.contains(&peer))
            .map(|(slot, c)| Pvalue { ballot: c.ballot, slot: *slot, command: c.command.clone() })
            .collect();
        for pvalue in owed {
            self.transmit(peer, SynodMsg::P2a { pvalue }, cx);
        }
    }

    /// `case ⟨applied, ρ, s⟩` — §4.2's periodic update, from a replica's machine.
    ///
    /// Recording it is all that happens here; the collection is [`MultiPaxosSynod::collect`], run
    /// once afterwards because a new report is the only thing that can move the watermark.
    fn on_applied(&mut self, from: NodeId, slot_out: Slot, cx: &mut ProtoCx<'_, Self>) {
        let held = self.reported.entry(from).or_insert(slot_out);
        *held = (*held).max(slot_out);
        self.collect(cx);
    }

    /// `case ⟨catchup, ρ, s⟩` — a peer has fallen behind. This layer holds nothing to answer with,
    /// so it asks the layer above, which does.
    fn on_catch_up(&mut self, from: NodeId, from_slot: Slot, cx: &mut ProtoCx<'_, Self>) {
        cx.indicate(Ind::CatchUpWanted { peer: from, from_slot });
    }

    // ---------------------------------------------------------------- §4.3: the storage scope

    /// Tell `peer` how many writes this process's storage has acknowledged.
    fn announce_to(&mut self, peer: NodeId, cx: &mut ProtoCx<'_, Self>) {
        let writes = cx.storage().writes();
        self.transmit(peer, SynodMsg::Hello { writes }, cx);
    }

    /// A peer announced its count. Answer with what this process had seen from it **before** the
    /// announcement — an answer that already absorbed it could never be higher, and then nothing
    /// would ever be detected — and only then remember the higher of the two.
    ///
    /// A witness's job, and one a recovering or stopped process still does: its memory of its
    /// peers is intact whatever happened to its own record.
    fn on_hello(&mut self, from: NodeId, writes: u64, cx: &mut ProtoCx<'_, Self>) {
        let held = self.seen_of(from);
        self.transmit(from, SynodMsg::HelloAck { seen: held }, cx);
        if held > writes {
            // The peer's storage acknowledged a write it no longer has. It will stop on the answer
            // above; this side says so too, because the layer above may hold state that peer's
            // membership was a condition of.
            cx.indicate(Ind::StorageScopeEnded { peer: from });
        }
        self.witness(from, writes);
    }

    /// Remember the highest count `peer` has been seen to report. In memory now; in the record the
    /// next time the record is written for another reason.
    fn witness(&mut self, peer: NodeId, writes: u64) {
        if writes > self.seen_of(peer) {
            self.seen.insert(peer, writes);
        }
    }

    /// A member answered this process's announcement.
    fn on_hello_ack(&mut self, from: NodeId, seen: u64, cx: &mut ProtoCx<'_, Self>) {
        if seen > cx.storage().writes() {
            // A write this process's storage acknowledged is gone. The survey's "permanent disk
            // failure": this process is crashed, and stays so under this identity.
            if !self.stopped {
                self.stopped = true;
                self.recovering = None;
                self.scout = None;
                self.commanders.clear();
                self.active = false;
                cx.note(Note::StorageScopeEnded { witness: from, seen });
                cx.indicate(Ind::StorageScopeEnded { peer: self.me });
            }
            return;
        }
        let Some(waiting) = self.recovering.as_mut() else { return };
        waiting.remove(&from);
        if waiting.is_empty() {
            self.finish_recovery(cx);
        }
    }

    /// Every member has answered and none contradicted: vote and lead again.
    fn finish_recovery(&mut self, cx: &mut ProtoCx<'_, Self>) {
        self.recovering = None;
        cx.indicate(Ind::Recovered);
        self.maybe_scout(cx);
    }

    /// The highest slot at least `f + 1` members have applied every decision up to.
    ///
    /// §4.2: "Once a leader or acceptor learns that at least `f + 1` replicas have received all
    /// decisions up to some slot `s`, all information about lower numbered slots can be garbage
    /// collected."
    ///
    /// `f + 1` of `2 f + 1` is a majority, and it is the *same* majority the rest of this module
    /// counts, because §4.4 puts a replica on every acceptor's machine — the replica set and the
    /// acceptor set are one here, so there is one membership and one quorum size.
    ///
    /// **With fewer than `f + 1` members reporting, this stays where it is and nothing is
    /// collected.** The source says so directly: "if there are fewer than `2 f + 1` replicas, the
    /// crash of `f` replicas would leave fewer than `f + 1` replicas to send periodic updates and
    /// no garbage collection could be done". A run that stops collecting after `f` crashes is
    /// behaving as specified, not failing.
    fn watermark(&self) -> Slot {
        let quorum = self.acceptors.len() / 2 + 1;
        let mut applied: Vec<Slot> = self.reported.values().copied().collect();
        applied.sort_unstable_by(|a, b| b.cmp(a));
        applied.get(quorum - 1).copied().unwrap_or(0)
    }

    /// Discard everything below the watermark — §4.2, and the whole of what makes this module an
    /// implementation rather than a transcription.
    ///
    /// The three things the audit in `docs/bounded-space.md` lists: the acceptor's pvalues, the
    /// leader's proposals, and the record of which slots are decided. Discarding them destroys no
    /// information, it *moves* it — "replicas can learn decisions, and the application state that
    /// results from those decisions, from one another" — and what stops a later leader reading the
    /// gap as emptiness is `collected` travelling in `p1b`.
    fn collect(&mut self, cx: &mut ProtoCx<'_, Self>) {
        let wm = self.watermark();
        if wm <= self.collected {
            return;
        }
        self.collected = wm;
        // §4.3: written before the discard, so a recovery that finds the watermark also finds
        // nothing it would have to reconstruct below it. One compaction, not a write: the new
        // watermark and the retirement of every accept below it, in one record. It changes nothing
        // in the record but the watermark — the rest is carried across *as last written*, not from
        // memory — so losing the compaction loses the watermark and nothing else. In particular a
        // peer's storage count seen since the last write does not ride here: it is the evidence the
        // recovery handshake depends on, and a compaction may be lost.
        let record = Durable { collected: wm, ..cx.storage().get().cloned().unwrap_or_default() };
        cx.storage().compact(record, &|a: &Accepted<C>| a.slot >= wm);
        self.accepted.retain(|slot, _| *slot >= wm);
        self.proposals.retain(|slot, _| *slot >= wm);
        self.commanded.retain(|slot, _| *slot >= wm);
        self.decided.retain(|slot, _| *slot >= wm);
        cx.note(Note::CollectedBelow { slot: wm });
    }

    /// Arm the sweep, or re-arm it after it fired.
    fn arm(&mut self, cx: &mut ProtoCx<'_, Self>) {
        self.tick = Some(cx.set_timer(self.retry));
    }

    // ---------------------------------------------------------------- composition

    /// Put one message on the wire, through the link beneath.
    fn transmit(&mut self, to: NodeId, msg: SynodMsg<C, X>, cx: &mut ProtoCx<'_, Self>) {
        self.through_link(cx, |l, ccx| l.on_cmd(L::send(to, msg), ccx));
    }

    fn through_omega(
        &mut self,
        cx: &mut ProtoCx<'_, Self>,
        f: impl FnOnce(&mut EventualLeaderDetector, &mut ProtoCx<'_, EventualLeaderDetector>),
    ) {
        let mut inds = self.omega.run(cx, Wire::Detector, f);
        for eld::Ind::Trust { leader } in inds.drain(..) {
            self.on_trust(leader, cx);
        }
        self.omega.reclaim(inds);
    }

    fn through_link(
        &mut self,
        cx: &mut ProtoCx<'_, Self>,
        f: impl FnOnce(&mut L, &mut ProtoCx<'_, L>),
    ) {
        let mut inds = self.link.run(cx, Wire::Synod, f);
        for ind in inds.drain(..) {
            match L::classify(ind) {
                LinkInd::Deliver { from, msg } => self.on_synod_msg(from, msg, cx),
                // Propagated, never absorbed: nothing here bridges a session ending.
                LinkInd::Boundary(Boundary::Ended { peer, epoch }) => {
                    cx.indicate(Ind::SessionEnded { peer, epoch })
                }
                LinkInd::Boundary(Boundary::Established { peer, epoch }) => {
                    cx.indicate(Ind::SessionEstablished { peer, epoch });
                    // §4.3: the announcement first, so it is the first thing in the session.
                    self.announce_to(peer, cx);
                    self.resend_to(peer, cx);
                }
            }
        }
        self.link.reclaim(inds);
    }

    /// The four `switch receive()` arms of Figures 4 and 6, dispatched.
    fn on_synod_msg(&mut self, from: NodeId, msg: SynodMsg<C, X>, cx: &mut ProtoCx<'_, Self>) {
        // A witness first: a stopped process still remembers what it saw of its peers' storage,
        // and answering with it costs nothing and may save a peer.
        if let SynodMsg::Hello { writes } = msg {
            self.on_hello(from, writes, cx);
            return;
        }
        // Then the count the message carries, whatever else it says: a witness's memory of a peer
        // is built from everything that peer sends about itself.
        match &msg {
            SynodMsg::P1a { writes, .. }
            | SynodMsg::P1b { writes, .. }
            | SynodMsg::P2b { writes, .. }
            | SynodMsg::Applied { writes, .. } => self.witness(from, *writes),
            _ => {}
        }
        if self.stopped {
            return;
        }
        match msg {
            SynodMsg::Hello { .. } => unreachable!("handled above"),
            SynodMsg::HelloAck { seen } => self.on_hello_ack(from, seen, cx),
            SynodMsg::P1a { ballot, .. } => self.on_p1a(from, ballot, cx),
            SynodMsg::P1b { ballot, accepted, collected, .. } => {
                self.on_p1b(from, ballot, accepted, collected, cx)
            }
            SynodMsg::Applied { slot_out, .. } => self.on_applied(from, slot_out, cx),
            SynodMsg::CatchUp { from_slot } => self.on_catch_up(from, from_slot, cx),
            SynodMsg::P2a { pvalue } => self.on_p2a(from, pvalue, cx),
            SynodMsg::P2b { ballot, slot, .. } => self.on_p2b(from, ballot, slot, cx),
            SynodMsg::Decision { slot, command } => self.on_decision(slot, command, cx),
            SynodMsg::Propose { slot, command } => self.on_propose(Some(from), slot, command, cx),
            // Not this layer's to read. Handed up as it came; nothing is kept.
            SynodMsg::Cargo(cargo) => cx.indicate(Ind::Cargo { from, cargo }),
        }
    }
}

impl<C, X, L> Protocol for MultiPaxosSynod<C, X, L>
where
    C: Clone,
    X: Clone,
    L: VolatileLink<SynodMsg<C, X>>,
{
    type Cmd = Cmd<C, X>;
    type Ind = Ind<C, X>;
    type Msg = Wire<L::Msg>;
    /// Whatever the link's guarantees are conditional on. This layer adds no condition of its own
    /// and bridges none of the link's.
    type Scope = L::Scope;
    type Note = crate::Note;
    /// The promise, the round, the watermark and what has been seen of each peer — §4.3, and the
    /// module documentation's table of what is written when.
    type Meta = Durable;
    /// One record per accept. Appended, because the accepted set is a window wide.
    type Entry = Accepted<C>;

    /// A request from the layer above carries no sender, which is what distinguishes it from a
    /// forwarded one: only a proposal that has *not* travelled may be forwarded.
    fn on_cmd(&mut self, cmd: Cmd<C, X>, cx: &mut ProtoCx<'_, Self>) {
        if self.stopped {
            return;
        }
        match cmd {
            Cmd::Propose { slot, command } => self.on_propose(None, slot, command, cx),
            // §4.2's periodic update. Recorded here as this machine's own — the replica is on it —
            // and passed to everybody else's leader and acceptor, which is what colocation makes
            // this layer's job rather than the replica's.
            // Ask **one** peer, the one furthest ahead of us. A fan-out would have every member
            // answer the same request, which costs membership times the gap for information one
            // process could have supplied.
            Cmd::CatchUp { from_slot } => {
                let ahead = self
                    .reported
                    .iter()
                    .filter(|(peer, applied)| **peer != self.me && **applied > from_slot)
                    .max_by_key(|(_, applied)| **applied)
                    .map(|(peer, _)| *peer);
                match ahead {
                    Some(peer) => self.transmit(peer, SynodMsg::CatchUp { from_slot }, cx),
                    // Nobody has said they are ahead. Nothing to send, and the layer above is told
                    // so: with no reports held that means nothing yet, and it asks again; with
                    // reports held it means the catch-up is done.
                    None => cx.indicate(Ind::NobodyAhead { from_slot }),
                }
            }
            Cmd::Teach { to, slot, command } => {
                self.transmit(to, SynodMsg::Decision { slot, command }, cx);
            }
            // Once, and not retained: a session ending loses it whole, and the asker asks again.
            Cmd::Ship { to, cargo } => self.transmit(to, SynodMsg::Cargo(cargo), cx),
            Cmd::Applied { slot_out } => {
                self.on_applied(self.me, slot_out, cx);
                let writes = cx.storage().writes();
                for peer in self.acceptors.clone() {
                    if peer != self.me {
                        self.transmit(peer, SynodMsg::Applied { slot_out, writes }, cx);
                    }
                }
            }
        }
    }

    fn on_msg(&mut self, from: NodeId, msg: Self::Msg, cx: &mut ProtoCx<'_, Self>) {
        match msg {
            Wire::Detector(h) => self.through_omega(cx, |o, ccx| o.on_msg(from, h, ccx)),
            Wire::Synod(m) => self.through_link(cx, |l, ccx| l.on_msg(from, m, ccx)),
        }
    }

    /// An expiry is offered to every layer, so both children are given it and this layer acts only
    /// on the handle it registered.
    fn on_timer(&mut self, id: TimerId, cx: &mut ProtoCx<'_, Self>) {
        self.through_omega(cx, |o, ccx| o.on_timer(id, ccx));
        self.through_link(cx, |l, ccx| l.on_timer(id, ccx));
        if self.tick != Some(id) {
            return;
        }
        self.arm(cx);
        self.sweep(cx);
    }

    /// `⟨ Init ⟩` — start the detector, whose first `Trust` may immediately make this process scout,
    /// and arm the sweep.
    ///
    /// No announcement of its own: a fresh process announces on each session establishment, which
    /// is what catches a process that came back with an empty disk under a known identity.
    fn on_init(&mut self, cx: &mut ProtoCx<'_, Self>) {
        self.arm(cx);
        self.through_omega(cx, |o, ccx| o.on_init(ccx));
    }

    /// `⟨ Recovery ⟩` — §4.3. Read the record back, fold the accept records into the per-slot map,
    /// take up nothing at or below the round written, and announce to every member. Until every
    /// member has answered this process answers no `p1a` or `p2a`; see [`Ind::Recovered`].
    fn on_recovery(&mut self, cx: &mut ProtoCx<'_, Self>) {
        if let Some(held) = cx.storage().get().cloned() {
            self.ballot_num = held.promise;
            self.round_written = held.round;
            self.collected = held.collected;
            self.seen = held.seen;
        }
        // Latest per slot, which is the order the records were appended in; below the watermark is
        // dead. An accept implies the promise, so the promise is at least the highest ballot here.
        let records: Vec<Accepted<C>> =
            cx.storage().read_from(Position::START).into_iter().cloned().collect();
        for Accepted { slot, ballot, command } in records {
            if slot < self.collected {
                continue;
            }
            self.accepted.insert(slot, (ballot, command));
            if Some(ballot) > self.ballot_num {
                self.ballot_num = Some(ballot);
            }
        }
        // Above every ballot this process ever took up, so nothing an acceptor may hold is minted
        // again — the durable ballot counter the module documentation names.
        self.leader_ballot =
            Ballot { round: self.round_written.map_or(0, |r| r + 1), leader: self.me };

        self.arm(cx);
        // The detector kept nothing, so it starts: exactly one of `on_init` and `on_recovery` is
        // owed to each protocol, and for a child that keeps nothing they are the same branch.
        self.through_omega(cx, |o, ccx| o.on_init(ccx));

        // `synod-vote-before-answered` is the mutation the safety guard compiles against the wait:
        // a recovered process that votes at once. Under an honest store it changes nothing, which is
        // why the wait is evidence only where the store lied.
        let others: BTreeSet<NodeId> =
            self.acceptors.iter().copied().filter(|a| *a != self.me).collect();
        if cfg!(feature = "synod-vote-before-answered") || others.is_empty() {
            self.finish_recovery(cx);
            return;
        }
        self.recovering = Some(others.clone());
        for peer in others {
            self.announce_to(peer, cx);
        }
    }

    /// Hand the boundary down to the link, which is the layer that knows what it means. Leaving
    /// this to the trait's default would take a scope event the driver raised and drop it — the
    /// cardinal sin of `docs/conditional-guarantees.md`.
    fn on_scope_event(&mut self, scope: L::Scope, cx: &mut ProtoCx<'_, Self>) {
        self.through_link(cx, |l, ccx| l.on_scope_event(scope, ccx));
    }
}
