## MODIFIED Requirements

### Requirement: Storage reports how many writes it has acknowledged

A process's storage SHALL report the number of writes (replacements and appends together, and not
compactions) that have returned to the process. The count SHALL rise by exactly one per write that
returned, SHALL be part of the run's deterministic state, and SHALL survive a restart along with
what was written. A write interrupted by a crash SHALL count if and only if it took effect.
Compactions SHALL be counted separately, by the same rules.

The count is what a process announces to its peers on recovery, so that a peer can tell whether it
has seen a write the process no longer has.

#### Scenario: The count survives a restart

- **WHEN** a process writes several times, crashes, and restarts with its state
- **THEN** the count it reads is the number of writes that had returned

#### Scenario: An interrupted write counts only if it took effect

- **WHEN** a process is armed to die inside its next write and restarts, across many seeds
- **THEN** in every run the count equals the number of writes whose effect is present, whichever
  way the seed decided

#### Scenario: An interrupted compaction counts only if it took effect

- **WHEN** a process is armed to die inside its next write, that write is a compaction, and the
  process restarts, across many seeds
- **THEN** in every run either every entry the compaction retired is hidden and the compaction count
  rose by one, or none is and it did not; never part of the compaction

### Requirement: A restart can lose storage, as a fault, and the trace says so

The simulator SHALL offer two restarts besides the ordinary one. One returns a process with nothing
in storage, as if its disk were new. The other returns it with the last `n` acknowledged records
gone (writes and compactions alike, newest first) and the store otherwise complete, as a disk that
acknowledged what it had not kept. Both SHALL be recorded in the trace, distinguishably from an
ordinary restart and naming what was lost.

Taking back a compaction SHALL restore the entries it retired **if they have not been collected**,
so the process recovers into the state it held before compacting. If they have been collected they
SHALL stay gone while the metadata reverts, which is a state the process never held, and the trace
SHALL say that the truncation reached past a collection. That outcome is the firmware fault a
deferred collection exists to prevent, and the simulator makes it reachable so that a test can show
the defence is what prevents it.

The ordinary restart SHALL keep everything acknowledged; the build feature that wipes storage on
every restart remains, for the guard that asks every existing test at once whether it depends on
storage.

These faults are held to the same invariant as every simulator capability: the run cannot lose the
writes without a process raising the event that says so. The simulator cannot raise it (nothing in
a store can know what it has forgotten), so the requirement on the simulator is that the loss is in
the trace, and the requirement that a protocol detects it is the protocol's.

#### Scenario: An empty restart takes the first-start branch

- **WHEN** a process that has written is restarted with nothing in storage
- **THEN** its initialisation entry point runs, its acknowledged-write count is zero, and the trace
  records that the restart lost everything

#### Scenario: A truncated restart drops exactly the last writes

- **WHEN** a process that has written `k` times, and not compacted, is restarted with `n` records
  truncated
- **THEN** it recovers with the first `k − n` writes present and the rest absent, its count is
  `k − n`, and the trace records that `n` were lost

#### Scenario: A truncated restart is indistinguishable from the process's own vantage

- **WHEN** a process is restarted truncated, and the truncation reaches no collected compaction
- **THEN** what it reads is a valid earlier state (whole values, a prefix of the sequence) and
  nothing it can read says anything was lost

#### Scenario: Taking back an uncollected compaction restores what it retired

- **WHEN** a process compacts, and is restarted with that compaction truncated before its
  collection delay has elapsed
- **THEN** it recovers with the metadata and every entry it held before compacting, its
  acknowledged-write count is unchanged, and its compaction count is one lower

#### Scenario: Taking back a collected compaction is recorded as reaching past it

- **WHEN** a process compacts, its retired entries are collected, and it is restarted with that
  compaction truncated
- **THEN** its metadata reverts, the retired entries are absent, and the trace records that the
  truncation reached past a collection

#### Scenario: An ordinary restart loses nothing

- **WHEN** a process is restarted the ordinary way
- **THEN** every acknowledged write is present and the count is unchanged

## ADDED Requirements

### Requirement: Retired entries are collected a configured delay later, while the process runs

The simulator SHALL collect the entries a compaction retired once a configured delay has elapsed
since that compaction returned, at the first instant after it at which the process is running.
A crashed or suspended process collects nothing, because a disk's collection is issued by the
process that owns it. Each collection SHALL be recorded in the trace, naming the process and how
many entries it removed.

The delay is the assumed bound on how long firmware may hold an acknowledged write unpersisted. It
SHALL be configurable, including to zero, which collects in the same instant as the compaction and
is what a test uses to show the fault deferral prevents. The configuration SHALL state that the
defence holds only for truncations within the delay.

The simulator SHALL be able to report how many entries a process's store physically holds, retired
and live together, so that a bound on disk can be asserted directly.

#### Scenario: Nothing is collected before the delay

- **WHEN** a process compacts, and less than the configured delay passes
- **THEN** the retired entries are still held, and no collection is in the trace

#### Scenario: Retired entries are collected after the delay

- **WHEN** a process compacts, and the configured delay passes while it runs
- **THEN** the retired entries are no longer held, and the trace records one collection naming how
  many

#### Scenario: A crashed process collects nothing

- **WHEN** a process compacts, crashes before the delay elapses, and is restarted after it
- **THEN** nothing was collected while it was down, and the retired entries are collected once it
  is running again

#### Scenario: A zero delay collects at once

- **WHEN** the delay is configured to zero and a process compacts
- **THEN** the retired entries are collected at the instant of the compaction
