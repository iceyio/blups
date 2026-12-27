//! in-memory docker for tests
use std::collections::{BTreeMap, HashMap};
use std::convert::Infallible;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use axum::body::{Body, Bytes};
use axum::extract::{Path as UrlPath, Query, Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router, middleware, routing::get};
use blups::{Ms, now};
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::net::UnixListener;
use tokio::sync::broadcast;
use tokio::time::Instant;

#[derive(Clone)]
pub struct FakeContainer {
    pub id: String,
    pub name: String,
    pub labels: BTreeMap<String, String>,
    pub running: bool,
    pub exit_code: i64,
    pub mem: Option<u64>,
    pub mem_limit: u64,
    /// percent of the whole machine
    pub cpu: f64,
    pub tty: bool,
    pub driver: String,
    pub created: Ms,
    pub started: Ms,
    /// (time, is stderr, text)
    pub log: Vec<(Ms, bool, String)>,
}

impl FakeContainer {
    pub fn new(project: &str, service: &str) -> Self {
        let slug: String = project.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        let name = format!("{slug}-{service}-1");
        let started = now() - 24 * 60 * 60_000;
        Self {
            id: name.clone(),
            name,
            labels: [("com.docker.compose.project", project), ("com.docker.compose.service", service)]
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .into(),
            running: true,
            exit_code: 0,
            mem: Some(50_000_000),
            mem_limit: 0,
            cpu: 1.0,
            tty: false,
            driver: "json-file".into(),
            created: started,
            started,
            log: vec![],
        }
    }
}

pub struct FakeDocker {
    state: Mutex<Inside>,
    events: broadcast::Sender<Option<String>>,
    lines: broadcast::Sender<(String, Ms, bool, String)>,
}

#[derive(Default)]
struct Inside {
    containers: Vec<FakeContainer>,
    requests: Vec<(Instant, String)>,
    down: bool,
}

#[allow(dead_code)]
impl FakeDocker {
    pub fn start(socket: &Path, containers: Vec<FakeContainer>) -> Arc<Self> {
        let fake = Arc::new(Self {
            state: Mutex::new(Inside { containers, ..Default::default() }),
            events: broadcast::channel(1000).0,
            lines: broadcast::channel(10_000).0,
        });
        _ = std::fs::remove_file(socket);
        let listener = UnixListener::bind(socket).expect("bind the fake docker socket");
        let app = Router::new()
            .route("/_ping", get(async || "OK"))
            .route(
                "/version",
                get(async || Json(json!({"Version": "fake", "ApiVersion": "1.57", "MinAPIVersion": "1.40"}))),
            )
            .route("/{v}/events", get(events))
            .route("/{v}/containers/json", get(list))
            .route("/{v}/containers/{id}/json", get(inspect))
            .route("/{v}/containers/{id}/stats", get(stats))
            .route("/{v}/containers/{id}/logs", get(logs))
            .layer(middleware::from_fn_with_state(fake.clone(), record))
            .with_state(fake.clone());
        tokio::spawn(async move { axum::serve(listener, app).await });
        fake
    }

    fn inside(&self) -> MutexGuard<'_, Inside> {
        self.state.lock().unwrap()
    }

    pub fn requests(&self, part: &str) -> Vec<Instant> {
        self.inside().requests.iter().filter(|(_, path)| path.contains(part)).map(|(at, _)| *at).collect()
    }

    /// drops all event streams. `down` also stops answering until called again without it
    pub fn cut(&self, down: bool) {
        self.inside().down = down;
        _ = self.events.send(None);
    }

    pub fn edit(&self, id: &str, change: impl FnOnce(&mut FakeContainer)) {
        change(self.inside().containers.iter_mut().find(|c| c.id == id).expect("a known container"));
    }

    pub fn say(&self, id: &str, err: bool, text: &str) {
        let at = now();
        // send while holding the lock so readers don't miss or repeat a line
        self.edit(id, |c| {
            c.log.push((at, err, text.to_string()));
            _ = self.lines.send((id.to_string(), at, err, text.to_string()));
        });
    }

    pub fn run(&self, mut container: FakeContainer) {
        (container.created, container.started) = (now(), now());
        let id = container.id.clone();
        self.inside().containers.push(container);
        self.event(&id, "create", json!({}));
        self.event(&id, "start", json!({}));
    }

    pub fn start_again(&self, id: &str) {
        self.edit(id, |c| (c.running, c.started) = (true, now()));
        self.event(id, "start", json!({}));
    }

    pub fn kill(&self, id: &str, signal: u8) {
        self.event(id, "kill", json!({"signal": signal.to_string()}));
    }

    pub fn die(&self, id: &str, exit_code: i64) {
        self.edit(id, |c| (c.running, c.exit_code) = (false, exit_code));
        self.event(id, "die", json!({"exitCode": exit_code.to_string()}));
    }

    pub fn remove(&self, id: &str) {
        self.inside().containers.retain(|c| c.id != id);
        self.event(id, "destroy", json!({}));
    }

    fn event(&self, id: &str, action: &str, attributes: Value) {
        let at = now();
        let event = json!({
            "Type": "container", "Action": action, "Actor": {"ID": id, "Attributes": attributes},
            "time": at / 1000, "timeNano": at * 1_000_000,
        });
        _ = self.events.send(Some(format!("{event}\n")));
    }
}

type Fake = State<Arc<FakeDocker>>;

async fn record(State(fake): Fake, request: Request, next: Next) -> Response {
    let down = {
        let mut inside = fake.inside();
        inside.requests.push((Instant::now(), request.uri().to_string()));
        inside.down
    };
    if down { StatusCode::SERVICE_UNAVAILABLE.into_response() } else { next.run(request).await }
}

