//! What an agent does with its chat's page through `rampant browser`:
//! reads the page, acts on it and captures it. A port of what the app's
//! browser pane did (rampant-app's `shell/browser/agent.rs`), with the same
//! scripts and answers, on the headless page instead of the one shown.
use std::time::{Duration, Instant};

use rampant_protocol::{BrowserCommand, BrowserReply, PageSight, PageSize, PageTheme};
use serde_json::json;

use crate::cdp::{GONE, lock};
use crate::page::{NOT_LOCAL, Page};

/// Reads and acts on the page in Rampant's own script world.
const AGENT: &str = include_str!("js/agent.js");
/// Runs an agent's code, as an async function standing where [`SLOT`]
/// does, in the page's world.
const EVAL: &str = include_str!("js/eval.js");
const SLOT: &str = "__RAMPANT_EVAL__";
/// Finds the first of `args.forms` that parses, without running any, in
/// Rampant's world, where a failed parse doesn't reach the page's console.
/// Answers -1 when the page won't let code be compiled from text.
const PARSES: &str = r#"
for (const [i, form] of args.forms.entries()) {
    try {
        new Function(`return (${form}\n)`);
        return JSON.stringify({ ok: true, text: String(i) });
    } catch (e) {
        if (!(e instanceof SyntaxError)) return JSON.stringify({ ok: true, text: "-1" });
        if (i === args.forms.length - 1) return JSON.stringify({ ok: false, error: `${e.name}: ${e.message}` });
    }
}
"#;
/// Reads what `console.js` kept, in the page's world.
const CONSOLE: &str = r#"
const read = window[Symbol.for("rampant.console")];
if (!read) return JSON.stringify({ ok: false, error: "The page's console isn't recorded. Reload the page and try again." });
const { entries, dropped } = read(args.clear);
const lines = entries.map((e) => `[${e.level}] ${e.text}`);
if (dropped) lines.unshift(`(${dropped} older messages were dropped)`);
return JSON.stringify({ ok: true, text: lines.length ? lines.join("\n") : "No console messages." });
"#;
/// Readies a page for its picture, in Rampant's world.
const SETTLE: &str = include_str!("js/settle.js");
/// Looks once for what a wait is for, in Rampant's world.
const LOOK: &str = include_str!("js/wait.js");

/// How long a call may take in all, but for one that waits by its own
/// limit, which ends before rampantd stops waiting for its answer.
const CALL_WAIT: Duration = Duration::from_secs(25);
/// How long a call waits for a page that is loading.
const LOAD_WAIT: Duration = Duration::from_secs(15);
/// How long a script may run before the call gives up on it.
const SCRIPT_WAIT: Duration = Duration::from_secs(10);
/// How long after an action a navigation it started is looked for.
const NAVIGATION_GRACE: Duration = Duration::from_millis(300);
/// How often a wait looks at the page at most, and how much longer than a
/// look took it leaves the page alone, so a slow page isn't kept busy.
const LOOKS: Duration = Duration::from_millis(100);
const LOOK_SHARE: u32 = 4;
/// How long the look at the end of a wait's limit may take.
const LAST_LOOK: Duration = Duration::from_secs(1);
/// How long a page may take to turn light or dark.
const THEME_WAIT: Duration = Duration::from_secs(6);
/// The most an answer holds, well inside what one message to rampantd may.
const MAX_ANSWER: usize = 1 << 20;

/// What a wait whose caller left answers, to nobody.
const ENDED: &str = "The call ended.";

type Answer = Result<String, String>;
pub(crate) type Reply = Result<BrowserReply, String>;

/// Does `command` on `page`, telling with its answer what became of the
/// page's dialogs and windows meanwhile. `ended` says whether whoever asked
/// is gone, which ends a wait.
pub(crate) fn call(page: &Page, command: BrowserCommand, ended: &dyn Fn() -> bool) -> Reply {
    lock(&page.core.state).calls += 1;
    // An eval's value stays as the agent's code made it.
    let mut answer = match (command.wait_limit(), command) {
        (Some(limit), BrowserCommand::Wait { what, gone, .. }) => {
            wait(page, &what, gone, limit, ended)
        }
        (_, command) => answer(page, command),
    };
    lock(&page.core.state).calls -= 1;
    let told = page.core.take_told();
    if !told.is_empty() {
        let add = |text: &mut String| {
            for line in &told {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(line);
            }
        };
        match &mut answer {
            Ok(reply) => add(&mut reply.text),
            Err(trouble) => add(trouble),
        }
    }
    bounded(answer)
}

