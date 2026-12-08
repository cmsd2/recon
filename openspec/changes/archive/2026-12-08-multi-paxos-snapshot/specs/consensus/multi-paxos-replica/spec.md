## MODIFIED Requirements

### Requirement: The state is bounded, and this is an implementation

The bookkeeping a replica keeps SHALL NOT grow with the number of commands handled: the decisions it
holds and the record of what it has applied are bounded by the retention window, and the requests
and proposals outstanding are bounded by the window ahead of what it has applied.

The application state is the state machine's, and the replica's space is bounded by it. A replica
whose machine takes snapshots SHALL hold, in memory and on disk, the machine's state or snapshot,
at most the snapshot interval's worth of applied entries since the last snapshot, and the duplicate
filter for the retention window. None of those grows with the commands handled unless the machine's
own state does, and the module SHALL say so.

**The log machine is exempt and SHALL be stated as such.** Its state is the ordered sequence, which
grows with what is appended; a log that discarded it would not be a log, so it takes no snapshot and
its space grows with the run. The module SHALL say that a replica over the log machine is unbounded
for that reason and no other.

#### Scenario: The bookkeeping does not grow with commands handled

- **WHEN** a run appends many more commands than another, with the retention window unchanged
- **THEN** the decisions and applied-record a replica holds are bounded by the same figure in both

#### Scenario: A bounded machine's replica does not grow with commands handled

- **WHEN** a replica over a machine whose state is bounded handles many more commands than another,
  with the snapshot interval unchanged, and each run continues past the collection delay
- **THEN** the applied entries it holds in memory and the entries its store physically holds are
  bounded by the same figure in both, and snapshots were taken in both

#### Scenario: The module states which part is exempt and why

- **WHEN** a reader consults the module's documentation
- **THEN** it says the replica's space is bounded by its machine, that the log machine's is the
  ordered sequence and grows, and that snapshots are what bound any other

### Requirement: The ordered sequence survives a restart

A replica SHALL write an entry to its durable sequence before indicating that the entry is applied,
and on recovery SHALL hold every entry it had indicated, either as an entry or within a snapshot it
had written. The state a recovered replica holds SHALL extend the state it reported before the crash,
never shorten it.

The replica's record and the consensus core's SHALL be one record and one sequence: the core's
durable state is a named part of the replica's, so a crash cannot land between the two, and the
order between a replica's appended entries and the core's is the order the store gives them rather
than one invented at recovery.

On recovery a replica SHALL restore its machine from the snapshot in its record, if any, apply the
entries recorded after it, derive how far it has applied, rebuild its duplicate filter from the
snapshot's and the entries', and ask a peer for the decisions it missed while it was down, through
the catch-up the consensus core already carries. A replica whose gap exceeds what any peer retains
SHALL be caught up by installing a peer's snapshot.

The boundary this requirement replaced, a process returning without its state, is the consensus
core's to detect and propagate, and a replica SHALL pass the ending of its storage scope up to the
layer above rather than absorb it.

#### Scenario: A recovered replica's read extends what it served before

- **WHEN** a replica over the log machine orders entries, crashes with every write acknowledged,
  restarts, and is read
- **THEN** the sequence it reports has the same prefix it reported before, and is at least as long

#### Scenario: A recovered replica appends something new

- **WHEN** a replica recovers, and the layer above appends a new value
- **THEN** that value takes a position at every process, including the recovered one

#### Scenario: A recovered replica catches up on what it missed

- **WHEN** entries are ordered while a replica is down, and it then restarts with its state
- **THEN** it applies those entries in order and holds the same state as a process that never failed

#### Scenario: A recovered replica restores its machine from a snapshot it took

- **WHEN** a replica whose machine takes snapshots takes one, applies more entries, crashes with
  every write acknowledged, and restarts
- **THEN** its machine's state equals what it held before the crash, rebuilt from the snapshot and the
  entries after it

#### Scenario: Dying inside the sequence write is consistent

- **WHEN** a replica is armed to die inside its next write, applies an entry, and restarts
- **THEN** either the entry is in its sequence and was never indicated, or it is absent and is
  applied again on catch-up; it is never indicated without being written

#### Scenario: A storage scope ending is propagated

- **WHEN** the consensus core beneath a replica raises the ending of its storage scope
- **THEN** the replica raises it to the layer above and applies nothing further

#### Scenario: The module states the boundary

- **WHEN** a reader consults the module's documentation
- **THEN** it says a replica returning with its acknowledged writes resumes the same state, that one
  returning without them is detected by the core beneath and stops, and that a gap larger than any
  peer retains is closed by installing a snapshot

#### Scenario: Safety is asserted over runs where crashes are permanent

- **WHEN** the suite injects crashes and never restarts the crashed processes
- **THEN** the sequence is asserted over the survivors, as before this capability kept anything
  durably

### Requirement: Applying an entry costs one appended record

The writes a replica makes SHALL be a stated function of what it did: one append per applied entry,
one rewrite per recovery, and one rewrite per snapshot installed. Its own compactions SHALL be a
stated function too: one per snapshot taken, and one per snapshot installed. Both SHALL be asserted
rather than described.

#### Scenario: A settled run writes one record per entry applied

- **WHEN** a run orders a known number of entries and loses nothing
- **THEN** each replica's own acknowledged-write count, net of the consensus core's, rises by
  exactly that number

#### Scenario: A bounded machine compacts once per snapshot interval

- **WHEN** a replica whose machine takes snapshots every `K` entries applies a known number of
  entries and installs nothing
- **THEN** its own compactions, net of the core's, equal that number divided by `K`, rounded down

## ADDED Requirements

### Requirement: The replica applies commands to the state machine it is given

