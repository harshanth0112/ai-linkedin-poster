use anyhow::{Context, Result};
use chrono::{DateTime, Duration as Days, Utc};
use futures::{stream, StreamExt};
use regex::Regex;
use reqwest::{Client, Url};
use serde::Serialize;
use std::{collections::HashSet, sync::LazyLock, time::Duration};

static TOKEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[a-z0-9][a-z0-9.\-]{2,}").unwrap());
static MARKETING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(customer\s+stor(?:y|ies)|case\s+stud(?:y|ies)|how\s+.{0,80}\b(?:cuts?|cutting|turns?|turning|saves?|saving)\b)").unwrap()
});
static PANIC: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(apocalypse|doomsday|existential catastrophe|emergency brake|kill switch|extinction event)\b").unwrap()
});

#[derive(Clone, Debug, Serialize)]
pub struct Article {
    pub title: String,
    pub link: String,
    pub publisher: String,
    pub summary: String,
    pub published_at: DateTime<Utc>,
    pub score: f64,
    pub corroborated: bool,
}

pub fn words(title: &str) -> HashSet<String> {
    const STOP: &str = "with from that this have will into over after about their more than what when your they been were would could also says said using used just like new";
    TOKEN
        .find_iter(&title.to_ascii_lowercase())
        .map(|token| token.as_str())
        .filter(|word| !STOP.split_whitespace().any(|stop| word == &stop))
        .map(str::to_owned)
        .collect()
}

pub fn similar(a: &HashSet<String>, b: &HashSet<String>) -> bool {
    let shared = a.intersection(b).count();
    shared >= 3 && shared * 2 >= a.len().min(b.len())
}

pub fn canonical(link: &str) -> Result<String> {
    let mut url = Url::parse(link)?;
    anyhow::ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none(),
        "invalid article URL"
    );
    let query: Vec<_> = url
        .query_pairs()
        .into_owned()
        .filter(|(key, _)| !key.starts_with("utm_") && !matches!(key.as_str(), "fbclid" | "gclid"))
        .collect();
    url.set_fragment(None);
    url.set_query(None);
    if !query.is_empty() {
        url.query_pairs_mut().extend_pairs(query);
    }
    Ok(url.to_string())
}

async fn fetch(
    client: &Client,
    feed: &str,
    now: DateTime<Utc>,
    hours: i64,
) -> Result<Vec<Article>> {
    let (weight, url) = feed.split_once(' ').context("invalid feed configuration")?;
    let weight: f64 = weight.parse()?;
    let response = client
        .get(url)
        .timeout(Duration::from_secs(3))
        .send()
        .await?
        .error_for_status()?;
    let mut body = response.bytes_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = body.next().await {
        let chunk = chunk?;
        anyhow::ensure!(
            bytes.len() + chunk.len() <= 2_000_000,
            "feed exceeds size limit"
        );
        bytes.extend(chunk);
    }
    let feed = feed_rs::parser::parse(bytes.as_slice())?;
    Ok(feed
        .entries
        .into_iter()
        .take(20)
        .filter_map(|entry| {
            let published_at = entry.published.or(entry.updated)?;
            if published_at < now - Days::hours(hours) || published_at > now + Days::minutes(5) {
                return None;
            }
            let title = entry.title?.content;
            let link = canonical(&entry.links.first()?.href).ok()?;
            let publisher = Url::parse(&link)
                .ok()?
                .host_str()?
                .trim_start_matches("www.")
                .to_string();
            let summary = entry
                .summary
                .map(|summary| summary.content)
                .unwrap_or_default();
            let age = (now - published_at).num_seconds().max(0) as f64;
            let score = weight + 3.0 * (1.0 - age / (hours as f64 * 3600.0)).max(0.0);
            Some(Article {
                title,
                link,
                publisher,
                summary,
                published_at,
                score,
                corroborated: false,
            })
        })
        .collect())
}

pub fn rank(mut articles: Vec<Article>) -> Vec<Article> {
    // Remove exact URLs before counting coverage so syndication does not inflate it.
    let mut links = HashSet::new();
    articles.retain(|item| links.insert(item.link.clone()));
    let titles: Vec<_> = articles
        .iter()
        .map(|article| words(&article.title))
        .collect();
    for index in 0..articles.len() {
        let publishers: HashSet<_> = articles
            .iter()
            .enumerate()
            .filter(|(other, article)| {
                article.publisher != articles[index].publisher
                    && article.publisher != "news.google.com"
                    && articles[index].publisher != "news.google.com"
                    && similar(&titles[index], &titles[*other])
            })
            .map(|(_, article)| article.publisher.as_str())
            .collect();
        let count = publishers.len();
        articles[index].corroborated = count > 0;
        articles[index].score += (count as f64 * 2.0).min(6.0);
        if articles[index].summary.len() < 60 {
            articles[index].score -= 2.0;
        }
        if MARKETING.is_match(&articles[index].title) {
            articles[index].score -= 2.5;
        }
        if PANIC.is_match(&articles[index].title) {
            articles[index].score -= 1.5;
        }
    }
    articles.sort_by(|a, b| b.score.total_cmp(&a.score).then(a.link.cmp(&b.link)));
    let mut seen = Vec::new();
    articles.retain(|item| {
        let tokens = words(&item.title);
        if seen.iter().any(|previous| similar(&tokens, previous)) {
            return false;
        }
        seen.push(tokens);
        true
    });
    articles
}

pub async fn collect(client: &Client, hours: i64) -> Vec<Article> {
    let now = Utc::now();
    let feeds = include_str!("feeds.txt")
        .lines()
        .filter(|line| !line.is_empty());
    let mut pending =
        stream::iter(feeds.map(|feed| fetch(client, feed, now, hours))).buffer_unordered(32);
    let mut articles = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    while let Ok(Some(result)) = tokio::time::timeout_at(deadline, pending.next()).await {
        if let Ok(items) = result {
            articles.extend(items);
        }
    }
    rank(articles)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn well_covered_non_ai_tech_news_can_outrank_ai_news() {
        let entry = |title: &str, publisher: &str| Article {
            title: title.into(),
            link: format!("https://{publisher}/article"),
            publisher: publisher.into(),
            summary: "This fixture represents a detailed and independently reported update.".into(),
            published_at: Utc::now(),
            score: 4.0,
            corroborated: false,
        };
        let software = "Linux desktop release adds native monitor calibration";
        let ranked = rank(vec![
            entry(
                "A new AI model release promises faster inference",
                "tech.example",
            ),
            entry(software, "first.example"),
            entry(software, "second.example"),
        ]);
        assert_eq!(ranked[0].title, software);
        assert!(ranked[0].corroborated);
    }
    #[test]
    fn normalization_retains_meaningful_query_fields() {
        assert_eq!(
            canonical("https://example.org/a?id=1&utm_source=rss#top").unwrap(),
            "https://example.org/a?id=1"
        );
    }

    #[test]
    fn distinct_publishers_corroborate_and_deduplicate() {
        let entry = |publisher: &str| Article {
            title: "Nvidia unveils new AI cloud platform".into(),
            link: format!("https://{publisher}/article"),
            publisher: publisher.into(),
            summary: "A".repeat(65),
            published_at: Utc::now(),
            score: 3.0,
            corroborated: false,
        };
        let result = rank(vec![entry("a.example"), entry("b.example")]);
        assert_eq!(result.len(), 1);
        assert!(result[0].corroborated);
    }
}
