use std::collections::BTreeMap;

use blups::Ms;
use blups::docker::{Action, Container, DockerEvent, Health, RunState};
use blups::model::{Check, Incident, Kind, Minute, Settings, Usual};
use blups::readings::{Host, Reading};
use blups::rules::{Face, Problem, SpeedState};
use blups::world::{Effect, Input, Notice, NoticeState, NoticeSubject, Presence, ProjectNow, World};

const T: Ms = 1_800_000_000_000;
const SECOND: Ms = 1000;
const MINUTE: Ms = 60 * SECOND;
const MB: u64 = 1_000_000;

fn container(id: &str, project: &str) -> Container {
    let labels = [("com.docker.compose.project", project), ("com.docker.compose.service", "web")];
    Container {
        id: id.into(),
        name: format!("{project}-{id}"),
        labels: labels.map(|(k, v)| (k.to_string(), v.to_string())).into(),
        state: RunState::Running,
        exit_code: None,
        health: Health::None,
        mem_limit: None,
        tty: false,
        attach_stdin: false,
        auto_remove: false,
        stop_signal: None,
        log_driver: "json-file".into(),
        created: T - 1000 * MINUTE,
        started: Some(T - 1000 * MINUTE),
    }
}

fn labelled(id: &str, project: &str, label: &str, value: &str) -> Container {
    let mut c = container(id, project);
    c.labels.insert(label.into(), value.into());
    c
}

fn exited(c: Container, code: i64) -> Container {
    Container { state: RunState::Exited, exit_code: Some(code), ..c }
}

struct Sim {
    world: World,
    now: Ms,
    effects: Vec<Effect>,
}

impl Sim {
    /// connected, with an empty store
    fn with(containers: &[Container]) -> Self {
        let mut sim = Self { world: World::new(0), now: T, effects: vec![] };
        sim.send(Input::DockerUp(true));
        sim.list(containers);
        sim
    }

    fn send(&mut self, input: Input) {
        let effects = self.world.apply(input, self.now);
        for effect in &effects {
            if let Effect::Load(project) = effect {
                let input = Input::Settings { project: project.clone(), settings: Settings::default() };
                self.world.apply(input, self.now);
            }
        }
        self.effects.extend(effects);
    }

    fn list(&mut self, containers: &[Container]) {
        self.send(Input::Listed(containers.to_vec()));
    }

    fn event(&mut self, id: &str, action: Action) {
        self.send(Input::Event(DockerEvent { at: self.now, id: id.into(), action }));
    }

    fn mem(&mut self, id: &str, mem: u64) {
        let reading = Reading { mem: Some(mem), cpu_total: 0, cpu_system: 0 };
        self.send(Input::Read { id: id.into(), reading });
    }

    fn check(&mut self, project: &str, ms: Option<u32>, status: u16, guessed: bool) {
        let result = Check { at: self.now, ms, status: ms.map(|_| status), guessed };
        let known = self.all().into_iter().find(|p| p.key == project).map(|p| p.speed);
        let url = known.and_then(|speed| speed.url.or(speed.guess)).unwrap_or_default();
        self.send(Input::Checked { project: project.into(), url, result });
    }

    fn wait(&mut self, time: Ms) {
        let end = self.now + time;
        while self.now < end {
            self.now += SECOND;
            self.send(Input::Tick);
        }
    }

    fn all(&self) -> Vec<ProjectNow> {
        self.world.snapshot(self.now).projects
    }

    fn project(&self, key: &str) -> ProjectNow {
        self.all().into_iter().find(|p| p.key == key).unwrap_or_else(|| panic!("no {key}"))
    }

    fn keys(&self) -> Vec<String> {
        self.all().into_iter().map(|p| p.key).collect()
    }

    fn saves(&self) -> Vec<Incident> {
        self.effects.iter().filter_map(|e| if let Effect::Save(i) = e { Some(i.clone()) } else { None }).collect()
    }

    fn ends(&self) -> Vec<(i64, Ms)> {
        self.effects
            .iter()
            .filter_map(|e| if let Effect::End { id, at } = e { Some((*id, *at)) } else { None })
            .collect()
    }

    fn notices(&self) -> Vec<Notice> {
        self.effects.iter().filter_map(|e| if let Effect::Notify(n) = e { Some(n.clone()) } else { None }).collect()
    }

    /// 30 checks, enough for a usual time
    fn learn(&mut self, project: &str, ms: u32) {
        self.send(Input::Usual { project: project.into(), generation: 0, usual: Usual { ms: Some(ms), checks: 30 } });
        self.check(project, Some(ms), 200, false);
    }
}

fn fell(container: &str) -> Problem {
    Problem::FellOver { container: container.into() }
}

fn gitea() -> Container {
    labelled("a", "gitea", "blups.url", "http://gitea")
}

// coming and going

#[test]
fn new_project_appears() {
    let mut sim = Sim::with(&[container("a", "gitea")]);
    sim.effects.clear();
    sim.event("b", Action::Create);
    sim.event("b", Action::Start);
    assert!(sim.effects.contains(&Effect::Relist));
    sim.list(&[container("a", "gitea"), container("b", "discourse")]);
    assert_eq!(sim.keys(), ["discourse", "gitea"]);
    assert!(sim.effects.contains(&Effect::Load("discourse".into())));
    assert!(sim.effects.contains(&Effect::Follow("b".into())));
    assert!(!sim.effects.contains(&Effect::Follow("a".into())), "already followed");
}

