//! The context figure is independent of the per-turn activity line.
use super::*;
use serde_json::{Value, json};

fn event(value: Value) -> ConnectionOutput {
    ConnectionOutput::Event(serde_json::from_value(value).unwrap())
}

fn tokens(id: &str) -> ConnectionOutput {
    event(json!({
        "ev":"token_usage", "session_id":id, "input":9_000, "output":501,
        "cache_read_input":5_000, "cache_creation_input":1_000, "effective_budget":32_000
    }))
}

fn route(provider: &str, model: &str) -> ConnectionOutput {
    event(json!({
        "ev":"runtime_info", "session_id":"s", "routes":[], "provider":provider,
        "model":model, "auth_method":"oauth", "account_label":"work"
    }))
}

#[test]
fn prompt_counts_match_daemon_without_changing_live_turn_counters() {
    for (provider, used) in [("anthropic", 15_000), ("Claude", 15_000), ("OpenAI", 9_000)] {
        let mut session = SessionState::default();
        session.session_id = Some("s".into());
        session.apply(route(provider, "model"));
        session.apply_intent(LocalIntent::UserSentMessage("test".into()));
        session.apply(tokens("s"));
        session.apply(tokens("s")); // streaming snapshot, not a delta
        assert_eq!(session.live_tokens(), Some((9_000, 501)));
        session.apply(event(json!({"ev":"turn_done", "session_id":"s"})));
        session.apply(route(provider, "model"));
        assert!(session.live_tokens().is_none());
        assert_eq!(session.context_window.used, Some(used));
        assert_eq!(session.context_window.budget, Some(32_000));

        // Legacy events omit both cache and budget. Neither carries over.
        session.apply(event(
            json!({"ev":"token_usage", "session_id":"s", "input":901, "output":99}),
        ));
        assert_eq!(session.context_window.used, Some(901));
        assert_eq!(session.context_window.budget, None);
        session.apply(event(json!({"ev":"context_cap_changed", "session_id":"s",
            "max_context_tokens":null, "effective_budget":128_000})));
        assert_eq!(session.context_window.budget, Some(128_000));
        assert_eq!(session.context_window.used, Some(901));
        session.apply(event(
            json!({"ev":"token_usage", "session_id":"s", "input":0,
            "output":99, "effective_budget":0}),
        ));
        assert_eq!(session.context_window, ContextWindow::default());
    }
}

#[test]
fn context_never_crosses_sessions_routes_or_compactions() {
    let mut session = SessionState::default();
    session.apply(tokens("other"));
    assert_eq!(session.context_window, ContextWindow::default());
    session.session_id = Some("s".into());
    session.apply(route("anthropic", "first"));
    session.apply(tokens("s"));
    let current = session.context_window;
    session.apply(tokens("other"));
    session.apply(event(
        json!({"ev":"context_cap_changed", "session_id":"other",
        "max_context_tokens":1, "effective_budget":1}),
    ));
    session.apply(event(
        json!({"ev":"compacted", "session_id":"other", "message":"wrong"}),
    ));
    assert_eq!(session.context_window, current);
    session.apply(event(
        json!({"ev":"compacted", "session_id":"s", "message":"done"}),
    ));
    assert!(session.context_window.used.is_none());
    for reset in [
        route("anthropic", "second"),
        event(json!({"ev":"model_info", "session_id":"s", "provider":"openai"})),
        ConnectionOutput::Phase(ConnectionPhase::Disconnected),
        event(json!({"ev":"attached", "session":{"session_id":"s", "status":"idle"}})),
    ] {
        session.apply(tokens("s"));
        assert!(session.context_window.used.is_some());
        session.apply(reset);
        assert_eq!(session.context_window, ContextWindow::default());
    }
    session.apply(tokens("s"));
    session.apply_intent(LocalIntent::ClearedConversation);
    assert_eq!(session.context_window, ContextWindow::default());
    session.apply(route("anthropic", "first"));
    session.apply(tokens("s"));
    session.apply(event(
        json!({"ev":"attached", "session":{"session_id":"new", "status":"idle"}}),
    ));
    session.apply(tokens("s"));
    assert_eq!(session.context_window, ContextWindow::default());
    assert!(session.account_label.is_none() && session.provider_name.is_none());
}

