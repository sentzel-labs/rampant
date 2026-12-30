//! The calls on a real headless browser and a local page, when this machine
//! has a browser; skipped, saying so, when it hasn't.
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rampant_protocol::{BrowserCommand, BrowserUrl, PageSight, PageTheme, SessionId};

use super::*;

const INDEX: &str = r#"<!doctype html><html><head><meta charset="utf-8"><title>Rampant test</title>
<style>@media (prefers-color-scheme: dark) { body { background: #000; color: #fff } }</style></head>
<body><h1>Hello page</h1>
<button id="go" onclick="setTimeout(() => { out.textContent = 'Saved it' }, 300)">Save</button>
<p id="out">Not yet</p>
<form id="f" action="/done" method="get"><label>Name <input id="name" name="name"></label></form>
<a id="next" href="/next">Next page</a>
<a id="away" href="https://example.com/">Away</a>
<button id="ask" onclick="out.textContent = String(confirm('Sure?'))">Ask</button>
<button id="pop" onclick="window.open('https://example.com/')">Pop</button>
<p id="spin">Loading</p>
<script>console.log("page says", 42); setTimeout(() => spin.remove(), 500);</script>
</body></html>"#;
const NEXT: &str = "<!doctype html><title>Next</title><p>The next page</p>";
const DONE: &str = "<!doctype html><title>Done</title><p id=d></p>\
    <script>d.textContent = 'Done ' + new URLSearchParams(location.search).get('name')</script>";
const WAIT_PAGE: &str = include_str!("../tests/wait_page.html");
const WAIT_CASES: &str = include_str!("../tests/wait_cases.json");

/// Serves the test pages on a loopback port until the test ends.
fn serve() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut stream = stream;
                let mut line = String::new();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                if reader.read_line(&mut line).is_err() {
                    return;
                }
                // The rest of the request's head.
                let mut header = String::new();
                while reader.read_line(&mut header).is_ok_and(|n| n > 2) {
                    header.clear();
                }
                let path = line.split_whitespace().nth(1).unwrap_or("/");
                let path = path.split('?').next().unwrap_or("/");
                let (status, body) = match path {
                    "/" => ("200 OK", INDEX),
                    "/next" => ("200 OK", NEXT),
                    "/done" => ("200 OK", DONE),
                    "/wait" => ("200 OK", WAIT_PAGE),
                    _ => ("404 Not Found", "not here"),
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            });
        }
    });
    port
}

fn sid(text: &str) -> SessionId {
    text.parse().unwrap()
}

/// The reference the snapshot gave the line that has `what`.
fn reference(snapshot: &str, what: &str) -> String {
    let line = (snapshot.lines())
        .find(|line| line.contains(what))
        .unwrap_or_else(|| panic!("no {what} in\n{snapshot}"));
    let at = line.find("[ref=").expect("a reference") + 5;
    line[at..].split(']').next().unwrap().to_owned()
}

/// Width and height of a PNG.
fn png_size(path: &str) -> (u32, u32) {
    let bytes = std::fs::read(path).unwrap();
    assert_eq!(&bytes[1..4], b"PNG");
    let at = |i: usize| u32::from_be_bytes(bytes[i..i + 4].try_into().unwrap());
    (at(16), at(20))
}

