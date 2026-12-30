//! Deterministic shard rewriting: filter the source stream to a shard's
//! declaration set plus required primitive records, renumber ids densely in
//! first-use order, and emit a standalone lean4export NDJSON stream.

use std::fs;
use std::path::Path;

use lean_export_index::sha256::{hex, Sha256};

use crate::error::ShardError;
use crate::json::JVal;
use crate::manifest::{EmittedShard, ShardManifest, SplitResult};
use crate::model::ExportModel;
use crate::plan::{ShardPlan, ShardSpec};
use crate::types::{Coverage, DeclKind, KindCounts};

const EXPR_UNMAPPED: u32 = u32::MAX;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ItemKind {
    Name,
    Level,
    Expr,
    Decl,
}

struct Item {
    line: u64,
    kind: ItemKind,
    id: u32,
}

fn map_old(map: &[u32], old: u64, zero_sentinel: bool, what: &str) -> Result<u32, ShardError> {
    if zero_sentinel && old == 0 {
        return Ok(0);
    }
    if old == 0 && !zero_sentinel {
        // Expr id 0 is a real expression; this branch is only reached for
        // expr maps where 0 does not mean a sentinel.
    }
    let idx = old as usize;
    if idx >= map.len() {
        return Err(ShardError::InvalidSource(format!(
            "cannot remap {what} old id {old}: out of range"
        )));
    }
    let v = map[idx];
    let unmapped = if zero_sentinel { 0 } else { EXPR_UNMAPPED };
    if v == unmapped {
        return Err(ShardError::InvalidSource(format!(
            "cannot remap {what} old id {old}: referenced record was not included in the shard closure"
        )));
    }
    Ok(v)
}

fn remap_name_val(v: &mut JVal, map: &[u32], what: &str) -> Result<(), ShardError> {
    let old = v.as_u64().ok_or_else(|| {
        ShardError::InvalidSource(format!("{what}: expected non-negative integer name id"))
    })?;
    let new = map_old(map, old, true, "name")?;
    *v = JVal::Int(new as i64);
    Ok(())
}

fn remap_name_field(obj: &mut JVal, key: &str, map: &[u32], what: &str) -> Result<(), ShardError> {
    let field = obj
        .get_mut(key)
        .ok_or_else(|| ShardError::InvalidSource(format!("{what}: missing field `{key}`")))?;
    remap_name_val(field, map, what)
}

fn remap_name_array(obj: &mut JVal, key: &str, map: &[u32], what: &str) -> Result<(), ShardError> {
    let field = obj
        .get_mut(key)
        .ok_or_else(|| ShardError::InvalidSource(format!("{what}: missing field `{key}`")))?;
    let arr = field.as_array_mut().ok_or_else(|| {
        ShardError::InvalidSource(format!("{what}: field `{key}` is not an array"))
    })?;
    for item in arr.iter_mut() {
        remap_name_val(item, map, what)?;
    }
    Ok(())
}

fn remap_level_val(v: &mut JVal, map: &[u32], what: &str) -> Result<(), ShardError> {
    let old = v.as_u64().ok_or_else(|| {
        ShardError::InvalidSource(format!("{what}: expected non-negative integer level id"))
    })?;
    let new = map_old(map, old, true, "level")?;
    *v = JVal::Int(new as i64);
    Ok(())
}

fn remap_level_field(obj: &mut JVal, key: &str, map: &[u32], what: &str) -> Result<(), ShardError> {
    let field = obj
        .get_mut(key)
        .ok_or_else(|| ShardError::InvalidSource(format!("{what}: missing field `{key}`")))?;
    if let Some(arr) = field.as_array_mut() {
        for item in arr.iter_mut() {
            remap_level_val(item, map, what)?;
        }
        Ok(())
    } else {
        remap_level_val(field, map, what)
    }
}

