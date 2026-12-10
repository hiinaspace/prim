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
  [paging]="rule_paging_no_state_needs_scrolling"
  [opaque]="rule_the_menu_background_is_opaque"
  [room-pages]="rule_the_room_lists_its_members_on_pages"
  [mute-unavailable]="rule_mute_stays_usable_while_voice_is_unavailable"
  [monitor]="rule_monitor_only_where_the_meter_shows"
  [unwired]="rule_unwired_controls_say_so"
  [hud-hysteresis]="rule_hud_hysteresis_a_dip_between_the_thresholds_does_not_flicker"
  [hud-attack]="rule_hud_a_breath_or_a_click_does_not_show_it rule_hud_attack_needs_the_level_to_stay_up"
  [hud-muted-only]="rule_hud_never_for_speech_while_unmuted"
  [hud-fade]="rule_hud_fades_out_after_the_speech_stops"
  [phase-field]="rule_phase_is_the_sessions_word_not_the_text_of_an_error"
  [clip]="rule_clip_a_long_name_is_cut_and_the_full_name_stays_in_the_options"
  [finite]="rule_finite_a_non_number_from_a_slider_emits_nothing"
  [fit-height-live]="rule_fit_height_waits_for_apply"
  [adopt-hold]="rule_adopt_hold_an_old_report_does_not_drag_a_slider_back"
)
bad=0
for rule in inflight latest stale-reply optimistic withdraw stale-snapshot reason slots paging mute-unavailable monitor unwired phase-field clip adopt-hold opaque room-pages hud-hysteresis hud-attack hud-muted-only hud-fade finite fit-height-live; do
  out=$(cargo test $PKG --features "mutant-$rule" --test rules --test props --test panel --test hud --test audio --no-fail-fast 2>&1)
  for t in ${WANT[$rule]}; do
    if echo "$out" | grep -q "^test $t \.\.\. FAILED"; then
      echo "RED   without rule $rule: $t fails"
    else
      echo "NOT RED without rule $rule: $t still passes"; bad=1
    fi
  done
done
if cargo test $PKG --test rules --test props --test panel --test hud --test audio --test fixtures >/dev/null 2>&1; then echo "GREEN with every rule on"; else echo "NOT GREEN with the rules on"; bad=1; fi
exit $bad
