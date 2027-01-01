//! The instruction files an agent loads at the start of a session, and
//! their size (`agents.instruction_lines`).
//!
//! Long instruction files cost tokens every turn for little gain, so
//! Rampant measures what the harness will read and warns past a threshold:
//!
//! - Claude Code reads `CLAUDE.md`, `.claude/CLAUDE.md` and `CLAUDE.local.md`
//!   in the worktree and each parent up to the repository's root, the
//!   files they import with `@path` (recursively, [`MAX_IMPORT_DEPTH`]
//!   deep), and `CLAUDE.md` in its configuration directory (`~/.claude`).
//! - Pi reads `AGENTS.md` (else `CLAUDE.md`) in the same folders, and
//!   `AGENTS.md` in its agent directory (`~/.pi/agent`).
//!
//! Tokens are estimated as a quarter of the characters.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use rampant_model::Harness;

/// How deep `@path` imports are followed, as Claude Code does.
pub const MAX_IMPORT_DEPTH: usize = 5;

/// `agents.instruction_lines`'s default.
pub const DEFAULT_LINES: u32 = 100;

/// One file read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    pub path: PathBuf,
    pub lines: usize,
    pub chars: usize,
    /// Of the project (the worktree and its parents), not the user's own.
    pub project: bool,
    hash: u64,
}

/// What a session's agent reads.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Measure {
    pub files: Vec<File>,
}

impl Measure {
    /// The project's files' lines, which the threshold applies to.
    pub fn project_lines(&self) -> usize {
        self.files
            .iter()
            .filter(|f| f.project)
            .map(|f| f.lines)
            .sum()
    }

    pub fn lines(&self) -> usize {
        self.files.iter().map(|f| f.lines).sum()
    }

    /// The estimated tokens of every file, the user's too.
    pub fn tokens(&self) -> usize {
        self.files
            .iter()
            .map(|f| f.chars)
            .sum::<usize>()
            .div_ceil(4)
    }

    /// Whether the project's files pass `limit` lines; `0` never does.
    pub fn over(&self, limit: u32) -> bool {
        limit != 0 && self.project_lines() > limit as usize
    }

    /// Changes when any project file is added, removed or edited.
    pub fn fingerprint(&self) -> u64 {
        let mut h = Fnv::default();
        for f in self.files.iter().filter(|f| f.project) {
            h.write(f.path.as_os_str().as_encoded_bytes());
            h.write(&f.hash.to_le_bytes());
        }
        h.0
    }

    /// One line, as session info and doctor show it.
    pub fn summary(&self) -> String {
        if self.files.is_empty() {
            return "none".to_owned();
        }
        let project = self.files.iter().filter(|f| f.project).count();
        format!(
            "{} lines in {project} project file{}, {} in all, about {} tokens",
            self.project_lines(),
            if project == 1 { "" } else { "s" },
            self.lines(),
            self.tokens()
        )
    }

    /// The warning for the project's files past `limit`, if they are.
    pub fn warning(&self, limit: u32) -> Option<String> {
        self.over(limit).then(|| {
            format!(
                "The agent instructions here are {} lines (about {} tokens a session), over \
                 the {limit} set by agents.instruction_lines. Keep them short; move rules a \
                 check can enforce into checks and deeper guidance into skills.",
                self.project_lines(),
                self.tokens()
            )
        })
    }
}

/// The folders from the repository's root (the nearest parent of `dir` with
/// `.git`, else `dir` itself) down to `dir`.
fn folders(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for d in dir.ancestors() {
        out.push(d.to_path_buf());
        if d.join(".git").exists() {
            out.reverse();
            return out;
        }
    }
    vec![dir.to_path_buf()]
}

/// The user's directory `harness` keeps its own instructions in, by default.
pub fn default_user_dir(harness: Harness, home: &Path) -> PathBuf {
    match harness {
        Harness::Claude => home.join(".claude"),
        Harness::Pi => home.join(".pi/agent"),
    }
}

/// What `harness` reads for a session in `worktree`, with its own
/// configuration in `user_dir`; `home` resolves `@~/` imports.
pub fn measure(
    harness: Harness,
    worktree: &Path,
    user_dir: Option<&Path>,
    home: Option<&Path>,
) -> Measure {
    let mut reader = Reader {
        seen: HashSet::new(),
        files: Vec::new(),
        home,
        imports: harness == Harness::Claude,
    };
    if let Some(dir) = user_dir {
        let names: &[&str] = match harness {
            Harness::Claude => &["CLAUDE.md"],
            Harness::Pi => &["AGENTS.md"],
        };
        for name in names {
            reader.read(&dir.join(name), false, 0);
        }
    }
    for dir in folders(worktree) {
        match harness {
            Harness::Claude => {
                for name in ["CLAUDE.md", ".claude/CLAUDE.md", "CLAUDE.local.md"] {
                    reader.read(&dir.join(name), true, 0);
                }
            }
            Harness::Pi => {
                let agents = dir.join("AGENTS.md");
                match agents.is_file() {
                    true => reader.read(&agents, true, 0),
                    false => reader.read(&dir.join("CLAUDE.md"), true, 0),
                }
            }
        }
    }
    Measure {
        files: reader.files,
    }
}

struct Reader<'a> {
    seen: HashSet<PathBuf>,
    files: Vec<File>,
    home: Option<&'a Path>,
    imports: bool,
}

