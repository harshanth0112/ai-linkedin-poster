use crate::news::{self, Article};
use anyhow::{Context, Result};
use chrono::{FixedOffset, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Reserved,
    Attempted,
    Confirmed,
    NeedsReconciliation,
    Rejected,
}

fn transition_allowed(previous: Option<&Phase>, next: &Phase) -> bool {
    matches!(
        (previous, next),
        (None | Some(Phase::Rejected), Phase::Reserved)
            | (Some(Phase::Reserved), Phase::Attempted)
            | (
                Some(Phase::Attempted),
                Phase::Confirmed | Phase::NeedsReconciliation | Phase::Rejected
            )
    )
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Reservation {
    pub phase: Phase,
    pub day: String,
    pub story: String,
    pub post_id: Option<String>,
}

fn confirmed_for_day<'a>(records: &'a [Reservation], day: &str) -> Result<Option<&'a str>> {
    // Never turn an unresolved prior publication into a normal daily skip.
    anyhow::ensure!(
        !records.iter().any(|record| matches!(record.phase, Phase::Attempted | Phase::NeedsReconciliation)),
        "an earlier publishing attempt requires reconciliation"
    );
    let mut first = None;
    for record in records.iter().filter(|record| record.day == day && record.phase == Phase::Confirmed) {
        let id = record.post_id.as_deref().context("confirmed publication has no post ID")?;
        anyhow::ensure!(
            id.strip_prefix("urn:li:share:").or_else(|| id.strip_prefix("urn:li:ugcPost:"))
                .is_some_and(|value| !value.is_empty() && value.bytes().all(|c| c.is_ascii_digit())),
            "confirmed publication has an invalid post ID"
        );
        first.get_or_insert(id);
    }
    Ok(first)
}

/// The same explicit manual-live check is used for workflow authorization
/// and the limited exception to the once-per-day scheduled policy.
fn explicit_manual_live(event: &Value, event_name: &str) -> bool {
    event_name == "workflow_dispatch"
        && (event["inputs"]["dry_run"] == "false" || event["inputs"]["dry_run"] == false)
}

fn daily_skip<'a>(records: &'a [Reservation], day: &str, manual_live: bool) -> Result<Option<&'a str>> {
    // Validate confirmed receipts and block unresolved attempts in BOTH modes.
    let confirmed = confirmed_for_day(records, day)?;
    Ok(if manual_live { None } else { confirmed })
}

fn reservation_allowed(records: &[Reservation], day: &str, story: &str, manual_live: bool) -> Result<()> {
    // A manual dispatch can only bypass a confirmed same-day receipt for a
    // DIFFERENT topic. Never bypass reserved/attempted/uncertain records.
    confirmed_for_day(records, day)?;
    anyhow::ensure!(
        !records.iter().any(|record| record.phase != Phase::Rejected && record.story == story),
        "story already reserved or published"
    );
    anyhow::ensure!(
        !records.iter().any(|record| record.day == day && record.phase != Phase::Rejected
            && (!manual_live || record.phase != Phase::Confirmed)),
        "day already reserved"
    );
    Ok(())
}

pub struct LiveGit {
    root: PathBuf,
    branch: String,
    path: PathBuf,
    expected: String,
    manual_live: bool,
}

pub fn live_branch(
    event: &Value,
    name: &str,
    reference: &str,
    workflow: &str,
    repository: &str,
) -> Result<String> {
    let branch = event["repository"]["default_branch"]
        .as_str()
        .context("missing default branch")?;
    let scheduled_live = name == "schedule";
    let manual_live = explicit_manual_live(event, name);
    let live = scheduled_live || manual_live;
    let rust_preview_workflow =
        workflow == format!("{repository}/.github/workflows/rust-preview.yml@{reference}");
    anyhow::ensure!(
        live && !repository.is_empty()
            && event["repository"]["full_name"].as_str() == Some(repository)
            && reference == format!("refs/heads/{branch}")
            && rust_preview_workflow,
        "publishing is restricted to the scheduled or explicitly live default-branch workflow"
    );
    Ok(branch.to_string())
}

