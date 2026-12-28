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
    if let Some(record) = records.iter().find(|record| record.day == day && record.phase == Phase::Confirmed) {
        let id = record.post_id.as_deref().context("confirmed publication has no post ID")?;
        anyhow::ensure!(
            id.strip_prefix("urn:li:share:").or_else(|| id.strip_prefix("urn:li:ugcPost:"))
                .is_some_and(|value| !value.is_empty() && value.bytes().all(|c| c.is_ascii_digit())),
            "confirmed publication has an invalid post ID"
        );
        return Ok(Some(id));
    }
    Ok(None)
}

pub struct LiveGit {
    root: PathBuf,
    branch: String,
    path: PathBuf,
    expected: String,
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
    let manual_live = name == "workflow_dispatch"
        && (event["inputs"]["dry_run"] == "false" || event["inputs"]["dry_run"] == false);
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
        let branch = live_branch(
            &event,
            &env::var("GITHUB_EVENT_NAME")?,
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

    /// Read-only preflight: a confirmed post today is a normal daily skip.
    /// reserve() still verifies the remote and all day/story guards before creation.
    pub fn confirmed_today(&self) -> Result<Option<(String, String)>> {
        self.verify_tip()?;
        let day = Utc::now().with_timezone(&FixedOffset::east_opt(19_800).unwrap()).format("%F").to_string();
        let records = self.read()?;
        Ok(confirmed_for_day(&records, &day)?.map(|id| (day, id.to_owned())))
    }

    pub fn reserve(&mut self, article: &Article) -> Result<Reservation> {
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
        anyhow::ensure!(
            !records.iter().any(|record| matches!(
                record.phase,
                Phase::Attempted | Phase::NeedsReconciliation
            )),
            "an earlier publishing attempt requires reconciliation"
        );
        anyhow::ensure!(
            !records.iter().any(|record| record.phase != Phase::Rejected
                && (record.day == day || record.story == story)),
            "day or story already reserved"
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
