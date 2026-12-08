#!/usr/bin/env bash
#
# Safety-evidence guard, for the Synod protocol.
#
# The same instrument as `check-durability-tests.sh`, pointed at a different claim. A durability
# test that passes when storage is wiped is reading the network; an agreement test that passes when
# the leader stops honouring what the majority told it is reading nothing at all. Agreement admits
# the substitution particularly easily: "at most one proposal is chosen per slot" is satisfied by a
# run that chooses nothing, and "no two processes disagree" by a run with one settled leader —
# whatever the code underneath does. So the way to know a safety test is evidence is to break the
# thing it claims to protect and require the red.
#
# Two mutations, each removing exactly one clause the argument in §2.4 of *Paxos Made Moderately
# Complex* rests on, and each leaving everything else working so that a failure names one cause:
#
#   synod-ignore-pmax             the leader proposes what it set out to propose, rather than the
#                                 highest-ballot pvalue the majority reported. This is the step the
#                                 whole safety argument rests on, so a suite that survives it is
#                                 not testing agreement.
#   synod-accept-below-promise    an acceptor accepts under a ballot it has already superseded, and
#                                 answers as though it had not. Invariant A1 is untouched, so
#                                 exactly one invariant is removed. Without the promise, two
#                                 majorities need not agree.
#   synod-skip-collected          a leader treats a slot below an acceptor's collection watermark
#                                 as free rather than skipping it. §4.2 warns of exactly this — "we
#                                 must prevent other leaders from mistakenly concluding that the
#                                 acceptors have not accepted any pvalues for the garbage-collected
#                                 slots" — because after collection an acceptor's silence about a
#                                 slot means one of two things and only the watermark tells them
#                                 apart. Reading it as free puts a second command up for a slot
#                                 already decided.
#   synod-vote-before-answered    a recovered process answers phase one and phase two at once,
#                                 rather than waiting for every member to answer its announcement.
#                                 §4.3: a process whose disk silently lost an acknowledged write
#                                 would then vote with a promise it no longer holds, and where its
#                                 stale vote lands in the intersection of two majorities the slot
#                                 splits. The wait is what turns a lost write into a detected one.
#   synod-rerun-forgets-commanded a leader that reruns phase one under its own ballot, after the
#                                 phase-two escalation, lets pmax replace what it already commanded
#                                 under that ballot. Invariant C1 then fails: two different commands
#                                 go out under one ⟨ballot, slot⟩, and a later leader breaking the
#                                 tie between them can choose a second value for a decided slot.
#
# Registered per mutation rather than in one list, because the two are evidence for different
# clauses and a test that cannot detect one may be perfectly good evidence for the other. What the
# guard forbids is a registered test staying green: that means the property it names is not the
# property it checks.
#
# Adding a safety test: run this, see it named under "detects it but is not registered", and add
# it under the mutation it caught. Losing a name from the failures is the guard firing.
#
# Not part of ./scripts/check.sh: it rebuilds the crate under each feature and runs a suite under
# each. Run it when touching `multi_paxos_synod.rs`, `multi_paxos_replica.rs`, or their suites.
#
# Usage: ./scripts/check-safety-tests.sh

set -euo pipefail
cd "$(dirname "$0")/.."

SUITE=multi_paxos_synod

# Every test that must go red when the leader ignores what the majority reported.
REGISTERED_ignore_pmax=$(cat <<'NAMES'
a_later_ballot_proposes_what_an_earlier_majority_accepted
a_majority_that_has_taken_up_a_ballot_cannot_afterwards_accept_a_lower_one
a_scout_keeps_the_highest_ballot_reported_for_a_slot_not_the_last_one_to_arrive
a_slot_decided_twice_is_announced_twice_and_names_one_command
a_value_chosen_under_a_crashed_leader_is_what_its_successor_proposes
at_most_one_proposal_is_chosen_per_slot_under_competing_ballots
duelling_leaders_are_permitted_to_choose_nothing
safety_holds_across_a_sweep_of_seeds
NAMES
)

# Every test that must go red when an acceptor accepts below its own promise.
#
# The second name is §4.1's: with the acceptor keeping one pvalue per slot and no comparison of its
# own, the promise is the *only* thing keeping a superseded ballot out of the record. That makes
# what used to be a claim about replies a claim about stored state too, and it is registered here
# because the mutation is exactly what would break it.
REGISTERED_accept_below_promise=$(cat <<'NAMES'
a_majority_that_has_taken_up_a_ballot_cannot_afterwards_accept_a_lower_one
an_acceptors_record_for_a_slot_only_ever_moves_up
NAMES
)

