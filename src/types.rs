//! Shared public types: declaration kinds, budgets, meta and coverage.

use crate::error::ShardError;
use crate::json::JVal;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeclKind {
    Axiom,
    Def,
    Thm,
    Opaque,
    Quot,
    Inductive,
}

impl DeclKind {
    pub const ALL: [DeclKind; 6] = [
        DeclKind::Axiom,
        DeclKind::Def,
        DeclKind::Thm,
        DeclKind::Opaque,
        DeclKind::Quot,
        DeclKind::Inductive,
    ];

    pub fn from_key(key: &str) -> Option<DeclKind> {
        match key {
            "axiom" => Some(DeclKind::Axiom),
            "def" => Some(DeclKind::Def),
            "thm" => Some(DeclKind::Thm),
            "opaque" => Some(DeclKind::Opaque),
            "quot" => Some(DeclKind::Quot),
            "inductive" => Some(DeclKind::Inductive),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            DeclKind::Axiom => "axiom",
            DeclKind::Def => "def",
            DeclKind::Thm => "thm",
            DeclKind::Opaque => "opaque",
            DeclKind::Quot => "quot",
            DeclKind::Inductive => "inductive",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KindCounts {
    pub axiom: u64,
    pub def: u64,
    pub thm: u64,
    pub opaque: u64,
    pub quot: u64,
    pub inductive: u64,
}

impl KindCounts {
    pub fn add(&mut self, kind: DeclKind) {
        match kind {
            DeclKind::Axiom => self.axiom += 1,
            DeclKind::Def => self.def += 1,
            DeclKind::Thm => self.thm += 1,
            DeclKind::Opaque => self.opaque += 1,
            DeclKind::Quot => self.quot += 1,
            DeclKind::Inductive => self.inductive += 1,
        }
    }

    pub fn get(&self, kind: DeclKind) -> u64 {
        match kind {
            DeclKind::Axiom => self.axiom,
            DeclKind::Def => self.def,
            DeclKind::Thm => self.thm,
            DeclKind::Opaque => self.opaque,
            DeclKind::Quot => self.quot,
            DeclKind::Inductive => self.inductive,
        }
    }

    pub fn total(&self) -> u64 {
        self.axiom + self.def + self.thm + self.opaque + self.quot + self.inductive
    }

    pub fn to_json(&self) -> JVal {
        JVal::Obj(vec![
            ("axiom".into(), JVal::Int(self.axiom as i64)),
            ("def".into(), JVal::Int(self.def as i64)),
            ("thm".into(), JVal::Int(self.thm as i64)),
            ("opaque".into(), JVal::Int(self.opaque as i64)),
            ("quot".into(), JVal::Int(self.quot as i64)),
            ("inductive".into(), JVal::Int(self.inductive as i64)),
        ])
    }

    pub fn from_json(v: &JVal) -> Result<KindCounts, String> {
        let g = |k: &str| -> Result<u64, String> {
            v.get(k)
                .and_then(|x| x.as_u64())
                .ok_or_else(|| format!("missing/invalid kind count {k}"))
        };
        Ok(KindCounts {
            axiom: g("axiom")?,
            def: g("def")?,
            thm: g("thm")?,
            opaque: g("opaque")?,
            quot: g("quot")?,
            inductive: g("inductive")?,
        })
    }
}

/// Planning budget. A zero field means unlimited. All nonzero fields are
/// hard upper bounds on the emitted shard's records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Budget {
    pub max_decls: u64,
    pub max_lines: u64,
    pub max_bytes: u64,
    pub max_exprs: u64,
}

impl Budget {
    pub fn is_unlimited(&self) -> bool {
        self.max_decls == 0 && self.max_lines == 0 && self.max_bytes == 0 && self.max_exprs == 0
    }

    /// Return the name of the first violated limit, or None if all nonzero
    /// limits are satisfied.
    pub fn violated(&self, decls: u64, lines: u64, bytes: u64, exprs: u64) -> Option<&'static str> {
        if self.max_decls > 0 && decls > self.max_decls {
            return Some("max_decls");
        }
        if self.max_lines > 0 && lines > self.max_lines {
            return Some("max_lines");
        }
        if self.max_bytes > 0 && bytes > self.max_bytes {
            return Some("max_bytes");
        }
        if self.max_exprs > 0 && exprs > self.max_exprs {
            return Some("max_exprs");
        }
        None
    }

    pub fn to_json(&self) -> JVal {
        JVal::Obj(vec![
            ("max_decls".into(), JVal::Int(self.max_decls as i64)),
            ("max_lines".into(), JVal::Int(self.max_lines as i64)),
            ("max_bytes".into(), JVal::Int(self.max_bytes as i64)),
            ("max_exprs".into(), JVal::Int(self.max_exprs as i64)),
        ])
    }

    pub fn from_json(v: &JVal) -> Result<Budget, String> {
        let g = |k: &str| -> Result<u64, String> {
            v.get(k)
                .and_then(|x| x.as_u64())
                .ok_or_else(|| format!("missing/invalid budget field {k}"))
        };
        Ok(Budget {
            max_decls: g("max_decls")?,
            max_lines: g("max_lines")?,
            max_bytes: g("max_bytes")?,
            max_exprs: g("max_exprs")?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetaInfo {
    pub exporter_name: String,
    pub exporter_version: String,
    pub format_version: String,
    pub lean_version: String,
    pub lean_githash: String,
    pub schema_exact: bool,
}

impl MetaInfo {
    pub fn from_line(line: &str) -> Result<MetaInfo, ShardError> {
        let m = lean_export_index::Meta::parse(line)
            .map_err(|e| ShardError::InvalidSource(format!("meta header rejected: {e}")))?;
        if m.format_major != 3 || m.format_minor != 1 {
            return Err(ShardError::InvalidSource(format!(
                "unsupported export format {} (this crate pins schema 3.1.x; 3.2 may change record shapes)",
                m.format_version
            )));
        }
        Ok(MetaInfo {
            exporter_name: m.exporter_name,
            exporter_version: m.exporter_version,
            format_version: m.format_version,
            lean_version: m.lean_version,
            lean_githash: m.lean_githash,
            schema_exact: m.schema_exact,
        })
    }

    pub fn to_json(&self) -> JVal {
        JVal::Obj(vec![
            ("schema_exact".into(), JVal::Bool(self.schema_exact)),
            (
                "exporter_name".into(),
                JVal::Str(self.exporter_name.clone()),
            ),
            (
                "exporter_version".into(),
                JVal::Str(self.exporter_version.clone()),
            ),
            (
                "format_version".into(),
                JVal::Str(self.format_version.clone()),
            ),
            ("lean_version".into(), JVal::Str(self.lean_version.clone())),
            ("lean_githash".into(), JVal::Str(self.lean_githash.clone())),
        ])
    }

    pub fn from_json(v: &JVal) -> Result<MetaInfo, String> {
        let s = |k: &str| -> Result<String, String> {
            v.get(k)
                .and_then(|x| x.as_str())
                .map(|s| s.to_string())
                .ok_or_else(|| format!("missing/invalid meta field {k}"))
        };
        Ok(MetaInfo {
            exporter_name: s("exporter_name")?,
            exporter_version: s("exporter_version")?,
            format_version: s("format_version")?,
            lean_version: s("lean_version")?,
            lean_githash: s("lean_githash")?,
            schema_exact: v
                .get("schema_exact")
                .and_then(|x| x.as_bool())
                .ok_or_else(|| "missing schema_exact".to_string())?,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Coverage {
    pub decls: u64,
    pub lines: u64,
    pub bytes: u64,
    pub exprs: u64,
    pub names: u64,
    pub levels: u64,
}

impl Coverage {
    pub fn to_json(&self) -> JVal {
        JVal::Obj(vec![
            ("decls".into(), JVal::Int(self.decls as i64)),
            ("lines".into(), JVal::Int(self.lines as i64)),
            ("bytes".into(), JVal::Int(self.bytes as i64)),
            ("expr_records".into(), JVal::Int(self.exprs as i64)),
            ("name_records".into(), JVal::Int(self.names as i64)),
            ("level_records".into(), JVal::Int(self.levels as i64)),
        ])
    }
}
