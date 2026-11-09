//! Invocation orchestration: discover, execute under locks, then present.

use crate::{
    Result,
    cli::{Cli, Command, LanesAction, Relation, State, WorktreeAction},
    command_context::CommandContext,
    commands::{allocator_cli, mutation, query, utility},
    coordination, init, lane_rename, lifecycle,
    model::{self, Card, CardId},
    output::{self, OutputOptions},
    overview::{self, OverviewKind, OverviewOptions},
    packet::{BriefOptions, PacketOutput},
    provenance, related, scheduling, store,
};
use anyhow::bail;
use clap::ValueEnum;
use serde_json::Value;
use std::io::IsTerminal;

enum Presentation {
    Packet(PacketOutput),
    Full { cards: Vec<Card>, tokens: usize },
    Exit(i32),
}

pub fn run(arguments: Cli) -> Result<i32> {
    if let Some(code) = run_without_project(&arguments)? {
        return Ok(code);
    }
    let command = arguments.command.clone().unwrap_or(Command::List {
        state: State::All,
        limit: None,
    });
    let mut context = CommandContext::discover(arguments)?;
    let mut output = output_options(&context, &command);
    let result = execute_coherent(&mut context, &command, &mut output);
    match result {
        Ok(presentation) => present(&context, &output, presentation),
        Err(error) if matches!(command, Command::Check) => {
            check_failure(&context.project, &output, error)
        }
        Err(error) => Err(error),
    }
}

fn run_without_project(arguments: &Cli) -> Result<Option<i32>> {
    match &arguments.command {
        Some(Command::Agent { json }) => {
            let identity = provenance::resolve(&arguments.context, &std::env::vars().collect())?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&identity)?);
            } else {
                println!("{}", identity.agent);
            }
            Ok(Some(0))
        }
        Some(Command::Init) => {
            let start = match &arguments.root {
                Some(root) => root.clone(),
                None => std::env::current_dir()?,
            };
            if arguments.notes_dir.is_some() {
                bail!("c init always creates notes/ in the repository root; omit --notes-dir");
            }
            let lane = arguments.lane.as_deref().unwrap_or(init::DEFAULT_LANE);
            println!("{}", init::receipt(&init::run(&start, lane)?));
            Ok(Some(0))
        }
        Some(Command::ClaudeHook) => {
            let input: Value = serde_json::from_reader(std::io::stdin())?;
            if let Some(output) = provenance::claude_hook(&input) {
                println!("{}", serde_json::to_string(&output)?);
            }
            Ok(Some(0))
        }
        _ => Ok(None),
    }
}

fn output_options(context: &CommandContext, command: &Command) -> OutputOptions {
    OutputOptions {
        command: command.name().into(),
        pretty: context.arguments.pretty,
        print: context.arguments.print || matches!(command, Command::Lanes { .. }),
        json: false,
        cwd: context.project.root.clone(),
        members_count: None,
        stale_count: None,
        overview: None,
    }
}

/// Whether a command may write a card, lane file, journal, ledger, ref or
/// coordination state. Mutations hold the graph lock exclusively; every other
/// command holds it shared. The match is exhaustive so a new command must be
/// classified; when in doubt, classify it as a mutation.
fn is_mutation(command: &Command) -> bool {
    match command {
        Command::New { .. }
        | Command::Allocate { .. }
        | Command::Set { .. }
        | Command::Park { .. }
        | Command::Unpark { .. }
        | Command::ClockIn { .. }
        | Command::ClockOut { .. }
        | Command::Todo { .. }
        | Command::Stamp { .. }
        | Command::Repair => true,
        Command::Worktree { action, .. } => !matches!(action, WorktreeAction::List),
        Command::Priority { value, .. } => value.is_some(),
        Command::Deps { action, .. } | Command::Groups { action, .. } => action.is_some(),
        Command::Sequence { action } => action.is_some(),
        Command::Lanes { action } => {
            matches!(action, Some(LanesAction::Rename { dry_run: false, .. }))
        }
        Command::MigrateScheduling { apply, recover } => *apply || *recover,
        // Only the known read actions share; reserve and anything clap
        // would reject are treated as writes.
        Command::Allocator { arguments } => !matches!(
            arguments.first().map(String::as_str),
            Some("peek" | "check" | "self-test")
        ),
        Command::Status { .. }
        | Command::List { .. }
        | Command::Stale { .. }
        | Command::ShowBrief { .. }
        | Command::ShowFull { .. }
        | Command::Peek { .. }
        | Command::Members { .. }
        | Command::Path { .. }
        | Command::Route { .. }
        | Command::Go { .. }
        | Command::Check
        | Command::Related { .. } => false,
        // Never locked: handled before discovery, or a provider that reads
        // each resource on demand (see execute_coherent).
        Command::Agent { .. } | Command::ClaudeHook | Command::Init | Command::Fs { .. } => false,
    }
}