out=$(mktemp)
trap 'rm -f "$out"' EXIT
fail=0

audit() {
    local feature=$1 registered=$2 suite=${3:-$SUITE}

    echo
    echo "Running the $suite suite with --features $feature ..."
    # The suite is expected to fail; a non-zero status is the point. What would be an error is
    # failing to build, which is why the compiler's own complaints are still surfaced.
    cargo test -p recon-protocols --features "$feature" --test "$suite" --no-fail-fast \
        >"$out" 2>&1 || true

    if grep -qE '^error\[|^error: could not compile' "$out"; then
        echo "FAIL: the suite did not build under $feature"
        grep -E '^error\[|^error: could not compile' "$out" | head -20
        fail=1
        return
    fi
    if ! grep -q '^test result:' "$out"; then
        echo "FAIL: no suite ran under $feature, so nothing was measured"
        tail -20 "$out"
        fail=1
        return
    fi

    local detected
    detected=$(grep -E '^test .* FAILED$' "$out" | sed 's/^test //; s/ \.\.\. FAILED$//' | sort -u)
    registered=$(echo "$registered" | sort -u)

    local missing extra
    missing=$(comm -23 <(echo "$registered") <(echo "$detected"))
    if [ -n "$missing" ]; then
        echo
        echo "FAIL: registered as safety evidence for $feature, but passed with the clause removed."
        echo "      Each of these names a property the mutation genuinely breaks, and would not"
        echo "      have noticed. What it is really asserting is something weaker."
        echo "$missing" | sed 's/^/  - /'
        fail=1
    fi

    extra=$(comm -13 <(echo "$registered") <(echo "$detected"))
    if [ -n "$extra" ]; then
        echo
        echo "NOTE: detects $feature but is not registered. Add it if safety is the claim:"
        echo "$extra" | sed 's/^/  + /'
    fi

    if [ -z "$missing" ]; then
        echo "  all $(echo "$registered" | wc -l | tr -d ' ') registered tests noticed $feature"
    fi
}

# Every test that must go red when a leader proposes into a collected slot.
REGISTERED_skip_collected=$(cat <<'NAMES'
agreement_holds_across_a_collection
a_leader_does_not_propose_for_a_slot_an_acceptor_has_collected
NAMES
)

# Every test that must go red when a recovered process votes before every member has answered.
#
# The wait, not detection, is what these pin. `a_detected_process_does_not_break_agreement` is
# deliberately absent: a witness still catches the truncated process and stops it whether or not it
# waited, so that test survives the mutation — it is evidence for detection, registered elsewhere,
# not for the wait. What the mutation actually removes is the learner state, and the test below
# reads it directly: a process kept a learner by a member gone for good must not be voting.
REGISTERED_vote_before_answered=$(cat <<'NAMES'
a_member_gone_for_good_keeps_a_recovered_process_a_learner
NAMES
)

# Every test that must go red when a rerun of phase one under the leader's own ballot forgets what
# it already commanded under that ballot. Found by writing the proof of agreement, which needs C1 as
# a hypothesis and could not discharge it on this path; no earlier mutation could have caught it,
# because the clause did not exist to be removed.
REGISTERED_rerun_forgets_commanded=$(cat <<'NAMES'
a_leader_rerunning_phase_one_under_its_own_ballot_never_commands_a_second_value_for_a_slot
NAMES
)

audit synod-ignore-pmax "$REGISTERED_ignore_pmax"
audit synod-accept-below-promise "$REGISTERED_accept_below_promise"
audit synod-skip-collected "$REGISTERED_skip_collected"
audit synod-vote-before-answered "$REGISTERED_vote_before_answered"
audit synod-rerun-forgets-commanded "$REGISTERED_rerun_forgets_commanded"

# Every test that must go red when a reconfiguration takes effect at the slot after it rather than
# `WINDOW` slots later. That window is the whole argument for running configurations with different
# acceptors: without it the old configuration may already hold a proposal for a slot the new one now
# owns, and both decide it. The test holds back the old configuration's decision for that slot from
# one replica, which is the schedule the seeded suites never happen to produce.
REGISTERED_reconfigure_at_once=$(cat <<'NAMES'
two_configurations_never_decide_one_slot
NAMES
)

audit replica-reconfigure-at-once "$REGISTERED_reconfigure_at_once" multi_paxos_replica

echo
if [ "$fail" -ne 0 ]; then
    echo "FAIL: safety evidence"
    exit 1
fi
echo "PASS: every registered test goes red when the clause it depends on is removed"
