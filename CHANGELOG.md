# Changelog

All notable changes to `lean-export-shard` are recorded here. Format loosely
follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/); this crate is a
Stage-3 release. Claims are labelled
`[proved]`, `[measured]`, `[design]`, `[inferred]`, `[unverified]`.

## [0.1.2] - 2026-12-30

### Changed
- Metadata only: add `repository` (GitHub) and `homepage` (crates.io) links; no code changes.

## [0.1.1] - 2026-12-30

### Changed
- Metadata only: added `documentation = "https://docs.rs/lean-export-shard"` to Cargo.toml so
  docs.rs is linked from crates.io (the 0.1.x crates were published before the
  documentation metadata convention). No code or behaviour change.

## [Unreleased]

Pre-publication release fixes; version remains 0.1.0 (not yet published).

### Fixed

- `Cargo.lock` regenerated as lockfile version 3 with cargo 1.73.0 so the
  declared `rust-version = "1.73"` floor can read it. [proved]
- `README.md` states the declared `rust-version = "1.73"` floor alongside the
  1.99.1 build/test toolchain; `RESULTS.md` environment likewise records the
  floor. [proved]
- `RESULTS.md` test excerpt and `logs/test-debug.log` / `logs/test-release.log`
  refreshed to show all 20 tests (2 lib unit + 18 acceptance); the stale 7-test
  excerpt is corrected. [measured]
- `tests/acceptance.rs`: the four golden tests that read the external
  `../../m4-scratch` fixture now skip when that fixture is absent, matching the
  index crate's optional-golden convention. Without this, `cargo test` inside an
  extracted `.crate` failed 4/18 acceptance tests because `m4-scratch` is not
  shipped. [measured]
- Documentation: `README.md`/`RESULTS.md` lockfile-floor and test-count notes
  reconciled with the 0.1.0 package contents. [proved]

## [0.1.0] - 2026-12-30

Stage-3 release candidate after review fixes, independent re-verification (G1
READY; Low R1/R2/D9), and G2 independent checks PASS. Publication remains held
pending G4 user go.

### Added

- Recompute-based manifest verification (SH-G3, strengthened in D1/D7):
  `EmittedShard.decl_names`, `PlanSummary.budget`; `verify_shards` re-parses
  shards to recompute decls/lines/bytes/record counts/kinds/`decl_names` and
  cross-shard coverage/duplication, checks `plan.shards`/`plan.budget`, shard
  id/file/order and extra files, and binds `composition_caveat`,
  `budget_model`/`arena_caveat`/`shared_base_caveat`/`fallback_deliverable`,
  `coverage.note`, `plan.rationale`/`cost_basis` and the full `limits` vector.
  [proved]
- Shard CLI broken-pipe panic hook (D6): output to a short reader exits 0
  (was rc 101). [proved]
- Exact renumbered byte-length re-check for `max_bytes` planning (SH-G7/IE-7):
  `ExportModel::rendered_shard_bytes` accepts a closure that actually fits at an
  exact-byte budget. [proved]
- Additional regressions; tests grew from 9 to **20** (2 unit + 18 integration),
  debug and release. [proved]

### Fixed

- SH-G1 (High): `ShardPlan::from_index` rejects an index with
  `unresolved_const_refs > 0`, matching prefix planning's closed-source
  requirement. [measured]
- SH-G2 (Med): `prefix_info` documentation/validity notes state constant-reference
  direction is not checked (use `validate` for forward/unresolved refs).
  [design/proved]
- SH-G3 (Med-High): manifest verification no longer checksum-only; tampered
  caveat/counts/coverage/duplication/budget/capacity/narrative/order are rejected
  with rc 1 (D1/D7 follow-up). [measured]
- SH-G7 (Low): exact-byte budget planning at `max_bytes == actual emitted bytes`
  yields **2 shards** (was **3**). [measured]
- IE-6 shard side: malformed leaf payloads rejected by `validate`; D1–D5/D7:
  blank-only no-meta rejected (D2), `prefix_info` rejects no-newline non-object
  JSON tails (D3), `validate` coverage drains to EOF after a parse violation
  (D4), first-record diagnostics use physical line/offset (D5). [measured]
- D9 remains intentionally unfixed (documented Low): multi-key leaf expression
  records are accepted (first matching leaf key wins); real exports emit one key.
  [design]

### Changed (breaking for callers relying on checksum-only verification)

- Manifest verification now rejects manifests that previously passed
  (tampered or inconsistent narrative/counts/order), and the `manifest` CLI exits
  1 on verification failure. Manifest JSON adds per-shard `decl_names` and
  `plan.budget`. [proved]
- Exact-byte budget planning boundary changed 3 → 2 shards (SH-G7). Physical
  line numbers/diagnostics changed for blank-line streams (no goldens have blank
  lines; anchors unchanged). [proved]
- Manifest verification remains **non-cryptographic**: `source.*`, `tool.*`, and
  self-consistent `budget`/`plan.budget` edits are recorded
  provenance/configuration outside recomputation; a coordinated rewrite of both
  shard files and manifest still passes. This is integrity/consistency checking,
  not a signature or attestation. [design]
- Manifest verification also does not independently validate individual
  unplaceable-name identity against covered declarations (R1), and `prefix_info`
  no-newline non-object tail note wording remains a Low diagnostic issue (R2).
  [design]

### Baselines

Anchors unchanged (evidence G2 s3-04 and RESULTS.md):

- `max_decls=2000`: **2 shards** / **2,275 / 2,275** covered / duplication factor
  **1.757802** / **1,724** duplicated names / **0** unplaceable.
- `max_decls=900`: **9 shards** / **2,250** covered / **3.532889** / **25**
  unplaceable.
- SH-G7 exact-byte bound: 6,891,350 B → 2 shards; 6,891,349 B → 3 shards.
- Emitted shard digests: `8e1d954f…` (shard-0000), `de490422…` (shard-0001);
  manifest `7e454102…`.
- con-ron accepted fraction corrected in docs: `0.690383` → **0.69037** emitted
  (exact 1,598,150 / 2,314,919 = 0.6903697…, 69.037%).
- Tests: 9 → 20 (2 unit + 18 integration); docs acceptance count 7 → 18.
  [proved]

### Limitations

Shard mechanics are validated on bounded prefixes and synthetic graphs, but
whole-export feasibility remains unknown (shared-base size unmeasurable from
prefixes; composition of passing shards is not checked and does not prove the whole
export passes); no Lean kernel/checker is run; R1 forged unplaceable-name
identity; R2 prefix-info newline note wording; D9 multi-key leaf ambiguity; D4
partial record counts after parse errors; non-cryptographic manifest boundary.
Format 3.2 and full-export streaming are out of scope.
