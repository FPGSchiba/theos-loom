//! The Loom GitHub App client against a local mock of GitHub's REST API (wiremock): the
//! repository facts the audit's R3 and R11 read (TU-06.2), and the pull request reads, check run
//! posts and the App's auth the contract check stands on (TU-06.3).
//!
//! The App's key is a throwaway RSA key made for these tests only, committed without its PEM
//! armour (`fixtures/github/test-app-key.b64`) so no private key block is ever in the repository;
//! each test writes it as a `.pem` to a temporary folder. No test reaches GitHub.

use std::path::PathBuf;

use loom_gate::github::{AppClient, AppConfig};
use loom_gate::ports::{
    CheckPoster, CheckRunPost, GithubError, GithubReader, Protection, RepoSettings, RequiredCheck,
};
use loom_gate::repo::RepoId;
use serde_json::{Value, json};
use tempfile::TempDir;
use wiremock::matchers::{body_json, header, header_regex, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const APP_ID: u64 = 4242;
const INSTALLATION: u64 = 77;
const TOKEN: &str = "ghs_installation_token";

fn repo() -> RepoId {
    RepoId {
        owner: "acme".to_owned(),
        name: "widget".to_owned(),
    }
}

/// The test key as a `.pem` file in a temporary folder.
fn key_file() -> Result<(TempDir, PathBuf), Box<dyn std::error::Error>> {
    let body = include_str!("fixtures/github/test-app-key.b64");
    let armour = "RSA PRIVATE KEY";
    let pem = format!(
        "-----BEGIN {armour}-----
{}
-----END {armour}-----
",
        body.trim()
    );
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("app.pem");
    std::fs::write(&path, pem)?;
    Ok((dir, path))
}

fn client(server: &MockServer, key_file: PathBuf) -> Result<AppClient, GithubError> {
    AppClient::new(&AppConfig {
        app_id: APP_ID,
        key_file,
        api_base: Some(server.uri()),
    })
}

/// The installation lookup (with the App's JWT) and the installation token, each expected once.
async fn mount_installation(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/repos/acme/widget/installation"))
        .and(header_regex(
            "authorization",
            r"^Bearer eyJ[\w-]+\.[\w-]+\.[\w-]+$",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": INSTALLATION })))
        .expect(1)
        .mount(server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!(
            "/app/installations/{INSTALLATION}/access_tokens"
        )))
        .and(header_regex(
            "authorization",
            r"^Bearer eyJ[\w-]+\.[\w-]+\.[\w-]+$",
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "token": TOKEN,
            "expires_at": "2099-01-01T00:00:00Z",
            "permissions": { "checks": "write" }
        })))
        .expect(1)
        .mount(server)
        .await;
}

/// A `GET` answered with `body`, authorised with the installation token.
async fn mount_get(server: &MockServer, route: &str, status: u16, body: Value) {
    Mock::given(method("GET"))
        .and(path(route))
        .and(header("authorization", format!("Bearer {TOKEN}").as_str()))
        .respond_with(ResponseTemplate::new(status).set_body_json(body))
        .mount(server)
        .await;
}

fn settings_json() -> Value {
    json!({
        "full_name": "acme/widget",
        "allow_squash_merge": true,
        "allow_merge_commit": false,
        "allow_rebase_merge": false
    })
}

fn check_run_json(id: u64, name: &str, started_at: &str, app_id: u64) -> Value {
    json!({
        "id": id,
        "name": name,
        "status": "completed",
        "conclusion": "success",
        "started_at": started_at,
        "html_url": format!("https://github.com/acme/widget/runs/{id}"),
        "app": { "id": app_id, "slug": "some-app" }
    })
}

/// 101 check runs on `abc123` over two pages, newest first as GitHub lists them. Their
/// `started_at` runs backwards (a poster may set any start time): only the id gives the order.
async fn mount_paged_runs(server: &MockServer) {
    let runs: Vec<Value> = (0..101_u64)
        .rev()
        .map(|i| {
            check_run_json(
                i + 1,
                if i % 2 == 0 { "gate" } else { "loom-contract" },
                &format!("2026-01-01T00:{:02}:{:02}Z", (100 - i) / 60, (100 - i) % 60),
                if i % 2 == 0 { 15368 } else { APP_ID },
            )
        })
        .collect();
    Mock::given(method("GET"))
        .and(path("/repos/acme/widget/commits/abc123/check-runs"))
        .and(query_param("page", "1"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "total_count": 101, "check_runs": runs.get(..100) })),
        )
        .expect(1)
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widget/commits/abc123/check-runs"))
        .and(query_param("page", "2"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "total_count": 101, "check_runs": runs.get(100..) })),
        )
        .expect(1)
        .mount(server)
        .await;
}

