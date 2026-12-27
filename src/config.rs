use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
pub enum Endpoint {
    Unix(PathBuf),
    Tcp(String),
}

pub struct Config {
    pub docker: Endpoint,
    pub data: PathBuf,
    /// only the fake docker changes this
    pub proc: PathBuf,
    pub listen: String,
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        let docker = match std::env::var("DOCKER_HOST") {
            Ok(host) if !host.is_empty() => endpoint(&host)?,
            _ => Endpoint::Unix("/var/run/docker.sock".into()),
        };
        let path = |name, default: &str| std::env::var_os(name).unwrap_or(default.into()).into();
        Ok(Self {
            docker,
            data: path("BLUPS_DATA", "./data"),
            proc: path("BLUPS_PROC", "/proc"),
            listen: std::env::var("BLUPS_LISTEN").unwrap_or("127.0.0.1:7700".into()),
        })
    }
}

fn endpoint(host: &str) -> Result<Endpoint, String> {
    match host.split_once("://") {
        Some(("unix", path)) if !path.is_empty() => Ok(Endpoint::Unix(path.into())),
        Some(("tcp", address)) if !address.is_empty() => Ok(Endpoint::Tcp(address.trim_end_matches('/').into())),
        _ => Err(format!("DOCKER_HOST must start with unix:// or tcp://, got {host}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docker_host() {
        assert_eq!(endpoint("unix:///run/docker.sock"), Ok(Endpoint::Unix("/run/docker.sock".into())));
        assert_eq!(endpoint("tcp://proxy:2375/"), Ok(Endpoint::Tcp("proxy:2375".into())));
        for bad in ["ssh://me@host", "/run/docker.sock", "tcp://", "unix://"] {
            assert!(endpoint(bad).is_err(), "{bad}");
        }
    }
}
