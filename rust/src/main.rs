use anyhow::Result;
use clap::{Parser, Subcommand};
use linkedin_poster::{
    generation::{compose_caption, hashtag_count, Generator},
    linkedin::{self, LinkedIn, Outcome},
    news, render,
    state::{self, LiveGit, Phase},
};
use reqwest::Client;
use serde_json::{json, Value};
use std::{
    env, fs,
    path::Path,
    time::{Duration, Instant},
};

#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    command: Mode,
}
#[derive(Subcommand)]
enum Mode {
    Preview,
    Publish,
    Auth {
        #[command(subcommand)]
        command: Auth,
    },
}
#[derive(Subcommand)]
enum Auth {
    Login,
    Check,
}

fn env_number<T: std::str::FromStr>(name: &str, default: T) -> Result<T> {
    match env::var(name) {
        Ok(value) => value.parse().map_err(|_| anyhow::anyhow!("Invalid {name}")),
        Err(_) => Ok(default),
    }
}

struct Report {
    start: Instant,
    value: Value,
}

impl Report {
    fn stage(&mut self, name: &str, start: Instant) {
        self.value["seconds"][name] = json!(start.elapsed().as_secs_f64());
    }

    fn finish(&mut self, status: &str) -> Result<()> {
        self.value["status"] = json!(status);
        self.value["seconds"]["total"] = json!(self.start.elapsed().as_secs_f64());
        let ist = chrono::FixedOffset::east_opt(19_800).unwrap();
        self.value["timestamp_ist"] = json!(chrono::Utc::now().with_timezone(&ist).to_rfc3339());
        fs::write("run-report.json", serde_json::to_vec_pretty(&self.value)?)?;
        println!("OUTCOME: {status}");
        Ok(())
    }
}

