use anyhow::Result;
use linkedin_poster::{generation::Concept, news::Article, render::render_poster};
use serde_json::json;
use std::{fs, path::Path, time::Instant};

fn main() -> Result<()> {
    let started = Instant::now();
    let article = Article {
        title: "Skydive brings computer control to ChatGPT on Mac".into(),
        link: "https://openai.com/index/meet-skydive/".into(),
        publisher: "OpenAI".into(),
        summary: "The tool can click, type, and navigate across Mac apps from voice or text instructions.".into(),
        published_at: "2026-12-14T19:35:00Z".parse()?,
        score: 9.0,
        corroborated: true,
    };
    let poster = Concept {
        scene: "Fictional desktop operator".into(),
        headline: article.title.clone(),
        context: article.summary.clone(),
        punchline: "Me: Click there. No, THERE.".into(),
        facts: [
            "Take over: Move your mouse or press Esc twice to end the session.".into(),
            "Rollout: Eligible ChatGPT Pro and Business Premium users on macOS.".into(),
        ],
    };
    let caption = "The first thing I'd hand off to a desktop AI is the filing. OpenAI introduced Skydive for ChatGPT on Mac, with voice and text control across apps. What would you delegate first?";
    render_poster(&article, &poster, None, Path::new("image.jpg"))?;
    fs::write(
        "preview.txt",
        format!("{caption}\n\nSource: {}\n", article.link),
    )?;
    fs::write(
        "run-report.json",
        serde_json::to_vec_pretty(&json!({
            "status": "preview", "fixture": true, "image_provider": "local",
            "seconds": {"total": started.elapsed().as_secs_f64()}, "source": article.link
        }))?,
    )?;
    println!("Rendered fixture preview (1080 × 1350)");
    Ok(())
}