fn git(root: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .context("run git")?;
    anyhow::ensure!(
        output.status.success(),
        "Git {} failed; publishing halted",
        args[0]
    );
    Ok(String::from_utf8(output.stdout)?.trim().to_string())
}

impl LiveGit {
    pub fn authorize(author: &str) -> Result<Self> {
        anyhow::ensure!(
            env::var("GITHUB_ACTIONS").as_deref() == Ok("true")
                && env::var("LINKEDIN_RUST_LIVE").as_deref() == Ok("1"),
            "Rust publishing is disabled"
        );
        let event = serde_json::from_slice(&fs::read(env::var("GITHUB_EVENT_PATH")?)?)?;
        let repository = env::var("GITHUB_REPOSITORY")?;
        let event_name = env::var("GITHUB_EVENT_NAME")?;
        let branch = live_branch(
            &event,
            &event_name,
            &env::var("GITHUB_REF")?,
            &env::var("GITHUB_WORKFLOW_REF")?,
            &repository,
        )?;
        let root = env::current_dir()?;
        anyhow::ensure!(
            git(&root, &["status", "--porcelain", "--untracked-files=no"])?.is_empty(),
            "publishing requires a clean checkout"
        );
        let expected = git(&root, &["rev-parse", "HEAD"])?;
        anyhow::ensure!(
            expected == env::var("GITHUB_SHA")?
                && git(&root, &["remote", "get-url", "origin"])?.trim_end_matches(".git")
                    == format!("https://github.com/{repository}"),
            "publishing checkout does not match the authorized GitHub workflow revision"
        );
        let key = format!("{:x}", Sha256::digest(author.as_bytes()));
        let path = PathBuf::from(format!(".linkedin-publications/{key}.json"));
        let state = Self {
            root,
            branch,
            path,
            expected,
            manual_live: explicit_manual_live(&event, &event_name),
        };
        state.verify_tip()?;
        Ok(state)
    }

    fn verify_tip(&self) -> Result<()> {
        let reference = format!("refs/heads/{}", self.branch);
        let remote = git(
            &self.root,
            &["ls-remote", "--exit-code", "origin", &reference],
        )?;
        anyhow::ensure!(
            remote.split_whitespace().next() == Some(&self.expected),
            "remote branch advanced; restart from its current history"
        );
        Ok(())
    }

