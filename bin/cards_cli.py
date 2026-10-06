"""Click command surface; card operations remain in cards.py."""
from pathlib import Path
from types import SimpleNamespace

import click


GROUPS = {
    "Inspect work": ("status", "list", "stale", "show-brief", "show-full", "peek", "members"),
    "Record work": ("new", "set", "park", "unpark", "todo", "stamp", "clock-in", "clock-out", "priority", "deps", "groups", "migrate-scheduling"),
    "Resolve and validate": ("fs", "go", "worktree", "help", "check", "path", "route", "lanes", "related", "agent", "allocate", "allocator", "repair", "claude-hook"),
}


class WorkGroup(click.Group):
    def format_commands(self, ctx, formatter):
        for title, names in GROUPS.items():
            with formatter.section(title):
                formatter.write_dl([(name, self.commands[name].get_short_help_str()) for name in names])


def option(name, **kwargs):
    return click.Option([name], **kwargs)


def output_options():
    return [click.Option(["--plain", "--print", "print"], is_flag=True,
                         help="Write lean Org text; bypass the TTY viewer."),
            option("--pretty", is_flag=True, help="Use the rich ov viewer (conflicts with --plain).")]


def context_options():
    # Observed caller context is the normal path. Keep integration overrides
    # parseable without crowding the task-oriented help.
    params = [option("--note", help="One-line reason or result; required when closing a card."),
              option("--verbose", is_flag=True, help="Include the lane validation receipt.")]
    for name in ("session-id", "agent", "harness", "subagent-id", "turn-id", "msg-idx", "model", "effort"):
        kwargs = {"hidden": True}
        if name == "harness":
            kwargs["type"] = click.Choice(["claude-code", "codex"])
        elif name == "msg-idx":
            kwargs["type"] = int
        params.append(option("--" + name, **kwargs))
    return params


def argument(name, many=False, path=False, choices=None):
    return click.Argument([name], nargs=-1 if many else 1, required=True,
                          type=click.Path(path_type=Path) if path else click.Choice(choices) if choices else str)


