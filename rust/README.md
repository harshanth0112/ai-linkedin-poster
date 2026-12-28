# Rust migration

The Rust CLI is in this directory. Once merged to the default branch, its workflow owns scheduled and manually authorized publishing. The Python workflow is retained for preview-only runs.

## Local preview

Install the pinned Rust toolchain. The poster embeds DejaVu Sans Bold with its redistribution license. Set POSTER_FONT only when you want to use a different local TTF. Run from the repository root so the application can read existing story history.

```powershell
cargo +1.91.1 run --locked --manifest-path rust/Cargo.toml -- preview
cargo +1.91.1 run --locked --manifest-path rust/Cargo.toml -- auth check
cargo +1.91.1 run --locked --manifest-path rust/Cargo.toml -- auth login
```

Set GROQ_API_KEY, GEMINI_API_KEY, CF_ACCOUNT_ID and CF_API_TOKEN locally or in repository secrets for hosted previews. TEXT_PROVIDER supports auto, groq, gemini or cloudflare. IMAGE_PROVIDER=local bypasses the external image service. The preview produces preview.txt, image.jpg and run-report.json. A skipped or failed preview may produce only the report. OAuth login uses the app Client ID, Client Secret and the registered loopback redirect http://localhost:8000/callback. Keep the resulting token file local.

The LinkedIn text caption aims for 1000–1550 characters including hashtags (validated range 600–1700, before the source). It explains what happened, why it matters, practical implications, a useful takeaway, a discussion question, and a final line targeting 10–12 relevant, distinct hashtags. At least 10 distinct hashtags are mandatory: case-insensitive duplicates, bare hashes and numeric-only fragments do not count. A shortfall triggers the existing validation/correction and fallback path, never padding with fabricated tags. Each successful bundle records `caption_hashtag_count` in the run report. Unsupported metrics, technical details, and unverified claims must not be invented. The application appends the selected article URL as `Source: https://…` directly in the caption, and checks the final escaped commentary length before rendering or publishing. Preview text and the live post use the same caption; the Rust workflow does not add a separate source comment.

The JPEG keeps the 1080 × 1350 portrait layout but has a larger illustration area, a brief factual headline (70 characters maximum), and exactly one short witty reaction or neutral takeaway (52 characters maximum), plus date and publisher credit. Detailed explanations and facts belong in the caption, not the image. Sensitive topics use a neutral takeaway. The renderer measures line widths and heights before writing the JPEG.

The caption and poster copy share one structured text response. Auto mode tries Groq (catalog-validated models), Gemini, then Cloudflare Workers AI text generation using the existing Cloudflare credentials. Forced provider modes do not silently fall back to another provider. Defaults (up to three distinct models per provider, in order) can be overridden using local environment variables or GitHub Actions repository variables:

| Variable | Default |
|---|---|
| GROQ_MODELS | qwen/qwen3.8-27b,openai/gpt-oss-20b |
| GEMINI_MODELS | gemini-3.5-flash,gemini-3.1-flash-lite |
| CF_TEXT_MODELS | @cf/google/gemma-4-26b-a4b-it,@cf/qwen/qwen3.8-27b |

A 120-second global generation deadline, 24 HTTP-request cap, per-provider/model time budgets, and bounded retries prevent unbounded runs. Temporary 408/500/502/503/504 responses and connection/timeout failures can retry with 1s/2s exponential backoff plus jitter. HTTP 429 respects Retry-After (60 seconds when absent): only one short retry is allowed if the cooldown is at most three seconds and the budget permits; otherwise the provider is skipped while the cooldown is active. Authentication failures block that provider for the run; invalid/retired models do not block other models. Validation failures can get one correction request. All providers use the same strict caption/poster validation. Cloudflare inference may consume account quota/credits; model availability and token permissions are account-specific.

If no provider produces a valid bundle, the run fails with `generation_failed` (not a no-news skip), without uploading or creating a LinkedIn post. The report includes `generation_http_requests`, selected `caption_model`/`concept_model` on success, and safe diagnostic reasons including cooldowns and retry delays. No raw AI responses, request headers, or secrets are logged. The report records each provider attempt, elapsed time, and HTTP, timeout, JSON, or validation failure without recording raw model responses. The credential-free Rust PR workflow runs tests and renders the `content-layout-preview` fixture. To run one hosted dry run on the same branch, include `[rust-preview]` in the message of the latest commit in the push. Dedicated preview branches also opt into provider checks. GitHub's manual dispatch menu requires the workflow on the default branch.

## On-demand dry run

In GitHub, open **Actions → Rust LinkedIn Preview → Run workflow**, select a branch, and leave **dry_run** checked. Choose `auto`, `groq`, `gemini`, or `cloudflare` for text generation, then start the workflow. It runs the preview command only and cannot publish to LinkedIn. The run uploads `preview.txt`, `image.jpg`, and `run-report.json` as the `preview-hosted` artifact. Configure provider secrets in repository settings first.

The workflow must be merged to the default branch before it appears in the Actions menu. To publish manually, select the default branch and uncheck **dry_run**. The guarded `live-publish` job then generates and publishes a fresh qualifying post, including an additional distinct post on a day that already has a confirmed post. It does not publish a previously generated local preview or repost an already-published story. Live publishing is unavailable on other branches. Each explicitly live dispatch can create at most one additional post; the scheduled run still permits at most one confirmed publication per IST date.

Before enabling live publishing, add `LINKEDIN_TOKEN`, `LINKEDIN_AUTHOR`, and the required text/image provider keys as GitHub Actions secrets. The local `.env` is ignored and is not available to GitHub Actions.