A replica SHALL be parameterised by a state machine, and SHALL apply each decided command to it in
slot order, as Figure 1's `perform` applies `op(state)`, reporting what applying it returned. A
command already applied at a lower slot SHALL be skipped without applying it again, as `perform`'s
first arm has it. The machine SHALL be deterministic: given the same commands in the same order it
returns the same results and reaches the same state.

The log machine SHALL be the default, keeping the ordered sequence as its state, so that a replica
named without a machine is the log it was before this capability.

#### Scenario: Every replica reaches the same state

- **WHEN** a run over a deterministic machine settles
- **THEN** every correct replica's machine is in the same state, and every applied command returned
  the same result at each

#### Scenario: A command decided twice is applied once

- **WHEN** a command is decided at two slots
- **THEN** the machine applies it once, and reports one result

### Requirement: Only the log machine's replica satisfies the log port

The total-order log port SHALL be implemented for a replica over the log machine and for no other.
A replica over any other machine SHALL satisfy the replicated state machine port instead, and a
replica over the log machine SHALL satisfy both.

A log that cannot serve a read from the start of its sequence is not a log, and widening the log
port to admit one would withdraw that guarantee from every implementation behind it.

#### Scenario: The shared log suite runs against the default replica unchanged

- **WHEN** the total-order log suite runs against the replica over the log machine
- **THEN** every property it asserts holds, with no property naming this implementation

#### Scenario: A replica over another machine is not a log

- **WHEN** a layer that requires a total-order log is given a replica over a machine other than the
  log machine
- **THEN** the project does not build

### Requirement: A replica takes a snapshot as a compaction

A replica whose machine takes snapshots SHALL, once it has applied the snapshot interval's worth of
entries since its last snapshot, record a snapshot and retire every applied entry it covers, in one
compaction. The snapshot SHALL carry the slot it covers, the position count, the machine's snapshot,
and the duplicate filter for the retention window.

The compaction SHALL change only the snapshot in the record. The rest of the record, the consensus
core's part included, SHALL be carried across as last written, so that losing the compaction loses
the snapshot and nothing else and leaves the previous snapshot and the entries after it, a state the
replica held.

The log machine SHALL take no snapshot: its snapshot is the whole sequence, and taking one would
rewrite everything while bounding nothing.

#### Scenario: A snapshot retires the entries it covers

- **WHEN** a replica applies the snapshot interval's worth of entries
- **THEN** its compaction count rises by one, its acknowledged-write count does not, and no applied
  entry below the snapshot is readable from its store

#### Scenario: A replica whose snapshot compaction was lost recovers its earlier state

- **WHEN** a replica takes a snapshot, crashes in that instant, and is restarted with the compaction
  taken back before collection
- **THEN** its machine's state equals what it held, rebuilt from the previous snapshot and the
  entries after it, and it passes the recovery handshake

#### Scenario: The log machine takes no snapshot

- **WHEN** a replica over the log machine applies many entries
- **THEN** it compacts nothing of its own

### Requirement: A replica past the retention window installs a peer's snapshot as a write

A replica asked for decisions from a slot below what it retains SHALL answer with a snapshot of its
current state, followed by the decisions it holds after it. A replica that receives a snapshot
covering slots beyond its own SHALL install it: write it into its record as an acknowledged write
before anything reveals it, set its machine, its position count, how far it has applied and its
duplicate filter from it, then retire its own applied entries below it in a compaction.

The install is a write and not a compaction because the replica's periodic report of how far it has
applied reveals it. Leaders that count this replica among the `f + 1` holding a slot must be able to
rely on it holding that slot after a restart; a lost install would leave the watermark resting on a
replica that no longer holds what it reported.

A replica over the log machine SHALL report each position the snapshot covered as an ordered entry,
replayed from the snapshot's sequence, so a layer above the log port sees every position. A replica
over any other machine SHALL report the installation through its port.

#### Scenario: A stranded replica is caught up through a snapshot

- **WHEN** a replica is down while its peers apply more than the retention window and collect, and it
  then restarts with its state
- **THEN** it installs a peer's snapshot, its machine's state equals its peers', and it applies the
  commands decided afterwards

#### Scenario: The durability of an install is tested with the other redundancies removed

- **WHEN** the stranded-replica test runs
- **THEN** it crashes the replica, drains what is in flight to it, partitions it while its peers move
  past the retention window, and only then restarts and heals it, so that what it holds afterwards is
  shown to come from the snapshot

#### Scenario: An installed snapshot survives a restart

- **WHEN** a replica installs a snapshot, crashes with every write acknowledged, and restarts
- **THEN** it holds the installed state and reports at least the slot it reported after installing

#### Scenario: A log replica replays the positions a snapshot covered

- **WHEN** a replica over the log machine installs a snapshot covering positions it never reported
- **THEN** it reports each of those positions as an ordered entry, in order, with its originator,
  before any later position

#### Scenario: A bounded replica reports the installation

- **WHEN** a replica over another machine installs a snapshot
- **THEN** it reports the installation through its port, naming the first position after it, before
  any later command

#### Scenario: A command decided again just after the snapshot point is not applied twice

- **WHEN** a replica installs a snapshot and a command applied below the snapshot is decided again
  within the retention window above it
- **THEN** the replica skips it, as every replica that applied it directly does

### Requirement: Snapshots cost nothing while nobody is behind

A snapshot SHALL be sent only in answer to a request from a replica that is behind, and the send rate
of a settled run over any machine SHALL be flat in time, as the real-world set requires.

#### Scenario: A settled run sends no snapshot

- **WHEN** a run with no replica past the retention window settles and continues
- **THEN** no snapshot is sent, and the send rate does not grow over successive windows
