use cards::{cli::ContextArgs, provenance};
use serde_json::json;
use std::{collections::BTreeMap, fs};

#[test]
fn human_identity_does_not_invent_agent_metadata() {
    let environment = BTreeMap::from([("USER".into(), "alice".into())]);
    let context = provenance::resolve(&ContextArgs::default(), &environment).unwrap();
    assert_eq!(context.user.as_deref(), Some("alice"));
    assert_eq!(context.session_id, None);
    assert_eq!(context.model, None);
    assert_eq!(context.log_lines(), vec!["  User: alice"]);
}

#[test]
fn incomplete_agent_context_cannot_fall_back_to_human() {
    let environment = BTreeMap::from([
        ("USER".into(), "alice".into()),
        ("C_AGENT".into(), "observed-agent".into()),
    ]);
    let error = provenance::resolve(&ContextArgs::default(), &environment).unwrap_err();
    assert!(error.to_string().contains("no caller session ID"));
}

#[test]
fn claude_observation_matches_session_and_excludes_sidechains() {
    let directory = tempfile::tempdir().unwrap();
    let transcript = directory.path().join("session.jsonl");
    let records = [
        json!({"type":"assistant", "sessionId":"session", "message":{"model":"claude-sonnet-4-5"}, "effort":"medium", "timestamp":"2026-10-04T12:00:00Z"}),
        json!({"type":"assistant", "sessionId":"other", "message":{"model":"wrong-session"}, "effort":"high"}),
        json!({"type":"assistant", "sessionId":"session", "isSidechain":true, "message":{"model":"wrong-agent"}, "effort":"high"}),
    ];
    let mut text = records
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    text.push_str("\n{partial");
    fs::write(&transcript, text).unwrap();
    let environment = BTreeMap::from([
        ("C_HARNESS".into(), "claude-code".into()),
        ("C_SESSION_ID".into(), "session".into()),
        (
            "C_TRANSCRIPT_PATH".into(),
            transcript.to_string_lossy().into_owned(),
        ),
    ]);
    let context = provenance::resolve(&ContextArgs::default(), &environment).unwrap();
    assert_eq!(context.agent, "sonnet-4.5-medium");
    assert!(context.coordinator);
    assert_eq!(context.observed_at.as_deref(), Some("2026-10-04T12:00:00Z"));
}

#[test]
fn explicit_model_and_effort_do_not_require_transcript_reads() {
    let arguments = ContextArgs {
        session_id: Some("session".into()),
        model: Some("gpt-6.1-sol".into()),
        effort: Some("medium".into()),
        ..Default::default()
    };
    let context = provenance::resolve(&arguments, &BTreeMap::new()).unwrap();
    assert_eq!(context.agent, "gpt-6.1-sol-medium");
    assert_eq!(context.source.as_deref(), Some("explicit/environment"));
}
