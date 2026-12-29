//! connects `World` to docker, the host and the url checks
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{StreamExt, stream};
use reqwest::Client;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{Notify, broadcast, oneshot, watch};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{Instant, MissedTickBehavior, interval, sleep, sleep_until, timeout};

use crate::config::Config;
use crate::docker::{Action, Container, Decoder, Docker, DockerError, LogLine, LogQuery, RunState};
use crate::project::group_key;
use crate::readings::{read_host, reading};
use crate::speed::{check, client};
use crate::store::{Incident, Kind, Settings, Store, StoreError};
use crate::tails::Tail;
use crate::world::{Check, Effect, Input, Presence, Snapshot, World};
use crate::{Ms, now};

const MINUTE: Ms = 60_000;
const DAY: Ms = 24 * 60 * MINUTE;
const WATCHED: Duration = Duration::from_secs(2);
const CALM: Duration = Duration::from_secs(15);
const READS_AT_ONCE: usize = 8;
const CHECK_EVERY: Duration = Duration::from_secs(30);
/// docker writes the last log lines shortly after the die event
const LAST_WORDS: Duration = Duration::from_millis(500);
const INCIDENT_LINES: usize = 500;
/// in case we missed an event
const LIST_ANYWAY: Duration = Duration::from_secs(60);

type Containers = Arc<HashMap<String, Container>>;

#[derive(Clone)]
pub struct Handle {
    pub snapshots: watch::Receiver<Arc<Snapshot>>,
    shared: Arc<Shared>,
}

struct Shared {
    docker: Docker,
    store: Store,
    client: Client,
    config: Config,
    messages: UnboundedSender<Message>,
    keep: UnboundedSender<Keep>,
    listed: watch::Sender<Containers>,
    watchers: watch::Sender<usize>,
    relist: Notify,
    /// container id -> (name, last lines)
    tails: Mutex<HashMap<String, (String, Tail)>>,
}

enum Message {
    Input(Input),
    Known(oneshot::Sender<Vec<(String, String, bool)>>),
}

/// db writes, done in order
enum Keep {
    Effect(Effect),
    Lines(i64, Vec<LogLine>),
    Usual(String),
    Tidy,
}

/// dropping it closes the docker streams
pub struct Following {
    /// slow readers get `Lagged`
    pub lines: broadcast::Receiver<LogLine>,
    _streams: JoinSet<()>,
}

#[derive(Debug, Default)]
pub struct Logs {
    pub lines: Vec<LogLine>,
    pub unreadable: Vec<Unreadable>,
    /// there are newer lines than `limit` allowed
    pub more: bool,
}

/// the logging driver can't be read
#[derive(Debug, serde::Serialize)]
pub struct Unreadable {
    pub container: String,
    pub driver: String,
}

#[derive(Debug, serde::Serialize)]
pub struct Elsewhere {
    pub key: String,
    pub name: String,
    pub hidden: bool,
    pub gone: bool,
}

/// readings run every 2s while this exists
pub struct Watching(Arc<Shared>);

impl Drop for Watching {
    fn drop(&mut self) {
        self.0.watchers.send_modify(|count| *count -= 1);
    }
}

pub async fn start(config: Config, docker: Docker, store: Store) -> Handle {
    // fails on a full disk, they stay open then
    _ = store.end_left_open();
    let last_id = store.last_incident().unwrap_or(0);
    let (messages, inbox) = unbounded_channel();
    let (keep, to_keep) = unbounded_channel();
    let shared = Arc::new(Shared {
        docker,
        store,
        client: client().expect("build the http client"),
        config,
        messages,
        keep,
        listed: watch::Sender::default(),
        watchers: watch::Sender::default(),
        relist: Notify::new(),
        tails: Mutex::default(),
    });
    let world = World::new(last_id);
    let (publish, snapshots) = watch::channel(Arc::new(world.snapshot(now())));
    tokio::spawn(run_world(shared.clone(), world, inbox, publish));
    tokio::spawn(run_keeper(shared.clone(), to_keep));
    tokio::spawn(run_events(shared.clone()));
    tokio::spawn(run_readings(shared.clone()));
    tokio::spawn(run_checks(shared.clone(), snapshots.clone()));
    Handle { snapshots, shared }
}

