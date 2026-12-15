use chrono::{DateTime, Utc};
use linkedin_poster::news::{rank, Article};
use serde::Deserialize;

#[derive(Deserialize)]
struct Story {
    title: String,
    link: String,
    publisher: String,
    summary: String,
    published_at: DateTime<Utc>,
    weight: f64,
}

#[derive(Deserialize)]
struct Fixture {
    now: DateTime<Utc>,
    articles: Vec<Story>,
    expected_first: String,
    expected_corroborated: bool,
    expected_first_score: f64,
}

#[test]
fn preserves_top_story_and_coverage_with_topic_neutral_scoring() {
    let fixture: Fixture = serde_json::from_str(include_str!("fixtures/ranking.json")).unwrap();
    let articles = fixture
        .articles
        .into_iter()
        .map(|story| {
            let age = (fixture.now - story.published_at).num_seconds() as f64;
            Article {
                title: story.title,
                link: story.link,
                publisher: story.publisher,
                summary: story.summary,
                published_at: story.published_at,
                score: story.weight + 3.0 * (1.0 - age / 86400.0),
                corroborated: false,
            }
        })
        .collect();
    let ranked = rank(articles);
    assert_eq!(ranked[0].link, fixture.expected_first);
    assert_eq!(ranked[0].corroborated, fixture.expected_corroborated);
    assert!((ranked[0].score - fixture.expected_first_score).abs() < 0.01);
    assert_eq!(ranked.len(), 2);
}