fn remap_level_array(obj: &mut JVal, key: &str, map: &[u32], what: &str) -> Result<(), ShardError> {
    let field = obj
        .get_mut(key)
        .ok_or_else(|| ShardError::InvalidSource(format!("{what}: missing field `{key}`")))?;
    let arr = field.as_array_mut().ok_or_else(|| {
        ShardError::InvalidSource(format!("{what}: field `{key}` is not an array"))
    })?;
    for item in arr.iter_mut() {
        remap_level_val(item, map, what)?;
    }
    Ok(())
}

fn remap_expr_val(v: &mut JVal, map: &[u32], what: &str) -> Result<(), ShardError> {
    let old = v.as_u64().ok_or_else(|| {
        ShardError::InvalidSource(format!("{what}: expected non-negative integer expr id"))
    })?;
    let new = map_old(map, old, false, "expr")?;
    *v = JVal::Int(new as i64);
    Ok(())
}

fn remap_expr_field(obj: &mut JVal, key: &str, map: &[u32], what: &str) -> Result<(), ShardError> {
    let field = obj
        .get_mut(key)
        .ok_or_else(|| ShardError::InvalidSource(format!("{what}: missing field `{key}`")))?;
    remap_expr_val(field, map, what)
}

fn rewrite_name(rec: &mut JVal, new_id: u32, map_name: &[u32]) -> Result<(), ShardError> {
    rec.set_field("in", JVal::Int(new_id as i64));
    let has_str = rec.get("str").is_some();
    let inner = if has_str {
        rec.get_mut("str")
    } else {
        rec.get_mut("num")
    };
    if let Some(inner) = inner {
        let pre = inner
            .get_mut("pre")
            .ok_or_else(|| ShardError::InvalidSource("name record missing pre".into()))?;
        remap_name_val(pre, map_name, "name.pre")?;
    } else {
        return Err(ShardError::InvalidSource(
            "name record has neither str nor num".into(),
        ));
    }
    Ok(())
}

fn rewrite_level(
    rec: &mut JVal,
    new_id: u32,
    map_name: &[u32],
    map_level: &[u32],
) -> Result<(), ShardError> {
    rec.set_field("il", JVal::Int(new_id as i64));
    if rec.get("succ").is_some() {
        remap_level_field(rec, "succ", map_level, "level.succ")?;
    } else if rec.get("max").is_some() {
        remap_level_array(rec, "max", map_level, "level.max")?;
    } else if rec.get("imax").is_some() {
        remap_level_array(rec, "imax", map_level, "level.imax")?;
    } else if rec.get("param").is_some() {
        remap_name_field(rec, "param", map_name, "level.param")?;
    } else {
        return Err(ShardError::InvalidSource(
            "level record has no succ/max/imax/param".into(),
        ));
    }
    Ok(())
}

fn rewrite_expr(
    rec: &mut JVal,
    new_id: u32,
    map_name: &[u32],
    map_level: &[u32],
    map_expr: &[u32],
) -> Result<(), ShardError> {
    rec.set_field("ie", JVal::Int(new_id as i64));
    if let Some(c) = rec.get_mut("const") {
        remap_name_field(c, "name", map_name, "Expr.const")?;
        remap_level_array(c, "us", map_level, "Expr.const")?;
    } else if let Some(a) = rec.get_mut("app") {
        remap_expr_field(a, "fn", map_expr, "Expr.app")?;
        remap_expr_field(a, "arg", map_expr, "Expr.app")?;
    } else if let Some(l) = rec.get_mut("lam") {
        remap_name_field(l, "name", map_name, "Expr.lam")?;
        remap_expr_field(l, "type", map_expr, "Expr.lam")?;
        remap_expr_field(l, "body", map_expr, "Expr.lam")?;
    } else if let Some(f) = rec.get_mut("forallE") {
        remap_name_field(f, "name", map_name, "Expr.forallE")?;
        remap_expr_field(f, "type", map_expr, "Expr.forallE")?;
        remap_expr_field(f, "body", map_expr, "Expr.forallE")?;
    } else if let Some(l) = rec.get_mut("letE") {
        remap_name_field(l, "name", map_name, "Expr.letE")?;
        remap_expr_field(l, "type", map_expr, "Expr.letE")?;
        remap_expr_field(l, "value", map_expr, "Expr.letE")?;
        remap_expr_field(l, "body", map_expr, "Expr.letE")?;
    } else if let Some(p) = rec.get_mut("proj") {
        remap_name_field(p, "typeName", map_name, "Expr.proj")?;
        remap_expr_field(p, "struct", map_expr, "Expr.proj")?;
    } else if let Some(m) = rec.get_mut("mdata") {
        remap_expr_field(m, "expr", map_expr, "Expr.mdata")?;
        // mdata.data is preserved verbatim: the 3.1 schema does not define
        // numeric references inside it.
    } else if let Some(s) = rec.get_mut("sort") {
        remap_level_val(s, map_level, "Expr.sort")?;
    } else if rec.get("bvar").is_some()
        || rec.get("natVal").is_some()
        || rec.get("strVal").is_some()
    {
        // leaves: unchanged
    } else {
        return Err(ShardError::InvalidSource(
            "unrecognised expression shape during rewrite".into(),
        ));
    }
    Ok(())
}

