use std::sync::Arc;

use tokio::sync::mpsc::UnboundedReceiver;

use super::Shared;
use crate::docker::LogLine;
use crate::model::{Incident, Minute, Settings};
use crate::store::{Store, StoreError};
use crate::world::Input;
use crate::{Ms, now};

const DAY: Ms = 24 * 60 * 60_000;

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
    let mut failing = false;
    while let Some(first) = queue.recv().await {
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
}
