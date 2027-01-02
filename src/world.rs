//! state machine: inputs in, effects out. no io and no clock, so tests can replay anything
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use serde::Serialize;

use crate::Ms;
use crate::docker::{Action, Container, DockerEvent, Health, RunState};
use crate::model::{Check, Incident, Kind, Minute, Settings, Usual};
use crate::project::{LabelSettings, group_key, is_one_off, label_settings};
use crate::readings::{Host, Reading, cpu_pct};
use crate::rules::{
    Ending, Face, Named, Problem, SpeedState, ending, face, headline, is_slow, low_disk, low_memory, median, ram_jump,
};

const SECOND: Ms = 1000;
const MINUTE: Ms = 60 * SECOND;
/// redeploys remove a project for a moment
const LEAVES_AFTER: Ms = 30 * SECOND;
/// crash alert clears after this. long enough for slow crash loops
const STEADY_AFTER: Ms = 10 * MINUTE;
/// keep the tail long enough to read the last lines
const KEEP_TAIL: Ms = 10 * SECOND;
/// logs saved before and after a slowdown or ram jump
const LOGS_AROUND: Ms = 2 * MINUTE;
const HISTORY: Ms = 24 * 60 * MINUTE;
const CHECKS_TO_LEARN: u32 = 30;

#[derive(Clone, Debug)]
pub enum Input {
    Listed(Vec<Container>),
    Event(DockerEvent),
    Read {
        id: String,
        reading: Reading,
    },
    Host(Host),
    Checked {
        project: String,
        url: String,
        result: Check,
    },
    DockerUp(bool),
    /// `color` is always set here
    Settings {
        project: String,
        settings: Settings,
    },
    Usual {
        project: String,
        generation: u64,
        usual: Usual,
    },
    Past {
        project: String,
        minutes: Vec<Minute>,
    },
    Dismiss(String),
    Tick,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    Relist,
    /// expects `Settings`, `Usual` and `Past` back. the project is hidden until `Settings` arrives
    Load(String),
    Follow(String),
    Unfollow(String),
    /// same id = update. crashes get their lines later
    Save(Incident),
    End {
        id: i64,
        at: Ms,
    },
    CollectLogs {
        id: i64,
        project: String,
        from: Ms,
        until: Ms,
    },
    WriteMinute {
        project: String,
        minute: Minute,
    },
    ForgetSpeed(String),
    Notify(Notice),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    pub at: Ms,
    pub state: NoticeState,
    pub subject: NoticeSubject,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeState {
    Alert,
    Recovered,
}

#[derive(Clone, Debug, PartialEq)]
pub enum NoticeSubject {
    Incident {
        project_key: String,
        project_name: String,
        kind: Kind,
        container: Option<String>,
        exit_code: Option<i64>,
        oom: bool,
    },
    HostDisk {
        disk_pct: u8,
    },
    HostMemory {
        available: u64,
        total: u64,
        top_project: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub at: Ms,
    pub docker_ok: bool,
    pub mem_known: bool,
    pub disk_low: bool,
    pub headline: String,
    pub host: Host,
    pub system_mem: u64,
    pub projects: Vec<ProjectNow>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectNow {
    pub key: String,
    pub name: String,
    pub color: u8,
    pub mem: u64,
    pub cpu: f32,
    pub face: Face,
    pub presence: Presence,
    pub problems: Vec<Problem>,
    pub speed: SpeedNow,
    /// (when, ram before)
    pub was_mem: Option<(Ms, u64)>,
    /// start of the worst problem
    pub marker: Option<Ms>,
    pub containers: Vec<ContainerNow>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Presence {
    Running,
    Stopped,
    /// crashed and nothing is running
    Fallen,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeedNow {
    pub state: SpeedState,
    pub ms: Option<u32>,
    pub usual: Option<u32>,
    pub url: Option<String>,
    /// from a traefik rule
    pub guessed: bool,
    /// from a traefik rule, never worked yet
    pub guess: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContainerNow {
    pub id: String,
    pub name: String,
    pub mem: u64,
    pub cpu: f32,
    pub state: RunState,
    pub exit_code: Option<i64>,
    pub started: Option<Ms>,
}

pub struct KnownProject {
    pub key: String,
    pub name: String,
    pub hidden: bool,
    pub has_url: bool,
    pub speed_generation: u64,
}

#[derive(Default)]
pub struct World {
    /// shown while docker is down
    frozen: Option<Snapshot>,
    /// ignore deaths from before this, we weren't connected
    up_at: Ms,
    host: Host,
    disk_low: bool,
    mem_low: bool,
    containers: BTreeMap<String, Live>,
    projects: BTreeMap<String, Project>,
    /// events for containers we haven't listed yet
    early: HashMap<String, Early>,
    unfollow: Vec<(Ms, String)>,
    collect: Vec<Effect>,
    minute: Option<Ms>,
    last_id: i64,
}

struct Live {
    info: Container,
    project: String,
    reading: Option<Reading>,
    cpu: f32,
    signals: Signals,
    /// start time of the run we follow
    followed: Option<Option<Ms>>,
}

#[derive(Default)]
struct Signals {
    kill: Option<(Ms, String)>,
    oom: Option<Ms>,
}

struct Early {
    since: Ms,
    signals: Signals,
    died: Option<(Ms, i64)>,
}

#[derive(Default)]
struct Project {
    labels: LabelSettings,
    settings: Option<Settings>,
    /// when the last container went away
    gone: Option<Ms>,
    /// only `docker run` commands so far
    only_one_off: bool,
    open: Vec<Open>,
    speed: Speed,
    history: VecDeque<(Ms, u64)>,
    sum: Sum,
}

struct Open {
    incident: Incident,
    /// crashes only: service name and last crash
    service: String,
    last: Ms,
    was_mem: Option<(Ms, u64)>,
}

#[derive(Default)]
struct Speed {
    url: Option<(String, bool)>,
    proven: bool,
    fails: u32,
    failing_since: Ms,
    last3: VecDeque<u32>,
    slow_since: Option<Ms>,
    usual: Usual,
    /// the url `usual` belongs to
    usual_url: Option<String>,
    generation: u64,
}

#[derive(Default)]
struct Sum {
    count: u64,
    mem: u64,
    cpu: f32,
    ms: Vec<u32>,
    slow: bool,
}

impl Live {
    fn running(&self) -> bool {
        matches!(self.info.state, RunState::Running | RunState::Paused)
    }

    fn mem(&self) -> u64 {
        self.reading.and_then(|r| r.mem).unwrap_or(0)
    }

    /// delayed, so the last lines can still be read
    fn let_go(&mut self, id: &str, now: Ms, unfollow: &mut Vec<(Ms, String)>) {
        if self.followed.take().is_some() {
            unfollow.push((now + KEEP_TAIL, id.to_string()));
        }
    }

    fn drop_reading(&mut self) {
        self.reading = None;
        self.cpu = 0.0;
    }
}

fn early<'a>(all: &'a mut HashMap<String, Early>, id: &str, now: Ms) -> &'a mut Early {
    all.entry(id.to_string()).or_insert_with(|| Early { since: now, signals: Signals::default(), died: None })
}

/// same for a container and its replacement
fn service_name(c: &Container) -> &str {
    let name = c.labels.get("com.docker.compose.service").unwrap_or(&c.name);
    // coolify adds the deploy time to the name
    let is_time = |end: &str| end.len() > 8 && end.bytes().all(|b| b.is_ascii_digit() || b == b'T');
    name.rsplit_once('-').filter(|(_, end)| is_time(end)).map_or(name, |(service, _)| service)
}

impl World {
    /// highest saved incident id
    pub fn new(last_id: i64) -> Self {
        Self { last_id, ..Self::default() }
    }

    pub fn apply(&mut self, input: Input, now: Ms) -> Vec<Effect> {
        let mut out = Vec::new();
        match input {
            Input::Listed(found) => self.listed(found, now, &mut out),
            Input::Event(event) => self.event(event, now, &mut out),
            Input::Read { id, reading } => {
                if let Some(live) = self.containers.get_mut(&id).filter(|live| live.running()) {
                    live.cpu = live.reading.map_or(0.0, |prev| cpu_pct(&prev, &reading));
                    live.reading = Some(reading);
                }
            }
            Input::Host(host) => {
                self.host = host;
                let next_disk = low_disk(host.disk_pct, self.disk_low);
                if next_disk != self.disk_low {
                    self.disk_low = next_disk;
                    out.push(Effect::Notify(Notice {
                        at: now,
                        state: if next_disk { NoticeState::Alert } else { NoticeState::Recovered },
                        subject: NoticeSubject::HostDisk { disk_pct: host.disk_pct.round().clamp(0.0, 100.0) as u8 },
                    }));
                }
                let next_mem = low_memory(&host, self.mem_low);
                if next_mem != self.mem_low {
                    self.mem_low = next_mem;
                    let top_project = self.top_mem_project();
                    out.push(Effect::Notify(Notice {
                        at: now,
                        state: if next_mem { NoticeState::Alert } else { NoticeState::Recovered },
                        subject: NoticeSubject::HostMemory {
                            available: host.mem_available,
                            total: host.mem_total,
                            top_project,
                        },
                    }));
                }
            }
            Input::Checked { project, url, result } => self.checked(&project, url, result, &mut out),
            Input::DockerUp(false) => {
                if self.frozen.is_none() {
                    let last = self.snapshot(now);
                    self.frozen = Some(Snapshot { docker_ok: false, headline: "can't reach docker.".into(), ..last });
                }
                for (id, live) in &mut self.containers {
                    if live.followed.take().is_some() {
                        out.push(Effect::Unfollow(id.clone()));
                    }
                }
                out.extend(self.unfollow.drain(..).map(|(_, id)| Effect::Unfollow(id)));
                self.minute = None;
            }
            Input::DockerUp(true) => {
                self.frozen = None;
                self.up_at = now;
                for project in self.projects.values_mut() {
                    project.speed.fails = 0;
                    project.sum = Sum::default();
                    project.gone = project.gone.map(|_| now);
                }
            }
            Input::Settings { project, settings } => {
                if let Some(found) = self.projects.get_mut(&project) {
                    let first = found.settings.replace(settings).is_none();
                    if first {
                        out.extend(found.open.iter().filter_map(|open| found.alert_notice(&project, &open.incident)));
                    }
                    found.settle_url(&project, now, &mut out);
                }
            }
            Input::Usual { project, generation, usual } => {
                if let Some(speed) = self.projects.get_mut(&project).map(|p| &mut p.speed)
                    && speed.generation == generation
                {
                    let checks = usual.checks.max(speed.usual.checks);
                    speed.usual = Usual { checks, ..usual };
                    speed.proven |= checks > 0;
                }
            }
            Input::Past { project, minutes } => {
                if let Some(found) = self.projects.get_mut(&project) {
                    found.history = minutes.iter().map(|m| (m.at, m.mem)).chain(found.history.drain(..)).collect();
                }
            }
            Input::Dismiss(project) => {
                if let Some(found) = self.projects.get_mut(&project) {
                    found.close(|open| open.incident.kind == Kind::Crash, now, &mut out);
                    if found.gone.is_some() {
                        self.projects.remove(&project);
                    }
                }
            }
            Input::Tick if self.frozen.is_none() => self.tick(now, &mut out),
            Input::Tick => {}
        }
        out
    }

    fn listed(&mut self, found: Vec<Container>, now: Ms, out: &mut Vec<Effect>) {
        let ids: BTreeSet<&str> = found.iter().map(|c| c.id.as_str()).collect();
        let gone: Vec<String> = self.containers.keys().filter(|id| !ids.contains(id.as_str())).cloned().collect();
        for id in gone {
            self.remove(&id, now);
        }

        let mut deaths = Vec::new();
        for c in found {
            let id = c.id.clone();
            let project = group_key(&c);
            if !self.projects.contains_key(&project) {
                self.projects.insert(project.clone(), Project { only_one_off: true, ..Default::default() });
                out.push(Effect::Load(project.clone()));
            }
            self.projects.entry(project.clone()).and_modify(|p| p.only_one_off &= is_one_off(&c));

            let live = match self.containers.remove(&id) {
                Some(live) => Live { info: c, project, ..live },
                None => {
                    let early = self.early.remove(&id);
                    if let Some((at, exit_code)) = early.as_ref().and_then(|e| e.died) {
                        deaths.push((id.clone(), at, exit_code));
                    }
                    let signals = early.map(|e| e.signals).unwrap_or_default();
                    Live { info: c, project, reading: None, cpu: 0.0, signals, followed: None }
                }
            };
            let live = self.containers.entry(id.clone()).or_insert(live);
            if !live.running() {
                live.drop_reading();
                live.let_go(&id, now, &mut self.unfollow);
            } else if live.followed != Some(live.info.started) {
                live.followed = Some(live.info.started);
                self.unfollow.retain(|(_, waiting)| *waiting != id);
                out.push(Effect::Follow(id));
            }
        }
        for (id, at, exit_code) in deaths {
            self.died(&id, at, exit_code, now, out);
        }

        for (key, project) in &mut self.projects {
            let own: Vec<&Container> =
                self.containers.values().filter(|live| live.project == *key).map(|live| &live.info).collect();
            if !own.is_empty() {
                project.gone = None;
                project.labels = label_settings(&own);
                project.settle_url(key, now, out);
            }
        }
        self.leave(now, out);
    }

    fn event(&mut self, event: DockerEvent, now: Ms, out: &mut Vec<Effect>) {
        let DockerEvent { at, id, action } = event;
        if !matches!(action, Action::Kill { .. } | Action::Oom | Action::Stop | Action::Other) {
            out.push(Effect::Relist);
        }
        match action {
            Action::Kill { signal } => self.signals(&id, now).kill = Some((at, signal)),
            // docker sends this right before the die event, even after a long stop
            Action::Stop => self.signals(&id, now).kill = Some((at, "15".into())),
            Action::Oom => self.signals(&id, now).oom = Some(at),
            Action::Start => {
                *self.signals(&id, now) = Signals::default();
                if let Some(live) = self.containers.get_mut(&id) {
                    live.info.state = RunState::Running;
                    live.info.started = Some(at);
                    live.info.exit_code = None;
                }
            }
            Action::Die { exit_code } => self.died(&id, at, exit_code, now, out),
            Action::Destroy => {
                self.remove(&id, now);
                self.early.remove(&id);
                self.leave(now, out);
            }
            Action::Health(health) => {
                if let Some(live) = self.containers.get_mut(&id) {
                    live.info.health = health;
                }
            }
            Action::Create | Action::Pause | Action::Unpause | Action::Rename | Action::Update | Action::Other => {}
        }
    }

    fn signals(&mut self, id: &str, now: Ms) -> &mut Signals {
        match self.containers.get_mut(id) {
            Some(live) => &mut live.signals,
            None => &mut early(&mut self.early, id, now).signals,
        }
    }

    fn remove(&mut self, id: &str, now: Ms) {
        if let Some(mut live) = self.containers.remove(id) {
            live.let_go(id, now, &mut self.unfollow);
            if !self.containers.values().any(|other| other.project == live.project)
                && let Some(project) = self.projects.get_mut(&live.project)
            {
                project.gone.get_or_insert(now);
            }
        }
    }

    fn leave(&mut self, now: Ms, out: &mut Vec<Effect>) {
        self.projects.retain(|_, project| {
            let waits = if project.only_one_off { 0 } else { LEAVES_AFTER };
            let fell = project.open.iter().any(|open| open.incident.kind == Kind::Crash);
            let stays = fell || project.gone.is_none_or(|since| now - since < waits);
            if !stays {
                project.close(|_| true, now, out);
            }
            stays
        });
    }

    fn died(&mut self, id: &str, at: Ms, exit_code: i64, now: Ms, out: &mut Vec<Effect>) {
        let Some(live) = self.containers.get_mut(id) else {
            early(&mut self.early, id, now).died = Some((at, exit_code));
            return;
        };
        live.info.state = RunState::Exited;
        live.info.exit_code = Some(exit_code);
        live.drop_reading();
        live.let_go(id, now, &mut self.unfollow);
        if at < self.up_at {
            return;
        }
        let signals = &live.signals;
        let oom = signals.oom.is_some_and(|when| at - when <= MINUTE);
        let kill = signals.kill.as_ref().map(|(at, signal)| (*at, signal.as_str()));
        let outcome = ending(exit_code, oom, kill, live.info.stop_signal.as_deref(), at, is_one_off(&live.info));
        if !matches!(outcome, Ending::Crashed { .. }) {
            return;
        }
        let Some(project) = self.projects.get_mut(&live.project) else { return };
        let service = service_name(&live.info);
        let same = |open: &&mut Open| open.incident.kind == Kind::Crash && open.service == service;
        if let Some(open) = project.open.iter_mut().find(same) {
            open.last = at;
            open.incident.count += 1;
            (open.incident.exit_code, open.incident.oom) = (Some(exit_code), oom);
            open.incident.container = Some(live.info.name.clone());
            out.push(Effect::Save(open.incident.clone()));
            return;
        }
        let open = project.begin(&live.project, Kind::Crash, at, &mut self.last_id);
        open.service = service.to_string();
        (open.incident.exit_code, open.incident.oom) = (Some(exit_code), oom);
        open.incident.container = Some(live.info.name.clone());
        let saved = open.incident.clone();
        if let Some(notice) = project.alert_notice(&live.project, &saved) {
            out.push(notice);
        }
        out.push(Effect::Save(saved));
    }

    fn checked(&mut self, key: &str, url: String, check: Check, out: &mut Vec<Effect>) {
        // no answer is expected while docker is down or the project is stopped
        let running = self.containers.values().any(|live| live.project == key && live.running());
        let paused = self.containers.values().any(|live| live.project == key && live.info.state == RunState::Paused);
        let Some(project) = self.projects.get_mut(key).filter(|_| running && self.frozen.is_none()) else { return };
        let speed = &mut project.speed;
        // url changed while the check was running
        if speed.url != Some((url, check.guessed)) {
            return;
        }
        let answered = check.ms.filter(|_| check.status.is_some_and(|status| status < 500));
        // traefik sends 404 for unknown hosts, so that doesn't confirm a guess
        let Some(ms) = answered.filter(|_| speed.proven || !check.guessed || check.status != Some(404)) else {
            if paused {
                return;
            }
            if speed.fails == 0 {
                speed.failing_since = check.at;
            }
            speed.fails += 1;
            if speed.proven && speed.fails == 2 {
                let since = speed.failing_since;
                speed.last3.clear();
                speed.slow_since = None;
                project.close(|open| open.incident.kind == Kind::Slow, since, out);
                let open = project.begin(key, Kind::NotAnswering, since, &mut self.last_id);
                self.collect.push(open.logs_around());
                let saved = open.incident.clone();
                if let Some(notice) = project.alert_notice(key, &saved) {
                    out.push(notice);
                }
                out.push(Effect::Save(saved));
            }
            return;
        };
        speed.proven = true;
        speed.fails = 0;
        speed.usual.checks += 1;
        speed.last3.push_back(ms);
        if speed.last3.len() > 3 {
            speed.last3.pop_front();
        }
        project.sum.ms.push(ms);
        let (mut slow, mut since) = (false, check.at);
        if let Some(usual) = speed.usual() {
            if is_slow(&[ms; 3], usual) {
                since = *speed.slow_since.get_or_insert(check.at);
            } else {
                speed.slow_since = None;
            }
            slow = is_slow(speed.last3.make_contiguous(), usual);
        }
        project.resolve(key, |open| open.incident.kind == Kind::NotAnswering, check.at, out);
        if !slow {
            project.resolve(key, |open| open.incident.kind == Kind::Slow, check.at, out);
        } else if !project.has(Kind::Slow) {
            let open = project.begin(key, Kind::Slow, since, &mut self.last_id);
            self.collect.push(open.logs_around());
            let saved = open.incident.clone();
            if let Some(notice) = project.alert_notice(key, &saved) {
                out.push(notice);
            }
            out.push(Effect::Save(saved));
        }
    }

    fn tick(&mut self, now: Ms, out: &mut Vec<Effect>) {
        let minute = now - now % MINUTE;
        let ended = self.minute.replace(minute).filter(|last| *last != minute);
        for (key, project) in &mut self.projects {
            let own = || self.containers.values().filter(|live| live.project == *key);
            if let Some(at) = ended
                && let Some(written) = project.end_minute(at)
            {
                project.judge_ram(key, written, now, &mut self.last_id, &mut self.collect, out);
                out.push(Effect::WriteMinute { project: key.clone(), minute: written });
            }
            if own().any(|live| live.reading.is_some()) {
                project.sum.count += 1;
                project.sum.mem += own().map(Live::mem).sum::<u64>();
                project.sum.cpu += own().map(|live| live.cpu).sum::<f32>();
                project.sum.slow |= project.has(Kind::Slow);
            }
            if !own().any(Live::running) {
                project.speed.fails = 0;
                project.speed.last3.clear();
                project.close(|open| open.incident.kind != Kind::Crash, now, out);
            }
            // same service, started after the crash and still up
            project.resolve(
                key,
                |open| {
                    open.incident.kind == Kind::Crash
                        && own().any(|live| {
                            live.running()
                                && service_name(&live.info) == open.service
                                && live.info.started.is_some_and(|at| at >= open.last && now - at >= STEADY_AFTER)
                        })
                },
                now,
                out,
            );
        }
        self.leave(now, out);

        out.extend(self.unfollow.extract_if(.., |(at, _)| *at <= now).map(|(_, id)| Effect::Unfollow(id)));
        out.extend(self.collect.extract_if(.., |e| matches!(e, Effect::CollectLogs { until, .. } if *until <= now)));
        self.early.retain(|_, early| now - early.since < MINUTE);
    }

    pub fn snapshot(&self, now: Ms) -> Snapshot {
        if let Some(frozen) = &self.frozen {
            return Snapshot { at: now, ..frozen.clone() };
        }
        let mut projects: Vec<ProjectNow> = self
            .projects
            .iter()
            .filter(|(_, project)| project.settings.is_some() && !project.hidden())
            .map(|(key, project)| self.project_now(key, project))
            .collect();

        if self.mem_low
            && let Some(largest) = projects.iter_mut().filter(|p| p.mem > 0).max_by_key(|p| p.mem)
        {
            largest.problems.push(Problem::MachineTight);
            largest.problems.sort();
            largest.face = face(&largest.problems);
        }

        let named: Vec<Named> = projects
            .iter()
            .map(|p| Named {
                name: &p.name,
                problems: &p.problems,
                mem: p.mem,
                fell_at: self.projects[&p.key]
                    .open
                    .iter()
                    .filter(|open| open.incident.kind == Kind::Crash)
                    .map(|open| open.last)
                    .max(),
            })
            .collect();
        let used = self.host.mem_total.saturating_sub(self.host.mem_available);
        let mut readings = self.containers.values().filter_map(|live| live.reading).peekable();
        Snapshot {
            at: now,
            docker_ok: true,
            mem_known: readings.peek().is_none() || readings.any(|r| r.mem.is_some()),
            disk_low: self.disk_low,
            headline: headline(&named, &self.host, self.disk_low, now),
            host: self.host,
            system_mem: used.saturating_sub(projects.iter().map(|p| p.mem).sum()),
            projects,
        }
    }

    fn top_mem_project(&self) -> Option<String> {
        self.projects
            .iter()
            .filter(|(_, project)| project.settings.is_some() && !project.hidden())
            .map(|(key, project)| {
                let mem: u64 = self.containers.values().filter(|live| live.project == *key).map(Live::mem).sum();
                (mem, project.name(key))
            })
            .filter(|(mem, _)| *mem > 0)
            .max_by_key(|(mem, _)| *mem)
            .map(|(_, name)| name)
    }

    pub fn known(&self) -> Vec<KnownProject> {
        let known = |(key, project): (&String, &Project)| KnownProject {
            key: key.clone(),
            name: project.name(key),
            hidden: project.hidden(),
            has_url: project.speed.url.is_some(),
            speed_generation: project.speed.generation,
        };
        self.projects.iter().map(known).collect()
    }

    fn project_now(&self, key: &str, project: &Project) -> ProjectNow {
        let mut own: Vec<&Live> = self.containers.values().filter(|live| live.project == key).collect();
        own.sort_by(|a, b| a.info.name.cmp(&b.info.name));

        let mut problems: Vec<Problem> = project
            .open
            .iter()
            .map(|open| match open.incident.kind {
                Kind::Crash => Problem::FellOver { container: open.incident.container.clone().unwrap_or_default() },
                Kind::NotAnswering => Problem::NotAnswering,
                Kind::Slow => Problem::Slow,
                Kind::RamJump => Problem::RamJump,
            })
            .collect();
        for live in own.iter().filter(|live| live.running()) {
            let container = || live.info.name.clone();
            if live.info.mem_limit.is_some_and(|limit| live.mem() as f64 > limit as f64 * 0.9) {
                problems.push(Problem::NearLimit { container: container() });
            }
            if live.info.health == Health::Unhealthy {
                problems.push(Problem::Unhealthy { container: container() });
            }
        }
        problems.sort();

        let (url, guess) = match project.speed.url.clone() {
            Some((guess, true)) if !project.speed.proven => (None, Some(guess)),
            url => (url.map(|(url, _)| url), None),
        };
        ProjectNow {
            key: key.to_string(),
            name: project.name(key),
            color: project.settings.as_ref().and_then(|s| s.color).unwrap_or(0),
            mem: own.iter().map(|live| live.mem()).sum(),
            cpu: own.iter().map(|live| live.cpu).sum(),
            face: face(&problems),
            presence: if own.iter().any(|live| live.running()) {
                Presence::Running
            } else if project.has(Kind::Crash) {
                Presence::Fallen
            } else {
                Presence::Stopped
            },
            problems,
            speed: SpeedNow {
                state: project.speed_state(),
                ms: project.speed.last3.back().copied(),
                usual: project.speed.usual(),
                url,
                guessed: matches!(project.speed.url, Some((_, true))),
                guess,
            },
            was_mem: project.open.iter().find_map(|open| open.was_mem),
            marker: project.open.iter().min_by_key(|o| (o.incident.kind, o.incident.start)).map(|o| o.incident.start),
            containers: own
                .iter()
                .map(|live| ContainerNow {
                    id: live.info.id.clone(),
                    name: live.info.name.clone(),
                    mem: live.mem(),
                    cpu: live.cpu,
                    state: live.info.state,
                    exit_code: live.info.exit_code,
                    started: live.info.started,
                })
                .collect(),
        }
    }
}

impl Speed {
    fn usual(&self) -> Option<u32> {
        self.usual.ms.filter(|_| self.usual.checks >= CHECKS_TO_LEARN)
    }
}

impl Project {
    fn name(&self, key: &str) -> String {
        let own = self.settings.as_ref().and_then(|s| s.name.as_ref());
        own.or(self.labels.name.as_ref()).map_or_else(|| key.to_string(), String::clone)
    }

    fn hidden(&self) -> bool {
        self.settings.as_ref().and_then(|s| s.hidden).unwrap_or(self.labels.hide)
    }

    fn has(&self, kind: Kind) -> bool {
        self.open.iter().any(|open| open.incident.kind == kind)
    }

    /// app > label > guess
    fn settle_url(&mut self, key: &str, now: Ms, out: &mut Vec<Effect>) {
        // wait for the settings, they can override the label
        let Some(settings) = &self.settings else { return };
        let url = settings
            .url
            .clone()
            .or_else(|| self.labels.url.clone())
            .map(|url| (url, false))
            .or_else(|| self.labels.guessed_url.clone().map(|url| (url, true)));
        if url == self.speed.url {
            return;
        }
        if self.speed.url.is_some() {
            self.close(|open| matches!(open.incident.kind, Kind::Slow | Kind::NotAnswering), now, out);
        }
        // `docker compose down` stops containers one by one, so the url can disappear briefly
        if let Some((new, _)) = &url
            && self.speed.usual_url.as_ref() != Some(new)
        {
            if self.speed.usual_url.is_some() {
                let generation = self.speed.generation + 1;
                self.speed = Speed { generation, ..Speed::default() };
                out.push(Effect::ForgetSpeed(key.to_string()));
            }
            self.speed.usual_url = Some(new.clone());
        }
        self.speed.url = url;
        self.speed.fails = 0;
    }

    fn speed_state(&self) -> SpeedState {
        match &self.speed {
            Speed { url: None, .. } => SpeedState::NoUrl,
            Speed { proven: false, .. } => SpeedState::Unproven,
            _ if self.has(Kind::NotAnswering) => SpeedState::Down,
            speed if speed.usual().is_none() => SpeedState::Learning,
            _ if self.has(Kind::Slow) => SpeedState::Slow,
            _ => SpeedState::Fine,
        }
    }

    fn begin(&mut self, key: &str, kind: Kind, start: Ms, last_id: &mut i64) -> &mut Open {
        *last_id = start.max(*last_id + 1);
        let incident = Incident {
            id: *last_id,
            project: key.to_string(),
            kind,
            start,
            end: None,
            count: 1,
            container: None,
            exit_code: None,
            oom: false,
            read: false,
            lines: vec![],
        };
        self.open.push(Open { incident, service: String::new(), last: start, was_mem: None });
        self.open.last_mut().expect("just pushed")
    }

    /// none until we know if it's hidden
    fn alert_notice(&self, key: &str, incident: &Incident) -> Option<Effect> {
        if self.settings.is_none() || self.hidden() {
            return None;
        }
        Some(Effect::Notify(Notice {
            at: incident.start,
            state: NoticeState::Alert,
            subject: NoticeSubject::Incident {
                project_key: key.to_string(),
                project_name: self.name(key),
                kind: incident.kind,
                container: incident.container.clone(),
                exit_code: incident.exit_code,
                oom: incident.oom,
            },
        }))
    }

    fn close(&mut self, which: impl Fn(&Open) -> bool, now: Ms, out: &mut Vec<Effect>) {
        out.extend(
            self.open.extract_if(.., |open| which(open)).map(|open| Effect::End { id: open.incident.id, at: now }),
        );
    }

    fn resolve(&mut self, key: &str, which: impl Fn(&Open) -> bool, now: Ms, out: &mut Vec<Effect>) {
        let hidden = self.hidden();
        let name = (!hidden).then(|| self.name(key));
        for open in self.open.extract_if(.., |open| which(open)) {
            out.push(Effect::End { id: open.incident.id, at: now });
            if let Some(project_name) = &name {
                out.push(Effect::Notify(Notice {
                    at: now,
                    state: NoticeState::Recovered,
                    subject: NoticeSubject::Incident {
                        project_key: key.to_string(),
                        project_name: project_name.clone(),
                        kind: open.incident.kind,
                        container: open.incident.container,
                        exit_code: open.incident.exit_code,
                        oom: open.incident.oom,
                    },
                }));
            }
        }
    }

    fn end_minute(&mut self, at: Ms) -> Option<Minute> {
        let sum = std::mem::take(&mut self.sum);
        if sum.count == 0 {
            return None;
        }
        let ms = (!sum.ms.is_empty()).then(|| median(sum.ms.into_iter()));
        let minute = Minute { at, mem: sum.mem / sum.count, cpu: sum.cpu / sum.count as f32, ms, slow: sum.slow };
        self.history.push_back((at, minute.mem));
        while self.history.front().is_some_and(|(old, _)| at - old > HISTORY) {
            self.history.pop_front();
        }
        Some(minute)
    }

    fn judge_ram(
        &mut self,
        key: &str,
        minute: Minute,
        now: Ms,
        last_id: &mut i64,
        collect: &mut Vec<Effect>,
        out: &mut Vec<Effect>,
    ) {
        let Some(calm) = ram_jump(self.history.make_contiguous(), minute.mem) else {
            self.resolve(key, |open| open.incident.kind == Kind::RamJump, now, out);
            return;
        };
        if !self.has(Kind::RamJump) {
            // starts right after the last normal minute
            let start = calm + MINUTE;
            let was_mem = self.history.iter().find(|(at, _)| *at == calm).map(|(_, mem)| (start, *mem));
            let open = self.begin(key, Kind::RamJump, start, last_id);
            open.was_mem = was_mem;
            collect.push(open.logs_around());
            let saved = open.incident.clone();
            if let Some(notice) = self.alert_notice(key, &saved) {
                out.push(notice);
            }
            out.push(Effect::Save(saved));
        }
    }
}

impl Open {
    fn logs_around(&self) -> Effect {
        let Incident { id, project, start, .. } = &self.incident;
        Effect::CollectLogs { id: *id, project: project.clone(), from: start - LOGS_AROUND, until: start + LOGS_AROUND }
    }
}
