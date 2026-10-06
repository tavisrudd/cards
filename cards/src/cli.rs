//! clap argument parsing; no project discovery or environment reads on the help path.
use clap::{Args, Parser, Subcommand, ValueEnum};
use std::{ffi::OsString, path::PathBuf};

#[derive(Debug, Clone, Default, Args)]
pub struct ContextArgs {
    #[arg(long, hide = true, global = true)]
    pub session_id: Option<String>,
    #[arg(long, hide = true, global = true)]
    pub agent: Option<String>,
    #[arg(long, hide = true, global = true)]
    pub harness: Option<String>,
    #[arg(long, hide = true, global = true)]
    pub subagent_id: Option<String>,
    #[arg(long, hide = true, global = true)]
    pub turn_id: Option<String>,
    #[arg(long, hide = true, global = true)]
    pub msg_idx: Option<i64>,
    #[arg(long, hide = true, global = true)]
    pub model: Option<String>,
    #[arg(long, hide = true, global = true)]
    pub effort: Option<String>,
    /// Reason or evidence recorded with a mutation.
    #[arg(long, global = true)]
    pub note: Option<String>,
    #[arg(long, global = true)]
    pub verbose: bool,
}
#[derive(Debug, Clone, Parser)]
#[command(
    name = "c",
    version,
    about = "Work with project-local Org cards",
    after_help = "Bare c lists cards; c 125 reads a work packet. Use c next to inspect work before choosing a card. Read the project's AGENTS.md before starting."
)]
pub struct Cli {
    /// Select an explicit application checkout.
    #[arg(long, global = true)]
    pub root: Option<PathBuf>,
    /// Override the configured notes directory.
    #[arg(long, global = true)]
    pub notes_dir: Option<PathBuf>,
    /// Restrict the operation to this lane.
    #[arg(long, global = true)]
    pub lane: Option<String>,
    /// Print text directly, including on a terminal.
    #[arg(long = "print", alias = "plain", global = true)]
    pub print: bool,
    /// Present an Org view through ov.
    #[arg(long, global = true)]
    pub pretty: bool,
    #[command(flatten)]
    pub context: ContextArgs,
    #[command(subcommand)]
    pub command: Option<Command>,
}
#[derive(Debug, Clone, ValueEnum)]
#[value(rename_all = "lower")]
pub enum State {
    Active,
    Next,
    Started,
    Stale,
    Waiting,
    Todo,
    Parked,
    Done,
    Cancelled,
    Sequenced,
    Selected,
    Ready,
    Blocked,
    All,
}
#[derive(Debug, Clone, ValueEnum)]
pub enum WorktreeAction {
    Init,
    Assign,
    Reassign,
    Complete,
    Integrate,
    List,
}
#[derive(Debug, Clone, ValueEnum)]
pub enum EditAction {
    Add,
    Remove,
}
#[derive(Debug, Clone, ValueEnum)]
pub enum Relation {
    Sessions,
    Commits,
    Files,
}
#[derive(Debug, Clone, ValueEnum)]
pub enum FsAction {
    View,
    Mount,
    Read,
    List,
    Resolve,
}
#[derive(Debug, Clone, Subcommand)]
pub enum Command {
    #[command(
        visible_alias = "next",
        about = "Inspect open work and sequence context"
    )]
    Status {
        #[arg(long)]
        limit: Option<usize>,
    },
    #[command(about = "List cards, including terminal states")]
    List {
        #[arg(long, value_enum, ignore_case = true, default_value = "all")]
        state: State,
        #[arg(long)]
        limit: Option<usize>,
    },
    /// List started cards without recent activity.
    Stale {
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Read bounded card packets.
    ShowBrief {
        #[arg(required = true)]
        card_ids: Vec<String>,
        #[arg(long)]
        json: bool,
        #[arg(
            long,
            default_value_t = 1500,
            value_parser = clap::value_parser!(u32).range(250..=250000)
        )]
        tokens: u32,
        #[arg(long)]
        no_links: bool,
    },
    /// Read complete cards; open multiple files in one viewer.
    ShowFull {
        #[arg(required = true)]
        card_ids: Vec<String>,
        #[arg(
            long,
            default_value_t = 5000,
            value_parser = clap::value_parser!(u32).range(250..=250000)
        )]
        tokens: u32,
    },
    /// Read linked destination context.
    Peek {
        #[arg(required = true)]
        targets: Vec<String>,
        #[arg(long = "from")]
        source: Option<PathBuf>,
        #[arg(
            long,
            default_value_t = 1500,
            value_parser = clap::value_parser!(u32).range(250..=250000)
        )]
        tokens: u32,
    },
    /// Allocate a card and draft its contract.
    New {
        title: String,
        #[arg(
            long,
            help = "Request or discovery; defaults to User request for humans, required for agents"
        )]
        origin: Option<String>,
        #[arg(long)]
        purpose: Option<String>,
        #[arg(long, value_parser = ["A", "B", "C"])]
        priority: Option<String>,
    },
    /// Change card lifecycle state with a logged receipt.
    Set {
        card_id: String,
        #[arg(
            value_parser = [
                "todo", "next", "started", "active", "waiting", "done", "cancelled",
                "TODO", "NEXT", "STARTED", "ACTIVE", "WAITING", "DONE", "CANCELLED"
            ]
        )]
        state: String,
        #[arg(long)]
        reopen: bool,
    },
    /// Park a card: add the `parked` Org file tag; its TODO state is unchanged.
    Park { card_id: String },
    /// Unpark a card: remove the `parked` Org file tag.
    Unpark { card_id: String },
    /// Change an identified Org heading state.
    Todo {
        file: PathBuf,
        org_id: String,
        state: String,
    },
    /// Add missing Org heading IDs and ADDED timestamps.
    Stamp {
        #[arg(required = true)]
        files: Vec<PathBuf>,
        #[arg(long)]
        clock_id: Option<String>,
    },
    /// Start card clocks for the caller.
    ClockIn {
        #[arg(required = true)]
        card_ids: Vec<String>,
    },
    /// Stop card clocks owned by the caller.
    ClockOut {
        #[arg(required = true)]
        card_ids: Vec<String>,
    },
    /// Inspect or set card priority.
    Priority {
        card_id: String,
        #[arg(value_parser = ["A", "B", "C"])]
        value: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Inspect or edit card prerequisites.
    Deps {
        card_id: String,
        #[arg(value_enum)]
        action: Option<EditAction>,
        references: Vec<String>,
        #[arg(long)]
        json: bool,
    },
    /// Inspect or edit group memberships.
    Groups {
        card_id: String,
        #[arg(value_enum)]
        action: Option<EditAction>,
        references: Vec<String>,
        #[arg(long)]
        json: bool,
    },
    /// List a group card’s members.
    Members {
        card_id: String,
        #[arg(long)]
        table: bool,
        #[arg(long)]
        limit: Option<usize>,
        #[arg(long)]
        json: bool,
    },
    /// Preview, apply or recover lane scheduling migration.
    MigrateScheduling {
        #[arg(long)]
        apply: bool,
        #[arg(long)]
        recover: bool,
    },
    /// Manage shared coordination and worktree ownership.
    Worktree {
        #[arg(value_enum)]
        action: WorktreeAction,
        card_id: Option<String>,
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(long)]
        commit: Option<String>,
        #[arg(long)]
        notes_only: bool,
    },
    /// Read the ownership-checked route for an explicit card.
    Go { card_id: String },
    /// Validate cards, lanes and shared coordination.
    Check,
    /// Recover an interrupted shared-store transaction.
    Repair,
    /// Print a card directory.
    Path { card_id: String },
    /// Print the current branch and worktree route.
    Route { card_id: String },
    /// Print lane diagnostics.
    Lanes,
    /// List related commits, files or sessions.
    Related {
        card_id: String,
        #[arg(value_enum)]
        kind: Relation,
        #[arg(long)]
        json: bool,
    },
    /// Inspect observed caller provenance.
    Agent {
        #[arg(long)]
        json: bool,
    },
    /// Reserve permanent contiguous card IDs.
    Allocate {
        #[arg(long, default_value_t = 1)]
        count: u64,
        #[arg(long)]
        purpose: String,
    },
    /// Inspect or reserve allocator state.
    #[command(trailing_var_arg = true, disable_help_flag = true)]
    Allocator {
        #[arg(allow_hyphen_values = true)]
        arguments: Vec<String>,
    },
    /// Read resources or launch a read-only viewer provider.
    Fs {
        #[arg(value_enum)]
        action: FsAction,
        #[arg(required = true)]
        resources: Vec<String>,
        #[arg(long, default_value = "ov")]
        ov: String,
        #[arg(long)]
        revision: Option<String>,
    },
    /// Emit Claude caller context for shell integration.
    ClaudeHook,
}
impl Command {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Status { .. } => "status",
            Self::List { .. } => "list",
            Self::Stale { .. } => "stale",
            Self::ShowBrief { .. } => "show-brief",
            Self::ShowFull { .. } => "show-full",
            Self::Peek { .. } => "peek",
            Self::New { .. } => "new",
            Self::Set { .. } => "set",
            Self::Park { .. } => "park",
            Self::Unpark { .. } => "unpark",
            Self::Todo { .. } => "todo",
            Self::Stamp { .. } => "stamp",
            Self::ClockIn { .. } => "clock-in",
            Self::ClockOut { .. } => "clock-out",
            Self::Priority { .. } => "priority",
            Self::Deps { .. } => "deps",
            Self::Groups { .. } => "groups",
            Self::Members { .. } => "members",
            Self::MigrateScheduling { .. } => "migrate-scheduling",
            Self::Worktree { .. } => "worktree",
            Self::Go { .. } => "go",
            Self::Check => "check",
            Self::Repair => "repair",
            Self::Path { .. } => "path",
            Self::Route { .. } => "route",
            Self::Lanes => "lanes",
            Self::Related { .. } => "related",
            Self::Agent { .. } => "agent",
            Self::Allocate { .. } => "allocate",
            Self::Allocator { .. } => "allocator",
            Self::Fs { .. } => "fs",
            Self::ClaudeHook => "claude-hook",
        }
    }
}
/// Normalize the established subject-first shorthand without loosening clap validation.
pub fn normalize(mut arguments: Vec<OsString>) -> Vec<OsString> {
    let position = first_command_index(&arguments);
    let Some(subject) = arguments.get(position) else {
        arguments.insert(position, "list".into());
        return arguments;
    };
    let subject = subject.to_string_lossy();
    if is_card_subject(&subject) {
        let property_action = arguments.get(position + 1).is_some_and(|argument| {
            ["priority", "deps", "groups", "members"].contains(&argument.to_string_lossy().as_ref())
        });
        if property_action {
            arguments.swap(position, position + 1);
        } else {
            arguments.insert(position, "show-brief".into());
        }
    } else if is_list_option(&subject) {
        arguments.insert(position, "list".into());
    }
    arguments
}

fn first_command_index(arguments: &[OsString]) -> usize {
    let mut position = 1;
    while let Some(argument) = arguments.get(position) {
        let argument = argument.to_string_lossy();
        if ["--root", "--lane", "--notes-dir"].contains(&argument.as_ref()) {
            if position + 1 == arguments.len() {
                return position;
            }
            position += 2;
        } else if ["--print", "--plain", "--pretty"].contains(&argument.as_ref())
            || ["--root=", "--lane=", "--notes-dir="]
                .iter()
                .any(|prefix| argument.starts_with(prefix))
        {
            position += 1;
        } else {
            break;
        }
    }
    // Let clap diagnose a flag missing its value rather than indexing past argv.
    position.min(arguments.len())
}

fn is_card_subject(argument: &str) -> bool {
    let id = argument
        .strip_prefix('C')
        .or_else(|| argument.strip_prefix('c'))
        .unwrap_or(argument);
    !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit())
}

fn is_list_option(argument: &str) -> bool {
    argument == "--state"
        || argument == "--limit"
        || argument.starts_with("--state=")
        || argument.starts_with("--limit=")
}