#[test]
fn redeploy_does_not_blink() {
    let mut sim = Sim::with(&[container("a", "gitea"), container("z", "db")]);
    sim.event("a", Action::Destroy);
    sim.list(&[container("z", "db")]);
    for _ in 0..20 {
        sim.wait(SECOND);
        assert_eq!(sim.keys(), ["db", "gitea"]);
    }
    sim.list(&[Container { started: Some(sim.now), ..container("b", "gitea") }, container("z", "db")]);
    sim.wait(MINUTE);
    assert_eq!(sim.project("gitea").presence, Presence::Running);
}

#[test]
fn removed_leaves_after_30s() {
    let mut sim = Sim::with(&[container("a", "gitea")]);
    sim.event("a", Action::Destroy);
    sim.wait(29 * SECOND);
    assert_eq!(sim.keys(), ["gitea"]);
    sim.wait(2 * SECOND);
    assert!(sim.keys().is_empty());
    assert!(sim.effects.contains(&Effect::Unfollow("a".into())));
}

#[test]
fn a_one_off_command_leaves_nothing_behind() {
    // docker run --rm -it alpine
    let shell = Container { labels: BTreeMap::new(), tty: true, auto_remove: true, ..container("a", "x") };
    let run = labelled("r", "gitea", "com.docker.compose.oneoff", "True");
    let mut sim = Sim::with(&[shell, run, container("b", "gitea")]);
    assert_eq!(sim.keys(), ["gitea", "x-a"]);
    for id in ["a", "r"] {
        sim.event(id, Action::Die { exit_code: 127 });
        sim.event(id, Action::Destroy);
    }
    assert_eq!(sim.keys(), ["gitea"]);
    assert_eq!(sim.project("gitea").problems, []);
    assert!(sim.saves().is_empty());
}

#[test]
fn a_new_start_is_followed_again() {
    let mut sim = Sim::with(&[container("a", "gitea")]);
    sim.effects.clear();
    sim.event("a", Action::Start);
    sim.list(&[Container { started: Some(T + 1), ..container("a", "gitea") }]);
    assert!(sim.effects.contains(&Effect::Follow("a".into())));
}

#[test]
fn a_missed_end_is_let_go() {
    let gone = |sim: &Sim| sim.effects.iter().filter(|e| **e == Effect::Unfollow("a".into())).count();
    let mut sim = Sim::with(&[container("a", "gitea")]);
    sim.list(&[exited(container("a", "gitea"), 0)]);
    sim.wait(MINUTE);
    assert_eq!(gone(&sim), 1);

    let mut sim = Sim::with(&[container("a", "gitea")]);
    sim.send(Input::DockerUp(false));
    sim.send(Input::DockerUp(true));
    sim.list(&[exited(container("a", "gitea"), 0)]);
    sim.wait(MINUTE);
    assert_eq!(gone(&sim), 1);
}

// ram

#[test]
fn system_is_the_rest() {
    let mut hidden = labelled("h", "secret", "blups.hide", "true");
    hidden.name = "h".into();
    let mut sim = Sim::with(&[container("a", "gitea"), container("b", "discourse"), hidden]);
    sim.mem("a", 1400);
    sim.mem("b", 960);
    sim.mem("h", 100);
    sim.send(Input::Host(Host { mem_total: 4000, mem_available: 1300, ..Default::default() }));
    assert_eq!(sim.world.snapshot(T).system_mem, 340);
    assert_eq!(sim.keys(), ["discourse", "gitea"]);
    sim.mem("b", 5000);
    assert_eq!(sim.world.snapshot(T).system_mem, 0);
}

#[test]
fn numbers_come_from_the_containers() {
    let limited = Container { mem_limit: Some(1000), ..container("b", "gitea") };
    let mut sim = Sim::with(&[container("a", "gitea"), limited]);
    for (id, mem, cpu_total) in [("a", 100, 0), ("b", 200, 0), ("a", 150, 50), ("b", 250, 25)] {
        let reading = Reading { mem: Some(mem), cpu_total, cpu_system: cpu_total * 4 };
        sim.send(Input::Read { id: id.into(), reading });
    }
    let gitea = sim.project("gitea");
    assert_eq!((gitea.mem, gitea.cpu), (400, 50.0));
    let of: Vec<_> = gitea.containers.iter().map(|c| (c.name.as_str(), c.mem, c.cpu)).collect();
    assert_eq!(of, [("gitea-a", 150, 25.0), ("gitea-b", 250, 25.0)]);
    sim.event("a", Action::Kill { signal: "15".into() });
    sim.event("a", Action::Die { exit_code: 143 });
    assert_eq!(sim.project("gitea").mem, 250);
}

#[test]
fn mem_unknown_when_no_container_reports() {
    let mut sim = Sim::with(&[container("a", "gitea"), container("b", "discourse")]);
    assert!(sim.world.snapshot(T).mem_known, "nothing read yet");
    for id in ["a", "b"] {
        sim.send(Input::Read { id: id.into(), reading: Reading::default() });
    }
    assert!(!sim.world.snapshot(T).mem_known);
    sim.mem("a", 1);
    assert!(sim.world.snapshot(T).mem_known);
}

#[test]
fn tight_names_the_largest() {
    let mut sim = Sim::with(&[container("a", "gitea"), container("b", "discourse")]);
    sim.mem("a", 2100);
    sim.mem("b", 500);
    let host = |mem_available| Input::Host(Host { mem_total: 4000, mem_available, ..Default::default() });
    sim.send(host(400));
    assert_eq!(sim.project("gitea").problems, []);
    sim.send(host(399));
    assert_eq!(
        (sim.project("gitea").problems, sim.project("gitea").face),
        (vec![Problem::MachineTight], Face::Stuffed)
    );
    assert_eq!(sim.project("discourse").problems, []);
    assert_eq!(sim.world.snapshot(T).headline, "low memory. gitea is using over half of the ram.");
}

