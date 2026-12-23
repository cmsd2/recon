## ADDED Requirements

### Requirement: A family of children that append shares one record and one sequence

A parent that holds a family of durable children, one per key, where each child keeps metadata and
appends entries, SHALL be able to compose them so that each child's metadata is a keyed part of the
parent's record and each child's entries are a keyed part of the parent's sequence. A child SHALL
read back only its own entries, at the parent's positions, and SHALL compact only its own entries.

One sequence for the whole family, for the reason one sequence is used for a single child: two
sequences have no order between them, and a recovery replaying both would be inventing one.

#### Scenario: Two children of one family read back only their own entries

- **WHEN** children under two keys each append entries through the same parent
- **THEN** each reads back its own entries in order, at the parent's positions, and none of the
  other's

#### Scenario: A child's compaction retires only its own entries

- **WHEN** the child under one key compacts keeping none of its entries
- **THEN** the other child's entries and the parent's own are all still readable, and the parent's
  record holds the compacting child's new part with everything else unchanged