impl Shared {
    fn send(&self, input: Input) {
        _ = self.messages.send(Message::Input(input));
    }

    fn keep(&self, work: Keep) {
        _ = self.keep.send(work);
    }

    fn containers_of(&self, project: &str) -> Vec<Container> {
        self.listed.borrow().values().filter(|c| group_key(c) == project).cloned().collect()
    }

    /// stops when `each` returns false
    async fn read(
        &self,
        c: &Container,
        query: LogQuery,
        mut each: impl FnMut(LogLine) -> bool,
    ) -> Result<(), DockerError> {
        let mut bytes = Box::pin(self.docker.logs(&c.id, query).await?);
        let mut decoder = Decoder::new(c.name.clone(), c.tty);
        while let Some(piece) = bytes.next().await {
            if !decoder.feed(&piece?).into_iter().all(&mut each) {
                return Ok(());
            }
        }
        decoder.finish().into_iter().all(&mut each);
        Ok(())
    }
}

async fn run_world(
    shared: Arc<Shared>,
    mut world: World,
    mut inbox: UnboundedReceiver<Message>,
    publish: watch::Sender<Arc<Snapshot>>,
) {
    let mut second = interval(Duration::from_secs(1));
    second.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut followers: HashMap<String, JoinHandle<()>> = HashMap::new();
    let mut seconds = 0u64;
    loop {
        let input = tokio::select! {
            message = inbox.recv() => match message {
                Some(Message::Input(input)) => input,
                Some(Message::Known(answer)) => {
                    _ = answer.send(world.known());
                    continue;
                }
                None => return,
            },
            _ = second.tick() => Input::Tick,
        };
        if matches!(input, Input::Tick) {
            seconds += 1;
            if seconds % 300 == 0 {
                world.known().into_iter().for_each(|(key, ..)| shared.keep(Keep::Usual(key)));
            }
            if seconds % 3600 == 1 {
                shared.keep(Keep::Tidy);
            }
        }
        // these come in bursts, the next tick publishes them
        let quiet = matches!(input, Input::Read { .. } | Input::Host(_) | Input::Usual { .. } | Input::Past { .. });
        for effect in world.apply(input, now()) {
            match effect {
                Effect::Relist => shared.relist.notify_one(),
                Effect::Follow(id) => {
                    let follower = tokio::spawn(follow_tail(shared.clone(), id.clone()));
                    if let Some(old) = followers.insert(id, follower) {
                        old.abort();
                    }
                }
                Effect::Unfollow(id) => {
                    if let Some(old) = followers.remove(&id) {
                        old.abort();
                    }
                    shared.tails.lock().unwrap().remove(&id);
                }
                Effect::CollectLogs { id, project, from, until } => {
                    tokio::spawn(collect_logs(shared.clone(), id, project, from, until));
                }
                Effect::Save(incident) => {
                    if incident.kind == Kind::Crash && incident.count == 1 {
                        tokio::spawn(collect_last_words(shared.clone(), incident.clone()));
                    }
                    shared.keep(Keep::Effect(Effect::Save(incident)));
                }
                stored => shared.keep(Keep::Effect(stored)),
            }
        }
        if !quiet {
            publish.send_replace(Arc::new(world.snapshot(now())));
        }
    }
}

async fn follow_tail(shared: Arc<Shared>, id: String) {
    let Some(container) = shared.listed.borrow().get(&id).cloned() else { return };
    let last = {
        let mut tails = shared.tails.lock().unwrap();
        let (_, tail) = tails.entry(id.clone()).or_insert_with(|| (container.name.clone(), Tail::new()));
        tail.lines().last().map(|line| line.at)
    };
    let mut query = LogQuery { follow: true, tail: Some(200), since: last.map(|at| at + 1), until: None };
    loop {
        let read = shared.read(&container, query, |line| {
            query.since = Some(line.at + 1);
            if let Some((_, tail)) = shared.tails.lock().unwrap().get_mut(&id) {
                tail.push(line);
            }
            true
        });
        if let Err(DockerError::Status(_) | DockerError::Bad(_)) = read.await {
            return;
        }
        // container ended or the stream was cut
        sleep(Duration::from_secs(1)).await;
    }
}

