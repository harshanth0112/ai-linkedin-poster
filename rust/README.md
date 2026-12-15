# Rust migration

The Rust CLI is in this directory. The existing Python production workflow remains the sole scheduled publisher. Rust uses a separate, read-only preview workflow.

## Local preview

Install the pinned Rust toolchain. The poster embeds DejaVu Sans Bold with its redistribution license. Set POSTER_FONT only when you want to use a different local TTF. Run from the repository root so the application can read existing story history.

```powershell
cargo +1.91.1 run --locked --manifest-path rust/Cargo.toml -- preview
cargo +1.91.1 run --locked --manifest-path rust/Cargo.toml -- auth check
cargo +1.91.1 run --locked --manifest-path rust/Cargo.toml -- auth login
```

Set GROQ_API_KEY, GEMINI_API_KEY, CF_ACCOUNT_ID and CF_API_TOKEN locally or in repository secrets for hosted previews. TEXT_PROVIDER supports auto, groq or gemini. IMAGE_PROVIDER=local bypasses the external image service. The preview produces preview.txt, image.jpg and run-report.json. A skipped or failed preview may produce only the report. OAuth login uses the app Client ID, Client Secret and the registered loopback redirect http://localhost:8000/callback. Keep the resulting token file local.

The JPEG uses a 1080 × 1350 portrait layout. It includes the article date, headline, short explainer, illustration, punchline or neutral takeaway, two factual details, and publisher credit. The renderer measures line widths and heights before writing the JPEG.

The caption and poster copy share one structured text response. The report records each provider attempt, elapsed time, and HTTP, timeout, JSON, or validation failure without recording raw model responses. A push to `codex/rust-migration` runs tests and a credential-free `preview-fixture` artifact. Run a hosted preview through manual dispatch or push the revision to the dedicated `codex/rust-preview-auto` or `codex/rust-preview-gemini` branch to opt into one provider check.

## Publishing and recovery

Only a reviewed cutover of .github/workflows/post.yml may enable LINKEDIN_RUST_LIVE=1 in the production job. The binary also checks the Actions event, default branch, repository, and workflow identity. Give that production job the LinkedIn secrets and contents write access. Keep the existing concurrency group and 8 AM IST schedule.

Reservations live in .linkedin-publications on the remote default branch. A fast-forward push and remote tip verification are required for both the reserved and attempted transitions before LinkedIn post creation. Confirmed posts also update posted.json and post_log.csv. If a remote push fails or a create-post result is unclear, stop. Review the tagged runner log and LinkedIn account activity. Record confirmed along with the post ID and compatible history if the post exists. Change an attempted record to rejected only after confirming no publication occurred. Never delete uncertain state to retry a post.

## Cutover gates

Require fixture parity, Windows and Ubuntu CI, a successful hosted Groq and Cloudflare preview, forced Gemini and local-image runs, artifact review, provider timing samples, and a LinkedIn authentication check. Enable Rust only through a reviewed production workflow change. Retain Python until a separately authorized live Rust publication is verified by LinkedIn post ID and durable history. For rollback, reconcile ambiguous Rust reservations before restoring the Python step.

