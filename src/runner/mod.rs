//! connects `World` to docker, the host and the url checks
mod db;
mod inputs;
mod logs;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::Client;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{Notify, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::{MissedTickBehavior, interval};

use self::db::DbWork;
pub use self::logs::{Following, Logs, Unreadable};
use crate::config::Config;
use crate::docker::{Container, Docker};
use crate::model::{Check, Kind, Settings};
use crate::notify::{self, Channel, TestResult};
use crate::now;
use crate::project::group_key;
use crate::speed::{check, client};
use crate::store::{Store, StoreError};
use crate::tails::Tail;
use crate::world::{Effect, Input, KnownProject, Notice, Snapshot, World};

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
    db: UnboundedSender<DbWork>,
    /// one per channel
    notify: Vec<mpsc::Sender<Notice>>,
    listed: watch::Sender<Containers>,
    watchers: watch::Sender<usize>,
    relist: Notify,
    /// container id -> (name, last lines)
    tails: Mutex<HashMap<String, (String, Tail)>>,
}

enum Message {
    Input(Input),
    Known(oneshot::Sender<Vec<KnownProject>>),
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
    let (db, db_queue) = unbounded_channel();
    let (notify, notify_queues): (Vec<_>, Vec<_>) = Channel::ALL.map(|_| mpsc::channel(64)).into_iter().unzip();
    let shared = Arc::new(Shared {
        docker,
        store,
        client: client().expect("build the http client"),
        config,
        messages,
        db,
        notify,
        listed: watch::Sender::default(),
        watchers: watch::Sender::default(),
        relist: Notify::new(),
        tails: Mutex::default(),
    });
    let world = World::new(last_id);
    let (publish, snapshots) = watch::channel(Arc::new(world.snapshot(now())));
    tokio::spawn(run_world(shared.clone(), world, inbox, publish));
    tokio::spawn(db::run(shared.clone(), db_queue));
    for (channel, queue) in Channel::ALL.into_iter().zip(notify_queues) {
        tokio::spawn(run_notify(shared.clone(), channel, queue));
    }
    tokio::spawn(inputs::run_events(shared.clone()));
    tokio::spawn(inputs::run_readings(shared.clone(), snapshots.clone()));
    tokio::spawn(inputs::run_checks(shared.clone(), snapshots.clone()));
    Handle { snapshots, shared }
}

impl Shared {
    fn send(&self, input: Input) {
        _ = self.messages.send(Message::Input(input));
    }

    fn queue(&self, work: DbWork) {
        _ = self.db.send(work);
    }

    fn containers_of(&self, project: &str) -> Vec<Container> {
        self.listed.borrow().values().filter(|c| group_key(c) == project).cloned().collect()
    }
}

async fn run_notify(shared: Arc<Shared>, channel: Channel, mut queue: mpsc::Receiver<Notice>) {
    while let Some(notice) = queue.recv().await {
        let store = shared.store.clone();
        let config = match tokio::task::spawn_blocking(move || notify::load(&store)).await {
            Ok(Ok(config)) => config,
            Ok(Err(error)) => {
                eprintln!("blups: can't load notification settings: {error}");
                continue;
            }
            Err(error) => {
                eprintln!("blups: notify task failed: {error}");
                continue;
            }
        };
        notify::deliver(&shared.client, &config, channel, &notice).await;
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
            if seconds.is_multiple_of(300) {
                for known in world.known().into_iter().filter(|k| k.has_url) {
                    shared.queue(DbWork::RefreshUsual { project: known.key, generation: known.speed_generation });
                }
            }
            if seconds % 3600 == 1 {
                shared.queue(DbWork::Tidy);
            }
        }
        // these come in bursts, the next tick publishes them
        let quiet = matches!(input, Input::Read { .. } | Input::Host(_) | Input::Usual { .. } | Input::Past { .. });
        for effect in world.apply(input, now()) {
            match effect {
                Effect::Relist => shared.relist.notify_one(),
                Effect::Follow(id) => {
                    let follower = tokio::spawn(logs::follow_tail(shared.clone(), id.clone()));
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
                    tokio::spawn(logs::collect_logs(shared.clone(), id, project, from, until));
                }
                Effect::Save(incident) => {
                    if incident.kind == Kind::Crash && incident.count == 1 {
                        tokio::spawn(logs::collect_last_words(shared.clone(), incident.clone()));
                    }
                    shared.queue(DbWork::SaveIncident(incident));
                }
                Effect::Load(project) => shared.queue(DbWork::LoadProject(project)),
                Effect::End { id, at } => shared.queue(DbWork::EndIncident { id, at }),
                Effect::WriteMinute { project, minute } => shared.queue(DbWork::AddMinute { project, minute }),
                Effect::ForgetSpeed(project) => shared.queue(DbWork::ForgetSpeed(project)),
                Effect::Notify(notice) => {
                    for (channel, queue) in Channel::ALL.into_iter().zip(&shared.notify) {
                        if queue.try_send(notice.clone()).is_err() {
                            eprintln!("blups: notify {}: too many waiting, one alert dropped.", channel.name());
                        }
                    }
                }
            }
        }
        if !quiet {
            publish.send_replace(Arc::new(world.snapshot(now())));
        }
    }
}

impl Handle {
    pub fn watching(&self) -> Watching {
        self.shared.watchers.send_modify(|count| *count += 1);
        Watching(self.shared.clone())
    }

    /// atomically updates stored settings; a new url gets checked right away
    pub async fn update(
        &self,
        project: &str,
        edit: impl FnOnce(&mut Settings) + Send + 'static,
    ) -> Result<Option<Check>, StoreError> {
        let (store, key) = (self.shared.store.clone(), project.to_string());
        let (old, new, palette) = tokio::task::spawn_blocking(move || store.update_settings(&key, edit)).await??;
        let colored = Settings { color: new.color.or(Some(palette)), ..new.clone() };
        self.shared.send(Input::Settings { project: project.to_string(), settings: colored });
        let Some(url) = new.url.filter(|url| old.url.as_ref() != Some(url)) else { return Ok(None) };
        let result = check(&self.shared.client, &url, false).await;
        self.shared.send(Input::Checked { project: project.to_string(), url, result });
        Ok(Some(result))
    }

    pub async fn dismiss(&self, project: &str) {
        self.shared.send(Input::Dismiss(project.to_string()));
    }

    pub async fn test_notifications(&self) -> Result<Result<Vec<TestResult>, &'static str>, StoreError> {
        let config = self.with_store(notify::load).await?;
        Ok(notify::send_test(&self.shared.client, &config).await)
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
            let present: HashSet<String> = known.iter().map(|project| project.key.clone()).collect();
            for KnownProject { key, name, .. } in known.into_iter().filter(|project| project.hidden) {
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
