//! Paths on a server, which only the server can resolve.

/// The home directory in paths of a server, which only the server knows:
/// they go to it with the `~`.
pub const SERVER_HOME: &str = "~";

/// `path` of a server with a leading `~` standing for `home` there. `None`
/// for one that starts with `~` while the server's home isn't known.
pub fn expand_server_tilde(path: &str, home: Option<&str>) -> Option<String> {
    let rest = match path.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => rest,
        _ => return Some(path.to_owned()),
    };
    let home = home?.trim_end_matches('/');
    match (home, rest) {
        ("", "") => Some("/".to_owned()),
        _ => Some(format!("{home}{rest}")),
    }
}
