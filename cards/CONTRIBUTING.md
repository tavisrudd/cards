# Rust implementation standards

Keep the crate self-contained: building or running it must not require the
original Python implementation or a sibling checkout. Git and `ov` are external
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

Before acceptance, run:

```sh
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-features
```

Formatting, linting, and tests complement a review of module boundaries, error
paths, and readability. They do not replace that review.
