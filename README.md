# lean-export-shard

Dependency-closed, capacity-bounded **shard planning, writing and validation** for
lean4export 3.1.x NDJSON streams (bounded prefixes and synthetic graphs).

> **Status honesty (read this first).** Shard **mechanics are validated** on the
> real 1 MiB and 8 MiB export prefixes and on synthetic graphs. Whether splitting
> can actually help a capacity-limited checker is **unknown**: the shared-base
> size cannot be measured from prefixes (the published export is a single zstd
> frame and solution declarations sit last in topological order), and shards
> passing independently **do NOT prove the whole export passes** because
> composition is not checked. **The fallback deliverable is a capacity report +
> a checker-side ask.** Nothing here is a proof-truth or fidelity claim, and no
> Lean kernel/checker is run on emitted shards.

- 0 external crates; one workspace dependency: `lean-export-index` (index I/O,
  meta parsing, sha256), declared as `{ version = "0.1.0", path = "../lean-export-index" }`.
  `#![forbid(unsafe_code)]`.
- Rust edition 2021; declared `rust-version = "1.73"` floor, built and tested with rustc/cargo 1.99.1.
- Library + CLI (`lean-export-shard plan|validate|manifest|prefix-info`).

## What it does

1. **Plans** dependency-closed shards under a budget (`max_decls`, `max_lines`,
   `max_bytes`, `max_exprs`; `0` = unlimited). Declaration dependency edges come
   from type/value expression `const` references, `Expr.proj.typeName`, and
   declaration `all` arrays. Each uncovered declaration is placed with its full
   transitive dependency closure; when the open shard lacks room, a new shard is
   opened, duplicating shared declarations as needed. The plan reports
   `duplication_factor = total shard decl memberships / unique covered decls`,
   the duplicated names, and any `unplaceable` names (a declaration whose single
   dependency closure already exceeds the budget).
2. **Writes** deterministic standalone shard streams (`shard-0000.ndjson`, ...)
   plus `manifest.json`. Each shard starts with the source `meta` line verbatim,
   then the required Name/Level/Expr records and the shard's declarations in
   original relative (topological) order. Numeric ids are densified per shard
   (Name ids from 1, Level ids from 1 with 0 as the zero-level sentinel, Expr
   ids from 0) with every reference remapped. Every emitted shard is re-validated
   before writing and hashed with sha256 (digest in the manifest).