fn execute_coherent(
    context: &mut CommandContext,
    command: &Command,
    output: &mut OutputOptions,
) -> Result<Presentation> {
    // Providers take no graph lock: a mount or viewer session can last for
    // hours and must not hold off writers, and each resource read is a
    // single atomic-file read. Standalone Org edits have no project graph.
    if matches!(command, Command::Fs { .. }) || context.is_standalone_edit() {
        return execute(context, command, output);
    }
    let mutating = is_mutation(command);
    if mutating {
        context.project.mutation_ready()?;
    }
    let _shared_lock = if mutating {
        store::shared_mutation_lock(&context.project)?
    } else {
        None
    };
    // Released when this returns: presentation (viewer, pager) runs unlocked.
    let _graph_lock = scheduling::lock(&context.project, mutating)?;
    if mutating {
        context.project.verify_binding()?;
    }
    if !matches!(command, Command::MigrateScheduling { recover: true, .. }) {
        scheduling::assert_clean(&context.project)?;
    }
    if !matches!(
        command,
        Command::Lanes {
            action: Some(LanesAction::Rename { recover: true, .. })
        }
    ) {
        lane_rename::assert_clean(&context.project)?;
    }
    execute(context, command, output)
}

fn execute(
    context: &mut CommandContext,
    command: &Command,
    output: &mut OutputOptions,
) -> Result<Presentation> {
    let packet = match command {
        Command::Status { limit } => {
            overview_packet(context, output, OverviewKind::Status, "all", *limit)?
        }
        Command::List { state, limit } => {
            let name = state.to_possible_value().expect("state has a clap value");
            overview_packet(context, output, OverviewKind::List, name.get_name(), *limit)?
        }
        Command::Stale { limit } => {
            output.stale_count = Some(overview::stale_count(
                context.graph()?,
                context.arguments.lane.as_deref(),
                chrono::Local::now().naive_local(),
            ));
            overview_packet(context, output, OverviewKind::Stale, "stale", *limit)?
        }
        Command::Lanes { action: None } => {
            overview_packet(context, output, OverviewKind::Lanes, "all", None)?
        }
        Command::Lanes {
            action:
                Some(LanesAction::Rename {
                    old,
                    new,
                    dry_run,
                    recover,
                }),
        } => {
            let identity = if *dry_run {
                None
            } else {
                Some(context.identity()?)
            };
            query::text_packet(lane_rename::run(
                &context.project,
                &lane_rename::Request {
                    old,
                    new,
                    dry_run: *dry_run,
                    recover: *recover,
                },
                identity,
                context.arguments.context.note.as_deref(),
            )?)
        }
        Command::ShowBrief {
            card_ids,
            tokens,
            no_links,
            json,
        } => {
            output.json = *json;
            let ids = model::expand_card_ids(card_ids)?;
            if ids.len() == 1 {
                output.cwd = context.project.notes.join(ids[0].to_string());
            }
            query::brief(
                context,
                card_ids,
                BriefOptions {
                    tokens: *tokens as usize,
                    expand: !no_links,
                    pretty: output.rich(),
                    include_lane: false,
                },
                *json,
            )?
        }
        Command::ShowFull { card_ids, tokens } => {
            return Ok(Presentation::Full {
                cards: query::selected_cards(context, card_ids)?,
                tokens: *tokens as usize,
            });
        }
        Command::Peek {
            targets,
            source,
            tokens,
        } => query::peek(
            context,
            targets,
            source.as_deref(),
            *tokens as usize,
            output.rich(),
        )?,
        Command::New {
            title,
            origin,
            purpose,
            priority,
        } => mutation::create(
            context,
            title,
            origin.as_deref(),
            purpose.as_deref(),
            priority.as_deref(),
        )?,
        Command::Set {
            card_id,
            state,
            reopen,
        } => mutation::set(context, card_id.parse()?, state, *reopen)?,
        Command::Park { card_id } => mutation::park(context, card_id.parse()?, true)?,
        Command::Unpark { card_id } => mutation::park(context, card_id.parse()?, false)?,
        Command::Todo {
            file,
            org_id,
            state,
        } => mutation::heading_state(context, file, org_id, state)?,
        Command::Stamp { files, clock_id } => mutation::stamp(context, files, clock_id.as_deref())?,
        Command::ClockIn { card_ids } => {
            mutation::clocks(context, &model::expand_card_ids(card_ids)?, "clock-in")?
        }
        Command::ClockOut { card_ids } => {
            mutation::clocks(context, &model::expand_card_ids(card_ids)?, "clock-out")?
        }
        Command::Priority {
            card_id,
            value,
            json,
        } => {
            let id = card_id.parse()?;
            if let Some(value) = value {
                output.print = true;
                mutation::priority(context, id, value)?;
                context.invalidate_graph();
            }
            output.json = *json;
            query::scheduling_detail(context, id, "priority", *json)?
        }
        Command::Deps {
            card_id,
            action,
            references,
            json,
        }
        | Command::Groups {
            card_id,
            action,
            references,
            json,
        } => {
            let id = card_id.parse()?;
            let groups = matches!(command, Command::Groups { .. });
            if let Some(action) = action {
                output.print = true;
                mutation::references(
                    context,
                    id,
                    if groups { "GROUPS" } else { "DEPENDS_ON" },
                    action,
                    references,
                )?;
                context.invalidate_graph();
            }
            output.json = *json;
            query::scheduling_detail(context, id, if groups { "groups" } else { "deps" }, *json)?
        }
        Command::Members {
            card_id,
            table,
            limit,
            json,
        } => {
            output.json = *json;
            let limit = limit.unwrap_or(if output.rich() { 2000 } else { 20 });
            let (packet, count) = query::members(
                context,
                card_id.parse()?,
                *table,
                limit,
                *json,
                output.rich(),
            )?;
            output.members_count = Some(count);
            packet
        }
        Command::Sequence { action } => {
            let (lane, _) =
                lifecycle::lane_from(&context.project, context.arguments.lane.as_deref())?;
            let identity = if action.is_some() {
                Some(context.identity()?)
            } else {
                None
            };
            query::text_packet(scheduling::sequence_mode(
                &context.project,
                &lane,
                context.graph()?,
                action
                    .as_ref()
                    .map(|action| matches!(action, crate::cli::SequenceAction::Enable)),
                identity,
            )?)
        }
        Command::MigrateScheduling { apply, recover } => {
            if *apply && *recover {
                bail!("--apply conflicts with --recover");
            }
            let (lane, _) =
                lifecycle::lane_from(&context.project, context.arguments.lane.as_deref())?;
            if *recover {
                query::text_packet(scheduling::recover(&context.project, &lane)?)
            } else {
                let identity = if *apply {
                    Some(context.identity()?)
                } else {
                    None
                };
                query::text_packet(scheduling::migrate(
                    &context.project,
                    &lane,
                    context.graph()?,
                    *apply,
                    false,
                    identity,
                )?)
            }
        }
        Command::Worktree {
            action,
            card_id,
            path,
            commit,
            notes_only,
            note,
        } => {
            output.json = matches!(action, WorktreeAction::List);
            utility::worktree(
                context,
                action,
                card_id.as_deref(),
                path.as_deref(),
                commit.as_deref(),
                *notes_only,
                note.as_deref(),
            )?
        }
        Command::Allocate { count, purpose } => utility::allocate(context, *count, purpose)?,
        Command::Allocator { arguments } => {
            output.print = true;
            allocator_cli::run(context, arguments)?
        }
        Command::Repair => utility::repair(context)?,
        Command::Path { card_id } => {
            query::text_packet(context.card(card_id.parse()?)?.path.display().to_string())
        }
        Command::Route { card_id } => query::route(context, card_id.parse()?)?,
        Command::Go { card_id } => dispatch_packet(context, card_id, output.rich())?,
        Command::Check => {
            let report = lifecycle::check(
                &context.project,
                context.graph()?,
                context.arguments.lane.as_deref(),
            )?;
            output.print = true;
            query::text_packet(format!("* Check :: {report}"))
        }
        Command::Related {
            card_id,
            kind,
            json,
        } => {
            output.json = *json;
            related_packet(context, card_id, kind, *json)?
        }
        Command::Fs {
            action,
            resources,
            pere,
            revision,
        } => {
            output.json = true;
            match utility::provider(context, action, resources, pere, revision.as_deref())? {
                utility::ProviderOutcome::Receipt(packet) => packet,
                utility::ProviderOutcome::Exit(code) => return Ok(Presentation::Exit(code)),
            }
        }
        Command::Agent { .. } | Command::ClaudeHook | Command::Init => {
            unreachable!("handled before discovery")
        }
    };
    Ok(Presentation::Packet(packet))
}