fn rewrite_decl(
    rec: &mut JVal,
    kind: DeclKind,
    map_name: &[u32],
    _map_level: &[u32],
    map_expr: &[u32],
) -> Result<(), ShardError> {
    let key = kind.as_str();
    let inner = rec
        .get_mut(key)
        .ok_or_else(|| ShardError::InvalidSource(format!("declaration record missing `{key}`")))?;
    let what = format!("{} declaration", key);
    match kind {
        DeclKind::Axiom => {
            remap_name_field(inner, "name", map_name, &what)?;
            remap_name_array(inner, "levelParams", map_name, &what)?;
            remap_expr_field(inner, "type", map_expr, &what)?;
        }
        DeclKind::Def | DeclKind::Thm | DeclKind::Opaque => {
            remap_name_field(inner, "name", map_name, &what)?;
            remap_name_array(inner, "levelParams", map_name, &what)?;
            remap_expr_field(inner, "type", map_expr, &what)?;
            remap_expr_field(inner, "value", map_expr, &what)?;
            remap_name_array(inner, "all", map_name, &what)?;
        }
        DeclKind::Quot => {
            remap_name_field(inner, "name", map_name, &what)?;
            remap_name_array(inner, "levelParams", map_name, &what)?;
            remap_expr_field(inner, "type", map_expr, &what)?;
        }
        DeclKind::Inductive => {
            let types = inner
                .get_mut("types")
                .and_then(|v| v.as_array_mut())
                .ok_or_else(|| ShardError::InvalidSource(format!("{what}: missing types array")))?;
            for t in types.iter_mut() {
                remap_name_field(t, "name", map_name, &what)?;
                remap_name_array(t, "levelParams", map_name, &what)?;
                remap_name_array(t, "all", map_name, &what)?;
                remap_name_array(t, "ctors", map_name, &what)?;
                remap_expr_field(t, "type", map_expr, &what)?;
            }
            let ctors = inner
                .get_mut("ctors")
                .and_then(|v| v.as_array_mut())
                .ok_or_else(|| ShardError::InvalidSource(format!("{what}: missing ctors array")))?;
            for c in ctors.iter_mut() {
                remap_name_field(c, "name", map_name, &what)?;
                remap_name_array(c, "levelParams", map_name, &what)?;
                remap_name_field(c, "induct", map_name, &what)?;
                remap_expr_field(c, "type", map_expr, &what)?;
            }
            let recs = inner
                .get_mut("recs")
                .and_then(|v| v.as_array_mut())
                .ok_or_else(|| ShardError::InvalidSource(format!("{what}: missing recs array")))?;
            for r in recs.iter_mut() {
                remap_name_field(r, "name", map_name, &what)?;
                remap_name_array(r, "levelParams", map_name, &what)?;
                remap_name_array(r, "all", map_name, &what)?;
                remap_expr_field(r, "type", map_expr, &what)?;
                let rules = r
                    .get_mut("rules")
                    .and_then(|v| v.as_array_mut())
                    .ok_or_else(|| {
                        ShardError::InvalidSource(format!("{what}: missing rules array"))
                    })?;
                for rule in rules.iter_mut() {
                    remap_name_field(rule, "ctor", map_name, &what)?;
                    remap_expr_field(rule, "rhs", map_expr, &what)?;
                }
            }
        }
    }
    Ok(())
}

