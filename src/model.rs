//! Parsed lean4export 3.1.x NDJSON prefix with declaration dependency edges
//! and per-declaration primitive-record closures.

use std::collections::HashMap;
use std::io::BufRead;

use lean_export_index::sha256::{hex, Sha256};

use crate::error::ShardError;
use crate::json::{self, JVal};
use crate::types::{DeclKind, KindCounts, MetaInfo};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrimClosure {
    pub names: Vec<u32>,
    pub levels: Vec<u32>,
    pub exprs: Vec<u32>,
}

#[derive(Debug, Clone)]
struct PrimRec {
    record: JVal,
    line: u64,
    out_bytes_bound: u64,
}

#[derive(Debug, Clone, Default)]
struct DeclFields {
    declared_name_ids: Vec<u64>,
    primary_name_id: u64,
    name_ref_ids: Vec<u64>,
    expr_roots: Vec<u64>,
    all_ids: Vec<u64>,
}

#[derive(Debug, Clone)]
pub struct DeclRec {
    pub ordinal: u32,
    pub kind: DeclKind,
    pub line: u64,
    pub offset: u64,
    pub orig_line_bytes: u64,
    pub out_line_bytes_bound: u64,
    record: JVal,
    pub declared_name_ids: Vec<u64>,
    pub primary_name_id: u64,
    pub name_ref_ids: Vec<u64>,
    pub expr_roots: Vec<u64>,
    all_ids: Vec<u64>,
    pub edges: Vec<u32>,
    pub primary_name: String,
    pub closure: PrimClosure,
    names_seen: u64,
    levels_seen: u64,
    exprs_seen: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceStats {
    pub source_bytes: u64,
    pub complete_bytes: u64,
    pub trailing_partial_bytes: u64,
    pub complete_input: bool,
    pub lines: u64,
    pub decls: u64,
    pub kinds: KindCounts,
    pub name_records: u64,
    pub level_records: u64,
    pub expr_records: u64,
    pub meta_records: u64,
    pub max_name_id: u64,
    pub max_level_id: u64,
    pub max_expr_id: u64,
    pub sha256: String,
    pub unresolved_const_refs: u64,
    pub forward_const_refs: u64,
}

#[derive(Debug, Clone)]
pub struct RefExample {
    pub name: String,
    pub line: u64,
    pub offset: u64,
    pub target_ordinal: Option<u32>,
}

#[derive(Debug)]
pub struct ExportModel {
    pub meta: MetaInfo,
    meta_line: Vec<u8>,
    names: Vec<PrimRec>,
    levels: Vec<PrimRec>,
    exprs: Vec<PrimRec>,
    pub decls: Vec<DeclRec>,
    pub stats: SourceStats,
    pub forward_ref_examples: Vec<RefExample>,
    pub unresolved_ref_examples: Vec<RefExample>,
}

fn req_u64(obj: &JVal, key: &str, line: u64, offset: u64, ctx: &str) -> Result<u64, ShardError> {
    obj.get(key).and_then(|v| v.as_u64()).ok_or_else(|| {
        ShardError::InvalidSource(format!(
            "{ctx} at line {line} byte offset {offset}: missing/invalid field `{key}`"
        ))
    })
}

fn req_array<'a>(
    obj: &'a JVal,
    key: &str,
    line: u64,
    offset: u64,
    ctx: &str,
) -> Result<&'a [JVal], ShardError> {
    obj.get(key).and_then(|v| v.as_array()).ok_or_else(|| {
        ShardError::InvalidSource(format!(
            "{ctx} at line {line} byte offset {offset}: missing/invalid array `{key}`"
        ))
    })
}

fn push_u64_array(
    obj: &JVal,
    key: &str,
    out: &mut Vec<u64>,
    line: u64,
    offset: u64,
    ctx: &str,
) -> Result<(), ShardError> {
    let arr = req_array(obj, key, line, offset, ctx)?;
    for item in arr {
        let v = item.as_u64().ok_or_else(|| {
            ShardError::InvalidSource(format!(
                "{ctx} at line {line} byte offset {offset}: non-integer entry in `{key}`"
            ))
        })?;
        out.push(v);
    }
    Ok(())
}