3. **Validates** standalone shards: header/schema, JSON syntax, sequential unique
   Name/Level/Expr indices, backward primitive references, unique declaration
   names, and **no forward constant references** (a constant used by a
   declaration's expressions/`all` before its declaration). Rejections cite the
   offending name, line and byte offset in the stream. Coverage
   (decls/lines/bytes + record counts) is reported for accepted and rejected
   inputs alike.
4. **Inspects prefixes** (`prefix_info`): fast streaming scan reporting bytes,
   complete-record boundary, trailing partial bytes, meta, declaration/kind
   counts, record counts, sequential-id check, and prefix validity (a prefix of a
   valid lean4export stream truncated at a record boundary is itself a valid
   export prefix). It does not type-check, does not prove dependency closure, and
   does **not** check constant-reference direction (forward/unresolved references
   are detected by `validate`, not `prefix_info`).

## Honesty: checker capacity, shared base, composition

The motivating evidence (from the audit page as captured in the Stage-2 docs,
not re-fetched by this crate): con-ron accepted **1,071,000,000 lines** /
**1,598,150 of 2,314,919 declarations = 69.0%** and declined at
**1,285,000,000 lines** with `declined: arena: expr constructor at capacity`.
The audit page notes that checking the whole export with con-ron needs it split,
"which has not been done".

**Budget model and caveats.** `max_decls`, `max_lines`, `max_bytes` and
`max_exprs` bound the emitted shard's declaration records, total NDJSON lines
(including meta and primitive records), bytes, and Expr records respectively.
These are planning proxies, not a guarantee that any checker accepts a shard.
Crucially, con-ron's failure is a **per-expression arena/constructor capacity**,
not merely a per-declaration count: `max_exprs` is only a coarse proxy for arena
pressure, which also depends on traversal depth and constructor mix.

**Shared-base caveat.** The published export is a **single zstd frame**, and
solution declarations sit **last** in topological order. Shared-base size
(Lean core + Mathlib) therefore **cannot be measured from prefixes**, and
whether splitting can help con-ron is unknown until a full stream or
checker-side measurement exists. If the base alone exceeds the limit, splitting
cannot help; the honest output is a capacity report + checker-side ask.

**Composition caveat (carried verbatim in the manifest):**

> shards passing individually does NOT prove the whole export passes because composition is not checked; feasibility blocked on unknown shared-base size (single zstd frame; solution declarations last in topological order).

## CLI

```console
lean-export-shard plan <export.ndjson|index.idx> [--out <dir>]
    [--max-decls N] [--max-lines N] [--max-bytes N] [--max-exprs N] [--json]
lean-export-shard validate <shard.ndjson> [--json]
lean-export-shard manifest <manifest.json> [--json]
lean-export-shard prefix-info <export.ndjson> [--json]
```

Examples (paths from the crate directory; fixtures are read-only):

```bash
# Inspect the real bounded prefixes
cargo run --release -- prefix-info ../../m4-scratch/export-head.ndjson
#   decls=2275 (axiom=3 def=953 thm=1143 opaque=1 quot=4 inductive=171)
#   lines=148137 trailing_partial_bytes=26 prefix_valid=true
cargo run --release -- prefix-info ../../m4-scratch/export-head-8MiB.ndjson
#   decls=12877 lines=1191740 trailing_partial_bytes=0 prefix_valid=true

# Plan + emit deterministic shards + manifest under a synthetic budget
cargo run --release -- plan ../../m4-scratch/export-head.ndjson \
    --out out/prefix-2000 --max-decls 2000
#   plan: 2 shard(s); coverage: unique 2275/2275 decls; duplication_factor=1.757802; unplaceable=0

# Tighter budget: some late closures exceed 900 decls and are reported unplaceable
cargo run --release -- plan ../../m4-scratch/export-head.ndjson --max-decls 900
#   9 shards; unique 2250/2275; duplication_factor=3.532889; unplaceable=25 (e.g. IntermediateField, Finset.instSetLike, Finsupp, ...)

# Validate an emitted shard (or reject a broken one with name/line/offset)
cargo run --release -- validate out/prefix-2000/shard-0000.ndjson
cargo run --release -- validate fixtures/broken-forward.ndjson
#   exit 1; line 6 byte offset 297: forward reference: constant `B` ...
cargo run --release -- validate fixtures/broken-dup-index.ndjson
#   exit 1; line 9 byte offset 459: duplicate expr index 0 ...

# Verify manifest JSON round-trip and shard digests/counts/coverage
cargo run --release -- manifest out/prefix-2000/manifest.json
```

`manifest` re-verifies more than checksums: it re-parses each shard and
recomputes decls/lines/bytes/record-counts/kinds and the per-shard `decl_names`,
then re-derives cross-shard coverage/duplication, checks `plan.shards`,
`plan.budget`, shard id/file/order, and requires the `composition_caveat`, the
checker-capacity caveats (`budget_model`/`arena_caveat`/`shared_base_caveat`/
`fallback_deliverable`), `coverage.note`, `plan.rationale`/`cost_basis`, the full
`limits` vector, and unplaceable counts/equality consistency (the identity of
individual unplaceable names against covered declarations is not independently
validated — R1). This detects tampering with `lines`/`decls`/`coverage`/`duplication_factor`/
`plan.shards`/`budget`/`checker_capacity`/`composition_caveat` and the narrative
metadata. It is NOT a cryptographic signature: the source summary, `tool`, and
self-consistent budget edits are recorded provenance/configuration checked only
for internal consistency.

Budget fields use `0` = unlimited. An `.idx` input to `plan` is planned on the
**declaration-record-only** cost basis (`IndexDeclarationRecordsOnly`): it cannot
account for shared primitive records or emit shards. Pass the NDJSON prefix for
emitted-size budgets and emission.

## Library API

```rust
use lean_export_shard::{Budget, ExportModel, ShardPlan, ShardManifest, prefix_info, validate};
use std::io::BufReader;
use std::path::Path;

let model = ExportModel::parse_prefix(BufReader::new(std::fs::File::open("prefix.ndjson")?))?;
let budget = Budget { max_decls: 2000, max_lines: 0, max_bytes: 0, max_exprs: 0 };
let plan = model.plan(&budget)?;                 // exact emitted-record accounting
let result = model.split_to(&plan, Path::new("out"))?; // shards + manifest.json
let manifest = ShardManifest::from_json(&std::fs::read_to_string("out/manifest.json")?)?;

let check = validate(BufReader::new(std::fs::File::open("out/shard-0000.ndjson")?))?;
println!("{} decls, {} lines, {} bytes", check.decls, check.lines, check.bytes);

let info = prefix_info(BufReader::new(std::fs::File::open("prefix.ndjson")?))?;

// Equivalents / alternate entry points:
// let (plan, model) = ShardPlan::from_prefix(BufReader::new(reader), &budget)?;
// let plan = model.plan(&budget)?; let res = plan.split_to(&model, Path::new("out"))?;
// let idx = lean_export_index::Index::open(Path::new("prefix.idx"))?;
// let plan = ShardPlan::from_index(&idx, &budget)?;   // declaration-record cost basis
```

Key items: `ExportModel` (`parse_prefix`, `plan`, `split_to`, `deps_of`,
`closure_of`), `Budget`, `ShardPlan` (`from_prefix`, `from_index`, `split_to`,
`to_json`), `ShardSpec`, `Unplaceable`, `CostBasis`, `split_to` returning
`SplitResult { out_dir, shards, manifest, manifest_path }`, `validate` /
`validate_report` -> `ShardCheck` / `Violation`, `prefix_info` -> `PrefixInfo`,
`ShardManifest` (`build`, `to_json`, `from_json`, `verify_shards`), `EmittedShard`,
`COMPOSITION_CAVEAT`, and the con-ron constants.

## Planning / emission assumptions

- **Format pinned to lean4export 3.1.x.** Unknown meta major or non-3.1 minor is
  rejected (fail loud) rather than silently guessing 3.2 shapes.
- **Topological order.** Every constant reference of declaration `i` is expected
  to target a declaration `j < i`. The prefix model records forward/unresolved
  constant references and `plan`/`split_to` refuse a source that has any.
- **Emission.** A shard contains the union of the primitive closures (Name/Level/
  Expr records, transitively) of its declarations; filtered records keep their
  relative source line order, so primitives precede their uses and declarations
  keep topological order. Declaration/dependency order within a shard is the
  source order induced on the selected declarations.
- **Byte accounting.** Exact planner byte projections use original line lengths
  plus a newline as a conservative upper bound (renumbering never enlarges ids);
  the writer verifies actual emitted bytes against the budget. `max_lines` and
  `max_decls` and `max_exprs` are exact for emissions.
- **Strings/ids.** `Name.str`/`Name.num` components resolve with `.` joining as
  in `lean-export-index`. `Name.num.i` is rendered as decimal text.
- **mdata.** `Expr.mdata.data` is preserved verbatim; the 3.1 schema does not
  define numeric references inside it (none appear in the 1 MiB or 8 MiB
  prefixes).
- **In-memory scope.** `ExportModel` and the writer hold a parsed prefix in
  memory (intended for bounded prefixes / synthetic graphs). A full 99.7 GB
  export requires a disk-backed/streaming rewrite; this prototype does not claim
  to do that.

## Integration with `lean-export-index`

`Cargo.toml` uses `lean-export-index = { version = "0.1.0", path = "../lean-export-index" }`.
When publishing, publish `lean-export-index` 0.1.0 first; the shard crate resolves it from crates.io.
Used API: `Index::open`, `Index::record` (edges, byte_len), `Index::primary_name`,
`Index::stats`/`record_count`, `Meta::parse` (via `MetaInfo::from_line`), and
`sha256::{Sha256, hex}`. On the 1 MiB prefix, `from_index` produces the identical
shard partition/duplication/unplaceable-name results as `ExportModel::plan` for a
`max_decls` budget, and all 2,275 dependency edge lists match the index
(tests/acceptance.rs). If the index crate/API changes or is unavailable, the
integration point is `ShardPlan::from_index`, `MetaInfo::from_line` and the
sha256 calls; the core prefix reader/planner/writer/validator in this crate is
self-contained and does not depend on the index format.

## Tests

```bash
cargo test            # debug
cargo test --release  # release
```

Acceptance tests (`tests/acceptance.rs`) cover: real 1 MiB / 8 MiB `prefix_info`
goldens; 2+ closed shards under a budget with closure/dup-factor/unplaceable
reports and deterministic repeated planning/splitting; `validate` accepting
emitted shards and rejecting forward-reference, duplicate-index and duplicate-
declaration-name shards with name/line/offset; manifest composition caveat,
coverage, capacity numbers and JSON round-trip; `from_index` parity; format
version gate; and CLI `plan`/`validate`/`manifest`/`prefix-info` behavior.
Fixtures: `fixtures/synth-small.ndjson`, `fixtures/broken-forward.ndjson`,
`fixtures/broken-dup-index.ndjson`; real prefixes remain in `../../m4-scratch/`.

## Non-goals

- No Lean kernel/checker; emitted shards are structurally validated, not
  kernel-checked or benchmarked for RAM/arena usage.
- No claim that splitting the full 12.2 GB export is feasible for con-ron; no
  full-export download/stream (forbidden by the program brief).
- No claim that statement names mean what they suggest; no Langlands branding.
- Not a replacement for a full NDJSON reader/writer (`oxilean-export`) or cone
  export (`olean-export`); the shard stream is canonical/deterministic but only
  3.1.x records are handled.

## Known residuals (Low, accepted)

- **R1:** forged unplaceable-name identity passes verification (counts/equality are
  forced, but individual unplaceable names are not checked against covered declarations).
- **R2:** `prefix_info` no-newline non-object tail note wording (validity/rc and
  `complete_bytes` are correct).
- **D9:** multi-key leaf expression records are accepted (first matching leaf key wins);
  real lean4export emits one leaf key.
- **D4 nuance:** after a parse violation, `validate` coverage reports full `bytes` but
  partial record counts without a "partial" marker.
- Manifest verification is non-cryptographic (see above): `source.*`, `tool.*`, and
  self-consistent budget edits remain recorded provenance/configuration; a coordinated
  rewrite of both shard files and manifest still passes.

## License

MIT OR Apache-2.0 — see [`LICENSE-MIT`](LICENSE-MIT) and
[`LICENSE-APACHE`](LICENSE-APACHE). Copyright (c) 2026 Casey DiGennaro /
SuperInstance.