async fn events(State(fake): Fake) -> Body {
    let events = fake.events.subscribe();
    Body::from_stream(futures_util::stream::unfold(events, |mut events| async {
        let line = events.recv().await.ok()??;
        Some((Ok::<_, Infallible>(line), events))
    }))
}

fn time(ms: Ms) -> String {
    jiff::Timestamp::from_millisecond(ms).unwrap().to_string()
}

async fn list(State(fake): Fake) -> Json<Value> {
    let inside = fake.inside();
    let all = inside.containers.iter().map(|c| {
        json!({
            "Id": c.id, "Names": [format!("/{}", c.name)], "Labels": c.labels,
            "State": if c.running { "running" } else { "exited" },
            // start time instead of docker's "up 5 minutes"
            "Status": format!("{} {} {}", c.running, c.started, c.exit_code),
        })
    });
    Json(all.collect())
}

fn find(fake: &FakeDocker, id: &str) -> Result<FakeContainer, StatusCode> {
    fake.inside().containers.iter().find(|c| c.id == id).cloned().ok_or(StatusCode::NOT_FOUND)
}

async fn inspect(State(fake): Fake, UrlPath((_, id)): UrlPath<(String, String)>) -> Result<Json<Value>, StatusCode> {
    let c = find(&fake, &id)?;
    Ok(Json(json!({
        "Id": c.id, "Name": format!("/{}", c.name), "Created": time(c.created),
        "State": {
            "Status": if c.running { "running" } else { "exited" }, "OOMKilled": false,
            "ExitCode": c.exit_code, "StartedAt": time(c.started),
        },
        "HostConfig": {"Memory": c.mem_limit, "AutoRemove": false, "LogConfig": {"Type": c.driver, "Config": {}}},
        "Config": {"Tty": c.tty, "Env": ["SECRET=do not show"], "Labels": c.labels},
    })))
}

async fn stats(State(fake): Fake, UrlPath((_, id)): UrlPath<(String, String)>) -> Result<Json<Value>, StatusCode> {
    let c = find(&fake, &id)?;
    // 1s of system time per second, so the counters add up to the right share
    let system = now() as f64 * 1e6;
    let memory = c.mem.map_or(json!({}), |mem| json!({"usage": mem, "stats": {"inactive_file": 0}}));
    Ok(Json(json!({
        "cpu_stats": {
            "cpu_usage": {"total_usage": (system * c.cpu / 100.0) as u64},
            "system_cpu_usage": system as u64, "online_cpus": 2,
        },
        "memory_stats": memory,
    })))
}

fn encode(tty: bool, at: Ms, err: bool, text: &str) -> Bytes {
    let line = format!("{} {text}\n", time(at));
    if tty {
        return line.into();
    }
    let mut frame = vec![1 + err as u8, 0, 0, 0];
    frame.extend((line.len() as u32).to_be_bytes());
    frame.extend(line.as_bytes());
    frame.into()
}

async fn logs(
    State(fake): Fake,
    UrlPath((_, id)): UrlPath<(String, String)>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Body, StatusCode> {
    let mut events = fake.events.subscribe();
    let (mut live, c) = {
        let inside = fake.inside();
        let found = inside.containers.iter().find(|c| c.id == id).cloned().ok_or(StatusCode::NOT_FOUND)?;
        (fake.lines.subscribe(), found)
    };
    if c.driver == "none" {
        return Err(StatusCode::NOT_IMPLEMENTED);
    }
    let ms = |name: &str| query.get(name).and_then(|text| text.parse::<f64>().ok()).map(|s| (s * 1000.0).round() as Ms);
    let (since, until) = (ms("since").unwrap_or(0), ms("until").unwrap_or(Ms::MAX));
    let mut old: Vec<_> = c.log.iter().filter(|(at, ..)| (since..=until).contains(at)).collect();
    if let Some(tail) = query.get("tail").and_then(|text| text.parse::<usize>().ok()) {
        old.drain(..old.len().saturating_sub(tail));
    }
    let old: Vec<_> = old.into_iter().map(|(at, err, text)| encode(c.tty, *at, *err, text)).collect();
    let old = futures_util::stream::iter(old);
    if query.get("follow").is_none_or(|follow| follow != "true") || !c.running {
        return Ok(Body::from_stream(old.map(Ok::<_, Infallible>)));
    }
    let new = async_stream(move |send| async move {
        loop {
            tokio::select! {
                // docker flushes the last lines before closing the stream
                biased;
                line = live.recv() => {
                    let Ok((from, at, err, text)) = line else { return };
                    if from == id && send.send(encode(c.tty, at, err, &text)).await.is_err() {
                        return;
                    }
                }
                event = events.recv() => {
                    if event.is_ok_and(|e| e.is_none_or(|e| e.contains("\"die\"") && e.contains(&id))) {
                        return;
                    }
                }
            }
        }
    });
    Ok(Body::from_stream(old.chain(new).map(Ok::<_, Infallible>)))
}

fn async_stream<F, T>(run: F) -> impl futures_util::Stream<Item = Bytes>
where
    F: FnOnce(tokio::sync::mpsc::Sender<Bytes>) -> T,
    T: Future<Output = ()> + Send + 'static,
{
    let (send, receive) = tokio::sync::mpsc::channel(100);
    tokio::spawn(run(send));
    futures_util::stream::unfold(receive, |mut receive| async { Some((receive.recv().await?, receive)) })
}
