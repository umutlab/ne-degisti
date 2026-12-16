//! "Is there a newer release?" check against GitHub Releases.
//! Nothing is downloaded or executed; the UI only opens the release page.
use semver::Version;
use std::time::Duration;
use ureq::tls::{RootCerts, TlsConfig};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateStatus {
    NotConfigured,
    UpToDate,
    /// The repository has no published release, or cannot be seen.
    NoRelease,
    Available {
        version: String,
        url: String,
    },
    Failed(String),
}

const MAX_RESPONSE_BYTES: u64 = 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(10);

/// `https://github.com/owner/repo` -> `owner/repo`. Anything else is rejected.
pub fn repo_slug(repository: &str) -> Option<String> {
    let path = repository.strip_prefix("https://github.com/")?;
    let path = path.strip_suffix('/').unwrap_or(path);
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, name) = path.split_once('/')?;
    let valid = |part: &str| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    (valid(owner) && valid(name)).then(|| format!("{owner}/{name}"))
}

/// Reads GitHub's "latest release" answer. The link is rebuilt from the parsed
/// version tag so that nothing from the response can point the user elsewhere.
pub fn evaluate(current: &str, slug: &str, json: &str) -> UpdateStatus {
    let unreadable = || UpdateStatus::Failed("Sunucunun yanıtı anlaşılamadı.".into());
    let Ok(value) = serde_json::from_str::<serde_json::Value>(json) else {
        return unreadable();
    };
    let Some(tag) = value.get("tag_name").and_then(|t| t.as_str()) else {
        return unreadable();
    };
    let parsed = Version::parse(tag.strip_prefix('v').unwrap_or(tag));
    let (Ok(latest), Ok(current)) = (parsed, Version::parse(current)) else {
        return unreadable();
    };
    if latest <= current {
        return UpdateStatus::UpToDate;
    }
    UpdateStatus::Available {
        version: latest.to_string(),
        url: format!("https://github.com/{slug}/releases/tag/{tag}"),
    }
}

/// Blocking; call from a background thread.
pub fn check(repository: &str, current: &str) -> UpdateStatus {
    let Some(slug) = repo_slug(repository) else {
        return UpdateStatus::NotConfigured;
    };
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .https_only(true)
        // Trust what Windows trusts, so HTTPS-scanning antivirus and company
        // proxies do not break the check.
        .tls_config(
            TlsConfig::builder()
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .user_agent("ne-degisti-update-check")
        .build()
        .into();
    let url = format!("https://api.github.com/repos/{slug}/releases/latest");
    let body = agent.get(&url).call().and_then(|mut response| {
        response
            .body_mut()
            .with_config()
            .limit(MAX_RESPONSE_BYTES)
            .read_to_string()
    });
    match body {
        Ok(json) => evaluate(current, &slug, &json),
        // GitHub answers 404 while a repository has no release yet.
        Err(ureq::Error::StatusCode(404)) => UpdateStatus::NoRelease,
        Err(_) => UpdateStatus::Failed("Güncelleme sunucusuna ulaşılamadı.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_github_https_repositories() {
        assert_eq!(
            repo_slug("https://github.com/ali/ne-degisti").as_deref(),
            Some("ali/ne-degisti")
        );
        assert_eq!(
            repo_slug("https://github.com/ali/ne-degisti.git/").as_deref(),
            Some("ali/ne-degisti")
        );
        for bad in [
            "",
            "http://github.com/a/b",
            "https://github.com.evil.com/a/b",
            "https://github.com/a",
            "https://github.com/a/b/c",
            "https://github.com/a/..",
            "https://github.com/a/b?x=1",
        ] {
            assert_eq!(repo_slug(bad), None, "{bad}");
        }
    }

    #[test]
    fn newer_tag_is_offered_with_a_url_we_build_ourselves() {
        let json = r#"{"tag_name":"v1.2.0","html_url":"https://evil.example/x"}"#;
        assert_eq!(
            evaluate("1.1.9", "a/b", json),
            UpdateStatus::Available {
                version: "1.2.0".into(),
                url: "https://github.com/a/b/releases/tag/v1.2.0".into()
            }
        );
    }

    #[test]
    fn same_or_older_tag_is_up_to_date() {
        assert_eq!(
            evaluate("1.2.0", "a/b", r#"{"tag_name":"v1.2.0"}"#),
            UpdateStatus::UpToDate
        );
        assert_eq!(
            evaluate("1.10.0", "a/b", r#"{"tag_name":"1.9.0"}"#),
            UpdateStatus::UpToDate
        );
    }

    #[test]
    fn garbage_answers_fail_cleanly() {
        for json in ["", "<html>", "{}", r#"{"tag_name":"../../x"}"#] {
            assert!(
                matches!(evaluate("1.0.0", "a/b", json), UpdateStatus::Failed(_)),
                "{json}"
            );
        }
    }

    /// Needs the network: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn reaches_github() {
        let status = check("https://github.com/emilk/egui", "0.0.1");
        assert!(
            matches!(status, UpdateStatus::Available { .. }),
            "{status:?}"
        );
    }

    #[test]
    fn unconfigured_repository_never_touches_the_network() {
        assert_eq!(check("", "1.0.0"), UpdateStatus::NotConfigured);
    }
}
