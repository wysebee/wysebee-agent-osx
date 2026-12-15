//! The REST API tools' vault and `rest_get` (`wysebee-cloud/docs/protocol/rest-api.md`): a
//! credential's token typed here goes to the Keychain only (a store in memory here), never to the
//! state file, the poll or an answer; the vault is the person's and outlives signing out; a
//! pairing uses a credential only once the person allows it; `rest_get` sends one GET to the
//! credential's own base URL with it, follows no redirect, and hides it from what it answers.
//! The REST API is a fake on 127.0.0.1.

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

/// A credential kept and allowed for the agent's pairing: its id.
fn kept(agent: &Agent, base: &str, auth: &str, user: &str) -> String {
    let id = agent.save_credential(None, "Test API", base, auth, user, TOKEN).unwrap();
    agent.allow_credential(&id).unwrap();
    id
}

fn body(answer: &Value) -> Value {
    serde_json::from_str(answer["result"]["body"].as_str().unwrap()).unwrap()
}

#[tokio::test]
async fn a_credential_is_kept_in_the_keychain_only_never_shown_and_outlives_signing_out() {
    let (fake, bench) = (fake().await, Bench::new());
    // Unpaired: the vault is the person's all the same.
    let agent = bench.agent(&fake);
    let id = agent.save_credential(None, " Acme Jira ", " https://Acme.atlassian.net/ ", "basic", " sam@example.com ", &format!(" {TOKEN} ")).unwrap();
    assert!(agent_core::vault::checked_id(&id).is_ok());
    assert_eq!(bench.vault.get(&id).unwrap().as_deref(), Some(TOKEN));
    let state = bench.state_text();
    assert!(state.contains("Acme Jira") && state.contains("sam@example.com") && !state.contains(TOKEN), "{state}");
    let status = serde_json::to_value(agent.status().credentials).unwrap();
    assert_eq!(status, json!([{"id": id, "name": "Acme Jira", "base_url": "https://acme.atlassian.net", "auth": "basic", "user": "sam@example.com", "allowed": false, "asked": false}]));
    // Allowing needs a pairing.
    assert_eq!(agent.allow_credential(&id).unwrap_err(), "This Mac is not paired.");

    // Paired: the poll lists it — never its user or token — and it is not allowed yet.
    pair(&agent, &fake).await;
    assert_eq!(agent.step().await, Step::Paired { calls: 0 });
    let polled = fake.last_status();
    assert_eq!(polled["credentials"], json!([{"id": id, "name": "Acme Jira", "base_url": "https://acme.atlassian.net", "auth": "basic"}]));
    assert!(!polled.to_string().contains("sam@") && !polled.to_string().contains(TOKEN));
    agent.allow_credential(&id).unwrap();
    agent.allow_credential(&id).unwrap();
    assert!(agent.status().credentials[0].allowed);
    assert_eq!(bench.state_text().matches(&format!("\"{id}\"")).count(), 2, "the credential and one grant");

    // Replaced: same id, the new token, the grant gone (what it reaches may have changed).
    assert_eq!(agent.save_credential(Some(&id), "Acme", "https://acme.atlassian.net", "bearer", "ignored", "new-token-1").unwrap(), id);
    let c = &agent.status().credentials[0];
    assert_eq!((c.name.as_str(), c.user.as_str(), c.allowed), ("Acme", "", false));
    assert_eq!(bench.vault.get(&id).unwrap().as_deref(), Some("new-token-1"));
    assert_eq!(agent.save_credential(Some("gone0000"), "X", "https://x.example", "bearer", "", "t").unwrap_err(), agent_core::agent::GONE);
    assert_eq!(agent.allow_credential("gone0000").unwrap_err(), agent_core::agent::GONE);

    // What is not well formed is refused, and nothing is kept.
    for (name, url, auth, user, token, said) in [
        ("", "https://x.example", "bearer", "", "t", "name"),
        ("X", "http://example.com", "bearer", "", "t", "https address"),
        ("X", "https://x.example/?q=1", "bearer", "", "t", "https address"),
        ("X", "https://x.example", "digest", "", "t", "'basic'"),
        ("X", "https://x.example", "basic", "", "t", "user or email"),
        ("X", "https://x.example", "bearer", "", "two words", "no spaces"),
        ("X", "https://x.example", "bearer", "", "", "no spaces"),
    ] {
        assert!(agent.save_credential(None, name, url, auth, user, token).unwrap_err().contains(said), "{name} {url} {auth} {user} {token}");
    }
    assert_eq!(bench.vault.names(), vec![id.clone()]);
    // At most twenty; two for the same address are fine.
    let mut ids = vec![id.clone()];
    for i in 1..20 {
        ids.push(agent.save_credential(None, &format!("API {i}"), "https://api.example", "bearer", "", "t").unwrap());
    }
    assert!(agent.save_credential(None, "one more", "https://one-more.example", "bearer", "", "t").unwrap_err().contains("At most 20"));
    // The Keychain failing keeps nothing, and removes nothing.
    agent.remove_credential(&ids[19]).unwrap();
    assert_eq!(agent.remove_credential(&ids[19]).unwrap_err(), agent_core::agent::GONE);
    bench.vault.fail_with(Some("The Keychain could not be written."));
    assert_eq!(agent.save_credential(None, "X", "https://x.example", "bearer", "", "t").unwrap_err(), "The Keychain could not be written.");
    assert_eq!(agent.remove_credential(&ids[1]).unwrap_err(), "The Keychain could not be written.");
    bench.vault.fail_with(None);
    assert_eq!(agent.status().credentials.len(), 19);
    // Settings that cannot be saved: a new token is taken back out of the Keychain; a
    // replaced one stays listed as it was (and Save says so, to be tried again).
    use std::os::unix::fs::PermissionsExt;
    let dir = bench.state_dir();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    let why = agent.save_credential(None, "Wiki", "https://wiki.example", "bearer", "", TOKEN).unwrap_err();
    assert!(why.starts_with("Wysebee Agent could not save its settings"), "{why}");
    assert_eq!(bench.vault.names().len(), 19);
    bench.vault.fail_deletes(true);
    assert!(agent.save_credential(None, "Wiki", "https://wiki.example", "bearer", "", TOKEN).is_err());
    bench.vault.fail_deletes(false);
    assert!(agent.save_credential(Some(&ids[1]), "API one", "https://api.example", "bearer", "", "t9").is_err());
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(agent.status().credentials.len(), 19);
    assert_eq!(agent.status().credentials[1].name, "API 1", "listed as it was");

    // Signing out keeps the vault, the Keychain's tokens too; the grants go.
    agent.allow_credential(&id).unwrap();
    agent.unpair().await;
    let s = agent.status();
    assert_eq!(s.credentials.len(), 19);
    assert!(s.credentials.iter().all(|c| !c.allowed && !c.asked));
    assert_eq!(bench.vault.get(&id).unwrap().as_deref(), Some("new-token-1"));
    // And still there at the next launch.
    drop(agent);
    let agent = bench.agent(&fake);
    assert_eq!(agent.status().credentials.len(), 19);
    // Revoking what was never allowed is fine.
    agent.disallow_credential(&id);
}

