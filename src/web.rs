use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, DefaultBodyLimit, Extension, Path, Query, Request, State};
use axum::http::header::{self, HeaderMap, HeaderName, HeaderValue};
use axum::http::{Method, StatusCode, Uri};
use axum::middleware::{Next, from_fn, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use futures_util::{Stream, StreamExt, stream};
use rust_embed::Embed;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::json;
use tokio::sync::broadcast::error::RecvError;
use tokio::time::{Instant, MissedTickBehavior, interval_at, sleep};

use crate::auth::{Auth, Refused};
use crate::docker::{DockerError, LogLine};
use crate::model::{Incident, Minute};
use crate::notify::{self, Channel, NotifyUpdate};
use crate::runner::{Elsewhere, Handle, Logs};
use crate::speed::valid_url;
use crate::store::{COLORS, SESSION_LIFE, StoreError};
use crate::world::Snapshot;
use crate::{Ms, now};

const COOKIE: &str = "blups";
const HOUR: Ms = 60 * 60_000;
const LINES: usize = 200;
/// could be days of logs, so the page loads them in chunks
const LINES_FROM: usize = 1000;
const BEFORE_MARKER: Ms = 2 * 60_000;
const MAX_NAME: usize = 80;
const PULSE: Duration = Duration::from_secs(30);

struct App {
    handle: Handle,
    auth: Arc<Auth>,
}

type Shared = State<Arc<App>>;

#[derive(Clone)]
struct Token(String);

struct Failure(StatusCode, &'static str);

type Answer<T> = Result<T, Failure>;

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error": self.1}))).into_response()
    }
}

impl From<DockerError> for Failure {
    fn from(error: DockerError) -> Self {
        eprintln!("blups: {error}");
        Self(StatusCode::BAD_GATEWAY, "can't reach docker")
    }
}

impl From<StoreError> for Failure {
    fn from(error: StoreError) -> Self {
        eprintln!("blups: {error}");
        Self(StatusCode::INTERNAL_SERVER_ERROR, "couldn't use the data folder. is the disk full?")
    }
}

impl From<Refused> for Failure {
    fn from(why: Refused) -> Self {
        match why {
            Refused::TooManyTries => Self(StatusCode::TOO_MANY_REQUESTS, "too many tries. wait a minute."),
            Refused::AlreadySetUp => Self(StatusCode::CONFLICT, "there is a password already."),
            Refused::NotSetUp => Self(StatusCode::CONFLICT, "there is no password yet."),
            Refused::ShortPassword => Self(StatusCode::BAD_REQUEST, "use 10 characters or more."),
            Refused::WrongPassword => Self(StatusCode::UNAUTHORIZED, "that's not the password."),
            Refused::Broken => {
                Self(StatusCode::INTERNAL_SERVER_ERROR, "couldn't use the data folder. is the disk full?")
            }
        }
    }
}

type Peer = ConnectInfo<SocketAddr>;

/// needs `into_make_service_with_connect_info` for the rate limit
pub fn router(handle: Handle, auth: Arc<Auth>) -> Router {
    let app = Arc::new(App { handle, auth });
    let private = Router::new()
        .route("/logout", post(logout))
        .route("/password", post(change_password))
        .route("/live", get(live))
        .route("/history", get(history))
        .route("/projects/{key}", patch(change))
        .route("/projects/{key}/logs", get(logs))
        .route("/projects/{key}/logs/live", get(live_logs))
        .route("/projects/{key}/incidents", get(incidents))
        .route("/projects/{key}/dismiss", post(dismiss))
        .route("/incidents/{id}", get(incident))
        .route("/incidents/{id}/read", post(read_incident))
        .route("/elsewhere", get(elsewhere))
        .route("/notifications", get(notifications).patch(save_notifications))
        .route("/notifications/test", post(test_notifications))
        .fallback(async || Failure(StatusCode::NOT_FOUND, "there is nothing here."))
        .layer(from_fn_with_state(app.clone(), only_with_session));
    let api = Router::new()
        .route("/session", get(session))
        .route("/setup", post(setup))
        .route("/login", post(login))
        .merge(private)
        .layer(from_fn(only_from_own_page))
        .layer(DefaultBodyLimit::max(16 * 1024));
    Router::new().nest("/api", api).fallback(page).layer(from_fn(add_headers)).with_state(app)
}