#[test]
fn near_limit_over_90_percent() {
    let mut sim = Sim::with(&[Container { mem_limit: Some(1000), ..container("a", "gitea") }]);
    sim.mem("a", 900);
    assert_eq!(sim.project("gitea").problems, []);
    sim.mem("a", 901);
    assert_eq!(sim.project("gitea").problems, [Problem::NearLimit { container: "gitea-a".into() }]);
}

#[test]
fn unhealthy_while_running() {
    let mut sim = Sim::with(&[container("a", "gitea")]);
    sim.event("a", Action::Health(Health::Unhealthy));
    assert_eq!(sim.project("gitea").problems, [Problem::Unhealthy { container: "gitea-a".into() }]);
    sim.event("a", Action::Health(Health::Healthy));
    assert_eq!(sim.project("gitea").problems, []);
}

fn steady(mem: u64, count: i64) -> Input {
    let minutes =
        (1..=count).rev().map(|n| Minute { at: T - n * MINUTE, mem, cpu: 0.0, ms: None, slow: false }).collect();
    Input::Past { project: "gitea".into(), minutes }
}

#[test]
fn ram_marker_is_jump_start() {
    let mut sim = Sim::with(&[container("a", "gitea")]);
    sim.send(steady(540 * MB, 60));
    sim.mem("a", 550 * MB);
    sim.wait(2 * MINUTE);
    assert_eq!(sim.project("gitea").problems, []);
    sim.mem("a", 1400 * MB);
    sim.wait(2 * MINUTE);
    let gitea = sim.project("gitea");
    assert_eq!((gitea.problems, gitea.face), (vec![Problem::RamJump], Face::Stuffed));
    // jumped after the second minute
    assert_eq!((gitea.marker, gitea.was_mem), (Some(T + 2 * MINUTE), Some((T + 2 * MINUTE, 550 * MB))));
    let saves = sim.saves();
    assert_eq!((saves.len(), saves[0].kind, saves[0].start), (1, Kind::RamJump, T + 2 * MINUTE));

    sim.mem("a", 540 * MB);
    sim.wait(2 * MINUTE);
    assert_eq!((sim.project("gitea").problems, sim.project("gitea").was_mem), (vec![], None));
    assert_eq!(sim.ends().len(), 1);
}

#[test]
fn one_minute_is_written_per_minute() {
    let mut sim = Sim::with(&[gitea(), exited(container("z", "off"), 0)]);
    sim.mem("a", 100);
    sim.wait(30 * SECOND);
    sim.mem("a", 300);
    for ms in [80, 100, 900] {
        sim.check("gitea", Some(ms), 200, false);
    }
    sim.wait(90 * SECOND);
    let written: Vec<_> = sim
        .effects
        .iter()
        .filter_map(|e| {
            if let Effect::WriteMinute { project, minute } = e { Some((project.as_str(), *minute)) } else { None }
        })
        .collect();
    assert_eq!(written.len(), 2, "one project is running, for two minutes: {written:?}");
    let (project, first) = written[0];
    assert_eq!((project, first.at, first.ms), ("gitea", T, Some(100)));
    assert!((195..=210).contains(&first.mem), "{}", first.mem);
    assert_eq!((written[1].1.at, written[1].1.mem, written[1].1.ms), (T + MINUTE, 300, None));
}

// falling over

#[test]
fn calm_start() {
    let mut sim = Sim::with(&[exited(container("a", "gitea"), 1)]);
    sim.wait(2 * MINUTE);
    let gitea = sim.project("gitea");
    assert_eq!((gitea.presence, gitea.problems, gitea.face), (Presence::Stopped, vec![], Face::Happy));
    assert_eq!(gitea.containers[0].exit_code, Some(1));
    assert!(sim.saves().is_empty());
}

#[test]
fn a_crash_is_noticed_and_a_stop_is_not() {
    let mut sim = Sim::with(&[container("a", "gitea"), container("b", "discourse")]);
    sim.event("a", Action::Oom);
    sim.event("a", Action::Die { exit_code: 137 });
    let gitea = sim.project("gitea");
    assert_eq!((gitea.presence, gitea.face, gitea.problems), (Presence::Fallen, Face::FellOver, vec![fell("gitea-a")]));
    assert_eq!(sim.world.snapshot(sim.now).headline, "gitea crashed just now.");
    let saved = &sim.saves()[0];
    assert_eq!((saved.kind, saved.start, saved.exit_code, saved.oom), (Kind::Crash, T, Some(137), true));
    assert_eq!((saved.project.as_str(), saved.container.as_deref()), ("gitea", Some("gitea-a")));

    sim.event("b", Action::Kill { signal: "15".into() });
    // slow stop, over a minute. docker reports it right before the end
    sim.wait(90 * SECOND);
    sim.event("b", Action::Stop);
    sim.event("b", Action::Die { exit_code: 143 });
    assert_eq!((sim.project("discourse").presence, sim.project("discourse").problems), (Presence::Stopped, vec![]));
    assert_eq!(sim.saves().len(), 1);
}