#[tokio::test]
async fn an_agent_uses_a_credential_only_once_the_person_allows_it() {
    let (fake, bench) = (fake().await, Bench::new());
    let (base, _) = api().await;
    let agent = ready(&bench, &fake).await;
    let looks = Arc::new(AtomicUsize::new(0));
    agent.set_attention_hook(Some(Arc::new({
        let looks = looks.clone();
        move || {
            looks.fetch_add(1, Ordering::SeqCst);
        }
    })));
    let id = agent.save_credential(None, "Acme Jira", &base, "bearer", "", TOKEN).unwrap();
    let get = json!({"credential": id, "path": "/rest/api/2/issue/ENG-1"});
    // Not allowed: refused, and the person is asked — once.
    let waits = call(&agent, &fake, "c1", "rest_get", get.clone()).await;
    assert_eq!(waits, json!({"ok": false, "error": format!("Waiting for the person to allow 'Acme Jira' ({base}) on this Mac: Wysebee Agent asks them in its Vault tab. Try again once they have.")}));
    assert!(agent.status().credentials[0].asked);
    fake.set(|c| c.results.clear());
    call(&agent, &fake, "c2", "rest_get", get.clone()).await;
    assert_eq!(looks.load(Ordering::SeqCst), 1);
    // Declined: asked again at the next call.
    agent.disallow_credential(&id);
    assert!(!agent.status().credentials[0].asked);
    fake.set(|c| c.results.clear());
    call(&agent, &fake, "c3", "rest_get", get.clone()).await;
    assert_eq!(looks.load(Ordering::SeqCst), 2);
    // Allowed: used.
    agent.allow_credential(&id).unwrap();
    assert!(!agent.status().credentials[0].asked);
    let ok = call(&agent, &fake, "c4", "rest_get", get.clone()).await;
    assert_eq!(body(&ok)["auth"], "bearer <token>");
    // Revoked: refused again.
    agent.disallow_credential(&id);
    let revoked = call(&agent, &fake, "c5", "rest_get", get.clone()).await;
    assert!(revoked["error"].as_str().unwrap().starts_with("Waiting for the person"));
    // A new pairing is a new agent: allowed nothing.
    agent.allow_credential(&id).unwrap();
    agent.unpair().await;
    pair(&agent, &fake).await;
    let fresh = call(&agent, &fake, "c6", "rest_get", get.clone()).await;
    assert!(fresh["error"].as_str().unwrap().starts_with("Waiting for the person"));
    // Removed: there is none.
    agent.remove_credential(&id).unwrap();
    let gone = call(&agent, &fake, "c7", "rest_get", get).await;
    assert!(gone["error"].as_str().unwrap().starts_with(&format!("There is no credential {id} in Wysebee Agent's vault")));
}

