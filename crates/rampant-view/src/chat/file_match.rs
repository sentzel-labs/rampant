//! How well what is typed matches a file's path, for the composer's `@`
//! and the file picker.

use rampant_core::fuzzy::{positions, score};

/// A match on a path's name, over one anywhere in it.
const NAME: i32 = 64;

/// How well `query` matches `path`: its name scores higher than the rest.
pub fn path_score(query: &str, path: &str) -> Option<i32> {
    // The name is part of the path, so what the path lacks it lacks too.
    let whole = score(query, path)?;
    if query.contains('/') {
        return Some(whole);
    }
    let name = crate::paths::basename(path.trim_end_matches('/'));
    Some(match score(query, name) {
        Some(s) if whole > s => whole,
        Some(s) => s + NAME,
        None => whole,
    })
}

/// Which characters of `path` [`path_score`] matched `query` to.
pub fn path_hits(query: &str, path: &str) -> Vec<usize> {
    let trimmed = path.trim_end_matches('/');
    let (dir, name) = trimmed.rsplit_once('/').unwrap_or(("", trimmed));
    let base = if dir.is_empty() {
        0
    } else {
        dir.chars().count() + 1
    };
    if !query.contains('/') {
        let whole = score(query, path);
        if let Some(s) = score(query, name)
            && whole.is_none_or(|w| w <= s)
        {
            return positions(query, name)
                .into_iter()
                .map(|i| i + base)
                .collect();
        }
    }
    positions(query, path)
}
