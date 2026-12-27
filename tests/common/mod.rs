//! docker socket with canned answers, records requests
use std::sync::{Arc, Mutex};

use blups::config::Endpoint;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixListener;

/// first match wins
pub type Route = (&'static str, u16, String);

pub struct FakeSocket {
    pub endpoint: Endpoint,
    requests: Arc<Mutex<Vec<String>>>,
    _dir: tempfile::TempDir,
}

impl FakeSocket {
    pub fn start(routes: Vec<Route>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("docker.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = requests.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    head.push(stream.read_u8().await.unwrap());
                }
                let head = String::from_utf8(head).unwrap();
                let line = head.lines().next().unwrap().to_string();
                let path = line.split(' ').nth(1).unwrap().to_string();
                seen.lock().unwrap().push(line);
                let (status, body) = routes
                    .iter()
                    .find(|(part, ..)| path.contains(part))
                    .map_or((404, "{}"), |(_, status, body)| (*status, body.as_str()));
                let answer = format!("HTTP/1.1 {status} x\r\nContent-Length: {}\r\n\r\n{body}", body.len());
                stream.write_all(answer.as_bytes()).await.unwrap();
            }
        });
        Self { endpoint: Endpoint::Unix(path), requests, _dir: dir }
    }

    pub fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }

    pub fn paths(&self) -> Vec<String> {
        self.requests().iter().map(|line| line.split(' ').nth(1).unwrap().to_string()).collect()
    }
}
