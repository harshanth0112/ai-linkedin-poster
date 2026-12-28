# 🤖 AI LinkedIn Poster

An automated pipeline that selects recent technology news, drafts a LinkedIn post, and creates a matching poster image. After the Rust workflow is merged to the default branch, it owns scheduled and manually authorized publishing; the Python workflow remains preview-only.

Runs daily on a GitHub Actions cron job. Free to operate (uses free-tier APIs).

---

## ✨ Features

- **Smart trending detection** — scores stories by recency, cross-outlet coverage, and Hacker News buzz, not just chronological order
- **Multi-model LLM fallback** — the Rust pipeline tries catalog-validated Groq, Gemini, then Cloudflare Workers AI
- **Multi-source image generation** — Cloudflare Workers AI with a local Pillow fallback
- **Prompt injection protection** — RSS content is isolated in `<article>` tags and sanitised before reaching the LLM
- **SSRF protection** — every redirect hop is validated against a feed-domain allowlist + private-IP block
- **Idempotent history** — if publishing fails mid-flight, the `posted.json` record is automatically rolled back
- **Dry-run mode** — on by default locally; GitHub Actions dispatch lets you preview before going live
- **32 offline unit tests** — all pass with `python -W error::ResourceWarning`

---

## 🏗️ Architecture

```
GitHub Actions: Rust workflow
  ├── daily schedule (02:30 UTC) / manual dry_run
  ├── rust/src/news.rs       fetches and ranks recent technology feeds
  ├── rust/src/generation.rs drafts the post and poster
  ├── rust/src/render.rs     creates the image
  └── rust/src/state.rs      guards publication and records history

Python workflow: tests and preview only
```

### Module map

| File | Purpose |
|---|---|
| `post.py` | Orchestrator: fetch → write → image → publish |
| `trending.py` | RSS ingestion, ranking, deduplication, `enrich()` |
| `gemini_helper.py` | Groq and Gemini with run-scoped circuit breakers |
| `thumb.py` | Thumbnail generator (multi-source, guaranteed output) |
| `poster_helper.py` | Thin bridge: `make_poster(article, prompt) → path` |
| `image_helper.py` | Re-exports `make_image` from `thumb.py` |
| `get_token.py` | One-time LinkedIn OAuth2 token helper |
| `check_feeds.py` | Quick utility to verify all RSS feeds are reachable |
| `list_models.py` | Lists available Gemini models for your API key |
| `test_core.py` | Offline tests: SSRF, redirect blocking, validation, lifecycle |
| `test_pipeline.py` | End-to-end dry-run tests |

---

## 🚀 Quick Start

### 1. Clone and install

```bash
git clone https://github.com/YOUR_USERNAME/ai-linkedin-poster.git
cd ai-linkedin-poster
pip install -r requirements.txt
```

### 2. Create `.env`

```ini
# LLM (at least one required)
GEMINI_API_KEY=your_gemini_key
GROQ_API_KEY=your_groq_key          # optional fallback

# Image generation (all optional — gradient fallback always works)
CF_ACCOUNT_ID=your_cloudflare_id
CF_API_TOKEN=your_cloudflare_token

# LinkedIn (required for live posts)
LINKEDIN_TOKEN=your_access_token
LINKEDIN_AUTHOR=urn:li:person:XXXX

# Behaviour
DRY_RUN=1          # 1 = preview only (default), 0 = publish live
MIN_SCORE=7        # skip the day if best story scores below this
LINKEDIN_VERSION=202609
```

> **Never commit `.env`** — it is in `.gitignore`.

### 3. Get a LinkedIn token (one-time)

```bash
# Set LI_CLIENT_ID and LI_CLIENT_SECRET from your LinkedIn app
export LI_CLIENT_ID=...
export LI_CLIENT_SECRET=...
python get_token.py
```

Follow the browser prompt. The token is saved to `.linkedin_token.txt` (also gitignored). Copy `LINKEDIN_TOKEN` and `LINKEDIN_AUTHOR` into `.env` or GitHub Secrets.

Tokens expire after ~60 days — re-run `get_token.py` to refresh.

### 4. Preview locally

```bash
DRY_RUN=1 python post.py
# Writes preview.txt and image.jpg — nothing is posted
```

### 5. Publish live

```bash
DRY_RUN=0 python post.py
```

---

## ⚙️ Configuration Reference

