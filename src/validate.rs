//! Streaming validation of a standalone shard stream.
//!
//! Checks:
//! * first record is a supported meta header (`format` 3.1.x);
//! * every record is valid JSON with a recognised shape;
//! * Name/Level/Expr indices are sequential and unique (duplicate or gap is
//!   rejected citing index/line/byte offset);
//! * every primitive reference is backward (no forward record references);
//! * declaration constant names are unique, and every constant referenced by a
//!   declaration's type/value expressions or `all` arrays was declared earlier
//!   in the same shard (or by the same declaration package) — a forward or
//!   undeclared constant is rejected citing the offending name/line/offset.

use std::collections::HashMap;
use std::io::BufRead;

use crate::error::{ShardError, Violation};
use crate::json::{self, JVal};
use crate::types::{Coverage, DeclKind, KindCounts, MetaInfo};

const MAX_VIOLATIONS: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShardCheck {
    pub valid: bool,
    pub violations: Vec<Violation>,
    pub meta: Option<MetaInfo>,
    pub decls: u64,
    pub lines: u64,
    pub bytes: u64,
    pub names: u64,
    pub levels: u64,
    pub exprs: u64,
    pub kinds: KindCounts,
    /// Primary names of the declarations in the stream, in source order.
    pub decl_names: Vec<String>,
    pub coverage: Coverage,
}

impl ShardCheck {
    pub fn to_json(&self) -> String {
        let mut vs = Vec::new();
        for v in &self.violations {
            vs.push(JVal::Obj(vec![
                ("line".into(), JVal::Int(v.line as i64)),
                ("offset".into(), JVal::Int(v.offset as i64)),
                (
                    "name".into(),
                    match &v.name {
                        Some(n) => JVal::Str(n.clone()),
                        None => JVal::Null,
                    },
                ),
                ("message".into(), JVal::Str(v.message.clone())),
            ]));
        }
        let root = JVal::Obj(vec![
            (
                "schema".into(),
                JVal::Str("lean-export-shard/validate/v1".into()),
            ),
            ("valid".into(), JVal::Bool(self.valid)),
            ("decls".into(), JVal::Int(self.decls as i64)),
            ("lines".into(), JVal::Int(self.lines as i64)),
            ("bytes".into(), JVal::Int(self.bytes as i64)),
            ("name_records".into(), JVal::Int(self.names as i64)),
            ("level_records".into(), JVal::Int(self.levels as i64)),
            ("expr_records".into(), JVal::Int(self.exprs as i64)),
            ("kinds".into(), self.kinds.to_json()),
            ("coverage".into(), self.coverage.to_json()),
            ("violations".into(), JVal::Arr(vs)),
        ]);
        root.to_pretty_string()
    }
}

#[derive(Clone)]
struct NameEntry {
    pre: u64,
    comp: String,
}

#[derive(Clone, Copy)]
enum ExprNode {
    Const { name: u64 },
    Proj { type_name: u64, structure: u64 },
    App(u64, u64),
    Lam { ty: u64, body: u64 },
    Forall { ty: u64, body: u64 },
    Let { ty: u64, value: u64, body: u64 },
    Mdata(u64),
    Sort,
    Leaf,
}

struct Validator {
    violations: Vec<Violation>,
    omitted: u64,
    meta: Option<MetaInfo>,
    names: Vec<NameEntry>,
    levels: u64,
    exprs: Vec<ExprNode>,
    declared_consts: HashMap<String, (u64, u64)>,
    expr_mark: Vec<u32>,
    decl_gen: u32,
    decls: u64,
    decl_names: Vec<String>,
    kinds: KindCounts,
}

impl Validator {
    fn new() -> Self {
        Validator {
            violations: Vec::new(),
            omitted: 0,
            meta: None,
            names: Vec::new(),
            levels: 0,
            exprs: Vec::new(),
            declared_consts: HashMap::new(),
            expr_mark: Vec::new(),
            decl_gen: 0,
            decls: 0,
            decl_names: Vec::new(),
            kinds: KindCounts::default(),
        }
    }

    fn push(&mut self, line: u64, offset: u64, name: Option<String>, message: String) {
        if self.violations.len() < MAX_VIOLATIONS {
            self.violations.push(Violation {
                line,
                offset,
                name,
                message,
            });
        } else {
            self.omitted += 1;
        }
    }

