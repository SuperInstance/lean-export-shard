//! Dependency-closure shard planning.

use std::io::BufRead;

use lean_export_index::Index;

use crate::error::ShardError;
use crate::json::JVal;
use crate::model::ExportModel;
use crate::types::Budget;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CostBasis {
    /// Costs include the meta line, every required Name/Level/Expr record in the
    /// emitted shard and the declaration record. Byte costs use original record
    /// line lengths plus newline as a safe upper bound (renumbering never grows
    /// ids); the writer verifies the exact emitted byte count.
    ExactPrefixStream,
    /// Planning from a `lean-export-index` alone: counts declaration records
    /// only (1 line each); shared primitive records and the meta line are not
    /// attributed. Use the NDJSON prefix path for line/byte/expr budgets.
    IndexDeclarationRecordsOnly,
}

impl CostBasis {
    pub fn as_str(self) -> &'static str {
        match self {
            CostBasis::ExactPrefixStream => "exact_prefix_stream",
            CostBasis::IndexDeclarationRecordsOnly => "index_declaration_records_only",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unplaceable {
    pub name: String,
    pub ordinal: u32,
    pub reason: String,
    pub closure_decls: u64,
    pub closure_lines: u64,
    pub closure_bytes: u64,
    pub closure_exprs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShardSpec {
    pub id: u32,
    pub file: String,
    pub decls: Vec<u32>,
    pub projected_decls: u64,
    pub projected_lines: u64,
    /// Upper bound for exact planning; declaration-record bytes for index-only.
    pub projected_bytes: u64,
    pub projected_exprs: u64,
    pub projected_names: u64,
    pub projected_levels: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ShardPlan {
    pub budget: Budget,
    pub cost_basis: CostBasis,
    pub shards: Vec<ShardSpec>,
    /// Primary names of declarations appearing in more than one shard.
    pub duplicated: Vec<String>,
    pub unplaceable: Vec<Unplaceable>,
    pub duplication_factor: f64,
    pub total_member_occurrences: u64,
    pub unique_covered: u64,
    pub source_decls: u64,
    pub source_lines: u64,
    pub source_bytes: u64,
    pub rationale: String,
}

fn word_count(bits: usize) -> usize {
    bits.div_ceil(64)
}

fn bit_get(bits: &[u64], i: usize) -> bool {
    (bits[i / 64] >> (i % 64)) & 1 != 0
}

fn bit_set(bits: &mut [u64], i: usize) {
    bits[i / 64] |= 1u64 << (i % 64);
}

fn bits_to_vec(bits: &[u64], limit: usize) -> Vec<u32> {
    let mut out = Vec::new();
    for (w, &word) in bits.iter().enumerate() {
        let mut x = word;
        while x != 0 {
            let b = x.trailing_zeros() as usize;
            let i = w * 64 + b;
            if i < limit {
                out.push(i as u32);
            }
            x &= x - 1;
        }
    }
    out
}

fn closure_bitsets(n: usize, edges: &[Vec<u32>]) -> Result<Vec<Vec<u64>>, ShardError> {
    let nwords = word_count(n);
    let mut closures: Vec<Vec<u64>> = Vec::with_capacity(n);
    for (i, edge_list) in edges.iter().enumerate().take(n) {
        let mut b = vec![0u64; nwords];
        for &e in edge_list {
            let e = e as usize;
            if e >= i {
                return Err(ShardError::InvalidSource(format!(
                    "dependency edge {e} -> {i} is not backward; topological-order assumption violated"
                )));
            }
            for (dst, src) in b.iter_mut().zip(closures[e].iter()) {
                *dst |= *src;
            }
        }
        bit_set(&mut b, i);
        closures.push(b);
    }
    Ok(closures)
}

#[derive(Clone)]
struct ExactShard {
    decl_bits: Vec<u64>,
    name_bits: Vec<u64>,
    level_bits: Vec<u64>,
    expr_bits: Vec<u64>,
    decls: u64,
    names: u64,
    levels: u64,
    exprs: u64,
    bytes: u64,
}

impl ExactShard {
    fn new(model: &ExportModel) -> Self {
        ExactShard {
            decl_bits: vec![0u64; word_count(model.decls.len())],
            name_bits: vec![0u64; word_count(model.name_count() + 1)],
            level_bits: vec![0u64; word_count(model.level_count() + 1)],
            expr_bits: vec![0u64; word_count(model.expr_count())],
            decls: 0,
            names: 0,
            levels: 0,
            exprs: 0,
            bytes: model.meta_line_bytes().len() as u64 + 1,
        }
    }

    fn lines(&self) -> u64 {
        1 + self.decls + self.names + self.levels + self.exprs
    }

    fn apply(&mut self, model: &ExportModel, closure_bits: &[u64]) -> Result<(), ShardError> {
        for jj in bits_to_vec(closure_bits, model.decls.len()) {
            let j = jj as usize;
            if bit_get(&self.decl_bits, j) {
                continue;
            }
            bit_set(&mut self.decl_bits, j);
            self.decls += 1;
            self.bytes += model.decls[j].out_line_bytes_bound;
            let cl = &model.decls[j].closure;
            for &nid in &cl.names {
                let idx = nid as usize;
                if !bit_get(&self.name_bits, idx) {
                    bit_set(&mut self.name_bits, idx);
                    self.names += 1;
                    self.bytes += model.name_out_bound(nid)?;
                }
            }
            for &lid in &cl.levels {
                let idx = lid as usize;
                if !bit_get(&self.level_bits, idx) {
                    bit_set(&mut self.level_bits, idx);
                    self.levels += 1;
                    self.bytes += model.level_out_bound(lid)?;
                }
            }
            for &eid in &cl.exprs {
                let idx = eid as usize;
                if !bit_get(&self.expr_bits, idx) {
                    bit_set(&mut self.expr_bits, idx);
                    self.exprs += 1;
                    self.bytes += model.expr_out_bound(eid)?;
                }
            }
        }
        Ok(())
    }

    fn try_add(
        &self,
        model: &ExportModel,
        closure_bits: &[u64],
        budget: &Budget,
    ) -> Result<Option<ExactShard>, ShardError> {
        let mut trial = self.clone();
        trial.apply(model, closure_bits)?;
        let mut violation = budget.violated(trial.decls, trial.lines(), trial.bytes, trial.exprs);
        // `trial.bytes` is a conservative upper bound (original line lengths +
        // newline). When the byte limit is the only violated limit, re-check it
        // against the exact renumbered byte length so a closure that actually
        // fits at an exact-byte budget is not over-split.
        if violation == Some("max_bytes") {
            let decl_list = trial.decl_list(model.decls.len());
            let actual = model.rendered_shard_bytes(&decl_list)?;
            if budget
                .violated(trial.decls, trial.lines(), actual, trial.exprs)
                .is_none()
            {
                violation = None;
            }
        }
        if violation.is_some() {
            Ok(None)
        } else {
            Ok(Some(trial))
        }
    }

    fn decl_list(&self, n: usize) -> Vec<u32> {
        bits_to_vec(&self.decl_bits, n)
    }
}

pub(crate) fn budget_text(b: &Budget) -> String {
    let fmt = |v: u64| {
        if v == 0 {
            "unlimited".to_string()
        } else {
            v.to_string()
        }
    };
    format!(
        "max_decls={}, max_lines={}, max_bytes={}, max_exprs={}",
        fmt(b.max_decls),
        fmt(b.max_lines),
        fmt(b.max_bytes),
        fmt(b.max_exprs)
    )
}

/// Fixed description string for a cost basis (mirrored in manifest verification).
pub(crate) fn cost_basis_description(cost_basis: CostBasis) -> &'static str {
    match cost_basis {
        CostBasis::ExactPrefixStream => "Cost basis: emitted shard records (meta + names + levels + exprs + decls), byte bounds from original line lengths.",
        CostBasis::IndexDeclarationRecordsOnly => "Cost basis: declaration records only (primitive/name/level/expr records and meta line are NOT counted; use NDJSON prefix planning for emitted-size budgets).",
    }
}

pub(crate) fn algorithm_for(cost_basis: CostBasis) -> &'static str {
    match cost_basis {
        CostBasis::ExactPrefixStream => "sequential closure packing",
        CostBasis::IndexDeclarationRecordsOnly => {
            "sequential closure packing (index-only cost basis)"
        }
    }
}

pub(crate) fn rationale_for(budget: &Budget, cost_basis: CostBasis) -> String {
    format!(
        "{}; budget: {}; 0 means unlimited. Each uncovered declaration in source order is placed with its full transitive dependency closure; when the open shard lacks room a new shard is opened, so shared declarations are duplicated across shards (reported by duplication_factor = shard decl memberships / unique covered decls). unplaceable names are declarations whose single closure already exceeds the budget. {}",
        algorithm_for(cost_basis),
        budget_text(budget),
        cost_basis_description(cost_basis)
    )
}

struct PlanSummaryInputs<'a> {
    budget: Budget,
    cost_basis: CostBasis,
    n: usize,
    decl_names: &'a dyn Fn(u32) -> String,
    source_decls: u64,
    source_lines: u64,
    source_bytes: u64,
}

fn finalize_plan(
    inputs: PlanSummaryInputs<'_>,
    shards: Vec<ShardSpec>,
    unplaceable: Vec<Unplaceable>,
) -> ShardPlan {
    let PlanSummaryInputs {
        budget,
        cost_basis,
        n,
        decl_names,
        source_decls,
        source_lines,
        source_bytes,
    } = inputs;
    let mut counts = vec![0u32; n];
    for sh in &shards {
        for &d in &sh.decls {
            counts[d as usize] += 1;
        }
    }
    let mut duplicated: Vec<String> = Vec::new();
    let mut total_member_occurrences = 0u64;
    let mut unique_covered = 0u64;
    for (i, &c) in counts.iter().enumerate() {
        if c > 0 {
            total_member_occurrences += c as u64;
            unique_covered += 1;
        }
        if c > 1 {
            duplicated.push(decl_names(i as u32));
        }
    }
    duplicated.sort();
    duplicated.dedup();
    let duplication_factor = if unique_covered > 0 {
        total_member_occurrences as f64 / unique_covered as f64
    } else {
        0.0
    };
    let rationale = rationale_for(&budget, cost_basis);
    ShardPlan {
        budget,
        cost_basis,
        shards,
        duplicated,
        unplaceable,
        duplication_factor,
        total_member_occurrences,
        unique_covered,
        source_decls,
        source_lines,
        source_bytes,
        rationale,
    }
}

impl ExportModel {
    /// Plan dependency-closed shards with exact accounting of emitted primitive
    /// records. Requires a declaration-dependency-closed prefix.
    pub fn plan(&self, budget: &Budget) -> Result<ShardPlan, ShardError> {
        self.requires_closed_source()?;
        let n = self.decls.len();
        let edges: Vec<Vec<u32>> = self.decls.iter().map(|d| d.edges.clone()).collect();
        let closures = closure_bitsets(n, &edges)?;

        let mut shards: Vec<ShardSpec> = Vec::new();
        let mut unplaceable: Vec<Unplaceable> = Vec::new();
        let mut covered = vec![0u64; word_count(n)];
        let mut current = Some(ExactShard::new(self));

        let mark_covered = |covered: &mut Vec<u64>, clos: &[u64]| {
            for (dst, src) in covered.iter_mut().zip(clos.iter()) {
                *dst |= *src;
            }
        };

        for (t, clos) in closures.iter().enumerate().take(n) {
            if bit_get(&covered, t) {
                continue;
            }
            let mut placed = false;
            if let Some(cur) = current.as_ref() {
                if let Some(next) = cur.try_add(self, clos, budget)? {
                    current = Some(next);
                    placed = true;
                }
            }
            if !placed {
                let fresh = ExactShard::new(self);
                if let Some(next) = fresh.try_add(self, clos, budget)? {
                    if let Some(prev) = current.replace(next) {
                        if prev.decls > 0 {
                            shards.push(make_spec(shards.len(), prev.decl_list(n), &prev));
                        }
                    }
                    placed = true;
                }
            }
            if placed {
                mark_covered(&mut covered, clos);
            } else {
                // Report exact closure cost and the first violated limit.
                let fresh = ExactShard::new(self);
                let mut full = fresh.clone();
                full.apply(self, clos)?;
                let violated = budget
                    .violated(full.decls, full.lines(), full.bytes, full.exprs)
                    .unwrap_or("budget");
                let name = self.decls[t].primary_name.clone();
                let closure_decls = full.decls;
                let closure_lines = full.lines();
                let closure_bytes = full.bytes;
                let closure_exprs = full.exprs;
                unplaceable.push(Unplaceable {
                    name,
                    ordinal: t as u32,
                    reason: format!(
                        "dependency closure alone exceeds budget limit `{}` (needs {} decls, {} lines, {} bytes upper bound, {} expr records)",
                        violated, closure_decls, closure_lines, closure_bytes, closure_exprs
                    ),
                    closure_decls,
                    closure_lines,
                    closure_bytes,
                    closure_exprs,
                });
            }
        }
        if let Some(prev) = current.take() {
            if prev.decls > 0 {
                shards.push(make_spec(shards.len(), prev.decl_list(n), &prev));
            }
        }

        Ok(finalize_plan(
            PlanSummaryInputs {
                budget: *budget,
                cost_basis: CostBasis::ExactPrefixStream,
                n,
                decl_names: &|d| self.decls[d as usize].primary_name.clone(),
                source_decls: self.stats.decls,
                source_lines: self.stats.lines,
                source_bytes: self.stats.source_bytes,
            },
            shards,
            unplaceable,
        ))
    }
}

fn make_spec(id: usize, decls: Vec<u32>, sh: &ExactShard) -> ShardSpec {
    ShardSpec {
        id: id as u32,
        file: format!("shard-{:04}.ndjson", id),
        projected_decls: sh.decls,
        projected_lines: sh.lines(),
        projected_bytes: sh.bytes,
        projected_exprs: sh.exprs,
        projected_names: sh.names,
        projected_levels: sh.levels,
        decls,
    }
}

impl ShardPlan {
    /// Plan from an on-disk `lean-export-index`. This cost basis counts
    /// declaration records only (see `CostBasis::IndexDeclarationRecordsOnly`).
    pub fn from_index(index: &Index, budget: &Budget) -> Result<ShardPlan, ShardError> {
        // Index-based planning must reject a source that is not
        // declaration-dependency closed, exactly like prefix planning
        // (ExportModel::requires_closed_source). The index only records
        // backward-resolved edges; every forward/unresolved constant reference
        // is accumulated into the header's unresolved_const_refs, so a non-zero
        // value means the plan would silently "close" shards that the prefix
        // path and validator reject.
        let unresolved = index.header().unresolved_const_refs;
        if unresolved > 0 {
            return Err(ShardError::InvalidSource(format!(
                "index has {unresolved} unresolved/forward constant reference(s); index-based planning requires a declaration-dependency-closed source (plan the NDJSON prefix or fix the source)"
            )));
        }
        let n_u64 = index.record_count();
        if n_u64 > u32::MAX as u64 {
            return Err(ShardError::Budget(
                "index has more than u32::MAX declarations".into(),
            ));
        }
        let n = n_u64 as usize;
        let mut edges: Vec<Vec<u32>> = Vec::with_capacity(n);
        let mut names: Vec<String> = Vec::with_capacity(n);
        let mut node_bytes: Vec<u64> = Vec::with_capacity(n);
        for i in 0..n {
            let rec = index.record(i as u32)?;
            names.push(index.primary_name(i as u32)?);
            node_bytes.push(rec.byte_len);
            let mut es = rec.edges;
            es.sort_unstable();
            es.dedup();
            edges.push(es);
        }
        let closures = closure_bitsets(n, &edges)?;
        let mut shards: Vec<ShardSpec> = Vec::new();
        let mut unplaceable: Vec<Unplaceable> = Vec::new();
        let mut covered = vec![0u64; word_count(n)];
        struct IShard {
            bits: Vec<u64>,
            decls: u64,
            bytes: u64,
        }
        let empty = || IShard {
            bits: vec![0u64; word_count(n)],
            decls: 0,
            bytes: 0,
        };
        let try_add =
            |base: &IShard, clos: &[u64], node_bytes: &[u64], budget: &Budget| -> Option<IShard> {
                let mut trial = IShard {
                    bits: base.bits.clone(),
                    decls: base.decls,
                    bytes: base.bytes,
                };
                for jj in bits_to_vec(clos, n) {
                    let j = jj as usize;
                    if !bit_get(&trial.bits, j) {
                        bit_set(&mut trial.bits, j);
                        trial.decls += 1;
                        trial.bytes += node_bytes[j];
                    }
                }
                if budget
                    .violated(trial.decls, trial.decls, trial.bytes, 0)
                    .is_some()
                {
                    None
                } else {
                    Some(trial)
                }
            };

        let mut current = Some(empty());
        for (t, clos) in closures.iter().enumerate().take(n) {
            if bit_get(&covered, t) {
                continue;
            }
            let mut placed = false;
            if let Some(cur) = current.as_ref() {
                if let Some(next) = try_add(cur, clos, &node_bytes, budget) {
                    current = Some(next);
                    placed = true;
                }
            }
            if !placed {
                let fresh = empty();
                if let Some(next) = try_add(&fresh, clos, &node_bytes, budget) {
                    if let Some(prev) = current.replace(next) {
                        if prev.decls > 0 {
                            let ds = bits_to_vec(&prev.bits, n);
                            shards.push(ShardSpec {
                                id: shards.len() as u32,
                                file: format!("shard-{:04}.ndjson", shards.len()),
                                projected_decls: prev.decls,
                                projected_lines: prev.decls,
                                projected_bytes: prev.bytes,
                                projected_exprs: 0,
                                projected_names: 0,
                                projected_levels: 0,
                                decls: ds,
                            });
                        }
                    }
                    placed = true;
                }
            }
            if placed {
                for (dst, src) in covered.iter_mut().zip(clos.iter()) {
                    *dst |= *src;
                }
            } else {
                let (closure_decls, closure_bytes) = {
                    let mut d = 0u64;
                    let mut b = 0u64;
                    for jj in bits_to_vec(clos, n) {
                        d += 1;
                        b += node_bytes[jj as usize];
                    }
                    (d, b)
                };
                let violated = budget
                    .violated(closure_decls, closure_decls, closure_bytes, 0)
                    .unwrap_or("budget");
                unplaceable.push(Unplaceable {
                    name: names[t].clone(),
                    ordinal: t as u32,
                    reason: format!(
                        "dependency closure alone exceeds budget limit `{}` (needs {} decls, {} declaration-record bytes on index-only basis)",
                        violated, closure_decls, closure_bytes
                    ),
                    closure_decls,
                    closure_lines: closure_decls,
                    closure_bytes,
                    closure_exprs: 0,
                });
            }
        }
        if let Some(prev) = current.take() {
            if prev.decls > 0 {
                let ds = bits_to_vec(&prev.bits, n);
                shards.push(ShardSpec {
                    id: shards.len() as u32,
                    file: format!("shard-{:04}.ndjson", shards.len()),
                    projected_decls: prev.decls,
                    projected_lines: prev.decls,
                    projected_bytes: prev.bytes,
                    projected_exprs: 0,
                    projected_names: 0,
                    projected_levels: 0,
                    decls: ds,
                });
            }
        }
        let stats = index.stats()?;
        let name_ref = &names;
        Ok(finalize_plan(
            PlanSummaryInputs {
                budget: *budget,
                cost_basis: CostBasis::IndexDeclarationRecordsOnly,
                n,
                decl_names: &|d| name_ref[d as usize].clone(),
                source_decls: stats.decls,
                source_lines: stats.lines,
                source_bytes: stats.bytes,
            },
            shards,
            unplaceable,
        ))
    }

