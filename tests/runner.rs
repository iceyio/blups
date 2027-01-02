#[path = "../examples/fake-docker/docker.rs"]
mod fake;

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::routing::get;
use blups::config::{Config, Endpoint};
use blups::docker::{Docker, LogLine};
use blups::model::{Incident, Kind, Settings};
use blups::rules::{Problem, SpeedState};
use blups::runner::{Handle, start};
use blups::store::Store;
use blups::world::{Presence, Snapshot};
use blups::{Ms, now};
use fake::{FakeContainer, FakeDocker};
use tokio::time::Instant;

const MINUTE: Ms = 60_000;

struct Setup {
    fake: Arc<FakeDocker>,
    handle: Handle,
    store: Store,
    dir: tempfile::TempDir,
}

async fn setup(containers: Vec<FakeContainer>) -> Setup {
    setup_with(containers, |_| {}).await
}

/// `break_store` can corrupt the db before blups opens it
async fn setup_with(containers: Vec<FakeContainer>, prepare: impl FnOnce(&std::path::Path)) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let endpoint = Endpoint::Unix(dir.path().join("docker.sock"));
    let fake = FakeDocker::start(&dir.path().join("docker.sock"), containers);
    let config =
        Config { docker: endpoint.clone(), data: dir.path().join("data"), proc: "/proc".into(), listen: String::new() };
    let store = Store::open(&config.data).unwrap();
    prepare(&config.data.join("blups.db"));
    let handle = start(config, Docker::new(endpoint), store.clone()).await;
    Setup { fake, handle, store, dir }
}

impl Setup {
    /// waits a bit longer than the longest reconnect delay
    async fn until(&self, what: &str, test: impl Fn(&Snapshot) -> bool) -> Arc<Snapshot> {
        let mut snapshots = self.handle.snapshots.clone();
        let found = tokio::time::timeout(Duration::from_secs(35), snapshots.wait_for(|s| test(s))).await;
        match found {
            Ok(snapshot) => snapshot.unwrap().clone(),
            Err(_) => panic!("{what} never happened: {:#?}", self.handle.snapshots.borrow()),
        }
    }

