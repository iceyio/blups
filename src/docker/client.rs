//! all docker requests go through `Path`, so only these seven get requests are possible
use std::collections::HashMap;
use std::fmt::{self, Write};
use std::sync::Mutex;
use std::time::Duration;

use bytes::Bytes;
use futures_util::{Stream, StreamExt, TryStreamExt, stream};
use http_body_util::{BodyExt, Empty};
use hyper::body::Incoming;
use hyper::rt::{Read, Write as IoWrite};
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use tokio::net::{TcpStream, UnixStream};

use super::types::{Container, DockerEvent, Inspected, Listed, RawStats};
use crate::Ms;
use crate::config::Endpoint;

/// without a timeout a hung daemon looks like a quiet one
const TIMEOUT: Duration = Duration::from_secs(10);
const API: (u32, u32) = (1, 44);

/// `{"type":["container"],"event":[...]}`. leaves out `exec_*`, those contain full command lines (and passwords)
const EVENT_FILTER: &str = "%7B%22type%22%3A%5B%22container%22%5D%2C%22event%22%3A%5B\
    %22create%22%2C%22start%22%2C%22die%22%2C%22kill%22%2C%22oom%22%2C%22stop%22%2C%22destroy%22%2C\
    %22pause%22%2C%22unpause%22%2C%22rename%22%2C%22update%22%2C%22health_status%22%5D%7D";

pub enum Path<'a> {
    Ping,
    Version,
    Events { since: Option<Ms> },
    List,
    Inspect(&'a str),
    Stats(&'a str),
    Logs(&'a str, LogQuery),
}

#[derive(Clone, Copy, Debug, Default)]
pub struct LogQuery {
    pub since: Option<Ms>,
    pub until: Option<Ms>,
    pub tail: Option<u32>,
    pub follow: bool,
}

#[derive(Debug)]
pub enum DockerError {
    Unreachable(String),
    TimedOut,
    Status(u16),
    Bad(String),
}

impl fmt::Display for DockerError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Unreachable(why) => write!(f, "can't reach docker: {why}"),
            Self::TimedOut => write!(f, "can't reach docker: no answer in {} seconds", TIMEOUT.as_secs()),
            Self::Status(code) => write!(f, "docker answered {code}"),
            Self::Bad(why) => write!(f, "docker sent something unexpected: {why}"),
        }
    }
}

impl std::error::Error for DockerError {}

fn unreachable(error: impl fmt::Display) -> DockerError {
    DockerError::Unreachable(error.to_string())
}

fn bad(error: impl fmt::Display) -> DockerError {
    DockerError::Bad(error.to_string())
}

pub struct Docker {
    endpoint: Endpoint,
    api: Mutex<Option<(u32, u32)>>,
    /// container id -> (list entry when inspected, result)
    inspected: Mutex<HashMap<String, (String, Container)>>,
}

impl Docker {
    pub fn new(endpoint: Endpoint) -> Self {
        Self { endpoint, api: Mutex::new(None), inspected: Mutex::default() }
    }

    pub async fn ping(&self) -> Result<(), DockerError> {
        self.whole(Path::Ping).await.map(drop)
    }

    /// also picks the api version, so call it again after docker restarts
    pub async fn version(&self) -> Result<String, DockerError> {
        #[derive(Deserialize)]
        struct Version {
            #[serde(rename = "Version")]
            version: String,
            #[serde(rename = "ApiVersion")]
            newest: String,
            #[serde(rename = "MinAPIVersion")]
            oldest: String,
        }
        let found: Version = self.json(Path::Version).await?;
        let api = API.min(api_version(&found.newest)?).max(api_version(&found.oldest)?);
        *self.api.lock().unwrap() = Some(api);
        Ok(found.version)
    }

    /// only inspects new or changed containers
    pub async fn list(&self) -> Result<Vec<Container>, DockerError> {
        let listed: Vec<Listed> = self.json(Path::List).await?;
        let mut kept = HashMap::with_capacity(listed.len());
        for item in listed {
            let entry = format!("{} {} {:?}", item.state, item.status, item.names);
            let known = self.inspected.lock().unwrap().get(&item.id).filter(|(was, _)| *was == entry).cloned();
            let container = match known {
                // "up 3 seconds" can show up again after a restart, so seconds always count as changed
                Some((_, container)) if !item.status.contains("second") => container,
                _ => match self.json::<Inspected>(Path::Inspect(&item.id)).await {
                    Ok(raw) => raw.into(),
                    Err(DockerError::Status(404)) => continue,
                    Err(error @ DockerError::Unreachable(_)) => return Err(error),
                    // docker can hang on one container, don't lose the others
                    Err(_) => match self.inspected.lock().unwrap().get(&item.id).cloned() {
                        Some(before) => {
                            kept.insert(item.id, before);
                            continue;
                        }
                        None => continue,
                    },
                },
            };
            kept.insert(item.id, (entry, container));
        }
        let mut containers: Vec<_> = kept.values().map(|(_, container)| container.clone()).collect();
        containers.sort_by(|a, b| a.name.cmp(&b.name));
        *self.inspected.lock().unwrap() = kept;
        Ok(containers)
    }

    /// for changes the list entry doesn't show
    pub fn forget(&self, id: &str) {
        self.inspected.lock().unwrap().remove(id);
    }

    pub async fn stats(&self, id: &str) -> Result<RawStats, DockerError> {
        self.json(Path::Stats(id)).await
    }

