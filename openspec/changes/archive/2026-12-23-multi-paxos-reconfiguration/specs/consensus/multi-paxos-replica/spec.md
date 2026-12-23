## MODIFIED Requirements

### Requirement: A process proposes only within a bounded window ahead of what it has applied

A process SHALL NOT propose for a slot more than a configured window beyond the slot it has applied
to.

This is Invariant R5, and its reason now applies. A configuration decided in slot `s` does not take
effect until slot `s + WINDOW`, so a process that has applied below `s` does not yet know the
configuration of any slot from `s + WINDOW` on, and SHALL NOT propose for one. That is what
guarantees an old configuration never receives a proposal for a slot the new one owns, and so what
lets the two run with different acceptors. The guard also bounds how far the pipeline runs ahead,
and the module SHALL state both reasons.

#### Scenario: Proposals stop at the window

- **WHEN** decisions stop arriving and requests continue to be appended
- **THEN** the process proposes no further than the window ahead of what it has applied, and holds
  the remaining requests

#### Scenario: The window reopens when the sequence advances

- **WHEN** the missing decisions arrive and the sequence is extended
- **THEN** the held requests are proposed

#### Scenario: Without the delay, the same schedule breaks agreement

- **WHEN** a reconfiguration is made to take effect at its own slot rather than `WINDOW` slots later,
  in a schedule where proposals for later slots are already in flight to the old configuration
- **THEN** two proposals are chosen for one slot, which is what the safety-evidence guard compiles
  this mutation to demonstrate

## ADDED Requirements

### Requirement: A reconfiguration is a command, taking effect a window later

A reconfiguration SHALL name the members of a new configuration and SHALL be proposed and decided in
a slot like any other command. If it is decided in slot `s`, the new configuration SHALL own every
slot from `s + WINDOW` on, and the old one every slot before. Applying a reconfiguration SHALL be
written to the replica's record before anything reveals it, SHALL consume a slot, SHALL take no
position, and SHALL NOT reach the state machine.

A configuration SHALL be a set of member processes, each colocated as §4.4 has it: a replica, a
leader and an acceptor. A configuration SHALL have an epoch, one greater than the configuration it
replaces.

#### Scenario: Every member sees the same configuration own the same slots

- **WHEN** a reconfiguration is decided and the run settles
- **THEN** every process that applied it agrees on its epoch, its members, and the first slot it owns

#### Scenario: A reconfiguration survives a restart

- **WHEN** a process applies a reconfiguration, crashes with every write acknowledged, and restarts
- **THEN** it holds the same configurations, owning the same slots

### Requirement: Each configuration runs its own consensus instance

The replica SHALL hold one consensus instance per configuration still in use, whose acceptors are
that configuration's members, and SHALL send each proposal to the instance of the configuration that
owns its slot. A new configuration's instance SHALL start fresh: new acceptors, new ballots, its own
collection watermark and its own leader detector.

This is safe because of the window: no proposal for a slot the new configuration owns ever reaches
the old one, so no slot is decided by two instances and no intersection between their acceptor sets
is needed. The module SHALL state this argument beside the code that routes a slot.

#### Scenario: Agreement holds across a reconfiguration under competing leaders

- **WHEN** a reconfiguration replacing a member is decided while proposals are in flight, the old
  configuration's leadership changes during the window, and the run is checked after every event
- **THEN** no slot has two proposals chosen, and every slot from `s + WINDOW` on is decided by the
  new configuration's instance

#### Scenario: Old and new configurations decide their own slots side by side

- **WHEN** slots below `s + WINDOW` are still undecided as the new configuration begins
- **THEN** both instances run, and each decides only the slots its configuration owns

### Requirement: The window is flushed after a reconfiguration

While a later configuration is waiting for its first slot, the replica colocated with the active
leader of the configuration that owns the next slot to apply SHALL propose a no-op for each slot
before that first slot holding neither a proposal nor a decision there, so the new configuration
takes effect without waiting for traffic that may never come. It SHALL do so when the
reconfiguration is applied and again on every sweep, because the leader that applied it may crash
inside the window and whoever leads next must fill what is left. A no-op SHALL consume a slot, take
no position, and not reach the state machine.

#### Scenario: A reconfiguration takes effect in a run with nothing else submitted

- **WHEN** a reconfiguration is submitted and nothing else is
- **THEN** the new configuration takes effect, and the slots between the reconfiguration and
  `s + WINDOW` are filled with no-ops

#### Scenario: A new leader fills what a crashed one left

- **WHEN** the old configuration's leader crashes inside the window, with slots before the new
  configuration's first still empty
- **THEN** the old configuration's next leader fills them, and the new configuration takes effect

#### Scenario: Flushing costs at most the window

- **WHEN** a reconfiguration is applied in a quiet run
- **THEN** at most `WINDOW − 1` no-ops are decided for it