async fn add_headers(request: Request, next: Next) -> Response {
    let api = request.uri().path().starts_with("/api");
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    let mut set = |name: HeaderName, value| headers.insert(name, HeaderValue::from_static(value));
    set(
        header::CONTENT_SECURITY_POLICY,
        "default-src 'self'; style-src 'self' 'unsafe-inline'; frame-ancestors 'none'",
    );
    set(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    set(header::REFERRER_POLICY, "no-referrer");
    if api {
        set(header::CACHE_CONTROL, "no-store");
    }
    response
}

async fn only_from_own_page(request: Request, next: Next) -> Answer<Response> {
    if !from_own_page(request.method(), request.headers()) {
        return Err(Failure(
            StatusCode::FORBIDDEN,
            "this came from another address. does your proxy pass on the host?",
        ));
    }
    Ok(next.run(request).await)
}

/// csrf: other sites can send our cookie but can't fake `Origin`
fn from_own_page(method: &Method, headers: &HeaderMap) -> bool {
    let changes = !matches!(*method, Method::GET | Method::HEAD);
    let get = |name: HeaderName| headers.get(name).and_then(|value| value.to_str().ok());
    match get(header::ORIGIN) {
        Some(origin) if changes || headers.contains_key(header::UPGRADE) => {
            origin.split_once("://").is_some_and(|(_, host)| Some(host) == get(header::HOST))
        }
        Some(_) => true,
        None => !changes,
    }
}

async fn only_with_session(State(app): Shared, mut request: Request, next: Next) -> Answer<Response> {
    let found = match token(request.headers()) {
        Some(token) if app.auth.knows(&token).await => Some(token),
        _ => None,
    };
    let Some(token) = found else { return Err(Failure(StatusCode::UNAUTHORIZED, "log in first.")) };
    request.extensions_mut().insert(Token(token));
    Ok(next.run(request).await)
}

fn token(headers: &HeaderMap) -> Option<String> {
    let cookies = headers.get_all(header::COOKIE).iter().filter_map(|value| value.to_str().ok());
    let mut pairs = cookies.flat_map(|value| value.split(';')).filter_map(|pair| pair.trim().split_once('='));
    pairs.find(|(name, _)| *name == COOKIE).map(|(_, value)| value.to_string())
}

fn with_cookie(headers: &HeaderMap, token: &str, seconds: i64) -> Response {
    let https = headers.get("X-Forwarded-Proto").is_some_and(|proto| proto == "https");
    let secure = if https { "; Secure" } else { "" };
    let cookie = format!("{COOKIE}={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={seconds}{secure}");
    ([(header::SET_COOKIE, cookie)], Json(json!({"state": "ok"}))).into_response()
}

async fn session(State(app): Shared, headers: HeaderMap) -> Answer<Response> {
    let known = match token(&headers) {
        Some(token) => app.auth.knows(&token).await,
        None => false,
    };
    let state = if known {
        "ok"
    } else if app.auth.is_set_up().await? {
        "login"
    } else {
        "setup"
    };
    Ok(Json(json!({"state": state})).into_response())
}

fn visitor(peer: IpAddr, headers: &HeaderMap) -> IpAddr {
    let peer = peer.to_canonical();
    let near = match peer {
        IpAddr::V4(ip) => ip.is_loopback() || ip.is_private(),
        IpAddr::V6(ip) => ip.is_loopback() || ip.is_unique_local(),
    };
    // only trust the last entry, the client can fake the rest
    let named = headers.get_all("X-Forwarded-For").iter().next_back().and_then(|chain| {
        let last = chain.to_str().ok()?.rsplit(',').next()?;
        last.trim().parse::<IpAddr>().ok()
    });
    match named.filter(|_| near).unwrap_or(peer).to_canonical() {
        // one visitor usually has a whole /64
        IpAddr::V6(ip) => Ipv6Addr::from_bits(ip.to_bits() >> 64 << 64).into(),
        v4 => v4,
    }
}

async fn setup(State(app): Shared, peer: Peer, headers: HeaderMap, Json(body): Json<Login>) -> Answer<Response> {
    let token = app.auth.set_up(&body.password, visitor(peer.0.ip(), &headers)).await?;
    Ok(with_cookie(&headers, &token, SESSION_LIFE / 1000))
}

#[derive(Deserialize)]
struct Login {
    password: String,
}

async fn login(State(app): Shared, peer: Peer, headers: HeaderMap, Json(body): Json<Login>) -> Answer<Response> {
    let token = app.auth.log_in(&body.password, visitor(peer.0.ip(), &headers)).await?;
    Ok(with_cookie(&headers, &token, SESSION_LIFE / 1000))
}

async fn logout(State(app): Shared, headers: HeaderMap, Extension(token): Extension<Token>) -> Answer<Response> {
    app.auth.log_out(&token.0).await?;
    let mut response = with_cookie(&headers, "", 0);
    *response.status_mut() = StatusCode::NO_CONTENT;
    *response.body_mut() = Default::default();
    Ok(response)
}

#[derive(Deserialize)]
struct NewPassword {
    current: String,
    password: String,
}

async fn change_password(
    State(app): Shared,
    peer: Peer,
    headers: HeaderMap,
    Extension(token): Extension<Token>,
    Json(body): Json<NewPassword>,
) -> Answer<StatusCode> {
    app.auth.change_password(&body.current, &body.password, &token.0, visitor(peer.0.ip(), &headers)).await?;
    Ok(StatusCode::NO_CONTENT)
}

fn cbor(value: &impl Serialize) -> Message {
    let mut bytes = Vec::new();
    // can't fail, it only writes to memory
    _ = ciborium::into_writer(value, &mut bytes);
    Message::Binary(bytes.into())
}

async fn send_all(mut socket: WebSocket, app: &App, token: Token, messages: impl Stream<Item = Message> + Send) {
    let mut messages = pin!(messages);
    // pings, so sleeping laptops don't count as open pages
    let mut pulse = interval_at(Instant::now() + PULSE, PULSE);
    pulse.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut waiting = false;
    loop {
        let message = tokio::select! {
            message = messages.next() => message,
            _ = pulse.tick() => {
                if waiting || !app.auth.knows(&token.0).await {
                    None
                } else {
                    waiting = true;
                    Some(Message::Ping(Default::default()))
                }
            }
            received = socket.recv() => match received {
                Some(Ok(Message::Pong(_))) => {
                    waiting = false;
                    continue;
                }
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => None,
                Some(Ok(_)) => continue,
            },
        };
        let Some(message) = message else { return };
        if !matches!(tokio::time::timeout(PULSE, socket.send(message)).await, Ok(Ok(()))) {
            return;
        }
    }
}

async fn live(State(app): Shared, Extension(token): Extension<Token>, ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(async move |socket| {
        let _watching = app.handle.watching();
        let mut snapshots = app.handle.snapshots.clone();
        snapshots.mark_changed();
        let messages = stream::unfold((snapshots, None::<Snapshot>), async |(mut snapshots, last)| {
            if last.is_some() {
                sleep(Duration::from_secs(1)).await;
            }
            loop {
                snapshots.changed().await.ok()?;
                let snapshot = Snapshot::clone(&snapshots.borrow_and_update());
                // skip if only the time changed
                if last.as_ref().is_none_or(|last| *last != Snapshot { at: last.at, ..snapshot.clone() }) {
                    return Some((cbor(&snapshot), (snapshots, Some(snapshot))));
                }
            }
        });
        send_all(socket, &app, token, messages).await;
    })
}

async fn history(State(app): Shared) -> Json<BTreeMap<String, Vec<Minute>>> {
    let keys: Vec<String> = app.handle.snapshots.borrow().projects.iter().map(|p| p.key.clone()).collect();
    Json(
        app.handle
            .with_store(move |store| {
                // no history is fine
                let read = |key: String| (store.minutes(&key, now() - 3 * HOUR).unwrap_or_default(), key);
                Ok(keys.into_iter().map(read).map(|(minutes, key)| (key, minutes)).collect())
            })
            .await
            .unwrap_or_default(),
    )
}

#[derive(Deserialize)]
struct Range {
    around: Option<Ms>,
    from: Option<Ms>,
    before: Option<Ms>,
}

async fn logs(State(app): Shared, Path(key): Path<String>, Query(range): Query<Range>) -> Answer<Response> {
    let read = |from, before, limit| app.handle.logs(&key, from, before, limit);
    let found = if let Some(at) = range.around {
        let mut before = read(Some(at.saturating_sub(BEFORE_MARKER)), Some(at), LINES_FROM / 2).await?;
        if before.lines.is_empty() {
            before = read(None, Some(at), LINES).await?;
        }
        let after = read(Some(at), None, LINES_FROM / 2).await?;
        before.lines.extend(after.lines);
        Logs { lines: before.lines, ..after }
    } else {
        read(range.from, range.before, if range.from.is_some() { LINES_FROM } else { LINES }).await?
    };
    Ok(Json(json!({"lines": found.lines, "unreadable": found.unreadable, "more": found.more})).into_response())
}

async fn live_logs(
    State(app): Shared,
    Extension(token): Extension<Token>,
    Path(key): Path<String>,
    Query(range): Query<Range>,
    ws: WebSocketUpgrade,
) -> Response {
    ws.on_upgrade(async move |socket| {
        let following = app.handle.follow(&key, range.from.unwrap_or_else(now)).await;
        let messages = stream::unfold(following, async |mut following| {
            let mut batch = vec![match following.lines.recv().await {
                Ok(line) => line,
                Err(RecvError::Lagged(count)) => skipped(count),
                Err(RecvError::Closed) => return None,
            }];
            while batch.len() < 500
                && let Ok(line) = following.lines.try_recv()
            {
                batch.push(line);
            }
            Some((cbor(&batch), following))
        });
        send_all(socket, &app, token, messages).await;
    })
}

fn skipped(count: u64) -> LogLine {
    let text = format!("{count} lines came too fast to show");
    LogLine { at: now(), container: "blups".into(), err: false, text, cut: true }
}

async fn incidents(State(app): Shared, Path(key): Path<String>) -> Answer<Json<Vec<Incident>>> {
    Ok(Json(app.handle.with_store(move |store| store.incidents(&key)).await?))
}

async fn incident(State(app): Shared, Path(id): Path<i64>) -> Answer<Json<Incident>> {
    let found = app.handle.with_store(move |store| store.incident(id)).await?;
    found.map(Json).ok_or(Failure(StatusCode::NOT_FOUND, "that one is gone. alerts are kept for 14 days."))
}

async fn read_incident(State(app): Shared, Path(id): Path<i64>) -> Answer<StatusCode> {
    app.handle.with_store(move |store| store.mark_read(id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// missing = unchanged, `null` = back to the label
#[derive(Deserialize)]
struct Change {
    #[serde(default, deserialize_with = "present")]
    name: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    url: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    color: Option<Option<u8>>,
    #[serde(default, deserialize_with = "present")]
    hidden: Option<Option<bool>>,
}

fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(from: D) -> Result<Option<Option<T>>, D::Error> {
    Option::deserialize(from).map(Some)
}

async fn change(State(app): Shared, Path(key): Path<String>, Json(change): Json<Change>) -> Answer<Response> {
    let refuse = |why| Err(Failure(StatusCode::BAD_REQUEST, why));
    let text = |given: Option<String>| given.map(|text| text.trim().to_string()).filter(|text| !text.is_empty());
    let name = change.name.map(text);
    if name.as_ref().and_then(Option::as_deref).is_some_and(|name| name.chars().count() > MAX_NAME) {
        return refuse("that name is too long. 80 characters is the most.");
    }
    let url = change.url.map(text);
    if url.as_ref().and_then(Option::as_deref).is_some_and(|url| valid_url(url).is_none()) {
        return refuse("that's not a web address. it starts with http:// or https://.");
    }
    let color = change.color;
    if color.flatten().is_some_and(|color| color >= COLORS) {
        return refuse("there is no such colour.");
    }
    let hidden = change.hidden;
    let check = app
        .handle
        .update(&key, move |settings| {
            if let Some(name) = name {
                settings.name = name;
            }
            if let Some(url) = url {
                settings.url = url;
            }
            if let Some(color) = color {
                settings.color = color;
            }
            if let Some(hidden) = hidden {
                settings.hidden = hidden;
            }
        })
        .await?;
    Ok(Json(json!({"check": check})).into_response())
}

async fn dismiss(State(app): Shared, Path(key): Path<String>) -> StatusCode {
    app.handle.dismiss(&key).await;
    StatusCode::NO_CONTENT
}

async fn elsewhere(State(app): Shared) -> Json<Vec<Elsewhere>> {
    Json(app.handle.elsewhere().await)
}

async fn notifications(State(app): Shared) -> Answer<Json<notify::PublicConfig>> {
    let config = app.handle.with_store(notify::load).await?;
    Ok(Json(config.public()))
}

async fn save_notifications(
    State(app): Shared,
    Json(update): Json<NotifyUpdate>,
) -> Answer<Json<notify::PublicConfig>> {
    match app.handle.with_store(move |store| notify::save(store, update)).await? {
        Ok(public) => Ok(Json(public)),
        Err(why) => Err(Failure(StatusCode::BAD_REQUEST, why)),
    }
}

#[derive(Default, Deserialize)]
struct TestRequest {
    channel: Option<Channel>,
}

async fn test_notifications(State(app): Shared, body: Option<Json<TestRequest>>) -> Answer<Response> {
    let channel = body.and_then(|Json(req)| req.channel);
    match app.handle.test_notifications(channel).await? {
        Ok(results) => Ok(Json(json!({"results": results})).into_response()),
        Err(why) => Err(Failure(StatusCode::BAD_REQUEST, why)),
    }
}

#[derive(Embed)]
#[folder = "web/dist/"]
struct Page;

/// spa fallback
async fn page(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let (path, file) = match Page::get(path) {
        Some(file) => (path, file),
        None => match Page::get("index.html") {
            Some(file) => ("index.html", file),
            None => {
                let text = "the page is not built. run npm install and npm run build in web/.";
                return (StatusCode::NOT_FOUND, [(header::CACHE_CONTROL, "no-cache")], text).into_response();
            }
        },
    };
    let kind = match path.rsplit('.').next() {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript",
        Some("css") => "text/css",
        Some("svg") => "image/svg+xml",
        Some("woff2") => "font/woff2",
        Some("png") => "image/png",
        _ => "application/octet-stream",
    };
    // vite adds a content hash
    let keep = if path.starts_with("assets/") { "public, max-age=31536000, immutable" } else { "no-cache" };
    ([(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, keep)], file.data).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visitors() {
        let visitor_of = |peer: &str, chains: &[&'static str]| {
            let mut headers = HeaderMap::new();
            for chain in chains {
                headers.append("X-Forwarded-For", HeaderValue::from_static(chain));
            }
            visitor(peer.parse().unwrap(), &headers).to_string()
        };
        // proxy on this machine or in a docker network
        for peer in ["127.0.0.1", "172.18.0.4", "::ffff:172.18.0.4", "::1", "fd00::4"] {
            assert_eq!(visitor_of(peer, &["10.9.9.9, 203.0.113.9"]), "203.0.113.9", "{peer}");
        }
        assert_eq!(visitor_of("172.18.0.4", &["10.9.9.9", "203.0.113.9"]), "203.0.113.9");
        // outside visitors can send whatever they want here
        assert_eq!(visitor_of("198.51.100.7", &["203.0.113.9"]), "198.51.100.7");
        assert_eq!(visitor_of("172.18.0.4", &[]), "172.18.0.4");
        assert_eq!(visitor_of("172.18.0.4", &["203.0.113.9, nonsense"]), "172.18.0.4");
        // same /64
        assert_eq!(visitor_of("172.18.0.4", &["2001:db8:1:2:3:4:5:6"]), "2001:db8:1:2::");
        assert_eq!(visitor_of("::ffff:198.51.100.7", &[]), "198.51.100.7");
    }
}
