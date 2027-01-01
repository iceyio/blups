use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use futures_util::{StreamExt, stream};
use tokio::sync::watch;
use tokio::time::{Instant, MissedTickBehavior, interval, sleep, sleep_until, timeout};

use super::Shared;
use crate::docker::{Action, Container, DockerError, RunState};
use crate::readings::{read_host, reading};
use crate::speed::check;
use crate::world::{Input, Presence, Snapshot};
use crate::{Ms, now};

const READ_EVERY_WATCHED: Duration = Duration::from_secs(2);
const READ_EVERY_IDLE: Duration = Duration::from_secs(15);
const READS_AT_ONCE: usize = 8;
const CHECK_EVERY: Duration = Duration::from_secs(30);
/// in case we missed an event
const LIST_EVERY: Duration = Duration::from_secs(60);

pub(super) async fn run_events(shared: Arc<Shared>) {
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
                _ = sleep(LIST_EVERY) => shared.relist.notify_one(),
            }
        }
    }
}

fn show(shared: &Shared, containers: Vec<Container>) {
    // update the list first, followers look containers up in it
    shared.listed.send_replace(Arc::new(containers.iter().map(|c| (c.id.clone(), c.clone())).collect()));
    shared.send(Input::Listed(containers));
}

pub(super) async fn run_readings(shared: Arc<Shared>, mut snapshots: watch::Receiver<Arc<Snapshot>>) {
    let mut watchers = shared.watchers.subscribe();
    let mut listed = shared.listed.subscribe();
    let mut read = HashSet::new();
    let mut cpu = None;
    let mut last = Instant::now();
    let mut was_down = false;
    loop {
        let docker_ok = snapshots.borrow_and_update().docker_ok;
        let running: Vec<(String, Option<Ms>)> = listed
            .borrow_and_update()
            .values()
            .filter(|c| c.state == RunState::Running)
            .map(|c| (c.id.clone(), c.started))
            .collect();
        let every = if *watchers.borrow_and_update() > 0 { READ_EVERY_WATCHED } else { READ_EVERY_IDLE };
        let due = read.is_empty() || (docker_ok && was_down) || last.elapsed() >= every;
        if due {
            last = Instant::now();
            match read_host(&shared.config.proc, &shared.config.data, &mut cpu) {
                Ok(host) => shared.send(Input::Host(host)),
                Err(error) if read.is_empty() => eprintln!("blups: can't read this machine's numbers: {error}"),
                Err(_) => {}
            }
        }
        if docker_ok {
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
            was_down = false;
        } else {
            was_down = true;
        }
        tokio::select! {
            _ = sleep_until(last + every) => {}
            _ = watchers.changed() => {}
            _ = listed.changed() => {}
            _ = async { _ = snapshots.wait_for(|s| s.docker_ok).await; }, if !docker_ok => {}
        }
    }
}

pub(super) async fn run_checks(shared: Arc<Shared>, snapshots: watch::Receiver<Arc<Snapshot>>) {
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
        let now = Instant::now();
        let mut due = HashMap::new();
        for p in snapshot.projects.iter().filter(|p| p.presence == Presence::Running) {
            let Some(url) = p.speed.url.as_ref().or(p.speed.guess.as_ref()) else { continue };
            let id = (p.key.clone(), url.clone());
            // spread out new checks
            let first = now + Duration::from_millis(700 * (due.len() as u64 % 40));
            let at = next.get(&id).copied().unwrap_or(first);
            if at > now {
                due.insert(id, at);
                continue;
            }
            due.insert(id, now + CHECK_EVERY);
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
