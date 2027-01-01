mod common;

use blups::config::Endpoint;
use blups::docker::{Action, Docker, DockerError, DockerEvent, Health, LogQuery, RunState};
use common::{FakeSocket, Route};
use futures_util::TryStreamExt;

const VERSION: &str = r#"{"Version":"29.10.2","ApiVersion":"1.57","MinAPIVersion":"1.40"}"#;

fn version(body: &str) -> Route {
    ("/version", 200, body.to_string())
}

fn listed(id: &str, status: &str) -> Route {
    let body = format!(
        r#"[{{"Id":"{id}","Names":["/gitea-web-1"],"Image":"gitea","State":"running","Status":"{status}","Labels":{{}}}}]"#
    );
    ("/containers/json", 200, body)
}

fn inspected() -> Route {
    let body = r#"{
        "Id":"abc123","Name":"/gitea-web-1","Created":"2026-11-30T12:31:11.411184311Z",
        "State":{"Status":"exited","Running":false,"ExitCode":137,
            "StartedAt":"2026-12-27T08:16:01.109Z","FinishedAt":"2026-12-27T08:17:01Z",
            "Health":{"Status":"unhealthy","FailingStreak":3,"Log":[{"Output":"SECRET in a health check"}]}},
        "HostConfig":{"Memory":16777216,"AutoRemove":true,"LogConfig":{"Type":"json-file","Config":{}}},
        "Config":{"Tty":true,"StopSignal":"SIGQUIT","Env":["SECRET=x"],"Cmd":["run","--key=SECRET"],
            "Labels":{"com.docker.compose.project":"gitea"}}}"#;
    ("/abc123/json", 200, body.to_string())
}

fn stats() -> Route {
    let body = r#"{"cpu_stats":{"cpu_usage":{"total_usage":10311687000},"system_cpu_usage":111607490000000},
        "memory_stats":{"usage":26628096,"stats":{"inactive_file":6930432},"limit":14550638592}}"#;
    ("/stats", 200, body.to_string())
}