    pub async fn events(
        &self,
        since: Option<Ms>,
    ) -> Result<impl Stream<Item = Result<DockerEvent, DockerError>> + use<>, DockerError> {
        let body = self.streamed(Path::Events { since }).await?;
        Ok(lines(body).map(|line| DockerEvent::parse(&line?).map_err(bad)))
    }

    pub async fn logs(
        &self,
        id: &str,
        q: LogQuery,
    ) -> Result<impl Stream<Item = Result<Bytes, DockerError>> + use<>, DockerError> {
        self.streamed(Path::Logs(id, q)).await
    }

    async fn json<T: DeserializeOwned>(&self, path: Path<'_>) -> Result<T, DockerError> {
        serde_json::from_slice(&self.whole(path).await?).map_err(bad)
    }

    async fn whole(&self, path: Path<'_>) -> Result<Bytes, DockerError> {
        let uri = self.uri(path).await?;
        let read = async {
            let body = self.get(uri).await?.into_body();
            Ok(body.collect().await.map_err(unreachable)?.to_bytes())
        };
        tokio::time::timeout(TIMEOUT, read).await.map_err(|_| DockerError::TimedOut)?
    }

    async fn streamed(
        &self,
        path: Path<'_>,
    ) -> Result<impl Stream<Item = Result<Bytes, DockerError>> + use<>, DockerError> {
        let uri = self.uri(path).await?;
        Ok(self.get(uri).await?.into_body().into_data_stream().map_err(unreachable))
    }

    async fn uri(&self, path: Path<'_>) -> Result<String, DockerError> {
        if let Path::Inspect(id) | Path::Stats(id) | Path::Logs(id, _) = path {
            check_id(id)?;
        }
        if let Path::Ping = path {
            return Ok("/_ping".into());
        }
        if let Path::Version = path {
            return Ok("/version".into());
        }
        let known = *self.api.lock().unwrap();
        let (major, minor) = match known {
            Some(api) => api,
            None => {
                Box::pin(self.version()).await?;
                self.api.lock().unwrap().unwrap_or(API)
            }
        };
        let mut uri = format!("/v{major}.{minor}");
        match path {
            Path::Ping | Path::Version => {}
            Path::Events { since } => {
                uri += "/events?filters=";
                uri += EVENT_FILTER;
                add_time(&mut uri, "since", since);
            }
            Path::List => uri += "/containers/json?all=true",
            Path::Inspect(id) => _ = write!(uri, "/containers/{id}/json"),
            Path::Stats(id) => _ = write!(uri, "/containers/{id}/stats?stream=false&one-shot=true"),
            Path::Logs(id, q) => {
                _ = write!(uri, "/containers/{id}/logs?stdout=true&stderr=true&timestamps=true");
                add_time(&mut uri, "since", q.since);
                add_time(&mut uri, "until", q.until);
                if let Some(tail) = q.tail {
                    _ = write!(uri, "&tail={tail}");
                }
                if q.follow {
                    uri += "&follow=true";
                }
            }
        }
        Ok(uri)
    }

    async fn get(&self, uri: String) -> Result<Response<Incoming>, DockerError> {
        let response = match &self.endpoint {
            Endpoint::Unix(path) => {
                let io = UnixStream::connect(path).await.map_err(unreachable)?;
                send(TokioIo::new(io), "docker", uri).await?
            }
            Endpoint::Tcp(address) => {
                let io = TcpStream::connect(address).await.map_err(unreachable)?;
                send(TokioIo::new(io), address, uri).await?
            }
        };
        match response.status().as_u16() {
            200 => Ok(response),
            code => Err(DockerError::Status(code)),
        }
    }
}

async fn send<T>(io: T, host: &str, uri: String) -> Result<Response<Incoming>, DockerError>
where
    T: Read + IoWrite + Unpin + Send + 'static,
{
    let (mut sender, connection) = hyper::client::conn::http1::handshake(io).await.map_err(unreachable)?;
    // dropped with the response body
    tokio::spawn(connection);
    let request = Request::get(uri).header("Host", host).body(Empty::<Bytes>::new()).map_err(bad)?;
    sender.send_request(request).await.map_err(unreachable)
}

fn lines<S>(body: S) -> impl Stream<Item = Result<Vec<u8>, DockerError>>
where
    S: Stream<Item = Result<Bytes, DockerError>> + Unpin,
{
    stream::try_unfold((body, Vec::new()), |(mut body, mut held)| async move {
        loop {
            if let Some(end) = held.iter().position(|b| *b == b'\n') {
                let rest = held.split_off(end + 1);
                held.pop();
                return Ok(Some((held, (body, rest))));
            }
            match body.try_next().await? {
                Some(bytes) => held.extend_from_slice(&bytes),
                None => return Ok(None),
            }
        }
    })
}

/// docker wants seconds, fractions allowed
fn add_time(uri: &mut String, name: &str, at: Option<Ms>) {
    if let Some(ms) = at {
        let ms = ms.max(0);
        _ = write!(uri, "&{name}={}.{:03}000000", ms / 1000, ms % 1000);
    }
}

fn check_id(id: &str) -> Result<(), DockerError> {
    let mut bytes = id.bytes();
    let ok = bytes.next().is_some_and(|b| b.is_ascii_alphanumeric())
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'));
    if ok { Ok(()) } else { Err(DockerError::Bad("container id".into())) }
}

fn api_version(text: &str) -> Result<(u32, u32), DockerError> {
    text.split_once('.')
        .and_then(|(major, minor)| Some((major.parse().ok()?, minor.parse().ok()?)))
        .ok_or_else(|| bad(format!("API version {text}")))
}