    fn resolve_name(&self, id: u64) -> Result<String, String> {
        if id == 0 {
            return Ok(String::new());
        }
        if id as usize > self.names.len() {
            return Err(format!("name id {id} is not defined"));
        }
        let mut chain: Vec<&str> = Vec::new();
        let mut cur = id;
        let mut depth = 0usize;
        loop {
            if cur == 0 {
                break;
            }
            if cur as usize > self.names.len() {
                return Err(format!("name pre-chain id {cur} is not defined"));
            }
            let e = &self.names[(cur - 1) as usize];
            chain.push(e.comp.as_str());
            cur = e.pre;
            depth += 1;
            if depth > 4096 {
                return Err(format!("name id {id} pre-chain too deep/cyclic"));
            }
        }
        let mut out = String::new();
        for comp in chain.iter().rev() {
            if !out.is_empty() {
                out.push('.');
            }
            out.push_str(comp);
        }
        Ok(out)
    }

    fn req_u64(&mut self, obj: &JVal, key: &str, line: u64, offset: u64, ctx: &str) -> Option<u64> {
        match obj.get(key).and_then(|v| v.as_u64()) {
            Some(v) => Some(v),
            None => {
                let m = format!("{ctx} at line {line} byte offset {offset}: missing/invalid integer field `{key}`");
                self.push(line, offset, None, m);
                None
            }
        }
    }

    fn collect_u64_array(
        &mut self,
        obj: &JVal,
        key: &str,
        out: &mut Vec<u64>,
        line: u64,
        offset: u64,
        ctx: &str,
    ) {
        match obj.get(key).and_then(|v| v.as_array()) {
            Some(arr) => {
                for item in arr {
                    match item.as_u64() {
                        Some(v) => out.push(v),
                        None => {
                            let m = format!("{ctx} at line {line} byte offset {offset}: non-integer entry in `{key}`");
                            self.push(line, offset, None, m);
                        }
                    }
                }
            }
            None => {
                let m = format!(
                    "{ctx} at line {line} byte offset {offset}: missing/invalid array `{key}`"
                );
                self.push(line, offset, None, m);
            }
        }
    }

    fn process_name(&mut self, value: &JVal, line: u64, offset: u64) {
        let id = match self.req_u64(value, "in", line, offset, "name record") {
            Some(v) => v,
            None => return,
        };
        let expected = self.names.len() as u64 + 1;
        if id != expected {
            let kind = if id >= 1 && id <= self.names.len() as u64 {
                "duplicate name index"
            } else {
                "non-sequential name index (gap)"
            };
            self.push(
                line,
                offset,
                None,
                format!("{kind} {id} at line {line} byte offset {offset} (expected next index {expected})"),
            );
            return;
        }
        let (pre, comp) = if let Some(s) = value.get("str") {
            let pre = self
                .req_u64(s, "pre", line, offset, "name.str")
                .unwrap_or(0);
            let comp = s.get("str").and_then(|v| v.as_str()).map(|s| s.to_string());
            match comp {
                Some(c) => (pre, c),
                None => {
                    self.push(
                        line,
                        offset,
                        None,
                        format!(
                            "name.str at line {line} byte offset {offset}: missing string `str`"
                        ),
                    );
                    return;
                }
            }
        } else if let Some(n) = value.get("num") {
            let pre = self
                .req_u64(n, "pre", line, offset, "name.num")
                .unwrap_or(0);
            let comp = n.get("i").and_then(|v| v.as_i64()).map(|i| i.to_string());
            match comp {
                Some(c) => (pre, c),
                None => {
                    self.push(
                        line,
                        offset,
                        None,
                        format!(
                            "name.num at line {line} byte offset {offset}: missing integer `i`"
                        ),
                    );
                    return;
                }
            }
        } else {
            self.push(
                line,
                offset,
                None,
                format!("name record at line {line} byte offset {offset}: neither `str` nor `num`"),
            );
            return;
        };
        if pre >= id {
            self.push(
                line,
                offset,
                None,
                format!("forward reference to name index {pre} in name record at line {line} byte offset {offset} (current id {id})"),
            );
            self.names.push(NameEntry { pre: 0, comp });
        } else {
            self.names.push(NameEntry { pre, comp });
        }
    }

