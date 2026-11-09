# Export and mirror protocol

The source repository is the authority for shared Lean sources, manuscript sources, manifests, and
release material. Public Lean packages and standalone paper repositories are downstream products:
edit and validate the authority first, then export by an ordinary forward commit. Never merge a
downstream mirror back into the authority, and never let a mirror-only file become the only home of
a trust or pin record.

## Plan and materialize an export

Area exports to a public Lean repository should be planned from the committed source revision. The
export plan derives its module closure and terminal list from the committed trust registry and
generated fact. The materialization run should repeat the export twice, require byte identity,
verify module identity, manifest completeness, terminal agreement, and axiom-audit agreement, and
show a read-only forward delta. It must not commit, tag, push, fast-forward, or edit either tree;
adopting the delta is a separate reviewable action.

Export tooling should operate from an immutable committed source revision and an explicit public
allowlist. Its plan/audit stage scans exported filenames and contents for task IDs, lane or process
files, private paths, session material, correspondence, and other internal coupling. Materialize
and sync must hard-refuse unresolved findings; the fix is to remove or relocate the source material,
not to hide the finding with an exclusion or rewrite. A separate verify stage compares the public
tree with the export manifest.

The release chain is therefore: validate the authority, inspect the allowlist, audit for private
coupling, materialize or synchronize, replay the public release gate, compare release identities and
hashes, and only then publish. Public repositories contain the scholarly artifact and the public
material needed to understand, verify, build, cite, and license it—not internal queues, cards,
reports, session logs, reviewer correspondence, or publication administration.

The essential export rule is authority-first, allowlist-only, twice-materialized, and forward-only:
internal process artifacts are filtered by an explicit audit, while the public tree is verified
against the release manifest and is never merged back as a source of truth.

## Public artifact boundary

The formal artifact includes every tracked `.lean` file plus generators, schemas, templates,
certificates, data, banners, and diagnostics needed to understand or check it. It must stand alone
without queues, cards, reports, agent/model names, sessions, private URLs, commits, or local
filesystem paths. This applies to generated files and private helpers as well as polished theorem
modules.

When exporting to a public Lean or paper repository, export only from a committed source revision.
Materialize and compare twice, require byte-identical output, verify manifests, module closure,
terminal lists, and axiom audits, and adopt the resulting forward delta as an ordinary commit. A
public README should describe mathematical scope, trust boundary, verification command, citation,
and license. Keep the direction one-way: edit and validate in the source authority first, then
export; a downstream public tree is never merged back as an authority. Public commit messages are
published prose too, so remove internal task IDs, private paths, session language, and review
logistics from them.
