//! Pull-request listing, comments, and browser actions for GitHub, GitLab, and Stash.
use crate::repo::{Comparison, Repo};
use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::{
    collections::HashMap,
    ffi::OsStr,
    process::{Command, Stdio},
    time::Duration,
};

pub const HELP: &str = "FZ_PR_PROVIDER=github|gitlab|stash selects the hosting provider. fzpr detects GitHub and GitLab from origin and otherwise uses Stash. gbs/gbscode Ctrl-W infers the provider from origin and otherwise uses GitLab. FZ_GITHUB_URL, FZ_GITLAB_URL and FZ_STASH_URL override the web server base URL for self-hosted instances. FZ_STASH_PROJECT and FZ_STASH_REPO override the project key and repo slug inferred from origin. GitHub requests use GH_TOKEN or GITHUB_TOKEN, then `gh auth token` if needed. GitLab requests use GITLAB_TOKEN or GITLAB_ACCESS_TOKEN. FZ_STASH_TOKEN optionally authenticates Stash REST API requests.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    Github,
    Gitlab,
    Stash,
}

impl Provider {
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "github" => Ok(Self::Github),
            "gitlab" => Ok(Self::Gitlab),
            "stash" | "bitbucket" => Ok(Self::Stash),
            _ => bail!("unknown FZ_PR_PROVIDER {value}"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Remote {
    pub host: String,
    pub path: String,
    pub provider: Provider,
}

#[derive(Clone, Debug)]
pub struct PullRequest {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub source_branch: String,
    pub target_branch: String,
    pub author: String,
    pub draft: bool,
}

impl PullRequest {
    pub fn label(&self) -> String {
        let draft = if self.draft { " draft" } else { "" };
        format!(
            "#{} {}  {} -> {}{}",
            self.number, self.title, self.source_branch, self.target_branch, draft
        )
    }

    pub fn summary(&self) -> String {
        format!(
            "#{}\n{}\n{} -> {}\n{}\n{}",
            self.number, self.title, self.source_branch, self.target_branch, self.author, self.url
        )
    }
}

#[derive(Clone, Debug)]
pub struct Comment {
    pub author: String,
    pub body: String,
    pub line: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct CommentThread {
    pub path: String,
    pub comments: Vec<Comment>,
}

impl CommentThread {
    pub fn label(&self) -> String {
        if self.comments.is_empty() {
            self.path.clone()
        } else {
            format!("{}  ({} comments)", self.path, self.comments.len())
        }
    }

    pub fn search(&self) -> String {
        format!(
            "{} {}",
            self.path,
            self.comments
                .iter()
                .map(|comment| comment.body.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        )
    }

    pub fn render(&self, request: &PullRequest) -> String {
        let mut out = format!("#{} {}\n{}\n", request.number, request.title, self.path);
        if self.comments.is_empty() {
            out.push_str("\nNo comments on this file.\n");
            return out;
        }
        for comment in &self.comments {
            out.push('\n');
            if let Some(line) = comment.line {
                out.push_str(&format!("{} · line {line}\n", comment.author));
            } else {
                out.push_str(&format!("{}\n", comment.author));
            }
            out.push_str(&comment.body);
            out.push('\n');
        }
        out
    }
}

/// Shared hosting-provider operations used by fzpr and branch Ctrl-W.
trait Host {
    fn list(&self) -> Result<Vec<PullRequest>>;
    fn comments(&self, request: &PullRequest) -> Result<Vec<CommentThread>>;
    fn branch_url(&self, branch: &str) -> Result<String>;
}

struct GithubHost {
    api: String,
    web: String,
    owner: String,
    repo: String,
    token: Option<String>,
}

struct GitlabHost {
    api: String,
    web: String,
    project: String,
    token: Option<String>,
}

struct StashHost {
    server: String,
    project: String,
    slug: String,
    token: Option<String>,
}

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

fn env_or(name: &str, fallback: String) -> String {
    std::env::var(name)
        .unwrap_or(fallback)
        .trim_end_matches('/')
        .to_owned()
}

fn env_token(names: &[&str]) -> Option<String> {
    names.iter().find_map(|name| {
        std::env::var(name)
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    })
}

fn command_token(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let token = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (!token.is_empty()).then_some(token)
}

fn parse_remote(repo: &Repo) -> Result<(String, String)> {
    let remote = repo
        .git
        .config_snapshot()
        .string("remote.origin.url")
        .context("origin remote is required")?
        .to_string();
    let (host, path, ssh) = if let Some((scheme, rest)) = remote.split_once("://") {
        let (host, path) = rest.split_once('/').context("invalid origin URL")?;
        (host, path, scheme == "ssh")
    } else {
        let (host, path) = remote.split_once(':').context("invalid origin URL")?;
        (host, path, false)
    };
    let host = host.rsplit('@').next().unwrap_or(host);
    let host = if ssh {
        host.rsplit_once(':')
            .filter(|(_, port)| port.parse::<u16>().is_ok())
            .map_or(host, |(host, _)| host)
    } else {
        host
    };
    anyhow::ensure!(!host.is_empty() && !path.is_empty(), "invalid origin URL");
    let path = path.trim_matches('/').trim_end_matches(".git").to_owned();
    Ok((host.to_owned(), path))
}

fn remote(repo: &Repo, fallback: Provider) -> Result<Remote> {
    let (host, path) = parse_remote(repo)?;
    let host = host.to_ascii_lowercase();
    let provider = if let Some(value) = env_token(&["FZ_PR_PROVIDER"]) {
        Provider::parse(&value)?
    } else if host.contains("github") {
        Provider::Github
    } else if host.contains("gitlab") {
        Provider::Gitlab
    } else if host.contains("stash") || host.contains("bitbucket") {
        Provider::Stash
    } else {
        fallback
    };
    Ok(Remote {
        host,
        path,
        provider,
    })
}

fn github_web(host: &str) -> String {
    env_or("FZ_GITHUB_URL", format!("https://{host}"))
}

fn gitlab_web(host: &str) -> String {
    env_or("FZ_GITLAB_URL", format!("https://{host}"))
}

fn github_api(host: &str, web: &str) -> String {
    if host == "github.com" && std::env::var_os("FZ_GITHUB_URL").is_none() {
        "https://api.github.com".into()
    } else {
        format!("{web}/api/v3")
    }
}

fn gitlab_api(web: &str) -> String {
    format!("{web}/api/v4")
}

fn stash_ids(path: &str) -> Result<(String, String)> {
    let (project, slug) = path
        .rsplit_once('/')
        .context("invalid Stash project/repo path")?;
    let project = std::env::var("FZ_STASH_PROJECT")
        .unwrap_or_else(|_| project.rsplit('/').next().unwrap_or(project).to_uppercase());
    let slug = std::env::var("FZ_STASH_REPO").unwrap_or_else(|_| slug.into());
    Ok((project, slug))
}

fn host_for(remote: &Remote) -> Result<Box<dyn Host>> {
    match remote.provider {
        Provider::Github => {
            let (owner, repo) = remote
                .path
                .split_once('/')
                .context("invalid GitHub owner/repo path")?;
            let web = github_web(&remote.host);
            let token = env_token(&["GH_TOKEN", "GITHUB_TOKEN"]).or_else(|| {
                if remote.host == "github.com" {
                    command_token("gh", &["auth", "token"])
                } else {
                    command_token("gh", &["auth", "token", "--hostname", &remote.host])
                }
            });
            Ok(Box::new(GithubHost {
                api: github_api(&remote.host, &web),
                web,
                owner: owner.to_owned(),
                repo: repo.to_owned(),
                token,
            }))
        }
        Provider::Gitlab => {
            let web = gitlab_web(&remote.host);
            Ok(Box::new(GitlabHost {
                api: gitlab_api(&web),
                web,
                project: encode(&remote.path),
                token: env_token(&["GITLAB_TOKEN", "GITLAB_ACCESS_TOKEN", "GLAB_TOKEN"]),
            }))
        }
        Provider::Stash => {
            let (project, slug) = stash_ids(&remote.path)?;
            Ok(Box::new(StashHost {
                server: env_or("FZ_STASH_URL", format!("https://{}", remote.host)),
                project: encode(&project),
                slug: encode(&slug),
                token: env_token(&["FZ_STASH_TOKEN"]),
            }))
        }
    }
}

fn get_json(url: &str, headers: &[(&str, String)]) -> Result<(Value, bool)> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(12)))
        .build()
        .into();
    let mut request = agent.get(url).header("Accept", "application/json");
    for (name, value) in headers {
        request = request.header(*name, value);
    }
    let mut response = request
        .call()
        .with_context(|| format!("request failed: {url}"))?;
    let next_page = response
        .headers()
        .get("link")
        .and_then(|link| link.to_str().ok())
        .is_some_and(|link| link.contains("rel=\"next\""))
        || response
            .headers()
            .get("x-next-page")
            .is_some_and(|page| !page.is_empty());
    let body = response
        .body_mut()
        .read_to_string()
        .with_context(|| format!("response body failed: {url}"))?;
    Ok((serde_json::from_str(&body)?, next_page))
}

fn get_rows(url: &str, headers: &[(&str, String)], provider: Provider) -> Result<Vec<Value>> {
    let stash = provider == Provider::Stash;
    let (parameter, mut page) = if stash { ("start", 0) } else { ("page", 1) };
    let mut rows = Vec::new();
    loop {
        let (mut data, next_page) = get_json(&format!("{url}&{parameter}={page}"), headers)?;
        let next = if stash && data["isLastPage"].as_bool() == Some(false) {
            Some(
                data["nextPageStart"]
                    .as_u64()
                    .filter(|&next| next > page)
                    .context("invalid Stash pagination cursor")?,
            )
        } else if !stash && next_page {
            Some(page + 1)
        } else {
            None
        };
        let values = if stash {
            data.get_mut("values")
        } else {
            Some(&mut data)
        };
        let page_rows = values
            .and_then(Value::as_array_mut)
            .context("expected a list of results")?;
        rows.append(page_rows);
        match next {
            Some(next) => page = next,
            None => return Ok(rows),
        }
    }
}

fn json_str<'a>(value: &'a Value, path: &[&str]) -> &'a str {
    let mut current = value;
    for key in path {
        current = &current[*key];
    }
    current.as_str().unwrap_or("")
}

