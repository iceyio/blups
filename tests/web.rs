#[path = "../examples/fake-docker/docker.rs"]
mod fake;

use std::sync::Arc;
use std::time::Duration;

use blups::auth::Auth;
use blups::config::{Config, Endpoint};
use blups::docker::Docker;
use blups::model::{Incident, Kind};
use blups::now;
use blups::runner::start;
use blups::store::Store;
use blups::web::router;
use blups::world::Snapshot;
use ciborium::Value as Cbor;
use fake::{FakeContainer, FakeDocker};
use futures_util::StreamExt;
use reqwest::{Client, Method, RequestBuilder, Response};
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

const ODD: &str = "my forum/über 🫙";
const ODD_ENCODED: &str = "my%20forum%2F%C3%BCber%20%F0%9F%AB%99";
const PASSWORD: &str = "correct horse";

struct Site {
    host: String,
    client: Client,
    store: Store,
    fake: Arc<FakeDocker>,
    snapshots: watch::Receiver<Arc<Snapshot>>,
    cookie: Option<String>,
    _dir: tempfile::TempDir,
}

async fn fresh() -> Site {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("docker.sock");
    let log = (1..=3).map(|n| (now() - 10_000 + n, false, format!("line {n}"))).collect();
    let fake = FakeDocker::start(&socket, vec![FakeContainer { log, ..FakeContainer::new(ODD, "web") }]);
    let config = Config {
        docker: Endpoint::Unix(socket.clone()),
        data: dir.path().join("data"),
        proc: "/proc".into(),
        listen: String::new(),
    };
    let store = Store::open(&config.data).unwrap();
    let handle = start(config, Docker::new(Endpoint::Unix(socket)), store.clone()).await;
    handle.snapshots.clone().wait_for(|s| !s.projects.is_empty()).await.unwrap();
    let auth = Arc::new(Auth::new(store.clone()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = listener.local_addr().unwrap().to_string();
    let snapshots = handle.snapshots.clone();
    let app = router(handle, auth).into_make_service_with_connect_info::<std::net::SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, app).await });
    Site { host, client: Client::new(), store, fake, snapshots, cookie: None, _dir: dir }
}

async fn site() -> Site {
    let mut site = fresh().await;
    let answer = site.post("/api/setup", json!({"password": PASSWORD})).await;
    assert_eq!(answer.status(), 200);
    site.cookie = Some(cookie(&answer));
    site
}

fn cookie(answer: &Response) -> String {
    answer.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().into()
}

impl Site {
    fn ask(&self, method: Method, path: &str) -> RequestBuilder {
        let mut request = self.client.request(method.clone(), format!("http://{}{path}", self.host));
        if method != Method::GET {
            request = request.header("Origin", format!("http://{}", self.host));
        }
        match &self.cookie {
            Some(cookie) => request.header("Cookie", cookie),
            None => request,
        }
    }

    async fn get(&self, path: &str) -> Response {
        self.ask(Method::GET, path).send().await.unwrap()
    }

    async fn json(&self, path: &str) -> Value {
        let answer = self.get(path).await;
        assert_eq!(answer.status(), 200, "{path}");
        answer.json().await.unwrap()
    }

    async fn post(&self, path: &str, body: Value) -> Response {
        self.ask(Method::POST, path).json(&body).send().await.unwrap()
    }

    async fn login(&self, password: &str) -> Response {
        self.post("/api/login", json!({"password": password})).await
    }