pub struct RenderedShard {
    pub bytes: Vec<u8>,
    pub sha256: String,
    pub coverage: Coverage,
    pub kinds: KindCounts,
    pub first_decl: String,
    pub last_decl: String,
}

pub fn render_shard(model: &ExportModel, spec: &ShardSpec) -> Result<RenderedShard, ShardError> {
    let n_decl = model.decls.len();
    let n_name = model.name_count();
    let n_level = model.level_count();
    let n_expr = model.expr_count();
    let mut sel_name = vec![false; n_name + 1];
    let mut sel_level = vec![false; n_level + 1];
    let mut sel_expr = vec![false; n_expr];
    for &d in &spec.decls {
        if d as usize >= n_decl {
            return Err(ShardError::InvalidSource(format!(
                "shard {} lists out-of-range declaration ordinal {d}",
                spec.id
            )));
        }
        let cl = model.closure_of(d);
        for &id in &cl.names {
            sel_name[id as usize] = true;
        }
        for &id in &cl.levels {
            sel_level[id as usize] = true;
        }
        for &id in &cl.exprs {
            sel_expr[id as usize] = true;
        }
    }
    let mut items: Vec<Item> = Vec::new();
    for (id, &selected) in sel_name.iter().enumerate().skip(1) {
        if selected {
            items.push(Item {
                line: model.name_line_no(id as u32),
                kind: ItemKind::Name,
                id: id as u32,
            });
        }
    }
    for (id, &selected) in sel_level.iter().enumerate().skip(1) {
        if selected {
            items.push(Item {
                line: model.level_line_no(id as u32),
                kind: ItemKind::Level,
                id: id as u32,
            });
        }
    }
    for (id, &selected) in sel_expr.iter().enumerate() {
        if selected {
            items.push(Item {
                line: model.expr_line_no(id as u32),
                kind: ItemKind::Expr,
                id: id as u32,
            });
        }
    }
    for &d in &spec.decls {
        items.push(Item {
            line: model.decls[d as usize].line,
            kind: ItemKind::Decl,
            id: d,
        });
    }
    items.sort_by_key(|it| it.line);

    let mut map_name = vec![0u32; n_name + 1];
    let mut map_level = vec![0u32; n_level + 1];
    let mut map_expr = vec![EXPR_UNMAPPED; n_expr];
    let mut next_name = 1u32;
    let mut next_level = 1u32;
    let mut next_expr = 0u32;
    for it in &items {
        match it.kind {
            ItemKind::Name => {
                map_name[it.id as usize] = next_name;
                next_name += 1;
            }
            ItemKind::Level => {
                map_level[it.id as usize] = next_level;
                next_level += 1;
            }
            ItemKind::Expr => {
                map_expr[it.id as usize] = next_expr;
                next_expr += 1;
            }
            ItemKind::Decl => {}
        }
    }

    let mut out: Vec<u8> = Vec::new();
    out.extend_from_slice(model.meta_line_bytes());
    out.push(b'\n');
    let mut kinds = KindCounts::default();
    let mut counts = Coverage {
        decls: spec.decls.len() as u64,
        lines: 1,
        bytes: 0,
        exprs: 0,
        names: 0,
        levels: 0,
    };
    for it in &items {
        let rec = match it.kind {
            ItemKind::Name => {
                counts.names += 1;
                let new_id = map_name[it.id as usize];
                let mut r = model.name_line(it.id).clone();
                rewrite_name(&mut r, new_id, &map_name)?;
                r
            }
            ItemKind::Level => {
                counts.levels += 1;
                let new_id = map_level[it.id as usize];
                let mut r = model.level_line(it.id).clone();
                rewrite_level(&mut r, new_id, &map_name, &map_level)?;
                r
            }
            ItemKind::Expr => {
                counts.exprs += 1;
                let new_id = map_expr[it.id as usize];
                let mut r = model.expr_line(it.id).clone();
                rewrite_expr(&mut r, new_id, &map_name, &map_level, &map_expr)?;
                r
            }
            ItemKind::Decl => {
                let kind = model.decls[it.id as usize].kind;
                kinds.add(kind);
                let mut r = model.decl_record(it.id).clone();
                rewrite_decl(&mut r, kind, &map_name, &map_level, &map_expr)?;
                r
            }
        };
        let line = rec.to_compact_string();
        out.extend_from_slice(line.as_bytes());
        out.push(b'\n');
        counts.lines += 1;
    }
    counts.bytes = out.len() as u64;
    let mut h = Sha256::new();
    h.update(&out);
    let sha256 = hex(&h.finalize());
    let first_decl = spec
        .decls
        .first()
        .map(|&d| model.decl_name(d).to_string())
        .unwrap_or_default();
    let last_decl = spec
        .decls
        .last()
        .map(|&d| model.decl_name(d).to_string())
        .unwrap_or_default();
    Ok(RenderedShard {
        bytes: out,
        sha256,
        coverage: counts,
        kinds,
        first_decl,
        last_decl,
    })
}