fn json_rows(data: &Value) -> &[Value] {
    data.as_array()
        .or_else(|| data["values"].as_array())
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn push_comment(map: &mut HashMap<String, Vec<Comment>>, path: String, comment: Comment) {
    map.entry(path).or_default().push(comment);
}

fn threads_from(files: HashMap<String, Vec<Comment>>) -> Vec<CommentThread> {
    let mut threads: Vec<_> = files
        .into_iter()
        .map(|(path, comments)| CommentThread { path, comments })
        .collect();
    threads.sort_by(|a, b| a.path.cmp(&b.path));
    threads
}

impl GithubHost {
    fn headers(&self) -> Vec<(&'static str, String)> {
        let mut headers = vec![("Accept", "application/vnd.github+json".into())];
        if let Some(token) = &self.token {
            headers.push(("Authorization", format!("Bearer {token}")));
        }
        headers
    }

    fn repo_url(&self, suffix: &str) -> String {
        format!("{}/repos/{}/{}{suffix}", self.api, self.owner, self.repo)
    }

    fn parse_pr(pr: &Value) -> PullRequest {
        PullRequest {
            number: pr["number"].as_u64().unwrap_or(0),
            title: pr["title"].as_str().unwrap_or("").into(),
            url: json_str(pr, &["html_url"]).into(),
            source_branch: json_str(pr, &["head", "ref"]).into(),
            target_branch: json_str(pr, &["base", "ref"]).into(),
            author: json_str(pr, &["user", "login"]).into(),
            draft: pr["draft"].as_bool().unwrap_or(false),
        }
    }
}

impl Host for GithubHost {
    fn list(&self) -> Result<Vec<PullRequest>> {
        let data = get_rows(
            &self.repo_url("/pulls?state=open&per_page=100"),
            &self.headers(),
            Provider::Github,
        )?;
        Ok(data.iter().map(Self::parse_pr).collect())
    }

    fn comments(&self, request: &PullRequest) -> Result<Vec<CommentThread>> {
        let mut files = HashMap::<String, Vec<Comment>>::new();
        let changed = get_rows(
            &self.repo_url(&format!("/pulls/{}/files?per_page=100", request.number)),
            &self.headers(),
            Provider::Github,
        )?;
        for file in changed {
            if let Some(path) = file["filename"].as_str().or(file["path"].as_str()) {
                files.entry(path.to_owned()).or_default();
            }
        }
        let comments = get_rows(
            &self.repo_url(&format!("/pulls/{}/comments?per_page=100", request.number)),
            &self.headers(),
            Provider::Github,
        )?;
        for comment in comments {
            let path = comment["path"]
                .as_str()
                .unwrap_or("(pull request)")
                .to_owned();
            push_comment(
                &mut files,
                path,
                Comment {
                    author: json_str(&comment, &["user", "login"]).into(),
                    body: comment["body"].as_str().unwrap_or("").into(),
                    line: comment["line"]
                        .as_u64()
                        .or(comment["original_line"].as_u64()),
                },
            );
        }
        let comments = get_rows(
            &self.repo_url(&format!("/issues/{}/comments?per_page=100", request.number)),
            &self.headers(),
            Provider::Github,
        )?;
        for comment in comments {
            push_comment(
                &mut files,
                "(pull request)".into(),
                Comment {
                    author: json_str(&comment, &["user", "login"]).into(),
                    body: comment["body"].as_str().unwrap_or("").into(),
                    line: None,
                },
            );
        }
        Ok(threads_from(files))
    }

    fn branch_url(&self, branch: &str) -> Result<String> {
        let query = format!(
            "/pulls?state=open&head={}:{}&per_page=10",
            self.owner,
            encode(branch)
        );
        if let Ok((data, _)) = get_json(&self.repo_url(&query), &self.headers()) {
            if let Some(url) = json_rows(&data)
                .first()
                .and_then(|pr| pr["html_url"].as_str())
            {
                return Ok(url.to_owned());
            }
        }
        Ok(format!(
            "{}/{}/{}/pulls?q=is%3Apr+head%3A{}",
            self.web,
            self.owner,
            self.repo,
            encode(branch)
        ))
    }
}

impl GitlabHost {
    fn headers(&self) -> Vec<(&'static str, String)> {
        self.token
            .as_ref()
            .map(|token| vec![("PRIVATE-TOKEN", token.clone())])
            .unwrap_or_default()
    }

    fn project_url(&self, suffix: &str) -> String {
        format!("{}/projects/{}{suffix}", self.api, self.project)
    }

    fn parse_mr(pr: &Value) -> PullRequest {
        PullRequest {
            number: pr["iid"].as_u64().unwrap_or_default(),
            title: json_str(pr, &["title"]).into(),
            url: json_str(pr, &["web_url"]).into(),
            source_branch: json_str(pr, &["source_branch"]).into(),
            target_branch: json_str(pr, &["target_branch"]).into(),
            author: json_str(pr, &["author", "username"]).into(),
            draft: pr["draft"]
                .as_bool()
                .or(pr["work_in_progress"].as_bool())
                .unwrap_or_default(),
        }
    }
}

impl Host for GitlabHost {
    fn list(&self) -> Result<Vec<PullRequest>> {
        let data = get_rows(
            &self.project_url("/merge_requests?state=opened&per_page=100"),
            &self.headers(),
            Provider::Gitlab,
        )?;
        Ok(data.iter().map(Self::parse_mr).collect())
    }

    fn comments(&self, request: &PullRequest) -> Result<Vec<CommentThread>> {
        let mut files = HashMap::<String, Vec<Comment>>::new();
        let data = get_rows(
            &self.project_url(&format!(
                "/merge_requests/{}/diffs?per_page=100",
                request.number
            )),
            &self.headers(),
            Provider::Gitlab,
        )?;
        for file in data {
            if let Some(path) = file["new_path"].as_str().or(file["old_path"].as_str()) {
                files.entry(path.to_owned()).or_default();
            }
        }
        let data = get_rows(
            &self.project_url(&format!(
                "/merge_requests/{}/discussions?per_page=100",
                request.number
            )),
            &self.headers(),
            Provider::Gitlab,
        )?;
        for discussion in data {
            for note in discussion["notes"].as_array().into_iter().flatten() {
                let path = note["position"]["new_path"]
                    .as_str()
                    .or(note["position"]["old_path"].as_str())
                    .unwrap_or("(merge request)")
                    .to_owned();
                push_comment(
                    &mut files,
                    path,
                    Comment {
                        author: json_str(note, &["author", "username"]).into(),
                        body: note["body"].as_str().unwrap_or("").into(),
                        line: note["position"]["new_line"]
                            .as_u64()
                            .or(note["position"]["old_line"].as_u64()),
                    },
                );
            }
        }
        Ok(threads_from(files))
    }

    fn branch_url(&self, branch: &str) -> Result<String> {
        let query = format!(
            "/merge_requests?state=opened&source_branch={}&per_page=10",
            encode(branch)
        );
        if let Ok((data, _)) = get_json(&self.project_url(&query), &self.headers()) {
            if let Some(url) = json_rows(&data)
                .first()
                .and_then(|pr| pr["web_url"].as_str())
            {
                return Ok(url.to_owned());
            }
        }
        Ok(format!(
            "{}/{}/-/merge_requests?scope=all&state=all&source_branch={}",
            self.web,
            self.project.replace("%2F", "/"),
            encode(branch)
        ))
    }
}

impl StashHost {
    fn headers(&self) -> Vec<(&'static str, String)> {
        self.token
            .as_ref()
            .map(|token| vec![("Authorization", format!("Bearer {token}"))])
            .unwrap_or_default()
    }

    fn repo_url(&self, suffix: &str) -> String {
        format!(
            "{}/rest/api/latest/projects/{}/repos/{}{suffix}",
            self.server, self.project, self.slug
        )
    }

    fn parse_pr(pr: &Value) -> PullRequest {
        PullRequest {
            number: pr["id"].as_u64().unwrap_or(0),
            title: pr["title"].as_str().unwrap_or("").into(),
            url: pr["links"]["self"][0]["href"].as_str().unwrap_or("").into(),
            source_branch: json_str(pr, &["fromRef", "displayId"]).into(),
            target_branch: json_str(pr, &["toRef", "displayId"]).into(),
            author: json_str(pr, &["author", "user", "displayName"]).into(),
            draft: false,
        }
    }
}

impl Host for StashHost {
    fn list(&self) -> Result<Vec<PullRequest>> {
        let data = get_rows(
            &self.repo_url("/pull-requests?state=OPEN&limit=100"),
            &self.headers(),
            Provider::Stash,
        )?;
        Ok(data.iter().map(Self::parse_pr).collect())
    }

    fn comments(&self, request: &PullRequest) -> Result<Vec<CommentThread>> {
        let mut files = HashMap::<String, Vec<Comment>>::new();
        let data = get_rows(
            &self.repo_url(&format!(
                "/pull-requests/{}/changes?limit=100",
                request.number
            )),
            &self.headers(),
            Provider::Stash,
        )?;
        for file in data {
            let path = json_str(&file, &["path", "toString"]);
            let path = if path.is_empty() {
                json_str(&file, &["path", "name"])
            } else {
                path
            };
            if !path.is_empty() {
                files.entry(path.to_owned()).or_default();
            }
        }
        let data = get_rows(
            &self.repo_url(&format!(
                "/pull-requests/{}/activities?limit=100",
                request.number
            )),
            &self.headers(),
            Provider::Stash,
        )?;
        for activity in data {
            let comment = &activity["comment"];
            if comment.is_null() {
                continue;
            }
            let path = json_str(&activity, &["commentAnchor", "path"]).to_owned();
            let path = if path.is_empty() {
                "(pull request)".into()
            } else {
                path
            };
            push_comment(
                &mut files,
                path,
                Comment {
                    author: json_str(comment, &["author", "displayName"]).into(),
                    body: comment["text"].as_str().unwrap_or("").into(),
                    line: activity["commentAnchor"]["line"].as_u64(),
                },
            );
        }
        Ok(threads_from(files))
    }

    fn branch_url(&self, branch: &str) -> Result<String> {
        let query = format!(
            "/pull-requests?at=refs%2Fheads%2F{}&direction=OUTGOING&state=OPEN",
            encode(branch)
        );
        if let Ok((data, _)) = get_json(&self.repo_url(&query), &self.headers()) {
            let reference = format!("refs/heads/{branch}");
            if let Some(url) = json_rows(&data).iter().find_map(|pr| {
                (pr["fromRef"]["id"].as_str() == Some(&reference)
                    || pr["fromRef"]["displayId"].as_str() == Some(branch))
                .then(|| pr["links"]["self"][0]["href"].as_str())
                .flatten()
            }) {
                return Ok(url.to_owned());
            }
        }
        Ok(format!(
            "{}/projects/{}/repos/{}/pull-requests?fromRefId=refs%2Fheads%2F{}",
            self.server,
            self.project,
            self.slug,
            encode(branch)
        ))
    }
}

pub fn list(repo: &Repo) -> Result<Vec<PullRequest>> {
    host_for(&remote(repo, Provider::Stash)?)?.list()
}

pub fn comments(repo: &Repo, request: &PullRequest) -> Result<Vec<CommentThread>> {
    host_for(&remote(repo, Provider::Stash)?)?.comments(request)
}

pub fn comparison(repo: &Repo, request: &PullRequest) -> Result<(Comparison, String)> {
    let target = branch_ref(repo, &request.target_branch)?;
    let source = branch_ref(repo, &request.source_branch)?;
    let spec = format!("{target}...{source}");
    Ok((repo.compare(&spec)?, spec))
}

fn branch_ref(repo: &Repo, name: &str) -> Result<String> {
    [
        format!("refs/remotes/origin/{name}"),
        format!("refs/heads/{name}"),
    ]
    .into_iter()
    .find(|reference| repo.resolve(reference).is_ok())
    .with_context(|| format!("branch not found locally: {name}"))
}

pub fn open_url(url: &str) -> Result<()> {
    if url.is_empty() {
        bail!("pull request has no URL");
    }
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    crate::actions::launch(opener, &[OsStr::new(url)])
}

pub fn open(repo: &Repo, branch: &str) -> Result<()> {
    let remote = remote(repo, Provider::Gitlab)?;
    let branch = branch.to_owned();
    std::thread::spawn(move || {
        if let Ok(url) = host_for(&remote).and_then(|host| host.branch_url(&branch)) {
            let _ = open_url(&url);
        }
    });
    Ok(())
}
