# Stage-3 fix notes — lean-export-index + lean-export-shard

Worker: fix worker for the two Stage-3 crates `lean-export-index` and
`lean-export-shard` (shared path dependency, fixed in lockstep). Date: 2026-12-29.
Publication remains HELD; this documents the fixes, the honestly re-baselined pair,
and what is still not covered.

## Scope

Only `gln-crates/stage3/lean-export-index/` and `gln-crates/stage3/lean-export-shard/`
were edited. No review reports/scratch, other crates, docs, or inputs were modified.
Global doc edits (STAGE3-NOTES) are recorded below for the orchestrator to apply.

## Per-finding status

### lean-export-index

| ID | Sev | Fixed | What changed |
|---|---|---|---|
| IE-1 | Med | ✅ | `validate_header` now uses `checked_add`/`checked_mul` for every header length product (`names_dir=(name_entries+1)*4`, `names_meta*6`, `rev*4`, `windows*112`, `checkpoints*24`). Overflow returns `IndexError::BadIndex` instead of debug panic / release wrap. |
| IE-2 | Med-low | ✅ | `validate_header` now rejects any section whose offset is inside the 2048-byte header reserve or that overlaps/rewinds a previous section (contiguous ascending layout enforced). `stats --windows` can no longer read garbage window bytes. |
| IE-3 | Med-low | ✅ | `calibrate_con_ron` errors on `total_decls == 0` (no more `"accepted_fraction":inf`) and on `accepted_decls > total_decls`. CLI rejects `--total-decls 0` and `--cover-decls N` when `N > total`. Anchored tail errors when totals are below the indexed prefix or the expr/line ratio is non-finite/negative (no silent zero tail / spurious 100% feasible). |
| IE-4 | Med | ✅ | `scan` now treats any line that parses as JSON as a complete record regardless of trailing newline: an unknown/non-object final line without newline is rejected as `UnknownRecord`/`MalformedJson`, matching the with-newline behavior and the README contract. |
| IE-5 | Low-Med | ✅ | Blank/whitespace-only lines are skipped consistently in index scan, `prefix_info`, and `validate`; error/record line numbers are now 1-based **physical** line numbers (a `physical_line` counter was added). `lines` counts records (excluding blanks) everywhere. |
| IE-6 | Med | ✅ | Leaf expression records are type/range validated instead of presence-only: `sort`/`bvar` must be non-negative integers, `natVal` a non-negative decimal string, `strVal` a string — in `lean-export-index` `decode_expr_json`, `lean-export-shard` `expr_shape`, and `validate` `process_expr`. |
| IE-7 | Low | ✅ (in shard planner) | The shard planner re-checks a `max_bytes`-only violation against the exact renumbered byte length (`ExportModel::rendered_shard_bytes`), so a closure that actually fits at an exact-byte budget is no longer over-split (see SH-G7). The index crate has no shard byte bound. |
| IE-DOC2 | Low | ✅ | `lean-export-index/RESULTS.md:77,131` now says **77.554 B/decl** (exact `998,663 / 12,877`), and the projection line 131 was adjusted `≈ 179 MB` → `≈ 180 MB` to match. |
| IE-PIPE | Low | ✅ | `lean-export-index` CLI installs a panic hook that exits quietly (rc 0) on `Broken pipe`/`failed printing to stdout`, preserving normal panic behavior otherwise. Reproduced `scan ... | head -c 1` → rc 0 (was rc 101). |

### lean-export-shard

| ID | Sev | Fixed | What changed |
|---|---|---|---|
| SH-G1 | High | ✅ | `ShardPlan::from_index` rejects a source with `index.header().unresolved_const_refs > 0` (the index folds forward + unresolved refs into this count), matching prefix planning's `requires_closed_source`. |
| SH-G2 | Med | ✅ | `prefix_info` module doc and validity notes no longer claim every reference points backward; they now state explicitly that constant-reference direction is **not** checked by `prefix_info` (use `validate`). `prefix_valid=true` is documented as structural validity only. |
| SH-G3 | Med-High | ✅ | Manifest verification strengthened beyond checksums (see design below). |
| SH-G7 | Low | ✅ | Byte budget uses exact renumbered bytes to accept a closure (see design below). |

## Manifest verification design (SH-G3)

Added per-shard metadata and a recompute-based verifier:

- `EmittedShard` now carries `decl_names: Vec<String>` (primary names in source order).
- `PlanSummary` now carries `budget: Budget` (redundant cross-check against the top-level `budget`).
- `verify_shards(dir)` now, for each shard file: checks sha256 + byte size, then re-parses the shard
  with `validate_report` and compares recomputed `decls`/`lines`/`bytes`/`name_records`/`level_records`/
  `expr_records`/`kinds`/`first_decl`/`last_decl`/`decl_names` against the manifest; a shard that fails
  re-validation is reported.