// AC: TU-06.3
#[tokio::test]
async fn posts_loom_contract_with_installation_token() -> TestResult {
    let server = MockServer::start().await;
    mount_installation(&server).await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widget/check-runs"))
        .and(header("authorization", format!("Bearer {TOKEN}").as_str()))
        .and(body_json(json!({
            "name": "loom-contract",
            "head_sha": "abc123",
            "status": "completed",
            "conclusion": "failure",
            "output": { "title": "4 of 5 rules pass", "summary": "## R4\nfails" }
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "id": 1 })))
        .expect(2)
        .mount(&server)
        .await;
    let (_dir, key) = key_file()?;
    let client = client(&server, key)?;
    assert_eq!(client.app_id(), APP_ID);
    let check = CheckRunPost {
        name: "loom-contract".to_owned(),
        head_sha: "abc123".to_owned(),
        success: false,
        title: "4 of 5 rules pass".to_owned(),
        summary: "## R4\nfails".to_owned(),
    };
    client.post(&repo(), &check).await?;
    // The second post reuses the installation and its token: both are expected once.
    client.post(&repo(), &check).await?;
    Ok(())
}

/// The rules of ruleset 9 in force on `main`: required checks (strict), pull requests with
/// squash only, no force pushes, and a kind R3 does not judge.
fn ruleset_rules_json() -> Value {
    json!([
        {
            "type": "required_status_checks",
            "ruleset_source_type": "Repository",
            "ruleset_source": "acme/widget",
            "ruleset_id": 9,
            "parameters": {
                "strict_required_status_checks_policy": true,
                "required_status_checks": [
                    { "context": "loom-contract", "integration_id": APP_ID },
                    { "context": "gate" }
                ]
            }
        },
        {
            "type": "pull_request",
            "ruleset_source_type": "Repository",
            "ruleset_source": "acme/widget",
            "ruleset_id": 9,
            "parameters": {
                "required_approving_review_count": 0,
                "allowed_merge_methods": ["squash"]
            }
        },
        { "type": "non_fast_forward", "ruleset_id": 9 },
        { "type": "creation", "ruleset_id": 9 }
    ])
}