#[test]
fn a_crash_before_the_first_look_still_counts() {
    let mut sim = Sim::with(&[]);
    sim.event("a", Action::Create);
    sim.event("a", Action::Start);
    sim.event("a", Action::Die { exit_code: 1 });
    sim.list(&[exited(container("a", "gitea"), 1)]);
    assert_eq!(sim.project("gitea").problems, [fell("gitea-a")]);
}

#[test]
fn docker_restart_is_calm() {
    let mut sim = Sim::with(&[gitea(), container("b", "discourse")]);
    sim.learn("gitea", 90);
    sim.mem("a", 77);
    sim.wait(5 * SECOND);
    sim.send(Input::DockerUp(false));
    sim.effects.clear();
    let down = sim.world.snapshot(sim.now);
    assert!(!down.docker_ok);
    assert_eq!((down.projects.len(), down.headline.as_str()), (2, "can't reach docker."));
    // long outage: nothing leaves and failed checks don't count
    for _ in 0..4 {
        sim.wait(30 * SECOND);
        sim.check("gitea", None, 0, false);
    }
    assert_eq!((sim.project("gitea").mem, sim.keys().len()), (77, 2));

    let died = sim.now - SECOND;
    sim.send(Input::DockerUp(true));
    sim.list(&[Container { started: Some(sim.now), ..gitea() }, exited(container("b", "discourse"), 255)]);
    // docker replays an old die event on startup
    let late = DockerEvent { at: died, id: "b".into(), action: Action::Die { exit_code: 255 } };
    sim.send(Input::Event(late));
    sim.wait(2 * MINUTE);
    let snapshot = sim.world.snapshot(sim.now);
    assert!(snapshot.docker_ok && snapshot.projects.iter().all(|p| p.problems.is_empty()), "{snapshot:?}");
    assert_eq!(
        (sim.project("gitea").presence, sim.project("discourse").presence),
        (Presence::Running, Presence::Stopped)
    );
    assert!(sim.saves().is_empty());
    assert!(sim.effects.contains(&Effect::Follow("a".into())), "its log stream ended with docker");
}

#[test]
fn crash_then_removed_stays() {
    let crash = || {
        let mut sim = Sim::with(&[container("a", "gitea")]);
        sim.event("a", Action::Die { exit_code: 1 });
        sim.event("a", Action::Destroy);
        sim.list(&[]);
        sim.wait(5 * MINUTE);
        assert_eq!(
            (sim.project("gitea").presence, sim.project("gitea").problems),
            (Presence::Fallen, vec![fell("gitea-a")])
        );
        sim
    };
    let mut sim = crash();
    sim.send(Input::Dismiss("gitea".into()));
    assert!(sim.keys().is_empty());
    assert_eq!(sim.ends().len(), 1);

    let mut sim = crash();
    sim.list(&[Container { started: Some(sim.now), ..container("b", "gitea") }]);
    assert_eq!(sim.project("gitea").presence, Presence::Running);
}

#[test]
fn dismiss_keeps_a_project_that_still_has_containers() {
    let mut sim = Sim::with(&[container("a", "gitea")]);
    sim.event("a", Action::Die { exit_code: 1 });
    sim.send(Input::Dismiss("gitea".into()));
    assert_eq!((sim.project("gitea").presence, sim.project("gitea").problems), (Presence::Stopped, vec![]));
}

#[test]
fn crash_clears_after_10_minutes_running() {
    // same container, then a replacement
    for id in ["a", "new"] {
        let mut old = container("other", "gitea");
        old.labels.insert("com.docker.compose.service".into(), "db".into());
        let mut sim = Sim::with(&[container("a", "gitea"), container("twin", "gitea"), old.clone()]);
        sim.event("a", Action::Die { exit_code: 1 });
        sim.wait(2 * MINUTE);
        assert_eq!(sim.project("gitea").problems, [fell("gitea-a")], "a twin that never stopped is no replacement");
        let back = Container { started: Some(sim.now), ..container(id, "gitea") };
        sim.list(&[back, container("twin", "gitea"), old]);
        sim.wait(10 * MINUTE - SECOND);
        assert_eq!(sim.project("gitea").problems, [fell("gitea-a")]);
        sim.wait(2 * SECOND);
        assert_eq!(sim.project("gitea").problems, []);
        assert_eq!(sim.ends().len(), 1);
    }
}

#[test]
fn restart_loop_is_one_incident() {
    let mut sim = Sim::with(&[container("a", "gitea")]);
    for _ in 0..20 {
        sim.event("a", Action::Start);
        sim.wait(5 * SECOND);
        sim.event("a", Action::Die { exit_code: 1 });
        sim.wait(10 * SECOND);
    }
    let saves = sim.saves();
    assert!(saves.iter().all(|i| i.id == saves[0].id && i.start == saves[0].start));
    assert_eq!(saves.last().unwrap().count, 20);
    assert_eq!(sim.project("gitea").problems, [fell("gitea-a")]);
    assert!(sim.ends().is_empty());
    sim.event("a", Action::Start);
    sim.wait(10 * MINUTE + SECOND);
    assert_eq!(sim.project("gitea").problems, []);
    assert_eq!(sim.ends().len(), 1);
}

// speed

