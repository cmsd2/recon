## ADDED Requirements

### Requirement: Membership changes are reported through the port

The port SHALL classify a configuration taking effect, with its epoch and members, and this process
leaving the membership, as indications of their own. A log whose membership never changes never
raises either; the two transcriptions behind this port are such logs.

Leaving is the end of a scope, the process's membership, and SHALL be reported rather than absorbed:
a layer above that kept appending through a process that has left would see nothing ordered and no
reason why.

#### Scenario: A log replica that is removed reports leaving

- **WHEN** a reconfiguration that omits this process takes effect and its old configuration is
  retired
- **THEN** the port classifies the leaving as such, after every position this process applied

#### Scenario: The transcriptions raise neither

- **WHEN** the shared log suite runs against the two transcriptions
- **THEN** no membership indication is classified