    fn check_level_ref(
        &mut self,
        lid: u64,
        current_levels: u64,
        line: u64,
        offset: u64,
        ctx: &str,
    ) {
        if lid == 0 {
            return;
        }
        if lid > current_levels {
            self.push(
                line,
                offset,
                None,
                format!("forward reference to level index {lid} in {ctx} at line {line} byte offset {offset} (only {current_levels} levels defined so far)"),
            );
        }
    }

    fn process_level(&mut self, value: &JVal, line: u64, offset: u64) {
        let id = match self.req_u64(value, "il", line, offset, "level record") {
            Some(v) => v,
            None => return,
        };
        let expected = self.levels + 1;
        if id != expected {
            let kind = if id >= 1 && id <= self.levels {
                "duplicate level index"
            } else {
                "non-sequential level index (gap)"
            };
            self.push(
                line,
                offset,
                None,
                format!("{kind} {id} at line {line} byte offset {offset} (expected next index {expected})"),
            );
            return;
        }
        let prev_levels = self.levels;
        let mut ok = true;
        if let Some(s) = value.get("succ") {
            match s.as_u64() {
                Some(l) => self.check_level_ref(l, prev_levels, line, offset, "level.succ"),
                None => {
                    self.push(
                        line,
                        offset,
                        None,
                        format!("level.succ at line {line} byte offset {offset}: not an integer"),
                    );
                    ok = false;
                }
            }
        } else if let Some(m) = value.get("max").or_else(|| value.get("imax")) {
            match m.as_array() {
                Some(arr) if arr.len() == 2 => {
                    for item in arr {
                        match item.as_u64() {
                            Some(l) => {
                                self.check_level_ref(l, prev_levels, line, offset, "level.max/imax")
                            }
                            None => {
                                self.push(line, offset, None, format!("level.max/imax at line {line} byte offset {offset}: non-integer entry"));
                                ok = false;
                            }
                        }
                    }
                }
                _ => {
                    self.push(line, offset, None, format!("level.max/imax at line {line} byte offset {offset}: expected array of length 2"));
                    ok = false;
                }
            }
        } else if let Some(p) = value.get("param") {
            match p.as_u64() {
                Some(nid) => {
                    if nid == 0 || nid as usize > self.names.len() {
                        self.push(
                            line,
                            offset,
                            None,
                            format!("forward reference to name index {nid} in level.param at line {line} byte offset {offset} (only {} names defined so far)", self.names.len()),
                        );
                        ok = false;
                    }
                }
                None => {
                    self.push(
                        line,
                        offset,
                        None,
                        format!("level.param at line {line} byte offset {offset}: not an integer"),
                    );
                    ok = false;
                }
            }
        } else {
            self.push(
                line,
                offset,
                None,
                format!("level record at line {line} byte offset {offset}: no succ/max/imax/param"),
            );
            ok = false;
        }
        if ok {
            self.levels += 1;
        } else {
            // Keep index progression usable for diagnostics by counting the record.
            self.levels += 1;
        }
    }

    fn check_name_ref(
        &mut self,
        nid: u64,
        current_names: usize,
        line: u64,
        offset: u64,
        ctx: &str,
    ) -> bool {
        if nid == 0 || nid as usize > current_names {
            self.push(
                line,
                offset,
                None,
                format!("forward reference to name index {nid} in {ctx} at line {line} byte offset {offset} (only {current_names} names defined so far)"),
            );
            return false;
        }
        true
    }

    fn check_expr_ref(
        &mut self,
        eid: u64,
        current_exprs: usize,
        current_id: u64,
        line: u64,
        offset: u64,
        ctx: &str,
    ) {
        if eid >= current_id || eid as usize >= current_exprs {
            self.push(
                line,
                offset,
                None,
                format!("forward reference to expr index {eid} in {ctx} at line {line} byte offset {offset} (current expr id {current_id})"),
            );
        }
    }