    async fn socket(&self, path: &str, origin: Option<&str>) -> Result<impl AsyncFnMut() -> Cbor + use<>, u16> {
        let mut request = format!("ws://{}{path}", self.host).into_client_request().unwrap();
        if let Some(cookie) = &self.cookie {
            request.headers_mut().insert("Cookie", cookie.parse().unwrap());
        }
        if let Some(origin) = origin {
            request.headers_mut().insert("Origin", origin.parse().unwrap());
        }
        let mut socket = match connect_async(request).await {
            Ok((socket, _)) => socket,
            Err(tokio_tungstenite::tungstenite::Error::Http(answer)) => return Err(answer.status().as_u16()),
            Err(error) => panic!("{error}"),
        };
        Ok(async move || {
            loop {
                let message = tokio::time::timeout(Duration::from_secs(10), socket.next()).await.expect("a message");
                let message = message.expect("still open").unwrap();
                if message.is_binary() {
                    return ciborium::from_reader(message.into_data().as_ref()).unwrap();
                }
            }
        })
    }
}

fn field<'a>(value: &'a Cbor, name: &str) -> &'a Cbor {
    let found = value.as_map().unwrap().iter().find(|(key, _)| key.as_text() == Some(name));
    &found.unwrap_or_else(|| panic!("no {name} in {value:?}")).1
}

#[tokio::test]
async fn everything_needs_a_session() {
    let site = fresh().await;
    let project = format!("/api/projects/{ODD_ENCODED}");
    for (method, path) in [
        (Method::POST, "/api/logout".to_string()),
        (Method::POST, "/api/password".into()),
        (Method::GET, "/api/live".into()),
        (Method::GET, "/api/history".into()),
        (Method::GET, format!("{project}/logs")),
        (Method::GET, format!("{project}/logs/live")),
        (Method::GET, format!("{project}/incidents")),
        (Method::GET, "/api/incidents/1".into()),
        (Method::POST, "/api/incidents/1/read".into()),
        (Method::PATCH, project.clone()),
        (Method::POST, format!("{project}/dismiss")),
        (Method::GET, "/api/elsewhere".into()),
        (Method::GET, "/api/notifications".into()),
        (Method::PATCH, "/api/notifications".into()),
        (Method::POST, "/api/notifications/test".into()),
        (Method::GET, "/api/nothing-here".into()),
    ] {
        let answer = site.ask(method, &path).send().await.unwrap();
        assert_eq!(answer.status(), 401, "{path}");
    }
    let own = format!("http://{}", site.host);
    for path in ["/api/live", &format!("{project}/logs/live")] {
        assert_eq!(site.socket(path, Some(&own)).await.err(), Some(401), "{path}");
    }
    let forged = Site { cookie: Some("blups=0000".into()), ..site };
    assert_eq!(forged.get("/api/history").await.status(), 401);
}

#[tokio::test]
async fn the_first_visitor_chooses_the_password() {
    let site = fresh().await;
    assert_eq!(site.json("/api/session").await, json!({"state": "setup"}));
    let setup = async |password: &str| site.post("/api/setup", json!({"password": password})).await.status().as_u16();
    assert_eq!(setup("too short").await, 400);
    let mut both = <[u16; 2]>::from(tokio::join!(setup("ten chars!"), setup(PASSWORD)));
    both.sort();
    assert_eq!(both, [200, 409], "of two at the same time, one wins");
    assert_eq!(setup(PASSWORD).await, 409);
    assert_eq!(site.json("/api/session").await, json!({"state": "login"}));
}

#[tokio::test]
async fn login_and_logout() {
    let mut site = site().await;
    assert_eq!(site.json("/api/session").await, json!({"state": "ok"}));
    assert_eq!(site.post("/api/logout", json!({})).await.status(), 204);
    assert_eq!(site.get("/api/history").await.status(), 401);
    assert_eq!(site.login("wrong password").await.status(), 401);
    let answer = site.login(PASSWORD).await;
    assert_eq!(answer.status(), 200);
    site.cookie = Some(cookie(&answer));
    assert_eq!(site.get("/api/history").await.status(), 200);
}

