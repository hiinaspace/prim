#!/usr/bin/env bash
# Red before green, in one run: for each rule, build prim-view with that rule's mutant feature
# (the rule switched off) and require the rule's test to FAIL. Then the normal build must pass.
#   tools/ui-mockup/red-check.sh        (from the repo root; needs cargo)
set -u
cd "$(dirname "$0")/../.."
PKG="${PKG:--p prim-view}"
declare -A WANT=(
  [inflight]="rule_inflight_one_request_per_toggle invariants_hold_over_any_event_sequence"
  [latest]="rule_latest_wins_after_the_answer"
  [stale-reply]="rule_stale_reply_is_dropped"
  [optimistic]="rule_no_flicker_value_follows_the_owner_only invariants_hold_over_any_event_sequence"
  [withdraw]="rule_withdraw_unconfirmed_unmute_after_1_5_s rule_withdraw_covers_undeafen_but_never_a_mute"
  [stale-snapshot]="rule_stale_snapshot_means_voice_unavailable invariants_hold_over_any_event_sequence"
  [reason]="rule_disabled_reason_every_disabled_node_has_one invariants_hold_over_any_event_sequence"
  [slots]="rule_slots_layout_is_identical_in_every_state invariants_hold_over_any_event_sequence"
)
bad=0
for rule in inflight latest stale-reply optimistic withdraw stale-snapshot reason slots; do
  out=$(cargo test $PKG --features "mutant-$rule" --test rules --test props --no-fail-fast 2>&1)
  for t in ${WANT[$rule]}; do
    if echo "$out" | grep -q "^test $t \.\.\. FAILED"; then
      echo "RED   without rule $rule: $t fails"
    else
      echo "NOT RED without rule $rule: $t still passes"; bad=1
    fi
  done
done
if cargo test $PKG --test rules --test props --test fixtures >/dev/null 2>&1; then echo "GREEN with every rule on"; else echo "NOT GREEN with the rules on"; bad=1; fi
exit $bad