### Requirement: An old configuration is retired once nothing needs it

A replica SHALL retire a configuration's instance once it has applied every slot that configuration
owns and a collection watermark has passed the last of them, so that at least `f + 1` replicas hold
every decision it made. The watermark MAY be the instance's own or a later configuration's: a process
recovering into an old configuration that everybody else has retired hears no report in it, and its
own watermark there may never move again. Retiring SHALL drop the instance and retire its durable
record and accepts by compaction.

Retiring needs only `f + 1` members to have applied the old configuration's last slot, so a member
may still be behind, and one that missed the reconfiguration's own decision knows no other
configuration to speak. A replica SHALL therefore answer a request it receives in a configuration it
has retired — a re-proposal or a catch-up, not a heartbeat or a report — with the decisions it still
holds from the slot named, or with a snapshot, tagged with the retired configuration so the laggard
can hear it. The replica's space SHALL then be bounded by the configurations in
use, not by the number of reconfigurations the run has made.

#### Scenario: Retired instances do not accumulate

- **WHEN** a run makes several reconfigurations in turn and settles
- **THEN** each process holds instances only for configurations it still needs, and its store holds
  no accept of a retired one after collection

#### Scenario: A process recovering into a retired configuration retires it too

- **WHEN** a member crashes inside the window, recovers with the old configuration's instance, and
  the others have since retired that configuration
- **THEN** its old instance is retired once a later configuration's watermark passes the old one's
  last slot

#### Scenario: A gap is a reason to ask

- **WHEN** a replica holds decisions above a slot it has not heard decided, because a session ending
  took that decision, and the configuration that decided it has been retired elsewhere
- **THEN** it asks a peer for the decisions from that slot, and is answered

#### Scenario: A retired configuration still answers a laggard

- **WHEN** a member of both configurations missed the reconfiguration's decision, and the others
  have retired the old configuration
- **THEN** its re-proposals and catch-up requests in the old configuration are answered with the
  decisions still held or a snapshot, it learns the new configuration, and it takes part in it

#### Scenario: A configuration is not retired before its decisions are held widely enough

- **WHEN** a replica has applied every slot of an old configuration but fewer than `f + 1` of that
  configuration's members have reported applying them
- **THEN** the instance is kept

### Requirement: A dead member is replaced, releasing a recovering one

A recovering process SHALL wait, before voting in an instance, only for the members of that
instance's configuration. A reconfiguration that removes a member gone for good SHALL therefore let a
process that was a learner because of that member vote in the new configuration.

#### Scenario: Removing a dead member releases a recovering acceptor

- **WHEN** one member has crashed for good, another restarts and stays a learner waiting for its
  answer, and a reconfiguration replacing the dead member takes effect
- **THEN** the restarted process votes in the new configuration's instance, and slots the new
  configuration owns are decided with it

### Requirement: A process joins through a snapshot and leaves by reporting it

A process started as a joiner SHALL be given the configuration it is joining, SHALL catch up through
a snapshot from that configuration's members, and SHALL take part as a member from the first slot
that configuration owns. Messages for a configuration a process does not yet know SHALL be ignored,
and the sender's retry is what delivers them later.

A process absent from every configuration it still needs SHALL report leaving, as the ending of its
membership scope, and SHALL apply nothing further. It SHALL keep serving the old configuration's
slots until that configuration is retired.

#### Scenario: A joiner catches up and takes part

- **WHEN** a reconfiguration adds a new process, which is started as a joiner with the new
  configuration
- **THEN** it installs a snapshot, applies every command from the snapshot on, votes in the new
  configuration's instance, and holds the same state as the other members

#### Scenario: A removed process leaves only after its old configuration is done

- **WHEN** a reconfiguration removes a live process
- **THEN** it keeps voting in the old configuration until that configuration is retired, then
  reports leaving and applies nothing further

#### Scenario: Joining is tested with the other redundancies removed

- **WHEN** the joining test runs
- **THEN** the joiner's store starts empty, so everything it holds afterwards is shown to come from
  the snapshot and the decisions after it

### Requirement: A reconfiguration's cost is an identity

The work a reconfiguration costs SHALL be stated and asserted: one write per reconfiguration
applied, at most `WINDOW − 1` no-ops, one phase one for the new configuration's first leader, one
compaction per configuration retired; and the send rate of a settled run after several
reconfigurations SHALL be flat in time.

#### Scenario: A reconfiguration costs what the algorithm needs

- **WHEN** a quiet run applies one reconfiguration and settles
- **THEN** each process's writes, compactions and no-ops for it equal the stated function

#### Scenario: The send rate stays flat after reconfigurations

- **WHEN** a run makes several reconfigurations, settles, and continues
- **THEN** the send rate does not grow over successive windows