// AC: TU-06.2
#[tokio::test]
async fn repo_facts_merges_ruleset_and_classic() -> TestResult {
    let server = MockServer::start().await;
    mount_installation(&server).await;
    mount_get(&server, "/repos/acme/widget", 200, settings_json()).await;
    mount_get(
        &server,
        "/repos/acme/widget/rules/branches/main",
        200,
        ruleset_rules_json(),
    )
    .await;
    mount_get(
        &server,
        "/repos/acme/widget/rulesets/9",
        200,
        json!({ "id": 9, "name": "main", "bypass_actors": [] }),
    )
    .await;
    mount_get(
        &server,
        "/repos/acme/widget/branches/main/protection",
        200,
        json!({
            "required_status_checks": {
                "strict": false,
                "contexts": ["gate", "loom-review"],
                "checks": [
                    { "context": "gate", "app_id": null },
                    { "context": "loom-review", "app_id": APP_ID }
                ]
            },
            "enforce_admins": { "enabled": false },
            "required_linear_history": { "enabled": true },
            "allow_force_pushes": { "enabled": true },
            "allow_deletions": { "enabled": false }
        }),
    )
    .await;
    mount_paged_runs(&server).await;

    let (_dir, key) = key_file()?;
    let facts = client(&server, key)?
        .repo_facts(&repo(), "main", "abc123")
        .await?;

    assert_eq!(
        facts.settings,
        RepoSettings {
            allow_squash_merge: true,
            allow_merge_commit: false,
            allow_rebase_merge: false,
        }
    );
    assert_eq!(
        facts.protection,
        Protection {
            exists: true,
            required_checks: vec![
                RequiredCheck {
                    context: "loom-contract".to_owned(),
                    app_id: Some(APP_ID),
                },
                RequiredCheck {
                    context: "gate".to_owned(),
                    app_id: None,
                },
                RequiredCheck {
                    context: "loom-review".to_owned(),
                    app_id: Some(APP_ID),
                },
            ],
            // Either source can set a requirement.
            strict: true,
            pull_request_required: true,
            force_push_blocked: true,
            deletion_blocked: true,
            linear_history: true,
            allowed_merge_methods: Some(vec!["squash".to_owned()]),
            // Classic `enforce_admins` is off: administrators can bypass the classic protection,
            // whatever the ruleset says.
            bypass_possible: true,
            bypass_unknown: Vec::new(),
        }
    );
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn check_runs_come_oldest_first_from_every_page() -> TestResult {
    let server = MockServer::start().await;
    mount_installation(&server).await;
    mount_get(&server, "/repos/acme/widget", 200, settings_json()).await;
    mount_get(
        &server,
        "/repos/acme/widget/rules/branches/main",
        200,
        json!([]),
    )
    .await;
    mount_get(
        &server,
        "/repos/acme/widget/branches/main/protection",
        404,
        json!({ "message": "Branch not protected" }),
    )
    .await;
    mount_paged_runs(&server).await;
    let (_dir, key) = key_file()?;
    let facts = client(&server, key)?
        .repo_facts(&repo(), "main", "abc123")
        .await?;
    assert_eq!(facts.check_runs.len(), 101);
    // Oldest first, so the last run of a name is its latest (audit R11).
    let first = facts.check_runs.first().ok_or("no runs")?;
    let last = facts.check_runs.last().ok_or("no runs")?;
    assert_eq!(first.url, "https://github.com/acme/widget/runs/1");
    assert_eq!(last.url, "https://github.com/acme/widget/runs/101");
    assert_eq!(last.name, "gate");
    assert_eq!(last.app_id, Some(15368));
    assert_eq!(last.status, "completed");
    assert_eq!(last.conclusion.as_deref(), Some("success"));
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn repo_facts_without_any_protection() -> TestResult {
    let server = MockServer::start().await;
    mount_installation(&server).await;
    mount_get(&server, "/repos/acme/widget", 200, settings_json()).await;
    mount_get(
        &server,
        "/repos/acme/widget/rules/branches/main",
        200,
        json!([]),
    )
    .await;
    mount_get(
        &server,
        "/repos/acme/widget/branches/main/protection",
        404,
        json!({ "message": "Branch not protected" }),
    )
    .await;
    mount_get(
        &server,
        "/repos/acme/widget/commits/abc123/check-runs",
        200,
        json!({ "total_count": 0, "check_runs": [] }),
    )
    .await;
    let (_dir, key) = key_file()?;
    let facts = client(&server, key)?
        .repo_facts(&repo(), "main", "abc123")
        .await?;
    assert_eq!(
        facts.protection,
        Protection {
            exists: false,
            required_checks: Vec::new(),
            strict: false,
            pull_request_required: false,
            force_push_blocked: false,
            deletion_blocked: false,
            linear_history: false,
            allowed_merge_methods: None,
            bypass_possible: false,
            bypass_unknown: Vec::new(),
        }
    );
    assert_eq!(facts.check_runs, Vec::new());
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn classic_protection_alone_without_enforce_admins_can_be_bypassed() -> TestResult {
    let server = MockServer::start().await;
    mount_installation(&server).await;
    mount_get(&server, "/repos/acme/widget", 200, settings_json()).await;
    mount_get(
        &server,
        "/repos/acme/widget/rules/branches/main",
        200,
        json!([]),
    )
    .await;
    mount_get(
        &server,
        "/repos/acme/widget/branches/main/protection",
        200,
        json!({
            "required_status_checks": { "strict": true, "contexts": ["gate"] },
            "required_pull_request_reviews": { "required_approving_review_count": 0 },
            "enforce_admins": { "enabled": false },
            "allow_force_pushes": { "enabled": false },
            "allow_deletions": { "enabled": true }
        }),
    )
    .await;
    mount_get(
        &server,
        "/repos/acme/widget/commits/abc123/check-runs",
        200,
        json!({ "total_count": 0, "check_runs": [] }),
    )
    .await;
    let (_dir, key) = key_file()?;
    let facts = client(&server, key)?
        .repo_facts(&repo(), "main", "abc123")
        .await?;
    assert_eq!(
        facts.protection,
        Protection {
            exists: true,
            required_checks: vec![RequiredCheck {
                context: "gate".to_owned(),
                app_id: None,
            }],
            strict: true,
            pull_request_required: true,
            force_push_blocked: true,
            deletion_blocked: false,
            linear_history: false,
            allowed_merge_methods: None,
            bypass_possible: true,
            bypass_unknown: Vec::new(),
        }
    );
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn a_ruleset_with_bypass_actors_can_be_bypassed() -> TestResult {
    let server = MockServer::start().await;
    mount_installation(&server).await;
    mount_get(&server, "/repos/acme/widget", 200, settings_json()).await;
    mount_get(
        &server,
        "/repos/acme/widget/rules/branches/main",
        200,
        json!([{ "type": "deletion", "ruleset_id": 3 }]),
    )
    .await;
    mount_get(
        &server,
        "/repos/acme/widget/rulesets/3",
        200,
        json!({
            "id": 3,
            "bypass_actors": [{ "actor_id": 5, "actor_type": "RepositoryRole", "bypass_mode": "always" }]
        }),
    )
    .await;
    mount_get(
        &server,
        "/repos/acme/widget/branches/main/protection",
        404,
        json!({ "message": "Branch not protected" }),
    )
    .await;
    mount_get(
        &server,
        "/repos/acme/widget/commits/abc123/check-runs",
        200,
        json!({ "total_count": 0, "check_runs": [] }),
    )
    .await;
    let (_dir, key) = key_file()?;
    let facts = client(&server, key)?
        .repo_facts(&repo(), "main", "abc123")
        .await?;
    assert!(facts.protection.exists);
    assert!(facts.protection.deletion_blocked);
    assert!(facts.protection.bypass_possible);
    Ok(())
}

// AC: TU-06.3
#[tokio::test]
async fn pull_request_reads_title_body_and_shas() -> TestResult {
    let server = MockServer::start().await;
    mount_installation(&server).await;
    mount_get(
        &server,
        "/repos/acme/widget/pulls/7",
        200,
        json!({
            "number": 7,
            "title": "feat: a thing",
            "body": null,
            "base": { "ref": "main", "sha": "base1" },
            "head": { "ref": "feature", "sha": "head1" }
        }),
    )
    .await;
    let (_dir, key) = key_file()?;
    let pr = client(&server, key)?.pull_request(&repo(), 7).await?;
    assert_eq!(pr.number, 7);
    assert_eq!(pr.title, "feat: a thing");
    assert_eq!(pr.body, "");
    assert_eq!(pr.base_ref, "main");
    assert_eq!(pr.base_sha, "base1");
    assert_eq!(pr.head_sha, "head1");
    Ok(())
}

// AC: TU-06.3
#[tokio::test]
async fn not_installed_is_a_typed_error() -> TestResult {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widget/installation"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({ "message": "Not Found" })))
        .mount(&server)
        .await;
    let (_dir, key) = key_file()?;
    let error = client(&server, key)?
        .repo_facts(&repo(), "main", "abc123")
        .await
        .err()
        .ok_or("expected an error")?;
    assert_eq!(error, GithubError::NotInstalled { repo: repo() });
    Ok(())
}

// AC: TU-06.3
#[tokio::test]
async fn missing_key_file_names_the_path_not_the_content() -> TestResult {
    let dir = tempfile::tempdir()?;
    let missing = dir.path().join("nowhere.pem");
    let error = AppClient::new(&AppConfig {
        app_id: APP_ID,
        key_file: missing.clone(),
        api_base: None,
    })
    .err()
    .ok_or("expected an error")?;
    assert!(
        matches!(&error, GithubError::KeyFile { path, .. } if *path == missing),
        "{error:?}"
    );
    assert!(error.to_string().contains("nowhere.pem"), "{error}");

    // A file that is there but is no key: the error names the path and never the content.
    let secret = "super-secret-key-material-0123456789";
    let bad = dir.path().join("bad.pem");
    std::fs::write(&bad, secret)?;
    let error = AppClient::new(&AppConfig {
        app_id: APP_ID,
        key_file: bad.clone(),
        api_base: None,
    })
    .err()
    .ok_or("expected an error")?;
    assert!(
        matches!(&error, GithubError::KeyFile { path, .. } if *path == bad),
        "{error:?}"
    );
    assert!(error.to_string().contains("bad.pem"), "{error}");
    assert!(!error.to_string().contains(secret), "{error}");
    assert!(!format!("{error:?}").contains(secret), "{error:?}");
    Ok(())
}

// AC: TU-06.3
#[tokio::test]
async fn api_error_carries_status() -> TestResult {
    let server = MockServer::start().await;
    mount_installation(&server).await;
    mount_get(
        &server,
        "/repos/acme/widget",
        403,
        json!({ "message": "Resource not accessible by integration" }),
    )
    .await;
    let (_dir, key) = key_file()?;
    let error = client(&server, key)?
        .repo_facts(&repo(), "main", "abc123")
        .await
        .err()
        .ok_or("expected an error")?;
    assert_eq!(
        error,
        GithubError::Api {
            status: 403,
            message: "Resource not accessible by integration".to_owned(),
        }
    );
    Ok(())
}

// AC: TU-06.3
#[test]
fn the_client_debug_output_holds_no_key() -> TestResult {
    let (_dir, key) = key_file()?;
    let pem = std::fs::read_to_string(&key)?;
    let client = AppClient::new(&AppConfig {
        app_id: APP_ID,
        key_file: key,
        api_base: None,
    })?;
    let debug = format!("{client:?}");
    assert!(debug.contains("4242"), "{debug}");
    let body_line = pem.lines().nth(1).ok_or("pem has lines")?;
    assert!(!debug.contains(body_line), "{debug}");
    Ok(())
}

// AC: TU-06.3
#[tokio::test]
async fn an_answer_that_does_not_parse_is_a_transport_error() -> TestResult {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widget/installation"))
        .respond_with(ResponseTemplate::new(200).set_body_string("this is not JSON"))
        .mount(&server)
        .await;
    let (_dir, key) = key_file()?;
    let error = client(&server, key)?
        .pull_request(&repo(), 7)
        .await
        .err()
        .ok_or("expected an error")?;
    assert!(matches!(error, GithubError::Transport { .. }), "{error:?}");
    Ok(())
}

// AC: TU-06.3
#[tokio::test]
async fn a_token_about_to_expire_is_renewed() -> TestResult {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widget/installation"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": INSTALLATION })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!(
            "/app/installations/{INSTALLATION}/access_tokens"
        )))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "token": TOKEN,
            "expires_at": "2000-01-01T00:00:00Z"
        })))
        .expect(2)
        .mount(&server)
        .await;
    mount_get(&server, "/repos/acme/widget", 200, settings_json()).await;
    mount_get(
        &server,
        "/repos/acme/widget/pulls/7",
        200,
        json!({
            "number": 7, "title": "t", "body": "b",
            "base": { "ref": "main", "sha": "s1" }, "head": { "ref": "f", "sha": "s2" }
        }),
    )
    .await;
    let (_dir, key) = key_file()?;
    let client = client(&server, key)?;
    client.pull_request(&repo(), 7).await?;
    client.pull_request(&repo(), 7).await?;
    Ok(())
}

