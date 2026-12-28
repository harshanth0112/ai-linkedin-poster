#!/usr/bin/env bash
# Run only after the Rust command has returned successfully. Never mask its exit code.
set -euo pipefail

mode="${1:?Specify preview or publish}"
report="${2:-run-report.json}"
case "$mode" in
  preview) expected=preview ;;
  publish) expected=published ;;
  *) echo "Invalid validation mode" >&2; exit 1 ;;
esac

# The normal no-news path requires evidence of a functioning RSS collection.
# Missing, malformed, rejected or ambiguous reports are not successful outcomes.
jq -e --arg expected "$expected" '
  (.seconds.total | type == "number") and
  ( .status == $expected or
    (.status == "no_eligible_story" and
      (.rss.feeds_succeeded | type == "number" and . > 0) and
      .eligibility.eligible_count == 0 and
      (.selection_tiers | type == "array" and length > 0 and all(.[]; .eligibility.eligible_count == 0)) and
      ((.selection_tiers | map(.tier)) == .selection_policy.planned_tiers) and
      .selected_tier == null) or
    ($expected == "published" and .status == "already_published_today" and
      .daily_publication.confirmed == true and
      (.daily_publication.date_ist | type == "string" and test("^[0-9]{4}-[0-9]{2}-[0-9]{2}$")) and
      (.daily_publication.post_id | type == "string" and test("^urn:li:(share|ugcPost):[0-9]+$"))))
' "$report" > /dev/null

if jq -e '(.rss.feeds_failed + .rss.feeds_deadline_exceeded) > 0' "$report" > /dev/null; then
  echo "::warning::Some RSS feeds failed or exceeded the deadline; see run-report.json for details."
fi

if jq -e '.status == "no_eligible_story"' "$report" > /dev/null; then
  echo "::notice::All selection tiers exhausted. No eligible story found; skipped successfully."
fi

if jq -e '.status == "already_published_today"' "$report" > /dev/null; then
  echo "::notice::A confirmed LinkedIn post already exists for today (IST); no additional post created."
fi
