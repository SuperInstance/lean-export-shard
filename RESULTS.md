# lean-export-shard — RESULTS

Stage-3 prototype worker (deepseek-v4-flash), gln-crates. Date: 2026-12-29.
Environment: declared `rust-version = "1.73"` floor; built and tested with rustc 1.99.1 (58cf8f9c3 2026-10-13), cargo 1.99.1; Linux (WSL2).
Crate path: `.research-cache/gln-crates/stage3/lean-export-shard/`.

## TL;DR

- **Mechanics: validated** on the real bounded prefixes (1 MiB = 2,275 decls;
  8 MiB = 12,877 decls) and synthetic graphs, in debug and release.
- **Feasibility: unknown.** Shared-base size cannot be measured from prefixes
  (single zstd frame; solution declarations last in topological order), and
  composition of passing shards is not checked. **Fallback deliverable: capacity
  report + checker-side ask.**
- Real prefix `max_decls=2000`: **2 dependency-closed shards**, all 2,275 decls
  covered, **duplication factor 1.757802**, 1,724 duplicated names, 0
  unplaceable. `max_decls=900`: **9 shards**, 2,250/2,275 covered, duplication
  factor 3.532889, **25 unplaceable** names.

## Evidence labels

- **[proved]** Checked by this worker's code/tests/logs in this repo.
- **[measured]** Logged numeric count/size from a run whose log is listed.
- **[design]** A chosen API/format/algorithm policy, not an empirical fact.
- **[inferred]** Reasoning from the above, not directly measured.
- **[unverified]** Claim from elsewhere or a claim that was not tested here.

## What was built (all under `stage3/lean-export-shard/`)

| Path | Role |
|---|---|
| `Cargo.toml` | 0 external deps; path dep `../lean-export-index`; lib + bin |
| `src/lib.rs` | `#![forbid(unsafe_code)]`, public exports |
| `src/json.rs` | owned JSON DOM/parser/deterministic writer (manifest + shard rewrite) |
| `src/model.rs` | prefix parser: meta, records, declaration fields, dependency edges, primitive closures, source stats |
| `src/plan.rs` | closure packing (exact prefix cost basis + index declaration-record basis), dup factor/unplaceable, plan JSON |
| `src/rewrite.rs` | deterministic shard filter/renumber/serialize, self-validation, split_to, per-shard sha256 |
| `src/validate.rs` | streaming validator: header/indices/backward refs/forward constants/duplicate decl names, coverage |
| `src/prefix.rs` | fast `prefix_info` scanner with prefix-validity notes + limits |
| `src/manifest.rs` | manifest struct/JSON round-trip, coverage, verbatim composition caveat, con-ron capacity rationale, shard digest verification |
| `src/main.rs` | CLI: `plan`, `validate`, `manifest`, `prefix-info` |
| `tests/acceptance.rs` | 18 acceptance tests (+2 JSON unit tests in `src/json.rs`) = 20 tests total |
| `fixtures/` | `synth-small.ndjson`, `broken-forward.ndjson`, `broken-dup-index.ndjson` |
| `scripts/` | `graph_probe.py`, `run_acceptance.sh` |
| `logs/` | test logs, CLI logs, manifest/shard evidence outputs |

## Acceptance checklist (with exact results)

### 1. `prefix_info` on the real prefixes [proved] [measured]

Logs: `logs/prefix-info-1MiB.txt`, `logs/prefix-info-8MiB.txt`;
test `prefix_info_reproduces_real_prefix_goldens` (debug + release).