    fn process_expr(&mut self, value: &JVal, line: u64, offset: u64) {
        let id = match self.req_u64(value, "ie", line, offset, "expression record") {
            Some(v) => v,
            None => return,
        };
        let expected = self.exprs.len() as u64;
        if id != expected {
            let kind = if id < expected && id <= expected && expected > 0 {
                "duplicate expr index"
            } else {
                "non-sequential expr index (gap)"
            };
            self.push(
                line,
                offset,
                None,
                format!("{kind} {id} at line {line} byte offset {offset} (expected next index {expected})"),
            );
            return;
        }
        let cur_exprs = self.exprs.len();
        let cur_names = self.names.len();
        let cur_levels = self.levels;
        let node = if let Some(c) = value.get("const") {
            let name = self
                .req_u64(c, "name", line, offset, "Expr.const")
                .unwrap_or_default();
            self.check_name_ref(name, cur_names, line, offset, "Expr.const.name");
            if let Some(arr) = c.get("us").and_then(|v| v.as_array()) {
                for item in arr {
                    match item.as_u64() {
                        Some(l) => {
                            self.check_level_ref(l, cur_levels, line, offset, "Expr.const.us")
                        }
                        None => {
                            self.push(line, offset, None, format!("Expr.const.us at line {line} byte offset {offset}: non-integer level id"));
                        }
                    }
                }
            } else {
                self.push(line, offset, None, format!("Expr.const at line {line} byte offset {offset}: missing/invalid `us` array"));
            }
            ExprNode::Const { name }
        } else if let Some(a) = value.get("app") {
            let f = self.req_u64(a, "fn", line, offset, "Expr.app").unwrap_or(0);
            let g = self
                .req_u64(a, "arg", line, offset, "Expr.app")
                .unwrap_or(0);
            self.check_expr_ref(f, cur_exprs, id, line, offset, "Expr.app.fn");
            self.check_expr_ref(g, cur_exprs, id, line, offset, "Expr.app.arg");
            ExprNode::App(f, g)
        } else if let Some(l) = value.get("lam").or_else(|| value.get("forallE")) {
            let is_lam = value.get("lam").is_some();
            let ctx = if is_lam { "Expr.lam" } else { "Expr.forallE" };
            let name = self.req_u64(l, "name", line, offset, ctx).unwrap_or(0);
            let ty = self.req_u64(l, "type", line, offset, ctx).unwrap_or(0);
            let body = self.req_u64(l, "body", line, offset, ctx).unwrap_or(0);
            self.check_name_ref(name, cur_names, line, offset, ctx);
            self.check_expr_ref(ty, cur_exprs, id, line, offset, ctx);
            self.check_expr_ref(body, cur_exprs, id, line, offset, ctx);
            if is_lam {
                ExprNode::Lam { ty, body }
            } else {
                ExprNode::Forall { ty, body }
            }
        } else if let Some(l) = value.get("letE") {
            let name = self
                .req_u64(l, "name", line, offset, "Expr.letE")
                .unwrap_or(0);
            let ty = self
                .req_u64(l, "type", line, offset, "Expr.letE")
                .unwrap_or(0);
            let val = self
                .req_u64(l, "value", line, offset, "Expr.letE")
                .unwrap_or(0);
            let body = self
                .req_u64(l, "body", line, offset, "Expr.letE")
                .unwrap_or(0);
            self.check_name_ref(name, cur_names, line, offset, "Expr.letE");
            self.check_expr_ref(ty, cur_exprs, id, line, offset, "Expr.letE");
            self.check_expr_ref(val, cur_exprs, id, line, offset, "Expr.letE");
            self.check_expr_ref(body, cur_exprs, id, line, offset, "Expr.letE");
            ExprNode::Let {
                ty,
                value: val,
                body,
            }
        } else if let Some(p) = value.get("proj") {
            let tn = self
                .req_u64(p, "typeName", line, offset, "Expr.proj")
                .unwrap_or(0);
            let st = self
                .req_u64(p, "struct", line, offset, "Expr.proj")
                .unwrap_or(0);
            self.check_name_ref(tn, cur_names, line, offset, "Expr.proj.typeName");
            self.check_expr_ref(st, cur_exprs, id, line, offset, "Expr.proj.struct");
            ExprNode::Proj {
                type_name: tn,
                structure: st,
            }
        } else if let Some(m) = value.get("mdata") {
            let e = self
                .req_u64(m, "expr", line, offset, "Expr.mdata")
                .unwrap_or(0);
            self.check_expr_ref(e, cur_exprs, id, line, offset, "Expr.mdata");
            ExprNode::Mdata(e)
        } else if let Some(s) = value.get("sort") {
            match s.as_u64() {
                Some(l) => {
                    self.check_level_ref(l, cur_levels, line, offset, "Expr.sort");
                    let _ = l;
                    ExprNode::Sort
                }
                None => {
                    self.push(line, offset, None, format!("Expr.sort at line {line} byte offset {offset}: not an integer level id"));
                    ExprNode::Leaf
                }
            }
        } else if let Some(b) = value.get("bvar") {
            if b.as_u64().is_none() {
                self.push(
                    line,
                    offset,
                    None,
                    format!(
                        "Expr.bvar at line {line} byte offset {offset}: not a non-negative integer de Bruijn index"
                    ),
                );
            }
            ExprNode::Leaf
        } else if let Some(n) = value.get("natVal") {
            match n.as_str() {
                Some(s) if !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()) => {}
                _ => self.push(
                    line,
                    offset,
                    None,
                    format!(
                        "Expr.natVal at line {line} byte offset {offset}: not a non-negative decimal string"
                    ),
                ),
            }
            ExprNode::Leaf
        } else if let Some(st) = value.get("strVal") {
            if st.as_str().is_none() {
                self.push(
                    line,
                    offset,
                    None,
                    format!("Expr.strVal at line {line} byte offset {offset}: not a string"),
                );
            }
            ExprNode::Leaf
        } else {
            self.push(
                line,
                offset,
                None,
                format!("unrecognised expression shape at line {line} byte offset {offset}"),
            );
            ExprNode::Leaf
        };
        self.exprs.push(node);
    }

    fn parse_decl_fields(
        &mut self,
        value: &JVal,
        kind: DeclKind,
        line: u64,
        offset: u64,
    ) -> Option<DeclFieldsLite> {
        let ctx = format!("{} declaration", kind.as_str());
        let inner = match value.get(kind.as_str()) {
            Some(v) if v.as_object().is_some() => v,
            _ => {
                self.push(
                    line,
                    offset,
                    None,
                    format!(
                        "{ctx} at line {line} byte offset {offset}: missing/non-object `{}`",
                        kind.as_str()
                    ),
                );
                return None;
            }
        };
        let mut f = DeclFieldsLite::default();
        match kind {
            DeclKind::Axiom => {
                let name = self.req_u64(inner, "name", line, offset, &ctx)?;
                f.declared.push(name);
                f.primary = Some(name);
                f.const_refs.push(name);
                self.collect_u64_array(inner, "levelParams", &mut f.name_refs, line, offset, &ctx);
                let ty = self.req_u64(inner, "type", line, offset, &ctx)?;
                f.expr_roots.push(ty);
            }
            DeclKind::Def | DeclKind::Thm | DeclKind::Opaque => {
                let name = self.req_u64(inner, "name", line, offset, &ctx)?;
                f.declared.push(name);
                f.primary = Some(name);
                f.const_refs.push(name);
                self.collect_u64_array(inner, "levelParams", &mut f.name_refs, line, offset, &ctx);
                let ty = self.req_u64(inner, "type", line, offset, &ctx)?;
                let val = self.req_u64(inner, "value", line, offset, &ctx)?;
                f.expr_roots.push(ty);
                f.expr_roots.push(val);
                self.collect_u64_array(inner, "all", &mut f.const_refs, line, offset, &ctx);
                self.collect_u64_array(inner, "all", &mut f.name_refs, line, offset, &ctx);
            }
            DeclKind::Quot => {
                let name = self.req_u64(inner, "name", line, offset, &ctx)?;
                f.declared.push(name);
                f.primary = Some(name);
                f.const_refs.push(name);
                self.collect_u64_array(inner, "levelParams", &mut f.name_refs, line, offset, &ctx);
                let ty = self.req_u64(inner, "type", line, offset, &ctx)?;
                f.expr_roots.push(ty);
            }
            DeclKind::Inductive => {
                let types = match inner.get("types").and_then(|v| v.as_array()) {
                    Some(a) if !a.is_empty() => a,
                    _ => {
                        self.push(
                            line,
                            offset,
                            None,
                            format!(
                                "{ctx} at line {line} byte offset {offset}: missing/empty `types`"
                            ),
                        );
                        return None;
                    }
                };
                for (i, t) in types.iter().enumerate() {
                    let name = self.req_u64(t, "name", line, offset, &ctx)?;
                    f.declared.push(name);
                    if i == 0 {
                        f.primary = Some(name);
                    }
                    f.const_refs.push(name);
                    f.name_refs.push(name);
                    self.collect_u64_array(t, "levelParams", &mut f.name_refs, line, offset, &ctx);
                    self.collect_u64_array(t, "all", &mut f.const_refs, line, offset, &ctx);
                    self.collect_u64_array(t, "all", &mut f.name_refs, line, offset, &ctx);
                    self.collect_u64_array(t, "ctors", &mut f.const_refs, line, offset, &ctx);
                    self.collect_u64_array(t, "ctors", &mut f.name_refs, line, offset, &ctx);
                    let ty = self.req_u64(t, "type", line, offset, &ctx)?;
                    f.expr_roots.push(ty);
                }
                let ctors = match inner.get("ctors").and_then(|v| v.as_array()) {
                    Some(a) => a,
                    None => {
                        self.push(
                            line,
                            offset,
                            None,
                            format!("{ctx} at line {line} byte offset {offset}: missing `ctors`"),
                        );
                        return None;
                    }
                };
                for c in ctors {
                    let name = self.req_u64(c, "name", line, offset, &ctx)?;
                    f.declared.push(name);
                    f.const_refs.push(name);
                    f.name_refs.push(name);
                    self.collect_u64_array(c, "levelParams", &mut f.name_refs, line, offset, &ctx);
                    let induct = self.req_u64(c, "induct", line, offset, &ctx)?;
                    f.const_refs.push(induct);
                    f.name_refs.push(induct);
                    let ty = self.req_u64(c, "type", line, offset, &ctx)?;
                    f.expr_roots.push(ty);
                }
                let recs = match inner.get("recs").and_then(|v| v.as_array()) {
                    Some(a) => a,
                    None => {
                        self.push(
                            line,
                            offset,
                            None,
                            format!("{ctx} at line {line} byte offset {offset}: missing `recs`"),
                        );
                        return None;
                    }
                };
                for r in recs {
                    let name = self.req_u64(r, "name", line, offset, &ctx)?;
                    f.declared.push(name);
                    f.const_refs.push(name);
                    f.name_refs.push(name);
                    self.collect_u64_array(r, "levelParams", &mut f.name_refs, line, offset, &ctx);
                    self.collect_u64_array(r, "all", &mut f.const_refs, line, offset, &ctx);
                    self.collect_u64_array(r, "all", &mut f.name_refs, line, offset, &ctx);
                    let ty = self.req_u64(r, "type", line, offset, &ctx)?;
                    f.expr_roots.push(ty);
                    let rules = match r.get("rules").and_then(|v| v.as_array()) {
                        Some(a) => a,
                        None => {
                            self.push(
                                line,
                                offset,
                                None,
                                format!(
                                    "{ctx} at line {line} byte offset {offset}: missing `rules`"
                                ),
                            );
                            return None;
                        }
                    };
                    for rule in rules {
                        let ctor = self.req_u64(rule, "ctor", line, offset, &ctx)?;
                        f.const_refs.push(ctor);
                        f.name_refs.push(ctor);
                        let rhs = self.req_u64(rule, "rhs", line, offset, &ctx)?;
                        f.expr_roots.push(rhs);
                    }
                }
            }
        }
        Some(f)
    }

    fn process_decl(&mut self, value: &JVal, kind: DeclKind, line: u64, offset: u64) {
        let f = match self.parse_decl_fields(value, kind, line, offset) {
            Some(f) => f,
            None => return,
        };
        // Structural name-index checks (names must have been emitted already).
        let n_names = self.names.len();
        let mut structural_refs: Vec<u64> = f.name_refs.clone();
        structural_refs.extend_from_slice(&f.const_refs);
        structural_refs.sort_unstable();
        structural_refs.dedup();
        for &nid in &structural_refs {
            self.check_name_ref(nid, n_names, line, offset, "declaration");
        }
        // Resolve and register declared constant names (own package first).
        let mut own_names: Vec<String> = Vec::new();
        let mut registered_any = false;
        for &nid in &f.declared {
            let name = match self.resolve_name(nid) {
                Ok(n) => n,
                Err(e) => {
                    let m = format!(
                        "declaration at line {line} byte offset {offset}: cannot resolve declared name id {nid}: {e}"
                    );
                    self.push(line, offset, None, m);
                    continue;
                }
            };
            if let Some(&(first_line, first_off)) = self.declared_consts.get(&name) {
                self.push(
                    line,
                    offset,
                    Some(name.clone()),
                    format!(
                        "duplicate declaration name `{name}` at line {line} byte offset {offset} (first declared at line {first_line} byte offset {first_off})"
                    ),
                );
                own_names.push(name);
            } else {
                self.declared_consts.insert(name.clone(), (line, offset));
                own_names.push(name);
                registered_any = true;
            }
        }
        let _ = registered_any;
        // Constant-name references from declaration metadata (`all`, ctors, induct, rule.ctor, names).
        for &nid in &f.const_refs {
            let name = match self.resolve_name(nid) {
                Ok(n) => n,
                Err(e) => {
                    self.push(
                        line,
                        offset,
                        None,
                        format!(
                            "forward reference to name index {nid} in {} declaration at line {line} byte offset {offset}: {e}",
                            kind.as_str()
                        ),
                    );
                    continue;
                }
            };
            if !self.declared_consts.contains_key(&name) {
                self.push(
                    line,
                    offset,
                    Some(name.clone()),
                    format!(
                        "forward reference: constant `{name}` is used by {} declaration at line {line} byte offset {offset} before its declaration"
                        , kind.as_str()
                    ),
                );
            }
        }
        // Traverse expression roots for constant dependencies.
        let mut const_expr_refs: Vec<u64> = Vec::new();
        let mut stack: Vec<u64> = Vec::new();
        for &r in &f.expr_roots {
            stack.push(r);
        }
        self.decl_gen = self.decl_gen.wrapping_add(1);
        if self.decl_gen == 0 {
            self.decl_gen = 1;
            for m in self.expr_mark.iter_mut() {
                *m = 0;
            }
        }
        let gen = self.decl_gen;
        if self.expr_mark.len() < self.exprs.len() {
            self.expr_mark.resize(self.exprs.len(), 0);
        }
        while let Some(e) = stack.pop() {
            if e as usize >= self.exprs.len() {
                self.push(
                    line,
                    offset,
                    None,
                    format!("reference to undefined/future expr index {e} in declaration at line {line} byte offset {offset}"),
                );
                continue;
            }
            let idx = e as usize;
            if self.expr_mark[idx] == gen {
                continue;
            }
            self.expr_mark[idx] = gen;
            match self.exprs[idx] {
                ExprNode::Const { name } => const_expr_refs.push(name),
                ExprNode::Proj {
                    type_name,
                    structure,
                } => {
                    const_expr_refs.push(type_name);
                    stack.push(structure);
                }
                ExprNode::App(f1, f2) => {
                    stack.push(f1);
                    stack.push(f2);
                }
                ExprNode::Lam { ty, body } | ExprNode::Forall { ty, body } => {
                    stack.push(ty);
                    stack.push(body);
                }
                ExprNode::Let { ty, value, body } => {
                    stack.push(ty);
                    stack.push(value);
                    stack.push(body);
                }
                ExprNode::Mdata(inner) => stack.push(inner),
                ExprNode::Sort | ExprNode::Leaf => {}
            }
        }
        const_expr_refs.sort_unstable();
        const_expr_refs.dedup();
        let primary_label = f
            .primary
            .and_then(|id| self.resolve_name(id).ok())
            .unwrap_or_else(|| "<unknown>".to_string());
        for nid in const_expr_refs {
            let name = match self.resolve_name(nid) {
                Ok(n) => n,
                Err(_) => continue,
            };
            if !self.declared_consts.contains_key(&name) {
                self.push(
                    line,
                    offset,
                    Some(name.clone()),
                    format!(
                        "forward reference: constant `{name}` is used at line {line} byte offset {offset} by declaration `{primary_label}` before its declaration"
                    ),
                );
            }
        }
        self.decl_names.push(primary_label);
        self.decls += 1;
        self.kinds.add(kind);
    }
}

