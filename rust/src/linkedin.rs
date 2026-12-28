use anyhow::{bail, Context, Result};
use chrono::{DateTime, Duration as Days, Utc};
use reqwest::{Client, RequestBuilder, Url};
use serde_json::{json, Value};
use std::{env, fs::OpenOptions, io::Write, path::Path, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub struct LinkedIn<'a> {
    client: &'a Client,
    token: String,
    pub author: String,
}
pub enum Outcome {
    Confirmed(String),
    Rejected(u16),
    Ambiguous,
}

impl<'a> LinkedIn<'a> {
    pub fn from_env(client: &'a Client) -> Result<Self> {
        let token = env::var("LINKEDIN_TOKEN").context("missing LINKEDIN_TOKEN")?;
        let author = env::var("LINKEDIN_AUTHOR").context("missing LINKEDIN_AUTHOR")?;
        anyhow::ensure!(
            !token.trim().is_empty() && author.starts_with("urn:li:person:"),
            "LinkedIn member credentials are incomplete"
        );
        if let Ok(value) = env::var("LINKEDIN_TOKEN_EXPIRES_AT") {
            if !value.trim().is_empty() {
                let expiry = DateTime::parse_from_rfc3339(&value)
                    .context("invalid token expiry timestamp")?;
                let remaining = expiry.signed_duration_since(Utc::now());
                anyhow::ensure!(
                    remaining > Days::zero(),
                    "LinkedIn token expired; run auth login"
                );
                if remaining < Days::days(7) {
                    eprintln!("LinkedIn token expires within seven days");
                }
            }
        }
        Ok(Self {
            client,
            token,
            author,
        })
    }

    pub async fn check(&self) -> Result<()> {
        let subject = whoami(self.client, &self.token).await?;
        anyhow::ensure!(
            self.author == format!("urn:li:person:{subject}"),
            "LinkedIn author does not match token"
        );
        Ok(())
    }

    fn headers(&self, request: RequestBuilder) -> RequestBuilder {
        request
            .bearer_auth(&self.token)
            .header(
                "LinkedIn-Version",
                env::var("LINKEDIN_VERSION").unwrap_or_else(|_| "202609".into()),
            )
            .header("X-Restli-Protocol-Version", "2.0.0")
    }

    pub async fn upload(&self, path: &Path) -> Result<String> {
        let bytes = std::fs::read(path)?;
        anyhow::ensure!(
            (10_240..=10_000_000).contains(&bytes.len()),
            "invalid image size"
        );
        let response = self
            .headers(
                self.client
                    .post("https://api.linkedin.com/rest/images?action=initializeUpload"),
            )
            .json(&json!({"initializeUploadRequest":{"owner":self.author}}))
            .send()
            .await
            .map_err(|_| anyhow::anyhow!("could not initialize LinkedIn media upload"))?;
        let status = response.status();
        anyhow::ensure!(
            status.is_success(),
            "LinkedIn media initialization returned HTTP {status}"
        );
        let body: Value = response
            .json()
            .await
            .context("invalid media initialization response")?;
        let target = Url::parse(
            body["value"]["uploadUrl"]
                .as_str()
                .context("missing upload URL")?,
        )
        .map_err(|_| anyhow::anyhow!("invalid upload URL"))?;
        anyhow::ensure!(
            valid_upload_url(&target),
            "unexpected LinkedIn media upload host"
        );
        let id = body["value"]["image"]
            .as_str()
            .filter(|id| id.starts_with("urn:li:image:"))
            .context("missing media ID")?;
        let response = self
            .client
            .put(target)
            .bearer_auth(&self.token)
            .body(bytes)
            .send()
            .await
            .map_err(|_| anyhow::anyhow!("LinkedIn image upload failed"))?;
        anyhow::ensure!(
            response.status().is_success(),
            "LinkedIn media upload returned HTTP {}",
            response.status()
        );
        Ok(id.into())
    }

