//! `cargo run --example fake-docker <folder> <scene>`
mod docker;
mod scenes;

use std::path::PathBuf;
use std::time::Duration;

use axum::Router;
use axum::extract::{Path, State};
use axum::routing::get;
use blups::store::Store;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let usage = "usage: fake-docker <folder> fine|slow|full|down|empty|forty|odd-names|no-memory";
    let [folder, name] = args.as_slice() else { panic!("{usage}") };
    let scene = scenes::scene(name).expect(usage);
    let folder = PathBuf::from(folder);
    std::fs::create_dir_all(folder.join("proc")).expect("create the folder");
    let folder = folder.canonicalize().unwrap();

    let delays: Vec<u32> = scene.projects.iter().map(|p| p.ms).collect();
    let sites = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = sites.local_addr().unwrap().port();
    let app = Router::new().route("/{n}", get(site)).with_state(delays);
    tokio::spawn(async move { axum::serve(sites, app).await });

    let data = folder.join("data");
    if !data.exists() {
        scene.write_history(&Store::open(&data).unwrap()).unwrap();
    }
    scene.write_proc(&folder.join("proc"), 1);
    let socket = folder.join("docker.sock");
    let containers = scene.containers(port);
    let fake = docker::FakeDocker::start(&socket, containers.clone());
    let at = folder.display();
    println!("DOCKER_HOST=unix://{} BLUPS_PROC={at}/proc BLUPS_DATA={at}/data", socket.display());

    let bot = containers.iter().find(|c| c.name.starts_with("discord-bot"));
    let mut second = 0;
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        second += 1;
        scene.write_proc(&folder.join("proc"), second);
        for (n, c) in containers.iter().enumerate() {
            if (second as usize + n).is_multiple_of(7) && !(name == "down" && c.name.starts_with("discord-bot")) {
                let service = &c.labels["com.docker.compose.service"];
                fake.say(&c.id, false, &scenes::talk(service, second as i64));
            }
        }
        if let ("down", 5, Some(bot)) = (name.as_str(), second, bot) {
            fake.say(&bot.id, true, "Error: connect ECONNREFUSED 172.18.0.3:5432");
            fake.die(&bot.id, 1);
        }
    }
}

async fn site(State(delays): State<Vec<u32>>, Path(n): Path<usize>) -> &'static str {
    tokio::time::sleep(Duration::from_millis(delays.get(n).copied().unwrap_or(0).into())).await;
    "hello"
}