#[test]
fn the_measured_context_use_returns_after_a_restart_only_with_the_same_prompts() {
    let mut live = SessionState::default();
    live.session_id = Some("s".into());
    live.apply(route("anthropic", "model"));
    live.apply_intent(LocalIntent::UserSentMessage("first".into()));
    live.apply(tokens("s"));
    let used = live.context_window.used.unwrap();
    let sample = live.context_sample.expect("a turn measured the prompt");
    assert_eq!(sample.used, used);
    assert_eq!(sample.budget, Some(32_000));
    assert_eq!(sample.prompts, 1);

    // A fresh state for the same session: nothing is known until history says
    // the same prompt count, and then the stored value returns.
    let mut restored = SessionState::default();
    restored.session_id = Some("s".into());
    restored.context_sample = Some(sample);
    restored.apply(event(json!({"ev":"attached", "session":{"session_id":"s", "status":"idle"}})));
    restored.apply(event(json!({
        "ev":"history", "session_id":"s", "messages":[{"role":"user", "content":"first"}]
    })));
    assert_eq!(restored.context_window.used, Some(used));
    assert_eq!(restored.context_window.budget, Some(32_000));

    // One more prompt means the stored measurement is stale: hide it until the
    // next turn measures again.
    let mut stale = SessionState::default();
    stale.session_id = Some("s".into());
    stale.context_sample = Some(sample);
    stale.apply(event(json!({"ev":"attached", "session":{"session_id":"s", "status":"idle"}})));
    stale.apply(event(json!({
        "ev":"history", "session_id":"s",
        "messages":[{"role":"user", "content":"first"}, {"role":"user", "content":"second"}]
    })));
    assert_eq!(stale.context_window, ContextWindow::default());
    // A compaction drops the measurement for good.
    live.apply(event(json!({"ev":"compacted", "session_id":"s", "message":"done"})));
    assert!(live.context_sample.is_none());
}

#[test]
fn the_measured_context_use_survives_a_reattach_when_the_newest_prompt_is_the_same() {
    // Two prompts, the first with an image. The measurement after the second
    // turn is what the bar shows.
    let mut live = SessionState::default();
    live.session_id = Some("s".into());
    live.apply(route("anthropic", "model"));
    live.apply_intent(LocalIntent::UserSentMessage("with a picture".into()));
    live.attach_images_to_last_prompt(vec![SessionImage::from_picker(
        "image/png".into(),
        vec![1, 2, 3],
    )]);
    live.apply(tokens("s"));
    live.apply_intent(LocalIntent::UserSentMessage("second".into()));
    live.apply(tokens("s"));
    let used = live.context_window.used.unwrap();
    let sample = live.context_sample.expect("measured");
    assert_eq!(sample.prompts, 2);

    // The server's history for the same turns, with the newest prompt intact.
    for messages in [
        json!([{"role":"user","content":"with a picture"},
               {"role":"assistant","content":"answer"},
               {"role":"user","content":"second"},
               {"role":"assistant","content":"answer two"}]),
        // A history reply that omits the first, image-bearing row.
        json!([{"role":"user","content":"second"},
               {"role":"assistant","content":"answer two"}]),
    ] {
        let mut restored = SessionState::default();
        restored.session_id = Some("s".into());
        restored.context_sample = Some(sample);
        restored.apply(event(json!({"ev":"attached", "session":{"session_id":"s", "status":"idle"}})));
        restored.apply(event(json!({"ev":"history", "session_id":"s", "messages":messages})));
        assert_eq!(restored.context_window.used, Some(used), "the same newest prompt keeps the value");
    }

    // A newer prompt from another device makes the value stale.
    let mut stale = SessionState::default();
    stale.session_id = Some("s".into());
    stale.context_sample = Some(sample);
    stale.apply(event(json!({"ev":"attached", "session":{"session_id":"s", "status":"idle"}})));
    stale.apply(event(json!({"ev":"history", "session_id":"s",
        "messages":[{"role":"user","content":"second"},{"role":"user","content":"from the laptop"}]})));
    assert_eq!(stale.context_window, ContextWindow::default());
}

#[test]
fn the_history_prompt_tokens_fill_the_window_without_a_stored_sample() {
    // A session this phone never ran a turn in: only the history knows.
    let mut session = SessionState::default();
    session.session_id = Some("s".into());
    session.apply(route("anthropic", "model"));
    session.apply(event(json!({"ev":"attached", "session":{"session_id":"s", "status":"idle"}})));
    session.apply(event(json!({"ev":"history", "session_id":"s", "messages":[
        {"role":"user","content":"first"},
        {"role":"assistant","content":"one","response_stats":{"input_tokens":29,"output_tokens":40,"cache_read_tokens":4_971}},
        {"role":"user","content":"second"},
        {"role":"assistant","content":"two","response_stats":{"input_tokens":29,"output_tokens":40,"cache_read_tokens":12_697}}
    ]})));
    assert_eq!(session.context_window.used, Some(12_726), "the last measured turn");
    assert_eq!(session.context_window.budget, None, "the history carries no budget");
    let sample = session.context_sample.expect("the history refreshes the stored sample");
    assert_eq!(sample.used, 12_726);
    assert_eq!(sample.prompts, 2);
}

