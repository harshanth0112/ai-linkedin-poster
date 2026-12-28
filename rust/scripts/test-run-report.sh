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

for mode in preview publish; do
  check pass "$mode" '{"status":"no_eligible_story","seconds":{"total":1},"rss":{"feeds_succeeded":1,"feeds_failed":0,"feeds_deadline_exceeded":0},"eligibility":{"eligible_count":0}}'
  check pass "$mode" '{"status":"no_eligible_story","seconds":{"total":1},"rss":{"feeds_succeeded":1,"feeds_failed":2,"feeds_deadline_exceeded":1},"eligibility":{"eligible_count":0}}'
  check fail "$mode" '{"status":"no_eligible_story","seconds":{"total":1},"rss":{"feeds_succeeded":0},"eligibility":{"eligible_count":0}}'
  check fail "$mode" '{"status":"no_eligible_story","seconds":{"total":1}}'
  check fail "$mode" '{"status":"no_eligible_story","seconds":{"total":1},"rss":{"feeds_succeeded":1},"eligibility":{"eligible_count":1}}'
  check fail "$mode" '{"status":"no_eligible_story","seconds":{"total":"1"},"rss":{"feeds_succeeded":1},"eligibility":{"eligible_count":0}}'
  for status in failed rss_collection_failed generation_failed publication_rejected publication_unconfirmed publication_reconciliation_required unknown; do
    check fail "$mode" "{\"status\":\"$status\",\"seconds\":{\"total\":1}}"
  done
  check fail "$mode" 'not json'
done
check fail publish '{"status":"preview","seconds":{"total":1}}'
check fail preview '{"status":"published","seconds":{"total":1}}'
check fail publish '{"status":"published"}'
rm "$report"
if bash "$validator" publish "$report" > /dev/null 2>&1; then
  echo "Missing report was incorrectly accepted" >&2
  exit 1
fi
echo 'PASS: missing report rejected'
