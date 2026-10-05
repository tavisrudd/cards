//! Resolve observed agent identity without relabelling incomplete agent contexts as human.
use crate::{Result, cli::ContextArgs};
use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};
use walkdir::WalkDir;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentContext {
    pub session_id: Option<String>,
    pub agent: String,
    pub harness: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub observed_at: Option<String>,
    pub source: Option<String>,
    pub agent_id: Option<String>,
    pub coordinator: bool,
    pub user: Option<String>,
    #[serde(skip)]
    pub turn_id: Option<String>,
    #[serde(skip)]
    pub msg_idx: Option<i64>,
}
impl AgentContext {
    pub fn clock_session(&self) -> String {
        self.session_id
            .clone()
            .unwrap_or_else(|| format!("human:{}", self.user.as_deref().unwrap_or("")))
    }
    pub fn log_lines(&self) -> Vec<String> {
        let mut lines = Vec::with_capacity(4);
        if let Some(user) = &self.user {
            lines.push(format!("  User: {user}"));
        } else {
            lines.push(format!("  Agent: {}", self.agent));
            if let Some(session) = &self.session_id {
                lines.push(format!("  Session-ID: {session}"));
            }
            if let Some(turn) = &self.turn_id {
                lines.push(format!("  Turn-ID: {turn}"));
            }
            if let Some(index) = self.msg_idx {
                lines.push(format!("  Msg-Idx: {index}"));
            }
        }
        lines
    }
    /// Reject values that could break the LOGBOOK lines or properties they
    /// are serialized into. Every mutation calls this before its first write.
    pub fn validate(&self) -> Result<()> {
        let fields = [
            ("--session-id/C_SESSION_ID", self.session_id.as_deref()),
            ("--agent/C_AGENT", Some(self.agent.as_str())),
            ("--harness/C_HARNESS", self.harness.as_deref()),
            ("--subagent-id/C_AGENT_ID", self.agent_id.as_deref()),
            ("--model/C_MODEL", self.model.as_deref()),
            ("--effort/C_EFFORT", self.effort.as_deref()),
            ("--turn-id", self.turn_id.as_deref()),
            ("USER", self.user.as_deref()),
        ];
        for (flag, value) in fields {
            if let Some(value) = value {
                field(flag, value)?;
            }
        }
        if self.msg_idx.is_some_and(|index| index < 0) {
            bail!("--msg-idx must be a nonnegative integer");
        }
        Ok(())
    }
}
/// A serialized provenance value must be nonempty and contain no control
/// characters, so it cannot end its LOGBOOK line or property early.
fn field(flag: &str, value: &str) -> Result<()> {
    if value.is_empty() {
        bail!("{flag} must not be empty");
    }
    if value.chars().any(char::is_control) {
        bail!("{flag} must be a single-line value without control characters");
    }
    Ok(())
}
fn value(args: &Option<String>, env: &BTreeMap<String, String>, key: &str) -> Option<String> {
    args.clone()
        .or_else(|| env.get(key).filter(|s| !s.is_empty()).cloned())
}
fn get(env: &BTreeMap<String, String>, key: &str) -> Option<String> {
    env.get(key).filter(|s| !s.is_empty()).cloned()
}
fn session_name(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}
pub fn signature(model: &str, effort: &str) -> String {
    let short = model.strip_prefix("claude-").unwrap_or(model);
    let parts: Vec<_> = short.split('-').collect();
    if parts.len() >= 3
        && ["opus", "sonnet", "haiku", "fable"].contains(&parts[0])
        && parts[1].bytes().all(|b| b.is_ascii_digit())
        && parts[2].bytes().all(|b| b.is_ascii_digit())
    {
        format!("{}-{}.{}-{effort}", parts[0], parts[1], parts[2])
    } else {
        format!("{short}-{effort}")
    }
}
/// A model observation from a matching transcript record.
#[derive(Debug)]
struct Observation {
    model: String,
    effort: Option<String>,
    timestamp: Option<String>,
    coordinator: bool,
}