impl Reader<'_> {
    fn read(&mut self, path: &Path, project: bool, depth: usize) {
        let Ok(canonical) = fs::canonicalize(path) else {
            return;
        };
        if !canonical.is_file() || !self.seen.insert(canonical) {
            return;
        }
        let Ok(text) = fs::read_to_string(path) else {
            return;
        };
        let mut hash = Fnv::default();
        hash.write(text.as_bytes());
        self.files.push(File {
            path: path.to_path_buf(),
            lines: text.lines().count(),
            chars: text.chars().count(),
            project,
            hash: hash.0,
        });
        if !self.imports || depth >= MAX_IMPORT_DEPTH {
            return;
        }
        let base = path.parent().unwrap_or(Path::new("/"));
        for import in imports(&text) {
            let target = match import.strip_prefix("~/") {
                Some(rest) => match self.home {
                    Some(home) => home.join(rest),
                    None => continue,
                },
                None => base.join(import),
            };
            self.read(&target, project, depth + 1);
        }
    }
}

/// The `@path` imports `text` names outside code spans and blocks.
pub fn imports(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut fenced = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        let mut in_code = false;
        let mut prev_space = true;
        for (i, c) in line.char_indices() {
            if c == '`' {
                in_code = !in_code;
            } else if c == '@' && !in_code && prev_space {
                let rest = &line[i + 1..];
                let end = rest
                    .find(|c: char| c.is_whitespace() || c == '`')
                    .unwrap_or(rest.len());
                let path = rest[..end].trim_end_matches([',', ';', ')', ':', '.']);
                if !path.is_empty() {
                    out.push(path);
                }
            }
            prev_space = c.is_whitespace() || c == '(';
        }
    }
    out
}

/// FNV-1a: stable across builds, for fingerprints kept on disk.
struct Fnv(u64);

impl Default for Fnv {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl Fnv {
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 ^= u64::from(*b);
            self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn imports_skip_code_and_emails() {
        let text = "See @docs/a.md and @~/b.md.\nmail me@x.com\n`@not`\n```\n@fenced\n```\n(@c.md)";
        assert_eq!(imports(text), vec!["docs/a.md", "~/b.md", "c.md"]);
    }

    #[test]
    fn claude_reads_parents_imports_and_the_user_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        let home = dir.path().join("home");
        fs::create_dir_all(root.join(".git")).unwrap();
        write(&root.join("CLAUDE.md"), "root\n@docs/more.md\n");
        write(&root.join("docs/more.md"), "a\nb\n@deeper.md\n@more.md\n");
        write(&root.join("docs/deeper.md"), "c\n");
        write(&root.join("sub/.claude/CLAUDE.md"), "sub\n");
        write(&root.join("sub/CLAUDE.local.md"), "local\n@~/shared.md\n");
        write(&home.join("shared.md"), "shared\n");
        write(&home.join(".claude/CLAUDE.md"), "mine\n");
        // Above the repository: not read.
        write(&dir.path().join("CLAUDE.md"), "outside\n");
        let user = default_user_dir(Harness::Claude, &home);
        let m = measure(Harness::Claude, &root.join("sub"), Some(&user), Some(&home));
        let names: Vec<_> = (m.files.iter())
            .map(|f| {
                f.path
                    .strip_prefix(dir.path())
                    .unwrap()
                    .display()
                    .to_string()
            })
            .collect();
        assert_eq!(
            names,
            [
                "home/.claude/CLAUDE.md",
                "repo/CLAUDE.md",
                "repo/docs/more.md",
                "repo/docs/deeper.md",
                "repo/sub/.claude/CLAUDE.md",
                "repo/sub/CLAUDE.local.md",
                "home/shared.md",
            ]
        );
        assert_eq!(m.project_lines(), 2 + 4 + 1 + 1 + 2 + 1);
        assert_eq!(m.lines(), m.project_lines() + 1);
    }

    #[test]
    fn imports_stop_at_the_depth_cap() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..10 {
            write(
                &dir.path().join(format!("{i}.md")),
                &format!("@{}.md\n", i + 1),
            );
        }
        fs::rename(dir.path().join("0.md"), dir.path().join("CLAUDE.md")).unwrap();
        let m = measure(Harness::Claude, dir.path(), None, None);
        assert_eq!(m.files.len(), MAX_IMPORT_DEPTH + 1);
    }

    #[test]
    fn pi_reads_agents_md_else_claude_md() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join(".git")).unwrap();
        write(&dir.path().join("AGENTS.md"), "a\n@x.md\n");
        write(&dir.path().join("CLAUDE.md"), "ignored\n");
        write(&dir.path().join("sub/CLAUDE.md"), "b\n");
        let m = measure(Harness::Pi, &dir.path().join("sub"), None, None);
        assert_eq!(m.files.len(), 2);
        assert_eq!(m.project_lines(), 3);
    }

    #[test]
    fn the_threshold_counts_project_files_and_zero_disables_it() {
        let dir = tempfile::tempdir().unwrap();
        write(&dir.path().join("CLAUDE.md"), &"x\n".repeat(101));
        let m = measure(Harness::Claude, dir.path(), None, None);
        assert!(m.over(100));
        assert!(!m.over(101));
        assert!(!m.over(0));
        assert!(m.warning(100).unwrap().contains("101 lines"));
        assert_eq!(m.tokens(), 51);
        let before = m.fingerprint();
        write(&dir.path().join("CLAUDE.md"), &"y\n".repeat(101));
        let after = measure(Harness::Claude, dir.path(), None, None).fingerprint();
        assert_ne!(before, after);
    }
}
