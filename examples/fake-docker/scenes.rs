use std::path::Path;

use blups::model::Minute;
use blups::store::Store;
use blups::{Ms, now};

use crate::docker::FakeContainer;

const MB: u64 = 1_000_000;
const MINUTE: Ms = 60_000;

pub struct Project {
    pub key: String,
    /// (service, share of the project's ram)
    services: Vec<(&'static str, f64)>,
    usual_mem: u64,
    mem: u64,
    usual_ms: u32,
    pub ms: u32,
}

pub struct Scene {
    pub projects: Vec<Project>,
    cpu: u64,
    no_memory: bool,
}

pub fn scene(name: &str) -> Option<Scene> {
    let project = |key: &str, services: &[(&'static str, f64)], mem: u64, ms: u32, usual_ms: u32| Project {
        key: key.into(),
        services: services.to_vec(),
        usual_mem: mem * MB,
        mem: mem * MB,
        usual_ms,
        ms,
    };
    let mut projects = vec![
        project("discourse", &[("app", 0.22), ("db", 0.38), ("sidekiq", 0.4)], 540, 92, 90),
        project("jellyfin", &[("jellyfin", 1.0)], 520, 118, 120),
        project("gitea", &[("server", 0.7), ("db", 0.3)], 240, 45, 45),
        project("discord-bot", &[("bot", 1.0)], 130, 30, 30),
        project("vaultwarden", &[("vaultwarden", 1.0)], 70, 38, 38),
    ];
    let mut cpu = 12;
    match name {
        "fine" | "no-memory" => {}
        "slow" => {
            (projects[0].mem, projects[0].ms, cpu) = (1400 * MB, 810, 34);
        }
        "full" => {
            for (p, (mem, ms)) in projects.iter_mut().zip([(2200, 1900), (640, 410), (240, 88), (130, 41), (70, 52)]) {
                (p.mem, p.ms) = (mem * MB, ms);
            }
            cpu = 71;
        }
        "down" => cpu = 11,
        "empty" => projects.clear(),
        "forty" => {
            projects =
                (0..40).map(|n| project(&format!("app-{n:02}"), &[("web", 1.0)], 8 + n * n / 8, 40, 40)).collect();
        }
        "odd-names" => {
            let long = "a-very-long-project-name-that-somebody-typed-into-a-form-without-thinking-it-over";
            let names =
                ["my forum/über 🫙", &long[..80], "<img src=x onerror=alert(1)>", "100% #1?&=", "日本語のプロジェクト"];
            projects = names.iter().map(|name| project(name, &[("web", 1.0)], 200, 40, 40)).collect();
        }
        _ => return None,
    }
    Some(Scene { projects, cpu, no_memory: name == "no-memory" })
}

impl Scene {
    pub fn containers(&self, port: u16) -> Vec<FakeContainer> {
        let mut all = Vec::new();
        for (n, p) in self.projects.iter().enumerate() {
            for (place, (service, share)) in p.services.iter().enumerate() {
                let mut c = FakeContainer::new(&p.key, service);
                // numbered, odd names can end up with the same slug
                if !p.key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                    c.name = format!("{n}-{}", c.name.trim_start_matches('-'));
                    c.id = c.name.clone();
                }
                // the last service is the one that grows
                let extra = if place + 1 == p.services.len() { p.mem - p.usual_mem } else { 0 };
                c.mem = (!self.no_memory).then_some((p.usual_mem as f64 * share) as u64 + extra);
                c.cpu = self.cpu as f64 / self.projects.len() as f64 / p.services.len() as f64;
                if place == 0 {
                    c.labels.insert("blups.url".into(), format!("http://127.0.0.1:{port}/{n}"));
                }
                c.log = (0..300).rev().map(|n| (now() - n * 13_000, false, talk(service, n))).collect();
                all.push(c);
            }
        }
        all
    }

    /// 4 gb machine, 340 mb used by the system
    pub fn write_proc(&self, dir: &Path, seconds: u64) {
        let used = if self.no_memory { 0 } else { self.projects.iter().map(|p| p.mem).sum::<u64>() } + 340 * MB;
        let kb = |bytes: u64| bytes / 1024;
        let (total, free) = (4000 * MB, (4000 * MB).saturating_sub(used));
        _ = std::fs::write(dir.join("meminfo"), format!("MemTotal: {} kB\nMemAvailable: {} kB\n", kb(total), kb(free)));
        let busy = seconds * self.cpu;
        const DAY: i64 = 24 * 60 * MINUTE;
        let booted = (now() / DAY - 12) * DAY / 1000;
        let stat = format!("cpu {busy} 0 0 {} 0 0 0 0\nbtime {booted}\n", seconds * 100 - busy);
        _ = std::fs::write(dir.join("stat"), stat);
    }

    /// a day of normal history
    pub fn write_history(&self, store: &Store) -> blups::store::Result<()> {
        let this_minute = now() - now() % MINUTE;
        let mut minutes = Vec::with_capacity(self.projects.len() * 24 * 60);
        for p in &self.projects {
            for n in (1..24 * 60).rev() {
                let wave = 1.0 + (n as f64 * 0.17).sin() * 0.04;
                let mem = (p.usual_mem as f64 * wave) as u64;
                let ms = Some((p.usual_ms as f64 * wave) as u32);
                minutes.push((p.key.clone(), Minute { at: this_minute - n * MINUTE, mem, cpu: 2.0, ms, slow: false }));
            }
        }
        store.add_minutes(&minutes)
    }
}

pub fn talk(service: &str, n: Ms) -> String {
    match (service, n % 3) {
        ("db", _) => format!("checkpoint complete: wrote {} buffers", 200 + n),
        ("sidekiq", _) => format!("Jobs::ProcessPost done in {} ms", 90 + n % 140),
        ("jellyfin", _) => format!("transcoded segment {}", 300 - n % 300),
        ("server", _) => "\u{1b}[32mGET\u{1b}[0m /api/healthz 200 12ms".into(),
        ("vaultwarden", _) => "GET /alive 200 2ms".into(),
        ("bot", 0) => "connected to gateway".into(),
        ("bot", _) => format!("ran /roll for {} people", 2 + n % 5),
        (_, 0) => "GET /latest.json 200 88ms".into(),
        (_, 1) => "GET /t/welcome/5.json 200 71ms".into(),
        _ => "POST /message-bus/poll 200 12ms".into(),
    }
}
