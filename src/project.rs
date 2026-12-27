use std::collections::{BTreeMap, BTreeSet};

use crate::docker::Container;

const GROUP_LABELS: [&str; 3] = ["blups.group", "coolify.projectName", "com.docker.compose.project"];

fn label<'a>(c: &'a Container, name: &str) -> Option<&'a str> {
    c.labels.get(name).map(|value| value.trim()).filter(|value| !value.is_empty())
}

pub fn group_key(c: &Container) -> String {
    GROUP_LABELS.iter().find_map(|name| label(c, name)).unwrap_or(&c.name).to_string()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LabelSettings {
    pub name: Option<String>,
    pub url: Option<String>,
    pub hide: bool,
    /// guessed from a traefik rule, might not be reachable from here
    pub guessed_url: Option<String>,
}

/// first container by name wins
pub fn label_settings(containers: &[&Container]) -> LabelSettings {
    let mut sorted = containers.to_vec();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));
    let first = |name| sorted.iter().find_map(|c| label(c, name));
    LabelSettings {
        name: first("blups.name").map(str::to_string),
        url: first("blups.url").map(str::to_string),
        hide: first("blups.hide").is_some_and(|value| value.eq_ignore_ascii_case("true") || value == "1"),
        guessed_url: sorted.iter().find_map(|c| traefik_url(&c.labels)),
    }
}

/// first `Host(...)` by router name
pub fn traefik_url(labels: &BTreeMap<String, String>) -> Option<String> {
    // traefik ignores case here
    let settings: BTreeMap<String, &str> = labels
        .iter()
        .filter_map(|(key, value)| {
            let key = key.to_ascii_lowercase();
            Some((key.strip_prefix("traefik.http.routers.")?.to_string(), value.as_str()))
        })
        .collect();
    let routers: BTreeSet<&str> = settings.keys().filter_map(|key| key.split('.').next()).collect();
    routers.into_iter().find_map(|router| {
        let get = |name: &str| settings.get(&format!("{router}.{name}")).copied();
        let host = get("rule")?.split_once("Host(`")?.1.split_once('`')?.0;
        let tls = get("tls").is_some_and(|value| value.eq_ignore_ascii_case("true"))
            || settings.keys().any(|key| key.strip_prefix(router).is_some_and(|rest| rest.starts_with(".tls.")))
            || get("entrypoints").is_some_and(|names| names.split(',').any(|name| name.trim() == "websecure"));
        Some(format!("{}://{host}", if tls { "https" } else { "http" }))
    })
}

/// a command run by hand, exit codes don't matter. needs both `--rm` and a tty, services can have either
pub fn is_one_off(c: &Container) -> bool {
    label(c, "com.docker.compose.oneoff").is_some_and(|value| value.eq_ignore_ascii_case("true"))
        || (c.tty && (c.auto_remove || c.attach_stdin))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::docker::{Health, RunState};

    fn labels(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    fn container(name: &str, pairs: &[(&str, &str)]) -> Container {
        Container {
            id: format!("id-{name}"),
            name: name.into(),
            labels: labels(pairs),
            state: RunState::Running,
            exit_code: None,
            oom: false,
            health: Health::None,
            mem_limit: None,
            tty: false,
            attach_stdin: false,
            auto_remove: false,
            stop_signal: None,
            log_driver: "json-file".into(),
            created: 0,
            started: None,
        }
    }

    #[test]
    fn group_order() {
        let mut all =
            vec![("blups.group", "mine"), ("coolify.projectName", "cool"), ("com.docker.compose.project", "compose")];
        for expected in ["mine", "cool", "compose", "web-1"] {
            assert_eq!(group_key(&container("web-1", &all)), expected);
            if !all.is_empty() {
                all.remove(0);
            }
        }
        let empty = [("blups.group", " "), ("com.docker.compose.project", "compose")];
        assert_eq!(group_key(&container("web-1", &empty)), "compose");
    }

    #[test]
    fn first_name_wins_on_conflict() {
        let b = container("b", &[("blups.name", "from b"), ("blups.url", "http://b"), ("blups.hide", "true")]);
        let a = container("a", &[("blups.name", "from a")]);
        let found = label_settings(&[&b, &a]);
        assert_eq!((found.name.as_deref(), found.url.as_deref(), found.hide), (Some("from a"), Some("http://b"), true));
        let shown = container("a", &[("blups.hide", "false")]);
        assert!(!label_settings(&[&b, &shown]).hide);
    }

    #[test]
    fn traefik() {
        let rule = "traefik.http.routers.r.rule";
        for (pairs, expected) in [
            (
                vec![(rule, "Host(`a.com`) && PathPrefix(`/x`)"), ("traefik.http.routers.r.tls", "true")],
                Some("https://a.com"),
            ),
            (vec![(rule, "Host(`a.com`, `b.com`)")], Some("http://a.com")),
            (
                vec![(rule, "Host(`a.com`)"), ("traefik.http.routers.r.entrypoints", "web,websecure")],
                Some("https://a.com"),
            ),
            (vec![(rule, "Host(`a.com`)"), ("traefik.http.routers.r.tls.certresolver", "le")], Some("https://a.com")),
            (vec![(rule, "Host(`a.com`)"), ("traefik.http.routers.r.tls", "false")], Some("http://a.com")),
            // coolify writes `entryPoints`
            (
                vec![
                    ("traefik.http.routers.r.Rule", "Host(`a.com`)"),
                    ("traefik.http.routers.r.entryPoints", "websecure"),
                ],
                Some("https://a.com"),
            ),
            (vec![(rule, "HostRegexp(`.+\\.a\\.com`)")], None),
            (vec![(rule, "PathPrefix(`/x`)")], None),
            (vec![(rule, "Host(`")], None),
            (vec![], None),
            (
                vec![
                    ("traefik.http.routers.a.rule", "PathPrefix(`/`)"),
                    ("traefik.http.routers.b.rule", "Host(`b.com`)"),
                    ("traefik.http.routers.c.rule", "Host(`c.com`)"),
                    ("traefik.http.routers.c.tls", "true"),
                ],
                Some("http://b.com"),
            ),
        ] {
            assert_eq!(traefik_url(&labels(&pairs)).as_deref(), expected, "{pairs:?}");
        }
        let web = container("web", &[(rule, "Host(`a.com`)")]);
        assert_eq!(label_settings(&[&web]).guessed_url.as_deref(), Some("http://a.com"));
    }

    #[test]
    fn one_off() {
        let run = container("a", &[("com.docker.compose.oneoff", "True")]);
        let service = container("a", &[("com.docker.compose.oneoff", "False")]);
        let removed = Container { auto_remove: true, ..container("a", &[]) };
        let shell = Container { tty: true, ..removed.clone() };
        // `docker run -it ubuntu` vs a service with `tty: true`
        let kept = Container { tty: true, attach_stdin: true, ..container("a", &[]) };
        let console = Container { tty: true, ..container("a", &[]) };
        let all = [&run, &service, &removed, &shell, &kept, &console];
        assert_eq!(all.map(is_one_off), [true, false, false, true, true, false]);
    }
}
