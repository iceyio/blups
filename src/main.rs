use std::net::SocketAddr;
use std::sync::Arc;

use blups::auth::Auth;
use blups::config::Config;
use blups::docker::Docker;
use blups::store::Store;
use blups::{runner, web};
use tokio::net::TcpListener;
use tokio::signal::unix::{SignalKind, signal};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let done = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => run().await,
        ["reset-password"] => reset_password(),
        _ => Err("usage: blups [reset-password]".into()),
    };
    if let Err(error) = done {
        eprintln!("blups: {error}");
        std::process::exit(1);
    }
}

fn open(config: &Config) -> Result<Store> {
    Store::open(&config.data).map_err(|error| format!("can't use {}: {error}", config.data.display()).into())
}

fn show_code(code: &str) {
    println!("blups: open the page and enter this code: {code}");
}

fn reset_password() -> Result<()> {
    show_code(&Auth::new(open(&Config::from_env()?)?).reset()?);
    Ok(())
}

async fn run() -> Result<()> {
    // pid 1 ignores signals it has no handler for
    let (mut term, mut int) = (signal(SignalKind::terminate())?, signal(SignalKind::interrupt())?);
    let config = Config::from_env()?;
    let store = open(&config)?;
    let listener = TcpListener::bind(&config.listen)
        .await
        .map_err(|error| format!("can't listen on {}: {error}", config.listen))?;
    println!("blups: listening on http://{}", listener.local_addr()?);
    let auth = Arc::new(Auth::new(store.clone()));
    if !auth.is_set_up()? {
        show_code(&auth.new_code()?);
    }
    let docker = Docker::new(config.docker.clone());
    let handle = runner::start(config, docker, store).await;
    let page = web::router(handle, auth).into_make_service_with_connect_info::<SocketAddr>();
    tokio::select! {
        ended = axum::serve(listener, page) => ended?,
        _ = term.recv() => {}
        _ = int.recv() => {}
    }
    Ok(())
}