/// docker may have deleted the logs already
async fn collect_last_words(shared: Arc<Shared>, incident: Incident) {
    sleep(LAST_WORDS).await;
    let name = incident.container.unwrap_or_default();
    let mut lines: Vec<LogLine> = {
        let tails = shared.tails.lock().unwrap();
        tails.values().filter(|(of, _)| *of == name).flat_map(|(_, tail)| tail.lines()).collect()
    };
    if lines.is_empty() {
        let container = shared.listed.borrow().values().find(|c| c.name == name).cloned();
        if let Some(container) = container {
            let query = LogQuery { tail: Some(200), ..Default::default() };
            let read = shared.read(&container, query, |line| {
                lines.push(line);
                true
            });
            _ = read.await;
        }
    }
    lines.sort_by_key(|line| line.at);
    if !lines.is_empty() {
        shared.keep(Keep::Lines(incident.id, lines));
    }
}

async fn collect_logs(shared: Arc<Shared>, id: i64, project: String, from: Ms, until: Ms) {
    let mut lines = Vec::new();
    for container in shared.containers_of(&project) {
        let mut near = Around::new((from + until) / 2);
        let query = LogQuery { since: Some(from), until: Some(until), ..Default::default() };
        let read = shared.read(&container, query, |line| {
            near.push(line);
            true
        });
        _ = read.await;
        lines.extend(near.lines());
    }
    lines.sort_by_key(|line| line.at);
    let mut near = Around::new((from + until) / 2);
    lines.into_iter().for_each(|line| near.push(line));
    shared.keep(Keep::Lines(id, near.lines()));
}

/// closest lines to `moment`, half before and half after
struct Around {
    moment: Ms,
    before: VecDeque<LogLine>,
    after: Vec<LogLine>,
}

impl Around {
    fn new(moment: Ms) -> Self {
        Self { moment, before: VecDeque::new(), after: Vec::new() }
    }

    fn push(&mut self, line: LogLine) {
        if line.at < self.moment {
            if self.before.len() == INCIDENT_LINES / 2 {
                self.before.pop_front();
            }
            self.before.push_back(line);
        } else if self.after.len() < INCIDENT_LINES / 2 {
            self.after.push(line);
        }
    }

    fn lines(self) -> Vec<LogLine> {
        self.before.into_iter().chain(self.after).collect()
    }
}

async fn run_keeper(shared: Arc<Shared>, mut work: UnboundedReceiver<Keep>) {
    let mut failing = false;
    while let Some(work) = work.recv().await {
        let worker = shared.clone();
        let done = tokio::task::spawn_blocking(move || keep(&worker, work)).await;
        let failed = !matches!(done, Ok(Ok(())));
        if failed && !failing {
            // usually a full disk, keep running without history
            eprintln!(
                "blups: can't save history: {}",
                done.map_or_else(|e| e.to_string(), |r| r.unwrap_err().to_string())
            );
        }
        failing = failed;
    }
}

fn keep(shared: &Shared, work: Keep) -> Result<(), StoreError> {
    let store = &shared.store;
    match work {
        Keep::Effect(Effect::Load(project)) => {
            // the project only shows up once it has settings, so always send some
            let settings = store.settings(&project).unwrap_or_default();
            shared.send(Input::Settings { settings: with_color(store, &project, settings), project: project.clone() });
            let minutes = store.minutes(&project, now() - DAY)?;
            shared.send(Input::Past { project: project.clone(), minutes });
            shared.send(Input::Usual { usual: store.usual(&project)?, project });
            Ok(())
        }
        Keep::Effect(Effect::Save(incident)) => store.save_incident(&incident),
        Keep::Effect(Effect::End { id, at }) => store.end_incident(id, at),
        Keep::Effect(Effect::WriteMinute { project, minute }) => store.add_minute(&project, &minute),
        Keep::Effect(Effect::ForgetSpeed(project)) => store.forget_speed(&project),
        Keep::Effect(_) => Ok(()),
        Keep::Lines(id, lines) => store.set_lines(id, &lines),
        Keep::Usual(project) => {
            shared.send(Input::Usual { usual: store.usual(&project)?, project });
            Ok(())
        }
        Keep::Tidy => store.tidy(now()),
    }
}

