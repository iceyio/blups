//! only the fields we need. env vars and command lines are dropped while parsing
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::Ms;

#[derive(Clone, Debug, PartialEq)]
pub struct Container {
    pub id: String,
    pub name: String,
    pub labels: BTreeMap<String, String>,
    pub state: RunState,
    /// only set after it exited
    pub exit_code: Option<i64>,
    pub oom: bool,
    pub health: Health,
    pub mem_limit: Option<u64>,
    pub tty: bool,
    /// `docker run -i`
    pub attach_stdin: bool,
    pub auto_remove: bool,
    pub stop_signal: Option<String>,
    pub log_driver: String,
    pub created: Ms,
    pub started: Option<Ms>,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RunState {
    Running,
    Paused,
    Restarting,
    Exited,
    Created,
    /// also `removing` and whatever docker adds later
    #[serde(other)]
    Dead,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Health {
    Starting,
    Healthy,
    Unhealthy,
    #[default]
    #[serde(other)]
    None,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DockerEvent {
    pub at: Ms,
    pub id: String,
    pub action: Action,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Create,
    Start,
    Die { exit_code: i64 },
    Kill { signal: String },
    Oom,
    Stop,
    Destroy,
    Pause,
    Unpause,
    Rename,
    Update,
    Health(Health),
    Other,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct RawStats {
    pub cpu_stats: CpuStats,
    pub memory_stats: MemoryStats,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct CpuStats {
    pub cpu_usage: CpuUsage,
    pub system_cpu_usage: u64,
    pub online_cpus: u32,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct CpuUsage {
    pub total_usage: u64,
}

/// empty if memory accounting is off or the container isn't running
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct MemoryStats {
    pub usage: Option<u64>,
    pub stats: MemoryDetail,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct MemoryDetail {
    /// cgroup v2
    pub inactive_file: Option<u64>,
    /// cgroup v1
    pub cache: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
pub(super) struct Listed {
    pub id: String,
    #[serde(default)]
    pub names: Vec<String>,
    pub state: String,
    pub status: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
pub(super) struct Inspected {
    id: String,
    name: String,
    created: String,
    state: InspectedState,
    host_config: HostConfig,
    config: InspectedConfig,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct InspectedState {
    status: RunState,
    #[serde(rename = "OOMKilled", default)]
    oom_killed: bool,
    #[serde(default)]
    exit_code: i64,
    #[serde(default)]
    started_at: String,
    health: Option<InspectedHealth>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct InspectedHealth {
    status: Health,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct HostConfig {
    #[serde(default)]
    memory: u64,
    #[serde(default)]
    auto_remove: bool,
    log_config: LogConfig,
}

#[derive(Deserialize)]
struct LogConfig {
    #[serde(rename = "Type")]
    driver: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct InspectedConfig {
    #[serde(default)]
    tty: bool,
    #[serde(default)]
    attach_stdin: bool,
    stop_signal: Option<String>,
    labels: Option<BTreeMap<String, String>>,
}

impl From<Inspected> for Container {
    fn from(raw: Inspected) -> Self {
        let state = raw.state.status;
        let ended = matches!(state, RunState::Exited | RunState::Dead | RunState::Restarting);
        Self {
            id: raw.id,
            name: raw.name.trim_start_matches('/').to_string(),
            labels: raw.config.labels.unwrap_or_default(),
            state,
            exit_code: ended.then_some(raw.state.exit_code),
            oom: raw.state.oom_killed,
            health: raw.state.health.map_or(Health::None, |h| h.status),
            mem_limit: (raw.host_config.memory > 0).then_some(raw.host_config.memory),
            tty: raw.config.tty,
            attach_stdin: raw.config.attach_stdin,
            auto_remove: raw.host_config.auto_remove,
            stop_signal: raw.config.stop_signal,
            log_driver: raw.host_config.log_config.driver,
            created: time(&raw.created).unwrap_or(0),
            started: time(&raw.state.started_at),
        }
    }
}

/// docker uses year 1 for "never"
fn time(text: &str) -> Option<Ms> {
    text.parse::<jiff::Timestamp>().ok().map(|t| t.as_millisecond()).filter(|ms| *ms > 0)
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawEvent {
    action: String,
    actor: Actor,
    #[serde(rename = "timeNano")]
    time_nano: i64,
}

#[derive(Deserialize)]
struct Actor {
    #[serde(rename = "ID")]
    id: String,
    #[serde(rename = "Attributes", default)]
    attributes: Attributes,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Attributes {
    #[serde(rename = "exitCode")]
    exit_code: String,
    signal: String,
}

impl DockerEvent {
    pub fn parse(line: &[u8]) -> serde_json::Result<Self> {
        let raw: RawEvent = serde_json::from_slice(line)?;
        let action = match raw.action.as_str() {
            "create" => Action::Create,
            "start" => Action::Start,
            "die" => Action::Die { exit_code: raw.actor.attributes.exit_code.parse().unwrap_or(-1) },
            "kill" => Action::Kill { signal: raw.actor.attributes.signal },
            "oom" => Action::Oom,
            "stop" => Action::Stop,
            "destroy" => Action::Destroy,
            "pause" => Action::Pause,
            "unpause" => Action::Unpause,
            "rename" => Action::Rename,
            "update" => Action::Update,
            "health_status: starting" => Action::Health(Health::Starting),
            "health_status: healthy" => Action::Health(Health::Healthy),
            "health_status: unhealthy" => Action::Health(Health::Unhealthy),
            _ => Action::Other,
        };
        Ok(Self { at: raw.time_nano / 1_000_000, id: raw.actor.id, action })
    }
}
