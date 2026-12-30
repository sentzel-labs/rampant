//! Following a patch's lines to where they are in the patch read again
//! after it: by their text, and their order among the others.

use std::collections::HashMap;

use super::diff::DiffRows;

/// Pairs of rows compared to align a patch with the one before. Past them,
/// only lines with a text of their own and those next to them are followed.
const ALIGN_MAX: usize = 250_000;

/// Where each row of `old` is in `new`, by its text and its order among
/// the others; none for one that is gone.
pub fn carry(old: &impl DiffRows, new: &impl DiffRows) -> Vec<Option<usize>> {
    align(&texts(old), &texts(new))
}

fn texts(rows: &impl DiffRows) -> Vec<Option<String>> {
    (0..rows.rows().len())
        .map(|row| rows.text(row).map(str::to_owned))
        .collect()
}

fn align<T: Eq + std::hash::Hash>(old: &[T], new: &[T]) -> Vec<Option<usize>> {
    let head = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let tail = (old[head..].iter().rev())
        .zip(new[head..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let mut out: Vec<Option<usize>> = (0..head).map(Some).collect();
    let (a, b) = (&old[head..old.len() - tail], &new[head..new.len() - tail]);
    let between = match a.len() * b.len() <= ALIGN_MAX {
        true => longest_common(a, b),
        false => unique_runs(a, b),
    };
    out.extend(between.into_iter().map(|at| at.map(|j| head + j)));
    out.extend((0..tail).map(|k| Some(new.len() - tail + k)));
    out
}

/// The longest run of items both have in the same order.
fn longest_common<T: Eq>(a: &[T], b: &[T]) -> Vec<Option<usize>> {
    let wide = b.len() + 1;
    let mut longest = vec![0u32; (a.len() + 1) * wide];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            longest[i * wide + j] = match a[i] == b[j] {
                true => longest[(i + 1) * wide + j + 1] + 1,
                false => longest[(i + 1) * wide + j].max(longest[i * wide + j + 1]),
            };
        }
    }
    let mut out = vec![None; a.len()];
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i] == b[j] {
            out[i] = Some(j);
            (i, j) = (i + 1, j + 1);
        } else if longest[(i + 1) * wide + j] >= longest[i * wide + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

/// The items each has once, and the equal ones next to those.
fn unique_runs<T: Eq + std::hash::Hash>(a: &[T], b: &[T]) -> Vec<Option<usize>> {
    let once = |items: &[T]| {
        let mut seen: HashMap<u64, Option<usize>> = HashMap::new();
        for (i, item) in items.iter().enumerate() {
            (seen.entry(hash(item)))
                .and_modify(|at| *at = None)
                .or_insert(Some(i));
        }
        seen
    };
    let (in_a, in_b) = (once(a), once(b));
    let mut out = vec![None; a.len()];
    for (key, i) in &in_a {
        if let (Some(i), Some(Some(j))) = (i, in_b.get(key))
            && a[*i] == b[*j]
        {
            out[*i] = Some(*j);
        }
    }
    for i in 1..a.len() {
        if out[i].is_none()
            && let Some(j) = out[i - 1].map(|j: usize| j + 1)
            && b.get(j) == Some(&a[i])
        {
            out[i] = Some(j);
        }
    }
    for i in (1..a.len()).rev() {
        if out[i - 1].is_none()
            && let Some(j) = out[i].and_then(|j: usize| j.checked_sub(1))
            && b[j] == a[i - 1]
        {
            out[i - 1] = Some(j);
        }
    }
    out
}

fn hash<T: std::hash::Hash>(item: &T) -> u64 {
    use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
    BuildHasherDefault::<DefaultHasher>::default().hash_one(item)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn aligned(old: &str, new: &str) -> Vec<Option<usize>> {
        let split = |s: &str| s.chars().collect::<Vec<_>>();
        align(&split(old), &split(new))
    }

    #[test]
    fn a_line_is_followed_among_others_of_the_same_text() {
        // The second `}` stays the second as lines come above, between
        // and below.
        assert_eq!(aligned("a}b}", "xa}b}y"), [1, 2, 3, 4].map(Some));
        assert_eq!(
            aligned("a}b}c", "a}xb}yc"),
            [Some(0), Some(1), Some(3), Some(4), Some(6)]
        );
        assert_eq!(aligned("abc", "ac"), [Some(0), None, Some(1)]);
        assert_eq!(aligned("abc", ""), [None; 3]);
    }

    #[test]
    fn a_long_patch_is_followed_by_its_own_lines() {
        let old: Vec<String> = (0..3000)
            .map(|i| match i % 3 {
                0 => "}".to_owned(),
                _ => format!("line {i}"),
            })
            .collect();
        let mut new = old.clone();
        new[0] = "first".into();
        new[2999] = "last".into();
        new.insert(1500, "new".into());
        let at = align(&old, &new);
        assert_eq!((at[0], at[2999]), (None, None));
        assert!((1..1500).all(|i| at[i] == Some(i)));
        assert!((1500..2999).all(|i| at[i] == Some(i + 1)));
    }
}