fn with_color(store: &Store, project: &str, settings: Settings) -> Settings {
    let color = settings.color.or_else(|| store.palette(project).ok());
    Settings { color, ..settings }
}

async fn run_events(shared: Arc<Shared>) {
    // none = unknown, so only a missing docker gets reported at startup
    let mut up = None;
    let mut since = None;
    let mut wait = 1;
    loop {
        let (began, from) = (now(), since);
        let connect = async {
            shared.docker.version().await?;
            let events = shared.docker.events(from).await?;
            Ok::<_, DockerError>((events, shared.docker.list().await?))
        };
        let mut connect = Box::pin(connect);
        // while docker restarts, systemd accepts the connection but nothing answers
        let connected = match timeout(Duration::from_secs(3), &mut connect).await {
            Ok(connected) => connected,
            Err(_) => {
                if up == Some(true) {
                    shared.send(Input::DockerUp(false));
                    up = Some(false);
                }
                connect.await
            }
        };
        let (events, containers) = match connected {
            Ok(connected) => connected,
            Err(error) => {
                if up != Some(false) {
                    eprintln!("blups: {error}");
                    shared.send(Input::DockerUp(false));
                    up = Some(false);
                }
                sleep(Duration::from_secs(wait)).await;
                wait = (wait * 2).min(30);
                continue;
            }
        };
        wait = 1;
        if up != Some(true) {
            shared.send(Input::DockerUp(true));
            up = Some(true);
        }
        show(&shared, containers);
        since = since.or(Some(began));

        let mut events = Box::pin(events);
        loop {
            tokio::select! {
                event = events.next() => match event {
                    Some(Ok(event)) => {
                        since = Some(event.at + 1);
                        if event.action == Action::Update {
                            shared.docker.forget(&event.id);
                        }
                        shared.send(Input::Event(event));
                    }
                    Some(Err(DockerError::Bad(_))) => {}
                    Some(Err(_)) | None => break,
                },
                _ = shared.relist.notified() => {
                    // `compose up` sends a lot of events
                    sleep(Duration::from_millis(100)).await;
                    let Ok(containers) = shared.docker.list().await else { break };
                    show(&shared, containers);
                }
                _ = sleep(LIST_ANYWAY) => shared.relist.notify_one(),
            }
        }
    }
}

fn show(shared: &Shared, containers: Vec<Container>) {
    // update the list first, followers look containers up in it
    shared.listed.send_replace(Arc::new(containers.iter().map(|c| (c.id.clone(), c.clone())).collect()));
    shared.send(Input::Listed(containers));
}

async fn run_readings(shared: Arc<Shared>) {
    let mut watchers = shared.watchers.subscribe();
    let mut listed = shared.listed.subscribe();
    let mut read = HashSet::new();
    let mut cpu = None;
    let mut last = Instant::now();
    loop {
        let running: Vec<(String, Option<Ms>)> = listed
            .borrow_and_update()
            .values()
            .filter(|c| c.state == RunState::Running)
            .map(|c| (c.id.clone(), c.started))
            .collect();
        let every = if *watchers.borrow_and_update() > 0 { WATCHED } else { CALM };
        let due = read.is_empty() || last.elapsed() >= every;
        if due {
            last = Instant::now();
            match read_host(&shared.config.proc, &shared.config.data, &mut cpu) {
                Ok(host) => shared.send(Input::Host(host)),
                Err(error) if read.is_empty() => eprintln!("blups: can't read this machine's numbers: {error}"),
                Err(_) => {}
            }
        }
        // new containers don't wait for the next round
        let ids: Vec<_> = running.iter().filter(|run| due || !read.contains(*run)).map(|(id, _)| id).collect();
        stream::iter(ids)
            .for_each_concurrent(READS_AT_ONCE, async |id| {
                if let Ok(raw) = shared.docker.stats(id).await {
                    shared.send(Input::Read { id: id.clone(), reading: reading(&raw) });
                }
            })
            .await;
        read = running.into_iter().collect();
        tokio::select! {
            _ = sleep_until(last + every) => {}
            _ = watchers.changed() => {}
            _ = listed.changed() => {}
        }
    }
}

