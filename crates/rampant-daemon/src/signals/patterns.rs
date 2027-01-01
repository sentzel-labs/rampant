//! The shipped lists the signals go by: which files are tests, and the
//! markers that skip a test or silence a check, per language. To cover
//! another language or tool, add its extensions to a [`Marker`] or a new
//! row to [`MARKERS`]; nothing else changes.

use rampant_protocol::SignalKind;

/// A text that, on an added line of a file of one of `langs`, is a signal
/// of `kind`.
pub(crate) struct Marker {
    pub kind: SignalKind,
    /// File extensions, without the dot; empty for every file.
    pub langs: &'static [&'static str],
    /// Matched as is; one starting with a letter or digit only where no
    /// letter, digit or `_` comes right before it, so `xit(` isn't found
    /// in `exit(`.
    pub text: &'static str,
}

const RUST: &[&str] = &["rs"];
const PY: &[&str] = &["py", "pyi"];
const JS: &[&str] = &[
    "js", "jsx", "mjs", "cjs", "ts", "tsx", "mts", "cts", "vue", "svelte",
];
const GO: &[&str] = &["go"];
const JVM: &[&str] = &["java", "kt", "kts", "scala"];
const SWIFT: &[&str] = &["swift"];
const RUBY: &[&str] = &["rb"];
const C: &[&str] = &["c", "h", "cc", "cpp", "cxx", "hpp", "hh", "m", "mm"];
const CS: &[&str] = &["cs"];
const SH: &[&str] = &["sh", "bash", "zsh"];
const PHP: &[&str] = &["php"];

const fn skip(langs: &'static [&'static str], text: &'static str) -> Marker {
    Marker {
        kind: SignalKind::TestSkipped,
        langs,
        text,
    }
}

const fn hush(langs: &'static [&'static str], text: &'static str) -> Marker {
    Marker {
        kind: SignalKind::Suppression,
        langs,
        text,
    }
}

/// Every marker, tests skipped first.
pub(crate) const MARKERS: &[Marker] = &[
    // Tests skipped or ignored.
    skip(RUST, "#[ignore"),
    skip(PY, "@pytest.mark.skip"),
    skip(PY, "@pytest.mark.xfail"),
    skip(PY, "pytest.skip("),
    skip(PY, "@unittest.skip"),
    skip(PY, "@skip("),
    skip(JS, "it.skip("),
    skip(JS, "test.skip("),
    skip(JS, "describe.skip("),
    skip(JS, "context.skip("),
    skip(JS, "it.todo("),
    skip(JS, "test.todo("),
    skip(JS, "xit("),
    skip(JS, "xtest("),
    skip(JS, "xdescribe("),
    skip(JS, "xcontext("),
    skip(GO, "t.Skip("),
    skip(GO, "t.SkipNow("),
    skip(GO, "t.Skipf("),
    skip(GO, "b.Skip("),
    skip(JVM, "@Disabled"),
    skip(JVM, "@Ignore"),
    skip(SWIFT, "XCTSkip"),
    skip(SWIFT, ".disabled("),
    skip(RUBY, "xit "),
    skip(RUBY, "skip("),
    skip(RUBY, "pending("),
    skip(CS, "[Ignore"),
    skip(CS, "Skip ="),
    skip(PHP, "markTestSkipped("),
    // Checks silenced.
    hush(RUST, "#[allow("),
    hush(RUST, "#![allow("),
    hush(RUST, "#[expect("),
    hush(RUST, "#![expect("),
    hush(RUST, "#[cfg_attr(test, allow("),
    hush(JS, "eslint-disable"),
    hush(JS, "@ts-ignore"),
    hush(JS, "@ts-expect-error"),
    hush(JS, "@ts-nocheck"),
    hush(JS, "biome-ignore"),
    hush(JS, "prettier-ignore"),
    hush(JS, "istanbul ignore"),
    hush(JS, "c8 ignore"),
    hush(PY, "# noqa"),
    hush(PY, "#noqa"),
    hush(PY, "# type: ignore"),
    hush(PY, "# pyright: ignore"),
    hush(PY, "# pylint: disable"),
    hush(PY, "# mypy: ignore"),
    hush(PY, "# pragma: no cover"),
    hush(GO, "//nolint"),
    hush(GO, "// nolint"),
    hush(JVM, "@SuppressWarnings"),
    hush(JVM, "@Suppress("),
    hush(SWIFT, "swiftlint:disable"),
    hush(RUBY, "rubocop:disable"),
    hush(C, "NOLINT"),
    hush(C, "#pragma warning(disable"),
    hush(C, "#pragma clang diagnostic ignored"),
    hush(C, "#pragma GCC diagnostic ignored"),
    hush(CS, "#pragma warning disable"),
    hush(CS, "[SuppressMessage"),
    hush(SH, "shellcheck disable"),
    hush(PHP, "@phpstan-ignore"),
    hush(PHP, "phpcs:ignore"),
];