fn decl_fields(
    record: &JVal,
    kind: DeclKind,
    line: u64,
    offset: u64,
) -> Result<DeclFields, ShardError> {
    let ctx = format!("{} declaration", kind.as_str());
    let inner = record.get(kind.as_str()).ok_or_else(|| {
        ShardError::InvalidSource(format!(
            "{ctx} at line {line} byte offset {offset}: missing inner object"
        ))
    })?;
    if inner.as_object().is_none() {
        return Err(ShardError::InvalidSource(format!(
            "{ctx} at line {line} byte offset {offset}: inner value is not an object"
        )));
    }
    let mut f = DeclFields::default();
    match kind {
        DeclKind::Axiom => {
            let name = req_u64(inner, "name", line, offset, &ctx)?;
            f.declared_name_ids.push(name);
            f.primary_name_id = name;
            f.name_ref_ids.push(name);
            push_u64_array(
                inner,
                "levelParams",
                &mut f.name_ref_ids,
                line,
                offset,
                &ctx,
            )?;
            f.expr_roots
                .push(req_u64(inner, "type", line, offset, &ctx)?);
        }
        DeclKind::Def | DeclKind::Thm | DeclKind::Opaque => {
            let name = req_u64(inner, "name", line, offset, &ctx)?;
            f.declared_name_ids.push(name);
            f.primary_name_id = name;
            f.name_ref_ids.push(name);
            push_u64_array(
                inner,
                "levelParams",
                &mut f.name_ref_ids,
                line,
                offset,
                &ctx,
            )?;
            f.expr_roots
                .push(req_u64(inner, "type", line, offset, &ctx)?);
            f.expr_roots
                .push(req_u64(inner, "value", line, offset, &ctx)?);
            push_u64_array(inner, "all", &mut f.name_ref_ids, line, offset, &ctx)?;
            push_u64_array(inner, "all", &mut f.all_ids, line, offset, &ctx)?;
        }
        DeclKind::Quot => {
            let name = req_u64(inner, "name", line, offset, &ctx)?;
            f.declared_name_ids.push(name);
            f.primary_name_id = name;
            f.name_ref_ids.push(name);
            push_u64_array(
                inner,
                "levelParams",
                &mut f.name_ref_ids,
                line,
                offset,
                &ctx,
            )?;
            f.expr_roots
                .push(req_u64(inner, "type", line, offset, &ctx)?);
        }
        DeclKind::Inductive => {
            let types = req_array(inner, "types", line, offset, &ctx)?;
            if types.is_empty() {
                return Err(ShardError::InvalidSource(format!(
                    "{ctx} at line {line} byte offset {offset}: `types` is empty"
                )));
            }
            for (i, t) in types.iter().enumerate() {
                let name = req_u64(t, "name", line, offset, &ctx)?;
                f.declared_name_ids.push(name);
                if i == 0 {
                    f.primary_name_id = name;
                }
                f.name_ref_ids.push(name);
                push_u64_array(t, "levelParams", &mut f.name_ref_ids, line, offset, &ctx)?;
                push_u64_array(t, "all", &mut f.name_ref_ids, line, offset, &ctx)?;
                push_u64_array(t, "all", &mut f.all_ids, line, offset, &ctx)?;
                push_u64_array(t, "ctors", &mut f.name_ref_ids, line, offset, &ctx)?;
                f.expr_roots.push(req_u64(t, "type", line, offset, &ctx)?);
            }
            for c in req_array(inner, "ctors", line, offset, &ctx)? {
                let name = req_u64(c, "name", line, offset, &ctx)?;
                f.declared_name_ids.push(name);
                f.name_ref_ids.push(name);
                push_u64_array(c, "levelParams", &mut f.name_ref_ids, line, offset, &ctx)?;
                f.name_ref_ids
                    .push(req_u64(c, "induct", line, offset, &ctx)?);
                f.expr_roots.push(req_u64(c, "type", line, offset, &ctx)?);
            }
            for r in req_array(inner, "recs", line, offset, &ctx)? {
                let name = req_u64(r, "name", line, offset, &ctx)?;
                f.declared_name_ids.push(name);
                f.name_ref_ids.push(name);
                push_u64_array(r, "levelParams", &mut f.name_ref_ids, line, offset, &ctx)?;
                push_u64_array(r, "all", &mut f.name_ref_ids, line, offset, &ctx)?;
                push_u64_array(r, "all", &mut f.all_ids, line, offset, &ctx)?;
                f.expr_roots.push(req_u64(r, "type", line, offset, &ctx)?);
                for rule in req_array(r, "rules", line, offset, &ctx)? {
                    f.name_ref_ids
                        .push(req_u64(rule, "ctor", line, offset, &ctx)?);
                    f.expr_roots.push(req_u64(rule, "rhs", line, offset, &ctx)?);
                }
            }
        }
    }
    Ok(f)
}