| Metric | 1 MiB prefix (`export-head.ndjson`) | 8 MiB prefix (`export-head-8MiB.ndjson`) |
|---|---:|---:|
| bytes | 7,733,248 | 62,914,560 |
| complete_bytes | 7,733,222 | 62,914,560 |
| lines (complete records incl. meta) | 148,137 | 1,191,740 |
| trailing_partial_bytes | 26 | 0 |
| complete_input | false | true (ends at complete record boundary, no trailing newline) |
| decls | **2,275** | **12,877** |
| kinds | axiom 3, def 953, thm 1,143, opaque 1, quot 4, inductive 171 | axiom 3, def 3,755, thm 8,646, opaque 4, quot 4, inductive 465 |
| name / level / expr records | 13,618 / 87 / 132,156 | 79,813 / 405 / 1,098,644 |
| ids_contiguous | true | true |
| prefix_valid | true | true |
| meta | lean4export 3.1.0, format 3.1.0, lean 4.34.1, githash 5045d005… | same |

`PrefixInfo` carries validity notes (including the prefix-boundary rule and
"no dependency-closure proof in prefix_info") and limits (lower bounds only;
single zstd frame; solution declarations last; 3.1→3.2 risk; valid prefix is
still incomplete). **No full-export shard feasibility is claimed.**

### 2. `plan`/`split_to` on the real 1 MiB prefix [proved] [measured]

Test: `real_prefix_plan_split_validate_determinism`. Logs:
`logs/plan-real-max2000.txt`, `logs/plan-real-max900.txt`,
`logs/validate-shard0.txt`, `logs/validate-shard1.txt`, `logs/manifest-cli.txt`.

- Source model on 1 MiB: 2,275 decls, 148,137 lines, 7,733,248 bytes,
  26 trailing partial bytes excluded, 0 unresolved const refs, 0 forward const
  refs, 21,479 dependency edges [measured].
- Dependency graph weak components: 2 components of sizes **2,274** and **1**
  (`logs/graph-components.txt`); max transitive closure 1,758 decls, mean
  140.06 [measured]. Because the graph is dominated by one giant shared base, a
  no-duplication connected-component partition cannot produce ≥2 shards under a
  budget < 2,274; closure packing duplicates shared declarations [measured +
  design].
- `max_decls=2000` (other limits unlimited): **2 shards**, 2,000 + 1,999 member
  declarations, unique covered 2,275/2,275, total member occurrences 3,999,
  **duplication_factor 1.757802**, duplicated names 1,724, **unplaceable 0**;
  every dependency edge of every shard member is inside the same shard [proved].
  - `shard-0000.ndjson`: 2,000 decls, 128,998 lines, 6,695,733 bytes, sha256
    `8e1d954fa50b012f6e3718341b83d7098793985762a487d6eabd327afb76bf79`.
  - `shard-0001.ndjson`: 1,999 decls, 132,783 lines, 6,891,350 bytes, sha256
    `de4904221f9b66b48c0fe77a07621100db0770268aecd1622aee54248c9db1bf`.
- `max_decls=900`: **9 shards**, unique covered 2,250/2,275, member occurrences
  7,949, **duplication_factor 3.532889**, duplicated names 1,521,
  **unplaceable 25** (each closure > 900; e.g. `IntermediateField` closure 940,
  `Nat.right_eq_add` closure 1,330, `MvPolynomial` closure 1,760,
  `Finset.instSetLike._proof_1` closure 1,678) [proved].
- Determinism: repeated `plan` gives equal `ShardPlan` and equal `to_json()`;
  repeated `split_to` into two directories gives byte-identical shard files and
  byte-identical `manifest.json` [proved].
- `validate` accepts each emitted shard; reported coverage equals emitted
  manifest figures [proved].
- Manifest checks [proved]: composition caveat is verbatim; coverage decls/lines/
  bytes present; con-ron capacity object (*accepted 1,071,000,000 lines /
  1,598,150 of 2,314,919 decls = 0.69037 [exact 0.6903697… = 69.037%], declined at
  1,285,000,000 lines with `declined: arena: expr constructor at capacity`*), arena
  and shared-base caveats present; `ShardManifest::from_json(m.to_json())` equals `m`
  and re-serializes identically; `verify_shards` matches shard digests/sizes and
  (post s3-18) re-parses shards to recompute decls/lines/bytes/record counts/kinds/
  `decl_names`, re-derives coverage/duplication, checks `plan.shards`/`plan.budget`,
  shard id/file/order and extra files, and binds the caveat/narrative constants
  (see FIX-NOTES.md D1/D7). Verification is non-cryptographic: `source.*`, `tool.*`,
  and self-consistent budget edits are recorded provenance/configuration [proved] [design].

