## MODIFIED Requirements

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

## ADDED Requirements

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