async fn run_checks(shared: Arc<Shared>, snapshots: watch::Receiver<Arc<Snapshot>>) {
    // (project, url) -> next check
    let mut next: HashMap<(String, String), Instant> = HashMap::new();
    let mut second = interval(Duration::from_secs(1));
    second.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        second.tick().await;
        let snapshot = snapshots.borrow().clone();
        if !snapshot.docker_ok {
            continue;
        }
        let mut due = HashMap::new();
        for p in snapshot.projects.iter().filter(|p| p.presence == Presence::Running) {
            let Some(url) = p.speed.url.as_ref().or(p.speed.guess.as_ref()) else { continue };
            let id = (p.key.clone(), url.clone());
            // spread out new checks
            let first = Instant::now() + Duration::from_millis(700 * (due.len() as u64 % 40));
            let at = next.get(&id).copied().unwrap_or(first);
            if at > Instant::now() {
                due.insert(id, at);
                continue;
            }
            due.insert(id, at + CHECK_EVERY);
            let (shared, project, url) = (shared.clone(), p.key.clone(), url.clone());
            let guessed = p.speed.guessed;
            tokio::spawn(async move {
                let result = check(&shared.client, &url, guessed).await;
                shared.send(Input::Checked { project, url, result });
            });
        }
        next = due;
    }
}

impl Handle {
    pub fn watching(&self) -> Watching {
        self.shared.watchers.send_modify(|count| *count += 1);
        Watching(self.shared.clone())
    }

    /// `from`: first `limit` lines after it. `before`: last `limit` lines before it. both: last `limit` in between
    pub async fn logs(
        &self,
        project: &str,
        from: Option<Ms>,
        before: Option<Ms>,
        limit: usize,
    ) -> Result<Logs, DockerError> {
        let mut logs = Logs::default();
        for c in self.shared.containers_of(project) {
            match self.lines_of(&c, from, before, limit).await {
                Ok(lines) => logs.lines.extend(lines),
                Err(DockerError::Status(404)) => {}
                Err(DockerError::Status(500 | 501)) => {
                    logs.unreadable.push(Unreadable { container: c.name, driver: c.log_driver });
                }
                Err(error) => return Err(error),
            }
        }
        logs.lines.sort_by_key(|line| line.at);
        if from.is_some() && before.is_none() {
            logs.more = logs.lines.len() > limit;
            logs.lines.truncate(limit);
        } else {
            logs.lines.drain(..logs.lines.len().saturating_sub(limit));
        }
        Ok(logs)
    }

    async fn lines_of(
        &self,
        c: &Container,
        from: Option<Ms>,
        before: Option<Ms>,
        limit: usize,
    ) -> Result<VecDeque<LogLine>, DockerError> {
        let mut lines = VecDeque::new();
        if let Some(from) = from {
            let query = LogQuery { since: Some(from), until: before, ..Default::default() };
            let read = self.shared.read(c, query, |line| {
                if before.is_some_and(|before| line.at >= before) {
                    return false;
                }
                lines.push_back(line);
                // one extra to know if there's more
                if before.is_some() && lines.len() > limit {
                    lines.pop_front();
                }
                lines.len() <= limit
            });
            read.await?;
            return Ok(lines);
        }
        let Some(before) = before else {
            let query = LogQuery { tail: Some(limit as u32), ..Default::default() };
            let read = self.shared.read(c, query, |line| {
                lines.push_back(line);
                true
            });
            read.await?;
            return Ok(lines);
        };
        // docker applies `tail` before `until`, so widen the window until there's enough
        let mut window = 5 * MINUTE;
        loop {
            lines.clear();
            let query = LogQuery { since: Some(before - window), until: Some(before), ..Default::default() };
            let read = self.shared.read(c, query, |line| {
                if line.at < before {
                    lines.push_back(line);
                }
                if lines.len() > limit {
                    lines.pop_front();
                }
                true
            });
            read.await?;
            if lines.len() >= limit || before - window <= c.created {
                return Ok(lines);
            }
            window *= 2;
        }
    }

