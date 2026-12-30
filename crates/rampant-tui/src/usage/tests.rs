//! The usage page in the app, its reports answered by hand: what it asks
//! as it opens and as tabs and ranges change, what it draws, and the chats
//! it opens.

use crossterm::event::KeyCode;
use rampant_model::Harness as Agent;
use rampant_protocol::{
    FetchBody, FetchReq, UsageChat, UsageRange, UsageReport, UsageUse, UsageWeek,
};

use crate::history::tests::{Harness, hit};
use crate::pickers::project::now_ms;
use crate::sidebar::Item;
use crate::testing::sid;

fn usage(r: &FetchReq) -> bool {
    matches!(r, FetchReq::Usage { .. })
}

fn report(limit: bool) -> UsageReport {
    let day = 86_400_000;
    let now = now_ms();
    let mut ours = UsageChat::new(Agent::Claude);
    ours.session = Some(sid(1));
    ours.title = "fix the bug".into();
    ours.cwd = "/a".into();
    ours.last_ms = now;
    let mut outside = UsageChat::new(Agent::Claude);
    outside.native_id = Some("n1".into());
    outside.title = "a chat in a terminal".into();
    outside.cwd = "/a".into();
    outside.last_ms = now - day;
    let used = |chat, day, input| UsageUse {
        chat,
        model: 0,
        day,
        input,
        cached: 1_000,
        output: 2_000,
        cost_usd: Some(1.5),
        ..UsageUse::default()
    };
    UsageReport {
        from_ms: now - 6 * day,
        to_ms: now,
        days: (0..7).rev().map(|d| now - d * day).collect(),
        models: vec!["claude-sonnet-4-5".into()],
        chats: vec![ours, outside],
        uses: vec![used(0, 6, 150_000), used(0, 5, 40_000), used(1, 4, 20_000)],
        limit: limit.then_some(UsageWeek {
            used_pct: 42,
            resets_at_ms: now + 2 * day,
        }),
        ..UsageReport::default()
    }
}

fn answer(h: &mut Harness, limit: bool) -> FetchReq {
    h.reply(
        usage,
        FetchBody::Usage {
            report: Box::new(report(limit)),
        },
    )
}

/// The page opened, its first reports answered: Claude's tab, as Claude
/// used something.
fn opened() -> Harness {
    let mut h = Harness::new(Vec::new());
    h.run("show-usage");
    let req = answer(&mut h, false);
    let FetchReq::Usage { query } = &req else {
        unreachable!()
    };
    assert_eq!(query.harness, None);
    assert_eq!(query.range, UsageRange::Days { days: 7 });
    assert_eq!(query.midnights.len(), super::DAYS as usize);
    // The first tab is of the agent that was used.
    let req = answer(&mut h, true);
    let FetchReq::Usage { query } = &req else {
        unreachable!()
    };
    assert_eq!(query.harness, Some(Agent::Claude));
    assert_eq!(query.range, UsageRange::LimitWeek {});
    h
}

#[test]
fn it_shows_the_limit_the_totals_the_chart_and_the_chats() {
    let h = opened();
    let text = h.screen();
    for want in [
        "Claude Code",
        "All agents",
        "This limit week",
        "Weekly limit",
        "42% used",
        "Tokens in 213k",
        "cost $4.50",
        "By project",
        "alpha",
        "Chats · 2 chats",
        "fix the bug",
        "a chat in a terminal",
    ] {
        assert!(text.contains(want), "{want}: {text}");
    }
    // The chart draws bars.
    assert!(text.contains('█'), "{text}");
}

#[test]
fn split_and_range_change_what_is_asked_and_shown() {
    let mut h = opened();
    h.press(KeyCode::Char('s'));
    assert!(h.screen().contains("By model"), "{}", h.screen());
    assert!(h.screen().contains("Sonnet"), "{}", h.screen());
    h.press(KeyCode::Char('r'));
    let text = h.screen();
    assert!(text.contains("Range"), "{text}");
    assert!(text.contains("Last 30 days"), "{text}");
    // This limit week, Last limit week (not known), Last 7 days, Last 30.
    h.press(KeyCode::Down);
    h.press(KeyCode::Down);
    h.press(KeyCode::Enter);
    let (_, req) = h.asked(usage).expect("asked");
    let FetchReq::Usage { query } = &req else {
        unreachable!()
    };
    assert_eq!(query.range, UsageRange::Days { days: 30 });
    // All agents, to the right.
    h.press(KeyCode::Right);
    let (_, req) = h.asked(usage).expect("asked");
    assert!(matches!(&req, FetchReq::Usage { query } if query.harness.is_none()));
}

#[test]
fn enter_opens_a_chat_or_shows_a_session_outside_rampant_in_history() {
    let mut h = opened();
    h.press(KeyCode::Down);
    h.press(KeyCode::Enter);
    assert_eq!(h.app.opened, Some(Item::Session(sid(1))));

    let mut h = opened();
    h.press(KeyCode::Down);
    h.press(KeyCode::Down);
    h.press(KeyCode::Enter);
    let mut found = hit(9, 1000);
    found.native_id = "n1".into();
    found.title = "a chat in a terminal".into();
    let req = h.reply(
        |r| matches!(r, FetchReq::HistorySession { .. }),
        FetchBody::HistorySession {
            hit: Box::new(found),
        },
    );
    assert!(matches!(req, FetchReq::HistorySession { native_id, .. } if native_id == "n1"));
    let text = h.screen();
    assert!(text.contains("History"), "{text}");
    assert!(text.contains("a chat in a terminal"), "{text}");
    assert!(text.contains("type to search every one"), "{text}");
}

#[test]
fn tokens_and_costs_read_short() {
    assert_eq!(super::ktok(420), "420");
    assert_eq!(super::ktok(148_200), "148k");
    assert_eq!(super::ktok(1_240_000), "1.2M");
    assert_eq!(super::cost_amount(4.5), "$4.50");
    assert_eq!(super::cost_amount(1234.0), "$1,234");
}
