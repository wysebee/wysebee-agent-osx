//! The REST API tools' vault and `rest_get` (`wysebee-cloud/docs/protocol/rest-api.md`): a token
//! typed here goes to the Keychain only (a store in memory here), never to the state file, the
//! poll or an answer; `rest_get` sends one GET to the entry's own base URL with it, follows no
//! redirect, and hides it from what it answers. The REST API is a fake on 127.0.0.1.

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use agent_core::agent::PAUSED;
use agent_core::secrets::VaultSecrets;
use agent_core::{Agent, Step};
use axum::extract::{Path as UrlPath, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use base64::Engine as _;
use common::{call, fake, pair, Bench};
use serde_json::{json, Value};

const TOKEN: &str = "ATATT3xFfGF0-test-token-1234567890";

/// A REST API on 127.0.0.1: its base URL, and how often `/elsewhere` was reached.
async fn api() -> (String, Arc<AtomicUsize>) {
    let elsewhere = Arc::new(AtomicUsize::new(0));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let to = format!("{base}/elsewhere");
    let app = Router::new()
        .route("/rest/api/2/issue/{key}", get(echo))
        .route("/moved", get(move || async move { (StatusCode::FOUND, [("location", to)], "moved") }))
        .route("/elsewhere", get(|State(n): State<Arc<AtomicUsize>>| async move { n.fetch_add(1, Ordering::SeqCst); "reached" }))
        .route("/leak", get(|headers: HeaderMap| async move { format!("you sent Authorization: {} and token {TOKEN}", headers["authorization"].to_str().unwrap()) }))
        .route("/big", get(|| async { "é".repeat(250_000) }))
        .route("/huge", get(|| async { "x".repeat(5_000_000) }))
        .route("/slow", get(|| async { tokio::time::sleep(Duration::from_secs(5)).await; "late" }))
        .route("/missing", get(|| async { (StatusCode::NOT_FOUND, r#"{"errorMessages":["Issue does not exist"]}"#) }))
        .with_state(elsewhere.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base, elsewhere)
}

/// What the API was sent, said back.
async fn echo(UrlPath(key): UrlPath<String>, RawQuery(query): RawQuery, headers: HeaderMap) -> Response {
    let said = |name: &str| headers.get(name).map(|v| v.to_str().unwrap().to_string());
    let auth = said("authorization").unwrap_or_default();
    // The token itself is never said back here: only what it was sent as.
    let how = match auth.split_once(' ') {
        Some(("Basic", b)) => String::from_utf8(base64::engine::general_purpose::STANDARD.decode(b).unwrap()).unwrap().replace(TOKEN, "<token>"),
        Some(("Bearer", t)) => format!("bearer {}", if t == TOKEN { "<token>" } else { "<other>" }),
        _ => "none".into(),
    };
    axum::Json(json!({"key": key, "query": query, "auth": how, "accept": said("accept"), "agent": said("user-agent")})).into_response()
}

async fn ready(bench: &Bench, fake: &common::Fake) -> Agent {
    let agent = bench.agent(fake);
    pair(&agent, fake).await;
    agent
}

fn body(answer: &Value) -> Value {
    serde_json::from_str(answer["result"]["body"].as_str().unwrap()).unwrap()
}

#[tokio::test]
async fn a_token_is_kept_in_the_keychain_only_and_never_shown() {
    let (fake, bench) = (fake().await, Bench::new());
    // Unpaired: no token can be added.
    let lone = bench.agent(&fake);
    assert_eq!(lone.add_token("https://acme.atlassian.net", "basic", "sam@example.com", TOKEN).unwrap_err(), "This Mac is not paired.");
    drop(lone);
    let agent = ready(&bench, &fake).await;
    // Its base URL is kept in the one form the cloud's settings name it by.
    assert_eq!(agent.add_token(" https://Acme.atlassian.net/ ", "basic", " sam@example.com ", &format!(" {TOKEN} ")).unwrap(), "https://acme.atlassian.net");
    assert_eq!(bench.vault.get("https://acme.atlassian.net").unwrap().as_deref(), Some(TOKEN));
    let state = bench.state_text();
    assert!(state.contains("\"vault\"") && state.contains("sam@example.com") && !state.contains(TOKEN), "{state}");
    let status = serde_json::to_string(&agent.status()).unwrap();
    assert!(status.contains(r#""tokens":[{"base_url":"https://acme.atlassian.net","auth":"basic","user":"sam@example.com"}]"#) && !status.contains(TOKEN), "{status}");
    assert_eq!(agent.step().await, Step::Paired { calls: 0 });
    assert!(!fake.last_status().to_string().contains("acme"), "the poll says nothing of the vault");

    // A second token for the same base URL replaces the first; bearer has no user.
    agent.add_token("https://acme.atlassian.net", "bearer", "ignored", "new-token-1").unwrap();
    assert_eq!(serde_json::to_value(&agent.status().tokens).unwrap(), json!([{"base_url": "https://acme.atlassian.net", "auth": "bearer", "user": ""}]));
    assert_eq!(bench.vault.get("https://acme.atlassian.net").unwrap().as_deref(), Some("new-token-1"));

    // What is not well formed is refused, and nothing is kept.
    for (url, auth, user, token, said) in [
        ("http://example.com", "bearer", "", "t", "https address"),
        ("https://x.example/?q=1", "bearer", "", "t", "https address"),
        ("https://x.example", "digest", "", "t", "'basic'"),
        ("https://x.example", "basic", "", "t", "user or email"),
        ("https://x.example", "bearer", "", "two words", "no spaces"),
        ("https://x.example", "bearer", "", "", "no spaces"),
    ] {
        assert!(agent.add_token(url, auth, user, token).unwrap_err().contains(said), "{url} {auth} {user} {token}");
    }
    assert_eq!(bench.vault.names(), vec!["https://acme.atlassian.net".to_string()]);
    // At most twenty.
    for i in 1..20 {
        agent.add_token(&format!("https://api{i}.example"), "bearer", "", "t").unwrap();
    }
    assert!(agent.add_token("https://one-more.example", "bearer", "", "t").unwrap_err().contains("At most 20"));
    agent.add_token("https://api1.example", "bearer", "", "t2").unwrap();
    // The Keychain failing keeps nothing.
    agent.remove_token("https://api1.example").unwrap();
    bench.vault.fail_with(Some("The Keychain could not be written."));
    assert_eq!(agent.add_token("https://api1.example", "bearer", "", "t").unwrap_err(), "The Keychain could not be written.");
    assert_eq!(agent.remove_token("https://api2.example").unwrap_err(), "The Keychain could not be written.");
    bench.vault.fail_with(None);
    assert!(!agent.status().tokens.iter().any(|t| t.base_url == "https://api1.example"));
    assert_eq!(agent.remove_token("https://api1.example").unwrap_err(), "There is no token for https://api1.example here.");
    assert_eq!(agent.status().tokens.len(), 19);

    // Signing out forgets every token, in the Keychain too.
    agent.unpair().await;
    assert!(agent.status().tokens.is_empty() && bench.vault.names().is_empty());
    assert!(!bench.state_text().contains("acme"));
    // A Keychain that will not let go: the entries are forgotten all the same, and what it kept
    // is remembered as left over — said in the window, and tried again until it is gone.
    pair(&agent, &fake).await;
    agent.add_token("https://acme.atlassian.net", "bearer", "", TOKEN).unwrap();
    agent.add_token("https://jira.example", "bearer", "", TOKEN).unwrap();
    bench.vault.fail_with(Some("locked"));
    agent.unpair().await;
    let s = agent.status();
    assert!(s.tokens.is_empty() && !bench.state_text().contains("\"auth\""));
    assert_eq!(s.tokens_left, vec!["https://acme.atlassian.net", "https://jira.example"]);
    assert_eq!(bench.vault.names().len(), 2, "still in the Keychain");
    // Still failing at the next launch: still listed. A rest_get never uses one.
    drop(agent);
    let agent = bench.agent(&fake);
    assert_eq!(agent.status().tokens_left.len(), 2);
    bench.vault.fail_with(None);
    pair(&agent, &fake).await;
    let unused = call(&agent, &fake, "c1", "rest_get", json!({"entry": "https://jira.example", "path": "/x"})).await;
    assert!(unused["error"].as_str().unwrap().starts_with("There is no API token for https://jira.example"));
    // The next change to the vault tries again, and an address added anew is not taken away.
    bench.vault.fail_with(Some("locked"));
    assert_eq!(agent.add_token("https://acme.atlassian.net", "bearer", "", TOKEN).unwrap_err(), "locked");
    bench.vault.fail_with(None);
    agent.add_token("https://acme.atlassian.net", "bearer", "", TOKEN).unwrap();
    assert!(agent.status().tokens_left.is_empty());
    assert_eq!(bench.vault.names(), vec!["https://acme.atlassian.net".to_string()]);
    // Settings that cannot be saved: the token is not kept with nothing to find it by — it is
    // taken back out of the Keychain, and Add says so.
    use std::os::unix::fs::PermissionsExt;
    let dir = bench.state_dir();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    let why = agent.add_token("https://wiki.example", "bearer", "", TOKEN).unwrap_err();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(why.starts_with("Wysebee Agent could not save its settings"), "{why}");
    assert_eq!(bench.vault.names(), vec!["https://acme.atlassian.net".to_string()]);
    assert!(agent.status().tokens.iter().all(|t| t.base_url != "https://wiki.example"));
    // And when the Keychain will not give it back either, it is left over (in memory at
    // least), unused, and tried again.
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    bench.vault.fail_deletes(true);
    assert!(agent.add_token("https://wiki.example", "bearer", "", TOKEN).is_err());
    bench.vault.fail_deletes(false);
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(agent.status().tokens_left, vec!["https://wiki.example"]);
    agent.remove_token("https://acme.atlassian.net").unwrap();
    agent.add_token("https://acme.atlassian.net", "bearer", "", TOKEN).unwrap();
    assert!(agent.status().tokens_left.is_empty());
    assert_eq!(bench.vault.names(), vec!["https://acme.atlassian.net".to_string()]);
    // Unpaired, the vault is closed: a token cannot be added, even one in a call on its way.
    agent.unpair().await;
    assert_eq!(agent.add_token("https://acme.atlassian.net", "bearer", "", TOKEN).unwrap_err(), "This Mac is not paired.");
    assert!(bench.vault.names().is_empty());
    // At launch, what is left goes.
    bench.vault.fail_with(Some("locked"));
    pair(&agent, &fake).await;
    agent.add_token("https://a.example", "bearer", "", "t").ok();
    bench.vault.fail_with(None);
    agent.add_token("https://a.example", "bearer", "", "t").unwrap();
    bench.vault.fail_with(Some("locked"));
    agent.unpair().await;
    bench.vault.fail_with(None);
    drop(agent);
    assert!(bench.agent(&fake).status().tokens_left.is_empty() && bench.vault.names().is_empty());
}

#[tokio::test]
async fn rest_get_sends_one_get_with_the_token_to_its_entry_only() {
    let (fake, bench) = (fake().await, Bench::new());
    let (base, elsewhere) = api().await;
    let agent = ready(&bench, &fake).await;
    let get = |path: &str, query: Value| json!({"entry": base, "path": path, "query": query});

    // No entry, no request.
    let none = call(&agent, &fake, "c1", "rest_get", get("/rest/api/2/issue/ENG-1", json!({}))).await;
    assert_eq!(none, json!({"ok": false, "error": format!("There is no API token for {base} on this Mac. The person can add it in Wysebee Agent, on this Mac (API tokens).")}));

    agent.add_token(&base, "basic", "sam@example.com", TOKEN).unwrap();
    let ok = call(&agent, &fake, "c2", "rest_get", get("/rest/api/2/issue/ENG-1", json!({"fields": "summary,status", "n": 5}))).await;
    assert_eq!(ok["ok"], true, "{ok}");
    assert_eq!(ok["result"]["status"], 200);
    assert_eq!(body(&ok), json!({"key": "ENG-1", "query": "fields=summary%2Cstatus&n=5", "auth": "sam@example.com:<token>", "accept": "application/json", "agent": "WysebeeAgent-Mac/0.1.0"}));
    assert!(!ok.to_string().contains(TOKEN));

    // Bearer.
    agent.add_token(&base, "bearer", "", TOKEN).unwrap();
    let bearer = call(&agent, &fake, "c3", "rest_get", get("/rest/api/2/issue/ENG-2", Value::Null)).await;
    assert_eq!(body(&bearer)["auth"], "bearer <token>");

    // An answer that says the token back has it hidden, however it is said.
    let leak = call(&agent, &fake, "c4", "rest_get", get("/leak", json!({}))).await;
    assert_eq!(leak["result"]["body"], "you sent Authorization: [hidden] and token [hidden]");

    // A redirect is answered, not followed.
    let moved = call(&agent, &fake, "c5", "rest_get", get("/moved", json!({}))).await;
    assert_eq!((moved["result"]["status"].clone(), moved["result"]["body"].clone()), (json!(302), json!("moved")));
    assert_eq!(elsewhere.load(Ordering::SeqCst), 0);

    // A status outside 2xx is still an answer: the cloud says it is an error.
    let missing = call(&agent, &fake, "c6", "rest_get", get("/missing", json!({}))).await;
    assert_eq!(missing["result"]["status"], 404);

    // A long body is cut; a huge one is not read whole.
    let big = call(&agent, &fake, "c7", "rest_get", get("/big", json!({}))).await;
    assert!(big["result"]["body"].as_str().unwrap().ends_with("…[truncated at 200000 characters]"));
    let huge = call(&agent, &fake, "c8", "rest_get", get("/huge", json!({}))).await;
    assert_eq!(huge["result"]["body"].as_str().unwrap().chars().count(), 200_000 + "\n…[truncated at 200000 characters]".chars().count());

    // What would leave the entry is refused before anything is sent.
    for path in ["/../elsewhere", "/%2e%2e/elsewhere", "//evil.example/x", "/x?y=1", "elsewhere"] {
        let refused = call(&agent, &fake, "c9", "rest_get", get(path, json!({}))).await;
        assert_eq!(refused["ok"], false, "{path}");
        fake.set(|c| c.results.clear());
    }
    assert_eq!(elsewhere.load(Ordering::SeqCst), 0);
    // Another entry's URL, or none at all, is not this one's.
    let other = call(&agent, &fake, "c10", "rest_get", json!({"entry": "https://other.example", "path": "/x"})).await;
    assert!(other["error"].as_str().unwrap().starts_with("There is no API token for https://other.example"));
    let bad = call(&agent, &fake, "c11", "rest_get", json!({"path": "/x"})).await;
    assert_eq!(bad["ok"], false);

    // A token the Keychain no longer has, or cannot give.
    bench.vault.delete(&base).unwrap();
    let gone = call(&agent, &fake, "c12", "rest_get", get("/rest/api/2/issue/ENG-1", json!({}))).await;
    assert!(gone["error"].as_str().unwrap().starts_with("There is no API token for"));
    agent.add_token(&base, "bearer", "", TOKEN).unwrap();
    bench.vault.fail_with(Some("The Keychain could not be read: locked"));
    let locked = call(&agent, &fake, "c13", "rest_get", get("/rest/api/2/issue/ENG-1", json!({}))).await;
    assert_eq!(locked, json!({"ok": false, "error": "The Keychain could not be read: locked"}));
    bench.vault.fail_with(None);

    // Paused: nothing is sent.
    agent.set_paused(true).await;
    let paused = call(&agent, &fake, "c14", "rest_get", get("/rest/api/2/issue/ENG-1", json!({}))).await;
    assert_eq!(paused, json!({"ok": false, "error": PAUSED}));
}

#[tokio::test]
async fn a_request_that_fails_or_takes_too_long_says_so_without_the_token() {
    let (fake, bench) = (fake().await, Bench::new());
    let (base, _) = api().await;
    let mut timing = Bench::timing();
    timing.time_limit = Duration::from_millis(300);
    *bench.browser.cloud.lock().unwrap() = Some(fake.cloud.clone());
    let agent = Agent::open(bench.options(Some(&fake.url), timing));
    pair(&agent, &fake).await;
    agent.add_token(&base, "bearer", "", TOKEN).unwrap();
    let slow = call(&agent, &fake, "c1", "rest_get", json!({"entry": base, "path": "/slow"})).await;
    let said = slow["error"].as_str().unwrap();
    assert!(said.starts_with(&format!("The request to {base} failed: ")) && !said.contains(TOKEN), "{said}");
    // Nothing listens there.
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let dead = format!("http://127.0.0.1:{}", closed.local_addr().unwrap().port());
    drop(closed);
    agent.add_token(&dead, "bearer", "", TOKEN).unwrap();
    let down = call(&agent, &fake, "c2", "rest_get", json!({"entry": dead, "path": "/x"})).await;
    assert!(down["error"].as_str().unwrap().starts_with(&format!("The request to {dead} failed: ")), "{down}");
}

#[tokio::test]
async fn no_folder_tool_or_program_the_ai_names_reaches_the_keychains_or_the_apps_files() {
    let (fake, bench) = (fake().await, Bench::new());
    let agent = ready(&bench, &fake).await;
    let home = bench.home();
    std::fs::create_dir_all(home.join("Library/Keychains")).unwrap();
    std::fs::write(home.join("Library/Keychains/login.keychain-db"), "sealed").unwrap();
    // The person picks their whole home folder.
    let id = agent.add_folder(home.to_str().unwrap(), "", "write", "").unwrap();
    let read = call(&agent, &fake, "c1", "folder_call", json!({"tool": "folder_read", "folder": id, "args": {"path": "Library/Keychains/login.keychain-db"}})).await;
    assert_eq!(read, json!({"ok": false, "error": agent_core::folders::FENCED}));
    // The state folder too, when a picked folder holds it.
    let state_id = agent.add_folder(bench.dir.path().to_str().unwrap(), "", "read", "").unwrap();
    let rel = bench.state_dir().strip_prefix(bench.dir.path()).unwrap().join("state.json");
    let state = call(&agent, &fake, "c2", "folder_call", json!({"tool": "folder_read", "folder": state_id, "args": {"path": rel}})).await;
    assert_eq!(state, json!({"ok": false, "error": agent_core::folders::FENCED}));
    assert!(agent.fences().iter().any(|f| f.ends_with("Library/Keychains")));

    // A home reached through a link, with no Keychains folder yet: fenced where it really is.
    let real = bench.dir.path().canonicalize().unwrap().join("real-home");
    std::fs::create_dir_all(&real).unwrap();
    let alias = bench.dir.path().join("alias-home");
    std::os::unix::fs::symlink(&real, &alias).unwrap();
    let mut opts = bench.options(Some(&fake.url), Bench::timing());
    opts.home = alias;
    let linked = agent_core::Agent::open(opts);
    assert!(linked.fences().contains(&real.join("Library/Keychains")), "{:?}", linked.fences());
    let fences = linked.fences();
    let picked = [agent_core::folders::Folder { id: "f".into(), name: "home".into(), path: real.clone(), mode: agent_core::folders::Mode::Write, description: String::new() }];
    let wrote = agent_core::folders::call(&picked, &fences, "folder_write", Some("f"), &json!({"path": "Library/Keychains/new.txt", "content": "x"}));
    assert_eq!(wrote.unwrap_err(), agent_core::folders::FENCED);
    assert!(!real.join("Library/Keychains").exists());

    // Run any program: an argument naming them refuses the program.
    bench.script("cat", "echo ran");
    agent.set_any_program(true);
    let cat = call(&agent, &fake, "c3", "program_run", json!({"program": "cat", "args": ["Library/Keychains/login.keychain-db"]})).await;
    assert!(cat["error"].as_str().unwrap().contains("keychains"), "{cat}");
    let state_file = bench.state_dir().join("state.json").display().to_string();
    let cat = call(&agent, &fake, "c4", "program_run", json!({"program": "cat", "args": [state_file]})).await;
    assert!(cat["error"].as_str().unwrap().contains("Wysebee Agent's own files"), "{cat}");
    let fine = call(&agent, &fake, "c5", "program_run", json!({"program": "cat", "args": ["notes.txt"]})).await;
    assert_eq!(fine["result"]["stdout"], "ran\n");
}

#[tokio::test]
async fn signing_out_waits_on_no_keychain_and_a_token_added_meanwhile_does_not_stay() {
    let (fake, bench) = (fake().await, Bench::new());
    let agent = ready(&bench, &fake).await;
    // A token being added waits on the Keychain (an unlock prompt), holding the vault, on the
    // window's own thread.
    let release = bench.vault.hold_next();
    let adding = std::thread::spawn({
        let agent = agent.clone();
        move || agent.add_token("https://acme.atlassian.net", "bearer", "", TOKEN)
    });
    common::until("the Keychain waits", || bench.vault.waiting()).await;
    // Signing out does not wait for it: the pairing is forgotten at once, on this runtime's one
    // thread, with nothing to delete yet.
    let signing_out = tokio::spawn({
        let agent = agent.clone();
        async move { agent.unpair().await }
    });
    tokio::time::timeout(Duration::from_secs(5), signing_out).await.unwrap().unwrap();
    assert_eq!(agent.status().state, "unpaired");
    assert!(bench.vault.waiting(), "signed out while the Keychain still waits");
    // The Keychain lets go: the token being added is not kept, the pairing being gone.
    release.send(()).unwrap();
    assert_eq!(adding.join().unwrap().unwrap_err(), "This Mac is not paired.");
    assert!(bench.vault.names().is_empty() && agent.status().tokens.is_empty() && agent.status().tokens_left.is_empty());

    // With a token kept: its deletion waits on the Keychain, on a blocking thread — this
    // runtime's one thread goes on meanwhile (it runs `until`), and the sign-out ends after.
    pair(&agent, &fake).await;
    agent.add_token("https://acme.atlassian.net", "bearer", "", TOKEN).unwrap();
    let release = bench.vault.hold_next();
    let signing_out = tokio::spawn({
        let agent = agent.clone();
        async move { agent.unpair().await }
    });
    common::until("the Keychain waits", || bench.vault.waiting()).await;
    assert_eq!(agent.status().state, "unpaired");
    assert_eq!(agent.status().tokens_left, vec!["https://acme.atlassian.net"]);
    assert!(!signing_out.is_finished());
    release.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), signing_out).await.unwrap().unwrap();
    assert!(bench.vault.names().is_empty() && agent.status().tokens_left.is_empty());
}