### 3. Synthetic graph / budget checks [proved] [measured]

Test: `synthetic_graph_plan_closed_shards_dup_unplaceable_deterministic`
(fixture `fixtures/synth-small.ndjson`: decls A, B, C (uses A), D (uses C)).

- `max_decls=3`: **2 shards** (`{A,B,C}` and `{A,C,D}`), duplicate-closed,
  unique 4/4, members 6, **duplication_factor 1.5**, duplicated `[A, C]`,
  unplaceable `[]`; deterministic; emitted shards validate [proved].
- `max_decls=2`: 2 shards, unique 3/4, **unplaceable `D`** (closure 3 decls),
  reason cites `max_decls`; deterministic [proved].
- `max_lines=6`: 1 shard `{A,B}` exactly 6 projected lines; unplaceable `[C, D]`
  citing `max_lines` [proved].
- `max_exprs=1`: 1 shard with 1 expr record; unplaceable `[C, D]` [proved].
- `max_bytes=10`: 0 shards, all 4 decls unplaceable, reasons cite `max_bytes`
  [proved].

### 4. `validate` rejections / acceptances [proved]

Test: `validate_rejects_broken_and_accepts_emitted_shards`; logs:
`logs/validate-broken-forward.txt`, `logs/validate-broken-dup.txt`.

- Accepts every emitted shard from synthetic and real splits [proved].
- Forward-reference shard (`fixtures/broken-forward.ndjson`): rejected with
  `line 6 byte offset 297: forward reference: constant `B` is used at line 6 byte
  offset 297 by declaration `A` before its declaration`; violation name `B`,
  line 6, offset 297; CLI exit code 1 [proved].
- Also mutates an emitted shard to reference later constant `D`: rejected at
  line 8 with offset of line 8, violation name `D` [proved].
- Duplicate-index shard (`fixtures/broken-dup-index.ndjson` and emitted-shard
  mutation): rejected with `line 9 byte offset 459: duplicate expr index 0 ...`
  (and name index duplicate case: `duplicate name index 1` at line 3, offset
  computed) [proved].
- Duplicate declaration name case: `duplicate declaration name `A`` citing line,
  offset, name [proved].
- All error strings include offending name (where applicable), line number and
  byte offset [proved].

### 5. Index integration parity [proved] [measured]

Test: `from_index_matches_model_plan_and_edges`. Builds an index for the 1 MiB
prefix with `lean-export-index` in `target/test-scratch` and compares:

- all 2,275 dependency edge lists from `Index::record(i).edges` equal
  `ExportModel::deps_of(i)` [proved];
- `ShardPlan::from_index(&idx, max_decls=2000)` yields the same shard ordinal
  sets, file names, coverage, duplication factor and duplicated list as
  `ExportModel::plan` [proved];
- `max_decls=900` yields identical unplaceable name lists and shard counts
  [proved].
- Cost basis is reported explicitly: index-only = declaration records only
  (lines=decls, bytes=decl bytes, exprs=0); exact prefix path counts meta +
  primitives + declarations [design].

### 6. CLI [proved]

Test: `cli_plan_validate_manifest_prefix_info_work`; log `logs/plan-synth.txt`.

- `plan ... --out DIR --max-decls 3 --json` exits 0, emits 2 shards +
  `manifest.json`; repeated run byte-identical; parsed plan JSON has shards=2,
  duplication_factor 1.5, unplaceable 0 [proved].
- `validate` exits 0 on each emitted shard (`valid: true`, coverage decls=3);
  exits 1 on broken forward shard with `forward reference`, `` `B` ``, `line 6`,
  `byte offset` in output [proved].
- `manifest` exits 0, prints `json round-trip: ok`, `shard verification: ok`,
  and the composition caveat; `--json` parses and caveat equals
  `COMPOSITION_CAVEAT` [proved].