fn bounded(answer: Reply) -> Reply {
    let bound = |mut text: String| {
        if text.len() > MAX_ANSWER {
            text.truncate(text.floor_char_boundary(MAX_ANSWER));
            text.push_str("… (cut at 1 MiB)");
        }
        text
    };
    answer
        .map(|reply| BrowserReply {
            text: bound(reply.text),
            log: bound(reply.log),
            picture: reply.picture,
        })
        .map_err(bound)
}

fn answer(page: &Page, command: BrowserCommand) -> Reply {
    let deadline = Instant::now() + CALL_WAIT;
    if let BrowserCommand::Reload {} = command {
        page.reload()?;
        loaded(page, deadline)?;
        let url = page.state(|s| s.url.clone());
        return Ok(text(format!("Reloaded {url}.")));
    }
    loaded(page, deadline)?;
    let answer = match command {
        BrowserCommand::Snapshot {} => script(
            page,
            &agent(page, json!({ "op": "snapshot" })),
            false,
            deadline,
        ),
        BrowserCommand::Click { target } => {
            act(page, json!({ "op": "click", "target": target }), deadline)
        }
        BrowserCommand::Fill { target, text } => {
            let args = json!({ "op": "fill", "target": target, "text": text });
            act(page, args, deadline)
        }
        BrowserCommand::Press { target, key } => {
            let args = json!({ "op": "press", "target": target, "key": key });
            act(page, args, deadline)
        }
        BrowserCommand::Eval { expression } => return eval(page, &expression, deadline),
        BrowserCommand::Console { clear } => script(
            page,
            &with(json!({ "clear": clear }), CONSOLE),
            true,
            deadline,
        ),
        BrowserCommand::Screenshot { size, theme } => {
            return screenshot(page, size, theme, deadline);
        }
        BrowserCommand::Reload {} | BrowserCommand::Wait { .. } => {
            unreachable!("answered above")
        }
    };
    answer.map(text)
}

fn text(text: String) -> BrowserReply {
    BrowserReply {
        text,
        ..Default::default()
    }
}

/// Why the page isn't there to look at, if so.
fn not_shown(page: &Page) -> Option<String> {
    if page.is_closed() {
        return Some(GONE.into());
    }
    page.state(|s| match (&s.trouble, s.loading) {
        (Some(trouble), _) => Some(format!("The page didn't load: {trouble}")),
        (None, true) => Some("The page is still loading.".into()),
        (None, false) => None,
    })
}

