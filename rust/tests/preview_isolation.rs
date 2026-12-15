use serde_json::json;
use std::{fs, process::Command};

#[test]
fn feature_branch_publish_is_denied_even_with_credentials() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let event = root.path().join("event.json");
    fs::write(
        &event,
        serde_json::to_vec(&json!({
            "repository": {"default_branch": "main", "full_name": "owner/project"},
            "inputs": {"dry_run": "false"}
        }))?,
    )?;
    let result = Command::new(env!("CARGO_BIN_EXE_linkedin-poster"))
        .current_dir(root.path())
        .args(["publish"])
        .env("GITHUB_ACTIONS", "true")
        .env("LINKEDIN_RUST_LIVE", "1")
        .env("LINKEDIN_TOKEN", "fixture-token")
        .env("LINKEDIN_AUTHOR", "urn:li:person:fixture")
        .env("LINKEDIN_TOKEN_EXPIRES_AT", "")
        .env("GITHUB_EVENT_PATH", &event)
        .env("GITHUB_EVENT_NAME", "workflow_dispatch")
        .env("GITHUB_REPOSITORY", "owner/project")
        .env("GITHUB_REF", "refs/heads/codex/rust-migration")
        .env(
            "GITHUB_WORKFLOW_REF",
            "owner/project/.github/workflows/post.yml@refs/heads/codex/rust-migration",
        )
        .output()?;
    assert!(!result.status.success());
    assert!(String::from_utf8(result.stderr)?.contains("restricted to"));
    assert!(!root.path().join("preview.txt").exists());
    assert!(!root.path().join(".linkedin-publications").exists());
    Ok(())
}
