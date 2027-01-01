use std::io::{IsTerminal, Write, stdin, stdout};
use std::net::SocketAddr;
use std::sync::Arc;

use blups::auth::{Auth, Refused};
use blups::config::Config;
use blups::docker::Docker;
use blups::store::Store;
use blups::{runner, web};
use rustix::termios::{LocalModes, OptionalActions, tcgetattr, tcsetattr};
use tokio::net::TcpListener;
use tokio::signal::unix::{SignalKind, signal};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let done = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => run().await,
        ["set-password"] => set_password().await,
        _ => Err("usage: blups [set-password]".into()),
    };
    if let Err(error) = done {
        eprintln!("blups: {error}");
        std::process::exit(1);
    }
}

fn open(config: &Config) -> Result<Store> {
    Store::open(&config.data).map_err(|error| format!("can't use {}: {error}", config.data.display()).into())
}

/// asks twice, or reads one line from a pipe
fn read_password() -> Result<String> {
    if !stdin().is_terminal() {
        return read_line();
    }
    let password = ask("new password: ")?;
    if ask("again: ")? != password { Err("the two are not the same.".into()) } else { Ok(password) }
}

fn ask(what: &str) -> Result<String> {
    print!("{what}");
    stdout().flush()?;
    let shown = tcgetattr(stdin())?;
    let mut hidden = shown.clone();
    hidden.local_modes.remove(LocalModes::ECHO);
    tcsetattr(stdin(), OptionalActions::Flush, &hidden)?;
    let line = read_line();
    tcsetattr(stdin(), OptionalActions::Flush, &shown)?;
    println!();
    line
}

fn read_line() -> Result<String> {
    let mut line = String::new();
    stdin().read_line(&mut line)?;
    Ok(line.trim_end_matches(['\r', '\n']).to_string())
}

async fn set_password() -> Result<()> {
    let auth = Auth::new(open(&Config::from_env()?)?);
    auth.set_password(&read_password()?).await.map_err(|why| match why {
        Refused::ShortPassword => "use 10 characters or more.",
        _ => "the password is not saved.",
    })?;
    println!("blups: password saved. everyone is logged out.");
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
    if !auth.is_set_up().await? {
        println!("blups: there is no password. run `blups set-password`, or open the page to choose one.");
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