#[test]
fn url_must_work_once() {
    let mut sim = Sim::with(&[gitea()]);
    for _ in 0..3 {
        sim.check("gitea", None, 0, false);
        sim.check("gitea", Some(5), 502, false);
    }
    assert_eq!((sim.project("gitea").speed.state, sim.project("gitea").problems), (SpeedState::Unproven, vec![]));
    sim.check("gitea", Some(5), 404, false);
    assert_eq!(sim.project("gitea").speed.state, SpeedState::Learning);
    let first_failure = sim.now + SECOND;
    sim.wait(SECOND);
    sim.check("gitea", None, 0, false);
    assert_eq!(sim.project("gitea").problems, []);
    sim.wait(30 * SECOND);
    sim.check("gitea", Some(3), 500, false);
    let gitea = sim.project("gitea");
    assert_eq!(
        (gitea.speed.state, gitea.problems, gitea.marker),
        (SpeedState::Down, vec![Problem::NotAnswering], Some(first_failure))
    );
    assert_eq!(sim.saves()[0].kind, Kind::NotAnswering);
    sim.check("gitea", Some(90), 200, false);
    assert_eq!((sim.project("gitea").problems, sim.ends().len()), (vec![], 1));
}

#[test]
fn a_guess_has_to_prove_itself() {
    let guess = labelled("a", "gitea", "traefik.http.routers.r.rule", "Host(`git.example.com`)");
    let mut sim = Sim::with(&[guess]);
    for (ms, status) in [(Some(5), 404), (Some(5), 500), (None, 0), (Some(5), 503)] {
        sim.check("gitea", ms, status, true);
        let speed = sim.project("gitea").speed;
        assert_eq!(
            (speed.state, speed.url, speed.guess.as_deref()),
            (SpeedState::Unproven, None, Some("http://git.example.com"))
        );
    }
    sim.check("gitea", Some(5), 401, true);
    let speed = sim.project("gitea").speed;
    assert_eq!(
        (speed.state, speed.url.as_deref(), speed.guess),
        (SpeedState::Learning, Some("http://git.example.com"), None)
    );
    assert_eq!(Sim::with(&[container("a", "gitea")]).project("gitea").speed.state, SpeedState::NoUrl);
}

#[test]
fn a_stopped_project_owes_no_answer() {
    let mut sim = Sim::with(&[gitea()]);
    sim.learn("gitea", 90);
    sim.event("a", Action::Kill { signal: "15".into() });
    sim.check("gitea", None, 0, false);
    sim.event("a", Action::Die { exit_code: 143 });
    for _ in 0..3 {
        sim.wait(30 * SECOND);
        sim.check("gitea", None, 0, false);
    }
    assert_eq!((sim.project("gitea").presence, sim.project("gitea").problems), (Presence::Stopped, vec![]));
    // something else answers now, like a proxy
    sim.check("gitea", Some(5), 200, false);
    assert_eq!(sim.project("gitea").speed.ms, None);
}

#[test]
fn a_paused_project_owes_no_answer() {
    let mut sim = Sim::with(&[gitea(), container("db", "gitea")]);
    sim.learn("gitea", 90);
    sim.list(&[Container { state: RunState::Paused, ..gitea() }, container("db", "gitea")]);
    for _ in 0..3 {
        sim.wait(30 * SECOND);
        sim.check("gitea", None, 0, false);
    }
    assert_eq!(sim.project("gitea").problems, []);
    sim.list(&[gitea(), container("db", "gitea")]);
    sim.check("gitea", None, 0, false);
    sim.check("gitea", None, 0, false);
    assert_eq!(sim.project("gitea").problems, [Problem::NotAnswering]);
}

#[test]
fn stored_times_are_proof() {
    let mut sim = Sim::with(&[gitea()]);
    sim.send(Input::Usual { project: "gitea".into(), generation: 0, usual: Usual { ms: Some(90), checks: 500 } });
    sim.check("gitea", None, 0, false);
    sim.check("gitea", None, 0, false);
    assert_eq!(sim.project("gitea").problems, [Problem::NotAnswering]);
}

#[test]
fn learning_until_30_checks() {
    let mut sim = Sim::with(&[gitea()]);
    sim.send(Input::Usual { project: "gitea".into(), generation: 0, usual: Usual { ms: Some(90), checks: 27 } });
    for _ in 0..2 {
        sim.check("gitea", Some(900), 200, false);
        assert_eq!(sim.project("gitea").speed.state, SpeedState::Learning);
    }
    sim.check("gitea", Some(900), 200, false);
    assert_eq!((sim.project("gitea").speed.state, sim.project("gitea").speed.usual), (SpeedState::Slow, Some(90)));
}

#[test]
fn slow_marker_is_first_slow_check() {
    let mut sim = Sim::with(&[gitea()]);
    sim.learn("gitea", 90);
    // one slow check doesn't count
    let mut began = 0;
    for ms in [900, 91, 92, 800, 820, 810] {
        sim.wait(30 * SECOND);
        if ms == 800 {
            assert_eq!(sim.project("gitea").speed.state, SpeedState::Fine);
            began = sim.now;
        }
        sim.check("gitea", Some(ms), 200, false);
    }
    let gitea = sim.project("gitea");
    assert_eq!((gitea.speed.state, gitea.speed.ms, gitea.marker), (SpeedState::Slow, Some(810), Some(began)));
    assert_eq!((gitea.problems, gitea.face), (vec![Problem::Slow], Face::Sleepy));
    assert_eq!((sim.saves().len(), sim.saves()[0].start), (1, began));
    for _ in 0..2 {
        sim.check("gitea", Some(90), 200, false);
    }
    assert_eq!((sim.project("gitea").speed.state, sim.ends().len()), (SpeedState::Fine, 1));
}