enum ExprShape {
    Const {
        name: u64,
        us: Vec<u64>,
    },
    App(u64, u64),
    Lam {
        name: u64,
        ty: u64,
        body: u64,
    },
    Forall {
        name: u64,
        ty: u64,
        body: u64,
    },
    Let {
        name: u64,
        ty: u64,
        value: u64,
        body: u64,
    },
    Proj {
        type_name: u64,
        structure: u64,
    },
    Mdata {
        expr: u64,
    },
    Sort(u64),
    Leaf,
}

fn expr_shape(record: &JVal, line: u64, offset: u64) -> Result<ExprShape, ShardError> {
    let ctx = "expression record";
    if let Some(c) = record.get("const") {
        let name = req_u64(c, "name", line, offset, "Expr.const")?;
        let mut us = Vec::new();
        push_u64_array(c, "us", &mut us, line, offset, "Expr.const")?;
        return Ok(ExprShape::Const { name, us });
    }
    if let Some(a) = record.get("app") {
        return Ok(ExprShape::App(
            req_u64(a, "fn", line, offset, "Expr.app")?,
            req_u64(a, "arg", line, offset, "Expr.app")?,
        ));
    }
    if let Some(l) = record.get("lam") {
        return Ok(ExprShape::Lam {
            name: req_u64(l, "name", line, offset, "Expr.lam")?,
            ty: req_u64(l, "type", line, offset, "Expr.lam")?,
            body: req_u64(l, "body", line, offset, "Expr.lam")?,
        });
    }
    if let Some(f) = record.get("forallE") {
        return Ok(ExprShape::Forall {
            name: req_u64(f, "name", line, offset, "Expr.forallE")?,
            ty: req_u64(f, "type", line, offset, "Expr.forallE")?,
            body: req_u64(f, "body", line, offset, "Expr.forallE")?,
        });
    }
    if let Some(l) = record.get("letE") {
        return Ok(ExprShape::Let {
            name: req_u64(l, "name", line, offset, "Expr.letE")?,
            ty: req_u64(l, "type", line, offset, "Expr.letE")?,
            value: req_u64(l, "value", line, offset, "Expr.letE")?,
            body: req_u64(l, "body", line, offset, "Expr.letE")?,
        });
    }
    if let Some(p) = record.get("proj") {
        return Ok(ExprShape::Proj {
            type_name: req_u64(p, "typeName", line, offset, "Expr.proj")?,
            structure: req_u64(p, "struct", line, offset, "Expr.proj")?,
        });
    }
    if let Some(m) = record.get("mdata") {
        return Ok(ExprShape::Mdata {
            expr: req_u64(m, "expr", line, offset, "Expr.mdata")?,
        });
    }
    if let Some(s) = record.get("sort") {
        let lv = s.as_u64().ok_or_else(|| {
            ShardError::InvalidSource(format!(
                "Expr.sort at line {line} byte offset {offset}: invalid level id"
            ))
        })?;
        return Ok(ExprShape::Sort(lv));
    }
    if let Some(b) = record.get("bvar") {
        if b.as_u64().is_none() {
            return Err(ShardError::InvalidSource(format!(
                "Expr.bvar at line {line} byte offset {offset}: not a non-negative integer de Bruijn index"
            )));
        }
        return Ok(ExprShape::Leaf);
    }
    if let Some(n) = record.get("natVal") {
        match n.as_str() {
            Some(s) if !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()) => {
                return Ok(ExprShape::Leaf);
            }
            _ => {
                return Err(ShardError::InvalidSource(format!(
                    "Expr.natVal at line {line} byte offset {offset}: not a non-negative decimal string"
                )))
            }
        }
    }
    if let Some(st) = record.get("strVal") {
        if st.as_str().is_none() {
            return Err(ShardError::InvalidSource(format!(
                "Expr.strVal at line {line} byte offset {offset}: not a string"
            )));
        }
        return Ok(ExprShape::Leaf);
    }
    Err(ShardError::InvalidSource(format!(
        "unrecognised expression shape at line {line} byte offset {offset} (ctx {ctx})"
    )))
}

fn name_pre(record: &JVal) -> Result<u64, ShardError> {
    if let Some(s) = record.get("str") {
        s.get("pre")
            .and_then(|v| v.as_u64())
            .ok_or_else(|| ShardError::InvalidSource("name.str.pre missing".into()))
    } else if let Some(n) = record.get("num") {
        n.get("pre")
            .and_then(|v| v.as_u64())
            .ok_or_else(|| ShardError::InvalidSource("name.num.pre missing".into()))
    } else {
        Err(ShardError::InvalidSource(
            "name record has neither str nor num".into(),
        ))
    }
}

