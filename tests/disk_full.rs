//! runs the real binary on a full disk
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};

use blups::auth::Auth;
use blups::model::{Incident, Kind};
use blups::now;
use blups::store::Store;
use reqwest::{Client, Response};
use serde_json::json;

struct Program(Child);

impl Drop for Program {
    fn drop(&mut self) {
        _ = self.0.kill();
        _ = self.0.wait();
    }
}

fn start(data: &Path) -> (Program, String) {
    let mut child = Command::new("sh")
        .args(["-c", "trap '' XFSZ; ulimit -f 0; exec \"$0\"", env!("CARGO_BIN_EXE_blups")])
        .env("BLUPS_DATA", data)
        .env("BLUPS_LISTEN", "127.0.0.1:0")
        .env("DOCKER_HOST", "unix:///nowhere/docker.sock")
        .stdout(Stdio::piped())
        // stderr has to be a pipe, writing to a file would panic here
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let program = Program(child);
    let first = lines.next().expect("it starts").unwrap();
    (program, first.strip_prefix("blups: listening on ").unwrap().to_string())
}

#[tokio::test]
async fn it_starts_and_the_owner_can_log_in() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let store = Store::open(&data).unwrap();
    let auth = Auth::new(store.clone());
    auth.set_up("correct horse", [127, 0, 0, 1].into()).await.unwrap();
    // left open so there's something to write on start
    let incident = Incident {
        id: 7,
        project: "gitea".into(),
        kind: Kind::Slow,
        start: now(),
        end: None,
        count: 1,
        container: None,
        exit_code: None,
        oom: false,
        read: false,
        before: vec![],
        lines: vec![],
    };
    store.save_incident(&incident).unwrap();
    drop((auth, store));

    let (_program, address) = start(&data);
    let login = async |password: &str| -> Response {
        let request = Client::new().post(format!("{address}/api/login")).header("Origin", &address);
        request.json(&json!({"password": password})).send().await.unwrap()
    };
    assert_eq!(login("wrong").await.status(), 401);
    let answer = login("correct horse").await;
    assert_eq!(answer.status(), 200);
    let cookie = answer.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_string();
    let get = async |cookie: &str| {
        let request = Client::new().get(format!("{address}/api/projects/gitea/incidents")).header("Cookie", cookie);
        request.send().await.unwrap()
    };
    let answer = get(&cookie).await;
    assert_eq!(answer.status(), 200);
    assert_eq!(answer.json::<serde_json::Value>().await.unwrap()[0]["id"], 7, "the past can still be read");
    assert_eq!(get("blups=made-up").await.status(), 401);
}