    fn read(&self) -> Result<Vec<Reservation>> {
        match fs::read(self.root.join(&self.path)) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error.into()),
        }
    }

    pub fn allows_additional_today(&self) -> bool {
        self.manual_live
    }

    /// Read-only preflight: a confirmed post today is a normal skip for
    /// scheduled runs. Only explicitly authorized manual runs may continue.
    /// reserve() still verifies the remote and all applicable guards.
    pub fn confirmed_today(&self) -> Result<Option<(String, String)>> {
        self.verify_tip()?;
        let day = Utc::now().with_timezone(&FixedOffset::east_opt(19_800).unwrap()).format("%F").to_string();
        let records = self.read()?;
        Ok(daily_skip(&records, &day, self.manual_live)?.map(|id| (day, id.to_owned())))
    }

    pub fn reserve(&mut self, article: &Article) -> Result<Reservation> {
        self.verify_tip()?;
        let day = Utc::now()
            .with_timezone(&FixedOffset::east_opt(19_800).unwrap())
            .format("%F")
            .to_string();
        let story = news::canonical(&article.link)?;
        let records = self.read()?;
        anyhow::ensure!(
            !self.root.join(format!(".linkedin-publish-{day}")).exists(),
            "Python already reserved today's posting slot"
        );
        reservation_allowed(&records, &day, &story, self.manual_live)?;
        // Recheck URL/topic history immediately before reserving, rather than
        // relying only on the earlier adaptive candidate selection.
        anyhow::ensure!(
            !already_posted(article, &history_at(&self.root)?),
            "story or topic already published"
        );
        let reservation = Reservation {
            phase: Phase::Reserved,
            day,
            story,
            post_id: None,
        };
        self.persist(&reservation, None)?;
        Ok(reservation)
    }

    pub fn persist(
        &mut self,
        reservation: &Reservation,
        article: Option<(&Article, &str)>,
    ) -> Result<()> {
        self.verify_tip()?;
        let mut records = self.read()?;
        let previous = records
            .iter()
            .find(|item| item.day == reservation.day && item.story == reservation.story);
        anyhow::ensure!(
            transition_allowed(previous.map(|item| &item.phase), &reservation.phase),
            "invalid publication transition"
        );
        records.retain(|item| item.day != reservation.day || item.story != reservation.story);
        records.push(serde_json::from_value(serde_json::to_value(reservation)?)?);
        fs::create_dir_all(
            self.root
                .join(self.path.parent().context("state directory")?),
        )?;
        fs::write(
            self.root.join(&self.path),
            serde_json::to_vec_pretty(&records)?,
        )?;
        git(
            &self.root,
            &["add", "--", self.path.to_str().context("state path")?],
        )?;
        if let Some((article, caption)) = article {
            let mut history = history_at(&self.root)?;
            history.push(json!({"link": article.link, "title": article.title}));
            fs::write(
                self.root.join("posted.json"),
                serde_json::to_vec_pretty(&history)?,
            )?;
            git(&self.root, &["add", "--", "posted.json"])?;
            append_post_log(
                &self.root,
                article,
                caption,
                reservation
                    .post_id
                    .as_deref()
                    .context("missing confirmed post ID")?,
            )?;
            git(&self.root, &["add", "--", "post_log.csv"])?;
        }
        git(
            &self.root,
            &["commit", "-m", "Record LinkedIn publication transition"],
        )?;
        let next = git(&self.root, &["rev-parse", "HEAD"])?;
        git(
            &self.root,
            &[
                "push",
                "origin",
                &format!("HEAD:refs/heads/{}", self.branch),
            ],
        )?;
        self.expected = next;
        self.verify_tip()
    }
}

fn append_post_log(root: &Path, article: &Article, caption: &str, id: &str) -> Result<()> {
    let file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(root.join("post_log.csv"))?;
    let empty = file.metadata()?.len() == 0;
    let mut writer = csv::Writer::from_writer(file);
    if empty {
        writer.write_record([
            "date_utc",
            "title",
            "link",
            "post_id",
            "with_image",
            "angle",
            "chars",
            "hashtags",
            "impressions",
            "reactions",
            "comments",
            "reposts",
        ])?;
    }
    writer.write_record([
        Utc::now().format("%Y-%m-%d %H:%M").to_string(),
        article.title.clone(),
        article.link.clone(),
        id.to_string(),
        "yes".into(),
        "rust".into(),
        caption.chars().count().to_string(),
        caption
            .split_whitespace()
            .filter(|word| word.starts_with('#'))
            .count()
            .to_string(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
    ])?;
    writer.flush()?;
    Ok(())
}

pub fn history() -> Result<Vec<Value>> {
    history_at(Path::new("."))
}

fn history_at(root: &Path) -> Result<Vec<Value>> {
    match fs::read(root.join("posted.json")) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error.into()),
    }
}

