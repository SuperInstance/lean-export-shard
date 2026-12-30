//! Machine-readable shard manifest, cross-shard coverage summary and the
//! checker-capacity rationale.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use lean_export_index::sha256::{hex, Sha256};

use crate::error::ShardError;
use crate::json::{self, JVal};
use crate::model::ExportModel;
use crate::plan::{rationale_for, CostBasis, ShardPlan};
use crate::types::{Budget, KindCounts, MetaInfo};

/// Verbatim composition caveat required by the shard audit protocol.
pub const COMPOSITION_CAVEAT: &str = "shards passing individually does NOT prove the whole export passes because composition is not checked; feasibility blocked on unknown shared-base size (single zstd frame; solution declarations last in topological order).";

pub const CON_RON_ACCEPTED_LINES: u64 = 1_071_000_000;
pub const CON_RON_ACCEPTED_DECLS: u64 = 1_598_150;
pub const CON_RON_TOTAL_DECLS: u64 = 2_314_919;
pub const CON_RON_DECLINED_AT_LINES: u64 = 1_285_000_000;
pub const CON_RON_DECLINE_MESSAGE: &str = "declined: arena: expr constructor at capacity";

pub const ARENA_CAVEAT: &str = "con-ron's failure is a per-expression arena/constructor capacity, not merely a per-declaration count; a shard's expr-record budget is only a coarse proxy for arena pressure. Peak simultaneous arena use depends on expression traversal depth and constructor mix, which cannot be derived from declaration counts alone.";

pub const SHARED_BASE_CAVEAT: &str = "shared-base size cannot be measured from prefixes: the export is a single zstd frame and solution declarations sit last in topological order; whether splitting can actually help con-ron is unknown until a full stream or checker-side measurement is available.";

pub const FALLBACK_DELIVERABLE: &str = "capacity report + checker-side ask";

/// Fixed checker-capacity budget-model text (mirrored in verification).
pub(crate) const BUDGET_MODEL: &str = "Budget fields max_decls/max_lines/max_bytes/max_exprs bound emitted shard records (a zero field means unlimited). They are planning proxies, not a guarantee that any checker accepts the shard; max_exprs is an arena-pressure proxy only.";

/// Fixed coverage note (mirrored in verification).
pub(crate) const COVERAGE_NOTE: &str = "Coverage is computed over this bounded prefix only (complete records before any trailing partial record). It is NOT coverage of the full 12.2 GB export; feasibility is unknown.";

/// The exact `limits` vector written into the manifest; used verbatim by both
/// `build` and `verify_shards` so the narrative cannot drift or be falsified.
pub(crate) fn expected_limits() -> Vec<String> {
    vec![
        "mechanics validated on bounded prefixes/synthetic graphs; full-export shard feasibility is unknown".to_string(),
        COMPOSITION_CAVEAT.to_string(),
        SHARED_BASE_CAVEAT.to_string(),
        ARENA_CAVEAT.to_string(),
        "format schema pinned to lean4export 3.1.x; 3.2+ record-shape changes are rejected instead of guessed".to_string(),
        "dependency order assumes every constant reference in each declaration targets an earlier declaration (forward/unresolved references are reported and rejected)".to_string(),
        "shard digests cover emitted canonical bytes; record ids are renumbered densely and differ from source stream ids".to_string(),
        "fallback deliverable if splitting cannot help: capacity report + checker-side ask".to_string(),
    ]
}

fn normalize6(x: f64) -> f64 {
    format!("{:.6}", x).parse::<f64>().unwrap_or(x)
}