#[tokio::test]
async fn a_password_from_the_command_line_ends_sessions() {
    let site = site().await;
    // `blups set-password` is a separate process
    let auth = Auth::new(site.store.clone());
    assert!(auth.set_password("too short").await.is_err());
    assert_eq!(site.get("/api/history").await.status(), 200);
    auth.set_password("another password").await.unwrap();
    assert_eq!(site.get("/api/history").await.status(), 401);
    assert_eq!(site.json("/api/session").await, json!({"state": "login"}));
    assert_eq!(site.login(PASSWORD).await.status(), 401);
    assert_eq!(site.login("another password").await.status(), 200);
}

#[tokio::test]
async fn a_new_password_needs_the_old_one_and_ends_other_sessions() {
    let site = site().await;
    let other = cookie(&site.login(PASSWORD).await);
    let change = async |current: &str, password: &str| {
        let answer = site.post("/api/password", json!({"current": current, "password": password})).await;
        answer.status().as_u16()
    };
    let other_is_in = async || {
        let request = site.client.get(format!("http://{}/api/history", site.host)).header("Cookie", &other);
        request.send().await.unwrap().status() == 200
    };
    assert_eq!(change("wrong password", "another password").await, 401);
    assert_eq!(change(PASSWORD, "too short").await, 400);
    assert!(other_is_in().await, "a refused change changes nothing");
    assert_eq!(change(PASSWORD, "another password").await, 204);
    assert_eq!(site.get("/api/history").await.status(), 200);
    assert!(!other_is_in().await);
    assert_eq!(site.login(PASSWORD).await.status(), 401);
    assert_eq!(site.login("another password").await.status(), 200);
}