| Variable | Default | Description |
|---|---|---|
| `GEMINI_API_KEY` | — | Gemini API key (required for LLM + optional image) |
| `GROQ_API_KEY` | — | Groq API key (optional LLM fallback) |
| `GEMINI_MODELS` | `gemini-3.8-flash` | Comma-separated Gemini text model list |
| `GROQ_MODELS` | `qwen/qwen3.8-27b,llama-3.3-70b-versatile` | Groq model list |
| `CF_ACCOUNT_ID` | — | Cloudflare account ID (image generation) |
| `CF_API_TOKEN` | — | Cloudflare API token |
| `CF_IMAGE_MODEL` | `@cf/black-forest-labs/flux-1-schnell` | Cloudflare image model |
| `HF_IMAGE_MODEL` | `black-forest-labs/FLUX.1-schnell` | HF image model |
| `LINKEDIN_TOKEN` | — | LinkedIn OAuth2 access token |
| `LINKEDIN_AUTHOR` | — | `urn:li:person:XXXX` |
| `LINKEDIN_VERSION` | `202609` | LinkedIn API version header |
| `DRY_RUN` | `1` | `1`/`true` = preview only; `0`/`false` = publish |
| `MIN_SCORE` | `0` | Skip the day if best story is below this score |
| `NEWS_WINDOW_HOURS` | `48` | Only consider stories published in this window |
| `HN_LOOKUPS` | `15` | Number of top stories to cross-check on Hacker News |
| `IMAGE_STYLE` | *(modern illustration)* | Style suffix appended to every image prompt |
| `THUMB_TEXT` | `1` | `1` = overlay headline on thumbnail, `0` = plain image |

---

## 🔄 GitHub Actions CI/CD

The workflow (`.github/workflows/post.yml`) has two jobs:

```
test  ──► post
```

- **`test`** (5 min timeout): runs `python -m unittest discover` — the `post` job is blocked until all 32 tests pass
- **`post`** (15 min timeout): runs the poster; saves `posted.json` back to the repo on live runs

### Required GitHub Secrets

Go to **Settings → Secrets → Actions** and add:

| Secret | Value |
|---|---|
| `GEMINI_API_KEY` | From Google AI Studio |
| `GROQ_API_KEY` | From console.groq.com (optional) |
| `CF_ACCOUNT_ID` | From Cloudflare dashboard (optional) |
| `CF_API_TOKEN` | Cloudflare Workers AI token (optional) |
| `LINKEDIN_TOKEN` | From `get_token.py` |
| `LINKEDIN_AUTHOR` | `urn:li:person:XXXX` (printed by `get_token.py`) |

### Manual dry-run dispatch

In **Actions → Rust LinkedIn Preview → Run workflow**, leave `dry_run` checked and select a branch. The preview artifacts are uploaded with the workflow run.

### Schedule

Rust publishes daily at **02:30 UTC (8:00 AM IST)** after the workflow is merged to the default branch. Edit the schedule in `.github/workflows/rust-preview.yml` to change the time. The Python workflow is preview-only.

Local preview in PowerShell

```powershell
$env:DRY_RUN = "1"
$env:NEWS_WINDOW_HOURS = "24"
python post.py
```

Review `preview.txt`, `image.jpg`, and `run-report.json`. The Actions job uploads available outputs as artifacts. To publish manually, choose the default branch and uncheck `dry_run`; the workflow creates a fresh qualifying post. Runs from other branches remain preview-only. See the secrets table above for provider and LinkedIn setup.

If publication is uncertain, inspect the Actions log and LinkedIn activity before clearing the date reservation. A reservation intentionally blocks another publishing attempt for that IST date.

---

## 🛡️ Security

| Control | Implementation |
|---|---|
| Secrets never printed | Only last 4 chars of token shown in `get_token.py` |
| `.env` gitignored | `.gitignore` blocks `.env`, `.linkedin_token.txt`, `scratch_*.py` |
| Prompt injection guard | RSS content wrapped in `<article>` tags, control chars stripped |
| URL/hashtag validation | Generated post is rejected if it contains a URL or > 5 hashtags |
| SSRF — scheme | Only `https://` URLs are fetched in `enrich()` |
| SSRF — allowlist | Only domains from the configured feed list are fetched |
| SSRF — private IP | `127.x`, RFC1918, loopback all blocked before any request |
| SSRF — per-hop | Every redirect hop is validated (not just the original URL) |
| SSRF — hop limit | Maximum 3 redirects before aborting |
| SSRF — size cap | Response body capped at 1.5 MB |
| LLM 429 handling | 429 breaks immediately to the next model; only 500/503 are retried |
| Publish atomicity | Record written before publish; rolled back on `HTTPError` |
| OAuth state | Random state token validated on callback |
| Token file permissions | `chmod 0600` on `.linkedin_token.txt` |
| CI permissions | `contents: read` globally; `contents: write` only on the `post` job |
| Pinned Actions SHAs | No floating `@v4` tags in the workflow |

