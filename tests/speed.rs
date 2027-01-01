use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Redirect;
use axum::routing::get;
use blups::speed::{check, client, valid_url};
use tokio::time::Instant;

type Agents = Arc<Mutex<Vec<String>>>;

async fn site() -> (String, Agents) {
    let agents = Agents::default();
    let app = Router::new()
        .route(
            "/slow",
            get(async |State(agents): State<Agents>, headers: HeaderMap| {
                agents.lock().unwrap().push(headers["user-agent"].to_str().unwrap().into());
                tokio::time::sleep(Duration::from_millis(150)).await;
                Body::from_stream(futures_util::stream::pending::<Result<Bytes, std::io::Error>>())
            }),
        )
        .route("/never", get(async || tokio::time::sleep(Duration::from_secs(3600)).await))
        .route("/hop/{left}", get(async |Path(left): Path<u32>| Redirect::to(&format!("/hop/{}", left - 1))))
        .route("/hop/0", get(async || "arrived"))
        .route("/bad", get(async || axum::http::StatusCode::BAD_GATEWAY))
        .with_state(agents.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await });
    (base, agents)
}

#[tokio::test]
async fn times_until_the_headers() {
    let (base, agents) = site().await;
    let found = check(&client().unwrap(), &format!("{base}/slow"), true).await;
    assert!((150..1000).contains(&found.ms.unwrap()), "{found:?}");
    assert_eq!((found.status, found.guessed), (Some(200), true));
    assert_eq!(*agents.lock().unwrap(), ["blups"]);
}

#[tokio::test]
async fn follows_five_redirects() {
    let (base, _) = site().await;
    let client = client().unwrap();
    let five = check(&client, &format!("{base}/hop/5"), false).await;
    assert_eq!((five.status, five.ms.is_some()), (Some(200), true));
    let six = check(&client, &format!("{base}/hop/6"), false).await;
    assert_eq!((six.status, six.ms), (None, None));
    let missing = check(&client, &format!("{base}/missing"), false).await;
    assert_eq!((missing.status, missing.ms.is_some()), (Some(404), true));
    let bad = check(&client, &format!("{base}/bad"), false).await;
    assert_eq!((bad.status, bad.ms), (Some(502), None));
}

#[tokio::test(start_paused = true)]
async fn gives_up_after_ten_seconds() {
    let (base, _) = site().await;
    let began = Instant::now();
    let found = check(&client().unwrap(), &format!("{base}/never"), false).await;
    assert_eq!((found.status, found.ms), (None, None));
    assert!((10..11).contains(&began.elapsed().as_secs()), "{:?}", began.elapsed());
}

#[tokio::test]
async fn nobody_there_is_no_answer() {
    let client = client().unwrap();
    for url in ["http://127.0.0.1:1/", "not a url", "ftp://127.0.0.1/"] {
        assert_eq!(check(&client, url, false).await.ms, None, "{url}");
    }
}

#[test]
fn urls_have_to_be_http() {
    for (text, expected) in [
        ("https://a.com/x?y=1", Some("https://a.com/x?y=1")),
        (" http://web:3000 ", Some("http://web:3000/")),
        ("ftp://a.com", None),
        ("file:///etc/passwd", None),
        ("javascript:alert(1)", None),
        ("a.com", None),
        ("http://", None),
        ("", None),
    ] {
        assert_eq!(valid_url(text).as_ref().map(|url| url.as_str()), expected, "{text}");
    }
}
