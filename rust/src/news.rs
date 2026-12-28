use anyhow::Result;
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

/// Counters describe the first reason an entry was excluded, in evaluation order.
#[derive(Debug, Default, Serialize)]
pub struct EntryDiagnostics {
    pub entries_seen: usize,
    pub entries_over_limit: usize,
    pub missing_date: usize,
    pub stale: usize,
    pub future: usize,
    pub missing_title: usize,
    pub missing_link: usize,
    pub invalid_link: usize,
    pub accepted: usize,
}

#[derive(Debug, Serialize)]
pub struct FeedDiagnostic {
    pub feed: String,
    pub status: &'static str,
    pub http_status: Option<u16>,
    pub entries: EntryDiagnostics,
}

#[derive(Debug, Default, Serialize)]
pub struct CollectionDiagnostics {
    pub feeds_configured: usize,
    pub feeds_succeeded: usize,
    pub feeds_failed: usize,
    pub feeds_deadline_exceeded: usize,
    pub feeds: Vec<FeedDiagnostic>,
    pub entries: EntryDiagnostics,
    pub duplicate_urls: usize,
    pub duplicate_topics: usize,
    pub ranked_count: usize,
}

impl EntryDiagnostics {
    fn add(&mut self, other: &Self) {
        self.entries_seen += other.entries_seen;
        self.entries_over_limit += other.entries_over_limit;
        self.missing_date += other.missing_date;
        self.stale += other.stale;
        self.future += other.future;
        self.missing_title += other.missing_title;
        self.missing_link += other.missing_link;
        self.invalid_link += other.invalid_link;
        self.accepted += other.accepted;
    }
}

impl CollectionDiagnostics {
    pub fn has_successful_feed(&self) -> bool {
        self.feeds_succeeded > 0
    }

    fn record(&mut self, diagnostic: FeedDiagnostic) {
        match diagnostic.status {
            "ok" => self.feeds_succeeded += 1,
            "deadline_exceeded" => self.feeds_deadline_exceeded += 1,
            _ => self.feeds_failed += 1,
        }
        self.entries.add(&diagnostic.entries);
        self.feeds.push(diagnostic);
    }
}

fn feed_name(feed: &str) -> String {
    // Only configured public feed URLs are included, never response bodies or errors.
    feed.split_once(' ')
        .map_or("invalid_configuration", |(_, url)| url)
        .to_owned()
}

fn feed_diagnostic(feed: &str, status: &'static str) -> FeedDiagnostic {
    FeedDiagnostic {
        feed: feed_name(feed),
        status,
        http_status: None,
        entries: EntryDiagnostics::default(),
    }
}