fn overview_packet(
    context: &CommandContext,
    output: &mut OutputOptions,
    kind: OverviewKind,
    state: &str,
    limit: Option<usize>,
) -> Result<PacketOutput> {
    let options = OverviewOptions {
        kind,
        lane: context.arguments.lane.clone(),
        state: state.into(),
        limit,
        pretty: output.rich(),
        now: None,
    };
    output.overview = Some(options.clone());
    if kind == OverviewKind::Status
        && let Some(text) = overview::render_focused_legacy(&context.project, &options)?
    {
        return Ok(query::text_packet(text));
    }
    Ok(query::text_packet(overview::render(
        &context.project,
        context.graph()?,
        &options,
    )?))
}

fn dispatch_packet(context: &CommandContext, subject: &str, pretty: bool) -> Result<PacketOutput> {
    let _: CardId = subject.parse()?;
    if let Some(stopped) =
        coordination::dispatch_caller(&context.project, &context.caller_directory)?
    {
        return Ok(query::text_packet(format!(
            "* Dispatch :: {}",
            stopped.message
        )));
    }
    let target = coordination::dispatch_target(
        &context.project,
        context.graph()?,
        subject,
        context.arguments.lane.as_deref(),
    )?;
    let mut packet = query::text_packet(format!("* Dispatch :: {}", target.message));
    if let Some(id) = target.card {
        if !target.packet_root.is_dir() {
            packet.text.push_str(
                "\n- Task checkout unavailable; inspect its registered Git branch from primary",
            );
            return Ok(packet);
        }
        let packet_project =
            if target.packet_root == context.project.root || context.project.mode.is_shared() {
                context.project.clone()
            } else {
                crate::project::Project::new(
                    &target.packet_root,
                    context.arguments.notes_dir.as_deref(),
                )?
            };
        let path = packet_project.notes.join(&id).join("index.org");
        if !path.is_file() {
            packet.text.push_str(
                "\n- Task checkout unavailable; inspect its registered Git branch from primary",
            );
        } else {
            let card = model::load_card(&path)?;
            let body = crate::packet::brief(
                &packet_project,
                &[card],
                BriefOptions {
                    pretty,
                    ..Default::default()
                },
            )?;
            packet.text.push('\n');
            packet.text.push_str(&body.text);
            packet.sources.extend(body.sources);
        }
    }
    Ok(packet)
}