    async fn incident(&self, project: &str, ready: impl Fn(&Incident) -> bool) -> Incident {
        for _ in 0..100 {
            let found = self.store.incidents(project).unwrap();
            if let Some(full) = found.first().and_then(|i| self.store.incident(i.id).unwrap()).filter(&ready) {
                return full;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("no such incident for {project}");
    }
}

fn texts(lines: &[LogLine]) -> Vec<&str> {
    lines.iter().map(|line| line.text.as_str()).collect()
}

fn with_log(service: &str, log: &[(Ms, &str)]) -> FakeContainer {
    let log = log.iter().map(|(at, text)| (*at, false, text.to_string())).collect();
    FakeContainer { log, ..FakeContainer::new("gitea", service) }
}

/// gaps in seconds, ignores requests sent together
fn gaps(times: &[Instant]) -> Vec<u64> {
    let all = times.windows(2).map(|pair| (pair[1] - pair[0]).as_millis() as u64);
    all.filter(|ms| *ms > 100).map(|ms| (ms + 200) / 1000).collect()
}

#[tokio::test]
async fn projects_and_numbers_arrive() {
    let one = FakeContainer { mem: Some(300_000_000), ..FakeContainer::new("gitea", "web") };
    let setup = setup(vec![one, FakeContainer::new("gitea", "db"), FakeContainer::new("discourse", "web")]).await;
    let snapshot = setup.until("ram", |s| s.projects.iter().any(|p| p.key == "gitea" && p.mem == 350_000_000)).await;
    assert!(snapshot.docker_ok && snapshot.host.mem_total > 0);
    assert_eq!(snapshot.headline, "no problems detected.");
    assert_ne!(snapshot.projects[0].color, snapshot.projects[1].color);
    setup.fake.run(FakeContainer::new("new", "web"));
    // shows up right away, not at the next 15s reading
    let asked = std::time::Instant::now();
    setup.until("the new project", |s| s.projects.iter().any(|p| p.key == "new" && p.mem > 0)).await;
    assert!(asked.elapsed() < Duration::from_secs(5));
}

#[tokio::test(start_paused = true)]
async fn rates() {
    let setup = setup(vec![FakeContainer::new("gitea", "web")]).await;
    tokio::time::sleep(Duration::from_secs(100)).await;
    let calm = setup.fake.requests("/stats");
    assert_eq!(gaps(&calm), [15, 15, 15, 15, 15, 15]);

    let guard = setup.handle.watching();
    tokio::time::sleep(Duration::from_secs(20)).await;
    let watched = setup.fake.requests("/stats");
    let gaps_watched = gaps(&watched[calm.len()..]);
    assert!(gaps_watched.len() >= 9 && gaps_watched.iter().all(|gap| *gap == 2), "{gaps_watched:?}");

    drop(guard);
    tokio::time::sleep(Duration::from_secs(40)).await;
    let after = setup.fake.requests("/stats").len() - watched.len();
    assert!((2..=4).contains(&after), "{after}");
}

#[tokio::test(start_paused = true)]
async fn reconnects() {
    let setup = setup(vec![FakeContainer::new("gitea", "web")]).await;
    setup.until("gitea", |s| s.projects.len() == 1).await;
    // proxies close idle streams, that's not an error
    setup.fake.cut(false);
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(setup.fake.requests("/events").len(), 2);
    assert!(setup.handle.snapshots.borrow().docker_ok);

    let before = setup.fake.requests("/version").len();
    setup.fake.cut(true);
    setup.until("the outage", |s| !s.docker_ok && s.projects.len() == 1).await;
    tokio::time::sleep(Duration::from_secs(130)).await;
    let tries = setup.fake.requests("/version");
    assert_eq!(gaps(&tries[before..]), [1, 2, 4, 8, 16, 30, 30, 30]);

    setup.fake.cut(false);
    setup.until("the return", |s| s.docker_ok).await;
    setup.fake.run(FakeContainer::new("discourse", "web"));
    setup.until("discourse", |s| s.projects.len() == 2).await;
}

#[tokio::test]
async fn keeps_last_lines_of_a_deleted_container() {
    let setup = setup(vec![with_log("web", &[(now() - 5000, "hello")])]).await;
    setup.until("gitea", |s| s.projects.len() == 1).await;
    while setup.fake.requests("follow=true").is_empty() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    setup.fake.say("gitea-web-1", true, "last words");
    setup.fake.die("gitea-web-1", 3);
    setup.fake.remove("gitea-web-1");
    let snapshot = setup.until("the crash", |s| s.projects[0].presence == Presence::Fallen).await;
    assert_eq!(snapshot.projects[0].problems, [Problem::FellOver { container: "gitea-web-1".into() }]);
    let saved = setup.incident("gitea", |i| !i.lines.is_empty()).await;
    assert_eq!((texts(&saved.lines), saved.exit_code), (vec!["hello", "last words"], Some(3)));
    assert!(saved.lines[1].err);

    let gone = setup.handle.elsewhere().await;
    assert!(gone.is_empty(), "it is still in the jar");
    setup.handle.dismiss("gitea").await;
    setup.until("an empty jar", |s| s.projects.is_empty()).await;
    let gone = setup.handle.elsewhere().await;
    assert_eq!((gone[0].key.as_str(), gone[0].gone, gone[0].hidden), ("gitea", true, false));
}

#[tokio::test]
async fn merges_by_time() {
    let t = now() - MINUTE;
    let web = with_log("web", &[(t + 1, "one"), (t + 3, "three")]);
    let db = with_log("db", &[(t + 2, "two"), (t + 4, "four")]);
    let other = FakeContainer { log: vec![(t, false, "not mine".into())], ..FakeContainer::new("discourse", "web") };
    let setup = setup(vec![web, db, other]).await;
    setup.until("both", |s| s.projects.len() == 2).await;
    let all = setup.handle.logs("gitea", None, None, 200).await.unwrap();
    assert_eq!(texts(&all.lines), ["one", "two", "three", "four"]);
    assert_eq!(texts(&setup.handle.logs("gitea", None, None, 3).await.unwrap().lines), ["two", "three", "four"]);
    // with `from` we want the first lines
    assert_eq!(texts(&setup.handle.logs("gitea", Some(t + 2), None, 2).await.unwrap().lines), ["two", "three"]);
}

#[tokio::test]
async fn older_lines() {
    let t = now();
    // one line a minute for 10h, so the first 5 min window is too small
    let log = (1..=600).rev().map(|n| (t - n * MINUTE, false, format!("line {n}"))).collect();
    let setup = setup(vec![FakeContainer { log, ..FakeContainer::new("gitea", "web") }]).await;
    setup.until("gitea", |s| s.projects.len() == 1).await;
    let found = setup.handle.logs("gitea", None, Some(t - 100 * MINUTE), 200).await.unwrap().lines;
    assert_eq!((found.len(), found[0].text.as_str(), found[199].text.as_str()), (200, "line 300", "line 101"));
    let first = setup.handle.logs("gitea", None, Some(t - 590 * MINUTE), 200).await.unwrap().lines;
    assert_eq!((first.len(), first[0].text.as_str()), (10, "line 600"));
}

#[tokio::test]
async fn unreadable_logs_name_the_driver() {
    let silent = FakeContainer { driver: "none".into(), ..FakeContainer::new("gitea", "web") };
    let setup = setup(vec![
        silent,
        FakeContainer { log: vec![(1000, false, "hi".into())], ..FakeContainer::new("gitea", "db") },
    ])
    .await;
    setup.until("gitea", |s| s.projects.len() == 1).await;
    let found = setup.handle.logs("gitea", None, None, 200).await.unwrap();
    assert_eq!(texts(&found.lines), ["hi"]);
    assert_eq!((found.unreadable[0].container.as_str(), found.unreadable[0].driver.as_str()), ("gitea-web-1", "none"));
    tokio::time::sleep(Duration::from_secs(3)).await;
    let asked = setup.fake.requests("gitea-web-1/logs").len();
    assert!(asked <= 2, "{asked}");
}

#[tokio::test]
async fn follows_new_lines_and_new_containers() {
    let t = now();
    let setup = setup(vec![with_log("web", &[(t - 9000, "too old"), (t - 1000, "recent")])]).await;
    setup.until("gitea", |s| s.projects.len() == 1).await;
    let mut following = setup.handle.follow("gitea", t - 5000).await;
    let mut next =
        async || tokio::time::timeout(Duration::from_secs(5), following.lines.recv()).await.unwrap().unwrap().text;
    assert_eq!(next().await, "recent");
    setup.fake.say("gitea-web-1", false, "live");
    assert_eq!(next().await, "live");
    let replacement = FakeContainer { id: "again".into(), name: "again".into(), ..FakeContainer::new("gitea", "web") };
    setup.fake.run(replacement);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    setup.fake.say("again", false, "hello from the new one");
    assert_eq!(next().await, "hello from the new one");
}

async fn site() -> String {
    let app = Router::new().route("/", get(async || "hello"));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await });
    url
}

