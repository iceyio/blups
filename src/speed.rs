use std::time::Duration;

use reqwest::redirect::Policy;
use reqwest::{Client, Url};
use tokio::time::Instant;

use crate::model::Check;
use crate::now;

const GIVE_UP: Duration = Duration::from_secs(10);

pub fn client() -> reqwest::Result<Client> {
    Client::builder()
        .user_agent("blups")
        .redirect(Policy::limited(5))
        .timeout(GIVE_UP)
        // new connection every time, reused ones look too fast
        .pool_max_idle_per_host(0)
        .build()
}

pub fn valid_url(text: &str) -> Option<Url> {
    Url::parse(text.trim()).ok().filter(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
}

pub async fn check(client: &Client, url: &str, guessed: bool) -> Check {
    let (at, began) = (now(), Instant::now());
    let status = match valid_url(url) {
        Some(url) => client.get(url).send().await.ok().map(|response| response.status().as_u16()),
        None => None,
    };
    let ms = status.filter(|&code| code < 500).map(|_| began.elapsed().as_millis() as u32);
    Check { at, ms, status, guessed }
}