#[test]
fn marker_is_of_the_most_serious() {
    let mut sim = Sim::with(&[gitea()]);
    sim.learn("gitea", 90);
    for _ in 0..3 {
        sim.wait(30 * SECOND);
        sim.check("gitea", Some(800), 200, false);
    }
    let slow = sim.project("gitea").marker;
    sim.wait(SECOND);
    sim.event("a", Action::Die { exit_code: 1 });
    let gitea = sim.project("gitea");
    assert_eq!((gitea.problems, gitea.marker), (vec![fell("gitea-a"), Problem::Slow], Some(sim.now)));
    assert_ne!(slow, gitea.marker);
}

#[test]
fn incident_logs_wait() {
    let mut sim = Sim::with(&[gitea()]);
    sim.learn("gitea", 90);
    let began = sim.now + 30 * SECOND;
    for _ in 0..3 {
        sim.wait(30 * SECOND);
        sim.check("gitea", Some(800), 200, false);
    }
    let collects =
        |sim: &Sim| sim.effects.iter().filter(|e| matches!(e, Effect::CollectLogs { .. })).cloned().collect::<Vec<_>>();
    sim.wait(began + 2 * MINUTE - SECOND - sim.now);
    assert!(collects(&sim).is_empty());
    sim.wait(MINUTE);
    let (from, until) = (began - 2 * MINUTE, began + 2 * MINUTE);
    assert_eq!(collects(&sim), [Effect::CollectLogs { id: sim.saves()[0].id, project: "gitea".into(), from, until }]);
}

// settings

#[test]
fn the_app_wins_over_labels() {
    let mut sim = Sim::with(&[labelled("a", "gitea", "blups.name", "from label")]);
    assert_eq!((sim.project("gitea").name.as_str(), sim.project("gitea").color), ("from label", 0));
    let mut set = |settings| {
        sim.send(Input::Settings { project: "gitea".into(), settings });
        sim.all().first().map(|p| (p.name.clone(), p.color))
    };
    let own = Settings { name: Some("My Gitea".into()), color: Some(3), ..Default::default() };
    assert_eq!(set(own.clone()), Some(("My Gitea".into(), 3)));
    assert_eq!(set(Settings { hidden: Some(true), ..own }), None);
    assert_eq!(set(Settings::default()), Some(("from label".into(), 0)));
}

#[test]
fn a_new_url_starts_over() {
    let mut sim = Sim::with(&[gitea()]);
    sim.learn("gitea", 90);
    for _ in 0..3 {
        sim.check("gitea", Some(800), 200, false);
    }
    assert_eq!(sim.project("gitea").problems, [Problem::Slow]);
    assert!(!sim.effects.contains(&Effect::ForgetSpeed("gitea".into())));
    let settings = Settings { url: Some("http://web:3000".into()), ..Default::default() };
    sim.send(Input::Settings { project: "gitea".into(), settings: settings.clone() });
    let gitea = sim.project("gitea");
    assert_eq!((gitea.speed.state, gitea.speed.usual, gitea.problems), (SpeedState::Unproven, None, vec![]));
    assert_eq!(sim.effects.iter().filter(|e| **e == Effect::ForgetSpeed("gitea".into())).count(), 1);
    // same url, no change
    sim.check("gitea", Some(5), 200, false);
    sim.send(Input::Settings { project: "gitea".into(), settings });
    assert_eq!(sim.project("gitea").speed.state, SpeedState::Learning);
}

#[test]
fn a_late_answer_from_the_old_url_says_nothing_about_the_new_one() {
    let mut sim = Sim::with(&[gitea()]);
    let settings = Settings { url: Some("http://typo".into()), ..Default::default() };
    sim.send(Input::Settings { project: "gitea".into(), settings });
    let result = Check { at: sim.now, ms: Some(3000), status: Some(200), guessed: false };
    sim.send(Input::Checked { project: "gitea".into(), url: "http://gitea".into(), result });
    sim.check("gitea", None, 0, false);
    sim.check("gitea", None, 0, false);
    let gitea = sim.project("gitea");
    assert_eq!((gitea.speed.state, gitea.speed.ms, gitea.problems), (SpeedState::Unproven, None, vec![]));
}

#[test]
fn a_url_that_vanishes_for_a_moment_is_not_a_new_one() {
    let forgets = |sim: &Sim| sim.effects.iter().filter(|e| matches!(e, Effect::ForgetSpeed(_))).count();
    let mut sim = Sim::with(&[gitea(), container("db", "gitea")]);
    sim.learn("gitea", 90);
    // `docker compose down` goes one by one
    sim.list(&[container("db", "gitea")]);
    assert_eq!((sim.project("gitea").speed.state, forgets(&sim)), (SpeedState::NoUrl, 0));
    sim.list(&[gitea(), container("db", "gitea")]);
    sim.check("gitea", Some(95), 200, false);
    let speed = sim.project("gitea").speed;
    assert_eq!((speed.state, speed.usual, forgets(&sim)), (SpeedState::Fine, Some(90), 0));
    // saving the current url isn't a change
    let mut settings = Settings { url: Some("http://gitea".into()), ..Default::default() };
    sim.send(Input::Settings { project: "gitea".into(), settings: settings.clone() });
    assert_eq!((sim.project("gitea").speed.usual, forgets(&sim)), (Some(90), 0));
    settings.url = Some("http://other".into());
    sim.send(Input::Settings { project: "gitea".into(), settings });
    assert_eq!((sim.project("gitea").speed.usual, forgets(&sim)), (None, 1));
}