fn name_component(record: &JVal) -> Result<String, ShardError> {
    if let Some(s) = record.get("str") {
        s.get("str")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .ok_or_else(|| ShardError::InvalidSource("name.str.str missing".into()))
    } else if let Some(n) = record.get("num") {
        n.get("i")
            .and_then(|v| v.as_i64())
            .map(|i| i.to_string())
            .ok_or_else(|| ShardError::InvalidSource("name.num.i missing".into()))
    } else {
        Err(ShardError::InvalidSource(
            "name record has neither str nor num".into(),
        ))
    }
}

struct NameResolver<'a> {
    names: &'a [PrimRec],
    cache: HashMap<u64, String>,
}

impl<'a> NameResolver<'a> {
    fn new(names: &'a [PrimRec]) -> Self {
        NameResolver {
            names,
            cache: HashMap::new(),
        }
    }

    fn resolve(&mut self, id: u64) -> Result<String, String> {
        if id == 0 {
            return Ok(String::new());
        }
        if let Some(s) = self.cache.get(&id) {
            return Ok(s.clone());
        }
        if id as usize > self.names.len() {
            return Err(format!(
                "name id {id} out of range (have {})",
                self.names.len()
            ));
        }
        let mut chain: Vec<(u64, String)> = Vec::new();
        let mut cur = id;
        let base: String;
        loop {
            if cur == 0 {
                base = String::new();
                break;
            }
            if let Some(cached) = self.cache.get(&cur) {
                base = cached.clone();
                break;
            }
            if cur as usize > self.names.len() {
                return Err(format!("name id {cur} out of range"));
            }
            if chain.len() > 4096 {
                return Err(format!("name id {id} pre-chain too deep"));
            }
            let rec = &self.names[(cur - 1) as usize].record;
            let pre = name_pre(rec).map_err(|e| e.to_string())?;
            let comp = name_component(rec).map_err(|e| e.to_string())?;
            chain.push((cur, comp));
            cur = pre;
        }
        let mut out = base;
        for (_, comp) in chain.iter().rev() {
            if !out.is_empty() {
                out.push('.');
            }
            out.push_str(comp);
        }
        self.cache.insert(id, out.clone());
        Ok(out)
    }
}