- `prefix-info --json` on real 1 MiB prefix exits 0 with decls 2,275, lines
  148,137, prefix_valid true [proved].

### 7. Version gate / non-closed source [proved]

Test: `version_gate_and_nonclosed_source_rejected`: meta format `3.2.0` is
rejected with `unsupported export format 3.2.0 ... 3.1`; a forward-constant
source parses with `forward_const_refs=1` (example name `B`, line 6) and
`plan` refuses with `not declaration-dependency closed ... forward ... `B` ...
line 6` [proved].

## Exact commands and observed results

Test environment: declared `rust-version = "1.73"` floor; tested with `rustc 1.99.1`, `cargo 1.99.1`.

```console
$ cargo test
... unittests src/lib.rs: 2 passed; 0 failed
... unittests src/main.rs: 0 passed; 0 failed
... tests/acceptance.rs: running 18 tests
test blank_lines_skipped_in_validate_and_prefix_info ... ok
test byte_budget_uses_exact_renumbered_bytes ... ok
test cli_plan_validate_manifest_prefix_info_work ... ok
test first_record_diagnostic_uses_physical_line ... ok
test from_index_matches_model_plan_and_edges ... ok
test from_index_rejects_unresolved_forward_refs ... ok
test manifest_verification_catches_narrative_and_order_tampering ... ok
test manifest_verification_catches_tampering ... ok
test prefix_info_is_structural_not_closure_checked ... ok
test prefix_info_rejects_non_object_json_tail_without_newline ... ok
test prefix_info_reproduces_real_prefix_goldens ... ok
test real_prefix_plan_split_validate_determinism ... ok
test synthetic_graph_plan_closed_shards_dup_unplaceable_deterministic ... ok
test validate_coverage_counts_full_bytes_after_malformed_json ... ok
test validate_rejects_blank_only_no_meta ... ok
test validate_rejects_broken_and_accepts_emitted_shards ... ok
test validate_rejects_malformed_leaf_payloads ... ok
test version_gate_and_nonclosed_source_rejected ... ok
test result: ok. 18 passed; 0 failed; finished in 5.52s

$ cargo test --release
... unittests src/lib.rs: 2 passed; 0 failed
... tests/acceptance.rs: running 18 tests
... (all 18 acceptance tests ok; full list in logs/test-release.log) ...
test result: ok. 18 passed; 0 failed; finished in 1.13s
```

(2 lib unit tests + 18 acceptance tests = 20 tests total. Full outputs: `logs/test-debug.log`, `logs/test-release.log`. Release build
~6 s; release acceptance suite ~1.1 s; debug suite ~5.5 s; reruns vary slightly.) [measured]

Curated CLI evidence logs (re-running `scripts/run_acceptance.sh` regenerates
them; `logs/evidence-out/` holds emitted shards + manifest):

- `logs/prefix-info-1MiB.txt`, `logs/prefix-info-8MiB.txt`
- `logs/plan-real-max2000.txt`, `logs/plan-real-max900.txt`
- `logs/plan-index-only.txt` (from sibling `../lean-export-index/logs/export-head.idx`)
- `logs/validate-shard0.txt`, `logs/validate-shard1.txt`
- `logs/validate-broken-forward.txt`, `logs/validate-broken-dup.txt`
- `logs/manifest-cli.txt` (`logs/evidence-out/manifest.json`)
- `logs/graph-components.txt`, `logs/plan-synth.txt`

## Mismatches, risks and unresolved items

1. **Shared-base duplication [measured/design].** The real prefix dependency
   graph is one giant weak component (2,274 of 2,275 decls) plus one isolated
   decl. Any dependency-closed split under a budget below the component size
   requires duplicating shared base declarations: duplication factor 1.76 at
   `max_decls=2000`, 3.53 at `max_decls=900`. If the true shared base itself
   exceeds a checker limit, no split can help [inferred].