impl Observation {
    fn as_json(&self) -> Value {
        json!({
            "model": self.model,
            "effort": self.effort,
            "observed_at": self.timestamp,
            "coordinator": self.coordinator,
        })
    }
}

fn transcript_paths(
    harness: &str,
    session: &str,
    agent: Option<&str>,
    env: &BTreeMap<String, String>,
) -> Vec<PathBuf> {
    let home = env.get("HOME").map(PathBuf::from).unwrap_or_default();
    if harness == "claude-code" {
        if let Some(path) = get(env, "C_TRANSCRIPT_PATH") {
            return vec![PathBuf::from(path)];
        }
        let base = get(env, "CLAUDE_CONFIG_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".claude"))
            .join("projects");
        let filename = match agent {
            Some(agent) => format!("agent-{agent}.jsonl"),
            None => format!("{session}.jsonl"),
        };
        return WalkDir::new(base)
            .follow_links(false)
            .into_iter()
            .filter_map(std::result::Result::ok)
            .filter(|entry| entry.file_type().is_file())
            .filter(|entry| entry.file_name() == filename.as_str())
            .filter(|entry| {
                agent.is_none()
                    || entry
                        .path()
                        .components()
                        .any(|part| part.as_os_str() == session)
            })
            .map(|entry| entry.into_path())
            .collect();
    }

    let base = get(env, "CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".codex"));
    let suffix = format!("-{session}.jsonl");
    ["sessions", "archived_sessions"]
        .into_iter()
        .flat_map(|folder| WalkDir::new(base.join(folder)).follow_links(false))
        .filter_map(std::result::Result::ok)
        .filter(|entry| entry.file_type().is_file())
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(&suffix))
        .map(|entry| entry.into_path())
        .collect()
}

fn record_observation(
    harness: &str,
    session: &str,
    agent: Option<&str>,
    first: &Value,
    record: &Value,
) -> Option<Observation> {
    let (model, effort, coordinator) = if harness == "claude-code" {
        let matching_session = record["sessionId"] == session;
        let matching_agent = match agent {
            Some(agent) => record["agentId"] == agent,
            None => record["isSidechain"] != true,
        };
        if record["type"] != "assistant" || !matching_session || !matching_agent {
            return None;
        }
        (
            record["message"]["model"].as_str(),
            record.get("perTurnEffort").or_else(|| record.get("effort")),
            agent.is_none(),
        )
    } else {
        if record["type"] != "turn_context" {
            return None;
        }
        let coordinator = first["type"] == "session_meta"
            && first["payload"]["id"] == session
            && first["payload"]["source"]
                .as_str()
                .is_some_and(|source| ["cli", "vscode", "exec", "sdk"].contains(&source));
        (
            record["payload"]["model"].as_str(),
            record["payload"].get("effort"),
            coordinator,
        )
    };
    let model = model.filter(|model| !model.is_empty() && *model != "<synthetic>")?;
    Some(Observation {
        model: model.to_owned(),
        effort: effort.and_then(Value::as_str).map(str::to_owned),
        timestamp: record["timestamp"].as_str().map(str::to_owned),
        coordinator,
    })
}

fn latest_file_observation(
    path: &Path,
    harness: &str,
    session: &str,
    agent: Option<&str>,
) -> Result<Option<Observation>> {
    let text =
        fs::read_to_string(path).with_context(|| format!("reading session {}", path.display()))?;
    let first = text
        .lines()
        .next()
        .and_then(|line| serde_json::from_str::<Value>(line).ok())
        .unwrap_or(Value::Null);
    // Ignore partial JSON records while the harness is appending its transcript.
    for line in text.lines().rev() {
        let Ok(record) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if let Some(observation) = record_observation(harness, session, agent, &first, &record) {
            return Ok(Some(observation));
        }
    }
    Ok(None)
}

fn observed(
    harness: &str,
    session: &str,
    agent: Option<&str>,
    env: &BTreeMap<String, String>,
) -> Result<(Value, PathBuf)> {
    if !session_name(session) {
        bail!("invalid session ID for transcript lookup");
    }
    if agent.is_some_and(|agent| !session_name(agent)) {
        bail!("invalid subagent ID for transcript lookup");
    }
    let mut latest: Option<(Observation, PathBuf)> = None;
    for path in transcript_paths(harness, session, agent, env) {
        let Some(observation) = latest_file_observation(&path, harness, session, agent)? else {
            continue;
        };
        if latest.as_ref().is_none_or(|(previous, _)| {
            observation.timestamp.as_deref().unwrap_or("")
                > previous.timestamp.as_deref().unwrap_or("")
        }) {
            latest = Some((observation, path));
        }
    }
    latest.map(|(observation, path)| (observation.as_json(), path))
        .ok_or_else(|| anyhow::anyhow!(
            "no model record for {harness} session {session}; supply --agent or --model and --effort"
        ))
}
pub fn resolve(args: &ContextArgs, environment: &BTreeMap<String, String>) -> Result<AgentContext> {
    for (flag, value) in [
        ("--session-id", &args.session_id),
        ("--agent", &args.agent),
        ("--harness", &args.harness),
        ("--subagent-id", &args.subagent_id),
        ("--turn-id", &args.turn_id),
        ("--model", &args.model),
        ("--effort", &args.effort),
    ] {
        if let Some(value) = value {
            field(flag, value)?;
        }
    }
    if args.msg_idx.is_some_and(|index| index < 0) {
        bail!("--msg-idx must be a nonnegative integer");
    }
    let mut env = environment.clone();
    if get(&env, "C_HARNESS").as_deref() == Some("claude-code")
        && get(&env, "CODEX_SESSION_ID").is_some()
    {
        env.retain(|k, _| !k.starts_with("C_") && !k.starts_with("CLAUDE_"));
    }
    let claude = get(&env, "CLAUDE_SESSION_ID").or_else(|| get(&env, "CLAUDE_CODE_SESSION_ID"));
    let codex = get(&env, "CODEX_SESSION_ID").or_else(|| get(&env, "CODEX_THREAD_ID"));
    let mut harness = value(&args.harness, &env, "C_HARNESS");
    if harness.is_none() {
        if claude.is_some() && codex.is_some() {
            bail!("both Claude and Codex session variables are set; set C_HARNESS")
        }
        harness = claude
            .as_ref()
            .map(|_| "claude-code".into())
            .or_else(|| codex.as_ref().map(|_| "codex".into()));
    }
    if harness
        .as_ref()
        .is_some_and(|h| h != "claude-code" && h != "codex")
    {
        bail!("C_HARNESS/--harness must be claude-code or codex")
    }
    let native = if harness.as_deref() == Some("claude-code") {
        claude
    } else if harness.as_deref() == Some("codex") {
        codex
    } else {
        None
    };
    let session = value(&args.session_id, &env, "C_SESSION_ID").or(native);
    let agent_id = value(&args.subagent_id, &env, "C_AGENT_ID");
    let agent = value(&args.agent, &env, "C_AGENT");
    let mut model = value(&args.model, &env, "C_MODEL");
    let mut effort = value(&args.effort, &env, "C_EFFORT").or_else(|| {
        if harness.as_deref() == Some("claude-code") {
            get(&env, "CLAUDE_EFFORT")
        } else {
            None
        }
    });
    let signals = [
        harness.as_ref(),
        session.as_ref(),
        agent_id.as_ref(),
        agent.as_ref(),
        model.as_ref(),
        effort.as_ref(),
        args.turn_id.as_ref(),
    ];
    if signals.iter().all(|s| s.is_none())
        && args.msg_idx.is_none()
        && get(&env, "C_TRANSCRIPT_PATH").is_none()
        && get(&env, "CLAUDECODE").is_none()
    {
        let user = get(&env, "USER").unwrap_or_else(whoami::username);
        if user.is_empty() || user.chars().any(char::is_control) {
            bail!("USER must be a nonempty single-line identity")
        }
        return Ok(AgentContext {
            session_id: None,
            agent: format!("human:{user}"),
            harness: Some("human".into()),
            model: None,
            effort: None,
            observed_at: None,
            source: Some(
                if get(&env, "USER").is_some() {
                    "USER"
                } else {
                    "operating-system account"
                }
                .into(),
            ),
            agent_id: None,
            coordinator: false,
            user: Some(user),
            turn_id: None,
            msg_idx: None,
        });
    }
    let mut session =
        session.context("no caller session ID; supply --session-id or C_SESSION_ID")?;
    let mut source = "explicit/environment".to_string();
    let mut observed_at = None;
    let mut coordinator = false;
    let signature = if let Some(agent) = agent {
        agent
    } else {
        if model.is_none() || effort.is_none() {
            let h = harness
                .as_deref()
                .context("no caller harness; supply --agent or C_HARNESS/--harness")?;
            let (record, path) = observed(h, &session, agent_id.as_deref(), &env)?;
            model = model.or_else(|| record["model"].as_str().map(str::to_owned));
            effort = effort.or_else(|| record["effort"].as_str().map(str::to_owned));
            observed_at = record["observed_at"].as_str().map(str::to_owned);
            coordinator = record["coordinator"].as_bool().unwrap_or(false);
            source = path.to_string_lossy().into_owned();
        }
        signature(
            model.as_deref().context(
                "session record lacks model/effort; supply --agent or --model and --effort",
            )?,
            effort.as_deref().context(
                "session record lacks model/effort; supply --agent or --model and --effort",
            )?,
        )
    };
    if harness.as_deref() == Some("claude-code")
        && let Some(agent) = &agent_id
    {
        session.push_str("/agent:");
        session.push_str(agent);
    }
    let context = AgentContext {
        session_id: Some(session),
        agent: signature,
        harness,
        model,
        effort,
        observed_at,
        source: Some(source),
        agent_id,
        coordinator,
        user: None,
        turn_id: args.turn_id.clone(),
        msg_idx: args.msg_idx,
    };
    context.validate()?;
    Ok(context)
}
fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_@%+=:,./-".contains(&c))
    {
        s.into()
    } else {
        format!("'{}'", s.replace('\'', "'\"'\"'"))
    }
}
pub fn claude_hook(data: &Value) -> Option<Value> {
    if data["hook_event_name"] != "PreToolUse" || data["tool_name"] != "Bash" {
        return None;
    }
    let command = data["tool_input"]["command"].as_str()?;
    let session = data["session_id"].as_str()?;
    let agent = data["agent_id"].as_str().unwrap_or("");
    let mut transcript = data["transcript_path"].as_str().unwrap_or("").to_string();
    if !agent.is_empty()
        && Path::new(&transcript)
            .file_stem()
            .is_some_and(|s| s == session)
    {
        let base = Path::new(&transcript).with_extension("");
        transcript = base
            .join("subagents")
            .join(format!("agent-{agent}.jsonl"))
            .to_string_lossy()
            .into_owned();
    }
    let values = [
        ("C_HARNESS", "claude-code"),
        ("C_SESSION_ID", session),
        ("C_AGENT_ID", agent),
        ("C_TRANSCRIPT_PATH", transcript.as_str()),
        ("C_EFFORT", data["effort"]["level"].as_str().unwrap_or("")),
    ];
    let exports = values
        .iter()
        .map(|(k, v)| format!("{k}={}", shell_quote(v)))
        .collect::<Vec<_>>()
        .join(" ");
    let mut input = data["tool_input"].clone();
    input["command"] =
        format!("unset CODEX_SESSION_ID CODEX_THREAD_ID\nexport {exports}\n{command}").into();
    Some(json!({"hookSpecificOutput":{"hookEventName":"PreToolUse","updatedInput":input}}))
}
