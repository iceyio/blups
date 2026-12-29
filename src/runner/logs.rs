use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use tokio::sync::broadcast;
use tokio::task::JoinSet;
use tokio::time::sleep;

use super::db::DbWork;
use super::{Handle, Shared};
use crate::Ms;
use crate::docker::{Container, Decoder, DockerError, LogLine, LogQuery, RunState};
use crate::model::Incident;
use crate::tails::Tail;

const MINUTE: Ms = 60_000;
/// docker writes the last log lines shortly after the die event
const LAST_WORDS: Duration = Duration::from_millis(500);
const INCIDENT_LINES: usize = 500;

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

impl Shared {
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

pub(super) async fn follow_tail(shared: Arc<Shared>, id: String) {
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
pub(super) async fn collect_last_words(shared: Arc<Shared>, incident: Incident) {
    sleep(LAST_WORDS).await;
    let name = incident.container.unwrap_or_default();
    let mut lines: Vec<LogLine> = {
        let tails = shared.tails.lock().unwrap();
        tails.values().filter(|(container, _)| *container == name).flat_map(|(_, tail)| tail.lines()).collect()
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
        shared.queue(DbWork::SaveLines(incident.id, lines));
    }
}

pub(super) async fn collect_logs(shared: Arc<Shared>, id: i64, project: String, from: Ms, until: Ms) {
    let mut lines = Vec::new();
    for container in shared.containers_of(&project) {
        let mut around = LinesAround::new((from + until) / 2);
        let query = LogQuery { since: Some(from), until: Some(until), ..Default::default() };
        let read = shared.read(&container, query, |line| {
            around.push(line);
            true
        });
        _ = read.await;
        lines.extend(around.lines());
    }
    lines.sort_by_key(|line| line.at);
    let mut around = LinesAround::new((from + until) / 2);
    lines.into_iter().for_each(|line| around.push(line));
    shared.queue(DbWork::SaveLines(id, around.lines()));
}

/// closest lines to `moment`, half before and half after
struct LinesAround {
    moment: Ms,
    before: VecDeque<LogLine>,
    after: Vec<LogLine>,
}

impl LinesAround {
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

impl Handle {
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
        let mut around = LinesAround::new(1000);
        (0..2000).for_each(|at| around.push(line(at)));
        let kept: Vec<Ms> = around.lines().iter().map(|line| line.at).collect();
        assert_eq!(kept, (750..1250).collect::<Vec<_>>());
    }
}
