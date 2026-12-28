use anyhow::Result;
use linkedin_poster::{
    generation::{compose_caption, hashtag_count, Concept},
    news::Article,
    render::render_poster,
};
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
        punchline: "Me: Click there. No, THERE.".into(),
    };
    let body = "What if routine desktop work could be delegated with a simple instruction? This example explores how a computer-control assistant can navigate Mac apps using voice or text commands. The idea is not to replace every manual interaction, but to make repetitive navigation more approachable.\n\nWhy it matters: a desktop assistant may help with tasks that span several apps, but teams still need to decide where human review is important. For example, it makes sense to evaluate the tool first on low-risk filing and organization tasks rather than immediately handing it sensitive operations.\n\nPractical takeaway: compare results with the manual process, verify the final outcome, and keep control over consequential decisions. What is the first repetitive desktop task you would delegate?\n\n#AI #Productivity #DeveloperTools #Automation #ComputerUse #MacOS #Technology #Workflows #HumanInTheLoop #DigitalAssistants";
    let caption = compose_caption(body, &article.link)?;
    render_poster(&article, &poster, None, Path::new("image.jpg"))?;
    fs::write("preview.txt", &caption)?;
    fs::write(
        "run-report.json",
        serde_json::to_vec_pretty(&json!({
            "status": "preview", "fixture": true, "image_provider": "local",
            "seconds": {"total": started.elapsed().as_secs_f64()}, "source": article.link,
            "caption": caption, "caption_hashtag_count": hashtag_count(body), "concept": poster
        }))?,
    )?;
    println!("Rendered fixture preview (1080 × 1350)");
    Ok(())
}
