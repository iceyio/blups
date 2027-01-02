use std::collections::{HashMap, HashSet, VecDeque};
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
            around.after.len() < INCIDENT_LINES / 2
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
        for window in [Some(5 * MINUTE), Some(60 * MINUTE), Some(24 * 60 * MINUTE), None] {
            lines.clear();
            let since = window.map(|w| before.saturating_sub(w).max(c.created));
            let query = LogQuery { since, until: Some(before), ..Default::default() };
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
            if lines.len() >= limit || since.is_none_or(|since| since <= c.created) {
                return Ok(lines);
            }
        }
        Ok(lines)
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
                while readers.try_join_next().is_some() {}
                let current = shared.containers_of(&project);
                let live: HashSet<&str> = current.iter().map(|c| c.id.as_str()).collect();
                runs.retain(|id, _| live.contains(id.as_str()));
                for c in current {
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

    #[tokio::test]
    async fn collect_logs_saves_window_and_stops_early() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::UnixListener;
        use tokio::sync::{mpsc, watch};

        use crate::config::{Config, Endpoint};
        use crate::docker::{Container, Docker, Health};
        use crate::project::group_key;
        use crate::speed::client;
        use crate::store::Store;

        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("docker.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let moment: Ms = 1_800_000_000_000;
        let written = Arc::new(AtomicUsize::new(0));
        let sent = written.clone();
        let total = 300 + 250 + 10_000;

        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    let Ok(byte) = stream.read_u8().await else { return };
                    head.push(byte);
                }
                if String::from_utf8_lossy(&head).starts_with("GET /version ") {
                    let body = r#"{"Version":"29","ApiVersion":"1.44","MinAPIVersion":"1.40"}"#;
                    let answer = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len());
                    _ = stream.write_all(answer.as_bytes()).await;
                    continue;
                }
                let answer = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n";
                if stream.write_all(answer.as_bytes()).await.is_err() {
                    return;
                }
                let pad = "x".repeat(512);
                for n in 0..total {
                    let at = moment - 300 + n as Ms;
                    let ts = jiff::Timestamp::from_millisecond(at).unwrap();
                    let line = format!("{ts} line {n} {pad}\n");
                    let mut frame = Vec::with_capacity(8 + line.len());
                    frame.extend([1, 0, 0, 0]);
                    frame.extend((line.len() as u32).to_be_bytes());
                    frame.extend(line.as_bytes());
                    let chunk = format!("{:x}\r\n", frame.len());
                    if stream.write_all(chunk.as_bytes()).await.is_err()
                        || stream.write_all(&frame).await.is_err()
                        || stream.write_all(b"\r\n").await.is_err()
                    {
                        break;
                    }
                    sent.fetch_add(1, Ordering::Relaxed);
                }
                _ = stream.write_all(b"0\r\n\r\n").await;
            }
        });

        let c = Container {
            id: "c1".into(),
            name: "gitea-web-1".into(),
            labels: [("com.docker.compose.project".into(), "gitea".into())].into(),
            state: RunState::Running,
            exit_code: None,
            health: Health::None,
            mem_limit: None,
            tty: false,
            attach_stdin: false,
            auto_remove: false,
            stop_signal: None,
            log_driver: "json-file".into(),
            created: 0,
            started: Some(0),
        };
        let mut listed_map = HashMap::new();
        listed_map.insert(c.id.clone(), c.clone());
        let project = group_key(&c);
        let (messages, _) = mpsc::unbounded_channel();
        let (db, mut db_rx) = mpsc::unbounded_channel();
        let (notify, _) = mpsc::channel(4);
        let (listed, _) = watch::channel(Arc::new(listed_map));
        let (watchers, _) = watch::channel(0);
        let shared = Arc::new(Shared {
            docker: Docker::new(Endpoint::Unix(socket.clone())),
            store: Store::open(&dir.path().join("data")).unwrap(),
            client: client().unwrap(),
            config: Config {
                docker: Endpoint::Unix(socket),
                data: dir.path().join("data"),
                proc: "/proc".into(),
                listen: String::new(),
            },
            messages,
            db,
            notify,
            listed,
            watchers,
            relist: Default::default(),
            tails: Default::default(),
        });

        collect_logs(shared, 42, project, moment - 10_000, moment + 10_000).await;
        match db_rx.recv().await.unwrap() {
            DbWork::SaveLines(42, lines) => {
                assert_eq!(lines.len(), INCIDENT_LINES);
                assert_eq!(lines.first().unwrap().at, moment - 250);
                assert_eq!(lines.last().unwrap().at, moment + 249);
            }
            _ => panic!("expected SaveLines"),
        }
        let sent = written.load(Ordering::Relaxed);
        assert!(sent < total, "expected early stop before sending all {total} lines, sent {sent}");
    }
}
