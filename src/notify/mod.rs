pub mod smtp;

use std::time::Duration;

use futures_util::future::join_all;
use reqwest::header::RETRY_AFTER;
use reqwest::{Client, StatusCode};
use serde::{Deserialize, Deserializer, Serialize};

use self::smtp::{Security, SmtpConfig};
use crate::model::Kind;
use crate::speed::valid_url;
use crate::store::{Store, StoreError};
use crate::world::{Notice, NoticeState, NoticeSubject};

const TELEGRAM_API: &str = "https://api.telegram.org";
/// used if the server doesn't say
const RETRY_WAITS: [Duration; 3] = [Duration::from_secs(2), Duration::from_secs(10), Duration::from_secs(60)];
const LONGEST_WAIT: Duration = Duration::from_secs(60);

const K_RECOVERIES: &str = "notify.recoveries";
const K_DISCORD_ENABLED: &str = "notify.discord.enabled";
const K_DISCORD_URL: &str = "notify.discord.webhook_url";
const K_TELEGRAM_ENABLED: &str = "notify.telegram.enabled";
const K_TELEGRAM_TOKEN: &str = "notify.telegram.bot_token";
const K_TELEGRAM_CHAT: &str = "notify.telegram.chat_id";
const K_EMAIL_ENABLED: &str = "notify.email.enabled";
const K_EMAIL_HOST: &str = "notify.email.host";
const K_EMAIL_PORT: &str = "notify.email.port";
const K_EMAIL_SECURITY: &str = "notify.email.security";
const K_EMAIL_USER: &str = "notify.email.username";
const K_EMAIL_PASS: &str = "notify.email.password";
const K_EMAIL_FROM: &str = "notify.email.from";
const K_EMAIL_TO: &str = "notify.email.to";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    Discord,
    Telegram,
    Email,
}

impl Channel {
    pub const ALL: [Self; 3] = [Self::Discord, Self::Telegram, Self::Email];

    pub fn name(self) -> &'static str {
        match self {
            Self::Discord => "discord",
            Self::Telegram => "telegram",
            Self::Email => "email",
        }
    }
}

#[derive(Debug)]
pub struct SendError {
    pub why: String,
    /// try again
    pub temporary: bool,
    /// from the server
    pub wait: Option<Duration>,
}

impl SendError {
    fn refused(why: &str) -> Self {
        Self { why: why.into(), temporary: false, wait: None }
    }
}

impl From<String> for SendError {
    fn from(why: String) -> Self {
        Self { why, temporary: true, wait: None }
    }
}

#[derive(Clone, Debug)]
pub struct NotifyConfig {
    pub recoveries: bool,
    pub discord_enabled: bool,
    pub discord_webhook_url: Option<String>,
    pub telegram_enabled: bool,
    pub telegram_bot_token: Option<String>,
    pub telegram_chat_id: String,
    pub email_enabled: bool,
    pub email_host: String,
    pub email_port: u16,
    pub email_security: Security,
    pub email_username: String,
    pub email_password: Option<String>,
    pub email_from: String,
    pub email_to: String,
}

impl Default for NotifyConfig {
    fn default() -> Self {
        Self {
            recoveries: true,
            discord_enabled: false,
            discord_webhook_url: None,
            telegram_enabled: false,
            telegram_bot_token: None,
            telegram_chat_id: String::new(),
            email_enabled: false,
            email_host: String::new(),
            email_port: 587,
            email_security: Security::StartTls,
            email_username: String::new(),
            email_password: None,
            email_from: String::new(),
            email_to: String::new(),
        }
    }
}

impl NotifyConfig {
    fn enabled(&self, channel: Channel) -> bool {
        match channel {
            Channel::Discord => self.discord_enabled,
            Channel::Telegram => self.telegram_enabled,
            Channel::Email => self.email_enabled,
        }
    }