#[test]
fn the_calls_work_on_a_local_page() {
    let places = find::Places::from_env();
    let exe = match find::browser(&places) {
        Ok(exe) => exe,
        Err(_) => return eprintln!("skipped: no Chrome, Chromium or Edge is installed here"),
    };
    eprintln!("using {}", exe.display());
    let data = tempfile::tempdir().unwrap();
    let browsers = Browsers::with_places(data.path(), places);
    let port = serve();
    let session = sid("01ARZ3NDEKTSV4RRFFQ69G5FAV");
    let store = Store::Project("test-project".into());
    let url = BrowserUrl::try_from(format!("http://127.0.0.1:{port}/")).unwrap();
    browsers.open(session, store.clone(), &url);
    let never = || false;
    let call = |command| browsers.call(session, store.clone(), command, &never);
    let ok = |command| call(command).unwrap().text;

    let snapshot = ok(BrowserCommand::Snapshot {});
    assert!(
        snapshot.starts_with("Title: \"Rampant test\"\n"),
        "{snapshot}"
    );
    assert!(
        snapshot.contains(&format!("URL: http://127.0.0.1:{port}/")),
        "{snapshot}"
    );
    assert!(snapshot.contains("Viewport: 1280x800"), "{snapshot}");
    assert!(snapshot.contains("heading \"Hello page\""), "{snapshot}");
    let save = reference(&snapshot, "button \"Save\"");

    // A click, and a wait for what it does.
    let clicked = ok(BrowserCommand::Click {
        target: save.clone(),
    });
    assert_eq!(clicked, format!("Clicked button \"Save\" ({save})."));
    let saved = PageSight::Text {
        text: "saved IT".into(),
    };
    let waited = ok(BrowserCommand::Wait {
        what: saved,
        gone: false,
        limit_ms: 5000,
    });
    assert_eq!(waited, "Waited.\nExpected \"saved IT\": yes.");
    let spin = PageSight::Element {
        target: "#spin".into(),
    };
    let gone = ok(BrowserCommand::Wait {
        what: spin,
        gone: true,
        limit_ms: 5000,
    });
    assert!(gone.ends_with("Expected #spin gone: yes."), "{gone}");
    let never_shows = PageSight::Text {
        text: "Nowhere".into(),
    };
    let failed = call(BrowserCommand::Wait {
        what: never_shows.clone(),
        gone: false,
        limit_ms: 1000,
    });
    assert_eq!(
        failed.unwrap_err(),
        "It didn't come within 1 s.\nExpected \"Nowhere\": no."
    );

    // A wait whose caller left ends.
    let left = Arc::new(AtomicBool::new(false));
    let waiter = {
        let (browsers, store, left) = (browsers.clone(), store.clone(), left.clone());
        let what = never_shows.clone();
        std::thread::spawn(move || {
            let command = BrowserCommand::Wait {
                what,
                gone: false,
                limit_ms: 60_000,
            };
            let began = Instant::now();
            let ended = || left.load(Ordering::Relaxed);
            let result = browsers.call(session, store, command, &ended);
            (result, began.elapsed())
        })
    };
    std::thread::sleep(Duration::from_millis(500));
    left.store(true, Ordering::Relaxed);
    let (result, took) = waiter.join().unwrap();
    assert!(
        result.is_err() && took < Duration::from_secs(5),
        "{result:?} {took:?}"
    );

    // The console, and eval with what it logs.
    let console = ok(BrowserCommand::Console { clear: true });
    assert_eq!(console, "[log] page says 42");
    assert_eq!(
        ok(BrowserCommand::Console { clear: false }),
        "No console messages."
    );
    let eval = call(BrowserCommand::Eval {
        expression: "console.warn('hm');\nconst t = document.title;\n({ t, n: 1 + 1 })".into(),
    })
    .unwrap();
    assert_eq!(eval.text, "{\n  \"t\": \"Rampant test\",\n  \"n\": 2\n}");
    assert_eq!(eval.log, "[warn] hm");
    let thrown = call(BrowserCommand::Eval {
        expression: "null.x".into(),
    })
    .unwrap_err();
    assert!(
        thrown.starts_with("TypeError: Cannot read properties of null"),
        "{thrown}"
    );
    let awaited = ok(BrowserCommand::Eval {
        expression: "await new Promise((r) => setTimeout(() => r('later'), 50))".into(),
    });
    assert_eq!(awaited, "\"later\"");

    // A dialog is answered for the agent, and told.
    let ask = reference(&ok(BrowserCommand::Snapshot {}), "button \"Ask\"");
    let asked = ok(BrowserCommand::Click { target: ask });
    assert!(
        asked.contains("The page opened a confirm dialog (\"Sure?\"); Rampant answered Cancel."),
        "{asked}"
    );
    assert_eq!(
        ok(BrowserCommand::Eval {
            expression: "out.textContent".into()
        }),
        "\"false\""
    );

    // Another site's page neither opens here nor in a window.
    let away = ok(BrowserCommand::Click {
        target: "#away".into(),
    });
    assert!(
        away.ends_with(
            "It tried to leave the page, which stayed. Only local web pages can open here."
        ),
        "{away}"
    );
    let popped = ok(BrowserCommand::Click {
        target: "#pop".into(),
    });
    assert!(
        popped.contains(
            "asked to open https://example.com/ in a new window; Rampant didn't open it."
        ),
        "{popped}"
    );

    // Fill and press Enter submit the form, which navigates.
    let filled = ok(BrowserCommand::Fill {
        target: "#name".into(),
        text: "Ada".into(),
    });
    assert!(filled.starts_with("Filled "), "{filled}");
    let pressed = ok(BrowserCommand::Press {
        target: Some("#name".into()),
        key: "Enter".into(),
    });
    assert!(pressed.contains("It submitted the form."), "{pressed}");
    assert!(
        pressed.ends_with(&format!(
            "The page is now at http://127.0.0.1:{port}/done?name=Ada."
        )),
        "{pressed}"
    );
    let done = PageSight::Text {
        text: "Done Ada".into(),
    };
    ok(BrowserCommand::Wait {
        what: done,
        gone: false,
        limit_ms: 5000,
    });
    // References end with their page.
    let stale = call(BrowserCommand::Click { target: save }).unwrap_err();
    assert!(stale.contains("snapshot"), "{stale}");

    // Screenshots: two pixels to the CSS pixel, at a size and theme kept.
    let shot = ok(BrowserCommand::Screenshot {
        size: None,
        theme: None,
    });
    assert_eq!(png_size(&shot), (2560, 1600));
    std::fs::remove_file(&shot).unwrap();
    let size = "390x844".parse().unwrap();
    let shot = ok(BrowserCommand::Screenshot {
        size: Some(size),
        theme: Some(PageTheme::Dark),
    });
    assert_eq!(png_size(&shot), (780, 1688));
    std::fs::remove_file(&shot).unwrap();
    let dark = ok(BrowserCommand::Eval {
        expression: "[innerWidth, matchMedia('(prefers-color-scheme: dark)').matches]".into(),
    });
    assert_eq!(dark.split_whitespace().collect::<String>(), "[390,true]");

    // Reload, and a page whose server is gone.
    let reloaded = ok(BrowserCommand::Reload {});
    assert_eq!(
        reloaded,
        format!("Reloaded http://127.0.0.1:{port}/done?name=Ada.")
    );
    let dead = TcpListener::bind("127.0.0.1:0").unwrap();
    let dead_port = dead.local_addr().unwrap().port();
    drop(dead);
    let nowhere = BrowserUrl::try_from(format!("http://127.0.0.1:{dead_port}/")).unwrap();
    browsers.open(session, store.clone(), &nowhere);
    let refused = call(BrowserCommand::Snapshot {}).unwrap_err();
    assert!(refused.starts_with("The page didn't load: "), "{refused}");

    // What a wait sees, as the app's browser saw it.
    let wait = BrowserUrl::try_from(format!("http://127.0.0.1:{port}/wait")).unwrap();
    browsers.open(session, store.clone(), &wait);
    ok(BrowserCommand::Snapshot {});
    let page = lock(&browsers.inner.tabs).by_session[&session]
        .page
        .clone()
        .unwrap();
    let cases: Vec<serde_json::Value> = serde_json::from_str(WAIT_CASES).unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    // The fades end, as a page in view would have them.
    std::thread::sleep(Duration::from_millis(1000));
    for case in cases {
        let what = match case["target"].as_str() {
            Some(target) => PageSight::Element {
                target: target.into(),
            },
            None => PageSight::Text {
                text: case["text"].as_str().unwrap().into(),
            },
        };
        let seen = calls::look(&page, &what, false, deadline).unwrap().unwrap();
        assert_eq!(seen["shows"], case["shows"], "{case}");
    }
    drop(page);

    // Another chat of the project shares its browser; closing everything
    // stops it.
    let other = sid("01ARZ3NDEKTSV4RRFFQ69G5FAW");
    browsers.open(other, store.clone(), &url);
    let title = browsers
        .call(
            other,
            store.clone(),
            BrowserCommand::Eval {
                expression: "document.title".into(),
            },
            &never,
        )
        .unwrap();
    assert_eq!(title.text, "\"Rampant test\"");
    assert_eq!(browsers.running(), 1);
    browsers.close_all();
    assert_eq!(browsers.running(), 0);
    // The project's cookies are kept in its profile.
    assert!(data.path().join("headless-browser/test-project").is_dir());
}