#[derive(Default)]
struct DeclFieldsLite {
    declared: Vec<u64>,
    primary: Option<u64>,
    name_refs: Vec<u64>,
    const_refs: Vec<u64>,
    expr_roots: Vec<u64>,
}

pub fn validate_report<R: BufRead>(mut reader: R) -> Result<ShardCheck, ShardError> {
    let mut v = Validator::new();
    let mut buf: Vec<u8> = Vec::new();
    let mut offset = 0u64;
    let mut line_no = 0u64;
    let mut record_lines = 0u64;
    loop {
        buf.clear();
        let n = reader.read_until(b'\n', &mut buf)?;
        if n == 0 {
            break;
        }
        let ended_nl = buf.last() == Some(&b'\n');
        let data_len = if ended_nl { buf.len() - 1 } else { buf.len() };
        let data = &buf[..data_len];
        let cur_line = line_no + 1;
        // Blank/whitespace-only lines are skipped (consistent with the index
        // scan): they count toward bytes/offset but not toward the line count.
        if data.iter().all(|c| matches!(*c, b' ' | b'\t' | b'\r')) {
            offset += n as u64;
            line_no = cur_line;
            continue;
        }
        let value = match json::parse(data) {
            Ok(v) => v,
            Err(e) => {
                let what = if ended_nl {
                    "invalid JSON record"
                } else {
                    "unterminated/invalid JSON record at end of shard"
                };
                v.push(
                    cur_line,
                    offset,
                    None,
                    format!("{what} at line {cur_line} byte offset {offset}: {e}"),
                );
                offset += n as u64;
                line_no = cur_line;
                // Drain the remaining input to EOF so coverage bytes reflect the
                // whole scanned shard rather than truncating at the first
                // violation (record counts stay partial, which is expected for a
                // rejected stream).
                let mut rest = Vec::new();
                loop {
                    rest.clear();
                    match reader.read_until(b'\n', &mut rest) {
                        Ok(0) => break,
                        Ok(n2) => {
                            offset += n2 as u64;
                            line_no += 1;
                        }
                        Err(_) => break,
                    }
                }
                break;
            }
        };
        line_no = cur_line;
        record_lines += 1;
        if record_lines == 1 {
            if value.get("meta").is_none() {
                v.push(
                    cur_line,
                    offset,
                    None,
                    format!(
                        "first record at line {cur_line} byte offset {offset} is not a meta header"
                    ),
                );
            } else {
                let text = std::str::from_utf8(data)
                    .map_err(|_| ShardError::InvalidSource("meta line is not UTF-8".into()))?;
                match MetaInfo::from_line(text.trim_end_matches('\r')) {
                    Ok(m) => v.meta = Some(m),
                    Err(e) => v.push(1, offset, None, format!("invalid meta header: {e}")),
                }
            }
        } else if value.get("meta").is_some() {
            v.push(
                cur_line,
                offset,
                None,
                format!("unexpected second meta record at line {cur_line} byte offset {offset}"),
            );
        } else if value.get("in").is_some() {
            v.process_name(&value, cur_line, offset);
        } else if value.get("il").is_some() {
            v.process_level(&value, cur_line, offset);
        } else if value.get("ie").is_some() {
            v.process_expr(&value, cur_line, offset);
        } else {
            let kind = value.as_object().and_then(|o| {
                if o.len() == 1 {
                    DeclKind::from_key(&o[0].0)
                } else {
                    None
                }
            });
            match kind {
                Some(k) => v.process_decl(&value, k, cur_line, offset),
                None => v.push(
                    cur_line,
                    offset,
                    None,
                    format!("unknown record shape at line {cur_line} byte offset {offset}"),
                ),
            }
        }
        offset += n as u64;
    }
    if v.meta.is_none() && record_lines == 0 {
        v.push(1, 0, None, "missing meta header".to_string());
    }
    if v.omitted > 0 {
        v.push(
            line_no,
            offset,
            None,
            format!("{} additional violation(s) omitted", v.omitted),
        );
    }
    let mut coverage = Coverage {
        decls: v.decls,
        lines: record_lines,
        bytes: offset,
        exprs: v.exprs.len() as u64,
        names: v.names.len() as u64,
        levels: v.levels,
    };
    coverage.bytes = offset;
    let valid = v.violations.is_empty();
    Ok(ShardCheck {
        valid,
        violations: v.violations,
        meta: v.meta,
        decls: v.decls,
        lines: record_lines,
        bytes: offset,
        names: v.names.len() as u64,
        levels: v.levels,
        exprs: v.exprs.len() as u64,
        kinds: v.kinds,
        decl_names: v.decl_names,
        coverage,
    })
}

pub fn validate<R: BufRead>(reader: R) -> Result<ShardCheck, ShardError> {
    let check = validate_report(reader)?;
    if check.valid {
        Ok(check)
    } else {
        Err(ShardError::InvalidShard(check.violations))
    }
}