#[test]
fn set_password_reads_a_pipe() {
    let dir = tempfile::tempdir().unwrap();
    let run = |typed: &str| {
        let mut blups = std::process::Command::new(env!("CARGO_BIN_EXE_blups"))
            .arg("set-password")
            .env("BLUPS_DATA", dir.path())
            .stdin(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        std::io::Write::write_all(&mut blups.stdin.take().unwrap(), typed.as_bytes()).unwrap();
        blups.wait().unwrap().success()
    };
    let is_set_up = || Store::open(dir.path()).unwrap().secret("password").unwrap().is_some();
    assert!(!run("too short\n") && !is_set_up());
    assert!(run("correct horse\n") && is_set_up());
}

#[tokio::test]
async fn cookie_flags() {
    let site = site().await;
    let plain = site.login(PASSWORD).await.headers()["set-cookie"].to_str().unwrap().to_string();
    for part in ["HttpOnly", "SameSite=Strict", "Path=/", "Max-Age=2592000"] {
        assert!(plain.split("; ").any(|p| p == part), "{part} in {plain}");
    }
    assert!(!plain.contains("Secure"));
    let request = site.ask(Method::POST, "/api/login").header("X-Forwarded-Proto", "https");
    let secure = request.json(&json!({"password": PASSWORD})).send().await.unwrap();
    assert!(secure.headers()["set-cookie"].to_str().unwrap().split("; ").any(|p| p == "Secure"));
}

#[tokio::test]
async fn other_origins_are_refused() {
    let site = site().await;
    let post = |path: &str, origin: Option<&str>| {
        let request =
            site.client.post(format!("http://{}{path}", site.host)).header("Cookie", site.cookie.as_ref().unwrap());
        let request = request.json(&json!({"password": PASSWORD}));
        match origin {
            Some(origin) => request.header("Origin", origin),
            None => request,
        }
        .send()
    };
    let near = format!("http://{}.evil.com", site.host);
    for origin in [None, Some("http://evil.com"), Some("null"), Some(near.as_str())] {
        for path in ["/api/logout", "/api/login"] {
            assert_eq!(post(path, origin).await.unwrap().status(), 403, "{origin:?} {path}");
        }
    }
    assert_eq!(site.socket("/api/live", Some("http://evil.com")).await.err(), Some(403));
    // behind an https proxy only the host has to match
    let own = format!("https://{}", site.host);
    assert_eq!(post("/api/logout", Some(&own)).await.unwrap().status(), 204);
}

#[tokio::test]
async fn tries_are_limited() {
    let site = site().await; // setup was the first try
    for _ in 0..9 {
        assert_eq!(site.login("wrong password").await.status(), 401);
    }
    assert_eq!(site.login(PASSWORD).await.status(), 429);
    assert_eq!(site.post("/api/setup", json!({"password": PASSWORD})).await.status(), 429);
    assert_eq!(site.get("/api/history").await.status(), 200);
}

#[tokio::test]
async fn a_stranger_who_keeps_trying_does_not_lock_the_owner_out() {
    let site = site().await;
    let from = async |chain: &str, password: &str| {
        let request = site.ask(Method::POST, "/api/login").header("X-Forwarded-For", chain);
        request.json(&json!({"password": password})).send().await.unwrap().status().as_u16()
    };
    for n in 0..10 {
        // only the last address is trusted
        assert_eq!(from(&format!("192.0.2.{n}, 203.0.113.9"), "wrong password").await, 401);
    }
    assert_eq!(from("203.0.113.9", PASSWORD).await, 429);
    assert_eq!(from("198.51.100.7", PASSWORD).await, 200);
}

#[tokio::test]
async fn odd_keys() {
    let site = site().await;
    let project = format!("/api/projects/{ODD_ENCODED}");
    let incident = Incident {
        id: 7,
        project: ODD.into(),
        kind: Kind::Crash,
        start: now(),
        end: None,
        count: 1,
        container: None,
        exit_code: Some(1),
        oom: false,
        read: false,
        lines: vec![],
    };
    site.store.save_incident(&incident).unwrap();

    let logs = site.json(&format!("{project}/logs")).await;
    assert_eq!((logs["lines"].as_array().unwrap().len(), &logs["lines"][0]["text"]), (3, &json!("line 1")));
    let older = site.json(&format!("{project}/logs?before={}", logs["lines"][2]["at"])).await;
    assert_eq!(older["lines"].as_array().unwrap().len(), 2);
    let newer = site.json(&format!("{project}/logs?from={}", logs["lines"][1]["at"])).await;
    assert_eq!(newer["lines"][0]["text"], "line 2");
    let incidents = site.json(&format!("{project}/incidents")).await;
    assert_eq!((&incidents[0]["id"], &incidents[0]["exitCode"]), (&json!(7), &json!(1)));
    assert_eq!(site.json("/api/incidents/7").await["project"], ODD);
    assert_eq!(site.get("/api/incidents/8").await.status(), 404);
    assert_eq!(incidents[0]["read"], false);
    assert_eq!(site.post("/api/incidents/7/read", json!({})).await.status(), 204);
    assert_eq!(site.json(&format!("{project}/incidents")).await[0]["read"], true);
    assert_eq!(site.post(&format!("{project}/dismiss"), json!({})).await.status(), 204);

    let mut lines = site.socket(&format!("{project}/logs/live?from=0"), None).await.unwrap();
    let first = lines().await;
    assert_eq!(field(&first.as_array().unwrap()[0], "text").as_text(), Some("line 1"));

    let patch = async |body: Value| site.ask(Method::PATCH, &project).json(&body).send().await.unwrap();
    assert_eq!(
        patch(json!({"name": " Über ", "hidden": true})).await.json::<Value>().await.unwrap(),
        json!({"check": null})
    );
    let elsewhere = site.json("/api/elsewhere").await;
    assert_eq!(elsewhere, json!([{"key": ODD, "name": "Über", "hidden": true, "gone": false}]));
}

#[tokio::test]
async fn logs_around_a_moment_in_a_busy_project() {
    let site = site().await;
    let moment = now() - 30 * 60_000;
    // 20 lines/s, 5 minutes before and after
    let busy = |shift: i64| (0..12_000).map(move |n| (moment - 300_000 + n * 50 + shift, false, format!("line {n}")));
    let web = FakeContainer { log: busy(0).collect(), ..FakeContainer::new("busy", "web") };
    let db = FakeContainer { log: busy(1).collect(), ..FakeContainer::new("busy", "db") };
    site.fake.run(web);
    site.fake.run(db);
    let mut snapshots = site.snapshots.clone();
    snapshots.wait_for(|s| s.projects.iter().any(|p| p.key == "busy" && p.containers.len() == 2)).await.unwrap();

    let found = site.json(&format!("/api/projects/busy/logs?around={moment}")).await;
    let times: Vec<i64> = found["lines"].as_array().unwrap().iter().map(|line| line["at"].as_i64().unwrap()).collect();
    let before = times.iter().filter(|at| **at < moment).count();
    assert_eq!((before, times.len() - before, &found["more"]), (500, 500, &json!(true)));
    assert!(times[0] > moment - 14_000 && times[999] < moment + 14_000 && times.is_sorted());

    // the rest comes in pages
    let next = site.json(&format!("/api/projects/busy/logs?from={}", times[999])).await;
    assert_eq!((next["lines"].as_array().unwrap().len(), &next["more"]), (1000, &json!(true)));
    let last = site.json(&format!("/api/projects/busy/logs?from={}", moment + 299_000)).await;
    assert_eq!((last["lines"].as_array().unwrap().len(), &last["more"]), (40, &json!(false)));
    let odd = site.json(&format!("/api/projects/{ODD_ENCODED}/logs?around={}", now())).await;
    assert_eq!((odd["lines"].as_array().unwrap().len(), &odd["more"]), (3, &json!(false)));
    let later = site.json(&format!("/api/projects/{ODD_ENCODED}/logs?around={}", now() + 180_000)).await;
    assert_eq!(later["lines"].as_array().unwrap().len(), 3, "the last lines before it, however long ago");
}

#[tokio::test]
async fn settings_change_one_at_a_time() {
    let site = site().await;
    let patch = async |body: Value| {
        let answer = site.ask(Method::PATCH, &format!("/api/projects/{ODD_ENCODED}")).json(&body).send().await.unwrap();
        (answer.status().as_u16(), answer.json::<Value>().await.unwrap())
    };
    let own = async || site.store.settings(ODD).unwrap();
    assert_eq!(patch(json!({"name": "Gitea", "color": 4})).await.0, 200);
    let (status, body) = patch(json!({"url": "http://127.0.0.1:1/"})).await;
    assert_eq!((status, &body["check"]["ms"], &body["check"]["guessed"]), (200, &Value::Null, &json!(false)));
    let now = own().await;
    assert_eq!(
        (now.name.as_deref(), now.color, now.url.as_deref()),
        (Some("Gitea"), Some(4), Some("http://127.0.0.1:1/"))
    );
    // `null` and empty both reset to the label
    assert_eq!(patch(json!({"name": null, "url": ""})).await.0, 200);
    let now = own().await;
    assert_eq!((now.name, now.color, now.url), (None, Some(4), None));
    for bad in [json!({"url": "javascript:alert(1)"}), json!({"color": 5}), json!({"name": "x".repeat(81)})] {
        let (status, body) = patch(bad.clone()).await;
        assert_eq!(status, 400, "{bad}");
        assert!(body["error"].is_string());
    }
}

#[tokio::test]
async fn live_snapshots_and_history() {
    let site = site().await;
    let minute = blups::model::Minute { at: now() - 60_000, mem: 5, cpu: 1.0, ms: Some(90), slow: true };
    site.store
        .add_minutes(&[
            (ODD.to_string(), minute),
            (ODD.to_string(), blups::model::Minute { at: now() - 4 * 3_600_000, ..minute }),
        ])
        .unwrap();
    let history = site.json("/api/history").await;
    assert_eq!(history[ODD].as_array().unwrap().len(), 1);
    assert_eq!((&history[ODD][0]["ms"], &history[ODD][0]["slow"]), (&json!(90), &json!(true)));

    let mut next = site.socket("/api/live", Some(&format!("http://{}", site.host))).await.unwrap();
    let first = next().await;
    assert_eq!(field(&first, "dockerOk").as_bool(), Some(true));
    let project = &field(&first, "projects").as_array().unwrap()[0];
    assert_eq!(field(project, "key").as_text(), Some(ODD));
    let id = site.fake_id(ODD);
    site.fake.die(&id, 1);
    let fallen = loop {
        let snapshot = next().await;
        let project = field(&snapshot, "projects").as_array().unwrap()[0].clone();
        if field(&project, "presence").as_text() == Some("fallen") {
            break project;
        }
    };
    let problem = &field(&fallen, "problems").as_array().unwrap()[0];
    assert_eq!(field(problem, "kind").as_text(), Some("fellOver"));
}

impl Site {
    fn fake_id(&self, project: &str) -> String {
        FakeContainer::new(project, "web").id
    }
}

#[tokio::test]
async fn headers() {
    let site = site().await;
    for path in ["/", "/api/session", "/some/page"] {
        let answer = site.get(path).await;
        let header = |name: &str| answer.headers().get(name).map(|v| v.to_str().unwrap().to_string());
        assert_eq!(
            header("content-security-policy").as_deref(),
            Some("default-src 'self'; style-src 'self' 'unsafe-inline'; frame-ancestors 'none'"),
            "{path}"
        );
        assert_eq!(header("x-content-type-options").as_deref(), Some("nosniff"));
        assert_eq!(header("referrer-policy").as_deref(), Some("no-referrer"));
        let expected = if path.starts_with("/api") { "no-store" } else { "no-cache" };
        assert_eq!(header("cache-control").as_deref(), Some(expected), "{path}");
    }
}

#[tokio::test]
async fn errors_do_not_leak() {
    let site = site().await;
    site.fake.cut(true);
    _ = std::fs::remove_file(site._dir.path().join("docker.sock"));
    let answer = site.get(&format!("/api/projects/{ODD_ENCODED}/logs")).await;
    assert_eq!(answer.status(), 502);
    assert_eq!(answer.json::<Value>().await.unwrap(), json!({"error": "can't reach docker"}));
}

#[tokio::test(start_paused = true)]
async fn logout_closes_open_live_socket() {
    let site = site().await;
    let mut request = format!("ws://{}/api/live", site.host).into_client_request().unwrap();
    request.headers_mut().insert("Cookie", site.cookie.as_ref().unwrap().parse().unwrap());
    let (mut socket, _) = connect_async(request).await.unwrap();
    // wait for the first snapshot
    let first = socket.next().await.unwrap().unwrap();
    assert!(first.is_binary());
    assert_eq!(site.post("/api/logout", json!({})).await.status(), 204);
    tokio::time::sleep(Duration::from_secs(31)).await;
    let closed = loop {
        match tokio::time::timeout(Duration::from_secs(5), socket.next()).await {
            Ok(Some(Ok(msg))) if msg.is_close() => break true,
            Ok(None) | Ok(Some(Err(_))) => break true,
            Ok(Some(Ok(_))) => continue,
            Err(_) => break false,
        }
    };
    assert!(closed, "logged-out live socket should close on the next pulse");
}

#[tokio::test(start_paused = true)]
async fn unanswered_ping_closes_live_socket() {
    let site = site().await;
    let mut request = format!("ws://{}/api/live", site.host).into_client_request().unwrap();
    request.headers_mut().insert("Cookie", site.cookie.as_ref().unwrap().parse().unwrap());
    let (mut socket, _) = connect_async(request).await.unwrap();
    let first = socket.next().await.unwrap().unwrap();
    assert!(first.is_binary());
    // do not poll the socket so no pong is sent back
    tokio::time::sleep(Duration::from_secs(62)).await;
    let closed = loop {
        match tokio::time::timeout(Duration::from_secs(5), socket.next()).await {
            Ok(Some(Ok(msg))) if msg.is_close() => break true,
            Ok(None) | Ok(Some(Err(_))) => break true,
            Ok(Some(Ok(_))) => continue,
            Err(_) => break false,
        }
    };
    assert!(closed, "live socket without pong should close after two pulses");
}

#[tokio::test]
async fn notifications_mask_secrets_and_deliver_tests() {
    use axum::Router;
    use axum::http::StatusCode;
    use axum::routing::post;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    let site = site().await;

    let discord_hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen_discord = discord_hits.clone();
    let app = Router::new().route(
        "/hook/{secret}",
        post(move || {
            seen_discord.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            async { StatusCode::NO_CONTENT }
        }),
    );
    let http_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let hook_url = format!("http://{}/hook/super-secret-hook", http_listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(http_listener, app).await });

    let smtp_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let smtp_port = smtp_listener.local_addr().unwrap().port();
    let smtp_hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen_smtp = smtp_hits.clone();
    tokio::spawn(async move {
        if let Ok((tcp, _)) = smtp_listener.accept().await {
            let mut stream = BufReader::new(tcp);
            let _ = stream.get_mut().write_all(b"220 mock\r\n").await;
            let mut in_data = false;
            let mut line = String::new();
            loop {
                line.clear();
                if stream.read_line(&mut line).await.unwrap_or(0) == 0 {
                    break;
                }
                let trimmed = line.trim_end_matches(['\r', '\n']);
                if in_data {
                    if trimmed == "." {
                        in_data = false;
                        seen_smtp.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let _ = stream.get_mut().write_all(b"250 ok\r\n").await;
                    }
                    continue;
                }
                let upper = trimmed.to_ascii_uppercase();
                let reply: &[u8] = if upper.starts_with("EHLO") {
                    b"250 localhost\r\n"
                } else if upper.starts_with("MAIL FROM") || upper.starts_with("RCPT TO") {
                    b"250 ok\r\n"
                } else if upper == "DATA" {
                    in_data = true;
                    b"354 go\r\n"
                } else {
                    b"221 bye\r\n"
                };
                let _ = stream.get_mut().write_all(reply).await;
                if upper == "QUIT" {
                    break;
                }
            }
        }
    });

    // no channel enabled yet
    assert_eq!(site.post("/api/notifications/test", json!({})).await.status(), 400);

    let patch = async |body: Value| {
        let answer = site.ask(Method::PATCH, "/api/notifications").json(&body).send().await.unwrap();
        (answer.status().as_u16(), answer.json::<Value>().await.unwrap())
    };
    let (status, saved) = patch(json!({
        "discord": { "enabled": true, "webhookUrl": hook_url },
        "email": {
            "enabled": true,
            "host": "127.0.0.1",
            "port": smtp_port,
            "security": "none",
            "from": "blups@example.com",
            "to": "ops@example.com"
        }
    }))
    .await;
    assert_eq!(status, 200);
    assert_eq!(saved["discord"]["hasWebhookUrl"], true);
    assert!(!saved.to_string().contains("super-secret-hook"));

    let got = site.get("/api/notifications").await.text().await.unwrap();
    assert!(!got.contains("super-secret-hook"));

    // partial update preserves webhook secret
    let (status, _) = patch(json!({ "recoveries": false })).await;
    assert_eq!(status, 200);
    assert_eq!(site.store.secret("notify.discord.webhook_url").unwrap().as_deref(), Some(hook_url.as_str()));

    let res = site.post("/api/notifications/test", json!({})).await;
    assert_eq!(res.status(), 200);
    let body = res.json::<Value>().await.unwrap();
    assert_eq!(body["results"].as_array().unwrap().len(), 2);
    assert!(body["results"].as_array().unwrap().iter().all(|r| r["ok"] == true));
    assert_eq!(discord_hits.load(std::sync::atomic::Ordering::Relaxed), 1);
    assert_eq!(smtp_hits.load(std::sync::atomic::Ordering::Relaxed), 1);

    // bad update rejected
    assert_eq!(patch(json!({ "discord": { "webhookUrl": "javascript:bad" } })).await.0, 400);

    // clearing secret removes it from store
    let (status, cleared) = patch(json!({ "discord": { "enabled": false, "webhookUrl": null } })).await;
    assert_eq!(status, 200);
    assert_eq!(cleared["discord"]["hasWebhookUrl"], false);
    assert_eq!(site.store.secret("notify.discord.webhook_url").unwrap(), None);
}