#[tokio::test]
async fn settings_are_kept_and_a_new_url_is_tried_at_once() {
    let setup = setup(vec![FakeContainer::new("gitea", "web")]).await;
    setup.until("gitea", |s| s.projects.len() == 1).await;
    let own = Settings { name: Some("My Gitea".into()), url: Some(site().await), color: Some(4), hidden: None };
    let set = async |settings: Settings| setup.handle.update("gitea", move |s| *s = settings).await;
    let check = set(own.clone()).await.unwrap().expect("a new url is checked");
    assert_eq!(check.status, Some(200));
    let snapshot = setup.until("the first time", |s| s.projects[0].speed.state == SpeedState::Learning).await;
    let gitea = &snapshot.projects[0];
    assert_eq!((gitea.name.as_str(), gitea.color, gitea.speed.url.clone()), ("My Gitea", 4, own.url.clone()));
    assert_eq!(setup.store.settings("gitea").unwrap(), own);
    assert_eq!(set(own).await.unwrap(), None, "the same url is not new");

    set(Settings { hidden: Some(true), ..Default::default() }).await.unwrap();
    setup.until("nothing", |s| s.projects.is_empty()).await;
    let hidden = setup.handle.elsewhere().await;
    assert_eq!((hidden[0].key.as_str(), hidden[0].hidden, hidden[0].gone), ("gitea", true, false));
}

#[tokio::test]
async fn labelled_urls_are_checked() {
    let mut c = FakeContainer::new("gitea", "web");
    c.labels.insert("blups.url".into(), site().await);
    let setup = setup(vec![c]).await;
    let snapshot = setup.until("a time", |s| s.projects.iter().any(|p| p.speed.ms.is_some())).await;
    assert_eq!(snapshot.projects[0].speed.state, SpeedState::Learning);
}

