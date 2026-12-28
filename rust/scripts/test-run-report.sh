#!/usr/bin/env bash
set -euo pipefail
validator="$(dirname "$0")/validate-run-report.sh"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
report="$tmp/report.json"

check() {
  local expected="$1" mode="$2" fixture="$3"
  printf '%s\n' "$fixture" > "$report"
  local actual=fail
  if bash "$validator" "$mode" "$report" > /dev/null 2>&1; then
    actual=pass
  fi
  if [[ "$actual" != "$expected" ]]; then
    printf 'Expected %s, got %s for %s: %s\n' "$expected" "$actual" "$mode" "$fixture" >&2
    exit 1
  fi
  printf 'PASS: %s expects %s: %s\n' "$mode" "$expected" "$fixture"
}

check pass publish '{"status":"published","seconds":{"total":1}}'
check pass preview '{"status":"preview","seconds":{"total":1}}'

# All planned tiers must actually be attempted and have zero eligible stories.
skip='{"status":"no_eligible_story","seconds":{"total":1},"rss":{"feeds_succeeded":1,"feeds_failed":0,"feeds_deadline_exceeded":0},"eligibility":{"eligible_count":0},"selection_policy":{"planned_tiers":[{"name":"primary"},{"name":"score_floor"}]},"selection_tiers":[{"tier":{"name":"primary"},"eligibility":{"eligible_count":0}},{"tier":{"name":"score_floor"},"eligibility":{"eligible_count":0}}],"selected_tier":null}'
for mode in preview publish; do
  check pass "$mode" "$skip"
  check pass "$mode" "$(jq -c '.rss.feeds_failed=2 | .rss.feeds_deadline_exceeded=1' <<< "$skip")"
  check fail "$mode" "$(jq -c '.rss.feeds_succeeded=0' <<< "$skip")"
  check fail "$mode" '{"status":"no_eligible_story","seconds":{"total":1}}'
  check fail "$mode" "$(jq -c '.eligibility.eligible_count=1' <<< "$skip")"
  check fail "$mode" "$(jq -c '.seconds.total="1"' <<< "$skip")"
  check fail "$mode" "$(jq -c '.selection_tiers |= .[0:1]' <<< "$skip")"
  check fail "$mode" "$(jq -c '.selection_tiers[0].eligibility.eligible_count=1' <<< "$skip")"
  check fail "$mode" "$(jq -c '.selected_tier={"name":"primary"}' <<< "$skip")"
  check fail "$mode" "$(jq -c 'del(.selection_policy.planned_tiers)' <<< "$skip")"
  for status in failed rss_collection_failed generation_failed publication_rejected publication_unconfirmed publication_reconciliation_required unknown; do
    check fail "$mode" "{\"status\":\"$status\",\"seconds\":{\"total\":1}}"
  done
  check fail "$mode" 'not json'
done
daily='{"status":"already_published_today","seconds":{"total":1},"daily_publication":{"date_ist":"2026-12-28","post_id":"urn:li:share:123","confirmed":true}}'
check pass publish "$daily"
check fail preview "$daily"
check fail publish "$(jq -c '.daily_publication.confirmed=false' <<< "$daily")"
check fail publish "$(jq -c '.daily_publication.post_id="urn:li:share:"' <<< "$daily")"
check fail publish "$(jq -c 'del(.daily_publication.date_ist)' <<< "$daily")"
check fail publish '{"status":"preview","seconds":{"total":1}}'
check fail preview '{"status":"published","seconds":{"total":1}}'
check fail publish '{"status":"published"}'
rm "$report"
if bash "$validator" publish "$report" > /dev/null 2>&1; then
  echo "Missing report was incorrectly accepted" >&2
  exit 1
fi
echo 'PASS: missing report rejected'