fn ratio(num: u64, den: u64) -> f64 {
    if den == 0 {
        normalize6(0.0)
    } else {
        normalize6(num as f64 / den as f64)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmittedShard {
    pub id: u32,
    pub file: String,
    pub sha256: String,
    pub bytes: u64,
    pub lines: u64,
    pub decls: u64,
    pub name_records: u64,
    pub level_records: u64,
    pub expr_records: u64,
    pub kinds: KindCounts,
    pub first_decl: String,
    pub last_decl: String,
    /// Primary names of the declarations in this shard, in source order.
    /// Recorded so coverage/duplication can be recomputed independently.
    pub decl_names: Vec<String>,
}

impl EmittedShard {
    fn to_json(&self) -> JVal {
        JVal::Obj(vec![
            ("id".into(), JVal::Int(self.id as i64)),
            ("file".into(), JVal::Str(self.file.clone())),
            ("sha256".into(), JVal::Str(self.sha256.clone())),
            ("bytes".into(), JVal::Int(self.bytes as i64)),
            ("lines".into(), JVal::Int(self.lines as i64)),
            ("decls".into(), JVal::Int(self.decls as i64)),
            ("name_records".into(), JVal::Int(self.name_records as i64)),
            ("level_records".into(), JVal::Int(self.level_records as i64)),
            ("expr_records".into(), JVal::Int(self.expr_records as i64)),
            ("kinds".into(), self.kinds.to_json()),
            ("first_decl".into(), JVal::Str(self.first_decl.clone())),
            ("last_decl".into(), JVal::Str(self.last_decl.clone())),
            (
                "decl_names".into(),
                JVal::Arr(
                    self.decl_names
                        .iter()
                        .map(|s| JVal::Str(s.clone()))
                        .collect(),
                ),
            ),
        ])
    }

    fn from_json(v: &JVal) -> Result<EmittedShard, ShardError> {
        Ok(EmittedShard {
            id: need_u64(v, "id")? as u32,
            file: need_str(v, "file")?,
            sha256: need_str(v, "sha256")?,
            bytes: need_u64(v, "bytes")?,
            lines: need_u64(v, "lines")?,
            decls: need_u64(v, "decls")?,
            name_records: need_u64(v, "name_records")?,
            level_records: need_u64(v, "level_records")?,
            expr_records: need_u64(v, "expr_records")?,
            kinds: KindCounts::from_json(need(v, "kinds")?)
                .map_err(ShardError::MalformedManifest)?,
            first_decl: need_str(v, "first_decl")?,
            last_decl: need_str(v, "last_decl")?,
            decl_names: need_str_vec(v, "decl_names")?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceSummary {
    pub sha256: String,
    pub bytes: u64,
    pub complete_bytes: u64,
    pub trailing_partial_bytes: u64,
    pub complete_input: bool,
    pub lines: u64,
    pub decls: u64,
    pub kinds: KindCounts,
    pub name_records: u64,
    pub level_records: u64,
    pub expr_records: u64,
    pub meta: MetaInfo,
}

impl SourceSummary {
    fn to_json(&self) -> JVal {
        JVal::Obj(vec![
            ("sha256".into(), JVal::Str(self.sha256.clone())),
            ("bytes".into(), JVal::Int(self.bytes as i64)),
            (
                "complete_bytes".into(),
                JVal::Int(self.complete_bytes as i64),
            ),
            (
                "trailing_partial_bytes".into(),
                JVal::Int(self.trailing_partial_bytes as i64),
            ),
            ("complete_input".into(), JVal::Bool(self.complete_input)),
            ("lines".into(), JVal::Int(self.lines as i64)),
            ("decls".into(), JVal::Int(self.decls as i64)),
            ("kinds".into(), self.kinds.to_json()),
            ("name_records".into(), JVal::Int(self.name_records as i64)),
            ("level_records".into(), JVal::Int(self.level_records as i64)),
            ("expr_records".into(), JVal::Int(self.expr_records as i64)),
            ("meta".into(), self.meta.to_json()),
        ])
    }

    fn from_json(v: &JVal) -> Result<SourceSummary, ShardError> {
        Ok(SourceSummary {
            sha256: need_str(v, "sha256")?,
            bytes: need_u64(v, "bytes")?,
            complete_bytes: need_u64(v, "complete_bytes")?,
            trailing_partial_bytes: need_u64(v, "trailing_partial_bytes")?,
            complete_input: need_bool(v, "complete_input")?,
            lines: need_u64(v, "lines")?,
            decls: need_u64(v, "decls")?,
            kinds: KindCounts::from_json(need(v, "kinds")?)
                .map_err(ShardError::MalformedManifest)?,
            name_records: need_u64(v, "name_records")?,
            level_records: need_u64(v, "level_records")?,
            expr_records: need_u64(v, "expr_records")?,
            meta: MetaInfo::from_json(need(v, "meta")?).map_err(ShardError::MalformedManifest)?,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlanSummary {
    pub shards: u64,
    pub cost_basis: String,
    pub duplication_factor: f64,
    pub total_member_occurrences: u64,
    pub unique_decls_covered: u64,
    pub duplicated_decl_count: u64,
    pub unplaceable_decl_count: u64,
    pub unplaceable_names: Vec<String>,
    pub budget: Budget,
    pub rationale: String,
}

impl PlanSummary {
    fn to_json(&self) -> JVal {
        JVal::Obj(vec![
            ("shards".into(), JVal::Int(self.shards as i64)),
            ("cost_basis".into(), JVal::Str(self.cost_basis.clone())),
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
                JVal::Int(self.unique_decls_covered as i64),
            ),
            (
                "duplicated_decl_count".into(),
                JVal::Int(self.duplicated_decl_count as i64),
            ),
            (
                "unplaceable_decl_count".into(),
                JVal::Int(self.unplaceable_decl_count as i64),
            ),
            (
                "unplaceable_names".into(),
                JVal::Arr(
                    self.unplaceable_names
                        .iter()
                        .map(|s| JVal::Str(s.clone()))
                        .collect(),
                ),
            ),
            ("budget".into(), self.budget.to_json()),
            ("rationale".into(), JVal::Str(self.rationale.clone())),
        ])
    }

    fn from_json(v: &JVal) -> Result<PlanSummary, ShardError> {
        Ok(PlanSummary {
            shards: need_u64(v, "shards")?,
            cost_basis: need_str(v, "cost_basis")?,
            duplication_factor: normalize6(need_f64(v, "duplication_factor")?),
            total_member_occurrences: need_u64(v, "total_member_occurrences")?,
            unique_decls_covered: need_u64(v, "unique_decls_covered")?,
            duplicated_decl_count: need_u64(v, "duplicated_decl_count")?,
            unplaceable_decl_count: need_u64(v, "unplaceable_decl_count")?,
            unplaceable_names: need_str_vec(v, "unplaceable_names")?,
            budget: Budget::from_json(need(v, "budget")?).map_err(ShardError::MalformedManifest)?,
            rationale: need_str(v, "rationale")?,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CoverageSummary {
    pub scope: String,
    pub source_decls: u64,
    pub covered_unique_decls: u64,
    pub decl_coverage_fraction: f64,
    pub source_lines: u64,
    pub source_bytes: u64,
    pub total_shard_decls: u64,
    pub total_shard_lines: u64,
    pub total_shard_bytes: u64,
    pub duplication_factor: f64,
    pub unplaceable_names: Vec<String>,
    pub note: String,
}

impl CoverageSummary {
    fn to_json(&self) -> JVal {
        JVal::Obj(vec![
            ("scope".into(), JVal::Str(self.scope.clone())),
            ("source_decls".into(), JVal::Int(self.source_decls as i64)),
            (
                "covered_unique_decls".into(),
                JVal::Int(self.covered_unique_decls as i64),
            ),
            (
                "decl_coverage_fraction".into(),
                JVal::Float(self.decl_coverage_fraction),
            ),
            ("source_lines".into(), JVal::Int(self.source_lines as i64)),
            ("source_bytes".into(), JVal::Int(self.source_bytes as i64)),
            (
                "total_shard_decls".into(),
                JVal::Int(self.total_shard_decls as i64),
            ),
            (
                "total_shard_lines".into(),
                JVal::Int(self.total_shard_lines as i64),
            ),
            (
                "total_shard_bytes".into(),
                JVal::Int(self.total_shard_bytes as i64),
            ),
            (
                "duplication_factor".into(),
                JVal::Float(self.duplication_factor),
            ),
            (
                "unplaceable_names".into(),
                JVal::Arr(
                    self.unplaceable_names
                        .iter()
                        .map(|s| JVal::Str(s.clone()))
                        .collect(),
                ),
            ),
            ("note".into(), JVal::Str(self.note.clone())),
        ])
    }

    fn from_json(v: &JVal) -> Result<CoverageSummary, ShardError> {
        Ok(CoverageSummary {
            scope: need_str(v, "scope")?,
            source_decls: need_u64(v, "source_decls")?,
            covered_unique_decls: need_u64(v, "covered_unique_decls")?,
            decl_coverage_fraction: normalize6(need_f64(v, "decl_coverage_fraction")?),
            source_lines: need_u64(v, "source_lines")?,
            source_bytes: need_u64(v, "source_bytes")?,
            total_shard_decls: need_u64(v, "total_shard_decls")?,
            total_shard_lines: need_u64(v, "total_shard_lines")?,
            total_shard_bytes: need_u64(v, "total_shard_bytes")?,
            duplication_factor: normalize6(need_f64(v, "duplication_factor")?),
            unplaceable_names: need_str_vec(v, "unplaceable_names")?,
            note: need_str(v, "note")?,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CapacitySummary {
    pub tool: String,
    pub accepted_lines: u64,
    pub accepted_decls: u64,
    pub total_decls: u64,
    pub accepted_decl_fraction: f64,
    pub declined_at_lines: u64,
    pub decline_message: String,
    pub budget_model: String,
    pub arena_caveat: String,
    pub shared_base_caveat: String,
    pub fallback_deliverable: String,
}

impl CapacitySummary {
    fn to_json(&self) -> JVal {
        JVal::Obj(vec![
            ("tool".into(), JVal::Str(self.tool.clone())),
            (
                "accepted_lines".into(),
                JVal::Int(self.accepted_lines as i64),
            ),
            (
                "accepted_decls".into(),
                JVal::Int(self.accepted_decls as i64),
            ),
            ("total_decls".into(), JVal::Int(self.total_decls as i64)),
            (
                "accepted_decl_fraction".into(),
                JVal::Float(self.accepted_decl_fraction),
            ),
            (
                "declined_at_lines".into(),
                JVal::Int(self.declined_at_lines as i64),
            ),
            (
                "decline_message".into(),
                JVal::Str(self.decline_message.clone()),
            ),
            ("budget_model".into(), JVal::Str(self.budget_model.clone())),
            ("arena_caveat".into(), JVal::Str(self.arena_caveat.clone())),
            (
                "shared_base_caveat".into(),
                JVal::Str(self.shared_base_caveat.clone()),
            ),
            (
                "fallback_deliverable".into(),
                JVal::Str(self.fallback_deliverable.clone()),
            ),
        ])
    }

    fn from_json(v: &JVal) -> Result<CapacitySummary, ShardError> {
        Ok(CapacitySummary {
            tool: need_str(v, "tool")?,
            accepted_lines: need_u64(v, "accepted_lines")?,
            accepted_decls: need_u64(v, "accepted_decls")?,
            total_decls: need_u64(v, "total_decls")?,
            accepted_decl_fraction: normalize6(need_f64(v, "accepted_decl_fraction")?),
            declined_at_lines: need_u64(v, "declined_at_lines")?,
            decline_message: need_str(v, "decline_message")?,
            budget_model: need_str(v, "budget_model")?,
            arena_caveat: need_str(v, "arena_caveat")?,
            shared_base_caveat: need_str(v, "shared_base_caveat")?,
            fallback_deliverable: need_str(v, "fallback_deliverable")?,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ShardManifest {
    pub schema: String,
    pub tool_name: String,
    pub tool_version: String,
    pub source: SourceSummary,
    pub budget: Budget,
    pub plan: PlanSummary,
    pub shards: Vec<EmittedShard>,
    pub coverage: CoverageSummary,
    pub composition_caveat: String,
    pub checker_capacity: CapacitySummary,
    pub limits: Vec<String>,
}

impl ShardManifest {
    pub fn build(
        model: &ExportModel,
        plan: &ShardPlan,
        shards: Vec<EmittedShard>,
    ) -> Result<ShardManifest, ShardError> {
        let st = &model.stats;
        let source = SourceSummary {
            sha256: st.sha256.clone(),
            bytes: st.source_bytes,
            complete_bytes: st.complete_bytes,
            trailing_partial_bytes: st.trailing_partial_bytes,
            complete_input: st.complete_input,
            lines: st.lines,
            decls: st.decls,
            kinds: st.kinds,
            name_records: st.name_records,
            level_records: st.level_records,
            expr_records: st.expr_records,
            meta: model.meta.clone(),
        };
        let unplaceable_names: Vec<String> =
            plan.unplaceable.iter().map(|u| u.name.clone()).collect();
        let plan_summary = PlanSummary {
            shards: plan.shards.len() as u64,
            cost_basis: plan.cost_basis.as_str().to_string(),
            duplication_factor: normalize6(plan.duplication_factor),
            total_member_occurrences: plan.total_member_occurrences,
            unique_decls_covered: plan.unique_covered,
            duplicated_decl_count: plan.duplicated.len() as u64,
            unplaceable_decl_count: plan.unplaceable.len() as u64,
            unplaceable_names: unplaceable_names.clone(),
            budget: plan.budget,
            rationale: plan.rationale.clone(),
        };
        let total_shard_decls: u64 = shards.iter().map(|s| s.decls).sum();
        let total_shard_lines: u64 = shards.iter().map(|s| s.lines).sum();
        let total_shard_bytes: u64 = shards.iter().map(|s| s.bytes).sum();
        let coverage = CoverageSummary {
            scope: "bounded_prefix_only".to_string(),
            source_decls: st.decls,
            covered_unique_decls: plan.unique_covered,
            decl_coverage_fraction: ratio(plan.unique_covered, st.decls),
            source_lines: st.lines,
            source_bytes: st.source_bytes,
            total_shard_decls,
            total_shard_lines,
            total_shard_bytes,
            duplication_factor: normalize6(plan.duplication_factor),
            unplaceable_names: unplaceable_names.clone(),
            note: COVERAGE_NOTE.to_string(),
        };
        let capacity = CapacitySummary {
            tool: "con-ron".to_string(),
            accepted_lines: CON_RON_ACCEPTED_LINES,
            accepted_decls: CON_RON_ACCEPTED_DECLS,
            total_decls: CON_RON_TOTAL_DECLS,
            accepted_decl_fraction: ratio(CON_RON_ACCEPTED_DECLS, CON_RON_TOTAL_DECLS),
            declined_at_lines: CON_RON_DECLINED_AT_LINES,
            decline_message: CON_RON_DECLINE_MESSAGE.to_string(),
            budget_model: BUDGET_MODEL.to_string(),
            arena_caveat: ARENA_CAVEAT.to_string(),
            shared_base_caveat: SHARED_BASE_CAVEAT.to_string(),
            fallback_deliverable: FALLBACK_DELIVERABLE.to_string(),
        };
        let limits = expected_limits();
        Ok(ShardManifest {
            schema: "lean-export-shard/manifest/v1".to_string(),
            tool_name: "lean-export-shard".to_string(),
            tool_version: env!("CARGO_PKG_VERSION").to_string(),
            source,
            budget: plan.budget,
            plan: plan_summary,
            shards,
            coverage,
            composition_caveat: COMPOSITION_CAVEAT.to_string(),
            checker_capacity: capacity,
            limits,
        })
    }

    pub fn to_json(&self) -> String {
        let root = JVal::Obj(vec![
            ("schema".into(), JVal::Str(self.schema.clone())),
            (
                "tool".into(),
                JVal::Obj(vec![
                    ("name".into(), JVal::Str(self.tool_name.clone())),
                    ("version".into(), JVal::Str(self.tool_version.clone())),
                ]),
            ),
            ("source".into(), self.source.to_json()),
            ("budget".into(), self.budget.to_json()),
            ("plan".into(), self.plan.to_json()),
            (
                "shards".into(),
                JVal::Arr(self.shards.iter().map(|s| s.to_json()).collect()),
            ),
            ("coverage".into(), self.coverage.to_json()),
            (
                "composition_caveat".into(),
                JVal::Str(self.composition_caveat.clone()),
            ),
            ("checker_capacity".into(), self.checker_capacity.to_json()),
            (
                "limits".into(),
                JVal::Arr(self.limits.iter().map(|s| JVal::Str(s.clone())).collect()),
            ),
        ]);
        root.to_pretty_string()
    }

    pub fn from_json(text: &str) -> Result<ShardManifest, ShardError> {
        let root = json::parse(text.as_bytes())
            .map_err(|e| ShardError::MalformedManifest(format!("JSON parse error: {e}")))?;
        let schema = need_str(&root, "schema")?;
        if schema != "lean-export-shard/manifest/v1" {
            return Err(ShardError::MalformedManifest(format!(
                "unsupported manifest schema {schema:?}"
            )));
        }
        let tool = need(&root, "tool")?;
        let shards_arr = need(&root, "shards")?
            .as_array()
            .ok_or_else(|| ShardError::MalformedManifest("shards is not an array".into()))?;
        let mut shards = Vec::with_capacity(shards_arr.len());
        for s in shards_arr {
            shards.push(EmittedShard::from_json(s)?);
        }
        Ok(ShardManifest {
            schema,
            tool_name: need_str(tool, "name")?,
            tool_version: need_str(tool, "version")?,
            source: SourceSummary::from_json(need(&root, "source")?)?,
            budget: Budget::from_json(need(&root, "budget")?)
                .map_err(ShardError::MalformedManifest)?,
            plan: PlanSummary::from_json(need(&root, "plan")?)?,
            shards,
            coverage: CoverageSummary::from_json(need(&root, "coverage")?)?,
            composition_caveat: need_str(&root, "composition_caveat")?,
            checker_capacity: CapacitySummary::from_json(need(&root, "checker_capacity")?)?,
            limits: need_str_vec(&root, "limits")?,
        })
    }

    /// Verify that shard files next to the manifest match the recorded metadata
    /// and that the manifest's summary fields are consistent with the shard
    /// contents. This is stronger than a checksum-only check: per-shard
    /// counts/kinds/declaration names and cross-shard coverage/duplication are
    /// recomputed from the shard files, and the composition caveat is checked
    /// verbatim so it cannot be silently falsified.
    ///
    /// Trust boundary (honest, no cryptographic claim): the source summary
    /// (source decls/lines/bytes/sha256) is recorded provenance that cannot be
    /// re-derived from shards alone, and is checked only for internal
    /// consistency with the coverage fields; the checker-capacity numbers are
    /// checked against the published constants. This is NOT a signature or an
    /// attestation of the shards' contents.
    pub fn verify_shards(&self, dir: &Path) -> Vec<String> {
        let mut problems = Vec::new();

        // Composition caveat must be the verbatim required text.
        if self.composition_caveat != COMPOSITION_CAVEAT {
            problems.push(format!(
                "composition_caveat was altered (expected the verbatim caveat, got {:?})",
                self.composition_caveat
            ));
        }
        if self.limits != expected_limits() {
            problems
                .push("limits entries were altered (expected the verbatim limits vector)".into());
        }

        // Checker-capacity provenance must equal the published con-ron facts.
        {
            let c = &self.checker_capacity;
            if c.tool != "con-ron" {
                problems.push("checker_capacity.tool was altered".into());
            }
            if c.accepted_lines != CON_RON_ACCEPTED_LINES {
                problems.push("checker_capacity.accepted_lines was altered".into());
            }
            if c.accepted_decls != CON_RON_ACCEPTED_DECLS {
                problems.push("checker_capacity.accepted_decls was altered".into());
            }
            if c.total_decls != CON_RON_TOTAL_DECLS {
                problems.push("checker_capacity.total_decls was altered".into());
            }
            if c.declined_at_lines != CON_RON_DECLINED_AT_LINES {
                problems.push("checker_capacity.declined_at_lines was altered".into());
            }
            if c.decline_message != CON_RON_DECLINE_MESSAGE {
                problems.push("checker_capacity.decline_message was altered".into());
            }
            if c.budget_model != BUDGET_MODEL {
                problems.push("checker_capacity.budget_model was altered".into());
            }
            if c.arena_caveat != ARENA_CAVEAT {
                problems.push("checker_capacity.arena_caveat was altered".into());
            }
            if c.shared_base_caveat != SHARED_BASE_CAVEAT {
                problems.push("checker_capacity.shared_base_caveat was altered".into());
            }
            if c.fallback_deliverable != FALLBACK_DELIVERABLE {
                problems.push("checker_capacity.fallback_deliverable was altered".into());
            }
            let expected_fraction = ratio(CON_RON_ACCEPTED_DECLS, CON_RON_TOTAL_DECLS);
            if (c.accepted_decl_fraction - expected_fraction).abs() > 1e-6 {
                problems.push("checker_capacity.accepted_decl_fraction was altered".into());
            }
        }

        // Budget recorded in the plan summary must equal the top-level budget.
        if self.plan.budget != self.budget {
            problems.push("plan.budget does not match the top-level budget".into());
        }

        // plan.shards must equal the number of shard entries.
        if self.plan.shards != self.shards.len() as u64 {
            problems.push(format!(
                "plan.shards {} does not match shards array length {}",
                self.plan.shards,
                self.shards.len()
            ));
        }

        // Narrative/metadata fields are bound by recomputation, not trust.
        if self.coverage.note != COVERAGE_NOTE {
            problems.push("coverage.note was altered".into());
        }
        let cost_basis = match self.plan.cost_basis.as_str() {
            "exact_prefix_stream" => Some(CostBasis::ExactPrefixStream),
            "index_declaration_records_only" => Some(CostBasis::IndexDeclarationRecordsOnly),
            other => {
                problems.push(format!("plan.cost_basis is unknown: {other:?}"));
                None
            }
        };
        if let Some(cb) = cost_basis {
            if self.plan.rationale != rationale_for(&self.plan.budget, cb) {
                problems.push("plan.rationale was altered".into());
            }
        }
        // Unplaceable metadata must be internally consistent.
        if self.plan.unplaceable_decl_count != self.plan.unplaceable_names.len() as u64 {
            problems.push(format!(
                "plan.unplaceable_decl_count {} != len(unplaceable_names) {}",
                self.plan.unplaceable_decl_count,
                self.plan.unplaceable_names.len()
            ));
        }
        if self.plan.unplaceable_names != self.coverage.unplaceable_names {
            problems.push("plan.unplaceable_names != coverage.unplaceable_names".into());
        }
        if self.plan.unique_decls_covered + self.plan.unplaceable_decl_count != self.source.decls {
            problems.push(format!(
                "unique_decls_covered {} + unplaceable_decl_count {} != source.decls {}",
                self.plan.unique_decls_covered, self.plan.unplaceable_decl_count, self.source.decls
            ));
        }

        // Per-shard metadata recomputed from the actual shard contents.
        let mut total_decls = 0u64;
        let mut total_lines = 0u64;
        let mut total_bytes = 0u64;
        let mut member_occurrences = 0u64;
        let mut decl_counts: HashMap<String, u64> = HashMap::new();
        for (i, sh) in self.shards.iter().enumerate() {
            // Shard ids/files must match their position (order is significant).
            if sh.id != i as u32 {
                problems.push(format!(
                    "{}: shard id {} does not match its position {i}",
                    sh.file, sh.id
                ));
            }
            let expected_file = format!("shard-{i:04}.ndjson");
            if sh.file != expected_file {
                problems.push(format!(
                    "{}: shard file name does not match its position (expected {expected_file})",
                    sh.file
                ));
            }
            let p = dir.join(&sh.file);
            let bytes = match std::fs::read(&p) {
                Ok(b) => b,
                Err(e) => {
                    problems.push(format!("{}: cannot read shard: {e}", sh.file));
                    continue;
                }
            };
            let mut h = Sha256::new();
            h.update(&bytes);
            let got = hex(&h.finalize());
            if got != sh.sha256 {
                problems.push(format!(
                    "{}: sha256 mismatch (manifest {}, file {})",
                    sh.file, sh.sha256, got
                ));
            }
            if bytes.len() as u64 != sh.bytes {
                problems.push(format!(
                    "{}: byte size mismatch (manifest {}, file {})",
                    sh.file,
                    sh.bytes,
                    bytes.len()
                ));
            }
            match crate::validate::validate_report(bytes.as_slice()) {
                Ok(check) => {
                    if check.decls != sh.decls {
                        problems.push(format!(
                            "{}: decls mismatch (manifest {}, actual {})",
                            sh.file, sh.decls, check.decls
                        ));
                    }
                    if check.lines != sh.lines {
                        problems.push(format!(
                            "{}: lines mismatch (manifest {}, actual {})",
                            sh.file, sh.lines, check.lines
                        ));
                    }
                    if check.bytes != sh.bytes {
                        problems.push(format!(
                            "{}: bytes mismatch on re-scan (manifest {}, actual {})",
                            sh.file, sh.bytes, check.bytes
                        ));
                    }
                    if check.names != sh.name_records {
                        problems.push(format!(
                            "{}: name_records mismatch (manifest {}, actual {})",
                            sh.file, sh.name_records, check.names
                        ));
                    }
                    if check.levels != sh.level_records {
                        problems.push(format!(
                            "{}: level_records mismatch (manifest {}, actual {})",
                            sh.file, sh.level_records, check.levels
                        ));
                    }
                    if check.exprs != sh.expr_records {
                        problems.push(format!(
                            "{}: expr_records mismatch (manifest {}, actual {})",
                            sh.file, sh.expr_records, check.exprs
                        ));
                    }
                    if check.kinds != sh.kinds {
                        problems.push(format!("{}: kinds mismatch", sh.file));
                    }
                    if !check.valid {
                        problems.push(format!(
                            "{}: shard failed re-validation ({} violation(s))",
                            sh.file,
                            check.violations.len()
                        ));
                    }
                    if check.decl_names.first().map(String::as_str) != Some(sh.first_decl.as_str())
                    {
                        problems.push(format!(
                            "{}: first_decl mismatch (manifest {:?}, actual {:?})",
                            sh.file,
                            sh.first_decl,
                            check.decl_names.first()
                        ));
                    }
                    if check.decl_names.last().map(String::as_str) != Some(sh.last_decl.as_str()) {
                        problems.push(format!(
                            "{}: last_decl mismatch (manifest {:?}, actual {:?})",
                            sh.file,
                            sh.last_decl,
                            check.decl_names.last()
                        ));
                    }
                    if check.decl_names != sh.decl_names {
                        problems.push(format!("{}: decl_names mismatch", sh.file));
                    }
                    total_decls += check.decls;
                    total_lines += check.lines;
                    total_bytes += check.bytes;
                    member_occurrences += check.decls;
                    for name in &check.decl_names {
                        *decl_counts.entry(name.clone()).or_insert(0) += 1;
                    }
                }
                Err(e) => problems.push(format!("{}: cannot re-scan shard: {e}", sh.file)),
            }
        }

        // Reject unlisted shard-*.ndjson files in the directory (a swapped-in
        // extra shard would otherwise be invisible).
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if name.starts_with("shard-")
                    && name.ends_with(".ndjson")
                    && !self.shards.iter().any(|s| s.file == name)
                {
                    problems.push(format!("extra unlisted shard file in directory: {name}"));
                }
            }
        }

        // Cross-shard summary recomputed from the shard contents.
        if self.coverage.total_shard_decls != total_decls {
            problems.push(format!(
                "coverage.total_shard_decls {} != recomputed {}",
                self.coverage.total_shard_decls, total_decls
            ));
        }
        if self.coverage.total_shard_lines != total_lines {
            problems.push(format!(
                "coverage.total_shard_lines {} != recomputed {}",
                self.coverage.total_shard_lines, total_lines
            ));
        }
        if self.coverage.total_shard_bytes != total_bytes {
            problems.push(format!(
                "coverage.total_shard_bytes {} != recomputed {}",
                self.coverage.total_shard_bytes, total_bytes
            ));
        }
        let unique = decl_counts.len() as u64;
        let duplicated = decl_counts.iter().filter(|(_, &c)| c > 1).count() as u64;
        if self.coverage.covered_unique_decls != unique {
            problems.push(format!(
                "coverage.covered_unique_decls {} != recomputed {}",
                self.coverage.covered_unique_decls, unique
            ));
        }
        if self.plan.unique_decls_covered != unique {
            problems.push(format!(
                "plan.unique_decls_covered {} != recomputed {}",
                self.plan.unique_decls_covered, unique
            ));
        }
        if self.plan.total_member_occurrences != member_occurrences {
            problems.push(format!(
                "plan.total_member_occurrences {} != recomputed {}",
                self.plan.total_member_occurrences, member_occurrences
            ));
        }
        let dup_factor = ratio(member_occurrences, unique);
        if (self.plan.duplication_factor - dup_factor).abs() > 1e-9 {
            problems.push(format!(
                "plan.duplication_factor {} != recomputed {}",
                self.plan.duplication_factor, dup_factor
            ));
        }
        if (self.coverage.duplication_factor - dup_factor).abs() > 1e-9 {
            problems.push(format!(
                "coverage.duplication_factor {} != recomputed {}",
                self.coverage.duplication_factor, dup_factor
            ));
        }
        if self.plan.duplicated_decl_count != duplicated {
            problems.push(format!(
                "plan.duplicated_decl_count {} != recomputed {}",
                self.plan.duplicated_decl_count, duplicated
            ));
        }
        if self.coverage.scope != "bounded_prefix_only" {
            problems.push("coverage.scope was altered".into());
        }
        if self.coverage.source_decls != self.source.decls {
            problems.push("coverage.source_decls does not match source.decls".into());
        }
        if self.coverage.source_lines != self.source.lines {
            problems.push("coverage.source_lines does not match source.lines".into());
        }
        if self.coverage.source_bytes != self.source.bytes {
            problems.push("coverage.source_bytes does not match source.bytes".into());
        }
        let decl_cov = ratio(unique, self.source.decls);
        if (self.coverage.decl_coverage_fraction - decl_cov).abs() > 1e-9 {
            problems.push(format!(
                "coverage.decl_coverage_fraction {} != recomputed {}",
                self.coverage.decl_coverage_fraction, decl_cov
            ));
        }

        // Every emitted shard must satisfy the recorded budget.
        for sh in &self.shards {
            if let Some(field) = self
                .budget
                .violated(sh.decls, sh.lines, sh.bytes, sh.expr_records)
            {
                problems.push(format!(
                    "{}: recorded budget is violated ({field}): decls={} lines={} bytes={} exprs={}",
                    sh.file, sh.decls, sh.lines, sh.bytes, sh.expr_records
                ));
            }
        }

        problems
    }
}

#[derive(Debug, Clone)]
pub struct SplitResult {
    pub out_dir: PathBuf,
    pub shards: Vec<EmittedShard>,
    pub manifest: ShardManifest,
    pub manifest_path: PathBuf,
}

fn need<'a>(v: &'a JVal, key: &str) -> Result<&'a JVal, ShardError> {
    v.get(key)
        .ok_or_else(|| ShardError::MalformedManifest(format!("missing field `{key}`")))
}

fn need_str(v: &JVal, key: &str) -> Result<String, ShardError> {
    need(v, key)?
        .as_str()
        .map(|s| s.to_string())
        .ok_or_else(|| ShardError::MalformedManifest(format!("field `{key}` is not a string")))
}

fn need_u64(v: &JVal, key: &str) -> Result<u64, ShardError> {
    need(v, key)?.as_u64().ok_or_else(|| {
        ShardError::MalformedManifest(format!("field `{key}` is not a non-negative integer"))
    })
}

fn need_f64(v: &JVal, key: &str) -> Result<f64, ShardError> {
    need(v, key)?
        .as_f64()
        .ok_or_else(|| ShardError::MalformedManifest(format!("field `{key}` is not a number")))
}

fn need_bool(v: &JVal, key: &str) -> Result<bool, ShardError> {
    need(v, key)?
        .as_bool()
        .ok_or_else(|| ShardError::MalformedManifest(format!("field `{key}` is not a bool")))
}

fn need_str_vec(v: &JVal, key: &str) -> Result<Vec<String>, ShardError> {
    let arr = need(v, key)?
        .as_array()
        .ok_or_else(|| ShardError::MalformedManifest(format!("field `{key}` is not an array")))?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        out.push(item.as_str().map(|s| s.to_string()).ok_or_else(|| {
            ShardError::MalformedManifest(format!("field `{key}` has a non-string entry"))
        })?);
    }
    Ok(out)
}