/// every second request gets a 429
async fn webhook() -> (String, Arc<std::sync::Mutex<Vec<String>>>) {
    use axum::http::StatusCode;
    use axum::response::IntoResponse;

    let accepted: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
    let (seen, asked) = (accepted.clone(), Arc::new(std::sync::atomic::AtomicUsize::new(0)));
    let hook = async move |body: String| {
        if asked.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % 2 == 1 {
            return (StatusCode::TOO_MANY_REQUESTS, [("Retry-After", "0.1")]).into_response();
        }
        seen.lock().unwrap().push(body);
        StatusCode::NO_CONTENT.into_response()
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/hook", listener.local_addr().unwrap());
    let app = axum::Router::new().route("/hook", axum::routing::post(hook));
    tokio::spawn(async move { axum::serve(listener, app).await });
    (url, accepted)
}

impl Site {
    async fn notify(&self, config: Value) {
        let answer = self.ask(Method::PATCH, "/api/notifications").json(&config).send().await.unwrap();
        assert_eq!(answer.status(), 200);
    }

    async fn crash(&self, names: &[&str]) {
        let containers: Vec<_> = names.iter().map(|name| FakeContainer::new(name, "web")).collect();
        let ids: Vec<_> = containers.iter().map(|c| c.id.clone()).collect();
        containers.into_iter().for_each(|c| self.fake.run(c));
        let all = |s: &Snapshot| names.iter().all(|name| s.projects.iter().any(|p| p.key == *name));
        self.snapshots.clone().wait_for(|s| all(s)).await.unwrap();
        ids.iter().for_each(|id| self.fake.die(id, 1));
    }
}

async fn each_arrives_once(names: &[&str], accepted: &std::sync::Mutex<Vec<String>>) {
    let all = async {
        while accepted.lock().unwrap().len() < names.len() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let arrived = tokio::time::timeout(Duration::from_secs(8), all).await;
    let accepted = accepted.lock().unwrap();
    assert!(arrived.is_ok(), "{accepted:?}");
    for name in names {
        let text = format!("{name}: web exited with code 1.");
        assert_eq!(accepted.iter().filter(|body| body.contains(&text)).count(), 1, "{name}: {accepted:?}");
    }
}

#[tokio::test]
async fn crashes_reach_a_webhook_that_limits_requests() {
    let site = site().await;
    let (url, accepted) = webhook().await;
    site.notify(json!({"discord": {"enabled": true, "webhookUrl": url}})).await;
    let names = ["discourse", "jellyfin", "gitea", "discord-bot"];
    site.crash(&names).await;
    each_arrives_once(&names, &accepted).await;
}

#[tokio::test]
async fn a_dead_mail_server_does_not_hold_up_discord() {
    let site = site().await;
    let (url, accepted) = webhook().await;
    // never answers
    let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    site.notify(json!({
        "discord": {"enabled": true, "webhookUrl": url},
        "email": {
            "enabled": true, "host": "127.0.0.1", "port": silent.local_addr().unwrap().port(), "security": "none",
            "from": "blups@example.com", "to": "ops@example.com"
        }
    }))
    .await;
    let names = ["jellyfin", "gitea"];
    site.crash(&names).await;
    each_arrives_once(&names, &accepted).await;
}