fn parse_entries(
    bytes: &[u8],
    now: DateTime<Utc>,
    hours: i64,
    weight: f64,
    diagnostics: &mut EntryDiagnostics,
) -> Result<Vec<Article>> {
    let feed = feed_rs::parser::parse(bytes)?;
    diagnostics.entries_seen = feed.entries.len();
    diagnostics.entries_over_limit = feed.entries.len().saturating_sub(20);
    Ok(feed
        .entries
        .into_iter()
        .take(20)
        .filter_map(|entry| {
            let Some(published_at) = entry.published.or(entry.updated) else {
                diagnostics.missing_date += 1;
                return None;
            };
            if published_at < now - Days::hours(hours) {
                diagnostics.stale += 1;
                return None;
            }
            if published_at > now + Days::minutes(5) {
                diagnostics.future += 1;
                return None;
            }
            let Some(title) = entry.title.map(|title| title.content) else {
                diagnostics.missing_title += 1;
                return None;
            };
            let Some(link) = entry.links.first() else {
                diagnostics.missing_link += 1;
                return None;
            };
            let Ok(link) = canonical(&link.href) else {
                diagnostics.invalid_link += 1;
                return None;
            };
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
            diagnostics.accepted += 1;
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

async fn fetch(
    client: &Client,
    feed: &str,
    now: DateTime<Utc>,
    hours: i64,
) -> (Vec<Article>, FeedDiagnostic) {
    let mut diagnostic = feed_diagnostic(feed, "invalid_configuration");
    let Some((weight, url)) = feed.split_once(' ') else {
        return (Vec::new(), diagnostic);
    };
    let Ok(weight) = weight.parse::<f64>() else {
        return (Vec::new(), diagnostic);
    };
    if !weight.is_finite() {
        return (Vec::new(), diagnostic);
    }
    let response = match client
        .get(url)
        .timeout(Duration::from_secs(3))
        .send()
        .await
    {
        Ok(response) => response,
        Err(error) => {
            diagnostic.status = if error.is_timeout() {
                "timeout"
            } else {
                "request_error"
            };
            return (Vec::new(), diagnostic);
        }
    };
    diagnostic.http_status = Some(response.status().as_u16());
    if !response.status().is_success() {
        diagnostic.status = "http_error";
        return (Vec::new(), diagnostic);
    }
    let mut body = response.bytes_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = body.next().await {
        let chunk = match chunk {
            Ok(chunk) => chunk,
            Err(error) => {
                diagnostic.status = if error.is_timeout() {
                    "timeout"
                } else {
                    "body_error"
                };
                return (Vec::new(), diagnostic);
            }
        };
        if bytes.len() + chunk.len() > 2_000_000 {
            diagnostic.status = "size_limit";
            return (Vec::new(), diagnostic);
        }
        bytes.extend(chunk);
    }
    match parse_entries(&bytes, now, hours, weight, &mut diagnostic.entries) {
        Ok(articles) => {
            diagnostic.status = "ok";
            (articles, diagnostic)
        }
        Err(_) => {
            diagnostic.status = "parse_error";
            (Vec::new(), diagnostic)
        }
    }
}

pub fn rank(articles: Vec<Article>) -> Vec<Article> {
    rank_with_diagnostics(articles, &mut CollectionDiagnostics::default())
}

fn rank_with_diagnostics(
    mut articles: Vec<Article>,
    diagnostics: &mut CollectionDiagnostics,
) -> Vec<Article> {
    // Remove exact URLs before counting coverage so syndication does not inflate it.
    let mut links = HashSet::new();
    let before = articles.len();
    articles.retain(|item| links.insert(item.link.clone()));
    diagnostics.duplicate_urls = before - articles.len();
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
    let before = articles.len();
    articles.retain(|item| {
        let tokens = words(&item.title);
        if seen.iter().any(|previous| similar(&tokens, previous)) {
            return false;
        }
        seen.push(tokens);
        true
    });
    diagnostics.duplicate_topics = before - articles.len();
    diagnostics.ranked_count = articles.len();
    articles
}

/// Collect once, preserving the existing deadlines and ranking policy.
pub async fn collect(client: &Client, hours: i64) -> (Vec<Article>, CollectionDiagnostics) {
    let feeds: Vec<_> = include_str!("feeds.txt")
        .lines()
        .filter(|line| !line.is_empty())
        .collect();
    collect_from(client, hours, &feeds).await
}

async fn collect_from(
    client: &Client,
    hours: i64,
    feeds: &[&str],
) -> (Vec<Article>, CollectionDiagnostics) {
    let now = Utc::now();
    let mut diagnostics = CollectionDiagnostics {
        feeds_configured: feeds.len(),
        ..Default::default()
    };
    let mut finished = HashSet::new();
    let mut pending = stream::iter(feeds.iter().copied().enumerate().map(
        |(index, feed)| async move { (index, fetch(client, feed, now, hours).await) },
    ))
    .buffer_unordered(32);
    let mut articles = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    while let Ok(Some((index, (items, diagnostic)))) =
        tokio::time::timeout_at(deadline, pending.next()).await
    {
        finished.insert(index);
        articles.extend(items);
        diagnostics.record(diagnostic);
    }
    for (index, feed) in feeds.iter().enumerate() {
        if !finished.contains(&index) {
            diagnostics.record(feed_diagnostic(feed, "deadline_exceeded"));
        }
    }
    diagnostics.feeds.sort_by(|a, b| a.feed.cmp(&b.feed));
    let ranked = rank_with_diagnostics(articles, &mut diagnostics);
    (ranked, diagnostics)
}

/// First-rejection counters are mutually exclusive and cover every ranked story.
#[derive(Debug, Default, Serialize)]
pub struct EligibilityDiagnostics {
    pub ranked_count: usize,
    pub below_min_score: usize,
    pub missing_corroboration: usize,
    pub already_posted: usize,
    pub eligible_count: usize,
    pub selected_for_generation: usize,
}

pub fn select_eligible(
    ranked: Vec<Article>,
    min_score: f64,
    require_corroboration: bool,
    already_posted: impl Fn(&Article) -> bool,
) -> (Vec<Article>, EligibilityDiagnostics) {
    let mut diagnostic = EligibilityDiagnostics {
        ranked_count: ranked.len(),
        ..Default::default()
    };
    let mut eligible = Vec::new();
    for article in ranked {
        if !article.score.is_finite() || article.score < min_score {
            diagnostic.below_min_score += 1;
        } else if require_corroboration && !article.corroborated {
            diagnostic.missing_corroboration += 1;
        } else if already_posted(&article) {
            diagnostic.already_posted += 1;
        } else {
            diagnostic.eligible_count += 1;
            if eligible.len() < 2 {
                eligible.push(article);
            }
        }
    }
    diagnostic.selected_for_generation = eligible.len();
    (eligible, diagnostic)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn story(title: &str, score: f64, corroborated: bool) -> Article {
        Article {
            title: title.into(),
            link: format!("https://example.org/{title}"),
            publisher: "example.org".into(),
            summary: "A detailed fixture description with enough text to avoid a penalty.".into(),
            published_at: Utc::now(),
            score,
            corroborated,
        }
    }

    #[test]
    fn eligibility_counts_first_rejection_and_all_eligible_beyond_limit() {
        let (eligible, diagnostic) = select_eligible(
            vec![
                story("low", 6.6, false),
                story("uncorroborated", 7.0, false),
                story("posted", 8.0, true),
                story("first", 9.0, true),
                story("second", 8.5, true),
                story("third", 8.0, true),
            ],
            6.7,
            true,
            |article| article.title == "posted",
        );
        assert_eq!(diagnostic.ranked_count, 6);
        assert_eq!(diagnostic.below_min_score, 1);
        assert_eq!(diagnostic.missing_corroboration, 1);
        assert_eq!(diagnostic.already_posted, 1);
        assert_eq!(diagnostic.eligible_count, 3);
        assert_eq!(diagnostic.selected_for_generation, 2);
        assert_eq!(eligible[0].title, "first");
        assert_eq!(eligible[1].title, "second");
    }

    #[test]
    fn no_story_is_distinct_from_corroboration_override() {
        let candidates = vec![story("uncorroborated", 7.0, false)];
        let (selected, diagnostics) = select_eligible(candidates.clone(), 6.7, true, |_| false);
        assert!(selected.is_empty());
        assert_eq!(diagnostics.eligible_count, 0);
        assert_eq!(diagnostics.missing_corroboration, 1);
        let (selected, diagnostics) = select_eligible(candidates, 6.7, false, |_| false);
        assert_eq!(selected.len(), 1);
        assert_eq!(diagnostics.missing_corroboration, 0);
    }

    #[test]
    fn reports_entry_age_and_deduplication() {
        let now = DateTime::parse_from_rfc3339("2026-01-04T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let xml = br#"<rss version="2.0"><channel>
          <title>Fixture</title><link>https://example.org/</link><description>Fixture</description>
          <item><title>Fresh article</title><link>https://example.org/fresh</link>
            <pubDate>Sun, 04 Jan 2026 10:00:00 GMT</pubDate></item>
          <item><title>Stale article</title><link>https://example.org/stale</link>
            <pubDate>Fri, 02 Jan 2026 10:00:00 GMT</pubDate></item>
          <item><title>Future article</title><link>https://example.org/future</link>
            <pubDate>Sun, 04 Jan 2026 13:00:00 GMT</pubDate></item>
          <item><title>Undated article</title><link>https://example.org/undated</link></item>
        </channel></rss>"#;
        let mut entries = EntryDiagnostics::default();
        let articles = parse_entries(xml, now, 24, 2.9, &mut entries).unwrap();
        assert_eq!(entries.entries_seen, 4);
        assert_eq!(entries.accepted, 1);
        assert_eq!(entries.stale, 1);
        assert_eq!(entries.future, 1);
        assert_eq!(entries.missing_date, 1);
        assert_eq!(articles.len(), 1);
        let title = "Linux release enables native monitor calibration";
        let first = story(title, 7.0, false);
        let mut second = first.clone();
        second.publisher = "second.example".into();
        second.link = "https://second.example/story".into();
        let mut diagnostics = CollectionDiagnostics::default();
        let ranked = rank_with_diagnostics(vec![first.clone(), first, second], &mut diagnostics);
        assert_eq!(diagnostics.duplicate_urls, 1);
        assert_eq!(diagnostics.duplicate_topics, 1);
        assert_eq!(diagnostics.ranked_count, 1);
        assert!(ranked[0].corroborated);
    }

    #[tokio::test]
    async fn all_failed_feeds_are_not_a_normal_skip() {
        let client = Client::new();
        let (ranked, diagnostics) = collect_from(&client, 24, &["invalid", "NaN https://example.org"]).await;
        assert!(ranked.is_empty());
        assert_eq!(diagnostics.feeds_configured, 2);
        assert_eq!(diagnostics.feeds_failed, 2);
        assert_eq!(diagnostics.feeds_succeeded, 0);
        assert!(!diagnostics.has_successful_feed());
    }

    #[tokio::test]
    async fn partial_feed_outage_reports_http_error_and_valid_empty_feed() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut connection, _) = listener.accept().await.unwrap();
                let mut request = [0u8; 4096];
                let count = connection.read(&mut request).await.unwrap();
                let request = String::from_utf8_lossy(&request[..count]);
                let (status, body) = if request.starts_with("GET /empty ") {
                    ("200 OK", "<rss version=\"2.0\"><channel><title>Empty</title><link>https://example.org</link><description>Empty feed</description></channel></rss>")
                } else {
                    ("503 Service Unavailable", "Unavailable")
                };
                connection.write_all(format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/rss+xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                ).as_bytes()).await.unwrap();
            }
        });
        let empty = format!("2.9 http://{address}/empty");
        let unavailable = format!("2.9 http://{address}/unavailable");
        let client = Client::builder().no_proxy().build().unwrap();
        let (ranked, diagnostics) = collect_from(&client, 24, &[&empty, &unavailable]).await;
        tokio::time::timeout(Duration::from_secs(2), server).await.unwrap().unwrap();
        assert!(ranked.is_empty());
        assert!(diagnostics.has_successful_feed());
        assert_eq!(diagnostics.feeds_succeeded, 1);
        assert_eq!(diagnostics.feeds_failed, 1);
        assert_eq!(diagnostics.feeds_deadline_exceeded, 0);
        assert!(diagnostics.feeds.iter().any(|feed| feed.status == "http_error" && feed.http_status == Some(503)));
    }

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