// AC: TU-06.3
#[tokio::test]
async fn a_token_expiry_that_is_no_time_is_a_transport_error() -> TestResult {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widget/installation"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": INSTALLATION })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!(
            "/app/installations/{INSTALLATION}/access_tokens"
        )))
        .respond_with(
            ResponseTemplate::new(201)
                .set_body_json(json!({ "token": TOKEN, "expires_at": "soon" })),
        )
        .mount(&server)
        .await;
    let (_dir, key) = key_file()?;
    let error = client(&server, key)?
        .pull_request(&repo(), 7)
        .await
        .err()
        .ok_or("expected an error")?;
    assert!(
        matches!(&error, GithubError::Transport { message } if message.contains("soon")),
        "{error:?}"
    );
    assert!(!error.to_string().contains(TOKEN), "{error}");
    Ok(())
}

// AC: TU-06.3
#[test]
fn a_pem_that_holds_no_rsa_key_is_refused_when_the_client_is_made() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("broken.pem");
    let armour = "RSA PRIVATE KEY";
    std::fs::write(
        &path,
        format!("-----BEGIN {armour}-----\nAAECAwQFBgcICQ==\n-----END {armour}-----\n"),
    )?;
    let error = AppClient::new(&AppConfig {
        app_id: APP_ID,
        key_file: path.clone(),
        api_base: None,
    })
    .err()
    .ok_or("expected an error")?;
    assert!(
        matches!(&error, GithubError::KeyFile { path: p, .. } if *p == path),
        "{error:?}"
    );
    assert!(!error.to_string().contains("AAECAwQFBgcICQ"), "{error}");
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn a_ruleset_whose_bypass_actors_are_hidden_fails_closed() -> TestResult {
    let server = MockServer::start().await;
    mount_installation(&server).await;
    mount_get(&server, "/repos/acme/widget", 200, settings_json()).await;
    mount_get(
        &server,
        "/repos/acme/widget/rules/branches/main",
        200,
        json!([
            { "type": "deletion", "ruleset_id": 3 },
            { "type": "non_fast_forward", "ruleset_id": 4 },
            { "type": "required_linear_history", "ruleset_id": 5 }
        ]),
    )
    .await;
    // GitHub leaves the field out, or sends null, to callers that may not edit the ruleset.
    mount_get(
        &server,
        "/repos/acme/widget/rulesets/3",
        200,
        json!({ "id": 3, "name": "main rules" }),
    )
    .await;
    mount_get(
        &server,
        "/repos/acme/widget/rulesets/4",
        200,
        json!({ "id": 4, "bypass_actors": null }),
    )
    .await;
    mount_get(
        &server,
        "/repos/acme/widget/rulesets/5",
        200,
        json!({ "id": 5, "name": "history", "bypass_actors": [] }),
    )
    .await;
    mount_get(
        &server,
        "/repos/acme/widget/branches/main/protection",
        404,
        json!({ "message": "Branch not protected" }),
    )
    .await;
    mount_get(
        &server,
        "/repos/acme/widget/commits/abc123/check-runs",
        200,
        json!({ "total_count": 0, "check_runs": [] }),
    )
    .await;
    let (_dir, key) = key_file()?;
    let facts = client(&server, key)?
        .repo_facts(&repo(), "main", "abc123")
        .await?;
    assert!(facts.protection.bypass_possible);
    assert_eq!(
        facts.protection.bypass_unknown,
        vec!["main rules".to_owned(), "4".to_owned()]
    );
    Ok(())
}

