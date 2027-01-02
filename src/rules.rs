use serde::Serialize;

use crate::Ms;
use crate::readings::Host;

const MINUTE: Ms = 60_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ending {
    Finished,
    Stopped,
    Crashed { oom: bool },
}

/// `last_kill` is (time, signal). 137 can be a stop, a kill or oom, so the exit code isn't enough
pub fn ending(
    exit_code: i64,
    oom: bool,
    last_kill: Option<(Ms, &str)>,
    stop_signal: Option<&str>,
    died: Ms,
    one_off: bool,
) -> Ending {
    let stops = |signal: &str| {
        matches!(signal, "2" | "3" | "9" | "15")
            || stop_signal.and_then(number).is_some_and(|own| number(signal) == Some(own))
    };
    match last_kill {
        _ if one_off => Ending::Finished,
        _ if oom => Ending::Crashed { oom },
        _ if exit_code == 0 => Ending::Finished,
        Some((at, signal)) if died - at <= MINUTE && stops(signal) => Ending::Stopped,
        _ => Ending::Crashed { oom },
    }
}

/// `STOPSIGNAL` can be a number or a name
fn number(signal: &str) -> Option<u8> {
    let name = signal.to_ascii_uppercase();
    let name = name.trim_start_matches("SIG");
    Some(match name {
        "HUP" => 1,
        "INT" => 2,
        "QUIT" => 3,
        "ABRT" => 6,
        "KILL" => 9,
        "USR1" => 10,
        "USR2" => 12,
        "TERM" => 15,
        "WINCH" => 28,
        "PWR" => 30,
        _ => match name.strip_prefix("RTMIN+") {
            Some(offset) => 34 + offset.parse::<u8>().ok().filter(|n| *n <= 30)?,
            None => name.parse().ok()?,
        },
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SpeedState {
    NoUrl,
    /// never answered yet, so no alerts
    Unproven,
    Learning,
    Fine,
    Slow,
    Down,
}

pub fn is_slow(last3: &[u32], usual: u32) -> bool {
    last3.len() >= 3 && {
        let now = median(last3.iter().copied());
        now > usual.saturating_mul(2) && now >= usual.saturating_add(100)
    }
}

pub fn median<T: Ord + Copy + Default>(values: impl Iterator<Item = T>) -> T {
    let mut sorted: Vec<T> = values.collect();
    sorted.sort_unstable();
    sorted.get(sorted.len() / 2).copied().unwrap_or_default()
}

/// returns the last minute with normal ram
pub fn ram_jump(minutes: &[(Ms, u64)], now: u64) -> Option<Ms> {
    if minutes.len() < 30 {
        return None;
    }
    let usual = median(minutes.iter().map(|(_, mem)| *mem));
    if now < usual / 2 * 3 || now < usual + 100_000_000 {
        return None;
    }
    minutes.iter().rfind(|(_, mem)| *mem <= usual / 5 * 6).map(|(at, _)| *at)
}

/// sorted by severity, faces and headline depend on it
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Problem {
    FellOver { container: String },
    NotAnswering,
    MachineTight,
    NearLimit { container: String },
    Slow,
    Unhealthy { container: String },
    RamJump,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Face {
    Happy,
    Sleepy,
    Stuffed,
    FellOver,
}

pub fn face(problems: &[Problem]) -> Face {
    match problems.iter().min() {
        None => Face::Happy,
        Some(Problem::FellOver { .. } | Problem::NotAnswering) => Face::FellOver,
        Some(Problem::MachineTight | Problem::NearLimit { .. } | Problem::RamJump) => Face::Stuffed,
        Some(Problem::Slow | Problem::Unhealthy { .. }) => Face::Sleepy,
    }
}

pub struct Named<'a> {
    pub name: &'a str,
    pub problems: &'a [Problem],
    pub mem: u64,
    pub fell_at: Option<Ms>,
}

pub const LOW_DISK_PCT: f32 = 90.0;
const LOW_DISK_CLEAR_PCT: f32 = 85.0;

pub fn low_disk(disk_pct: f32, active: bool) -> bool {
    disk_pct >= if active { LOW_DISK_CLEAR_PCT } else { LOW_DISK_PCT }
}

pub fn low_memory(host: &Host, active: bool) -> bool {
    if host.mem_total == 0 {
        return false;
    }
    if active { host.mem_available * 100 < host.mem_total * 15 } else { host.mem_available * 10 < host.mem_total }
}

pub fn headline(projects: &[Named], host: &Host, disk_low: bool, now: Ms) -> String {
    let disk_msg = || format!("low disk space. {}% used.", host.disk_pct.round().clamp(0.0, 100.0) as u32);
    if projects.is_empty() {
        return if disk_low { disk_msg() } else { "no containers found.".into() };
    }
    let top = projects.iter().filter_map(|p| p.problems.iter().min()).min();
    if disk_low && !matches!(top, Some(Problem::FellOver { .. } | Problem::NotAnswering | Problem::MachineTight)) {
        return disk_msg();
    }
    let Some(top) = top else {
        return "no problems detected.".into();
    };
    let same =
        |p: &&Named| p.problems.iter().min().is_some_and(|q| std::mem::discriminant(q) == std::mem::discriminant(top));
    let sharing: Vec<&Named> = projects.iter().filter(same).collect();
    let crash = matches!(top, Problem::FellOver { .. });
    let Some(worst) = sharing.iter().max_by_key(|p| (p.fell_at.filter(|_| crash), p.mem)) else {
        return "no problems detected.".into();
    };

    let name = worst.name;
    let others = sharing.len() - 1;
    if others > 0 {
        let what = match top {
            Problem::FellOver { .. } => "crashed",
            Problem::NotAnswering => "are not responding",
            Problem::MachineTight => "are using most of the ram",
            Problem::NearLimit { .. } => "are near their memory limit",
            Problem::Slow => "are responding slowly",
            Problem::Unhealthy { .. } => "are failing their health checks",
            Problem::RamJump => "are using more ram than usual",
        };
        return format!("{name} and {others} other{} {what}.", if others == 1 { "" } else { "s" });
    }
    match top {
        Problem::FellOver { .. } => match now - worst.fell_at.unwrap_or(now) {
            ago if ago < MINUTE => format!("{name} crashed just now."),
            ago => format!("{name} crashed {} ago.", how_long(ago)),
        },
        Problem::NotAnswering => format!("{name} is not responding."),
        Problem::MachineTight if worst.mem > host.mem_total / 2 => {
            format!("low memory. {name} is using over half of the ram.")
        }
        Problem::MachineTight => format!("low memory. {name} is using the most ram."),
        Problem::NearLimit { .. } => format!("{name} is near its memory limit."),
        Problem::Slow if worst.problems.contains(&Problem::RamJump) => {
            format!("{name} is responding slowly and using more ram than usual.")
        }
        Problem::Slow => format!("{name} is responding slowly."),
        Problem::Unhealthy { .. } => format!("{name} is failing its health check."),
        Problem::RamJump => format!("{name} is using more ram than usual."),
    }
}

fn how_long(ms: Ms) -> String {
    let (count, unit) = match ms / MINUTE {
        minutes if minutes < 60 => (minutes, "minute"),
        minutes if minutes < 48 * 60 => (minutes / 60, "hour"),
        minutes => (minutes / 60 / 24, "day"),
    };
    format!("{count} {unit}{}", if count == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::docker::{Action, DockerEvent};

    const CRASHED: Ending = Ending::Crashed { oom: false };

    fn ends(exit_code: i64, last_kill: Option<(Ms, &str)>) -> Ending {
        ending(exit_code, false, last_kill, None, 100_000, false)
    }

    #[test]
    fn exit_zero_is_finished() {
        assert_eq!(ends(0, None), Ending::Finished);
        assert_eq!(ends(0, Some((99_000, "15"))), Ending::Finished);
    }

    #[test]
    fn a_recent_stop_signal_is_a_stop() {
        for signal in ["2", "3", "9", "15"] {
            assert_eq!(ends(137, Some((99_000, signal))), Ending::Stopped, "{signal}");
        }
        assert_eq!(ends(137, Some((40_000, "15"))), Ending::Stopped);
        assert_eq!(ends(137, Some((39_999, "15"))), CRASHED);
        assert_eq!(ends(137, None), CRASHED);
        assert_eq!(ends(1, Some((99_000, "1"))), CRASHED);
        assert_eq!(ends(1, Some((99_000, "?"))), CRASHED);
    }

    #[test]
    fn a_container_can_have_its_own_stop_signal() {
        // a name in the config, a number in the event
        for (own, sent) in [("SIGWINCH", "28"), ("USR1", "10"), ("37", "37"), ("SIGRTMIN+3", "37"), ("sighup", "1")] {
            assert_eq!(ending(1, false, Some((99_000, sent)), Some(own), 100_000, false), Ending::Stopped, "{own}");
        }
        assert_eq!(ending(1, false, Some((99_000, "1")), Some("SIGWINCH"), 100_000, false), CRASHED);
    }

    #[test]
    fn out_of_memory_is_always_a_crash() {
        assert_eq!(ending(137, true, Some((99_000, "9")), None, 100_000, false), Ending::Crashed { oom: true });
    }

    #[test]
    fn one_off_never_crashes() {
        assert_eq!(ending(1, false, None, None, 100_000, true), Ending::Finished);
        assert_eq!(ending(137, true, None, None, 100_000, true), Ending::Finished);
    }

    #[test]
    fn recorded_endings() {
        for (file, expected, deaths) in [
            ("docker-stop", Ending::Stopped, 1),
            ("docker-kill", Ending::Stopped, 1),
            ("docker-restart", Ending::Stopped, 1),
            ("docker-rm-force", Ending::Stopped, 1),
            ("compose-down", Ending::Stopped, 2),
            ("daemon-restart", Ending::Stopped, 2),
            ("exit-0", Ending::Finished, 1),
            ("exit-1", CRASHED, 1),
            ("kill-hup-then-exit-1", CRASHED, 1),
            ("restart-loop", CRASHED, 6),
            ("oom", Ending::Crashed { oom: true }, 1),
        ] {
            let text = std::fs::read_to_string(format!("tests/fixtures/events/{file}.jsonl")).unwrap();
            let mut kills = BTreeMap::new();
            let mut ooms = BTreeMap::new();
            let mut found = Vec::new();
            for line in text.lines() {
                let event = DockerEvent::parse(line.as_bytes()).unwrap();
                match event.action {
                    Action::Kill { signal } => _ = kills.insert(event.id, (event.at, signal)),
                    Action::Oom => _ = ooms.insert(event.id, true),
                    Action::Die { exit_code } => {
                        let kill = kills.get(&event.id).map(|(at, signal)| (*at, signal.as_str()));
                        found.push(ending(exit_code, ooms.contains_key(&event.id), kill, None, event.at, false));
                    }
                    _ => {}
                }
            }
            assert_eq!(found, vec![expected; deaths], "{file}");
        }
    }

    #[test]
    fn slow() {
        for (last3, usual, expected) in [
            (&[810, 790, 805][..], 90, true),
            (&[95, 900, 92], 90, false),
            (&[30, 31, 30], 10, false),
            (&[190, 190, 190], 90, true),
            (&[189, 189, 189], 90, false),
            (&[400, 400, 400], 200, false),
            (&[810, 790], 90, false),
        ] {
            assert_eq!(is_slow(last3, usual), expected, "{last3:?} vs {usual}");
        }
    }

    const MB: u64 = 1_000_000;

    fn minutes(mems: &[u64]) -> Vec<(Ms, u64)> {
        mems.iter().enumerate().map(|(n, mem)| (n as Ms * 60_000, mem * MB)).collect()
    }

    #[test]
    fn jump() {
        let mut history = vec![540; 60];
        assert_eq!(ram_jump(&minutes(&history), 1400 * MB), Some(59 * 60_000));
        // limit is 1.2x the median: 640 is under, 700 is over
        history.extend([640, 700, 900]);
        assert_eq!(ram_jump(&minutes(&history), 1400 * MB), Some(60 * 60_000));
        assert_eq!(ram_jump(&minutes(&[20; 60]), 60 * MB), None);
        assert_eq!(ram_jump(&minutes(&[540; 60]), 809 * MB), None);
        assert_eq!(ram_jump(&minutes(&[540; 29]), 1400 * MB), None);
        assert_eq!(ram_jump(&minutes(&[540; 30]), 1400 * MB), Some(29 * 60_000));
    }

    fn fell() -> Problem {
        Problem::FellOver { container: "c".into() }
    }
    fn near() -> Problem {
        Problem::NearLimit { container: "c".into() }
    }
    fn unhealthy() -> Problem {
        Problem::Unhealthy { container: "c".into() }
    }

    #[test]
    fn faces() {
        use Problem::*;
        for (problem, expected) in [
            (fell(), Face::FellOver),
            (NotAnswering, Face::FellOver),
            (MachineTight, Face::Stuffed),
            (near(), Face::Stuffed),
            (RamJump, Face::Stuffed),
            (Slow, Face::Sleepy),
            (unhealthy(), Face::Sleepy),
        ] {
            assert_eq!(face(std::slice::from_ref(&problem)), expected, "{problem:?}");
        }
        assert_eq!(face(&[]), Face::Happy);
        assert_eq!(face(&[RamJump, Slow, NotAnswering]), Face::FellOver);
        assert_eq!(face(&[RamJump, Slow]), Face::Sleepy);
    }

    /// (name, problems, ram) on a 1000 byte machine
    fn says(projects: &[(&str, &[Problem], u64)]) -> String {
        let named: Vec<_> =
            projects.iter().map(|(name, problems, mem)| Named { name, problems, mem: *mem, fell_at: None }).collect();
        headline(&named, &Host { mem_total: 1000, ..Default::default() }, false, 0)
    }

    #[test]
    fn headline_for_one() {
        use Problem::*;
        for (problems, mem, expected) in [
            (&[][..], 1, "no problems detected."),
            (&[NotAnswering], 1, "gitea is not responding."),
            (&[MachineTight], 501, "low memory. gitea is using over half of the ram."),
            (&[MachineTight], 500, "low memory. gitea is using the most ram."),
            (&[near()], 1, "gitea is near its memory limit."),
            (&[Slow], 1, "gitea is responding slowly."),
            (&[RamJump, Slow], 1, "gitea is responding slowly and using more ram than usual."),
            (&[unhealthy()], 1, "gitea is failing its health check."),
            (&[RamJump], 1, "gitea is using more ram than usual."),
            (&[RamJump, NotAnswering], 1, "gitea is not responding."),
        ] {
            assert_eq!(says(&[("gitea", problems, mem), ("discourse", &[], 900)]), expected);
        }
        assert_eq!(says(&[]), "no containers found.");
    }

    #[test]
    fn headline_for_a_crash() {
        let now = 1_000_000_000;
        for (seconds, expected) in [
            (0, "discord-bot crashed just now."),
            (59, "discord-bot crashed just now."),
            (60, "discord-bot crashed 1 minute ago."),
            (4 * 60 + 30, "discord-bot crashed 4 minutes ago."),
            (3600, "discord-bot crashed 1 hour ago."),
            (47 * 3600, "discord-bot crashed 47 hours ago."),
            (72 * 3600, "discord-bot crashed 3 days ago."),
        ] {
            let bot = Named { name: "discord-bot", problems: &[fell()], mem: 0, fell_at: Some(now - seconds * 1000) };
            assert_eq!(headline(&[bot], &Host::default(), false, now), expected);
        }
    }

    #[test]
    fn headline_for_several() {
        use Problem::*;
        for (problem, expected) in [
            (Slow, "gitea and 2 others are responding slowly."),
            (fell(), "gitea and 2 others crashed."),
            (NotAnswering, "gitea and 2 others are not responding."),
            (near(), "gitea and 2 others are near their memory limit."),
            (unhealthy(), "gitea and 2 others are failing their health checks."),
            (RamJump, "gitea and 2 others are using more ram than usual."),
        ] {
            let p = std::slice::from_ref(&problem);
            // smaller problems don't count
            assert_eq!(says(&[("discourse", p, 1), ("gitea", p, 9), ("discord-bot", p, 2), ("db", &[], 50)]), expected);
        }
        assert_eq!(
            says(&[("discourse", &[Slow], 1), ("gitea", &[Slow, RamJump], 9)]),
            "gitea and 1 other are responding slowly."
        );
        assert_eq!(says(&[("discourse", &[RamJump], 90), ("gitea", &[Slow], 9)]), "gitea is responding slowly.");
    }

    #[test]
    fn the_most_recent_crash_is_named() {
        let problems = [fell()];
        let named = |name, mem, fell_at| Named { name, problems: &problems, mem, fell_at: Some(fell_at) };
        let text = headline(&[named("old", 900, 1), named("new", 1, 2)], &Host::default(), false, 10);
        assert_eq!(text, "new and 1 other crashed.");
    }

    #[test]
    fn host_disk_and_memory_hysteresis() {
        assert!(!low_disk(89.9, false));
        assert!(low_disk(90.0, false));
        assert!(low_disk(85.0, true));
        assert!(!low_disk(84.9, true));

        let host = |mem_available, mem_total| Host { mem_available, mem_total, ..Default::default() };
        assert!(!low_memory(&host(0, 0), false));
        assert!(!low_memory(&host(0, 0), true));
        assert!(!low_memory(&host(400, 4000), false));
        assert!(low_memory(&host(399, 4000), false));
        assert!(low_memory(&host(599, 4000), true));
        assert!(!low_memory(&host(600, 4000), true));
    }

    #[test]
    fn headline_for_low_disk() {
        use Problem::*;
        let host = Host { mem_total: 1000, disk_pct: 91.6, ..Default::default() };
        assert_eq!(headline(&[], &host, true, 0), "low disk space. 92% used.");
        let named = |problems: &'static [Problem]| Named { name: "gitea", problems, mem: 100, fell_at: None };
        assert_eq!(headline(&[named(&[])], &host, true, 0), "low disk space. 92% used.");
        assert_eq!(headline(&[named(&[Slow])], &host, true, 0), "low disk space. 92% used.");
        assert_eq!(headline(&[named(&[RamJump])], &host, true, 0), "low disk space. 92% used.");
        assert_eq!(headline(&[named(&[NotAnswering])], &host, true, 0), "gitea is not responding.");
        assert_eq!(headline(&[named(&[MachineTight])], &host, true, 0), "low memory. gitea is using the most ram.");
        let crash = [fell()];
        let crashed = Named { name: "gitea", problems: &crash, mem: 100, fell_at: Some(0) };
        assert_eq!(headline(&[crashed], &host, true, 0), "gitea crashed just now.");
    }
}