impl ExportModel {
    pub fn parse_prefix<R: BufRead>(mut reader: R) -> Result<ExportModel, ShardError> {
        let mut hasher = Sha256::new();
        let mut buf = Vec::new();
        let mut total_bytes = 0u64;
        let mut complete_bytes = 0u64;
        let mut complete_records = 0u64;
        let mut trailing_partial_bytes = 0u64;
        let mut meta: Option<MetaInfo> = None;
        let mut meta_line: Vec<u8> = Vec::new();
        let mut meta_records = 0u64;
        let mut names: Vec<PrimRec> = Vec::new();
        let mut levels: Vec<PrimRec> = Vec::new();
        let mut exprs: Vec<PrimRec> = Vec::new();
        let mut decls: Vec<DeclRec> = Vec::new();
        let mut line_no = 0u64;

        loop {
            buf.clear();
            let n = reader.read_until(b'\n', &mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf);
            total_bytes += n as u64;
            let ended_nl = buf.last() == Some(&b'\n');
            let data_len = if ended_nl { buf.len() - 1 } else { buf.len() };
            let data = &buf[..data_len];
            let value = match json::parse(data) {
                Ok(v) => v,
                Err(e) => {
                    if !ended_nl {
                        // Trailing incomplete record at EOF: a prefix is valid up to
                        // the previous record boundary; exclude these bytes.
                        trailing_partial_bytes = n as u64;
                        break;
                    }
                    return Err(ShardError::Json {
                        line: line_no + 1,
                        offset: complete_bytes,
                        message: e,
                    });
                }
            };
            let cur_line = complete_records + 1;
            let cur_offset = complete_bytes;
            let out_bound = data.len() as u64 + 1; // emitted with a newline

            if complete_records == 0 {
                if value.get("meta").is_none() {
                    return Err(ShardError::InvalidSource(
                        "first record at line 1 byte offset 0 is not a meta header".to_string(),
                    ));
                }
                let text = std::str::from_utf8(data).map_err(|_| {
                    ShardError::InvalidSource("meta header is not valid UTF-8".into())
                })?;
                let m = MetaInfo::from_line(text.trim_end_matches('\r'))?;
                meta = Some(m);
                meta_line = data.to_vec();
                if meta_line.last() == Some(&b'\r') {
                    meta_line.pop();
                }
                meta_records = 1;
                complete_records += 1;
                complete_bytes += n as u64;
                line_no = cur_line;
                continue;
            }

            if value.get("meta").is_some() {
                return Err(ShardError::InvalidSource(format!(
                    "unexpected second meta record at line {cur_line} byte offset {cur_offset}"
                )));
            }

            if value.get("in").is_some() {
                let id = req_u64(&value, "in", cur_line, cur_offset, "name record")?;
                let expected = names.len() as u64 + 1;
                if id != expected {
                    return Err(ShardError::InvalidSource(format!(
                        "name index {id} at line {cur_line} byte offset {cur_offset} is not the expected next index {expected} (gap or duplicate)"
                    )));
                }
                let pre = name_pre(&value).map_err(|e| {
                    ShardError::InvalidSource(format!(
                        "name record at line {cur_line} byte offset {cur_offset}: {e}"
                    ))
                })?;
                if pre >= id {
                    return Err(ShardError::InvalidSource(format!(
                        "forward reference in name record at line {cur_line} byte offset {cur_offset}: parent id {pre} >= id {id}"
                    )));
                }
                let _ = name_component(&value).map_err(|e| {
                    ShardError::InvalidSource(format!(
                        "name record at line {cur_line} byte offset {cur_offset}: {e}"
                    ))
                })?;
                names.push(PrimRec {
                    record: value,
                    line: cur_line,
                    out_bytes_bound: out_bound,
                });
            } else if value.get("il").is_some() {
                let id = req_u64(&value, "il", cur_line, cur_offset, "level record")?;
                let expected = levels.len() as u64 + 1;
                if id != expected {
                    return Err(ShardError::InvalidSource(format!(
                        "level index {id} at line {cur_line} byte offset {cur_offset} is not the expected next index {expected} (gap or duplicate)"
                    )));
                }
                if value.get("succ").is_none()
                    && value.get("max").is_none()
                    && value.get("imax").is_none()
                    && value.get("param").is_none()
                {
                    return Err(ShardError::InvalidSource(format!(
                        "level record at line {cur_line} byte offset {cur_offset} has no succ/max/imax/param"
                    )));
                }
                levels.push(PrimRec {
                    record: value,
                    line: cur_line,
                    out_bytes_bound: out_bound,
                });
            } else if value.get("ie").is_some() {
                let id = req_u64(&value, "ie", cur_line, cur_offset, "expression record")?;
                let expected = exprs.len() as u64;
                if id != expected {
                    return Err(ShardError::InvalidSource(format!(
                        "expression index {id} at line {cur_line} byte offset {cur_offset} is not the expected next index {expected} (gap or duplicate)"
                    )));
                }
                let _ = expr_shape(&value, cur_line, cur_offset)?;
                exprs.push(PrimRec {
                    record: value,
                    line: cur_line,
                    out_bytes_bound: out_bound,
                });
            } else {
                let kind = value
                    .as_object()
                    .and_then(|o| {
                        if o.len() == 1 {
                            DeclKind::from_key(&o[0].0)
                        } else {
                            None
                        }
                    })
                    .ok_or_else(|| {
                        ShardError::InvalidSource(format!(
                            "unknown record shape at line {cur_line} byte offset {cur_offset}"
                        ))
                    })?;
                let f = decl_fields(&value, kind, cur_line, cur_offset)?;
                let ordinal = decls.len() as u32;
                decls.push(DeclRec {
                    ordinal,
                    kind,
                    line: cur_line,
                    offset: cur_offset,
                    orig_line_bytes: buf.len() as u64,
                    out_line_bytes_bound: out_bound,
                    record: value,
                    declared_name_ids: f.declared_name_ids,
                    primary_name_id: f.primary_name_id,
                    name_ref_ids: f.name_ref_ids,
                    expr_roots: f.expr_roots,
                    all_ids: f.all_ids,
                    edges: Vec::new(),
                    primary_name: String::new(),
                    closure: PrimClosure::default(),
                    names_seen: names.len() as u64,
                    levels_seen: levels.len() as u64,
                    exprs_seen: exprs.len() as u64,
                });
            }
            complete_records += 1;
            complete_bytes += n as u64;
            line_no = cur_line;
        }

        let meta = meta
            .ok_or_else(|| ShardError::InvalidSource("empty input: missing meta header".into()))?;

        // Full name-id -> declaration map (used to classify dependencies as
        // backward, self, forward or unresolved).
        let mut name_to_decl: HashMap<u64, u32> = HashMap::new();
        for d in &decls {
            for &nid in &d.declared_name_ids {
                if nid == 0 || nid > d.names_seen {
                    return Err(ShardError::InvalidSource(format!(
                        "declaration at line {} byte offset {} declares invalid/forward name id {nid}",
                        d.line, d.offset
                    )));
                }
                if let Some(prev) = name_to_decl.insert(nid, d.ordinal) {
                    if prev != d.ordinal {
                        return Err(ShardError::InvalidSource(format!(
                            "duplicate declaration of name id {nid} at line {} byte offset {} (already declared by record {prev})",
                            d.line, d.offset
                        )));
                    }
                }
            }
        }

        let mut resolver = NameResolver::new(&names);
        let mut forward_examples: Vec<RefExample> = Vec::new();
        let mut unresolved_examples: Vec<RefExample> = Vec::new();
        let mut forward_const_refs = 0u64;
        let mut unresolved_const_refs = 0u64;

        // Per-declaration closure marks (generation stamps).
        let mut name_mark = vec![0u32; names.len() + 1];
        let mut level_mark = vec![0u32; levels.len() + 1];
        let mut expr_mark = vec![0u32; exprs.len()];

        for (i, decl) in decls.iter_mut().enumerate() {
            let gen = (i as u32) + 1;
            let mut c_names: Vec<u32> = Vec::new();
            let mut c_levels: Vec<u32> = Vec::new();
            let mut c_exprs: Vec<u32> = Vec::new();
            let mut const_refs: Vec<u64> = Vec::new();
            let (names_seen, levels_seen, exprs_seen, line, offset, name_ref_ids, expr_roots) = (
                decl.names_seen,
                decl.levels_seen,
                decl.exprs_seen,
                decl.line,
                decl.offset,
                decl.name_ref_ids.clone(),
                decl.expr_roots.clone(),
            );

            struct Ctx<'a> {
                names: &'a [PrimRec],
                levels: &'a [PrimRec],
                exprs: &'a [PrimRec],
                names_seen: u64,
                levels_seen: u64,
                exprs_seen: u64,
                line: u64,
                offset: u64,
                gen: u32,
                name_mark: &'a mut Vec<u32>,
                level_mark: &'a mut Vec<u32>,
                expr_mark: &'a mut Vec<u32>,
                c_names: &'a mut Vec<u32>,
                c_levels: &'a mut Vec<u32>,
                c_exprs: &'a mut Vec<u32>,
                const_refs: &'a mut Vec<u64>,
            }

            fn add_name(cx: &mut Ctx<'_>, nid: u64) -> Result<(), ShardError> {
                if nid == 0 {
                    return Ok(());
                }
                if nid > cx.names_seen || nid as usize > cx.names.len() {
                    return Err(ShardError::InvalidSource(format!(
                        "forward name reference to name id {nid} at line {} byte offset {}",
                        cx.line, cx.offset
                    )));
                }
                let idx = nid as usize;
                if cx.name_mark[idx] != cx.gen {
                    cx.name_mark[idx] = cx.gen;
                    cx.c_names.push(nid as u32);
                    let rec = &cx.names[idx - 1].record;
                    let pre = name_pre(rec).map_err(|e| {
                        ShardError::InvalidSource(format!(
                            "line {} byte offset {}: {e}",
                            cx.line, cx.offset
                        ))
                    })?;
                    add_name(cx, pre)?;
                }
                Ok(())
            }

            fn add_level(cx: &mut Ctx<'_>, lid: u64) -> Result<(), ShardError> {
                if lid == 0 {
                    return Ok(());
                }
                if lid > cx.levels_seen || lid as usize > cx.levels.len() {
                    return Err(ShardError::InvalidSource(format!(
                        "forward level reference to level id {lid} at line {} byte offset {}",
                        cx.line, cx.offset
                    )));
                }
                let idx = lid as usize;
                if cx.level_mark[idx] != cx.gen {
                    cx.level_mark[idx] = cx.gen;
                    cx.c_levels.push(lid as u32);
                    let rec = &cx.levels[idx - 1].record;
                    if let Some(s) = rec.get("succ") {
                        let child = s.as_u64().ok_or_else(|| {
                            ShardError::InvalidSource(format!(
                                "malformed level.succ at line {} byte offset {}",
                                cx.line, cx.offset
                            ))
                        })?;
                        add_level(cx, child)?;
                    } else if let Some(m) = rec.get("max").or_else(|| rec.get("imax")) {
                        let arr = m.as_array().ok_or_else(|| {
                            ShardError::InvalidSource("level max/imax is not an array".into())
                        })?;
                        if arr.len() != 2 {
                            return Err(ShardError::InvalidSource(
                                "level max/imax must have 2 entries".into(),
                            ));
                        }
                        for item in arr {
                            let x = item.as_u64().ok_or_else(|| {
                                ShardError::InvalidSource(
                                    "level max/imax entry is not an integer".into(),
                                )
                            })?;
                            add_level(cx, x)?;
                        }
                    } else if let Some(p) = rec.get("param") {
                        let nid = p.as_u64().ok_or_else(|| {
                            ShardError::InvalidSource("level.param is not an integer".into())
                        })?;
                        add_name(cx, nid)?;
                    }
                }
                Ok(())
            }

            fn add_expr(cx: &mut Ctx<'_>, eid: u64) -> Result<(), ShardError> {
                if eid >= cx.exprs_seen || eid as usize >= cx.exprs.len() {
                    return Err(ShardError::InvalidSource(format!(
                        "forward expression reference to expr id {eid} at line {} byte offset {}",
                        cx.line, cx.offset
                    )));
                }
                let idx = eid as usize;
                if cx.expr_mark[idx] != cx.gen {
                    cx.expr_mark[idx] = cx.gen;
                    cx.c_exprs.push(eid as u32);
                    let rec = &cx.exprs[idx].record;
                    let shape = expr_shape(rec, cx.line, cx.offset)?;
                    match shape {
                        ExprShape::Const { name, us } => {
                            cx.const_refs.push(name);
                            add_name(cx, name)?;
                            for l in us {
                                add_level(cx, l)?;
                            }
                        }
                        ExprShape::App(f, a) => {
                            add_expr(cx, f)?;
                            add_expr(cx, a)?;
                        }
                        ExprShape::Lam { name, ty, body }
                        | ExprShape::Forall { name, ty, body } => {
                            add_name(cx, name)?;
                            add_expr(cx, ty)?;
                            add_expr(cx, body)?;
                        }
                        ExprShape::Let {
                            name,
                            ty,
                            value,
                            body,
                        } => {
                            add_name(cx, name)?;
                            add_expr(cx, ty)?;
                            add_expr(cx, value)?;
                            add_expr(cx, body)?;
                        }
                        ExprShape::Proj {
                            type_name,
                            structure,
                        } => {
                            cx.const_refs.push(type_name);
                            add_name(cx, type_name)?;
                            add_expr(cx, structure)?;
                        }
                        ExprShape::Mdata { expr } => {
                            add_expr(cx, expr)?;
                        }
                        ExprShape::Sort(l) => {
                            add_level(cx, l)?;
                        }
                        ExprShape::Leaf => {}
                    }
                }
                Ok(())
            }

            {
                let mut cx = Ctx {
                    names: &names,
                    levels: &levels,
                    exprs: &exprs,
                    names_seen,
                    levels_seen,
                    exprs_seen,
                    line,
                    offset,
                    gen,
                    name_mark: &mut name_mark,
                    level_mark: &mut level_mark,
                    expr_mark: &mut expr_mark,
                    c_names: &mut c_names,
                    c_levels: &mut c_levels,
                    c_exprs: &mut c_exprs,
                    const_refs: &mut const_refs,
                };
                for nid in name_ref_ids {
                    add_name(&mut cx, nid)?;
                }
                for root in expr_roots {
                    add_expr(&mut cx, root)?;
                }
            }

            // Resolve edges: expression const/proj names + declaration `all` ids.
            let mut edges: Vec<u32> = Vec::new();
            let mut dep_refs: Vec<u64> = const_refs;
            dep_refs.extend_from_slice(&decl.all_ids);
            dep_refs.sort_unstable();
            dep_refs.dedup();
            for nid in dep_refs {
                match name_to_decl.get(&nid) {
                    Some(&t) if t < i as u32 => edges.push(t),
                    Some(&t) if t == i as u32 => {}
                    Some(&t) => {
                        forward_const_refs += 1;
                        if forward_examples.len() < 16 {
                            let name = resolver
                                .resolve(nid)
                                .unwrap_or_else(|_| format!("<name id {nid}>"));
                            forward_examples.push(RefExample {
                                name,
                                line,
                                offset,
                                target_ordinal: Some(t),
                            });
                        }
                    }
                    None => {
                        unresolved_const_refs += 1;
                        if unresolved_examples.len() < 16 {
                            let name = resolver
                                .resolve(nid)
                                .unwrap_or_else(|_| format!("<name id {nid}>"));
                            unresolved_examples.push(RefExample {
                                name,
                                line,
                                offset,
                                target_ordinal: None,
                            });
                        }
                    }
                }
            }
            edges.sort_unstable();
            edges.dedup();

            c_names.sort_unstable();
            c_levels.sort_unstable();
            c_exprs.sort_unstable();
            let primary_name = resolver.resolve(decl.primary_name_id).map_err(|e| {
                ShardError::InvalidSource(format!(
                    "cannot resolve primary name id {} for declaration at line {} byte offset {}: {e}",
                    decl.primary_name_id, line, offset
                ))
            })?;
            decl.edges = edges;
            decl.primary_name = primary_name;
            decl.closure = PrimClosure {
                names: c_names,
                levels: c_levels,
                exprs: c_exprs,
            };
        }