- Cross-shard summary is recomputed from `decl_names`: `total_shard_decls/lines/bytes` (sums),
  `covered_unique_decls` (union), `total_member_occurrences` (sum of per-shard decls),
  `duplication_factor` and `duplicated_decl_count` (names in >1 shard).
- Tamper checks: `composition_caveat` must equal the verbatim `COMPOSITION_CAVEAT`; `limits` must still
  contain it; `checker_capacity` must equal the published con-ron constants; `plan.shards == shards.len()`;
  `plan.budget == budget`; every shard satisfies the recorded budget; `coverage.scope`/`source_*`/
  `decl_coverage_fraction` are internally consistent.

**Trust boundary (honest, no crypto claim):** the source summary (`source.decls/lines/bytes/sha256`) and the
checker-capacity numbers are recorded provenance that cannot be re-derived from shard files alone; they are
checked only for internal consistency. This is NOT a signature or attestation.

CLI effect: `lean-export-shard manifest` returns rc 1 when any check fails. Reproduced: tampered
`composition_caveat` → rc 1 with `composition_caveat was altered`; tampered `lines`/`decls`/`coverage`/
`duplication_factor`/`plan.shards`/`budget`/`checker_capacity` each fail verification in tests.

## SH-G7 byte-budget fix

`ExactShard::try_add` keeps using the conservative byte upper bound for the fast path, but when the only
violated limit is `max_bytes` it re-checks against `ExportModel::rendered_shard_bytes(decl_list)` (the exact
deterministic renumbered byte length). `rendered_shard_bytes` reuses `render_shard` without writing. Result:
planning the real 1 MiB prefix at `--max-decls 2000 --max-bytes <actual shard-1 bytes>` yields **2 shards**
(was 3). `projected_bytes` remains the documented conservative upper bound; emitted `bytes` remain exact.

## Suggested global doc edits (recorded, NOT applied — outside crate scope)

`gln-crates/docs/STAGE3-NOTES.md` (orchestrator to apply):

- Line 65: throughput `74.8 MB/s` / `63.8 MB/s` contradict measured logs — should be **87.69 MB/s** (1 MiB)
  and **76.97 MB/s** (8 MiB), matching `lean-export-index/logs/time-*.out` and `RESULTS.md`.
- Line 66: `bracket to 1.185B lines` mislabels the unit — it is **1,184,618,743 expr slots** (arena slots),
  not lines.

## Old → new golden table

No intentional golden change to the published anchors; all anchors hold unchanged:

| Anchor | Before | After |
|---|---|---|
| 1 MiB prefix decls / lines/decl / index % | 2,275 / 65.115 / 1.91% | unchanged |
| 8 MiB prefix decls / lines/decl / index % | 12,877 / 92.548 / 1.59% | unchanged |
| con-ron model coverage | 69.037% | unchanged |
| 2^30 capacity model | 1,576,126 = 68.0856%; lines 1,164,727,523; bytes 67,751,596,522 | unchanged |
| con-ron calibration cap | 1,088,853,722 → 1,598,150 = 69.037% | unchanged |
| shard max2000 | 2 shards, 2,275/2,275, dup 1.757802, 1,724 dups, 0 unplaceable | unchanged |
| shard max900 | 9 shards / 2,250 / 3.532889 / 25 unplaceable | unchanged |
| 29-mutant rejection / 0 forward+missing deps | hold | unchanged |

Behavioral (non-golden) change: exact-byte-budget planning at `max_bytes == actual emitted bytes` now packs
2 shards instead of 3 (SH-G7). Physical line numbers for blank-line-containing streams changed (no blank lines
in the golden prefixes, so goldens are unaffected).

## New regression tests

- `lean-export-index/tests/integration.rs`: `ie1_header_count_overflow_returns_bad_index`,
  `ie2_header_overlap_and_reserve_offsets_rejected`, `ie3_capacity_rejects_zero_and_inconsistent_totals`,
  `ie4_json_final_line_without_newline_is_complete_record`,
  `ie5_blank_lines_skipped_and_physical_line_numbers`, `ie6_malformed_leaf_records_rejected`.
- `lean-export-shard/tests/acceptance.rs`: `from_index_rejects_unresolved_forward_refs`,
  `prefix_info_is_structural_not_closure_checked`, `validate_rejects_malformed_leaf_payloads`,
  `blank_lines_skipped_in_validate_and_prefix_info`, `manifest_verification_catches_tampering`,
  `byte_budget_uses_exact_renumbered_bytes`.