    pub async fn publish(&self, text: &str, image: &str, alt: &str) -> Outcome {
        let escaped = escape_commentary(text);
        let response = self.headers(self.client.post("https://api.linkedin.com/rest/posts"))
            .json(&json!({"author":self.author,"commentary":escaped,"visibility":"PUBLIC",
                "distribution":{"feedDistribution":"MAIN_FEED","targetEntities":[],"thirdPartyDistributionChannels":[]},
                "lifecycleState":"PUBLISHED","isReshareDisabledByAuthor":false,
                "content":{"media":{"id":image,"altText":alt.chars().take(250).collect::<String>()}}}))
            .send().await;
        if let Ok(response) = response {
            let status = response.status().as_u16();
            if status == 201 {
                if let Some(id) = response
                    .headers()
                    .get("x-restli-id")
                    .and_then(|value| value.to_str().ok())
                    .filter(|id| {
                        id.starts_with("urn:li:share:") || id.starts_with("urn:li:ugcPost:")
                    })
                {
                    return Outcome::Confirmed(id.into());
                }
            } else if matches!(status, 400 | 401 | 403 | 404 | 413 | 422 | 429) {
                return Outcome::Rejected(status);
            }
        }
        Outcome::Ambiguous
    }

    pub async fn source_comment(&self, id: &str, link: &str) {
        let id: String = url::form_urlencoded::byte_serialize(id.as_bytes()).collect();
        let result = self
            .headers(self.client.post(format!(
                "https://api.linkedin.com/rest/socialActions/{id}/comments"
            )))
            .json(&json!({"actor":self.author,"message":{"text":format!("Source: {link}")}}))
            .send()
            .await;
        if !result.is_ok_and(|response| response.status().is_success()) {
            eprintln!("Published successfully but could not add source comment");
        }
    }
}

/// Preserve LinkedIn commentary escaping in both validation and publication.
pub(crate) fn escape_commentary(text: &str) -> String {
    text.chars()
        .flat_map(|character| {
            "\\|{}@[]()<>*_~"
                .contains(character)
                .then_some('\\')
                .into_iter()
                .chain([character])
        })
        .collect()
}

fn valid_upload_url(target: &Url) -> bool {
    target.scheme() == "https"
        && target.username().is_empty()
        && target.password().is_none()
        && target.port().is_none()
        && target.fragment().is_none()
        && target.host_str().is_some_and(|host| {
            (host == "www.linkedin.com" && target.path().starts_with("/dms-uploads/"))
                || host == "licdn.com"
                || host.ends_with(".licdn.com")
        })
}

#[cfg(test)]
mod upload_url_tests {
    use super::*;

    #[test]
    fn accepts_documented_linkedin_upload_url_and_rejects_lookalikes() {
        for url in [
            "https://www.linkedin.com/dms-uploads/id/uploaded-image/0?sync=0",
            "https://dms.licdn.com/dms-uploads/id/uploaded-image/0",
        ] {
            assert!(valid_upload_url(&Url::parse(url).unwrap()));
        }
        for url in [
            "https://www.linkedin.com.evil.test/dms-uploads/id",
            "https://evil.test/dms-uploads/id",
            "http://www.linkedin.com/dms-uploads/id",
            "https://www.linkedin.com:444/dms-uploads/id",
            "https://www.linkedin.com/other/id",
        ] {
            assert!(!valid_upload_url(&Url::parse(url).unwrap()));
        }
    }
}

async fn whoami(client: &Client, token: &str) -> Result<String> {
    let response = client
        .get("https://api.linkedin.com/v2/userinfo")
        .bearer_auth(token)
        .timeout(Duration::from_secs(4))
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("LinkedIn preflight unavailable"))?;
    anyhow::ensure!(
        response.status().is_success(),
        "LinkedIn preflight returned HTTP {}; reauthorize if revoked",
        response.status()
    );
    let body: Value = response.json().await?;
    Ok(body["sub"]
        .as_str()
        .filter(|value| !value.is_empty())
        .context("LinkedIn did not return the member ID")?
        .into())
}

fn callback(request: &str, state: &str) -> Option<String> {
    let target = request
        .lines()
        .next()?
        .strip_prefix("GET ")?
        .split_whitespace()
        .next()?;
    let url = Url::parse(&format!("http://localhost:8000{target}")).ok()?;
    if url.path() != "/callback" {
        return None;
    }
    let mut states = Vec::new();
    let mut codes = Vec::new();
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "state" => states.push(value),
            "code" => codes.push(value),
            "error" => return None,
            _ => {}
        }
    }
    if states.len() != 1 || states[0] != state || codes.len() != 1 || codes[0].is_empty() {
        return None;
    }
    Some(codes.remove(0).into_owned())
}