    pub fn public(&self) -> PublicConfig {
        PublicConfig {
            recoveries: self.recoveries,
            discord: PublicDiscord {
                enabled: self.discord_enabled,
                has_webhook_url: self.discord_webhook_url.is_some(),
            },
            telegram: PublicTelegram {
                enabled: self.telegram_enabled,
                has_bot_token: self.telegram_bot_token.is_some(),
                chat_id: self.telegram_chat_id.clone(),
            },
            email: PublicEmail {
                enabled: self.email_enabled,
                host: self.email_host.clone(),
                port: self.email_port,
                security: self.email_security,
                username: self.email_username.clone(),
                has_password: self.email_password.is_some(),
                from: self.email_from.clone(),
                to: self.email_to.clone(),
            },
        }
    }

    fn smtp(&self) -> SmtpConfig {
        SmtpConfig {
            host: self.email_host.clone(),
            port: self.email_port,
            security: self.email_security,
            username: (!self.email_username.is_empty()).then(|| self.email_username.clone()),
            password: self.email_password.clone(),
            from: self.email_from.clone(),
            to: self.email_to.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicConfig {
    pub recoveries: bool,
    pub discord: PublicDiscord,
    pub telegram: PublicTelegram,
    pub email: PublicEmail,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicDiscord {
    pub enabled: bool,
    pub has_webhook_url: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicTelegram {
    pub enabled: bool,
    pub has_bot_token: bool,
    pub chat_id: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicEmail {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub security: Security,
    pub username: String,
    pub has_password: bool,
    pub from: String,
    pub to: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotifyUpdate {
    pub recoveries: Option<bool>,
    pub discord: Option<DiscordUpdate>,
    pub telegram: Option<TelegramUpdate>,
    pub email: Option<EmailUpdate>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscordUpdate {
    pub enabled: Option<bool>,
    #[serde(default, deserialize_with = "present")]
    pub webhook_url: Option<Option<String>>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TelegramUpdate {
    pub enabled: Option<bool>,
    #[serde(default, deserialize_with = "present")]
    pub bot_token: Option<Option<String>>,
    pub chat_id: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmailUpdate {
    pub enabled: Option<bool>,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub security: Option<Security>,
    pub username: Option<String>,
    #[serde(default, deserialize_with = "present")]
    pub password: Option<Option<String>>,
    pub from: Option<String>,
    pub to: Option<String>,
}

/// missing vs `null`
pub(crate) fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(from: D) -> Result<Option<Option<T>>, D::Error> {
    Option::deserialize(from).map(Some)
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TestResult {
    pub channel: Channel,
    pub ok: bool,
    pub error: Option<String>,
}

pub fn load(store: &Store) -> Result<NotifyConfig, StoreError> {
    let get = |key| store.secret(key);
    let non_empty = |key| Ok::<_, StoreError>(get(key)?.filter(|v| !v.is_empty()));
    let bool_or = |key, default| {
        Ok::<_, StoreError>(match get(key)?.as_deref() {
            Some("true") => true,
            Some("false") => false,
            _ => default,
        })
    };
    let port = get(K_EMAIL_PORT)?.and_then(|v| v.parse::<u16>().ok()).filter(|p| *p > 0).unwrap_or(587);
    let security = get(K_EMAIL_SECURITY)?.as_deref().map(Security::parse).unwrap_or_default();
    Ok(NotifyConfig {
        recoveries: bool_or(K_RECOVERIES, true)?,
        discord_enabled: bool_or(K_DISCORD_ENABLED, false)?,
        discord_webhook_url: non_empty(K_DISCORD_URL)?,
        telegram_enabled: bool_or(K_TELEGRAM_ENABLED, false)?,
        telegram_bot_token: non_empty(K_TELEGRAM_TOKEN)?,
        telegram_chat_id: get(K_TELEGRAM_CHAT)?.unwrap_or_default(),
        email_enabled: bool_or(K_EMAIL_ENABLED, false)?,
        email_host: get(K_EMAIL_HOST)?.unwrap_or_default(),
        email_port: port,
        email_security: security,
        email_username: get(K_EMAIL_USER)?.unwrap_or_default(),
        email_password: non_empty(K_EMAIL_PASS)?,
        email_from: get(K_EMAIL_FROM)?.unwrap_or_default(),
        email_to: get(K_EMAIL_TO)?.unwrap_or_default(),
    })
}

pub fn save(store: &Store, update: NotifyUpdate) -> Result<Result<PublicConfig, &'static str>, StoreError> {
    let mut cfg = load(store)?;
    if let Some(recoveries) = update.recoveries {
        cfg.recoveries = recoveries;
    }
    if let Some(discord) = update.discord {
        if let Some(enabled) = discord.enabled {
            cfg.discord_enabled = enabled;
        }
        if let Some(url) = discord.webhook_url {
            cfg.discord_webhook_url = clean_secret(url);
        }
    }
    if let Some(telegram) = update.telegram {
        if let Some(enabled) = telegram.enabled {
            cfg.telegram_enabled = enabled;
        }
        if let Some(token) = telegram.bot_token {
            cfg.telegram_bot_token = clean_secret(token);
        }
        if let Some(chat_id) = telegram.chat_id {
            cfg.telegram_chat_id = chat_id.trim().to_string();
        }
    }
    if let Some(email) = update.email {
        let server = (cfg.email_host.clone(), cfg.email_port, cfg.email_security);
        let keeps_password = email.password.is_none() && cfg.email_password.is_some();
        if let Some(enabled) = email.enabled {
            cfg.email_enabled = enabled;
        }
        if let Some(host) = email.host {
            cfg.email_host = host.trim().to_string();
        }
        if let Some(port) = email.port {
            cfg.email_port = port;
        }
        if let Some(security) = email.security {
            cfg.email_security = security;
        }
        if let Some(username) = email.username {
            cfg.email_username = username.trim().to_string();
        }
        if let Some(password) = email.password {
            cfg.email_password = clean_secret(password);
        }
        if let Some(from) = email.from {
            cfg.email_from = from.trim().to_string();
        }
        if let Some(to) = email.to {
            cfg.email_to = to.trim().to_string();
        }
        // don't leak it to a new server
        if keeps_password && server != (cfg.email_host.clone(), cfg.email_port, cfg.email_security) {
            return Ok(Err("enter the smtp password again."));
        }
    }

    if let Err(why) = validate(&cfg) {
        return Ok(Err(why));
    }

    let port = cfg.email_port.to_string();
    fn opt(s: &str) -> Option<&str> {
        (!s.is_empty()).then_some(s)
    }
    let pairs = [
        (K_RECOVERIES, Some(if cfg.recoveries { "true" } else { "false" })),
        (K_DISCORD_ENABLED, Some(if cfg.discord_enabled { "true" } else { "false" })),
        (K_DISCORD_URL, cfg.discord_webhook_url.as_deref()),
        (K_TELEGRAM_ENABLED, Some(if cfg.telegram_enabled { "true" } else { "false" })),
        (K_TELEGRAM_TOKEN, cfg.telegram_bot_token.as_deref()),
        (K_TELEGRAM_CHAT, opt(&cfg.telegram_chat_id)),
        (K_EMAIL_ENABLED, Some(if cfg.email_enabled { "true" } else { "false" })),
        (K_EMAIL_HOST, opt(&cfg.email_host)),
        (K_EMAIL_PORT, Some(port.as_str())),
        (K_EMAIL_SECURITY, Some(cfg.email_security.as_str())),
        (K_EMAIL_USER, opt(&cfg.email_username)),
        (K_EMAIL_PASS, cfg.email_password.as_deref()),
        (K_EMAIL_FROM, opt(&cfg.email_from)),
        (K_EMAIL_TO, opt(&cfg.email_to)),
    ];
    store.set_secrets(&pairs)?;
    Ok(Ok(cfg.public()))
}

fn clean_secret(raw: Option<String>) -> Option<String> {
    raw.map(|text| text.trim().to_string()).filter(|text| !text.is_empty())
}

fn has_ctrl(text: &str) -> bool {
    text.bytes().any(|b| matches!(b, b'\r' | b'\n' | b'\0'))
}

fn has_ws_or_ctrl(text: &str) -> bool {
    text.chars().any(|c| c.is_whitespace() || c == '\0')
}

fn valid_addr(text: &str) -> bool {
    !text.is_empty() && !has_ws_or_ctrl(text) && !text.contains(['<', '>']) && text.contains('@')
}

fn validate(cfg: &NotifyConfig) -> Result<(), &'static str> {
    if cfg.discord_webhook_url.as_ref().is_some_and(|url| has_ctrl(url) || valid_url(url).is_none()) {
        return Err("that's not a web address. it starts with http:// or https://.");
    }
    if cfg.discord_enabled && cfg.discord_webhook_url.is_none() {
        return Err("enter a discord webhook url.");
    }

    if cfg.telegram_bot_token.as_ref().is_some_and(|token| has_ws_or_ctrl(token) || !token.contains(':')) {
        return Err("that's not a valid telegram bot token.");
    }
    if !cfg.telegram_chat_id.is_empty() && has_ws_or_ctrl(&cfg.telegram_chat_id) {
        return Err("that's not a valid telegram chat id.");
    }
    if cfg.telegram_enabled && (cfg.telegram_bot_token.is_none() || cfg.telegram_chat_id.is_empty()) {
        return Err("enter a telegram bot token and chat id.");
    }

    if !cfg.email_host.is_empty() && has_ws_or_ctrl(&cfg.email_host) {
        return Err("that's not a valid smtp host.");
    }
    if cfg.email_port == 0 {
        return Err("smtp port must be between 1 and 65535.");
    }
    if has_ctrl(&cfg.email_username) {
        return Err("invalid character in smtp username.");
    }
    if let Some(pass) = &cfg.email_password {
        if has_ctrl(pass) {
            return Err("invalid character in smtp password.");
        }
        if cfg.email_username.is_empty() {
            return Err("enter an smtp username with the password.");
        }
    }
    if !cfg.email_from.is_empty() && !valid_addr(&cfg.email_from) {
        return Err("that's not a valid from email address.");
    }
    if !cfg.email_to.is_empty() && !valid_addr(&cfg.email_to) {
        return Err("that's not a valid to email address.");
    }
    if cfg.email_enabled && (cfg.email_host.is_empty() || cfg.email_from.is_empty() || cfg.email_to.is_empty()) {
        return Err("enter smtp host, from address, and to address.");
    }
    Ok(())
}

/// strips project prefix and trailing `-1` / `_1`, matching `web/src/lib/words.ts`
fn short_container(container: &str, key: &str) -> String {
    let prefix_dash = format!("{key}-");
    let prefix_under = format!("{key}_");
    let rest = container.strip_prefix(&prefix_dash).or_else(|| container.strip_prefix(&prefix_under));
    let Some(rest) = rest else { return container.to_string() };
    if rest.bytes().all(|b| b.is_ascii_digit()) {
        return container.to_string();
    }
    rest.strip_suffix("-1").or_else(|| rest.strip_suffix("_1")).unwrap_or(rest).to_string()
}

fn fmt_bytes(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.1} GB", bytes as f64 / 1_000_000_000.0)
    } else if bytes >= 1_000_000 {
        format!("{} MB", (bytes as f64 / 1_000_000.0).round() as u64)
    } else {
        format!("{} KB", (bytes as f64 / 1_000.0).round() as u64)
    }
}

pub fn format_notice(notice: &Notice) -> (String, String) {
    let tag = match notice.state {
        NoticeState::Alert => "alert",
        NoticeState::Recovered => "recovered",
    };
    match &notice.subject {
        NoticeSubject::Incident { project_key, project_name, kind, container, exit_code, oom } => {
            let service = container.as_deref().map(|c| short_container(c, project_key));
            let text = match (notice.state, kind) {
                (NoticeState::Alert, Kind::Crash) => {
                    let who = service.as_deref().unwrap_or(project_name);
                    if *oom {
                        format!("{project_name}: {who} ran out of memory.")
                    } else if let Some(code) = exit_code {
                        format!("{project_name}: {who} exited with code {code}.")
                    } else {
                        format!("{project_name}: {who} crashed.")
                    }
                }
                (NoticeState::Recovered, Kind::Crash) => {
                    let who = service.as_deref().unwrap_or(project_name);
                    format!("{project_name}: {who} is running again.")
                }
                (NoticeState::Alert, Kind::NotAnswering) => format!("{project_name} is not responding."),
                (NoticeState::Recovered, Kind::NotAnswering) => format!("{project_name} is responding again."),
                (NoticeState::Alert, Kind::Slow) => format!("{project_name} is responding slowly."),
                (NoticeState::Recovered, Kind::Slow) => format!("{project_name} response time is normal."),
                (NoticeState::Alert, Kind::RamJump) => format!("{project_name} is using more ram than usual."),
                (NoticeState::Recovered, Kind::RamJump) => format!("{project_name} ram use is back to normal."),
            };
            let subject = format!("[blups] {tag}: {project_name}");
            (subject, text)
        }
        NoticeSubject::HostDisk { disk_pct } => match notice.state {
            NoticeState::Alert => {
                ("[blups] alert: low disk space".into(), format!("low disk space. {disk_pct}% used."))
            }
            NoticeState::Recovered => {
                ("[blups] recovered: disk space".into(), format!("disk space recovered. {disk_pct}% used."))
            }
        },
        NoticeSubject::HostMemory { available, total, top_project } => match notice.state {
            NoticeState::Alert => {
                let extra = top_project.as_deref().map(|n| format!(" {n} is using the most ram.")).unwrap_or_default();
                let body = format!("low memory. {} of {} free.{extra}", fmt_bytes(*available), fmt_bytes(*total));
                ("[blups] alert: low memory".into(), body)
            }
            NoticeState::Recovered => {
                let body = format!("memory recovered. {} of {} free.", fmt_bytes(*available), fmt_bytes(*total));
                ("[blups] recovered: memory".into(), body)
            }
        },
    }
}

async fn post(client: &Client, channel: Channel, url: &str, payload: serde_json::Value) -> Result<(), SendError> {
    let name = channel.name();
    let request = client.post(url).header("content-type", "application/json").body(payload.to_string());
    // url has the secret
    let resp = request.send().await.map_err(|e| format!("{name} request failed: {}", e.without_url()))?;
    let status = resp.status();
    if status.is_success() {
        return Ok(());
    }
    let limited = status == StatusCode::TOO_MANY_REQUESTS;
    let mut seconds = resp.headers().get(RETRY_AFTER).and_then(|v| v.to_str().ok()?.parse::<f64>().ok());
    if limited && seconds.is_none() {
        // telegram puts it in the body
        let body = resp.bytes().await.unwrap_or_default();
        let said: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
        seconds = said["parameters"]["retry_after"].as_f64();
    }
    Err(SendError {
        why: format!("{name} returned {}.", status.as_u16()),
        temporary: limited || status.is_server_error(),
        wait: seconds.and_then(|s| Duration::try_from_secs_f64(s).ok()),
    })
}

async fn send_discord(client: &Client, webhook_url: &str, subject: &str, body: &str) -> Result<(), SendError> {
    let payload = serde_json::json!({ "content": format!("**{subject}**\n{body}") });
    post(client, Channel::Discord, webhook_url, payload).await
}

async fn send_telegram(
    client: &Client,
    api_base: &str,
    token: &str,
    chat_id: &str,
    subject: &str,
    body: &str,
) -> Result<(), SendError> {
    let payload = serde_json::json!({
        "chat_id": chat_id,
        "text": format!("{subject}\n{body}"),
        "disable_web_page_preview": true,
    });
    post(client, Channel::Telegram, &format!("{api_base}/bot{token}/sendMessage"), payload).await
}

async fn send(
    client: &Client,
    config: &NotifyConfig,
    channel: Channel,
    subject: &str,
    body: &str,
) -> Result<(), SendError> {
    match channel {
        Channel::Discord => {
            let Some(url) = &config.discord_webhook_url else {
                return Err(SendError::refused("missing discord webhook url."));
            };
            send_discord(client, url, subject, body).await
        }
        Channel::Telegram => {
            let Some(token) = &config.telegram_bot_token else {
                return Err(SendError::refused("missing telegram bot token."));
            };
            send_telegram(client, TELEGRAM_API, token, &config.telegram_chat_id, subject, body).await
        }
        Channel::Email => smtp::send(&config.smtp(), subject, body).await,
    }
}

pub async fn deliver(client: &Client, config: &NotifyConfig, channel: Channel, notice: &Notice) {
    if !config.enabled(channel) || (notice.state == NoticeState::Recovered && !config.recoveries) {
        return;
    }
    let (subject, body) = format_notice(notice);
    let mut waits = RETRY_WAITS.into_iter();
    while let Err(error) = send(client, config, channel, &subject, &body).await {
        let Some(wait) = waits.next().filter(|_| error.temporary) else {
            eprintln!("blups: notify {}: {}", channel.name(), error.why);
            return;
        };
        tokio::time::sleep(error.wait.unwrap_or(wait).min(LONGEST_WAIT)).await;
    }
}

pub async fn send_test(client: &Client, config: &NotifyConfig) -> Result<Vec<TestResult>, &'static str> {
    let enabled: Vec<Channel> = Channel::ALL.into_iter().filter(|channel| config.enabled(*channel)).collect();
    if enabled.is_empty() {
        return Err("turn on a notification channel first.");
    }
    let body = "blups test alert. notifications are working.";
    let sends = enabled.into_iter().map(async |channel| {
        let error = send(client, config, channel, "[blups] test alert", body).await.err().map(|error| error.why);
        TestResult { channel, ok: error.is_none(), error }
    });
    Ok(join_all(sends).await)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use axum::Router;
    use axum::body::Bytes;
    use axum::http::StatusCode;
    use axum::routing::post;
    use tokio::net::TcpListener;

    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        (dir, store)
    }

    #[test]
    fn config_hides_preserves_and_clears_secrets() {
        let (_dir, store) = store();
        let public = save(
            &store,
            NotifyUpdate {
                recoveries: Some(false),
                discord: Some(DiscordUpdate {
                    enabled: Some(true),
                    webhook_url: Some(Some("https://discord.com/api/webhooks/1/secret-token".into())),
                }),
                telegram: Some(TelegramUpdate {
                    enabled: Some(true),
                    bot_token: Some(Some("123456:ABC-secret".into())),
                    chat_id: Some("999".into()),
                }),
                email: Some(EmailUpdate {
                    enabled: Some(true),
                    host: Some("smtp.example.com".into()),
                    port: Some(465),
                    security: Some(Security::Tls),
                    username: Some("ops".into()),
                    password: Some(Some("mail-secret".into())),
                    from: Some("blups@example.com".into()),
                    to: Some("ops@example.com".into()),
                }),
            },
        )
        .unwrap()
        .unwrap();

        let json = serde_json::to_string(&public).unwrap();
        assert!(!json.contains("secret-token"));
        assert!(!json.contains("ABC-secret"));
        assert!(!json.contains("mail-secret"));
        assert!(public.discord.has_webhook_url);
        assert!(public.telegram.has_bot_token);
        assert!(public.email.has_password);
        assert!(!public.recoveries);

        // omitted secret stays intact
        let updated = save(
            &store,
            NotifyUpdate {
                telegram: Some(TelegramUpdate { chat_id: Some("888".into()), ..Default::default() }),
                ..Default::default()
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(updated.telegram.chat_id, "888");
        assert!(updated.telegram.has_bot_token);
        assert_eq!(load(&store).unwrap().telegram_bot_token.as_deref(), Some("123456:ABC-secret"));

        // explicit null clears secret
        let cleared = save(
            &store,
            NotifyUpdate {
                discord: Some(DiscordUpdate { enabled: Some(false), webhook_url: Some(None) }),
                ..Default::default()
            },
        )
        .unwrap()
        .unwrap();
        assert!(!cleared.discord.has_webhook_url);
    }

    #[test]
    fn validation_rejects_bad_inputs() {
        let (_dir, store) = store();
        let bad = [
            NotifyUpdate {
                discord: Some(DiscordUpdate { enabled: Some(true), ..Default::default() }),
                ..Default::default()
            },
            NotifyUpdate {
                discord: Some(DiscordUpdate { webhook_url: Some(Some("ftp://x".into())), ..Default::default() }),
                ..Default::default()
            },
            NotifyUpdate {
                telegram: Some(TelegramUpdate { bot_token: Some(Some("no-colon".into())), ..Default::default() }),
                ..Default::default()
            },
            NotifyUpdate {
                email: Some(EmailUpdate { password: Some(Some("pw".into())), ..Default::default() }),
                ..Default::default()
            },
            NotifyUpdate {
                email: Some(EmailUpdate { from: Some("not-an-email".into()), ..Default::default() }),
                ..Default::default()
            },
        ];
        for update in bad {
            assert!(save(&store, update).unwrap().is_err());
        }
    }

    #[test]
    fn a_saved_password_only_goes_to_the_server_it_was_entered_for() {
        let (_dir, store) = store();
        let set = |email| save(&store, NotifyUpdate { email: Some(email), ..Default::default() }).unwrap();
        let password = || Some(Some("mail-secret".to_string()));
        let host = |name: &str| Some(name.to_string());
        let first = EmailUpdate {
            host: host("smtp.example.com"),
            username: host("ops"),
            password: password(),
            ..Default::default()
        };
        set(first).unwrap();

        let moves = || {
            [
                EmailUpdate { host: host("smtp.example.org"), ..Default::default() },
                EmailUpdate { port: Some(2525), ..Default::default() },
                EmailUpdate { security: Some(Security::None), ..Default::default() },
            ]
        };
        for update in moves() {
            assert_eq!(set(update).unwrap_err(), "enter the smtp password again.");
        }
        assert_eq!(load(&store).unwrap().email_host, "smtp.example.com");

        // same server
        set(EmailUpdate { host: host("smtp.example.com"), to: host("ops@example.com"), ..Default::default() }).unwrap();
        for update in moves() {
            set(EmailUpdate { password: password(), ..update }).unwrap();
        }
        set(EmailUpdate { host: host("smtp.example.net"), password: Some(None), ..Default::default() }).unwrap();
        assert!(load(&store).unwrap().email_password.is_none());
    }

    #[test]
    fn formats_system_log_notices() {
        let notice = |state, subject| format_notice(&Notice { at: 0, state, subject });
        let crash = NoticeSubject::Incident {
            project_key: "gitea".into(),
            project_name: "gitea".into(),
            kind: Kind::Crash,
            container: Some("gitea-web-1".into()),
            exit_code: Some(137),
            oom: true,
        };
        assert_eq!(
            notice(NoticeState::Alert, crash.clone()),
            ("[blups] alert: gitea".into(), "gitea: web ran out of memory.".into())
        );
        assert_eq!(
            notice(NoticeState::Recovered, crash),
            ("[blups] recovered: gitea".into(), "gitea: web is running again.".into())
        );
        assert_eq!(
            notice(NoticeState::Alert, NoticeSubject::HostDisk { disk_pct: 92 }),
            ("[blups] alert: low disk space".into(), "low disk space. 92% used.".into())
        );
        assert_eq!(
            notice(
                NoticeState::Alert,
                NoticeSubject::HostMemory {
                    available: 300_000_000,
                    total: 4_000_000_000,
                    top_project: Some("discourse".into()),
                }
            ),
            (
                "[blups] alert: low memory".into(),
                "low memory. 300 MB of 4.0 GB free. discourse is using the most ram.".into()
            )
        );
    }

    #[tokio::test]
    async fn discord_and_telegram_delivery_and_error_redaction() {
        let seen = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
        let rec = seen.clone();
        let app = Router::new()
            .route(
                "/webhook/{id}",
                post({
                    let rec = rec.clone();
                    move |body: Bytes| {
                        let rec = rec.clone();
                        async move {
                            rec.lock().unwrap().push(("discord".into(), String::from_utf8_lossy(&body).into()));
                            StatusCode::NO_CONTENT
                        }
                    }
                }),
            )
            .route(
                "/bot{token}/sendMessage",
                post(move |body: Bytes| {
                    let rec = rec.clone();
                    async move {
                        rec.lock().unwrap().push(("telegram".into(), String::from_utf8_lossy(&body).into()));
                        StatusCode::OK
                    }
                }),
            )
            .route("/fail/{secret}", post(async || StatusCode::NOT_FOUND));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });

        let client = crate::speed::client().unwrap();
        send_discord(&client, &format!("{base}/webhook/secret-hook"), "subj", "body").await.unwrap();
        send_telegram(&client, &base, "123:super-secret-bot", "42", "subj", "body").await.unwrap();
        let recorded = seen.lock().unwrap().clone();
        assert_eq!(recorded.len(), 2);
        assert!(recorded[0].1.contains("subj") && recorded[0].1.contains("body"));
        assert!(recorded[1].1.contains("\"chat_id\":\"42\""));

        let err = send_discord(&client, &format!("{base}/fail/never-leak"), "s", "b").await.unwrap_err().why;
        assert!(!err.contains("never-leak"), "{err}");

        let err = send_telegram(&client, "http://127.0.0.1:1", "999:never-leak", "1", "s", "b").await.unwrap_err().why;
        assert!(!err.contains("never-leak"), "{err}");
    }

    #[tokio::test]
    async fn only_temporary_errors_are_tried_again() {
        let asked = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen = asked.clone();
        let answer = async move |axum::extract::Path(code): axum::extract::Path<u16>| {
            seen.lock().unwrap().push(code.to_string());
            (StatusCode::from_u16(code).unwrap(), [("Retry-After", "0")])
        };
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().route("/{code}", post(answer));
        tokio::spawn(async move { axum::serve(listener, app).await });

        let client = crate::speed::client().unwrap();
        for (code, state, recoveries, times) in [
            (204, NoticeState::Alert, false, 1),
            (404, NoticeState::Alert, true, 1),
            (429, NoticeState::Alert, true, 4),
            (503, NoticeState::Alert, true, 4),
            (204, NoticeState::Recovered, true, 1),
            (204, NoticeState::Recovered, false, 0),
        ] {
            let config = NotifyConfig {
                recoveries,
                discord_enabled: true,
                discord_webhook_url: Some(format!("{base}/{code}")),
                ..Default::default()
            };
            let notice = Notice { at: 0, state, subject: NoticeSubject::HostDisk { disk_pct: 92 } };
            for channel in Channel::ALL {
                deliver(&client, &config, channel, &notice).await;
            }
            assert_eq!(std::mem::take(&mut *asked.lock().unwrap()).len(), times, "{code} {state:?}");
        }
    }

    #[tokio::test]
    async fn telegram_says_how_long_to_wait_in_the_body() {
        let limited = async || (StatusCode::TOO_MANY_REQUESTS, r#"{"ok": false, "parameters": {"retry_after": 7}}"#);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().route("/{bot}/sendMessage", post(limited));
        tokio::spawn(async move { axum::serve(listener, app).await });
        let client = crate::speed::client().unwrap();
        let error = send_telegram(&client, &base, "1:x", "42", "s", "b").await.unwrap_err();
        assert_eq!((error.temporary, error.wait), (true, Some(Duration::from_secs(7))));
    }
}
