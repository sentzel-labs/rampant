//! Per-test results read from what a check printed, cargo-nextest's and
//! libtest's lines, and from a JUnit XML report it wrote.

use std::collections::BTreeMap;

/// How one test went.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum TestOutcome {
    Skip,
    Pass,
    Fail,
}

impl TestOutcome {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::Skip => "skip",
        }
    }
}

/// Each test's outcome; a test seen more than once takes its worst, so a
/// nextest summary repeating a failure, or a retry that passed after it
/// failed, reads as failed.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Tests(pub BTreeMap<String, TestOutcome>);

impl Tests {
    fn add(&mut self, name: &str, outcome: TestOutcome) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        let slot = self.0.entry(name.to_owned()).or_insert(outcome);
        *slot = (*slot).max(outcome);
    }

    pub(crate) fn failed(&self) -> Vec<String> {
        (self.0.iter())
            .filter(|(_, o)| **o == TestOutcome::Fail)
            .map(|(t, _)| t.clone())
            .collect()
    }

    /// Reads the lines of nextest and libtest in `output`.
    pub(crate) fn read_output(&mut self, output: &str) {
        for line in output.lines() {
            if let Some((name, outcome)) = libtest(line).or_else(|| nextest(line)) {
                self.add(name, outcome);
            }
        }
    }

    /// Reads the `<testcase>`s of a JUnit XML report.
    pub(crate) fn read_junit(&mut self, xml: &str) {
        let mut rest = xml;
        while let Some(at) = rest.find("<testcase") {
            rest = &rest[at + "<testcase".len()..];
            let Some(end) = rest.find('>') else { break };
            let head = &rest[..end];
            let closed = head.ends_with('/');
            let name = attr(head, "name").unwrap_or_default();
            let class = attr(head, "classname").unwrap_or_default();
            let body = if closed {
                ""
            } else {
                let body = &rest[end + 1..];
                &body[..body.find("</testcase>").unwrap_or(body.len())]
            };
            let outcome = if body.contains("<failure") || body.contains("<error") {
                TestOutcome::Fail
            } else if body.contains("<skipped") {
                TestOutcome::Skip
            } else {
                TestOutcome::Pass
            };
            let full = match class.is_empty() {
                true => unescape(&name),
                false => format!("{} {}", unescape(&class), unescape(&name)),
            };
            self.add(&full, outcome);
        }
    }
}

/// `test path::name ... ok`, `FAILED` or `ignored`.
fn libtest(line: &str) -> Option<(&str, TestOutcome)> {
    let rest = line.trim().strip_prefix("test ")?;
    let (name, result) = rest.rsplit_once(" ... ")?;
    let outcome = match result.trim() {
        "ok" => TestOutcome::Pass,
        "FAILED" => TestOutcome::Fail,
        r if r.starts_with("ignored") => TestOutcome::Skip,
        _ => return None,
    };
    Some((name, outcome))
}

/// `PASS [   0.065s] (80/97) crate path::name`, or `FAIL`, `TIMEOUT` or a
/// signal in its place; the binary and test together name the test.
fn nextest(line: &str) -> Option<(&str, TestOutcome)> {
    let line = line.trim_start();
    let (status, rest) = line.split_once(char::is_whitespace)?;
    let outcome = match status {
        "PASS" => TestOutcome::Pass,
        "FAIL" | "TIMEOUT" | "LEAK-FAIL" | "ABORT" => TestOutcome::Fail,
        s if s.starts_with("SIG")
            && s.len() > 3
            && s[3..].bytes().all(|b| b.is_ascii_uppercase()) =>
        {
            TestOutcome::Fail
        }
        "SKIP" => TestOutcome::Skip,
        _ => return None,
    };
    let rest = rest.trim_start().strip_prefix('[')?;
    let (_, rest) = rest.split_once(']')?;
    let mut rest = rest.trim_start();
    if let Some(counted) = rest.strip_prefix('(') {
        rest = counted.split_once(')')?.1.trim_start();
    }
    (!rest.is_empty()).then_some((rest.trim_end(), outcome))
}

fn attr(head: &str, name: &str) -> Option<String> {
    let mut rest = head;
    loop {
        let at = rest.find(name)?;
        let before = rest[..at].chars().last();
        rest = &rest[at + name.len()..];
        if before.is_some_and(|c| !c.is_whitespace()) {
            continue;
        }
        let Some(value) = rest.trim_start().strip_prefix('=') else {
            continue;
        };
        let value = value.trim_start();
        let quote = value.chars().next()?;
        if quote != '"' && quote != '\'' {
            return None;
        }
        let value = &value[1..];
        return Some(value[..value.find(quote)?].to_owned());
    }
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn libtest_and_nextest_lines_are_read() {
        let mut t = Tests::default();
        t.read_output(
            "running 3 tests\n\
             test a::one ... ok\n\
             test a::two ... FAILED\n\
             test a::three ... ignored, slow\n\
             \x20       PASS [   0.065s] (80/97) rampant-config tests::parse\n\
             \x20       FAIL [   1.200s] rampant-config tests::broken\n\
             \x20    SIGSEGV [   0.010s] (3/97) rampant-config tests::crash\n\
             \x20       FAIL [   1.200s] rampant-config tests::broken\n\
             test result: FAILED. 1 passed; 1 failed\n",
        );
        use TestOutcome::*;
        let got: Vec<_> = t.0.iter().map(|(k, v)| (k.as_str(), *v)).collect();
        assert_eq!(
            got,
            [
                ("a::one", Pass),
                ("a::three", Skip),
                ("a::two", Fail),
                ("rampant-config tests::broken", Fail),
                ("rampant-config tests::crash", Fail),
                ("rampant-config tests::parse", Pass),
            ]
        );
        assert_eq!(t.failed().len(), 3);
    }

    #[test]
    fn a_retry_that_passed_reads_as_failed() {
        let mut t = Tests::default();
        t.read_output("    FAIL [ 0.1s] b t\n    PASS [ 0.1s] b t\n");
        assert_eq!(t.failed(), ["b t"]);
    }

    #[test]
    fn junit_testcases_are_read() {
        let mut t = Tests::default();
        t.read_junit(
            r#"<?xml version="1.0"?><testsuites><testsuite name="s">
<testcase classname="pkg.Mod" name="ok_one" time="0.1"/>
<testcase name="bad &amp; worse" classname="pkg.Mod"><failure message="x">boom</failure></testcase>
<testcase classname="pkg.Mod" name="skipped"><skipped/></testcase>
<testcase name='errs'><error/></testcase>
</testsuite></testsuites>"#,
        );
        use TestOutcome::*;
        let got: Vec<_> = t.0.iter().map(|(k, v)| (k.as_str(), *v)).collect();
        assert_eq!(
            got,
            [
                ("errs", Fail),
                ("pkg.Mod bad & worse", Fail),
                ("pkg.Mod ok_one", Pass),
                ("pkg.Mod skipped", Skip),
            ]
        );
    }
}