async fn run(client: &Client, publish: bool, report: &mut Report) -> Result<&'static str> {
    let auth = Instant::now();
    let mut live = if publish {
        let linkedin = LinkedIn::from_env(client)?;
        let git = LiveGit::authorize(&linkedin.author)?;
        linkedin.check().await?;
        report.stage("authentication", auth);
        Some((git, linkedin))
    } else {
        None
    };
    let history = state::history()?;
    let rss = Instant::now();
    let hours: i64 = env_number("NEWS_WINDOW_HOURS", 24)?;
    anyhow::ensure!(
        (1..=168).contains(&hours),
        "NEWS_WINDOW_HOURS must be between 1 and 168"
    );
    let min_score: f64 = env_number("MIN_SCORE", 6.7)?;
    anyhow::ensure!(min_score.is_finite(), "MIN_SCORE must be finite");
    let require_corroboration = env::var("REQUIRE_CORROBORATION").as_deref() != Ok("0");
    let (ranked, collection) = news::collect(client, hours).await;
    report.stage("rss_and_ranking", rss);
    report.value["candidate_count"] = json!(ranked.len());
    report.value["selection_policy"] = json!({
        "news_window_hours": hours,
        "min_score": min_score,
        "require_corroboration": require_corroboration,
        "max_generation_candidates": 2,
    });
    report.value["rss"] = json!(&collection);
    println!(
        "RSS: {} of {} feeds succeeded; {} failed; {} exceeded deadline; {} ranked stories",
        collection.feeds_succeeded,
        collection.feeds_configured,
        collection.feeds_failed,
        collection.feeds_deadline_exceeded,
        ranked.len(),
    );
    if !collection.has_successful_feed() {
        report.value["status"] = json!("rss_collection_failed");
        anyhow::bail!("No configured RSS feed was fetched and parsed successfully");
    }
    let (eligible, eligibility) = news::select_eligible(
        ranked,
        min_score,
        require_corroboration,
        |article| state::already_posted(article, &history),
    );
    println!(
        "Eligibility: {} below score; {} missing corroboration; {} already posted; {} eligible",
        eligibility.below_min_score,
        eligibility.missing_corroboration,
        eligibility.already_posted,
        eligibility.eligible_count,
    );
    report.value["eligibility"] = json!(&eligibility);
    if eligible.is_empty() {
        return Ok("no_eligible_story");
    }
    let mut generator = Generator::new(client);
    let draft_started = Instant::now();
    let mut selected = None;
    let mut last_generation_error = None;
    for article in eligible {
        match generator.draft(&article).await {
            Ok(draft) => {
                selected = Some((article, draft));
                break;
            }
            Err(error) => last_generation_error = Some(error.to_string()),
        }
    }
    report.stage("generation", draft_started);
    report.value["generation_attempts"] = json!(generator.diagnostics);
    report.value["generation_http_requests"] = json!(generator.requests_sent);
    let Some((article, draft)) = selected else {
        report.value["status"] = json!("generation_failed");
        report.value["generation_error"] = json!(last_generation_error);
        anyhow::bail!("Eligible stories found, but no AI provider produced a valid caption and poster bundle");
    };
    report.value["caption_provider"] = json!(generator.last_provider);
    report.value["caption_model"] = json!(generator.last_model);
    report.value["concept_model"] = json!(generator.last_model);
    let text = compose_caption(&draft.post, &article.link)?;
    report.value["caption_hashtag_count"] = json!(hashtag_count(&draft.post));
    let concept = draft.poster;
    report.value["concept_provider"] = json!(generator.last_provider);
    let image_started = Instant::now();
    let image_path = Path::new("image.jpg");
    let image_provider = render::render(client, &article, &concept, image_path).await?;
    report.stage("image", image_started);
    fs::write("preview.txt", &text)?;
    for (name, value) in [
        ("headline", json!(article.title)),
        ("source", json!(article.link)),
        ("published_at", json!(article.published_at)),
        ("summary", json!(article.summary)),
        ("concept", json!(concept)),
        ("caption", json!(text)),
        ("image", json!("image.jpg")),
        ("image_provider", json!(image_provider)),
    ] {
        report.value[name] = value;
    }

    if let Some((git, linkedin)) = live.as_mut() {
        let start = Instant::now();
        let image = linkedin.upload(image_path).await?;
        let mut reservation = git.reserve(&article)?;
        reservation.phase = Phase::Attempted;
        git.persist(&reservation, None)?;
        let alt = format!("{} — {}", concept.headline, concept.punchline);
        let outcome = linkedin.publish(&text, &image, &alt).await;
        report.stage("publishing", start);
        match outcome {
            Outcome::Confirmed(id) => {
                report.value["status"] = json!("publication_reconciliation_required");
                report.value["linkedin_url"] =
                    json!(format!("https://www.linkedin.com/feed/update/{id}/"));
                reservation.post_id = Some(id);
                reservation.phase = Phase::Confirmed;
                git.persist(&reservation, Some((&article, &text)))?;
                return Ok("published");
            }
            Outcome::Rejected(status) => {
                report.value["status"] = json!("publication_rejected");
                report.value["http_status"] = json!(status);
                reservation.phase = Phase::Rejected;
                git.persist(&reservation, None)?;
                anyhow::bail!("LinkedIn rejected publication with HTTP {status}");
            }
            Outcome::Ambiguous => {
                report.value["status"] = json!("publication_unconfirmed");
                reservation.phase = Phase::NeedsReconciliation;
                git.persist(&reservation, None)?;
                anyhow::bail!("LinkedIn outcome is ambiguous; reconcile the reservation before attempting another post");
            }
        }
    }
    Ok("preview")
}

#[tokio::main]
async fn main() -> Result<()> {
    if env::var("GITHUB_ACTIONS").as_deref() != Ok("true") {
        dotenvy::dotenv().ok();
    }
    let client = Client::builder()
        .user_agent("AI LinkedIn Poster/0.1")
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(25))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    match Cli::parse().command {
        Mode::Auth {
            command: Auth::Login,
        } => linkedin::login(&client).await,
        Mode::Auth {
            command: Auth::Check,
        } => {
            LinkedIn::from_env(&client)?.check().await?;
            println!("LinkedIn authentication passed");
            Ok(())
        }
        command => {
            let mut report = Report {
                start: Instant::now(),
                value: json!({"seconds":{}}),
            };
            match run(&client, matches!(command, Mode::Publish), &mut report).await {
                Ok(status) => report.finish(status),
                Err(error) => {
                    // Record controlled stage metadata. Avoid logging HTTP URLs or bodies from nested errors.
                    report.value["error"] = json!(error.to_string());
                    let status = report.value["status"]
                        .as_str()
                        .unwrap_or("failed")
                        .to_string();
                    report.finish(&status)?;
                    Err(anyhow::anyhow!("{}", error))
                }
            }
        }
    }
}
