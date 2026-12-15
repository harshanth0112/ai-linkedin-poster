# Rust migration

The Rust CLI is in this directory. Once merged to the default branch, its workflow owns scheduled and manually authorized publishing. The Python workflow is retained for preview-only runs.

## Local preview

Install the pinned Rust toolchain. The poster embeds DejaVu Sans Bold with its redistribution license. Set POSTER_FONT only when you want to use a different local TTF. Run from the repository root so the application can read existing story history.

```powershell
cargo +1.91.1 run --locked --manifest-path rust/Cargo.toml -- preview
cargo +1.91.1 run --locked --manifest-path rust/Cargo.toml -- auth check
cargo +1.91.1 run --locked --manifest-path rust/Cargo.toml -- auth login
```

Set GROQ_API_KEY, GEMINI_API_KEY, CF_ACCOUNT_ID and CF_API_TOKEN locally or in repository secrets for hosted previews. TEXT_PROVIDER supports auto, groq or gemini. IMAGE_PROVIDER=local bypasses the external image service. The preview produces preview.txt, image.jpg and run-report.json. A skipped or failed preview may produce only the report. OAuth login uses the app Client ID, Client Secret and the registered loopback redirect http://localhost:8000/callback. Keep the resulting token file local.

The JPEG uses a 1080 × 1350 portrait layout. It includes the article date, headline, short explainer, illustration, punchline or neutral takeaway, two factual details, and publisher credit. The renderer measures line widths and heights before writing the JPEG.

The caption and poster copy share one structured text response. The report records each provider attempt, elapsed time, and HTTP, timeout, JSON, or validation failure without recording raw model responses. An ordinary push to `codex/rust-migration` runs tests and generates the credential-free `preview-fixture` artifact. To run one hosted dry run on the same branch, include `[rust-preview]` in the message of the latest commit in the push. Dedicated preview branches also opt into provider checks. GitHub's manual dispatch menu requires the workflow on the default branch.

## On-demand dry run

In GitHub, open **Actions → Rust LinkedIn Preview → Run workflow**, select a branch, and leave **dry_run** checked. Choose `auto`, `groq`, or `gemini` for text generation, then start the workflow. It runs the preview command only and cannot publish to LinkedIn. The run uploads `preview.txt`, `image.jpg`, and `run-report.json` as the `preview-hosted` artifact. Configure provider secrets in repository settings first.

The workflow must be merged to the default branch before it appears in the Actions menu. To publish manually, select the default branch and uncheck **dry_run**. The guarded `live-publish` job then generates and publishes a fresh qualifying post; it does not publish a previously generated local preview. Live publishing is unavailable on other branches.

Before enabling live publishing, add `LINKEDIN_TOKEN`, `LINKEDIN_AUTHOR`, and the required text/image provider keys as GitHub Actions secrets. The local `.env` is ignored and is not available to GitHub Actions.

The Rust preview ranks recent technology news across software and developer tools, consumer devices, chips and hardware, cloud and infrastructure, cybersecurity, technology business, and AI. Story recency, source weight, and independent coverage drive selection. The default window is the past 24 hours. The workflow can skip a day if no story qualifies.

## Publishing and recovery

The `rust-preview.yml` workflow owns the 02:30 UTC (8:00 AM IST) schedule and manual dispatch. It sets `LINKEDIN_RUST_LIVE=1` only in the `live-publish` job, which requires the default branch and runs either on schedule or on manual dispatch with **dry_run** unchecked. The binary independently checks the Actions event, default branch, repository, and exact workflow identity. Only that job receives LinkedIn secrets and contents write access. The Python workflow is preview-only and has no publishing schedule.

Reservations live in .linkedin-publications on the remote default branch. A fast-forward push and remote tip verification are required for both the reserved and attempted transitions before LinkedIn post creation. Confirmed posts also update posted.json and post_log.csv. If a remote push fails or a create-post result is unclear, stop. Review the tagged runner log and LinkedIn account activity. Record confirmed along with the post ID and compatible history if the post exists. Change an attempted record to rejected only after confirming no publication occurred. Never delete uncertain state to retry a post.

## Cutover gates

Require fixture parity, Ubuntu CI, a successful hosted Groq and Cloudflare preview, a forced Gemini preview, a credential-free local-image fixture, artifact review, provider timing samples, and a LinkedIn authentication check before merging the schedule cutover. Verify the first scheduled Rust publication by LinkedIn post ID and durable history. For rollback, reconcile ambiguous Rust reservations before restoring a Python publisher.