pub fn already_posted(article: &Article, history: &[Value]) -> bool {
    let tokens = news::words(&article.title);
    history.iter().any(|item| {
        let link = item.as_str().or_else(|| item["link"].as_str());
        link.and_then(|link| news::canonical(link).ok()).as_deref() == Some(article.link.as_str())
            || item["title"]
                .as_str()
                .is_some_and(|title| news::similar(&tokens, &news::words(title)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmed_daily_skip_requires_valid_receipt_and_no_unresolved_attempt() {
        let receipt = |phase, day: &str, id: Option<&str>| Reservation {
            phase, day: day.into(), story: "https://example.org/story".into(), post_id: id.map(str::to_owned),
        };
        let day = "2026-12-28";
        let confirmed = receipt(Phase::Confirmed, day, Some("urn:li:share:123"));
        assert_eq!(confirmed_for_day(&[confirmed], day).unwrap(), Some("urn:li:share:123"));
        let previous = receipt(Phase::Confirmed, "2026-12-27", Some("urn:li:share:123"));
        assert!(confirmed_for_day(&[previous], day).unwrap().is_none());
        for phase in [Phase::Attempted, Phase::NeedsReconciliation] {
            let today = receipt(Phase::Confirmed, day, Some("urn:li:share:123"));
            let pending = receipt(phase, "2026-12-27", None);
            assert!(confirmed_for_day(&[today, pending], day).is_err());
        }
        assert!(confirmed_for_day(&[receipt(Phase::Confirmed, day, None)], day).is_err());
        assert!(confirmed_for_day(&[receipt(Phase::Confirmed, day, Some("urn:li:share:"))], day).is_err());
        assert!(confirmed_for_day(&[receipt(Phase::Reserved, day, None)], day).unwrap().is_none());
    }

    #[test]
    fn manual_override_allows_only_a_distinct_story_after_confirmed_receipt() {
        let day = "2026-12-28";
        let previous_story = "https://example.org/already-posted";
        let new_story = "https://example.org/new-story";
        let confirmed = Reservation {
            phase: Phase::Confirmed, day: day.into(), story: previous_story.into(),
            post_id: Some("urn:li:share:123".into()),
        };
        let records = vec![confirmed];
        assert_eq!(daily_skip(&records, day, false).unwrap(), Some("urn:li:share:123"));
        assert!(daily_skip(&records, day, true).unwrap().is_none());
        assert!(reservation_allowed(&records, day, new_story, false).is_err());
        assert!(reservation_allowed(&records, day, new_story, true).is_ok());
        // Duplicate URLs are blocked even across dates.
        for attempt_day in [day, "2026-12-29"] {
            assert!(reservation_allowed(&records, attempt_day, previous_story, true).is_err());
        }
    }

    #[test]
    fn manual_override_does_not_bypass_unresolved_or_reserved_same_day() {
        let day = "2026-12-28";
        for phase in [Phase::Reserved, Phase::Attempted, Phase::NeedsReconciliation] {
            let records = vec![Reservation {
                phase, day: day.into(), story: "https://example.org/other".into(), post_id: None,
            }];
            assert!(reservation_allowed(&records, day, "https://example.org/new", true).is_err());
        }
        let pending = vec![Reservation {
            phase: Phase::NeedsReconciliation, day: "2026-12-27".into(),
            story: "https://example.org/other".into(), post_id: None,
        }];
        assert!(daily_skip(&pending, day, true).is_err());
        assert!(reservation_allowed(&pending, day, "https://example.org/new", true).is_err());
        let broken_receipt = vec![Reservation {
            phase: Phase::Confirmed, day: day.into(), story: "https://example.org/other".into(), post_id: None,
        }];
        assert!(daily_skip(&broken_receipt, day, true).is_err());
    }

    #[test]
    fn additional_post_permission_requires_explicit_manual_live_event() {
        let false_string = json!({"inputs":{"dry_run":"false"}});
        let false_bool = json!({"inputs":{"dry_run":false}});
        for event in [false_string, false_bool] {
            assert!(explicit_manual_live(&event, "workflow_dispatch"));
            assert!(!explicit_manual_live(&event, "schedule"));
            assert!(!explicit_manual_live(&event, "push"));
        }
        for event in [json!({}), json!({"inputs":{"dry_run":true}}), json!({"inputs":{"dry_run":"true"}})] {
            assert!(!explicit_manual_live(&event, "workflow_dispatch"));
        }
    }

    #[test]
    fn manual_second_story_is_persisted_with_distinct_receipt_and_history() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let remote = directory.path().join("remote.git");
        let root = directory.path().join("work");
        git(directory.path(), &["init", "--bare", "--initial-branch=main", remote.to_str().unwrap()])?;
        git(directory.path(), &["init", "--initial-branch=main", root.to_str().unwrap()])?;
        git(&root, &["config", "user.name", "Fixture"])?;
        git(&root, &["config", "user.email", "fixture@example.com"])?;
        git(&root, &["commit", "--allow-empty", "-m", "fixture"])?;
        git(&root, &["remote", "add", "origin", remote.to_str().unwrap()])?;
        git(&root, &["push", "origin", "main"])?;
        let expected = git(&root, &["rev-parse", "HEAD"])?;
        let mut live = LiveGit {
            root, branch: "main".into(),
            path: ".linkedin-publications/fixture.json".into(),
            expected, manual_live: false,
        };
        let article = |title: &str, link: &str| Article {
            title: title.into(), link: link.into(), publisher: "example.org".into(),
            summary: "Fixture news story".into(), published_at: Utc::now(),
            score: 7.0, corroborated: true,
        };
        let first = article("Linux kernel introduces scheduler update", "https://example.org/first");
        let second = article("Satellite network launches broadband terminals", "https://example.org/second");
        let alias = article("Linux kernel introduces scheduler update", "https://another.example/alias");
        let caption = "#Linux #Hardware #Software #Engineering #Technology #Updates #Systems #Research #Developers #OpenSource";
        let mut receipt = live.reserve(&first)?;
        receipt.phase = Phase::Attempted;
        live.persist(&receipt, None)?;
        receipt.phase = Phase::Confirmed;
        receipt.post_id = Some("urn:li:share:123".into());
        live.persist(&receipt, Some((&first, caption)))?;
        assert!(live.confirmed_today()?.is_some());
        assert!(live.reserve(&second).is_err());

        live.manual_live = true; // authorized manual-mode path, tested without credentials
        assert!(live.confirmed_today()?.is_none());
        assert!(live.reserve(&first).is_err());
        assert!(live.reserve(&alias).is_err()); // final history check catches other URLs
        let mut next = live.reserve(&second)?;
        assert!(live.reserve(&article("New independent technology story", "https://example.org/third")).is_err());
        next.phase = Phase::Attempted;
        live.persist(&next, None)?;
        next.phase = Phase::Confirmed;
        next.post_id = Some("urn:li:share:456".into());
        live.persist(&next, Some((&second, caption)))?;

        let records: Vec<Reservation> = serde_json::from_str(&git(
            &remote, &["show", "main:.linkedin-publications/fixture.json"]
        )?)?;
        assert_eq!(records.len(), 2);
        assert!(records.iter().all(|r| r.phase == Phase::Confirmed));
        assert!(records.iter().any(|r| r.post_id.as_deref() == Some("urn:li:share:123")));
        assert!(records.iter().any(|r| r.post_id.as_deref() == Some("urn:li:share:456")));
        let history = history_at(&live.root)?;
        assert_eq!(history.len(), 2);
        assert!(already_posted(&first, &history) && already_posted(&second, &history));
        Ok(())
    }

    #[test]
    fn remote_reservation_rejects_competitor_and_persists_uncertainty() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let remote = directory.path().join("remote.git");
        let first = directory.path().join("first");
        let second = directory.path().join("second");
        git(
            directory.path(),
            &[
                "init",
                "--bare",
                "--initial-branch=main",
                remote.to_str().unwrap(),
            ],
        )?;
        git(
            directory.path(),
            &["init", "--initial-branch=main", first.to_str().unwrap()],
        )?;
        for (name, value) in [
            ("user.name", "Fixture"),
            ("user.email", "fixture@example.com"),
        ] {
            git(&first, &["config", name, value])?;
        }
        git(&first, &["commit", "--allow-empty", "-m", "fixture"])?;
        git(
            &first,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        )?;
        git(&first, &["push", "origin", "main"])?;
        git(
            directory.path(),
            &["clone", remote.to_str().unwrap(), second.to_str().unwrap()],
        )?;
        let start = git(&first, &["rev-parse", "HEAD"])?;
        let store = |root| LiveGit {
            root,
            branch: "main".into(),
            path: ".linkedin-publications/fixture.json".into(),
            expected: start.clone(),
            manual_live: false,
        };
        let mut owner = store(first);
        let mut competitor = store(second);
        let mut record = Reservation {
            phase: Phase::Reserved,
            day: "2026-12-15".into(),
            story: "https://example.com/article".into(),
            post_id: None,
        };
        owner.persist(&record, None)?;
        assert!(competitor.persist(&record, None).is_err());
        record.phase = Phase::Attempted;
        owner.persist(&record, None)?;
        record.phase = Phase::NeedsReconciliation;
        owner.persist(&record, None)?;
        let remote_record = git(
            &remote,
            &["show", "main:.linkedin-publications/fixture.json"],
        )?;
        let saved: Vec<Reservation> = serde_json::from_str(&remote_record)?;
        assert_eq!(saved[0].phase, Phase::NeedsReconciliation);
        Ok(())
    }
    #[test]
    fn uncertain_attempt_cannot_be_retried() {
        assert!(transition_allowed(None, &Phase::Reserved));
        assert!(transition_allowed(
            Some(&Phase::Reserved),
            &Phase::Attempted
        ));
        assert!(transition_allowed(
            Some(&Phase::Attempted),
            &Phase::NeedsReconciliation
        ));
        assert!(!transition_allowed(
            Some(&Phase::Attempted),
            &Phase::Reserved
        ));
        assert!(!transition_allowed(
            Some(&Phase::NeedsReconciliation),
            &Phase::Attempted
        ));
        assert!(transition_allowed(Some(&Phase::Rejected), &Phase::Reserved));
    }
    #[test]
    fn branch_and_dry_run_gate() {
        let event = json!({"repository":{"default_branch":"main","full_name":"owner/project"},"inputs":{"dry_run":"false"}});
        let python_workflow = "owner/project/.github/workflows/post.yml@refs/heads/main";
        let rust_workflow = "owner/project/.github/workflows/rust-preview.yml@refs/heads/main";
        assert!(live_branch(
            &event,
            "workflow_dispatch",
            "refs/heads/branch",
            rust_workflow,
            "owner/project"
        )
        .is_err());
        assert!(live_branch(
            &event,
            "push",
            "refs/heads/main",
            rust_workflow,
            "owner/project"
        )
        .is_err());
        assert!(live_branch(
            &event,
            "workflow_dispatch",
            "refs/heads/main",
            python_workflow,
            "owner/project"
        )
        .is_err());
        assert!(live_branch(
            &event,
            "workflow_dispatch",
            "refs/heads/main",
            rust_workflow,
            "owner/project"
        )
        .is_ok());
        assert!(live_branch(
            &event,
            "schedule",
            "refs/heads/main",
            rust_workflow,
            "owner/project"
        )
        .is_ok());
        assert!(live_branch(
            &event,
            "schedule",
            "refs/heads/main",
            python_workflow,
            "owner/project"
        )
        .is_err());
        let bool_false = json!({"repository":{"default_branch":"main","full_name":"owner/project"},"inputs":{"dry_run":false}});
        assert!(live_branch(
            &bool_false,
            "workflow_dispatch",
            "refs/heads/main",
            rust_workflow,
            "owner/project"
        )
        .is_ok());
        assert!(live_branch(
            &event,
            "workflow_dispatch",
            "refs/heads/main",
            rust_workflow,
            "owner/other"
        )
        .is_err());
        let preview = json!({"repository":{"default_branch":"main","full_name":"owner/project"},"inputs":{"dry_run":"true"}});
        assert!(live_branch(
            &preview,
            "workflow_dispatch",
            "refs/heads/main",
            rust_workflow,
            "owner/project"
        )
        .is_err());
    }
}
