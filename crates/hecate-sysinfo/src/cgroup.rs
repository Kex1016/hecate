//! Which systemd unit a process belongs to, from `/proc/<pid>/cgroup`.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UnitKind {
    Service,
    Scope,
}

/// The unit a process runs in: a service, or a scope (a session, a launcher app).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unit {
    /// `hecate-shell.service`, `app-kitty-1234.scope`: unescaped.
    pub name: String,
    pub kind: UnitKind,
    /// Of a user's manager (`user@1000.service`), with the uid, rather than of the system's.
    pub user: Option<u32>,
    /// The cgroup path the process is in.
    pub cgroup: String,
}

/// The cgroup path of the unified hierarchy (`0::/…`), else the systemd one of a v1 system.
pub fn parse_cgroup(text: &str) -> Option<String> {
    let mut v1 = None;
    for line in text.lines() {
        let mut f = line.splitn(3, ':');
        let (Some(id), Some(ctrl), Some(path)) = (f.next(), f.next(), f.next()) else {
            continue;
        };
        if id == "0" && ctrl.is_empty() {
            return Some(path.to_owned());
        }
        if ctrl == "name=systemd" {
            v1 = Some(path.to_owned());
        }
    }
    v1
}

/// systemd's `\x2d` escapes.
pub fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\'
            && b.get(i + 1) == Some(&b'x')
            && let Some(h) = s.get(i + 2..i + 4)
            && let Ok(v) = u8::from_str_radix(h, 16)
        {
            out.push(v);
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn kind(name: &str) -> Option<UnitKind> {
    if name.ends_with(".service") {
        Some(UnitKind::Service)
    } else if name.ends_with(".scope") {
        Some(UnitKind::Scope)
    } else {
        None
    }
}

/// `1000` out of `user@1000.service`.
fn manager_uid(component: &str) -> Option<u32> {
    component
        .strip_prefix("user@")?
        .strip_suffix(".service")?
        .parse()
        .ok()
}

/// The unit of a cgroup path: the innermost service or scope in it. A user manager's own
/// processes (`user@1000.service/init.scope`) are the manager's. `None` for a process in no unit
/// (a kernel thread, `/`).
pub fn unit_of(cgroup: &str) -> Option<Unit> {
    let parts: Vec<&str> = cgroup.split('/').filter(|p| !p.is_empty()).collect();
    let user = parts.iter().find_map(|p| manager_uid(p));
    let mut i = parts.iter().rposition(|p| kind(p).is_some())?;
    if parts[i] == "init.scope"
        && let Some(j) = parts[..i]
            .iter()
            .rposition(|p| kind(p) == Some(UnitKind::Service))
    {
        i = j;
    }
    let name = unescape(parts[i]);
    Some(Unit {
        kind: kind(&name)?,
        name,
        user,
        cgroup: cgroup.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v2_and_v1() {
        assert_eq!(
            parse_cgroup("0::/user.slice/x.service\n").as_deref(),
            Some("/user.slice/x.service")
        );
        let v1 = "9:name=systemd:/system.slice/a.service\n8:pids:/foo\n0::/\n";
        // the unified line comes first when there is one, even as `/`
        assert_eq!(parse_cgroup(v1).as_deref(), Some("/"));
        assert_eq!(
            parse_cgroup("9:name=systemd:/s/a.service\n8:pids:/foo\n").as_deref(),
            Some("/s/a.service")
        );
        assert_eq!(parse_cgroup(""), None);
    }

    #[test]
    fn launcher_scope() {
        let u = unit_of("/user.slice/user-1000.slice/user@1000.service/app.slice/app-hecate\\x2dlauncher-kitty-4242.scope").unwrap();
        assert_eq!(u.name, "app-hecate-launcher-kitty-4242.scope");
        assert_eq!(u.kind, UnitKind::Scope);
        assert_eq!(u.user, Some(1000));
    }

    #[test]
    fn system_service_and_session() {
        let u = unit_of("/system.slice/NetworkManager.service").unwrap();
        assert_eq!((u.name.as_str(), u.user), ("NetworkManager.service", None));
        let u = unit_of("/user.slice/user-1000.slice/session-3.scope").unwrap();
        assert_eq!(u.name, "session-3.scope");
        assert_eq!(u.user, None);
    }

    #[test]
    fn a_service_with_a_subgroup_is_the_service() {
        let u = unit_of("/system.slice/docker.service/containers/abc").unwrap();
        assert_eq!(u.name, "docker.service");
    }

    #[test]
    fn the_user_managers_init_is_the_manager() {
        let u = unit_of("/user.slice/user-1000.slice/user@1000.service/init.scope").unwrap();
        assert_eq!(u.name, "user@1000.service");
        assert_eq!(u.user, Some(1000));
        // the system's init.scope has no service around it
        assert_eq!(unit_of("/init.scope").unwrap().name, "init.scope");
    }

    #[test]
    fn no_unit() {
        assert_eq!(unit_of("/"), None);
        assert_eq!(unit_of("/user.slice"), None);
    }

    #[test]
    fn escapes() {
        assert_eq!(unescape("a\\x2db\\x5cc"), "a-b\\c");
        assert_eq!(unescape("plain"), "plain");
        assert_eq!(unescape("bad\\x2"), "bad\\x2");
    }
}