The Rust preview ranks recent technology news across software and developer tools, consumer devices, chips and hardware, cloud and infrastructure, cybersecurity, technology business, and AI. Story recency, source weight, and independent coverage drive selection. At the scheduled **8:00 AM IST (02:30 UTC)** run, RSS is fetched once for up to 48 hours, under the existing four-second collection deadline, then selection tries these tiers in order:

| Tier | Window | Minimum score |
|---|---:|---:|
| Primary | 24 hours | 6.7 |
| Expanded window | 48 hours | 6.7 |
| Relaxed score | 48 hours | 6.4 |
| Score floor | 48 hours | 6.0 |

Each new window recomputes ranking and corroboration using only entries within that window. The primary score therefore remains identical to the original 24-hour ranking; recency bonuses for the widened window use the 48-hour horizon. The first tier with an eligible article wins; score-only tiers reuse the expanded ranking. The same corroboration requirement and URL/topic history check apply to every tier. At most two candidates from the winning tier are tried for generation, and the minimum 10 distinct hashtags and source-link validation remain mandatory. Provider failures do not cause score relaxation.

Local configuration: `NEWS_WINDOW_HOURS` defaults to 24; `NEWS_FALLBACK_WINDOW_HOURS` defaults to 48 (or the primary window if larger). Windows are bounded at 168 hours and fallback cannot be shorter than primary. `MIN_SCORE` defaults to 6.7; `MIN_SCORE_FLOOR` defaults to 6.0. An explicitly set `MIN_SCORE` remains the floor unless `MIN_SCORE_FLOOR` is also set. Setting the fallback equal to the primary and the floor equal to the primary score disables the adaptive tiers. Default live runs retain corroboration; fallback never turns it off.

The workflow can still skip a day if no story qualifies. A normal `no_eligible_story` is a successful skip when at least one configured RSS feed was fetched and parsed successfully and all planned tiers were exhausted with no eligible articles. It does not create a caption, image, publication reservation, or LinkedIn post. Partial feed failures are recorded and flagged as a warning; if all feeds fail or exceed the collection deadline, the run fails with `rss_collection_failed`. Generation, authorization, and publishing failures remain errors.

The `run-report.json` always records the final outcome and elapsed time for completed runs. After RSS collection it includes:

- `selection_policy`: primary/fallback windows, score floor, effective final window and score, planned tiers, corroboration setting, and generation-attempt limit.
- `selection_tiers`: eligibility and deduplication counters for each attempted tier; `selected_tier` identifies the winning tier or is null when all tiers are exhausted.
- `rss`: configured/succeeded/failed/deadline-exceeded feeds; per-feed HTTP status or safe failure category; entry counts (20-entry cap, missing date, stale relative to the maximum collection window, future, missing title/link, invalid link, accepted); URL/topic deduplication and ranked counts for the final attempted tier.
- `eligibility`: first rejection by minimum score, corroboration, or history, plus the total eligible count and selected generation candidates. Counts are mutually exclusive, so rejected + eligible = ranked count; legitimate skipped reports have zero eligible candidates.

If the job skips, open its diagnostic artifact and inspect these fields before modifying the news window or quality policy. The credential-free `Rust PR tests` workflow runs on Rust-related pull requests to main; it runs Cargo tests, report-validator fixtures, and a credential-free local rendering example. The example uploads a sample caption and poster as the `content-layout-preview` artifact; it never calls an API or publishes.

## Publishing and recovery

The `rust-preview.yml` workflow owns the 02:30 UTC (8:00 AM IST) schedule and manual dispatch. It sets `LINKEDIN_RUST_LIVE=1` only in the `live-publish` job, which requires the default branch and runs either on schedule or on manual dispatch with **dry_run** unchecked. The binary independently checks the Actions event, default branch, repository, and exact workflow identity. Only that job receives LinkedIn secrets and contents write access. The Python workflow is preview-only and has no publishing schedule.

For scheduled live runs, a valid confirmed receipt for the current IST date yields `already_published_today` before RSS or AI generation; the report includes the receipt and LinkedIn URL. An explicitly live manual dispatch from the default branch (unchecked dry_run) bypasses only that confirmed same-day limit. A distinct, independently corroborated article must still qualify through the adaptive news tiers. URL/topic history is rechecked before reserving. Preview mode is unaffected and can still generate a new eligible preview. Reserved same-day or uncertain attempts are not bypassed; remote-tip verification, the legacy Python reservation guard, story reservations, content validation, and all publication transition checks remain active. The report records `publication_policy` as `manual_distinct_story` or `scheduled_once_per_day`. Reservations live in .linkedin-publications on the remote default branch. A fast-forward push and remote tip verification are required for both the reserved and attempted transitions before LinkedIn post creation. Confirmed posts also update posted.json and post_log.csv. If a remote push fails or a create-post result is unclear, stop. Review the tagged runner log and LinkedIn account activity. Record confirmed along with the post ID and compatible history if the post exists. Change an attempted record to rejected only after confirming no publication occurred. Never delete uncertain state to retry a post.

## Cutover gates

Require fixture parity, Ubuntu CI, a successful hosted Groq and Cloudflare preview, a forced Gemini preview, a credential-free local-image fixture, artifact review, provider timing samples, and a LinkedIn authentication check before merging the schedule cutover. Verify the first scheduled Rust publication by LinkedIn post ID and durable history. For rollback, reconcile ambiguous Rust reservations before restoring a Python publisher.

