//! Rebasing the selected worktree onto its base, as `rampant worktree rebase`
//! does: rampantd runs it, and a toast says it rebased, or the banner why it
//! didn't. A conflict stops
//! the rebase and leaves it in the worktree, as the CLI does; the banner
//! names the files and offers a terminal there to resolve it.

/// How many conflicted files a notice names.
const NAMED: usize = 3;

/// What keeps a worktree's branch from being rebased now, or merged unless
/// [it doesn't](Self::stops_merge).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BranchBusy {
    Rebasing,
    Merging,
    Updating,
    /// An agent in it runs a turn.
    Turn,
}

impl BranchBusy {
    /// Whether it keeps the branch from being merged too. rampantd says when
    /// a merge has to ask about an agent at work.
    pub fn stops_merge(&self) -> bool {
        *self != Self::Turn
    }

    /// It, as a command's reason says it.
    pub fn sentence(self) -> &'static str {
        match self {
            Self::Rebasing => "It is being rebased.",
            Self::Merging => "It is being merged.",
            Self::Updating => "It is being updated.",
            Self::Turn => "An agent in this worktree is running a turn.",
        }
    }

    /// It, as a menu item's detail says it.
    pub fn short(self) -> &'static str {
        match self {
            Self::Rebasing => "rebasing",
            Self::Merging => "merging",
            Self::Updating => "updating",
            Self::Turn => "turn running",
        }
    }
}

/// What a finished rebase says.
pub fn rebased(branch: &str, onto: &str, moved: bool, commits: Option<u64>) -> String {
    if !moved {
        return format!("{branch} is already up to date with {onto}.");
    }
    match commits {
        Some(1) => format!("Rebased {branch} onto {onto}, 1 commit."),
        Some(n) => format!("Rebased {branch} onto {onto}, {n} commits."),
        None => format!("Rebased {branch} onto {onto}."),
    }
}

/// What a rebase stopped at a conflict says.
pub fn stopped(label: &str, onto: &str, conflicts: &[String]) -> String {
    let files = match conflicts.len() {
        0 => String::new(),
        n if n <= NAMED => format!(" in {}", conflicts.join(", ")),
        n => format!(
            " in {} and {} more",
            conflicts[..NAMED].join(", "),
            n - NAMED
        ),
    };
    format!(
        "Rebasing {label} onto {onto} stopped at a conflict{files}. It is left in progress: \
         resolve it and run `git rebase --continue`, or `git rebase --abort`."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stopped_rebase_names_a_few_conflicts() {
        let files = |n: usize| (1..=n).map(|i| format!("f{i}")).collect::<Vec<_>>();
        assert!(stopped("x", "main", &files(2)).starts_with(
            "Rebasing x onto main stopped at a conflict in f1, f2. It is left in progress"
        ));
        assert!(
            stopped("x", "main", &files(5)).contains("conflict in f1, f2, f3 and 2 more. It is")
        );
        assert!(stopped("x", "main", &[]).contains("conflict. It is"));
    }
}
