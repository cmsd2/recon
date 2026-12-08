## ADDED Requirements

### Requirement: A reconfiguration is submitted through the port

The port SHALL supply a request that submits a new configuration, naming its members, to be decided
like any other command. The state machine SHALL NOT see it: it is the replica's, and it consumes a
slot without taking a position.

#### Scenario: A submitted reconfiguration is applied everywhere at one slot

- **WHEN** a process submits a reconfiguration and the run settles
- **THEN** every member of the old configuration reports the new configuration taking effect at the
  same slot, and no machine applied it

### Requirement: Membership changes are reported through the port

The port SHALL classify a configuration taking effect, with its epoch and members, and this process
leaving the membership. Leaving is the end of a scope and SHALL be reported rather than absorbed.

#### Scenario: A configuration taking effect is reported in slot order

- **WHEN** a reconfiguration decided at slot `s` takes effect at `s + WINDOW`
- **THEN** every process still a member reports it after the command at the last slot of the old
  configuration and before any command of the new one

#### Scenario: A removed process reports leaving

- **WHEN** a reconfiguration that omits this process takes effect and its old configuration is
  retired
- **THEN** it reports leaving, and applies nothing further