#[test]
fn a_replacement_may_have_a_new_time_in_its_name() {
    // coolify puts the deploy time in both names
    let deployed =
        |id: &str, stamp: &str| labelled(id, "gitea", "com.docker.compose.service", &format!("k8s0o4c-{stamp}"));
    let mut sim = Sim::with(&[deployed("a", "20261227T101500")]);
    sim.event("a", Action::Die { exit_code: 1 });
    assert_eq!(sim.project("gitea").face, Face::FellOver);
    sim.event("a", Action::Destroy);
    sim.list(&[Container { started: Some(sim.now), ..deployed("b", "20261228T093000") }]);
    sim.wait(10 * MINUTE + SECOND);
    assert_eq!(sim.project("gitea").problems, []);
}

#[test]
fn a_new_incident_never_takes_the_id_of_a_saved_one() {
    let mut sim = Sim::with(&[container("a", "gitea")]);
    sim.world = World::new(T + 5 * MINUTE);
    sim.send(Input::Host(Host::default()));
    sim.list(&[container("a", "gitea")]);
    sim.send(Input::Settings { project: "gitea".into(), settings: Settings::default() });
    sim.event("a", Action::Die { exit_code: 1 });
    assert_eq!(sim.saves().last().unwrap().id, T + 5 * MINUTE + 1);
}

#[test]
fn docker_down_unfollows_immediately() {
    let mut sim = Sim::with(&[container("a", "gitea"), container("b", "discourse")]);
    sim.effects.clear();
    sim.send(Input::DockerUp(false));
    let mut unfollowed: Vec<_> = sim
        .effects
        .iter()
        .filter_map(|e| if let Effect::Unfollow(id) = e { Some(id.as_str()) } else { None })
        .collect();
    unfollowed.sort();
    assert_eq!(unfollowed, ["a", "b"]);
}

#[test]
fn stale_usual_is_ignored_after_url_change() {
    let mut sim = Sim::with(&[gitea()]);
    sim.learn("gitea", 90);
    let settings = Settings { url: Some("http://web:3000".into()), ..Default::default() };
    sim.send(Input::Settings { project: "gitea".into(), settings });
    sim.send(Input::Usual { project: "gitea".into(), generation: 0, usual: Usual { ms: Some(90), checks: 500 } });
    let speed = sim.project("gitea").speed;
    assert_eq!((speed.state, speed.usual), (SpeedState::Unproven, None));
    sim.send(Input::Usual { project: "gitea".into(), generation: 1, usual: Usual { ms: Some(40), checks: 30 } });
    let speed = sim.project("gitea").speed;
    assert_eq!((speed.state, speed.usual), (SpeedState::Fine, Some(40)));
}

#[test]
fn going_down_while_slow_closes_the_slow_alert() {
    let mut sim = Sim::with(&[gitea()]);
    sim.mem("a", 100);
    sim.learn("gitea", 90);
    for _ in 0..3 {
        sim.wait(30 * SECOND);
        sim.check("gitea", Some(800), 200, false);
    }
    assert_eq!(sim.project("gitea").problems, [Problem::Slow]);
    let slow_id = sim.saves()[0].id;

    sim.wait(30 * SECOND);
    let first_fail = sim.now;
    sim.check("gitea", None, 0, false);
    sim.wait(30 * SECOND);
    sim.check("gitea", None, 0, false);

    assert_eq!(sim.project("gitea").problems, [Problem::NotAnswering]);
    assert!(sim.ends().contains(&(slow_id, first_fail)));

    // let the minute containing the slowdown end before checking downtime minutes
    sim.wait(MINUTE);
    sim.effects.clear();
    sim.wait(MINUTE);
    let written: Vec<_> = sim
        .effects
        .iter()
        .filter_map(|e| if let Effect::WriteMinute { minute, .. } = e { Some(*minute) } else { None })
        .collect();
    assert!(!written.is_empty() && written.iter().all(|m| !m.slow), "{written:?}");

    sim.check("gitea", Some(90), 200, false);
    assert_eq!((sim.project("gitea").speed.state, sim.project("gitea").problems), (SpeedState::Fine, vec![]));
}

#[test]
fn host_disk_alert_and_memory_notifications_use_hysteresis() {
    let mut sim = Sim::with(&[container("a", "gitea"), container("b", "discourse")]);
    sim.mem("a", 500);
    sim.mem("b", 2100);
    sim.effects.clear();

    let host = |mem_available, mem_total, disk_pct| {
        Input::Host(Host { mem_available, mem_total, disk_pct, ..Default::default() })
    };
    sim.send(host(400, 4000, 89.9));
    assert!(!sim.world.snapshot(sim.now).disk_low);
    assert!(sim.notices().is_empty());

    sim.send(host(399, 4000, 91.2));
    let snap = sim.world.snapshot(sim.now);
    assert!(snap.disk_low);
    assert_eq!(snap.headline, "low memory. discourse is using over half of the ram.");
    assert_eq!(
        sim.notices().iter().map(|n| (n.state, n.subject.clone())).collect::<Vec<_>>(),
        [
            (NoticeState::Alert, NoticeSubject::HostDisk { disk_pct: 91 }),
            (
                NoticeState::Alert,
                NoticeSubject::HostMemory { available: 399, total: 4000, top_project: Some("discourse".into()) }
            ),
        ]
    );

    // still inside hysteresis band, no duplicate alert or early recovery
    sim.effects.clear();
    sim.send(host(599, 4000, 85.0));
    assert!(sim.world.snapshot(sim.now).disk_low);
    assert!(sim.notices().is_empty());

    // memory recovered, disk still low -> headline surfaces disk low
    sim.send(host(600, 4000, 86.0));
    let snap = sim.world.snapshot(sim.now);
    assert!(snap.disk_low);
    assert_eq!(snap.headline, "low disk space. 86% used.");
    assert_eq!(sim.notices().len(), 1);
    assert_eq!(sim.notices()[0].state, NoticeState::Recovered);
    assert!(matches!(sim.notices()[0].subject, NoticeSubject::HostMemory { .. }));

    // disk drops below clear threshold
    sim.effects.clear();
    sim.send(host(2000, 4000, 84.9));
    let snap = sim.world.snapshot(sim.now);
    assert!(!snap.disk_low);
    assert_eq!(snap.headline, "no problems detected.");
    assert_eq!(sim.notices().len(), 1);
    assert_eq!(sim.notices()[0].state, NoticeState::Recovered);
    assert_eq!(sim.notices()[0].subject, NoticeSubject::HostDisk { disk_pct: 85 });

    // zero total memory never triggers
    sim.effects.clear();
    sim.send(host(0, 0, 10.0));
    assert!(sim.notices().is_empty());
}

