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
}
#[derive(Debug, Clone, Parser)]
#[command(
    name = "c",
    version,
    about = "Work with project-local Org cards",
    after_help = "Bare c lists cards; c 125 reads a work packet. Work loop: c next, c ID, c set ID started, work and check, c set ID done --note RESULT. Read the project's AGENTS.md before starting; start a new project with c init. Mutations require observed caller provenance; --print (alias --plain) avoids viewer dispatch."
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
    #[arg(long = "print", visible_alias = "plain", global = true)]
    pub print: bool,
    /// Present an Org view through pere.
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
    /// Free the worktree of an open card whose branch work landed (needs --commit and --note).
    Release,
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
    /// Bootstrap c in this Git repository: a lane, allocator state and AGENTS.md.
    #[command(
        after_help = "Example: c init --lane main. Run in the primary checkout of a Git repository that has no notes/ yet; then commit AGENTS.md and notes/ and create the first card with c new TITLE --origin TEXT."
    )]
    Init,
    #[command(
        visible_alias = "next",
        about = "Inspect open work and sequence context"
    )]
    #[command(after_help = "Example: c next --limit 10 --print")]
    Status {
        #[arg(long)]
        /// Maximum cards per section (status: 5; list: 20 plain/2000 rich; stale: 20).
        limit: Option<usize>,
    },
    #[command(about = "List cards, including terminal states")]
    #[command(after_help = "Example: c list --state ready --limit 20 --print")]
    List {
        #[arg(long, value_enum, ignore_case = true, default_value = "all")]
        state: State,
        #[arg(long)]
        /// Maximum cards per section (status: 5; list: 20 plain/2000 rich; stale: 20).
        limit: Option<usize>,
    },
    /// List started cards without recent activity.
    #[command(after_help = "Example: c stale --limit 10 --print")]
    Stale {
        #[arg(long)]
        /// Maximum cards per section (status: 5; list: 20 plain/2000 rich; stale: 20).
        limit: Option<usize>,
    },
    /// Read bounded card packets.
    #[command(after_help = "Example: c show-brief 125 --tokens 3000 --no-links --print")]
    ShowBrief {
        #[arg(required = true)]
        /// Card IDs or numeric ranges, such as 125 126 or 125-130.
        card_ids: Vec<String>,
        #[arg(long)]
        json: bool,
        #[arg(
            long,
            default_value_t = 1500,
            value_parser = clap::value_parser!(u32).range(250..=250000)
        )]
        /// Estimated token budget (250–250000); brief is per card, peek is combined.
        tokens: u32,
        #[arg(long)]
        /// Skip linked-context expansion; keep the card as the sole source.
        no_links: bool,
    },
    /// Read complete cards; open multiple files in one viewer.
    #[command(after_help = "Example: c show-full 125 126 --print --tokens 5000")]
    ShowFull {
        #[arg(required = true)]
        /// Card IDs or numeric ranges, such as 125 126 or 125-130.
        card_ids: Vec<String>,
        #[arg(
            long,
            default_value_t = 5000,
            value_parser = clap::value_parser!(u32).range(250..=250000)
        )]
        /// Estimated token budget per card for printed output (250–250000).
        tokens: u32,
    },
    /// Read linked destination context.
    #[command(
        after_help = "Example: c peek file:notes/C125/index.org::*Context --from README.md --print"
    )]
    #[command(
        after_help = "Example: c peek file:notes/C125/index.org::*Context --from README.md --print"
    )]
    Peek {
        #[arg(required = true)]
        targets: Vec<String>,
        #[arg(long = "from")]
        /// Resolve relative targets from this file (default: the current working directory).
        source: Option<PathBuf>,
        #[arg(
            long,
            default_value_t = 1500,
            value_parser = clap::value_parser!(u32).range(250..=250000)
        )]
        /// Estimated token budget (250–250000); brief is per card, peek is combined.
        tokens: u32,
    },
    /// Allocate a card and draft its contract.
    #[command(after_help = "Example: c new \"Investigate a failure\" --origin \"User request\"")]
    New {
        /// Short description of the work to draft.
        title: String,
        #[arg(
            long,
            help = "Request or discovery; defaults to User request for humans, required for agents"
        )]
        origin: Option<String>,
        #[arg(long)]
        /// Allocation receipt description (default: title).
        purpose: Option<String>,
        #[arg(long, value_parser = ["A", "B", "C"])]
        /// Initial priority; requires a migrated scheduling lane.
        priority: Option<String>,
    },
    /// Change card lifecycle state with a logged receipt.
    #[command(after_help = "Example: c set 125 done --note \"Result and checks recorded\"")]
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
        /// Reopen DONE/CANCELLED as STARTED from primary; requires --note REASON.
        reopen: bool,
    },
    /// Park a card: add the `parked` Org file tag; its TODO state is unchanged.
    #[command(after_help = "Example: c park 125 --note \"Resume when needed\"")]
    Park { card_id: String },
    /// Unpark a card: remove the `parked` Org file tag.
    #[command(after_help = "Example: c unpark 125")]
    Unpark { card_id: String },
    /// Change an identified Org heading state.
    #[command(after_help = "Example: c todo notes/C125/index.org org:HEADING-ID DONE")]
    Todo {
        file: PathBuf,
        org_id: String,
        state: String,
    },
    /// Add missing Org heading IDs and ADDED timestamps.
    #[command(after_help = "Example: c stamp notes/C125/index.org")]
    Stamp {
        #[arg(required = true)]
        files: Vec<PathBuf>,
        #[arg(long)]
        clock_id: Option<String>,
    },
    /// Start card clocks for the caller.
    #[command(after_help = "Example: c clock-in 125 126")]
    ClockIn {
        #[arg(required = true)]
        /// Card IDs or numeric ranges, such as 125 126 or 125-130.
        card_ids: Vec<String>,
    },
    /// Stop card clocks owned by the caller.
    #[command(after_help = "Example: c clock-out 125 126")]
    ClockOut {
        #[arg(required = true)]
        /// Card IDs or numeric ranges, such as 125 126 or 125-130.
        card_ids: Vec<String>,
    },
    /// Inspect or set card priority.
    #[command(after_help = "Example: c 125 priority A")]
    Priority {
        card_id: String,
        #[arg(value_parser = ["A", "B", "C"])]
        value: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Inspect or edit card prerequisites.
    #[command(after_help = "Example: c 125 deps add 126")]
    Deps {
        card_id: String,
        #[arg(value_enum)]
        action: Option<EditAction>,
        references: Vec<String>,
        #[arg(long)]
        json: bool,
    },
    /// Inspect or edit group memberships.
    #[command(after_help = "Example: c 125 groups add 200")]
    Groups {
        card_id: String,
        #[arg(value_enum)]
        action: Option<EditAction>,
        references: Vec<String>,
        #[arg(long)]
        json: bool,
    },
    /// List a group card’s members.
    #[command(after_help = "Example: c 200 members --limit 20 --print")]
    Members {
        card_id: String,
        /// Use a table instead of the member list.
        #[arg(long)]
        table: bool,
        #[arg(long)]
        /// Maximum members (default: 20 plain/2000 rich; JSON includes all).
        limit: Option<usize>,
        #[arg(long)]
        json: bool,
    },
    /// Inspect or enable/disable an active authored sequence alongside groups.
    #[command(after_help = "Example: c --lane main sequence enable")]
    Sequence {
        #[arg(value_enum)]
        action: Option<SequenceAction>,
    },
    /// Preview, apply or recover lane scheduling migration.
    #[command(after_help = "Example: c --lane main migrate-scheduling")]
    MigrateScheduling {
        #[arg(long)]
        apply: bool,
        #[arg(long)]
        recover: bool,
    },
    /// Manage shared coordination and worktree ownership.
    #[command(
        after_help = "Example: c worktree assign 125 --path /path/to/fresh/worktree; c worktree release 125 --commit SHA --note 'parked, work landed'"
    )]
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
        /// Reason recorded by `release`.
        #[arg(long)]
        note: Option<String>,
    },
    /// Read the ownership-checked route for an explicit card.
    #[command(after_help = "Example: c go 125 --print")]
    Go { card_id: String },
    /// Validate cards, lanes and shared coordination.
    #[command(after_help = "Example: c check --lane main")]
    Check,
    /// Recover an interrupted shared-store transaction.
    #[command(after_help = "Example: c repair --lane main")]
    Repair,
    /// Print a card directory.
    #[command(after_help = "Example: c path 125")]
    Path { card_id: String },
    /// Print the current branch and worktree route.
    #[command(after_help = "Example: c route 125")]
    Route { card_id: String },
    /// Print lane diagnostics, or rename a lane.
    #[command(after_help = "Example: c lanes; c lanes rename old-name new-name --dry-run")]
    Lanes {
        #[command(subcommand)]
        action: Option<LanesAction>,
    },
    /// List related commits, files or sessions.
    #[command(after_help = "Example: c related 125 commits --json")]
    Related {
        card_id: String,
        #[arg(value_enum)]
        kind: Relation,
        #[arg(long)]
        json: bool,
    },
    /// Inspect observed caller provenance.
    #[command(after_help = "Example: c agent --json")]
    Agent {
        #[arg(long)]
        json: bool,
    },
    /// Reserve permanent contiguous card IDs.
    #[command(after_help = "Example: c allocate --count 2 --purpose \"Related investigations\"")]
    Allocate {
        #[arg(long, default_value_t = 1)]
        count: u64,
        #[arg(long)]
        purpose: String,
    },
    /// Inspect or reserve allocator state.
    #[command(trailing_var_arg = true, disable_help_flag = true)]
    #[command(after_help = "Example: c allocator peek")]
    Allocator {
        #[arg(allow_hyphen_values = true)]
        arguments: Vec<String>,
    },
    /// Read resources or launch a read-only viewer provider.
    #[command(after_help = "Example: c fs read cards:C125")]
    Fs {
        #[arg(value_enum)]
        action: FsAction,
        #[arg(required = true)]
        resources: Vec<String>,
        #[arg(long, default_value = "pere")]
        pere: String,
        #[arg(long)]
        revision: Option<String>,
    },
    /// Emit Claude caller context for shell integration.
    #[command(after_help = "Example: c claude-hook < hook-input.json")]
    ClaudeHook,
}
impl Command {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Init => "init",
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
            Self::Sequence { .. } => "sequence",
            Self::MigrateScheduling { .. } => "migrate-scheduling",
            Self::Worktree { .. } => "worktree",
            Self::Go { .. } => "go",
            Self::Check => "check",
            Self::Repair => "repair",
            Self::Path { .. } => "path",
            Self::Route { .. } => "route",
            Self::Lanes { .. } => "lanes",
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

#[derive(Debug, Clone, Subcommand)]
pub enum LanesAction {
    /// Rename a lane: its notes directory, card metadata and coordination records.
    #[command(
        after_help = "Example: c lanes rename org-view peregrine --dry-run. Run from the primary checkout; commit the notes changes afterwards. After an interruption, --recover finishes the rename; swapping the names with --recover rolls it back."
    )]
    Rename {
        /// Current lane name.
        old: String,
        /// New lane name: lowercase letters, digits and internal hyphens.
        new: String,
        /// Print what would change and change nothing.
        #[arg(long)]
        dry_run: bool,
        /// Finish (or, with the names swapped, roll back) an interrupted rename.
        #[arg(long, conflicts_with = "dry_run")]
        recover: bool,
    },
}

#[derive(Debug, Clone, ValueEnum)]
pub enum SequenceAction {
    Enable,
    Disable,
}
