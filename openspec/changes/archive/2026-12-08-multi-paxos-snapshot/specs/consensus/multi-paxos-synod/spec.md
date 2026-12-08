## ADDED Requirements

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