    pub fn from_prefix<R: BufRead>(
        mut reader: R,
        budget: &Budget,
    ) -> Result<(ShardPlan, ExportModel), ShardError> {
        let model = ExportModel::parse_prefix(&mut reader)?;
        let plan = model.plan(budget)?;
        Ok((plan, model))
    }

    pub fn split_to(
        &self,
        model: &ExportModel,
        out_dir: &std::path::Path,
    ) -> Result<crate::manifest::SplitResult, ShardError> {
        model.split_to(self, out_dir)
    }

    pub fn to_json(&self) -> String {
        let mut shard_vals = Vec::new();
        for sh in &self.shards {
            shard_vals.push(JVal::Obj(vec![
                ("id".into(), JVal::Int(sh.id as i64)),
                ("file".into(), JVal::Str(sh.file.clone())),
                ("decl_count".into(), JVal::Int(sh.decls.len() as i64)),
                (
                    "decl_ordinals".into(),
                    JVal::Arr(sh.decls.iter().map(|&d| JVal::Int(d as i64)).collect()),
                ),
                (
                    "projected_decls".into(),
                    JVal::Int(sh.projected_decls as i64),
                ),
                (
                    "projected_lines".into(),
                    JVal::Int(sh.projected_lines as i64),
                ),
                (
                    "projected_bytes_upper".into(),
                    JVal::Int(sh.projected_bytes as i64),
                ),
                (
                    "projected_exprs".into(),
                    JVal::Int(sh.projected_exprs as i64),
                ),
                (
                    "projected_names".into(),
                    JVal::Int(sh.projected_names as i64),
                ),
                (
                    "projected_levels".into(),
                    JVal::Int(sh.projected_levels as i64),
                ),
            ]));
        }
        let mut unpl = Vec::new();
        for u in &self.unplaceable {
            unpl.push(JVal::Obj(vec![
                ("name".into(), JVal::Str(u.name.clone())),
                ("ordinal".into(), JVal::Int(u.ordinal as i64)),
                ("reason".into(), JVal::Str(u.reason.clone())),
                ("closure_decls".into(), JVal::Int(u.closure_decls as i64)),
                ("closure_lines".into(), JVal::Int(u.closure_lines as i64)),
                ("closure_bytes".into(), JVal::Int(u.closure_bytes as i64)),
                ("closure_exprs".into(), JVal::Int(u.closure_exprs as i64)),
            ]));
        }
        let root = JVal::Obj(vec![
            (
                "schema".into(),
                JVal::Str("lean-export-shard/plan/v1".into()),
            ),
            ("budget".into(), self.budget.to_json()),
            (
                "cost_basis".into(),
                JVal::Str(self.cost_basis.as_str().into()),
            ),
            ("source_decls".into(), JVal::Int(self.source_decls as i64)),
            ("source_lines".into(), JVal::Int(self.source_lines as i64)),
            ("source_bytes".into(), JVal::Int(self.source_bytes as i64)),
            ("shards".into(), JVal::Arr(shard_vals)),
            (
                "duplication_factor".into(),
                JVal::Float(self.duplication_factor),
            ),
            (
                "total_member_occurrences".into(),
                JVal::Int(self.total_member_occurrences as i64),
            ),
            (
                "unique_decls_covered".into(),
                JVal::Int(self.unique_covered as i64),
            ),
            (
                "duplicated_decl_count".into(),
                JVal::Int(self.duplicated.len() as i64),
            ),
            (
                "duplicated".into(),
                JVal::Arr(
                    self.duplicated
                        .iter()
                        .map(|s| JVal::Str(s.clone()))
                        .collect(),
                ),
            ),
            ("unplaceable".into(), JVal::Arr(unpl)),
            ("rationale".into(), JVal::Str(self.rationale.clone())),
        ]);
        root.to_pretty_string()
    }
}
