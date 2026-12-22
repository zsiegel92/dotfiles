//! Open pull requests using the configured hosting provider.
use crate::repo::Repo;
use anyhow::{bail, Context, Result};
use std::{
    ffi::OsStr,
    io::Write,
    process::{Command, Stdio},
};

pub const HELP: &str = "Open the selected branch's pull request with gh/glab when available, or the provider's branch-filtered pull request list in a browser. FZ_PR_PROVIDER=github|gitlab|stash selects the provider (default: infer from origin, otherwise GitLab). FZ_GITHUB_URL, FZ_GITLAB_URL and FZ_STASH_URL override the web server base URL for self-hosted instances. FZ_STASH_PROJECT and FZ_STASH_REPO override the project key and repo slug inferred from origin. FZ_STASH_TOKEN optionally authenticates a direct PR lookup against the Stash REST API.";

fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// Resolve an open outgoing PR through Bitbucket Server's REST API.
fn stash_lookup(api: &str, branch: &str) -> Option<String> {
    let mut request = Command::new("curl");
    request.args([
        "--silent",
        "--fail",
        "--max-time",
        "8",
        "--header",
        "Accept: application/json",
    ]);
    let token = std::env::var("FZ_STASH_TOKEN").ok();
    if token.is_some() {
        request.args(["--header", "@-"]);
    }
    let mut child = request
        .arg(api)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    if let Some(token) = token {
        let mut stdin = child.stdin.take()?;
        writeln!(stdin, "Authorization: Bearer {token}").ok()?;
    }
    let output = child.wait_with_output().ok()?;
    if !output.status.success() {
        return None;
    }
    let data: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    let reference = format!("refs/heads/{branch}");
    let pr = data["values"]
        .as_array()?
        .iter()
        .find(|pr| pr["fromRef"]["id"].as_str() == Some(&reference))?;
    Some(pr["links"]["self"][0]["href"].as_str()?.to_owned())
}

pub fn open(repo: &Repo, branch: &str) -> Result<()> {
    let remote = repo
        .git
        .config_snapshot()
        .string("remote.origin.url")
        .context("origin remote is required")?
        .to_string();
    let (host, path) = if let Some((_, rest)) = remote.split_once("://") {
        rest.split_once('/').context("invalid origin URL")?
    } else {
        remote.split_once(':').context("invalid origin URL")?
    };
    let host = host.rsplit('@').next().unwrap_or(host);
    let path = path.trim_matches('/').trim_end_matches(".git");
    let provider = std::env::var("FZ_PR_PROVIDER").unwrap_or_else(|_| {
        if host.contains("github") {
            "github"
        } else if host.contains("stash") || host.contains("bitbucket") {
            "stash"
        } else {
            "gitlab"
        }
        .into()
    });
    let base = |name: &str| {
        std::env::var(name)
            .unwrap_or_else(|_| format!("https://{host}"))
            .trim_end_matches('/')
            .to_owned()
    };
    let branch_name = branch.to_owned();
    let branch = encode(branch);
    let mut stash_api = None;
    let url = match provider.as_str() {
        "github" => format!(
            "{}/{path}/pulls?q=is%3Apr+head%3A{branch}",
            base("FZ_GITHUB_URL")
        ),
        "gitlab" => format!(
            "{}/{path}/-/merge_requests?scope=all&state=all&source_branch={branch}",
            base("FZ_GITLAB_URL")
        ),
        "stash" | "bitbucket" => {
            let path = path.strip_prefix("scm/").unwrap_or(path);
            let (project, slug) = path
                .rsplit_once('/')
                .context("invalid Stash project/repo path")?;
            let project =
                std::env::var("FZ_STASH_PROJECT").unwrap_or_else(|_| project.to_uppercase());
            let slug = std::env::var("FZ_STASH_REPO").unwrap_or_else(|_| slug.into());
            let server = base("FZ_STASH_URL");
            let project = encode(&project);
            let slug = encode(&slug);
            stash_api = Some(format!("{server}/rest/api/latest/projects/{project}/repos/{slug}/pull-requests?at=refs%2Fheads%2F{branch}&direction=OUTGOING&state=OPEN"));
            format!("{server}/projects/{project}/repos/{slug}/pull-requests?fromRefId=refs%2Fheads%2F{branch}")
        }
        _ => bail!("unknown FZ_PR_PROVIDER {provider}"),
    };
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    if let Some(api) = stash_api {
        std::thread::spawn(move || {
            let target = stash_lookup(&api, &branch_name).unwrap_or(url);
            let _ = crate::actions::launch(opener, &[OsStr::new(&target)]);
        });
        return Ok(());
    }
    // Resolve the exact PR via the provider's authenticated CLI if present.
    // Fall back to the web UI when the CLI is unavailable or has no matching PR.
    let client = match provider.as_str() {
        "github" => Some(("gh", "pr", base("FZ_GITHUB_URL"))),
        "gitlab" => Some(("glab", "mr", base("FZ_GITLAB_URL"))),
        _ => None,
    };
    if let Some((program, kind, server)) = client {
        let repo_path = if program == "gh" {
            format!(
                "{}/{path}",
                server
                    .trim_start_matches("https://")
                    .trim_start_matches("http://")
            )
        } else {
            format!("{server}/{path}")
        };
        let child = Command::new(program)
            .args([kind, "view", &branch_name, "--web", "--repo", &repo_path])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        if let Ok(mut child) = child {
            std::thread::spawn(move || {
                if !child.wait().is_ok_and(|status| status.success()) {
                    let _ = crate::actions::launch(opener, &[OsStr::new(&url)]);
                }
            });
            return Ok(());
        }
    }
    crate::actions::launch(opener, &[OsStr::new(&url)])
}