#[tokio::test]
async fn rest_get_sends_one_get_with_the_token_to_its_base_url_only() {
    let (fake, bench) = (fake().await, Bench::new());
    let (base, elsewhere) = api().await;
    let agent = ready(&bench, &fake).await;
    // No credential, no request.
    let none = call(&agent, &fake, "c1", "rest_get", json!({"credential": "a1b2c3d4", "path": "/x"})).await;
    assert_eq!(none, json!({"ok": false, "error": "There is no credential a1b2c3d4 in Wysebee Agent's vault on this Mac. The person can add one in Wysebee Agent, on this Mac (Vault), and pick it in the tool's settings in Wysebee."}));

    let id = kept(&agent, &base, "basic", "sam@example.com");
    let get = |path: &str, query: Value| json!({"credential": id, "path": path, "query": query});
    let ok = call(&agent, &fake, "c2", "rest_get", get("/rest/api/2/issue/ENG-1", json!({"fields": "summary,status", "n": 5}))).await;
    assert_eq!(ok["ok"], true, "{ok}");
    assert_eq!(ok["result"]["status"], 200);
    assert_eq!(body(&ok), json!({"key": "ENG-1", "query": "fields=summary%2Cstatus&n=5", "auth": "sam@example.com:<token>", "accept": "application/json", "agent": "WysebeeAgent-Mac/0.1.0"}));
    assert!(!ok.to_string().contains(TOKEN));

    // Bearer.
    let id = kept(&agent, &base, "bearer", "");
    let get = |path: &str, query: Value| json!({"credential": id, "path": path, "query": query});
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

    // What would leave the base URL is refused before anything is sent.
    for path in ["/../elsewhere", "/%2e%2e/elsewhere", "//evil.example/x", "/x?y=1", "elsewhere"] {
        let refused = call(&agent, &fake, "c9", "rest_get", get(path, json!({}))).await;
        assert_eq!(refused["ok"], false, "{path}");
        fake.set(|c| c.results.clear());
    }
    assert_eq!(elsewhere.load(Ordering::SeqCst), 0);
    // A base URL instead of a credential, or none at all.
    let other = call(&agent, &fake, "c10", "rest_get", json!({"credential": base, "path": "/x"})).await;
    assert!(other["error"].as_str().unwrap().contains("'credential'"), "{other}");
    let bad = call(&agent, &fake, "c11", "rest_get", json!({"path": "/x"})).await;
    assert_eq!(bad["ok"], false);

    // A token the Keychain no longer has, or cannot give.
    bench.vault.delete(&id).unwrap();
    let gone = call(&agent, &fake, "c12", "rest_get", get("/rest/api/2/issue/ENG-1", json!({}))).await;
    assert!(gone["error"].as_str().unwrap().starts_with("There is no credential"));
    agent.save_credential(Some(&id), "Test API", &base, "bearer", "", TOKEN).unwrap();
    agent.allow_credential(&id).unwrap();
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
    let id = kept(&agent, &base, "bearer", "");
    let slow = call(&agent, &fake, "c1", "rest_get", json!({"credential": id, "path": "/slow"})).await;
    let said = slow["error"].as_str().unwrap();
    assert!(said.starts_with(&format!("The request to {base} failed: ")) && !said.contains(TOKEN), "{said}");
    // Nothing listens there.
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let dead = format!("http://127.0.0.1:{}", closed.local_addr().unwrap().port());
    drop(closed);
    let id = kept(&agent, &dead, "bearer", "");
    let down = call(&agent, &fake, "c2", "rest_get", json!({"credential": id, "path": "/x"})).await;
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
async fn signing_out_waits_on_no_keychain_and_touches_no_credential() {
    let (fake, bench) = (fake().await, Bench::new());
    let agent = ready(&bench, &fake).await;
    // A credential being saved waits on the Keychain (an unlock prompt), holding the vault, on
    // the window's own thread.
    let release = bench.vault.hold_next();
    let adding = std::thread::spawn({
        let agent = agent.clone();
        move || agent.save_credential(None, "Acme", "https://acme.atlassian.net", "bearer", "", TOKEN)
    });
    common::until("the Keychain waits", || bench.vault.waiting()).await;
    // Signing out does not wait for it, on this runtime's one thread.
    let signing_out = tokio::spawn({
        let agent = agent.clone();
        async move { agent.unpair().await }
    });
    tokio::time::timeout(Duration::from_secs(5), signing_out).await.unwrap().unwrap();
    assert_eq!(agent.status().state, "unpaired");
    // The Keychain lets go: the credential is kept — the vault is the person's — allowed to no one.
    release.send(()).unwrap();
    let id = adding.join().unwrap().unwrap();
    assert_eq!(bench.vault.names(), vec![id.clone()]);
    let c = &agent.status().credentials[0];
    assert!(c.id == id && !c.allowed);
    // A Keychain that would fail is never asked by signing out.
    pair(&agent, &fake).await;
    agent.allow_credential(&id).unwrap();
    bench.vault.fail_with(Some("locked"));
    agent.unpair().await;
    bench.vault.fail_with(None);
    assert_eq!(bench.vault.names(), vec![id]);
}