## Test counts and validation run

- `lean-export-index`: 15 unit + 17 integration + 1 doc test = **33 tests**, passing in **debug and release**
  (`cargo test`, `cargo test --release`; golden 1 MiB/8 MiB prefix tests run and pass).
- `lean-export-shard`: 2 unit + 13 integration = **15 tests** at this pass (later **20 tests** — 2 unit + 18 integration — after the D1–D7 follow-up below), passing in **debug and release**.
- `cargo fmt --check`: clean for both crates (after `cargo fmt`).
- `cargo clippy --all-targets -- -D warnings`: clean for both crates.
- `cargo package --list`: both crates list the expected files; `logs/` excluded (index).
- Determinism: repeated planning/splitting byte-identical (existing acceptance assertions).
- Manual repros confirmed: `capacity --con-ron --total-decls 0` → error rc 1; `--cover-decls 20000
  --total-decls 100` → error; `scan` of a valid-JSON unknown final line without newline → `UnknownRecord`;
  `scan ... | head -c 1` → rc 0; tampered manifest `composition_caveat` → `manifest` rc 1.

## Files changed

- `lean-export-index/src/index.rs` (validate_header IE-1/IE-2)
- `lean-export-index/src/scan.rs` (IE-4/IE-5/IE-6)
- `lean-export-index/src/capacity.rs` (IE-3)
- `lean-export-index/src/main.rs` (IE-3 CLI + IE-PIPE broken-pipe hook)
- `lean-export-index/RESULTS.md` (IE-DOC2), `lean-export-index/README.md` (line-counting note)
- `lean-export-index/tests/integration.rs` (regressions)
- `lean-export-shard/src/plan.rs` (SH-G1 + SH-G7 re-check)
- `lean-export-shard/src/prefix.rs` (SH-G2 + blank-line skip + physical lines)
- `lean-export-shard/src/model.rs` (IE-6 expr_shape)
- `lean-export-shard/src/validate.rs` (IE-5 blank-line/record-lines + IE-6 + decl_names)
- `lean-export-shard/src/manifest.rs` (SH-G3: decl_names/budget + strengthened verify_shards)
- `lean-export-shard/src/rewrite.rs` (SH-G7 rendered_shard_bytes + decl_names population)
- `lean-export-shard/README.md` (manifest verification note)
- `lean-export-shard/tests/acceptance.rs` (regressions)
- `lean-export-shard/FIX-NOTES.md` (this file)

## Remaining risks / limits

- Manifest `verify_shards` is not a cryptographic signature; `source.*` and `checker_capacity.*` are provenance
  checked only for internal consistency. This is documented in code and README.
- `prefix_info` is intentionally structural (no forward-ref detection); the module doc/notes now say so, and
  `validate` is the reference-direction checker. A structurally valid prefix with forward refs still reports
  `prefix_valid=true` by design.
- The `lean-export-shard` CLI shares the `println!`-to-stdout pattern and has the same EPIPE panic path as the
  index CLI; it was not in the assigned shard defect list, so no broken-pipe hook was added there (flagged here
  for the orchestrator). **(Superseded by the D1–D7 follow-up below: the shard CLI broken-pipe hook was added and narrative/caveat constants are now bound; the non-cryptographic provenance boundary remains.)**
- Off-duty reflection (`off-duty.md` / SuperInstance/AI-Writings) was not performed; this session was scoped to
  the two crates' fixes and their validation.
- Format 3.2 and full-export behavior remain out of scope (as documented upstream).

---

## Re-verification #2 follow-up (D1–D7) — 2026-12-29

Independent closure-graphs re-verification (`rev-closure-graphs-reverify2.md`) found SH-G3
partial (15 fresh manifest mutations accepted) and IE-5 partial (blank-only no-meta `validate`
false positive), plus Low residuals D3–D7. All fixed in this pass.

### D1 [Medium] SH-G3 narrative/metadata fields now bound by recomputation

`verify_shards` now additionally requires (manifest.rs):
- `checker_capacity.budget_model == BUDGET_MODEL`, `arena_caveat == ARENA_CAVEAT`,
  `shared_base_caveat == SHARED_BASE_CAVEAT`, `fallback_deliverable == FALLBACK_DELIVERABLE`
  (extracted to consts shared with `build`).
- `coverage.note == COVERAGE_NOTE`.
- `plan.cost_basis` is one of `exact_prefix_stream` / `index_declaration_records_only`, and
  `plan.rationale == rationale_for(&plan.budget, cost_basis)` (rationale construction moved to a
  shared `plan::rationale_for` helper so build and verify cannot drift).