#[test]
fn incident_notifications_dedup_restarts_and_skip_non_recoveries() {
    let mut sim = Sim::with(&[container("a", "gitea")]);
    sim.effects.clear();
    for _ in 0..5 {
        sim.event("a", Action::Start);
        sim.wait(5 * SECOND);
        sim.event("a", Action::Die { exit_code: 1 });
        sim.wait(10 * SECOND);
    }
    let notices = sim.notices();
    assert_eq!(notices.len(), 1, "restart loop notifies once: {notices:?}");
    assert_eq!(notices[0].state, NoticeState::Alert);

    // dismiss does not send recovery
    sim.effects.clear();
    sim.send(Input::Dismiss("gitea".into()));
    assert!(sim.notices().is_empty());

    // recovers after 10 minutes
    sim.event("a", Action::Die { exit_code: 1 });
    sim.effects.clear();
    sim.event("a", Action::Start);
    sim.wait(10 * MINUTE + SECOND);
    let notices = sim.notices();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].state, NoticeState::Recovered);
    assert!(matches!(notices[0].subject, NoticeSubject::Incident { kind: Kind::Crash, .. }));

    // slow -> not answering does not emit a false slow recovery
    let mut sim = Sim::with(&[gitea()]);
    sim.learn("gitea", 90);
    sim.effects.clear();
    for _ in 0..3 {
        sim.wait(30 * SECOND);
        sim.check("gitea", Some(800), 200, false);
    }
    assert_eq!(sim.notices().len(), 1);
    assert_eq!(sim.notices()[0].state, NoticeState::Alert);
    sim.effects.clear();
    sim.check("gitea", None, 0, false);
    sim.check("gitea", None, 0, false);
    assert_eq!(sim.notices().len(), 1);
    assert_eq!(sim.notices()[0].state, NoticeState::Alert);
    assert!(matches!(sim.notices()[0].subject, NoticeSubject::Incident { kind: Kind::NotAnswering, .. }));

    sim.effects.clear();
    sim.check("gitea", Some(90), 200, false);
    assert_eq!(sim.notices().len(), 1);
    assert_eq!(sim.notices()[0].state, NoticeState::Recovered);

    // hidden project suppresses notices
    let mut sim = Sim::with(&[container("a", "gitea")]);
    sim.send(Input::Settings {
        project: "gitea".into(),
        settings: Settings { hidden: Some(true), ..Default::default() },
    });
    sim.effects.clear();
    sim.event("a", Action::Die { exit_code: 1 });
    sim.event("a", Action::Start);
    sim.wait(10 * MINUTE + SECOND);
    assert!(sim.notices().is_empty());
}

#[test]
fn a_slow_crash_loop_notifies_once() {
    let mut sim = Sim::with(&[container("a", "gitea")]);
    sim.effects.clear();
    for _ in 0..50 {
        sim.event("a", Action::Die { exit_code: 1 });
        sim.wait(SECOND);
        sim.event("a", Action::Start);
        sim.wait(70 * SECOND);
    }
    assert_eq!(sim.notices().len(), 1);
    assert_eq!(sim.saves().last().unwrap().count, 50);
}

#[test]
fn a_crash_before_the_settings_arrive_waits_for_them() {
    for (hidden, expected) in [(true, 0), (false, 1)] {
        let mut world = World::new(0);
        world.apply(Input::DockerUp(true), T);
        world.apply(Input::Event(DockerEvent { at: T, id: "a".into(), action: Action::Die { exit_code: 1 } }), T);
        let notices = |effects: Vec<Effect>| effects.iter().filter(|e| matches!(e, Effect::Notify(_))).count();
        assert_eq!(notices(world.apply(Input::Listed(vec![exited(container("a", "gitea"), 1)]), T)), 0);
        let settings = Settings { hidden: Some(hidden), ..Default::default() };
        let input = Input::Settings { project: "gitea".into(), settings };
        assert_eq!(notices(world.apply(input.clone(), T)), expected, "hidden: {hidden}");
        assert_eq!(notices(world.apply(input, T)), 0, "only the first settings send it");
    }
}

#[test]
fn the_page_shows_low_memory_as_long_as_the_alert_is_open() {
    let mut sim = Sim::with(&[container("a", "gitea")]);
    sim.mem("a", 500);
    for (mem_available, low) in [(480, false), (390, true), (480, true), (600, false)] {
        sim.send(Input::Host(Host { mem_available, mem_total: 4000, ..Default::default() }));
        assert_eq!(sim.project("gitea").problems.contains(&Problem::MachineTight), low, "{mem_available}");
    }
}
