# consensus/replicated-state-machine-port Specification

## Purpose

What a layer above a replicated state machine may depend on, and the whole of what it may: submitting
a command, learning each command applied with its position, originator and result, and learning when
a snapshot stood in for a range of positions it will never see as commands.

## Requirements

### Requirement: A layer above names the port, not an implementation

An implementation SHALL keep its own request and indication types, and the port SHALL supply the
translations a layer above needs: building a submission and classifying an indication. Nothing else
about an implementation SHALL be visible through the port. Satisfying the port SHALL be a decision
rather than an accident of shape: a protocol that has not declared itself a replicated state machine
SHALL NOT be usable as one.

#### Scenario: A protocol that has not declared itself a replicated state machine is rejected

- **WHEN** a layer requires a replicated state machine and is given a protocol that has not declared
  itself one
- **THEN** the project does not build

### Requirement: Every command applied is reported with its result

Each command applied SHALL be reported at the process that applied it, with its position, the
process that submitted it, and what applying it returned. Positions at one process SHALL be
contiguous, except across an installed snapshot, and SHALL agree across processes: the command at a
position is the same everywhere it is reported.

#### Scenario: A submitted command is applied everywhere with one result

- **WHEN** a process submits a command and the run settles
- **THEN** every correct process reports it applied at the same position, naming the submitter, and
  a deterministic machine returns the same result at each

#### Scenario: Positions are contiguous where nothing was installed

- **WHEN** a process applies commands and installs no snapshot
- **THEN** the positions it reports are 0, 1, 2 and onwards without a gap

### Requirement: A snapshot that replaces positions is reported, not skipped

When a process installs a snapshot covering positions it never reported, it SHALL report the
installation, naming the first position after the snapshot and carrying the machine's snapshot, so
the layer above learns that those positions arrive as state rather than as commands. Silently
continuing from a later position would absorb the end of the guarantee that every position is
reported, and a layer that cannot bridge a scope ending must propagate it.

#### Scenario: An installation is reported before the next command

- **WHEN** a process installs a snapshot through position `n` and then applies the command at `n`
- **THEN** the installation is reported first, and the next command reported is at position `n`

#### Scenario: A process that installs nothing reports no installation

- **WHEN** a run in which no process falls past the retention window settles
- **THEN** no installation is reported anywhere

### Requirement: Scope endings and storage loss are propagated

The port SHALL classify a session boundary and the ending of a process's storage scope, as the log
port does, so a layer above learns of both through the port rather than through an implementation.

#### Scenario: A storage scope ending reaches the layer above

- **WHEN** the consensus beneath a replica raises the ending of its storage scope
- **THEN** the port classifies it as such, naming the process
