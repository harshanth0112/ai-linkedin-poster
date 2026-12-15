use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use linkedin_poster::{
    generation::Generator,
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
    let ranked = news::collect(client, hours).await;
    report.stage("rss_and_ranking", rss);
    report.value["candidate_count"] = json!(ranked.len());
    let mut eligible = ranked
        .into_iter()
        .filter(|article| {
            article.score >= min_score
                && (env::var("REQUIRE_CORROBORATION").as_deref() == Ok("0") || article.corroborated)
                && !state::already_posted(article, &history)
        })
        .take(8)
        .peekable();
    if eligible.peek().is_none() {
        return Ok("no_eligible_story");
    }
    let mut generator = Generator::new(client);
    let draft_started = Instant::now();
    let mut selected = None;
    for article in eligible {
        if let Ok(caption) = generator.caption(&article).await {
            selected = Some((article, caption));
            break;
        }
    }
    report.stage("draft", draft_started);
    let (article, caption) = selected.context("no eligible article produced a valid caption")?;
    report.value["caption_provider"] = json!(generator.last_provider);
    let concept_started = Instant::now();
    let concept = generator.concept(&article).await;
    report.stage("meme_concept", concept_started);
    let concept = concept?;
    report.value["concept_provider"] = json!(generator.last_provider);
    let image_started = Instant::now();
    let image_path = Path::new("image.jpg");
    let image_provider = render::render(client, &article, &concept, image_path).await?;
    report.stage("image", image_started);
    let comment = env::var("SOURCE_IN_COMMENT").as_deref() != Ok("0");
    let text = if comment {
        caption.post
    } else {
        format!("{}\n\n{}", caption.post, article.link)
    };
    let preview = if comment {
        format!("{text}\n\n[FIRST COMMENT]\nSource: {}", article.link)
    } else {
        text.clone()
    };
    fs::write("preview.txt", preview)?;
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
        let alt = format!("{} {}", concept.headline, concept.context);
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
                if comment {
                    linkedin
                        .source_comment(reservation.post_id.as_deref().unwrap(), &article.link)
                        .await;
                }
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
        .timeout(Duration::from_secs(12))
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