def build_cli(run):
    root_options = [option("--notes-dir", type=click.Path(path_type=Path), help="Notes directory override, relative to cwd; configuration/default otherwise."), option("--root", type=click.Path(path_type=Path), help="Project directory; otherwise search upward from cwd."),
                    option("--lane", help="Select a lane when the project has several."), *output_options()]
    cli = WorkGroup("c", params=root_options, callback=lambda **kwargs: None,
                    context_settings={"help_option_names": ["-h", "--help"], "max_content_width": 88},
                    help="Work with project-local Org cards. Bare c lists cards; c 125 reads a work packet.\n\n"
                         "\b\nTypical work loop:\n"
                         "  c next                            Inspect work before choosing a card\n"
                         "  c 125                             Read scope, gate and open task\n"
                         "  c set 125 started                 Start the selected card\n"
                         "  c todo notes/C125/index.org ID DONE  Finish a task heading\n"
                         "  c check                           Validate before committing\n"
                         "  c set 125 done --note 'Result'     Close the card after its gate passes\n\n"
                         "Read the project's AGENTS.md before choosing work. Output is plain Org for agents "
                         "and pipes; terminals use ov. Caller provenance is inferred for mutations.",
                    epilog="Use c help COMMAND for examples and options. next is an alias for status.")

    def add(name, short, detail, example, params=(), context=False):
        def invoke(**values):
            ctx = click.get_current_context()
            inherited = ctx.parent.params
            values['print'] = values['print'] or inherited['print']
            values['pretty'] = values['pretty'] or inherited['pretty']
            args = SimpleNamespace(**inherited)
            args.__dict__.update(values)
            args.command = name
            if name != 'check' and args.pretty and args.print:
                raise click.UsageError("--pretty conflicts with --plain/--print")
            run(args)
        cli.add_command(click.Command(name, callback=invoke,
                        params=[*params, *(context_options() if context else []), *output_options()],
                        short_help=short, help=detail,
                        epilog="\b\nExample:\n  " + example))

    limit = lambda text: option("--limit", type=int, help=text)
    cid = lambda many=False: argument("card_id", many=many)
    json_flag = lambda: option("--json", is_flag=True, help="Write machine-readable JSON instead of Org text.")
    add('fs', 'Read cards through a provider or optional mount.',
        'view launches ov with a mount-free socket provider; mount exposes the same read-only snapshots using optional pyfuse3. read/list/resolve inspect the backend as JSON. All changes remain c mutations.',
        'c fs view cards:C149 cards:waiting/',
        [argument('action', choices=['view', 'mount', 'read', 'list', 'resolve']),
         argument('resources', many=True), option('--ov', default='ov', help='Viewer executable.'),
         option('--revision', help='Retained snapshot revision for read.')])
    add("go", "Select an explicit card within task ownership.", "Requires a card ID. Use c next to inspect work before choosing a card. In a linked checkout, explicit selection stays bound to the assigned card and stops after completion.", "c go 129", [argument('card_id')])
    add("worktree", "Register task checkouts and integration receipts.", "Primary-only coordination mutations on orphan _meta_c_state, without switching checkout or index. Upgrade all allocation tools before init. Assign and reassign require a fresh linked checkout containing the card; reassign moves an unfinished assignment and keeps its prior receipt. Complete requires committed DONE or CANCELLED; integrate requires a primary commit containing the result.", "c worktree assign 129 --path ../task-C129", [argument('action', choices=['init', 'assign', 'reassign', 'complete', 'integrate', 'list']), click.Argument(['card_id'], required=False), option('--path', type=click.Path(path_type=Path)), option('--commit'), option('--notes-only', is_flag=True, help='Complete shared-notes work with no application implementation commit.')])
    add("status", "Find open work (alias: next).", "Inspect open work and the first five sequence entries per lane. Resume started work before selecting a ready NEXT or TODO card.", "c status --limit 10", [limit("Maximum cards and sequence entries per section; default 5.")])
    add("list", "List cards, including done and cancelled work.", "List activity and lifecycle sections plus authored context. Migrated lanes also show selected, ready and blocked work. --state next means actual NEXT cards; --state sequenced is for legacy lanes.", "c list --state ready", [option("--state", type=click.Choice(["active", "next", "started", "stale", "waiting", "todo", "parked", "done", "cancelled", "sequenced", "selected", "ready", "blocked", "all"], case_sensitive=False), default="all", show_default=True), limit("Maximum cards per list section; default 20 plain, 2000 rich.")])
    add("stale", "Find started cards with no recent work.", "Show started cards with no open clock or recorded work in the last 24 hours, oldest known work first. Zero stale cards prints plain text; otherwise terminals use ov unless --plain is explicit. This query exits 0 on success, including when stale cards exist.", "c stale --limit 10", [limit("Maximum stale cards per lane; default 20 plain, 2000 rich.")])
    add("show-brief", "Read a bounded work packet (shortcut: c 125).", "Read scope, gate, context and the current open task. Use numeric IDs and inclusive ranges (125-127); C-prefixed IDs are also accepted; The estimated tokens cap applies separately to each card.", "c 125 126 --tokens 2000", [cid(True), json_flag(), option("--tokens", type=click.IntRange(250, 250000), default=1500, show_default=True, help="Estimated tokens cap per card."), option("--no-links", is_flag=True, help="Omit automatic linked context.")])
    add("show-full", "Read complete card files through ov.", "Read the entire card, including completed task bodies. Plain output starts each card with a document heading and caps estimated tokens separately per card; content headings keep their source levels. Use this when the brief packet omits needed evidence.", "c show-full 125 126 --plain --tokens 5000", [cid(True), option("--tokens", type=click.IntRange(250, 250000), default=5000, show_default=True, help="Estimated tokens cap per card in plain output.")])
    add("peek", "Read a linked heading or local Org excerpt.", "Follow IDs, CUSTOM_IDs or local file links without recursive expansion. Use --from for relative file links; IDs need no source.", "c peek id:org:UUID", [argument("targets", True), click.Option(["--from", "source"], type=click.Path(path_type=Path), help="Source file for relative links."), option("--tokens", type=click.IntRange(250, 250000), default=1500, show_default=True, help="Estimated tokens cap.")])
    add("new", "Allocate a card and draft its contract.", "Reserve a fresh ID, commit only the allocation ledger, and create an uncommitted TODO card. Fill its scope and acceptance gate before dispatch.", "c new 'Improve help' --origin 'User request'", [argument("title"), option("--origin", help="Request or discovery that caused this task; defaults to User request for humans, required for agents."), option("--purpose", help="Allocation purpose; defaults to title."), option('--priority', type=click.Choice(['A', 'B', 'C']), help='Initial card priority; requires a migrated lane.')], True)
    add('priority', 'Read or set a card priority: c ID priority.',
        'Omit the value to inspect priority. Set A, B or C through native provenance; default B.',
        'c 130 priority A', [cid(), click.Argument(['value'], required=False, type=click.Choice(['A', 'B', 'C'])), json_flag()], True)
    for name, description in (('deps', 'prerequisites'), ('groups', 'direct group memberships')):
        add(name, f'Read or edit card {description}: c ID {name}.',
            f'Omit the action to inspect {description}. add/remove accepts one or more card IDs and preflights the whole edit.',
            f'c 130 {name} add 129', [cid(), click.Argument(['action'], required=False, type=click.Choice(['add', 'remove'])),
                                    click.Argument(['references'], nargs=-1), json_flag()], True)
    add('members', 'Inspect direct group members: c ID members.',
        'Derived member states, priorities and blockers; no source rewrites. Closed members remain visible.',
        'c 130 members --table', [cid(), option('--table', is_flag=True), limit('Maximum members; default 20 plain, 2000 rich.'), json_flag()])
    add('migrate-scheduling', 'Preview or apply card-owned scheduling.',
        'Primary-only explicit lane conversion. Keeps the complete sequence.org as authored context, selects its TODO cards as NEXT, and preserves WAITING holds. --recover restores an interrupted migration.',
        'c --lane main migrate-scheduling --apply', [option('--apply', is_flag=True), option('--recover', is_flag=True)], True)
    add("set", "Change card lifecycle state.", "Use TODO for the backlog, next for work selected before started, started to begin, waiting for a dependency, done after the gate passes, or cancelled when abandoning the task. Done and cancelled require --note and no open clock. active is a legacy alias for started. Reopen a DONE or CANCELLED card only with --reopen and a reason in --note from the primary checkout. Use todo for task headings.", "c set 125 done --note 'Validated in commit abc123'", [cid(), click.Argument(["state"], type=click.Choice(["todo", "next", "started", "active", "waiting", "done", "cancelled"], case_sensitive=False)), option("--reopen", is_flag=True, help="Explicitly reopen DONE or CANCELLED as STARTED from the primary checkout; requires --note.")], True)
    add("park", "Park a card with the parked file tag.", "Add the Org file tag parked (#+filetags: :parked:) to the card and log it with provenance. The card keeps its TODO state and is listed under parked, never offered as next. Use it for work deferred until a measured need; use set waiting for a dependency.", "c park 125 --note 'Resume on a measured need'", [cid()], True)
    add("unpark", "Remove the parked file tag from a card.", "Remove the parked file tag and log it with provenance; the card returns to the eligible backlog in its current TODO state.", "c unpark 125 --note 'Need measured'", [cid()], True)
    add("todo", "Change a task heading by Org ID.", "Set a content heading's declared TODO keyword and log observed provenance. Use set for card lifecycle state. ID accepts raw UUID, org:UUID or id:org:UUID.", "c todo notes/C125/index.org org:UUID DONE", [argument("file", path=True), argument("org_id"), argument("state")], True)
    add("stamp", "Add missing heading IDs and timestamps.", "Stamp real Org headings without replacing existing IDs, timestamps or literal blocks. Works outside a card project.", "c stamp notes/C125/index.org", [argument("files", True, True), option("--clock-id", help="CLOCK-WHEN-ADDED value for newly dated headings.")])
    for name in ("clock-in", "clock-out"):
        add(name, "Record an explicit work clock.", "Record Org clock and provenance entries for cards or inclusive ranges. No background timer runs. The same caller must close its open clock.", f"c {name} 125-127", [cid(True)], True)
    add("check", "Validate cards, links and sequence.", "Check card structure, heading IDs, lifecycle links and the lane sequence. PASS prints plain text and exits 0. Failure exits 1 and shows paths and repair guidance in the TTY viewer; use --plain to print it instead. Run before committing card or lane edits.", "c check")
    add("repair", "Restore an interrupted shared lane update.", "From primary, restore the journaled card/lane state after a failed shared-store transaction, then rerun check.", "c --lane main repair")
    def allocator(**values):
        ctx = click.get_current_context()
        from card_allocator import main
        main(values['arguments'], root=ctx.parent.params['root'], notes_dir=ctx.parent.params['notes_dir'])
    cli.add_command(click.Command('allocator', callback=allocator,
        params=[click.Argument(['arguments'], nargs=-1, type=click.UNPROCESSED)],
        context_settings={'ignore_unknown_options': True}, short_help='Inspect or reserve notes-store IDs.',
        help='Packaged allocator compatibility entry point.', epilog='Example: c allocator check'))
    add("path", "Resolve a card's absolute file path.", "Print one card's path without opening a viewer.", "c path 125", [cid()])
    add("route", "Resolve a card's lane and state.", "Find the owning lane and lifecycle state without guessing its location.", "c route 125", [cid()])
    add("lanes", "Inspect lane activity and lifecycle counts.", "Always print the project's lane activity/lifecycle counts directly, including on a terminal or with --pretty.", "c lanes")
    add("related", "Find sessions, commits or files for a card.", "Inspect project-scoped records related to one card; use JSON for scripts.", "c related 125 commits --json", [cid(), argument("kind", choices=["sessions", "commits", "files"]), json_flag()])
    add("agent", "Inspect observed caller provenance.", "Print the inferred agent signature or human:USER for an ordinary shell. JSON includes user or agent session/model/effort and observation source. Works outside a project.", "c agent --json", [json_flag()], True)
    add("allocate", "Reserve IDs and commit the ledger.", "Reserve fresh C IDs without creating cards. Prefer new for tasks. This command commits only the allocation ledger.", "c allocate --count 2 --purpose 'Imported tasks'", [option("--count", type=int, default=1, show_default=True), option("--purpose", required=True)])
    add("claude-hook", "Propagate Claude caller context from stdin.", "Integration command for the Claude PreToolUse Bash hook. Reads hook JSON from stdin and emits updated input when needed.", "c claude-hook < hook-input.json")
    cli.add_command(cli.commands['status'], 'next')
    def show_help(command=None):
        ctx = click.get_current_context().parent
        if command is None:
            click.echo(ctx.get_help())
            return
        target = cli.get_command(ctx, command)
        if target is None:
            raise click.UsageError(f"No such command '{command}'.")
        with click.Context(target, info_name=command, parent=ctx) as target_ctx:
            click.echo(target_ctx.get_help())

    cli.add_command(click.Command("help", callback=show_help,
        params=[click.Argument(["command"], required=False)],
        short_help="Show the overview or help for a command.",
        help="Show usage without opening a project or changing cards.",
        epilog="\b\nExample:\n  c help set"))
    return cli