async fn wait_for_code(listener: &tokio::net::TcpListener, state: &str) -> Result<String> {
    loop {
        let (mut socket, _) = listener.accept().await?;
        let mut request = Vec::new();
        if tokio::time::timeout(Duration::from_secs(2), async {
            while request.len() < 8192 && !request.ends_with(b"\r\n\r\n") {
                let byte = socket.read_u8().await?;
                request.push(byte);
            }
            Ok::<_, std::io::Error>(())
        })
        .await
        .is_err()
        {
            continue;
        }
        let code = std::str::from_utf8(&request)
            .ok()
            .and_then(|value| callback(value, state));
        let response = if code.is_some() {
            "HTTP/1.1 200 OK\r\nCache-Control: no-store\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\nAuthorization received. Return to your terminal."
        } else {
            "HTTP/1.1 400 Bad Request\r\nCache-Control: no-store\r\nConnection: close\r\n\r\nInvalid authorization callback."
        };
        let _ = tokio::time::timeout(
            Duration::from_secs(2),
            socket.write_all(response.as_bytes()),
        )
        .await;
        if let Some(code) = code {
            return Ok(code);
        }
    }
}

pub async fn login(client: &Client) -> Result<()> {
    let id = env::var("LINKEDIN_CLIENT_ID")
        .or_else(|_| env::var("LI_CLIENT_ID"))
        .context("missing OAuth Client ID")?;
    let secret = env::var("LINKEDIN_CLIENT_SECRET")
        .or_else(|_| env::var("LI_CLIENT_SECRET"))
        .context("missing OAuth Client Secret")?;
    let state = format!("{:032x}", rand::random::<u128>());
    let redirect = "http://localhost:8000/callback";
    let listener = tokio::net::TcpListener::bind("127.0.0.1:8000")
        .await
        .context("could not bind OAuth listener")?;
    let url = Url::parse_with_params(
        "https://www.linkedin.com/oauth/v2/authorization",
        [
            ("response_type", "code"),
            ("client_id", &id),
            ("redirect_uri", redirect),
            ("state", &state),
            ("scope", "w_member_social openid profile"),
        ],
    )?;
    println!("Open the authorization link in your browser:\n{url}");
    let code = tokio::time::timeout(Duration::from_secs(180), wait_for_code(&listener, &state))
        .await
        .context("OAuth callback timed out")??;
    let response = client
        .post("https://www.linkedin.com/oauth/v2/accessToken")
        .form(&[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", redirect),
            ("client_id", &id),
            ("client_secret", &secret),
        ])
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("OAuth token endpoint unavailable"))?;
    if !response.status().is_success() {
        bail!(
            "OAuth token exchange returned HTTP {}; verify current app credentials",
            response.status()
        );
    }
    let body: Value = response.json().await?;
    let token = body["access_token"]
        .as_str()
        .context("missing access token")?;
    let member = whoami(client, token).await?;
    let ttl = body["expires_in"]
        .as_i64()
        .filter(|n| (1..=31_536_000).contains(n))
        .context("invalid token lifetime")?;
    let expires = (Utc::now() + Days::seconds(ttl)).to_rfc3339();
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(".linkedin_token.txt")
        .context("move the previous local token file before creating a new token file")?;
    writeln!(file, "LINKEDIN_TOKEN={token}\nLINKEDIN_AUTHOR=urn:li:person:{member}\nLINKEDIN_TOKEN_EXPIRES_AT={expires}")?;
    println!("Saved .linkedin_token.txt. Copy values into repository secrets and remove the local file afterward.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn callback_requires_correct_unique_state() {
        assert_eq!(
            callback("GET /callback?code=fixture&state=ok HTTP/1.1", "ok").as_deref(),
            Some("fixture")
        );
        assert!(callback("GET /callback?code=fixture&state=other HTTP/1.1", "ok").is_none());
        assert!(callback(
            "GET /callback?code=fixture&state=ok&state=other HTTP/1.1",
            "ok"
        )
        .is_none());
    }
}