/// The installation lookup, expected `times` times, with no token mock.
async fn mount_installation_lookup(server: &MockServer, times: u64) {
    Mock::given(method("GET"))
        .and(path("/repos/acme/widget/installation"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": INSTALLATION })))
        .expect(times)
        .mount(server)
        .await;
}

fn token_json() -> Value {
    json!({ "token": TOKEN, "expires_at": "2099-01-01T00:00:00Z" })
}

fn pull_json() -> Value {
    json!({
        "number": 7, "title": "t", "body": "b",
        "base": { "ref": "main", "sha": "s1" }, "head": { "ref": "f", "sha": "s2" }
    })
}

// AC: TU-06.3
#[tokio::test]
async fn a_refused_token_request_drops_the_installation() -> TestResult {
    let server = MockServer::start().await;
    mount_installation_lookup(&server, 2).await;
    // The App was reinstalled: the old installation's token is refused once.
    Mock::given(method("POST"))
        .and(path(format!(
            "/app/installations/{INSTALLATION}/access_tokens"
        )))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({ "message": "Not Found" })))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!(
            "/app/installations/{INSTALLATION}/access_tokens"
        )))
        .respond_with(ResponseTemplate::new(201).set_body_json(token_json()))
        .mount(&server)
        .await;
    mount_get(&server, "/repos/acme/widget/pulls/7", 200, pull_json()).await;
    let (_dir, key) = key_file()?;
    let client = client(&server, key)?;
    let first = client.pull_request(&repo(), 7).await;
    assert!(
        matches!(first, Err(GithubError::Api { status: 404, .. })),
        "{first:?}"
    );
    // The next call looks the installation up again instead of reusing the dead one.
    client.pull_request(&repo(), 7).await?;
    Ok(())
}

// AC: TU-06.3
#[tokio::test]
async fn a_401_from_github_drops_the_token() -> TestResult {
    let server = MockServer::start().await;
    mount_installation_lookup(&server, 2).await;
    Mock::given(method("POST"))
        .and(path(format!(
            "/app/installations/{INSTALLATION}/access_tokens"
        )))
        .respond_with(ResponseTemplate::new(201).set_body_json(token_json()))
        .expect(2)
        .mount(&server)
        .await;
    // The token was revoked: GitHub refuses it once.
    Mock::given(method("GET"))
        .and(path("/repos/acme/widget/pulls/7"))
        .respond_with(
            ResponseTemplate::new(401).set_body_json(json!({ "message": "Bad credentials" })),
        )
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    mount_get(&server, "/repos/acme/widget/pulls/7", 200, pull_json()).await;
    let (_dir, key) = key_file()?;
    let client = client(&server, key)?;
    let first = client.pull_request(&repo(), 7).await;
    assert!(
        matches!(first, Err(GithubError::Api { status: 401, .. })),
        "{first:?}"
    );
    client.pull_request(&repo(), 7).await?;
    Ok(())
}