- `limits == expected_limits()` (exact verbatim vector, not just "contains composition caveat").
- Unplaceable consistency: `unplaceable_decl_count == len(unplaceable_names)`,
  `plan.unplaceable_names == coverage.unplaceable_names`,
  `unique_decls_covered + unplaceable_decl_count == source.decls`.

### D7 [Low] shard id/file/order + extra files checked

`verify_shards` requires `sh.id == i` and `sh.file == format!("shard-{i:04}.ndjson")` for each
position `i`, and rejects any unlisted `shard-*.ndjson` file in the directory.

### D2 [Low–Medium] validate rejects blank-only no-meta

`validate_report` now pushes a `missing meta header` violation whenever `record_lines == 0` and
`meta` is absent (blank-only/empty files), consistent with index `scan` and `prefix-info`.

### D3 [Low] prefix-info rejects non-object JSON tails without newline

`prefix_info` now treats a no-newline tail that parses as complete JSON (via `crate::json::parse`)
as a complete non-object record (`prefix_valid=false`), and only treats parse-invalid tails as
partial. Matches index `scan`'s IE-4 contract.

### D4 [Low] validate coverage drains to EOF after malformed JSON

`validate_report` continues reading the remaining input after the first parse violation, so
`coverage.bytes` covers the full scanned shard (record counts remain partial, as expected for a
rejected stream).

### D5 [Low] first-record diagnostic uses physical line/offset

`validate` and `prefix-info` no longer hardcode "line 1 byte offset 0"; they report the actual
physical line and byte offset of the first non-blank record.

### D6 [Low] shard CLI broken-pipe hook

`lean-export-shard/src/main.rs` now installs the same BrokenPipe panic hook as the index CLI
(rc 0 instead of rc 101). Verified `plan REAL --max-decls 900 --json | head -c 1` → rc 0.

### D9 [Low, not fixed] multi-key leaf ambiguity

`{"ie":1,"sort":0,"bvar":"bad"}` is still accepted (first matching leaf key wins) by index
scan, shard validate, and plan. Real exports emit one leaf key; flagged as a remaining Low/edge.

### New test counts

- `lean-export-shard`: **2 unit + 18 integration = 20 tests**, passing debug and release.
  New: `validate_rejects_blank_only_no_meta`, `prefix_info_rejects_non_object_json_tail_without_newline`,
  `validate_coverage_counts_full_bytes_after_malformed_json`, `first_record_diagnostic_uses_physical_line`,
  `manifest_verification_catches_narrative_and_order_tampering`.
- `lean-export-index`: unchanged (**33 tests** debug+release; READY).

### Verification

`cargo fmt --check` and `cargo clippy --all-targets -- -D warnings` clean for shard (and index).
Fresh CLI checks: D6 broken pipe rc0; D2 blank-only rc1 `valid=false`; D1/D7 tamper matrix
(arena_caveat, coverage.note, plan.rationale, limits emptied, shard id=99, order swap, extra
shard file) all rc1 with specific messages. Anchors unchanged: max2000 → 2 shards / 3999 occ /
2275 unique / 1.757802 / 1724 dups / 0 unpl; max900 → 9 / 7949 / 2250 / 3.532889 / 25; SH-G7
exact-byte 2-shard result still holds.

### Updated trust boundary (honest, non-cryptographic)

`source.*` (decls/lines/bytes/sha256/complete_input), `tool.*`, and self-consistent
`budget`+`plan.budget` edits are recorded provenance/configuration and remain outside
recomputation; a coordinated rewrite of both shard files and manifest still passes. This is
integrity/consistency checking, not a signature or attestation.

### Files changed this pass

- `lean-export-shard/src/plan.rs` (rationale_for/algorithm_for/cost_basis_description/budget_text
  pub(crate) refactor)
- `lean-export-shard/src/manifest.rs` (BUDGET_MODEL/COVERAGE_NOTE/expected_limits consts; extended
  verify_shards; shard id/file/order + extra-file checks)
- `lean-export-shard/src/validate.rs` (D2 missing-meta; D4 drain-to-EOF; D5 physical diagnostic)
- `lean-export-shard/src/prefix.rs` (D3 non-object tail; D5 physical diagnostic)
- `lean-export-shard/src/main.rs` (D6 broken-pipe hook)
- `lean-export-shard/README.md` (prefix_info + manifest verification wording)
- `lean-export-shard/tests/acceptance.rs` (D1/D2/D3/D4/D5/D7 regressions)
- `lean-export-shard/FIX-NOTES.md` (this section)