#[test]
fn a_compaction_after_the_last_history_measurement_hides_the_value() {
    let mut session = SessionState::default();
    session.session_id = Some("s".into());
    session.apply(route("anthropic", "model"));
    session.apply(event(json!({"ev":"attached", "session":{"session_id":"s", "status":"idle"}})));
    session.apply(event(json!({"ev":"history", "session_id":"s", "messages":[
        {"role":"user","content":"first"},
        {"role":"assistant","content":"one","response_stats":{"input_tokens":9_000}},
        {"role":"system","content":"Session compacted. Earlier messages were summarized."}
    ]})));
    assert!(session.context_window.used.is_none(), "a compaction makes the old count stale");
    assert!(session.context_sample.is_none());
}

#[test]
fn a_hidden_pre_compaction_measurement_is_not_shown() {
    let stub = "Earlier conversation compacted - 4 historical messages hidden from the UI. Scroll to the top to load older history. Hidden user prompts: 2.";
    let hidden = json!([
        {"role":"system","content":stub},
        {"role":"user","content":"first"},
        {"role":"assistant","content":"one","response_stats":{"input_tokens":9_000}},
        {"role":"user","content":"second"},
        {"role":"assistant","content":"two","response_stats":{"input_tokens":12_000}}
    ]);
    let mut session = SessionState::default();
    session.session_id = Some("s".into());
    session.apply(route("anthropic", "model"));
    session.apply(event(json!({"ev":"attached", "session":{"session_id":"s", "status":"idle"}})));
    session.apply(event(json!({"ev":"history", "session_id":"s", "messages":hidden})));
    assert!(session.context_window.used.is_none(), "both turns sit in the hidden part");

    // A turn after the compaction measures again and shows again.
    let mut measured = SessionState::default();
    measured.session_id = Some("s".into());
    measured.apply(route("anthropic", "model"));
    measured.apply(event(json!({"ev":"attached", "session":{"session_id":"s", "status":"idle"}})));
    measured.apply(event(json!({"ev":"history", "session_id":"s", "messages":[
        {"role":"system","content":stub},
        {"role":"user","content":"first"},
        {"role":"assistant","content":"one","response_stats":{"input_tokens":9_000}},
        {"role":"user","content":"second"},
        {"role":"assistant","content":"two","response_stats":{"input_tokens":12_000}},
        {"role":"user","content":"third"},
        {"role":"assistant","content":"three","response_stats":{"input_tokens":15_000}}
    ]})));
    assert_eq!(measured.context_window.used, Some(15_000));
}

#[test]
fn the_context_command_reads_first_when_no_measurement_exists() {
    let mut session = SessionState::default();
    session.session_id = Some("s".into());
    session.begin_context_report();
    let notice = session.notices.last().expect("a reading row");
    assert_eq!(notice.message, "Reading context…");
    session.apply(event(json!({
        "ev":"runtime_command_result", "session_id":"s", "command":"context",
        "message":"{ snapshot }",
        "data":{"context_window":1000000,"effective_tools":[{"name":"bash"}],"messages":[{"role":"user"}]}
    })));
    let notices: Vec<&str> = session.notices.iter().map(|n| n.message.as_str()).collect();
    assert_eq!(notices, ["1 tool · 1 message"], "the counts replace the reading row");
}

#[test]
fn the_context_command_answers_at_once_and_gains_the_counts_later() {
    let mut session = SessionState::default();
    session.session_id = Some("s".into());
    session.apply(route("anthropic", "model"));
    session.apply_intent(LocalIntent::UserSentMessage("first".into()));
    session.apply(tokens("s"));
    session.notices.clear();
    session.begin_context_report();
    let id = session.context_report.expect("the report waits for the counts");
    let notice = session.notices.iter().find(|n| n.id == id).unwrap();
    assert!(notice.message.starts_with("Context 15k of 32k used ("), "{}", notice.message);
    session.apply(event(json!({
        "ev":"runtime_command_result", "session_id":"s", "command":"context",
        "message":"{ huge snapshot }",
        "data":{
            "context_window":32000,
            "effective_tools":[{"name":"bash"},{"name":"read"}],
            "messages":[{"role":"user"},{"role":"assistant"}]
        }
    })));
    let notices: Vec<&str> = session.notices.iter().map(|n| n.message.as_str()).collect();
    assert_eq!(notices.len(), 1, "the counts replace the same notice: {notices:?}");
    assert!(notices[0].ends_with(" · 2 tools · 2 messages"), "{}", notices[0]);
    assert!(notices[0].contains("used"));
    assert!(session.context_report.is_none());
}