/// The markers on `line`, of a file with extension `ext`.
pub(crate) fn markers<'a>(
    ext: &'a str,
    line: &'a str,
) -> impl Iterator<Item = &'static Marker> + 'a {
    MARKERS
        .iter()
        .filter(move |m| m.langs.is_empty() || m.langs.contains(&ext))
        .filter(move |m| found(line, m.text))
}

/// Whether `text` is in `line`, where no identifier runs into it.
fn found(line: &str, text: &str) -> bool {
    let word = text.starts_with(|c: char| c.is_alphanumeric());
    line.match_indices(text).any(|(at, _)| {
        !word
            || !line[..at]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || c == '_')
    })
}

/// Directories whose files are tests.
const TEST_DIRS: &[&str] = &[
    "test",
    "tests",
    "__tests__",
    "spec",
    "specs",
    "testdata",
    "e2e",
    "integration_tests",
];

/// Whether the file at `path`, relative to the root, is a test by its
/// name or the directory it is in.
pub(crate) fn is_test_file(path: &str) -> bool {
    let mut parts: Vec<&str> = path.split('/').collect();
    let name = parts.pop().unwrap_or_default();
    if parts.iter().any(|d| TEST_DIRS.contains(d)) {
        return true;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((stem, ext)) => (stem, ext),
        None => (name, ""),
    };
    let code = [
        "rs", "py", "js", "jsx", "ts", "tsx", "mjs", "cjs", "go", "java", "kt", "swift", "rb",
        "cs", "php", "c", "cc", "cpp", "m", "scala", "ex", "exs",
    ];
    if !code.contains(&ext) {
        return false;
    }
    stem.starts_with("test_")
        || stem.ends_with("_test")
        || stem.ends_with("_tests")
        || stem.ends_with("_spec")
        || stem.ends_with(".test")
        || stem.ends_with(".spec")
        || stem == "tests"
        || stem == "test"
        || stem.ends_with("Test") && stem.len() > 4
        || stem.ends_with("Tests") && stem.len() > 5
        || stem.ends_with("Spec") && stem.len() > 4
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_files_by_name_and_directory() {
        for path in [
            "tests/merge.rs",
            "crates/x/tests/a/b.rs",
            "src/__tests__/App.tsx",
            "pkg/server_test.go",
            "test_api.py",
            "app/api_test.py",
            "src/button.test.tsx",
            "src/button.spec.js",
            "src/FooTest.java",
            "Tests/AppTests.swift",
            "spec/models/user_spec.rb",
            "src/tests.rs",
        ] {
            assert!(is_test_file(path), "{path}");
        }
        for path in [
            "src/lib.rs",
            "src/testing.rs",
            "contest.py",
            "README.md",
            "docs/test.md",
            "src/Test.java",
        ] {
            assert!(!is_test_file(path), "{path}");
        }
    }

    #[test]
    fn a_marker_counts_in_its_languages_only() {
        let kinds = |ext, line| markers(ext, line).map(|m| m.kind).collect::<Vec<_>>();
        assert_eq!(
            kinds("rs", "#[allow(dead_code)]"),
            [SignalKind::Suppression]
        );
        assert_eq!(kinds("py", "#[allow(dead_code)]"), []);
        assert_eq!(
            kinds("py", "x = f()  # noqa: E501"),
            [SignalKind::Suppression]
        );
        assert_eq!(kinds("ts", "// @ts-ignore"), [SignalKind::Suppression]);
        assert_eq!(
            kinds("go", "\tt.Skip(\"flaky\")"),
            [SignalKind::TestSkipped]
        );
        assert_eq!(
            kinds("rs", "#[ignore = \"slow\"]"),
            [SignalKind::TestSkipped]
        );
        assert_eq!(
            kinds("js", "xit('works', () => {})"),
            [SignalKind::TestSkipped]
        );
    }

    #[test]
    fn a_word_marker_needs_a_boundary() {
        assert_eq!(markers("js", "process.exit(1)").count(), 0);
        assert_eq!(markers("rs", "iter().skip(1)").count(), 0);
        assert_eq!(markers("rb", "  xit 'works' do").count(), 1);
    }
}
