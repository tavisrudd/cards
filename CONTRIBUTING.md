# Contributing

Bug reports and pull requests are welcome at
<https://github.com/tavisrudd/cards>. For anything beyond a small fix, open an
issue first to discuss the change.

## Getting oriented

- `README.md`, `docs/guide.md` and `docs/agents.md` are the user documentation.
  `ORG-CARDS.org` is the behavioral reference; keep it in agreement with the
  code.
- `docs/context/` holds module maps and contracts written for contributors
  and coding agents; `AGENTS.md` routes to them.
- `notes/` is this project's own card queue, managed with `c` itself. You
  don't need to file a card to send a pull request.
- User-visible changes get an entry in `CHANGELOG.md`.

## Checks

```sh
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --locked --all-features
```

On macOS, drop `--all-features` (the `fuse` feature is Linux only). Tests build
temporary Git projects and need `git` on `PATH`. For CLI changes, also exercise
the affected command against a temporary project.

## Rust implementation standards

Keep the crate self-contained: building or running it must not require a
sibling checkout or anything under `notes/`. Git and `pere` are external
tools with explicit process boundaries.

Code should be readable before formatting. Give functions one responsibility,
use names that explain the domain, and separate discovery, validation, mutation,
and presentation. Split long functions at meaningful boundaries. Prefer typed
internal records; use JSON at compatibility and protocol boundaries. Document
invariants and non-obvious decisions rather than narrating individual statements.

Do not compress source to save space. Use standard `rustfmt` formatting throughout,
including tests. Review structure after formatting; a formatted function can
still need decomposition. Propagate failures with useful context instead of
panicking on external data or malformed project files.

Each command owns its snapshot. Capture expensive filesystem and Git facts once,
then render from that data. Keep performance improvements supported by measurements
and preserve observable behavior. Dense internal records do not justify dense
source code.

Serialize native Org edits and preserve literal blocks and user content. Keep
ownership checks and durable transaction boundaries explicit. Tests should cover
observable behavior, malformed inputs, concurrency, and recovery where relevant.

Formatting, linting, and tests complement a review of module boundaries, error
paths, and readability. They do not replace that review.
