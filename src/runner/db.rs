use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::{Instant, MissedTickBehavior, interval_at};

use super::Shared;
use crate::docker::LogLine;
use crate::model::{Incident, Minute, Settings};
use crate::store::{Store, StoreError};
use crate::world::Input;
use crate::{Ms, now};

const DAY: Ms = 24 * 60 * 60_000;
const RETRY_WRITABLE: Duration = Duration::from_secs(30);

/// done in order
pub(super) enum DbWork {
    LoadProject(String),
    SaveIncident(Incident),
    EndIncident { id: i64, at: Ms },
    SaveLines(i64, Vec<LogLine>),
    AddMinute { project: String, minute: Minute },
    ForgetSpeed(String),
    RefreshUsual { project: String, generation: u64 },
    Tidy,
}

pub(super) async fn run(shared: Arc<Shared>, mut queue: UnboundedReceiver<DbWork>) {
    let mut failing = shared.store.is_read_only();
    let mut retry = interval_at(Instant::now() + RETRY_WRITABLE, RETRY_WRITABLE);
    retry.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        let first = tokio::select! {
            first = queue.recv() => match first {
                Some(first) => first,
                None => return,
            },
            _ = retry.tick(), if shared.store.is_read_only() => {
                let store = shared.store.clone();
                if tokio::task::spawn_blocking(move || store.try_reopen_writable()).await.unwrap_or(false) {
                    failing = false;
                    eprintln!("blups: the data folder is writable again.");
                }
                continue;
            }
        };
        let mut batch = vec![first];
        while let Ok(more) = queue.try_recv() {
            batch.push(more);
        }
        let worker = shared.clone();
        let done = tokio::task::spawn_blocking(move || handle_batch(&worker, batch)).await;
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

fn handle_batch(shared: &Shared, batch: Vec<DbWork>) -> Result<(), StoreError> {
    let mut minutes: Vec<(String, Minute)> = Vec::new();
    let mut first_err: Option<StoreError> = None;
    let mut record = |res: Result<(), StoreError>| {
        if let Err(err) = res {
            first_err.get_or_insert(err);
        }
    };
    for work in batch {
        match work {
            DbWork::AddMinute { project, minute } => minutes.push((project, minute)),
            other => {
                if !minutes.is_empty() {
                    record(shared.store.add_minutes(&std::mem::take(&mut minutes)));
                }
                record(handle(shared, other));
            }
        }
    }
    if !minutes.is_empty() {
        record(shared.store.add_minutes(&minutes));
    }
    match first_err {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

fn handle(shared: &Shared, work: DbWork) -> Result<(), StoreError> {
    let store = &shared.store;
    match work {
        DbWork::LoadProject(project) => {
            // the project only shows up once it has settings, so always send some
            let settings = store.settings(&project).unwrap_or_default();
            shared.send(Input::Settings { settings: with_color(store, &project, settings), project: project.clone() });
            let minutes = store.minutes(&project, now() - DAY)?;
            shared.send(Input::Past { project: project.clone(), minutes });
            shared.send(Input::Usual { usual: store.usual(&project)?, project, generation: 0 });
            Ok(())
        }
        DbWork::SaveIncident(incident) => store.save_incident(&incident),
        DbWork::EndIncident { id, at } => store.end_incident(id, at),
        DbWork::AddMinute { .. } => unreachable!("batched in handle_batch"),
        DbWork::ForgetSpeed(project) => store.forget_speed(&project),
        DbWork::SaveLines(id, lines) => store.set_lines(id, &lines),
        DbWork::RefreshUsual { project, generation } => {
            shared.send(Input::Usual { usual: store.usual(&project)?, project, generation });
            Ok(())
        }
        DbWork::Tidy => store.tidy(now()),
    }
}

pub(super) fn with_color(store: &Store, project: &str, settings: Settings) -> Settings {
    let color = settings.color.or_else(|| store.palette(project).ok());
    Settings { color, ..settings }
}

#[cfg(test)]
mod tests {
    use tokio::sync::{mpsc, watch};

    use super::*;
    use crate::config::{Config, Endpoint};
    use crate::docker::Docker;
    use crate::speed::client;

    fn shared() -> (tempfile::TempDir, Arc<Shared>, mpsc::UnboundedReceiver<super::super::Message>) {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let (messages, inbox) = mpsc::unbounded_channel();
        let (db, _) = mpsc::unbounded_channel();
        let (notify, _) = mpsc::channel(4);
        let shared = Arc::new(Shared {
            docker: Docker::new(Endpoint::Unix(dir.path().join("docker.sock"))),
            store: Store::open(&data).unwrap(),
            client: client().unwrap(),
            config: Config {
                docker: Endpoint::Unix("/nowhere".into()),
                data,
                proc: "/proc".into(),
                listen: String::new(),
            },
            messages,
            db,
            notify,
            listed: watch::Sender::default(),
            watchers: watch::Sender::default(),
            relist: Default::default(),
            tails: Default::default(),
        });
        (dir, shared, inbox)
    }

    fn minute(at: Ms, ms: Option<u32>) -> Minute {
        Minute { at, mem: 100, cpu: 1.0, ms, slow: false }
    }

    #[test]
    fn flushes_minutes_before_forget_speed() {
        let (_dir, shared, _inbox) = shared();
        let t = 1_800_000_000_000;
        let batch = vec![
            DbWork::AddMinute { project: "gitea".into(), minute: minute(t, Some(100)) },
            DbWork::AddMinute { project: "gitea".into(), minute: minute(t + 60_000, Some(120)) },
            DbWork::ForgetSpeed("gitea".into()),
            DbWork::AddMinute { project: "gitea".into(), minute: minute(t + 120_000, Some(50)) },
        ];
        handle_batch(&shared, batch).unwrap();
        let saved = shared.store.minutes("gitea", 0).unwrap();
        let times: Vec<_> = saved.iter().map(|m| (m.at, m.ms)).collect();
        assert_eq!(times, [(t, None), (t + 60_000, None), (t + 120_000, Some(50))]);
    }

    #[test]
    fn continues_batch_after_write_error() {
        let (dir, shared, mut inbox) = shared();
        let db = rusqlite::Connection::open(dir.path().join("data").join("blups.db")).unwrap();
        db.execute_batch("DROP TABLE minutes").unwrap();
        let batch = vec![
            DbWork::AddMinute { project: "gitea".into(), minute: minute(1, Some(10)) },
            DbWork::LoadProject("gitea".into()),
        ];
        assert!(handle_batch(&shared, batch).is_err());
        let first = inbox.try_recv().unwrap();
        assert!(matches!(first, super::super::Message::Input(Input::Settings { project, .. }) if project == "gitea"));
    }

    #[tokio::test(start_paused = true)]
    async fn recovers_read_only_store_periodically() {
        use std::os::unix::fs::PermissionsExt;

        let is_root = std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|text| {
                text.lines().find(|line| line.starts_with("Uid:"))?.split_whitespace().nth(1).map(|u| u == "0")
            })
            .unwrap_or(false);
        if is_root {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        drop(Store::open(&data).unwrap());

        let db_file = data.join("blups.db");
        std::fs::set_permissions(&db_file, std::fs::Permissions::from_mode(0o400)).unwrap();
        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o500)).unwrap();

        let (messages, _inbox) = mpsc::unbounded_channel();
        let (db, queue) = mpsc::unbounded_channel();
        let (notify, _) = mpsc::channel(4);
        let shared = Arc::new(Shared {
            docker: Docker::new(Endpoint::Unix(dir.path().join("docker.sock"))),
            store: Store::open(&data).unwrap(),
            client: client().unwrap(),
            config: Config {
                docker: Endpoint::Unix("/nowhere".into()),
                data: data.clone(),
                proc: "/proc".into(),
                listen: String::new(),
            },
            messages,
            db,
            notify,
            listed: watch::Sender::default(),
            watchers: watch::Sender::default(),
            relist: Default::default(),
            tails: Default::default(),
        });
        assert!(shared.store.is_read_only());
        tokio::spawn(run(shared.clone(), queue));

        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::set_permissions(&db_file, std::fs::Permissions::from_mode(0o600)).unwrap();

        tokio::time::sleep(RETRY_WRITABLE + Duration::from_secs(1)).await;
        assert!(!shared.store.is_read_only());
        shared.queue(DbWork::AddMinute { project: "gitea".into(), minute: minute(1, Some(10)) });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(shared.store.minutes("gitea", 0).unwrap().len(), 1);
    }
}