    /// also picks up containers that join later
    pub async fn follow(&self, project: &str, from: Ms) -> Following {
        let (send, lines) = broadcast::channel(1000);
        let (shared, project) = (self.shared.clone(), project.to_string());
        let mut streams = JoinSet::new();
        streams.spawn(async move {
            let mut listed = shared.listed.subscribe();
            // container id -> start time of the run being read
            let mut runs: HashMap<String, Option<Ms>> = HashMap::new();
            let mut readers = JoinSet::new();
            loop {
                listed.borrow_and_update();
                for c in shared.containers_of(&project) {
                    let known = runs.insert(c.id.clone(), c.started);
                    if known == Some(c.started) {
                        continue;
                    }
                    let since = if known.is_some() { c.started.unwrap_or(from) } else { from };
                    readers.spawn(follow_run(shared.clone(), c, since, send.clone()));
                }
                if listed.changed().await.is_err() {
                    return;
                }
            }
        });
        Following { lines, _streams: streams }
    }

    /// a new url gets checked right away
    pub async fn set(&self, project: &str, settings: Settings) -> Result<Option<Check>, StoreError> {
        let (store, key, new) = (self.shared.store.clone(), project.to_string(), settings.clone());
        let (old, colored) = tokio::task::spawn_blocking(move || {
            let old = store.settings(&key)?;
            store.set_settings(&key, &new)?;
            Ok::<_, StoreError>((old, with_color(&store, &key, new)))
        })
        .await??;
        self.shared.send(Input::Settings { project: project.to_string(), settings: colored });
        let Some(url) = settings.url.filter(|url| old.url.as_ref() != Some(url)) else { return Ok(None) };
        let result = check(&self.shared.client, &url, false).await;
        self.shared.send(Input::Checked { project: project.to_string(), url, result });
        Ok(Some(result))
    }

    pub async fn dismiss(&self, project: &str) {
        self.shared.send(Input::Dismiss(project.to_string()));
    }

    pub async fn with_store<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Store) -> Result<T, StoreError> + Send + 'static,
    ) -> Result<T, StoreError> {
        let store = self.shared.store.clone();
        tokio::task::spawn_blocking(move || work(&store)).await?
    }

    /// hidden projects and removed ones with incidents
    pub async fn elsewhere(&self) -> Vec<Elsewhere> {
        let (ask, answer) = oneshot::channel();
        _ = self.shared.messages.send(Message::Known(ask));
        let known = answer.await.unwrap_or_default();
        let store = self.shared.store.clone();
        tokio::task::spawn_blocking(move || {
            let mut found: BTreeMap<String, Elsewhere> = BTreeMap::new();
            let present: HashSet<String> = known.iter().map(|(key, ..)| key.clone()).collect();
            for (key, name, _) in known.into_iter().filter(|(.., hidden)| *hidden) {
                found.insert(key.clone(), Elsewhere { key, name, hidden: true, gone: false });
            }
            let hidden = store.hidden().unwrap_or_default();
            let troubled = store.projects_with_incidents().unwrap_or_default();
            for key in hidden.iter().chain(&troubled).filter(|key| !present.contains(*key)) {
                let name = store.settings(key).ok().and_then(|s| s.name).unwrap_or_else(|| key.clone());
                let hidden = hidden.contains(key);
                found.insert(key.clone(), Elsewhere { key: key.clone(), name, hidden, gone: true });
            }
            found.into_values().collect()
        })
        .await
        .unwrap_or_default()
    }
}

async fn follow_run(shared: Arc<Shared>, c: Container, since: Ms, send: broadcast::Sender<LogLine>) {
    let mut query = LogQuery { since: Some(since), follow: true, ..Default::default() };
    loop {
        let read = shared.read(&c, query, |line| {
            query.since = Some(line.at + 1);
            send.send(line).is_ok()
        });
        if let Err(DockerError::Status(_) | DockerError::Bad(_)) = read.await {
            return;
        }
        // stop if the run is over, reconnect if it was cut
        let still = |now: &Container| now.state == RunState::Running && now.started == c.started;
        sleep(Duration::from_secs(1)).await;
        if send.receiver_count() == 0 || !shared.listed.borrow().get(&c.id).is_some_and(still) {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_around_a_moment() {
        let line = |at| LogLine { at, container: "web".into(), err: false, text: String::new(), cut: false };
        let mut near = Around::new(1000);
        (0..2000).for_each(|at| near.push(line(at)));
        let kept: Vec<Ms> = near.lines().iter().map(|line| line.at).collect();
        assert_eq!(kept, (750..1250).collect::<Vec<_>>());
    }
}