2. **Composition unchecked [design].** No cross-shard or whole-export proof is
   attempted; the manifest embeds the verbatim caveat. Shards passing
   independently do NOT prove the whole export passes [proved that caveat is
   present; composition itself unverified].
3. **Format churn 3.1→3.2 [design/unverified].** Schema pinned to 3.1.x;
   `format` major not 3 or minor not 1 is rejected. `susz` advertises 3.2 and
   lean4export moved into Lean core v4.35.0; 3.2 record shapes were not tested
   and are rejected rather than guessed. `Expr.mdata.data` is preserved verbatim
   (no numeric id remap inside opaque metadata).
4. **Topological order assumption [design/proved on prefixes].** Edges are
   derived from expression `const`, `Expr.proj.typeName` and declaration `all`
   arrays; prefixes have 0 unresolved and 0 forward const refs. If a future
   exporter emits other dependency-bearing fields or non-topological records,
   edge coverage/ordering would need revisiting. Forward/unresolved sources are
   refused rather than silently sharded incorrectly.
5. **No real checker was run [unverified].** Emitted shards are structurally
   valid 3.1.x streams by this crate's validator (meta, contiguous ids, backward
   primitives, dependency closure), but no Lean kernel/checker (con-ron, OxiLean,
   lean4checker, etc.) was asked to accept them. Whether a checker accepts a
   dependency-closed subset stream, and its memory/arena behaviour, is untested.
6. **In-memory prefix scope [design/limit].** `ExportModel`/writer hold the
   parsed prefix in memory; the full 12.2 GB zstd / 99.7 GB NDJSON export was not
   downloaded or streamed (program rule). A full-export shard writer may need
   disk-backed primitive extraction; shard *mechanics* are what this prototype
   proves.
7. **Byte budget conservatism [design].** Exact planning byte costs use original
   line lengths plus newline (upper bound; renumbering can shrink ids). The
   writer rejects an emission whose actual bytes exceed the budget, but a plan
   may conservatively mark something unplaceable if the bound exceeds
   `max_bytes`. Index-only planning counts declaration records only and cannot
   emit shards.
8. **Digest semantics [design].** Per-shard sha256 covers emitted canonical
   bytes; renumbering normalizes ids per shard. Source sha256 covers raw input
   bytes read (including 26 trailing partial bytes on the 1 MiB fixture);
   `complete_bytes` is recorded separately.
9. **con-ron numbers [measured in Stage-2 docs; not re-fetched here].**
   1,071,000,000 lines / 1,598,150 of 2,314,919 decls / decline at 1,285,000,000
   lines with `declined: arena: expr constructor at capacity` are taken from
   `docs/STAGE2-MERGED.md` / `docs/M4-SYNTHESIS.md`; this worker did not re-query
   the audit page. The manifest exposes them as a rationale, not a guarantee.
10. **Fallback if feasibility is nil [design].** Deliverable remains a capacity
    report + checker-side ask (manifest `fallback_deliverable`), since shared-base
    size and checker arena behavior need checker-side measurement.
11. **Accepted Low residuals (post-reverify, non-blocking).** R1: forged
    unplaceable-name identity passes verification (counts/equality are forced);
    R2: `prefix_info` no-newline non-object tail note wording (validity/rc and
    `complete_bytes` are correct); D9: multi-key leaf expression records accepted
    (first matching leaf key wins; real exports emit one leaf key); D4 nuance:
    after a parse violation, `validate` reports full `bytes` but partial record
    counts without a "partial" marker. Manifest verification remains
    non-cryptographic. [measured/design]

## What would be needed next (out of current scope)

- A user-authorized bounded experiment with a real checker (e.g. con-ron or
  OxiLean) on one emitted shard of a bounded prefix to test whether the stream
  is accepted and how arena usage scales with `max_exprs`/expression mix.
- A full-stream (zero-storage pipe) pass to measure shared base vs solution
  split and decide feasibility; requires user authorization for the 12.2 GB
  transfer.
- 3.2 schema fixtures when available; then a version-gated adapter rather than
  a silent parser change.