#[tokio::test]
async fn disk_full_keeps_jar_live() {
    let web = with_log("web", &[(now(), "still readable")]);
    let setup = setup_with(vec![web], |file| {
        // all reads and writes fail from here
        let db = rusqlite::Connection::open(file).unwrap();
        for table in ["minutes", "projects", "incidents"] {
            db.execute_batch(&format!("DROP TABLE {table}")).unwrap();
        }
    })
    .await;
    let first = setup.until("gitea", |s| s.projects.len() == 1 && s.projects[0].mem > 0).await;
    let later = setup.until("a later one", |s| s.at > first.at + 1500).await;
    assert!(later.docker_ok);
    assert_eq!(texts(&setup.handle.logs("gitea", None, None, 9).await.unwrap().lines), ["still readable"]);
    assert!(setup.handle.update("gitea", |_| {}).await.is_err(), "the owner is told it was not saved");
    setup.fake.die("gitea-web-1", 1);
    setup.until("the crash", |s| s.projects[0].presence == Presence::Fallen).await;
    drop(setup.dir);
}

#[tokio::test]
async fn a_crash_is_saved_and_the_next_run_is_followed() {
    let setup = setup(vec![with_log("web", &[(now(), "boot")])]).await;
    setup.until("gitea", |s| s.projects.len() == 1).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    setup.fake.die("gitea-web-1", 1);
    let saved = setup.incident("gitea", |i| !i.lines.is_empty()).await;
    assert_eq!((saved.kind, saved.count, saved.end), (Kind::Crash, 1, None));
    setup.fake.start_again("gitea-web-1");
    setup.until("it runs", |s| s.projects[0].presence == Presence::Running).await;
    let followed = async || {
        while setup.fake.requests("follow=true").len() < 2 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(5), followed()).await.expect("its new run is followed");
}

#[tokio::test(start_paused = true)]
async fn no_check_burst_after_docker_outage() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let hits = Arc::new(AtomicUsize::new(0));
    let seen = hits.clone();
    let app = Router::new().route(
        "/",
        get(async move || {
            seen.fetch_add(1, Ordering::Relaxed);
            "hello"
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await });

    let mut c = FakeContainer::new("gitea", "web");
    c.labels.insert("blups.url".into(), url);
    let setup = setup(vec![c]).await;
    setup.until("first check", |s| s.projects.iter().any(|p| p.speed.ms.is_some())).await;

    setup.fake.cut(true);
    setup.until("outage", |s| !s.docker_ok).await;
    tokio::time::sleep(Duration::from_secs(180)).await;

    hits.store(0, Ordering::Relaxed);
    setup.fake.cut(false);
    setup.until("return", |s| s.docker_ok).await;
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert!(hits.load(Ordering::Relaxed) <= 1, "got {} checks in 10s", hits.load(Ordering::Relaxed));
}

#[tokio::test]
async fn quiet_old_container_stops_widening_and_handles_extreme_before() {
    let t = now();
    let created = t - 180 * 24 * 60 * MINUTE;
    let log = (1..=5).map(|n| (created + n * MINUTE, false, format!("old {n}"))).collect();
    let old = FakeContainer { created, log, ..FakeContainer::new("gitea", "web") };
    let setup = setup(vec![old]).await;
    setup.until("gitea", |s| s.projects.len() == 1).await;

    let before = setup.fake.requests("until=").len();
    let found = setup.handle.logs("gitea", None, Some(t), 200).await.unwrap().lines;
    let calls = setup.fake.requests("until=").len() - before;
    assert_eq!(found.len(), 5);
    assert!(calls <= 4, "expected at most 4 /logs requests, got {calls}");

    assert!(setup.handle.logs("gitea", None, Some(i64::MIN), 200).await.is_ok());
    assert!(setup.handle.logs("gitea", None, Some(i64::MAX), 200).await.is_ok());
}

#[tokio::test(start_paused = true)]
async fn no_stats_requests_while_docker_is_down() {
    let setup = setup(vec![FakeContainer::new("gitea", "web")]).await;
    let _watching = setup.handle.watching();
    setup.until("gitea", |s| s.projects.len() == 1 && s.projects[0].mem > 0).await;

    setup.fake.cut(true);
    setup.until("outage", |s| !s.docker_ok).await;
    let during_start = setup.fake.requests("/stats").len();
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(setup.fake.requests("/stats").len(), during_start);

    setup.fake.cut(false);
    setup.until("return", |s| s.docker_ok).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(setup.fake.requests("/stats").len() > during_start);
}
