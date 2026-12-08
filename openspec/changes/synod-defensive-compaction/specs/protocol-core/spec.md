## MODIFIED Requirements

### Requirement: Storage reports the number of writes it has acknowledged

The storage interface SHALL expose the number of writes that have returned through it, counting
replacements and appends alike and **not counting compactions**. The number SHALL be monotone within
an incarnation, SHALL survive a restart along with what was written, and SHALL be readable
synchronously like everything else in the interface.

A child composed through a slot SHALL see its parent's count, because the child's writes are
read-modify-writes of the parent's record and there is one store beneath both. A protocol that
keeps nothing durably SHALL read zero.

The count exists so that a protocol can say to a peer "this is what my storage has kept", and a peer
that has seen more can say so. It is a property of the store, not of any protocol, which is why it
is in the interface rather than reconstructed by each protocol that needs it.

A compaction is excluded because losing one is not losing anything a peer depended on: the state
before it is one the process held and can recover from. Counting it would let a lost compaction
read as a lost promise, and a peer's witness would stop a process whose recovered state is valid.
The interface SHALL expose the number of compactions that have returned as a separate figure, so
that a cost identity can still account for them.

#### Scenario: Every write that returns is counted once

- **WHEN** a protocol replaces its metadata and appends entries
- **THEN** the count read afterwards is the number of those calls that returned

#### Scenario: A child sees the parent's count

- **WHEN** a durable child composed through a slot writes, and then reads the count
- **THEN** it reads the same value its parent reads

#### Scenario: A protocol that keeps nothing reads zero

- **WHEN** a protocol whose durable types are uninhabited reads the count
- **THEN** it is zero

#### Scenario: A compaction is counted apart

- **WHEN** a protocol writes, compacts, and writes again
- **THEN** the acknowledged-write count rises by two and the compaction count by one

## ADDED Requirements

### Requirement: A compaction retires entries rather than deleting them

The storage interface SHALL offer a compaction: one write that replaces the metadata and names which
appended entries survive. An entry that does not survive is **retired**. A retired entry SHALL NOT
be returned by any read after the compaction returns, and SHALL remain on disk until the driver
collects it. A protocol SHALL have no way to collect.

Positions SHALL be stable across a compaction: an entry that survives keeps the position it was
appended at, the end of the sequence does not move, and the next append takes the position it would
have taken without the compaction.

The reason is firmware that acknowledges what it has not kept. A disk can persist a deletion and
lose the write that made the deleted records redundant. A compaction that deletes as it writes
turns that into lost state; one that retires leaves the earlier state on disk until a collection
issued long after the compaction's acknowledgement.

#### Scenario: A compaction hides what it retires and keeps what survives

- **WHEN** a protocol appends several entries and compacts keeping only some of them
- **THEN** a read returns the survivors at their original positions, and the metadata is the
  compaction's

#### Scenario: Appending after a compaction continues the sequence

- **WHEN** a protocol compacts and then appends
- **THEN** the new entry's position is the end of the sequence before the compaction

#### Scenario: A protocol cannot collect

- **WHEN** a reader consults the storage interface
- **THEN** it offers compaction and no operation that removes a retired entry

### Requirement: A compaction holds only what is safe to lose

A protocol SHALL put in a compaction only what it can afford to lose along with the compaction: the
state before the compaction SHALL remain one the protocol can recover from correctly, even after
peers have seen effects the protocol emitted after compacting. A protocol that compacts SHALL state
this in its documentation and SHALL carry a test in which the compaction is taken back and the
process recovers.

A protocol SHALL NOT use a compaction to record anything it reveals and must not forget: a promise,
an accept, or anything else a peer's correctness depends on. Those are writes, and are counted.

#### Scenario: The obligation is documented where a protocol compacts

- **WHEN** a reader consults the documentation of a protocol that compacts
- **THEN** it says what each compaction holds and why losing it is safe

### Requirement: A composed child's compaction is one compaction of its parent's record

A durable child composed through a slot SHALL be able to compact. Its compaction SHALL become one
compaction of the parent's store: the parent's metadata with the child's part replaced, and every
parent entry that is not the child's kept. A child SHALL NOT be able to retire an entry that is not
its own.

One write rather than two, for the reason composition already writes once: a crash lands in the
interval between two writes, and here it would leave the child's part compacted and the parent's
record not.

#### Scenario: A child's compaction keeps the parent's entries

- **WHEN** a parent appends entries of its own, a child appends entries through a slot, and the child
  compacts keeping none of its own
- **THEN** a read of the parent's sequence returns every parent entry and none of the child's, and
  the compaction count rose by one

#### Scenario: A child's compaction carries the parent's metadata across

- **WHEN** a child compacts with new metadata of its own
- **THEN** the parent's record afterwards holds the child's new part and the parent's own part
  unchanged
