use serde::{Deserialize, Serialize};

use crate::Ms;
use crate::docker::LogLine;

/// averages, `ms` is the median
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Minute {
    pub at: Ms,
    pub mem: u64,
    pub cpu: f32,
    pub ms: Option<u32>,
    pub slow: bool,
}

/// `None` = use the label
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    pub name: Option<String>,
    pub url: Option<String>,
    pub color: Option<u8>,
    pub hidden: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Crash,
    NotAnswering,
    Slow,
    RamJump,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Incident {
    pub id: i64,
    pub project: String,
    pub kind: Kind,
    pub start: Ms,
    pub end: Option<Ms>,
    pub count: u32,
    pub container: Option<String>,
    pub exit_code: Option<i64>,
    pub oom: bool,
    /// only `mark_read` changes this
    pub read: bool,
    pub before: Vec<Minute>,
    pub lines: Vec<LogLine>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Usual {
    pub ms: Option<u32>,
    pub checks: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Check {
    pub at: Ms,
    pub ms: Option<u32>,
    pub status: Option<u16>,
    pub guessed: bool,
}
