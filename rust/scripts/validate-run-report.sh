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
      .eligibility.eligible_count == 0))
' "$report" > /dev/null

if jq -e '(.rss.feeds_failed + .rss.feeds_deadline_exceeded) > 0' "$report" > /dev/null; then
  echo "::warning::Some RSS feeds failed or exceeded the deadline; see run-report.json for details."
fi

if jq -e '.status == "no_eligible_story"' "$report" > /dev/null; then
  echo "::notice::No eligible story found. Skipped successfully; no LinkedIn post created."
fi