fn events() -> Route {
    let line = |action: &str, more: &str| {
        format!(
            r#"{{"Type":"container","Action":"{action}","Actor":{{"ID":"abc123","Attributes":{{"name":"gitea-web-1"{more}}}}},"time":1798359694,"timeNano":1798359694674943500}}"#
        ) + "\n"
    };
    let body = line("kill", r#","signal":"15""#)
        + &line("die", r#","exitCode":"143""#)
        + &line("health_status: unhealthy", "")
        + &line("exec_start: redis-cli -a SECRET ping", "");
    ("/events", 200, body)
}

fn all_routes() -> Vec<Route> {
    vec![
        version(VERSION),
        events(),
        listed("abc123", "Up 7 minutes"),
        inspected(),
        stats(),
        ("/logs", 200, "raw".into()),
    ]
}

async fn call_everything(docker: &Docker) {
    assert_eq!(docker.version().await.unwrap(), "29.10.2");
    docker.list().await.unwrap();
    let raw = docker.stats("abc123").await.unwrap();
    assert_eq!(raw.memory_stats.usage, Some(26628096));
    let _: Vec<_> = docker.events(Some(1_500)).await.unwrap().try_collect().await.unwrap();
    let query = LogQuery { since: Some(1_500), until: Some(2_000), tail: Some(200), follow: true };
    let body: Vec<_> = docker.logs("abc123", query).await.unwrap().try_collect().await.unwrap();
    assert_eq!(body.concat(), b"raw");
    let _: Vec<_> = docker.logs("abc123", LogQuery::default()).await.unwrap().try_collect().await.unwrap();
}

#[tokio::test]
async fn only_get_is_ever_sent() {
    let socket = FakeSocket::start(all_routes());
    call_everything(&Docker::new(socket.endpoint.clone())).await;
    let requests = socket.requests();
    assert!(!requests.is_empty());
    assert!(requests.iter().all(|line| line.starts_with("GET ")), "{requests:#?}");
}

#[tokio::test]
async fn paths_are_exact() {
    let socket = FakeSocket::start(all_routes());
    call_everything(&Docker::new(socket.endpoint.clone())).await;
    let events = "/v1.44/events?filters=%7B%22type%22%3A%5B%22container%22%5D%2C%22event%22%3A%5B\
        %22create%22%2C%22start%22%2C%22die%22%2C%22kill%22%2C%22oom%22%2C%22stop%22%2C%22destroy%22%2C\
        %22pause%22%2C%22unpause%22%2C%22rename%22%2C%22update%22%2C%22health_status%22%5D%7D&since=1.500000000";
    assert_eq!(
        socket.paths(),
        [
            "/version",
            "/v1.44/containers/json?all=true",
            "/v1.44/containers/abc123/json",
            "/v1.44/containers/abc123/stats?stream=false&one-shot=true",
            events,
            "/v1.44/containers/abc123/logs?stdout=true&stderr=true&timestamps=true&since=1.500000000&until=2.000000000&tail=200&follow=true",
            "/v1.44/containers/abc123/logs?stdout=true&stderr=true&timestamps=true",
        ]
    );
}

#[tokio::test]
async fn ids_cannot_escape_the_path() {
    let socket = FakeSocket::start(vec![version(VERSION), listed("../images/json", "Up 7 minutes")]);
    let docker = Docker::new(socket.endpoint.clone());
    for id in ["../images/json", "", "..", "a/b", "a?b", "a b", "a%2fb", "a\r\nb"] {
        assert!(matches!(docker.stats(id).await, Err(DockerError::Bad(_))), "{id}");
        assert!(matches!(docker.logs(id, LogQuery::default()).await.err(), Some(DockerError::Bad(_))), "{id}");
    }
    assert!(socket.requests().is_empty());
    // bad ids come in through the list
    assert!(docker.list().await.unwrap().is_empty());
    assert_eq!(socket.paths(), ["/version", "/v1.44/containers/json?all=true"]);
}

#[tokio::test]
async fn env_is_dropped() {
    let socket = FakeSocket::start(all_routes());
    let found = Docker::new(socket.endpoint.clone()).list().await.unwrap();
    let c = &found[0];
    assert!(!format!("{found:?}").contains("SECRET"));
    assert_eq!((c.id.as_str(), c.name.as_str()), ("abc123", "gitea-web-1"));
    assert_eq!(c.labels["com.docker.compose.project"], "gitea");
    assert_eq!((c.state, c.exit_code), (RunState::Exited, Some(137)));
    assert_eq!((c.health, c.mem_limit), (Health::Unhealthy, Some(16777216)));
    assert_eq!((c.tty, c.auto_remove, c.stop_signal.as_deref()), (true, true, Some("SIGQUIT")));
    assert_eq!(c.log_driver, "json-file");
    assert_eq!((c.created, c.started), (1_796_041_871_411, Some(1_798_359_361_109)));
}

#[tokio::test]
async fn missing_socket_is_unreachable() {
    let docker = Docker::new(Endpoint::Unix("/nowhere/docker.sock".into()));
    assert!(matches!(docker.version().await, Err(DockerError::Unreachable(_))));
    assert!(matches!(docker.list().await, Err(DockerError::Unreachable(_))));
}

#[tokio::test]
async fn events_are_read_and_command_lines_are_not() {
    let socket = FakeSocket::start(all_routes());
    let docker = Docker::new(socket.endpoint.clone());
    let found: Vec<DockerEvent> = docker.events(None).await.unwrap().try_collect().await.unwrap();
    let actions: Vec<_> = found.iter().map(|e| e.action.clone()).collect();
    assert_eq!(
        actions,
        [
            Action::Kill { signal: "15".into() },
            Action::Die { exit_code: 143 },
            Action::Health(Health::Unhealthy),
            Action::Other
        ]
    );
    assert_eq!((found[0].at, found[0].id.as_str()), (1_798_359_694_674, "abc123"));
}

#[tokio::test]
async fn unchanged_containers_are_not_inspected_again() {
    // (status, inspections after two lists)
    for (status, expected) in [("Up 7 minutes", 1), ("Up 3 seconds", 2), ("Up Less than a second", 2)] {
        let socket = FakeSocket::start(vec![version(VERSION), listed("abc123", status), inspected()]);
        let docker = Docker::new(socket.endpoint.clone());
        assert_eq!(docker.list().await.unwrap().len(), 1);
        assert_eq!(docker.list().await.unwrap().len(), 1);
        let inspections = socket.paths().iter().filter(|p| p.ends_with("/abc123/json")).count();
        assert_eq!(inspections, expected, "{status}");
    }
}

#[tokio::test]
async fn a_container_removed_while_listing_is_skipped() {
    let socket = FakeSocket::start(vec![version(VERSION), listed("abc123", "Up 7 minutes")]);
    assert!(Docker::new(socket.endpoint.clone()).list().await.unwrap().is_empty());
}

#[tokio::test]
async fn api_version_follows_the_daemon() {
    for (min, max, expected) in [("1.40", "1.57", "/v1.44/"), ("1.52", "1.57", "/v1.52/"), ("1.12", "1.41", "/v1.41/")]
    {
        let body = format!(r#"{{"Version":"1","ApiVersion":"{max}","MinAPIVersion":"{min}"}}"#);
        let socket = FakeSocket::start(vec![version(&body), ("/containers/json", 200, "[]".into())]);
        Docker::new(socket.endpoint.clone()).list().await.unwrap();
        assert!(socket.paths()[1].starts_with(expected), "{:?}", socket.paths());
    }
}

/// recorded from real docker
#[test]
fn recorded_events_are_understood() {
    let mut files = 0;
    for file in std::fs::read_dir("tests/fixtures/events").unwrap() {
        let path = file.unwrap().path();
        let text = std::fs::read_to_string(&path).unwrap();
        let events: Vec<_> = text.lines().map(|line| DockerEvent::parse(line.as_bytes()).unwrap()).collect();
        assert!(events.iter().any(|e| matches!(e.action, Action::Die { exit_code: 0.. })), "{path:?}");
        assert!(events.iter().all(|e| e.action != Action::Other && e.at > 1_798_000_000_000), "{path:?}");
        files += 1;
    }
    assert!(files >= 10);
}

#[tokio::test]
async fn one_container_that_cannot_be_read_does_not_hide_the_others() {
    let two = r#"[{"Id":"abc123","Names":["/gitea-web-1"],"State":"exited","Status":"Exited"},
        {"Id":"stuck","Names":["/stuck"],"State":"removing","Status":"Removal In Progress"}]"#;
    let routes =
        vec![version(VERSION), inspected(), ("/stuck/json", 500, "{}".into()), ("/containers/json", 200, two.into())];
    let fake = FakeSocket::start(routes);
    let names: Vec<_> = Docker::new(fake.endpoint.clone()).list().await.unwrap().into_iter().map(|c| c.name).collect();
    assert_eq!(names, ["gitea-web-1"]);
}

#[tokio::test]
async fn a_changed_container_is_inspected_again() {
    let fake = FakeSocket::start(vec![version(VERSION), inspected(), listed("abc123", "Up 2 weeks")]);
    let docker = Docker::new(fake.endpoint.clone());
    let inspects = async || {
        docker.list().await.unwrap();
        fake.paths().iter().filter(|path| path.ends_with("/abc123/json")).count()
    };
    assert_eq!([inspects().await, inspects().await], [1, 1]);
    docker.forget("abc123");
    assert_eq!(inspects().await, 2);
    let update = br#"{"Type":"container","Action":"update","Actor":{"ID":"abc123","Attributes":{}},"timeNano":1}"#;
    assert_eq!(DockerEvent::parse(update).unwrap().action, Action::Update);
}

#[tokio::test(start_paused = true)]
async fn hung_streams_time_out() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::UnixListener;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("docker.sock");
    let listener = UnixListener::bind(&path).unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                let Ok(byte) = stream.read_u8().await else { return };
                head.push(byte);
            }
            if String::from_utf8_lossy(&head).starts_with("GET /version ") {
                let body = VERSION;
                let answer = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len());
                _ = stream.write_all(answer.as_bytes()).await;
            } else {
                std::future::pending::<()>().await;
            }
        }
    });
    let docker = Docker::new(Endpoint::Unix(path));
    assert_eq!(docker.version().await.unwrap(), "29.10.2");
    assert!(matches!(docker.events(None).await, Err(DockerError::TimedOut)));
    assert!(matches!(docker.logs("abc123", LogQuery::default()).await, Err(DockerError::TimedOut)));
}