impl ExportModel {
    /// Exact byte length of the deterministic renumbered shard stream for a
    /// declaration set, without writing it. Used by the planner to accept a
    /// closure at an exact byte budget: the planning byte projection is a
    /// conservative upper bound, while this is the actual emitted size.
    pub fn rendered_shard_bytes(&self, decls: &[u32]) -> Result<u64, ShardError> {
        let spec = ShardSpec {
            id: 0,
            file: String::new(),
            decls: decls.to_vec(),
            projected_decls: 0,
            projected_lines: 0,
            projected_bytes: 0,
            projected_exprs: 0,
            projected_names: 0,
            projected_levels: 0,
        };
        let rendered = render_shard(self, &spec)?;
        Ok(rendered.bytes.len() as u64)
    }

    pub fn split_to(&self, plan: &ShardPlan, out_dir: &Path) -> Result<SplitResult, ShardError> {
        fs::create_dir_all(out_dir)?;
        let mut emitted: Vec<EmittedShard> = Vec::new();
        for spec in &plan.shards {
            let rendered = render_shard(self, spec)?;
            let cov = rendered.coverage;
            if let Some(field) = plan
                .budget
                .violated(cov.decls, cov.lines, cov.bytes, cov.exprs)
            {
                return Err(ShardError::Budget(format!(
                    "emitted shard {} violates budget limit `{}`: actual decls={}, lines={}, bytes={}, exprs={}",
                    spec.file, field, cov.decls, cov.lines, cov.bytes, cov.exprs
                )));
            }
            // Self-check every emitted shard before writing it.
            crate::validate::validate(&rendered.bytes[..]).map_err(|e| {
                ShardError::InvalidShard(vec![crate::error::Violation {
                    line: 0,
                    offset: 0,
                    name: None,
                    message: format!("internal self-validation failed for {}: {e}", spec.file),
                }])
            })?;
            let path = out_dir.join(&spec.file);
            fs::write(&path, &rendered.bytes)?;
            emitted.push(EmittedShard {
                id: spec.id,
                file: spec.file.clone(),
                sha256: rendered.sha256,
                bytes: cov.bytes,
                lines: cov.lines,
                decls: cov.decls,
                name_records: cov.names,
                level_records: cov.levels,
                expr_records: cov.exprs,
                kinds: rendered.kinds,
                first_decl: rendered.first_decl,
                last_decl: rendered.last_decl,
                decl_names: spec
                    .decls
                    .iter()
                    .map(|&d| self.decl_name(d).to_string())
                    .collect(),
            });
        }
        let manifest = ShardManifest::build(self, plan, emitted.clone())?;
        let manifest_path = out_dir.join("manifest.json");
        fs::write(&manifest_path, manifest.to_json().as_bytes())?;
        Ok(SplitResult {
            out_dir: out_dir.to_path_buf(),
            shards: emitted,
            manifest,
            manifest_path,
        })
    }
}
