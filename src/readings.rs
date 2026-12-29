use std::io;
use std::path::Path;

use serde::Serialize;

use crate::Ms;
use crate::docker::RawStats;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Reading {
    /// none if docker has no memory numbers
    pub mem: Option<u64>,
    pub cpu_total: u64,
    pub cpu_system: u64,
}

/// same as `docker stats`: usage minus file cache
pub fn reading(raw: &RawStats) -> Reading {
    let memory = &raw.memory_stats;
    // v1 has both fields, v2 only `inactive_file`
    let cache = memory.stats.cache.or(memory.stats.inactive_file).unwrap_or(0);
    Reading {
        mem: memory.usage.map(|usage| usage.saturating_sub(cache)),
        cpu_total: raw.cpu_stats.cpu_usage.total_usage,
        cpu_system: raw.cpu_stats.system_cpu_usage,
    }
}

/// percent of the whole machine. counters reset when a container restarts
pub fn cpu_pct(prev: &Reading, now: &Reading) -> f32 {
    let used = now.cpu_total.saturating_sub(prev.cpu_total);
    let system = now.cpu_system.saturating_sub(prev.cpu_system);
    if system == 0 { 0.0 } else { (used as f32 / system as f32 * 100.0).min(100.0) }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Host {
    pub mem_total: u64,
    pub mem_available: u64,
    pub cpu_pct: f32,
    pub disk_pct: f32,
    /// boot time, because uptime would change every snapshot
    pub booted: Option<Ms>,
}

#[derive(Clone, Copy)]
pub struct CpuTimes {
    busy: u64,
    total: u64,
}

pub fn read_host(proc_dir: &Path, data_dir: &Path, prev_cpu: &mut Option<CpuTimes>) -> io::Result<Host> {
    let memory = std::fs::read_to_string(proc_dir.join("meminfo"))?;
    let bytes = |name: &str| {
        memory
            .lines()
            .find_map(|line| line.strip_prefix(name)?.split_whitespace().next()?.parse::<u64>().ok())
            .map(|kb| kb * 1024)
            .ok_or_else(|| io::Error::other(format!("no {name} in meminfo")))
    };

    let stat = std::fs::read_to_string(proc_dir.join("stat"))?;
    // user nice system idle iowait irq softirq steal, guest times are already part of `user`
    let times: Vec<u64> =
        stat.lines().next().unwrap_or("").split_whitespace().skip(1).take(8).flat_map(str::parse).collect();
    let total: u64 = times.iter().sum();
    let now = CpuTimes { busy: total - times.iter().skip(3).take(2).sum::<u64>(), total };
    let cpu_pct = prev_cpu.replace(now).map_or(0.0, |prev| {
        let total = now.total.saturating_sub(prev.total);
        if total == 0 { 0.0 } else { now.busy.saturating_sub(prev.busy) as f32 / total as f32 * 100.0 }
    });

    let disk = rustix::fs::statvfs(data_dir)?;
    let used = disk.f_blocks - disk.f_bfree;
    Ok(Host {
        mem_total: bytes("MemTotal:")?,
        mem_available: bytes("MemAvailable:")?,
        cpu_pct,
        // same as `df`, root's reserved space is neither used nor free
        disk_pct: used as f32 / (used + disk.f_bavail).max(1) as f32 * 100.0,
        booted: stat
            .lines()
            .find_map(|line| line.strip_prefix("btime ")?.trim().parse::<Ms>().ok())
            .map(|at| at * 1000),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory(json: &str) -> Option<u64> {
        reading(&serde_json::from_str(&format!(r#"{{"memory_stats":{json}}}"#)).unwrap()).mem
    }

    #[test]
    fn mem_v2() {
        assert_eq!(memory(r#"{"usage":100,"stats":{"inactive_file":30}}"#), Some(70));
        assert_eq!(memory(r#"{"usage":100,"stats":{"inactive_file":130}}"#), Some(0));
    }

    #[test]
    fn mem_v1() {
        assert_eq!(memory(r#"{"usage":100,"stats":{"cache":40,"inactive_file":30}}"#), Some(60));
    }

    #[test]
    fn mem_absent() {
        assert_eq!(memory("{}"), None);
    }

    #[test]
    fn cpu() {
        let at = |cpu_total, cpu_system| Reading { mem: None, cpu_total, cpu_system };
        assert_eq!(cpu_pct(&at(100, 1000), &at(150, 1200)), 25.0);
        assert_eq!(cpu_pct(&at(100, 1000), &at(50, 1200)), 0.0);
        assert_eq!(cpu_pct(&at(100, 1000), &at(150, 1000)), 0.0);
        assert_eq!(cpu_pct(&at(100, 1000), &at(400, 1200)), 100.0);
    }

    #[test]
    fn host() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
        write("meminfo", "MemTotal:        4000 kB\nMemFree:          100 kB\nMemAvailable:    1300 kB\n");
        write("stat", "cpu  100 0 100 700 100 0 0 0 0 0\ncpu0 1 1 1 1\nbtime 1800000000\n");
        let mut prev = None;
        let first = read_host(dir.path(), dir.path(), &mut prev).unwrap();
        assert_eq!((first.mem_total, first.mem_available, first.cpu_pct), (4_096_000, 1_331_200, 0.0));
        assert_eq!(first.booted, Some(1_800_000_000_000));
        assert!(first.disk_pct > 0.0 && first.disk_pct <= 100.0);
        write("stat", "cpu  130 0 120 800 150 0 0 0 0 0\n");
        let second = read_host(dir.path(), dir.path(), &mut prev).unwrap();
        assert_eq!((second.cpu_pct, second.booted), (25.0, None));
    }
}
