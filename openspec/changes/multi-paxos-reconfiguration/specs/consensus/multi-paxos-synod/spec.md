## RENAMED Requirements

- FROM: `### Requirement: The membership is fixed for the run`
- TO: `### Requirement: The membership is fixed for the instance`

## MODIFIED Requirements

### Requirement: The membership is fixed for the instance

The set of acceptors SHALL be fixed when an instance is created, and this capability SHALL NOT add or
remove one. Majorities are counted over that set, and the argument that two majorities intersect is
what makes one proposal per slot hold.

Membership changes by creating a new instance, not by changing one. The replica above creates an
instance per configuration and routes each slot to the instance of the configuration that owns it,
so a slot is only ever decided by one instance and no intersection between two instances' acceptor
sets is needed. The module SHALL state that its membership is the instance's and that changing it
is the replica's, through reconfiguration.

#### Scenario: The acceptor set does not change

- **WHEN** an instance runs, with or without crashes
- **THEN** the set of acceptors majorities are counted over is the one it was created with

#### Scenario: Two instances with different acceptors run side by side

- **WHEN** a process holds instances for two configurations, each deciding its own slots
- **THEN** each counts majorities over its own acceptors, and neither receives a proposal for a slot
  the other owns

### Requirement: A recovered process announces its storage and does not vote until every member has answered

On recovery, and again whenever a session with a member is established, a process SHALL announce
the number of writes its storage has acknowledged. Every member SHALL keep the highest count it has
seen from each peer — always in memory, and in its own durable record whenever it writes that record
for any other reason — and SHALL answer an announcement with the count it holds for the announcer.

A recovered process SHALL NOT answer a `p1a` or a `p2a`, and SHALL NOT take up a ballot, until every
member of the instance's configuration has answered its announcement. Until then it receives and
learns, and answers catch-up requests from what it holds.

The wait is for every member and not a majority because the only witness to a lost write may be a
single leader that holds this process's promise or accept and has not yet completed a majority with
it. A member that never answers keeps the recovered process a learner in that instance; the module
SHALL state that a member gone for good while another recovers costs that recovery its vote until a
reconfiguration removes the member, and that the replica's reconfiguration is the remedy.

#### Scenario: A recovered process with an honest store resumes after one round of answers

- **WHEN** a process restarts with every write acknowledged and every member answers its
  announcement with a count at or below its own
- **THEN** it resumes voting, having answered nothing in between

#### Scenario: A recovered process does not vote before the answers arrive

- **WHEN** a process restarts and a `p2a` reaches it before some member has answered its
  announcement
- **THEN** it does not answer the `p2a`, and answers it once every member has

#### Scenario: A member gone for good keeps a recovered process a learner

- **WHEN** one member has crashed for good and another restarts
- **THEN** the restarted process never votes in that instance, the survivors still decide if they
  are a majority without it, and the module documents this as the stated cost and its remedy

#### Scenario: A member's memory of a peer's count survives its own restart

- **WHEN** a member has seen a count from a peer, then written its own record for any reason, then
  crashed and restarted with its state
- **THEN** the count it answers the peer with is at least the one it had written