fn related_packet(
    context: &CommandContext,
    subject: &str,
    kind: &Relation,
    json: bool,
) -> Result<PacketOutput> {
    let id = subject.parse()?;
    context.card(id)?;
    let kind = match kind {
        Relation::Sessions => "sessions",
        Relation::Commits => "commits",
        Relation::Files => "files",
    };
    let records = related::query(&context.project, id, kind)?;
    if json {
        return query::json_packet(&serde_json::to_value(records)?);
    }
    let mut rows = vec![format!("* {id} :: {kind}:{}", records.len())];
    for record in records {
        let text = |key: &str| record[key].as_str().unwrap_or("");
        rows.push(match kind {
            "sessions" => format!(
                "- {} | {} | {} | {}",
                text("locator"),
                text("date"),
                text("project"),
                text("summary")
            ),
            "commits" => {
                let sha = text("sha");
                let short = sha.get(..10).unwrap_or(sha);
                let repository = if context.project.mode.is_shared() {
                    format!(" | {}", text("repository"))
                } else {
                    String::new()
                };
                format!(
                    "- {short} | {} | {} | {}{repository}",
                    text("date"),
                    text("source"),
                    text("subject")
                )
            }
            _ => format!("- {} | {} | {}", text("path"), text("source"), text("via")),
        });
    }
    Ok(query::text_packet(rows.join("\n")))
}

fn present(
    context: &CommandContext,
    options: &OutputOptions,
    presentation: Presentation,
) -> Result<i32> {
    match presentation {
        Presentation::Packet(packet) => output::emit(&context.project, options, packet),
        Presentation::Full { cards, tokens } => output::full(
            &context.project,
            &cards,
            options.pretty,
            options.print,
            tokens,
        ),
        Presentation::Exit(code) => Ok(code),
    }
}

fn check_failure(
    project: &crate::project::Project,
    options: &OutputOptions,
    error: anyhow::Error,
) -> Result<i32> {
    let report = format!(
        "* Check :: FAIL\n- {error:#}\n- Correct the reported issue and rerun c check; further issues may then be reported.\n"
    );
    eprint!("{}", crate::display::text(&report));
    if std::io::stdout().is_terminal()
        && !options.print
        && let Err(error) = output::emit(project, options, query::text_packet(report))
    {
        eprintln!("c: diagnostic viewer unavailable: {error:#}");
    }
    Ok(1)
}