---

## 🧪 Tests

```bash
# Run all tests
python -m unittest discover -p "test_*.py" -v

# Run with resource-leak detection
python -W error::ResourceWarning -m unittest discover -p "test_*.py"

# Compile-check all modules
python -m compileall -q .
```

**32 tests** cover:

- RSS ranking, scoring penalties (off-topic, marketing, thin)
- Link normalisation (UTM stripping, trailing slash)
- History record / unrecord / 500-entry cap
- `enrich()` SSRF: http-scheme block, unknown-domain block, private-IP block, redirect-to-foreign-domain block, 1.5 MB size cap
- LLM 429 not retried, 500/503 retried
- `write_post()` validation: short post, URL in post, too many hashtags — all trigger retry then raise
- `preflight()` 401 handling
- `publish()` → `HTTPError` removes record
- `publish()` → `ConnectionError`/`Timeout` keeps record, prints warning
- `upload_image()` → `HTTPError` removes record
- Missing / small image raises before `record_posted`

---

## 📁 Project Structure

```
ai-linkedin-poster/
├── .github/
│   └── workflows/
│       └── post.yml          # CI/CD pipeline
├── post.py                   # Main orchestrator
├── trending.py               # Feed fetching, ranking, enrich()
├── gemini_helper.py          # LLM with Groq→Gemini fallback
├── thumb.py                  # Image generation (multi-source)
├── poster_helper.py          # make_poster() bridge
├── image_helper.py           # Re-exports make_image
├── get_token.py              # LinkedIn OAuth2 token helper
├── check_feeds.py            # Verify RSS feeds are live
├── list_models.py            # List available Gemini models
├── test_core.py              # Offline security & lifecycle tests
├── test_pipeline.py          # Dry-run end-to-end tests
├── requirements.txt          # Pinned dependencies
├── .gitignore
└── posted.json               # Deduplication history (auto-updated)
```

---

## 🔧 Utilities

```bash
# Check which RSS feeds are reachable
python check_feeds.py

# List available Gemini models (text + image)
python list_models.py
```

---

## 📦 Dependencies

| Package | Version | Purpose |
|---|---|---|
| `requests` | 2.33.1 | HTTP client |
| `feedparser` | 6.0.14 | RSS/Atom parsing |
| `python-dotenv` | 1.2.2 | `.env` loading |
| `pillow` | 12.1.1 | Image processing & thumbnail overlay |

No SDKs. No paid frameworks. All APIs are called directly over HTTP.

---

## 🗺️ Roadmap

- [ ] Add more feed sources (arXiv, Papers With Code)
- [ ] Slack / Discord notification on post success
- [ ] Web UI to preview and approve before publishing
- [ ] Multi-platform support (X / Twitter, Bluesky)
- [ ] A/B test different post formats

---

## 📄 License

MIT — do whatever you want, just don't commit your secrets.

### Provider and LinkedIn operations

Rust text generation checks the Groq model catalog and tries configured Groq, Gemini, then Cloudflare Workers AI models with bounded retries. See [Rust configuration](rust/README.md) for model lists and generation failure diagnostics. Set `GROQ_API_KEY` and
`GEMINI_API_KEY` as repository secrets. Cloudflare uses `CF_ACCOUNT_ID` and
`CF_API_TOKEN`. Pillow renders a local poster if Cloudflare is unavailable.
The Actions report records elapsed time by stage. The HN lookup fan-out is
off by default and can be enabled with `HN_LOOKUPS` (maximum 8).

Set `LINKEDIN_TOKEN_EXPIRES_AT` to the timezone-aware value produced by
`get_token.py`. An Actions warning appears within seven days of expiry.
Run that script locally with `LI_CLIENT_ID` and `LI_CLIENT_SECRET`, then
replace `LINKEDIN_TOKEN`, `LINKEDIN_AUTHOR`, and `LINKEDIN_TOKEN_EXPIRES_AT`
in repository secrets. Remove the local token file afterward. The workflow
uses member reauthorization because programmatic refresh entitlement has
not been established for this app.

A publishing reservation and story history are pushed before post creation
in Actions. If the post response is ambiguous, inspect LinkedIn activity
and reconcile the reservation before retrying. An explicit API rejection
releases the reservation. Preview runs skip authentication and publishing.