/// Waits for a page that is loading, then fails unless it loaded.
fn loaded(page: &Page, deadline: Instant) -> Result<(), String> {
    let until = deadline.min(Instant::now() + LOAD_WAIT);
    loop {
        let (loading, trouble) = page.state(|s| (s.loading, s.trouble.clone()));
        match trouble {
            _ if page.is_closed() => return Err(GONE.into()),
            Some(trouble) => return Err(format!("The page didn't load: {trouble}")),
            None if !loading => return Ok(()),
            None if Instant::now() < until => {}
            None => return Err("The page is still loading.".into()),
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The ways `code` may be meant, as async functions, in the order they
/// are tried: an expression; statements whose last line or statement is
/// the value; statements that `return` it.
fn eval_forms(code: &str) -> Vec<String> {
    let mut forms = vec![format!("async () => (\n{code}\n)")];
    if let Some(split) = code.rfind([';', '\n']) {
        let (first, last) = (&code[..split], code[split + 1..].trim());
        if !last.is_empty() {
            forms.push(format!(
                "async () => {{\n{first}\n;return (\n{last}\n);\n}}"
            ));
        }
    }
    forms.push(format!("async () => {{\n{code}\n}}"));
    forms
}

/// Runs the agent's code in the first form of it that parses, so nothing
/// runs twice, and answers with its value and what it logged.
fn eval(page: &Page, code: &str, deadline: Instant) -> Reply {
    let code = code.trim().trim_end_matches(';').trim_end();
    if code.is_empty() {
        return Err("Give JavaScript to evaluate.".into());
    }
    let (before, after) = EVAL.split_once(SLOT).expect("eval.js has its slot");
    let forms = eval_forms(code);
    let check = with(json!({ "forms": forms }), PARSES);
    let first = script(page, &check, false, deadline)?;
    let first = first.parse::<usize>().unwrap_or(0);
    let mut forms = forms.into_iter().skip(first).peekable();
    let raw = loop {
        let form = forms.next().expect("one form is left");
        let ran = run(page, &format!("{before}{form}{after}"), true, deadline);
        match ran {
            // eval.js catches whatever the code throws, so the script fails
            // with a SyntaxError only when it didn't parse, which the check
            // above can't see when the page forbids compiling.
            Err(trouble) if trouble.contains("SyntaxError") && forms.peek().is_some() => {}
            ran => break ran?,
        }
    };
    let envelope = envelope(page, &raw)?;
    let field = |name| envelope[name].as_str().unwrap_or_default().to_owned();
    let log = field("log");
    if envelope["ok"] == true {
        Ok(BrowserReply {
            text: field("text"),
            log,
            picture: None,
        })
    } else if log.is_empty() {
        Err(field("error"))
    } else {
        Err(format!("{}\nThe console got:\n{log}", field("error")))
    }
}

/// Waits until the loaded page shows `what`, or doesn't any more if `gone`.
/// Only a wait that can't succeed fails before `limit`: a page that loads,
/// fails to or doesn't answer may yet show it.
fn wait(
    page: &Page,
    what: &PageSight,
    gone: bool,
    limit: Duration,
    ended: &dyn Fn() -> bool,
) -> Reply {
    let deadline = Instant::now() + limit;
    let expected = match what {
        PageSight::Element { target } => target.trim().to_owned(),
        PageSight::Text { text } if text.trim().is_empty() => {
            return Err("Give the text to wait for.".into());
        }
        PageSight::Text { text } => format!("\"{}\"", text.replace('"', "\\\"")),
    };
    let expected = format!("Expected {expected}{}", if gone { " gone" } else { "" });
    loop {
        if ended() {
            return Err(ENDED.into());
        }
        let began = Instant::now();
        let last = began >= deadline;
        let seen = look(page, what, last, deadline + LAST_LOOK)?;
        // Read after the look: one that a new page came in between of is
        // looked at again.
        let trouble = not_shown(page);
        if let Some(seen) = &seen
            && trouble.is_none()
        {
            if seen["lost"] == true && !gone {
                return Err(format!(
                    "{expected}: no. It is not on the page any more. Take a new snapshot."
                ));
            }
            let holds = match gone {
                true => seen["shows"] == false && seen["complete"] == true,
                false => seen["shows"] == true,
            };
            if holds {
                return Ok(text(format!("Waited.\n{expected}: yes.")));
            }
        }
        if last {
            let unseen = seen.as_ref().and_then(|s| s["unseen"].as_str());
            let why = match (trouble, unseen) {
                (Some(trouble), _) => format!(" {trouble}"),
                (None, _) if seen.is_none() => " The page didn't answer.".into(),
                (None, Some(unseen)) if !gone => format!(" {unseen}"),
                _ => String::new(),
            };
            return Err(format!(
                "It didn't come within {} s.\n{expected}: no.{why}",
                limit.as_secs_f64()
            ));
        }
        let pause = LOOKS.max(began.elapsed() * LOOK_SHARE);
        let left = deadline.saturating_duration_since(Instant::now());
        std::thread::sleep(pause.min(left));
    }
}

/// What `wait.js` says of the page now, `None` if the page doesn't answer,
/// as while it goes elsewhere, or why waiting is no use.
pub(crate) fn look(
    page: &Page,
    what: &PageSight,
    why: bool,
    deadline: Instant,
) -> Result<Option<serde_json::Value>, String> {
    let given = page.refs();
    let args = match what {
        PageSight::Element { target } => json!({ "target": target, "given": given, "why": why }),
        PageSight::Text { text } => json!({ "text": text, "given": given, "why": why }),
    };
    let Ok(raw) = run(page, &with(args, LOOK), false, deadline) else {
        if page.is_closed() {
            return Err(GONE.into());
        }
        return Ok(None);
    };
    let seen = envelope(page, &raw)?;
    if seen["ok"] == true {
        Ok(Some(seen))
    } else {
        Err(seen["error"].as_str().unwrap_or_default().to_owned())
    }
}

/// `body` after a line that defines `args`.
fn with(args: serde_json::Value, body: &str) -> String {
    format!("const args = {args};\n{body}")
}

/// The driver, to do what `args` says.
fn agent(page: &Page, mut args: serde_json::Value) -> String {
    args["given"] = page.refs().into();
    with(args, AGENT)
}

/// Runs `body` as an async function in the page's world or rampant's, for
/// the text its envelope holds.
fn script(page: &Page, body: &str, page_world: bool, deadline: Instant) -> Answer {
    let raw = run(page, body, page_world, deadline)?;
    let envelope = envelope(page, &raw)?;
    let field = |name| envelope[name].as_str().unwrap_or_default().to_owned();
    if envelope["ok"] == true {
        Ok(field("text"))
    } else {
        Err(field("error"))
    }
}

/// Runs `body` as an async function in the page's world or rampant's, for
/// what it returned, or why it couldn't run.
fn run(page: &Page, body: &str, page_world: bool, deadline: Instant) -> Answer {
    if body.contains('\0') {
        return Err("The script holds a NUL character.".into());
    }
    let wait = SCRIPT_WAIT.min(deadline.saturating_duration_since(Instant::now()));
    page.run(body, page_world, wait)
}

/// A script's answer, `{ok: true, text}` or `{ok: false, error}`, noting
/// the refs it gave.
fn envelope(page: &Page, raw: &str) -> Result<serde_json::Value, String> {
    let envelope: serde_json::Value = serde_json::from_str(raw)
        .map_err(|_| "The page's script answered with something unreadable.".to_owned())?;
    if let Some(given) = envelope["given"].as_u64() {
        page.note_refs(given);
    }
    Ok(envelope)
}

/// Acts on the page, then says where it went if the action navigated.
fn act(page: &Page, args: serde_json::Value, deadline: Instant) -> Answer {
    let state = |page: &Page| page.state(|s| (s.url.clone(), s.refused));
    let (before, refused) = state(page);
    let mut text = script(page, &agent(page, args), false, deadline)?;
    std::thread::sleep(NAVIGATION_GRACE);
    let settled = loaded(page, deadline);
    let (after, refuses) = state(page);
    if let Err(trouble) = settled {
        text.push_str(&format!("\n{trouble}"));
    } else if refuses > refused {
        text.push_str(&format!(
            "\nIt tried to leave the page, which stayed. {NOT_LOCAL}"
        ));
    } else if after != before {
        text.push_str(&format!("\nThe page is now at {after}."));
    }
    Ok(text)
}

/// Lays the page out at `size` and has it see `theme`, both kept for its
/// next calls, finishes the animations that end soon, and writes the page
/// to a new PNG, answering with its path.
fn screenshot(
    page: &Page,
    size: Option<PageSize>,
    theme: Option<PageTheme>,
    deadline: Instant,
) -> Reply {
    if let Some(size) = size {
        let size = size.into();
        page.set_size(size)?;
        lock(&page.memory.look).0 = size;
    }
    if let Some(theme) = theme {
        let dark = theme == PageTheme::Dark;
        page.set_dark(dark)?;
        lock(&page.memory.look).1 = Some(dark);
        themed(page, dark, deadline)?;
    }
    let args = json!({ "size": size.map(<(u32, u32)>::from), "inView": false });
    script(page, &with(args, SETTLE), false, deadline)?;
    let left = deadline.saturating_duration_since(Instant::now());
    let bytes = page.screenshot(left.max(Duration::from_secs(1)))?;
    match rampant_core::pictures::new_png(&bytes) {
        Ok(path) => Ok(text(path.display().to_string())),
        Err(e) => Err(format!("Cannot write the screenshot: {e}")),
    }
}

/// Waits until the page sees the theme it was given, which may take it a
/// moment, or gives that up.
fn themed(page: &Page, dark: bool, deadline: Instant) -> Result<(), String> {
    const SEES: &str = "return String(matchMedia('(prefers-color-scheme: dark)').matches)";
    let until = deadline.min(Instant::now() + THEME_WAIT);
    loop {
        if run(page, SEES, false, deadline)? == dark.to_string() {
            return Ok(());
        }
        if Instant::now() >= until {
            let theme = if dark { "dark" } else { "light" };
            return Err(format!(
                "The page didn't turn {theme}. Try again, or leave out --theme."
            ));
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eval_code_is_tried_as_an_expression_then_as_statements() {
        assert_eq!(
            eval_forms("const a = 1;\nconst b = 2;\na + b"),
            [
                "async () => (\nconst a = 1;\nconst b = 2;\na + b\n)",
                "async () => {\nconst a = 1;\nconst b = 2;\n;return (\na + b\n);\n}",
                "async () => {\nconst a = 1;\nconst b = 2;\na + b\n}",
            ]
        );
        assert_eq!(eval_forms("document.title").len(), 2);
        assert_eq!(
            eval_forms("if (x) {\n  y()\n}")[1],
            "async () => {\nif (x) {\n  y()\n;return (\n}\n);\n}"
        );
    }

    #[test]
    fn answers_are_cut_at_a_mebibyte() {
        let long = "é".repeat(MAX_ANSWER);
        let reply = bounded(Ok(text(long.clone()))).unwrap();
        assert!(reply.text.len() <= MAX_ANSWER + 20);
        assert!(reply.text.ends_with("… (cut at 1 MiB)"));
        assert!(bounded(Err(long)).unwrap_err().ends_with("(cut at 1 MiB)"));
        assert_eq!(bounded(Ok(text("short".into()))).unwrap().text, "short");
    }

    #[test]
    fn the_scripts_are_whole() {
        assert_eq!(EVAL.matches(SLOT).count(), 1);
        for script in [AGENT, EVAL, LOOK, SETTLE] {
            assert!(!script.contains('\0'));
        }
        assert!(with(json!({ "a": 1 }), "return 1").starts_with("const args = {\"a\":1};\n"));
    }
}
