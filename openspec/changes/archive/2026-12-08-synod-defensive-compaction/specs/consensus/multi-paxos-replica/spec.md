## ADDED Requirements

### Requirement: The core's compaction is one compaction of the replica's store

The consensus core's compaction SHALL reach the replica's store as one compaction of the replica's
whole record: the core's part of the metadata replaced, the core's retired accepts hidden, and every
entry the replica applied kept. The core SHALL NOT be able to retire an applied entry.

The replica's own applied entries still grow with the run. Bounding them is the snapshot, a later
change, and the module SHALL say so.

A replica whose core's last compaction is taken back by a truncated restart SHALL recover and
extend the sequence it served, as after any other restart with its state.

#### Scenario: A core compaction leaves the applied sequence whole

- **WHEN** a replica orders entries and its core's watermark advances past them
- **THEN** a read of the replica's store returns every applied entry and no accept below the
  watermark, and the compaction count rose by one per watermark advance

#### Scenario: A replica recovers after its core's compaction is lost

- **WHEN** a replica's core compacts, the process crashes, and it is restarted with that compaction
  truncated before the collection delay elapses
- **THEN** the sequence it reports extends what it reported before, and a value appended afterwards
  takes a position at every process, including this one

#### Scenario: The replica's own cost is unchanged

- **WHEN** a run orders a known number of entries and loses nothing
- **THEN** each replica's acknowledged-write count, net of the core's, still rises by exactly that
  number, and the compactions are all the core's