        let mut kinds = KindCounts::default();
        for d in &decls {
            kinds.add(d.kind);
        }
        let stats = SourceStats {
            source_bytes: total_bytes,
            complete_bytes,
            trailing_partial_bytes,
            complete_input: trailing_partial_bytes == 0,
            lines: complete_records,
            decls: decls.len() as u64,
            kinds,
            name_records: names.len() as u64,
            level_records: levels.len() as u64,
            expr_records: exprs.len() as u64,
            meta_records,
            max_name_id: names.len() as u64,
            max_level_id: levels.len() as u64,
            max_expr_id: exprs.len().saturating_sub(1) as u64,
            sha256: hex(&hasher.finalize()),
            unresolved_const_refs,
            forward_const_refs,
        };

        Ok(ExportModel {
            meta,
            meta_line,
            names,
            levels,
            exprs,
            decls,
            stats,
            forward_ref_examples: forward_examples,
            unresolved_ref_examples: unresolved_examples,
        })
    }

    pub(crate) fn name_line(&self, id: u32) -> &JVal {
        &self.names[(id - 1) as usize].record
    }

    pub(crate) fn name_line_no(&self, id: u32) -> u64 {
        self.names[(id - 1) as usize].line
    }

    pub(crate) fn level_line(&self, id: u32) -> &JVal {
        &self.levels[(id - 1) as usize].record
    }

    pub(crate) fn level_line_no(&self, id: u32) -> u64 {
        self.levels[(id - 1) as usize].line
    }

    pub(crate) fn expr_line(&self, id: u32) -> &JVal {
        &self.exprs[id as usize].record
    }

    pub(crate) fn expr_line_no(&self, id: u32) -> u64 {
        self.exprs[id as usize].line
    }

    pub(crate) fn name_count(&self) -> usize {
        self.names.len()
    }

    pub(crate) fn level_count(&self) -> usize {
        self.levels.len()
    }

    pub(crate) fn expr_count(&self) -> usize {
        self.exprs.len()
    }

    pub(crate) fn meta_line_bytes(&self) -> &[u8] {
        &self.meta_line
    }

    pub fn deps_of(&self, ordinal: u32) -> &[u32] {
        &self.decls[ordinal as usize].edges
    }

    pub fn closure_of(&self, ordinal: u32) -> &PrimClosure {
        &self.decls[ordinal as usize].closure
    }

    pub fn decl_name(&self, ordinal: u32) -> &str {
        &self.decls[ordinal as usize].primary_name
    }

    pub(crate) fn name_out_bound(&self, id: u32) -> Result<u64, ShardError> {
        self.names
            .get((id.saturating_sub(1)) as usize)
            .filter(|_| id >= 1)
            .map(|r| r.out_bytes_bound)
            .ok_or_else(|| {
                ShardError::InvalidSource(format!("name id {id} not present in source model"))
            })
    }

    pub(crate) fn level_out_bound(&self, id: u32) -> Result<u64, ShardError> {
        self.levels
            .get((id.saturating_sub(1)) as usize)
            .filter(|_| id >= 1)
            .map(|r| r.out_bytes_bound)
            .ok_or_else(|| {
                ShardError::InvalidSource(format!("level id {id} not present in source model"))
            })
    }

    pub(crate) fn expr_out_bound(&self, id: u32) -> Result<u64, ShardError> {
        self.exprs
            .get(id as usize)
            .map(|r| r.out_bytes_bound)
            .ok_or_else(|| {
                ShardError::InvalidSource(format!("expr id {id} not present in source model"))
            })
    }

    pub(crate) fn decl_record(&self, ordinal: u32) -> &JVal {
        &self.decls[ordinal as usize].record
    }

    pub fn requires_closed_source(&self) -> Result<(), ShardError> {
        if self.stats.forward_const_refs > 0 || self.stats.unresolved_const_refs > 0 {
            let mut msg = format!(
                "source prefix is not declaration-dependency closed: {} forward and {} unresolved constant reference(s)",
                self.stats.forward_const_refs, self.stats.unresolved_const_refs
            );
            for ex in self
                .forward_ref_examples
                .iter()
                .chain(self.unresolved_ref_examples.iter())
                .take(4)
            {
                msg.push_str(&format!(
                    "; `{}` at line {} byte offset {}",
                    ex.name, ex.line, ex.offset
                ));
            }
            return Err(ShardError::InvalidSource(msg));
        }
        Ok(())
    }
}
