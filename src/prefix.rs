//! `prefix_info`: fast streaming inspection of an export prefix.
//!
//! A prefix of a valid lean4export stream truncated at a record boundary is
//! itself a valid lean4export prefix: the meta line is first and ids are
//! assigned sequentially. This module checks header/JSON/sequential-id
//! structure without building a full index or type-checking anything. It does
//! NOT verify that every reference points backward: constant-reference
//! direction (forward/unresolved references) is checked by `validate`, not by
//! `prefix_info`, so a structurally valid prefix can still contain
//! forward/unresolved constant references and report `prefix_valid=true`.

use std::io::BufRead;

use crate::error::ShardError;
use crate::json::JVal;
use crate::types::{DeclKind, KindCounts, MetaInfo};

#[derive(Debug, Clone, PartialEq)]
pub struct PrefixInfo {
    /// Raw bytes read from the input (including any trailing partial record).
    pub bytes: u64,
    /// Bytes covered by complete records (excludes trailing partial bytes).
    pub complete_bytes: u64,
    /// Complete records, including the meta header line.
    pub lines: u64,
    pub trailing_partial_bytes: u64,
    /// True when there is no trailing incomplete record.
    pub complete_input: bool,
    pub meta: Option<MetaInfo>,
    pub decls: u64,
    pub kinds: KindCounts,
    pub name_records: u64,
    pub level_records: u64,
    pub expr_records: u64,
    pub meta_records: u64,
    pub max_name_id: u64,
    pub max_level_id: u64,
    pub max_expr_id: u64,
    pub ids_contiguous: bool,
    pub prefix_valid: bool,
    pub validity_notes: Vec<String>,
    pub limits: Vec<String>,
}

impl PrefixInfo {
    pub fn to_json(&self) -> String {
        let root = JVal::Obj(vec![
            (
                "schema".into(),
                JVal::Str("lean-export-shard/prefix-info/v1".into()),
            ),
            ("bytes".into(), JVal::Int(self.bytes as i64)),
            (
                "complete_bytes".into(),
                JVal::Int(self.complete_bytes as i64),
            ),
            ("lines".into(), JVal::Int(self.lines as i64)),
            (
                "trailing_partial_bytes".into(),
                JVal::Int(self.trailing_partial_bytes as i64),
            ),
            ("complete_input".into(), JVal::Bool(self.complete_input)),
            (
                "meta".into(),
                match &self.meta {
                    Some(m) => m.to_json(),
                    None => JVal::Null,
                },
            ),
            ("decls".into(), JVal::Int(self.decls as i64)),
            ("kinds".into(), self.kinds.to_json()),
            ("name_records".into(), JVal::Int(self.name_records as i64)),
            ("level_records".into(), JVal::Int(self.level_records as i64)),
            ("expr_records".into(), JVal::Int(self.expr_records as i64)),
            ("meta_records".into(), JVal::Int(self.meta_records as i64)),
            ("max_name_id".into(), JVal::Int(self.max_name_id as i64)),
            ("max_level_id".into(), JVal::Int(self.max_level_id as i64)),
            ("max_expr_id".into(), JVal::Int(self.max_expr_id as i64)),
            ("ids_contiguous".into(), JVal::Bool(self.ids_contiguous)),
            ("prefix_valid".into(), JVal::Bool(self.prefix_valid)),
            (
                "validity_notes".into(),
                JVal::Arr(
                    self.validity_notes
                        .iter()
                        .map(|s| JVal::Str(s.clone()))
                        .collect(),
                ),
            ),
            (
                "limits".into(),
                JVal::Arr(self.limits.iter().map(|s| JVal::Str(s.clone())).collect()),
            ),
        ]);
        root.to_pretty_string()
    }
}

enum Head {
    Meta,
    Name(u64),
    Level(u64),
    Expr(u64),
    Decl(DeclKind),
    Unknown,
}

struct Scan<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Scan<'a> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    fn ws(&mut self) {
        while let Some(c) = self.peek() {
            if c == b' ' || c == b'\t' || c == b'\r' || c == b'\n' {
                self.i += 1;
            } else {
                break;
            }
        }
    }

    fn scan_string(&mut self) -> Result<(usize, usize, bool), String> {
        if self.peek() != Some(b'"') {
            return Err(format!("expected string at byte {}", self.i));
        }
        self.i += 1;
        let start = self.i;
        let mut escaped = false;
        loop {
            let c = self
                .peek()
                .ok_or_else(|| "unterminated string".to_string())?;
            self.i += 1;
            match c {
                b'"' => return Ok((start, self.i - 1, escaped)),
                b'\\' => {
                    escaped = true;
                    let e = self
                        .peek()
                        .ok_or_else(|| "unterminated escape".to_string())?;
                    self.i += 1;
                    match e {
                        b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => {}
                        b'u' => {
                            for _ in 0..4 {
                                let h =
                                    self.peek().ok_or_else(|| "short \\u escape".to_string())?;
                                self.i += 1;
                                if !h.is_ascii_hexdigit() {
                                    return Err(format!("bad \\u digit at byte {}", self.i - 1));
                                }
                            }
                        }
                        _ => return Err(format!("bad escape at byte {}", self.i - 1)),
                    }
                }
                c if c < 0x20 => {
                    return Err(format!(
                        "unescaped control byte in string at byte {}",
                        self.i - 1
                    ))
                }
                _ => {}
            }
        }
    }

    fn scan_number(&mut self, capture: bool) -> Result<Option<u64>, String> {
        let start = self.i;
        let mut neg = false;
        if self.peek() == Some(b'-') {
            neg = true;
            self.i += 1;
        }
        match self.peek() {
            Some(b'0') => {
                self.i += 1;
                if matches!(self.peek(), Some(b'0'..=b'9')) {
                    return Err(format!("leading zero at byte {start}"));
                }
            }
            Some(b'1'..=b'9') => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.i += 1;
                }
            }
            _ => return Err(format!("bad number at byte {start}")),
        }
        let mut is_float = false;
        if self.peek() == Some(b'.') {
            is_float = true;
            self.i += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(format!("bad fraction at byte {start}"));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.i += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            is_float = true;
            self.i += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.i += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(format!("bad exponent at byte {start}"));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.i += 1;
            }
        }
        if !capture || is_float || neg {
            return Ok(None);
        }
        let mut v: u64 = 0;
        for &d in &self.b[start..self.i] {
            v = v
                .checked_mul(10)
                .and_then(|x| x.checked_add((d - b'0') as u64))
                .ok_or_else(|| format!("integer overflow at byte {start}"))?;
        }
        Ok(Some(v))
    }

    fn skip_value(&mut self, depth: usize) -> Result<(), String> {
        if depth > 256 {
            return Err("nesting too deep".to_string());
        }
        self.ws();
        match self.peek() {
            Some(b'{') => {
                self.i += 1;
                self.ws();
                if self.peek() == Some(b'}') {
                    self.i += 1;
                    return Ok(());
                }
                loop {
                    self.ws();
                    self.scan_string()?;
                    self.ws();
                    if self.peek() != Some(b':') {
                        return Err(format!("expected ':' at byte {}", self.i));
                    }
                    self.i += 1;
                    self.skip_value(depth + 1)?;
                    self.ws();
                    match self.peek() {
                        Some(b',') => self.i += 1,
                        Some(b'}') => {
                            self.i += 1;
                            return Ok(());
                        }
                        _ => return Err(format!("expected ',' or '}}' at byte {}", self.i)),
                    }
                }
            }
            Some(b'[') => {
                self.i += 1;
                self.ws();
                if self.peek() == Some(b']') {
                    self.i += 1;
                    return Ok(());
                }
                loop {
                    self.skip_value(depth + 1)?;
                    self.ws();
                    match self.peek() {
                        Some(b',') => self.i += 1,
                        Some(b']') => {
                            self.i += 1;
                            return Ok(());
                        }
                        _ => return Err(format!("expected ',' or ']' at byte {}", self.i)),
                    }
                }
            }
            Some(b'"') => {
                self.scan_string()?;
                Ok(())
            }
            Some(b't') => {
                if self.b[self.i..].starts_with(b"true") {
                    self.i += 4;
                    Ok(())
                } else {
                    Err(format!("bad literal at byte {}", self.i))
                }
            }
            Some(b'f') => {
                if self.b[self.i..].starts_with(b"false") {
                    self.i += 5;
                    Ok(())
                } else {
                    Err(format!("bad literal at byte {}", self.i))
                }
            }
            Some(b'n') => {
                if self.b[self.i..].starts_with(b"null") {
                    self.i += 4;
                    Ok(())
                } else {
                    Err(format!("bad literal at byte {}", self.i))
                }
            }
            Some(c) if c == b'-' || c.is_ascii_digit() => {
                self.scan_number(false)?;
                Ok(())
            }
            Some(c) => Err(format!("unexpected byte 0x{c:02x} at {}", self.i)),
            None => Err("unexpected end of input".to_string()),
        }
    }
}

fn scan_record(line: &[u8]) -> Result<Head, String> {
    let mut p = Scan { b: line, i: 0 };
    p.ws();
    if p.peek() != Some(b'{') {
        return Err(format!("record does not start with '{{' at byte {}", p.i));
    }
    p.i += 1;
    p.ws();
    let mut key_count = 0usize;
    let mut has_meta = false;
    let mut in_present = false;
    let mut il_present = false;
    let mut ie_present = false;
    let mut in_id: Option<u64> = None;
    let mut il_id: Option<u64> = None;
    let mut ie_id: Option<u64> = None;
    let mut decl_kind: Option<DeclKind> = None;
    if p.peek() == Some(b'}') {
        p.i += 1;
    } else {
        loop {
            p.ws();
            let (start, end, escaped) = p.scan_string()?;
            let key: &[u8] = if escaped { b"" } else { &p.b[start..end] };
            p.ws();
            if p.peek() != Some(b':') {
                return Err(format!("expected ':' at byte {}", p.i));
            }
            p.i += 1;
            p.ws();
            key_count += 1;
            match key {
                b"in" => {
                    in_present = true;
                    in_id = p.scan_number(true)?;
                }
                b"il" => {
                    il_present = true;
                    il_id = p.scan_number(true)?;
                }
                b"ie" => {
                    ie_present = true;
                    ie_id = p.scan_number(true)?;
                }
                b"meta" => {
                    has_meta = true;
                    p.skip_value(1)?;
                }
                other => {
                    if let Ok(s) = std::str::from_utf8(other) {
                        if let Some(k) = DeclKind::from_key(s) {
                            decl_kind = Some(k);
                        }
                    }
                    p.skip_value(1)?;
                }
            }
            p.ws();
            match p.peek() {
                Some(b',') => p.i += 1,
                Some(b'}') => {
                    p.i += 1;
                    break;
                }
                _ => return Err(format!("expected ',' or '}}' at byte {}", p.i)),
            }
        }
    }
    p.ws();
    if p.i != line.len() {
        return Err(format!("trailing data at byte {}", p.i));
    }
    if has_meta {
        return Ok(Head::Meta);
    }
    if in_present {
        return match in_id {
            Some(id) => Ok(Head::Name(id)),
            None => Err("top-level `in` is not a non-negative integer".to_string()),
        };
    }
    if il_present {
        return match il_id {
            Some(id) => Ok(Head::Level(id)),
            None => Err("top-level `il` is not a non-negative integer".to_string()),
        };
    }
    if ie_present {
        return match ie_id {
            Some(id) => Ok(Head::Expr(id)),
            None => Err("top-level `ie` is not a non-negative integer".to_string()),
        };
    }
    if key_count == 1 || key_count == 0 {
        if let Some(k) = decl_kind {
            return Ok(Head::Decl(k));
        }
    }
    Ok(Head::Unknown)
}

pub fn prefix_info<R: BufRead>(mut reader: R) -> Result<PrefixInfo, ShardError> {
    let mut buf: Vec<u8> = Vec::new();
    let mut total_bytes = 0u64;
    let mut complete_bytes = 0u64;
    let mut complete_records = 0u64;
    let mut trailing_partial_bytes = 0u64;
    let mut meta: Option<MetaInfo> = None;
    let mut decls = 0u64;
    let mut kinds = KindCounts::default();
    let mut name_records = 0u64;
    let mut level_records = 0u64;
    let mut expr_records = 0u64;
    let mut meta_records = 0u64;
    let mut max_name_id = 0u64;
    let mut max_level_id = 0u64;
    let mut max_expr_id = 0u64;
    let mut ids_contiguous = true;
    let mut prefix_valid = true;
    let mut notes: Vec<String> = Vec::new();
    let mut ended_without_newline = false;
    let mut physical_line = 0u64;

    loop {
        buf.clear();
        let n = reader.read_until(b'\n', &mut buf)?;
        if n == 0 {
            break;
        }
        total_bytes += n as u64;
        physical_line += 1;
        let ended_nl = buf.last() == Some(&b'\n');
        let data_len = if ended_nl { buf.len() - 1 } else { buf.len() };
        let data = &buf[..data_len];
        // Blank/whitespace-only lines are skipped (consistent with
        // lean-export-index scan): their bytes count but they are not records.
        if data.iter().all(|c| matches!(*c, b' ' | b'\t' | b'\r')) {
            if ended_nl {
                complete_bytes += n as u64;
                continue;
            }
            trailing_partial_bytes = n as u64;
            break;
        }
        let head = match scan_record(data) {
            Ok(h) => h,
            Err(e) => {
                if !ended_nl {
                    // A no-newline tail is a truncation boundary only when it is
                    // not complete JSON. A complete JSON token (object or not)
                    // is a complete record: non-objects mark the prefix invalid,
                    // consistent with `scan` and `validate`.
                    if crate::json::parse(data).is_ok() {
                        prefix_valid = false;
                        let cur_line = physical_line;
                        notes.push(format!(
                            "final record at line {cur_line} byte offset {complete_bytes} is a complete JSON value but not a record object: {e}"
                        ));
                        complete_records += 1;
                        complete_bytes += n as u64;
                        continue;
                    }
                    trailing_partial_bytes = n as u64;
                    notes.push(format!(
                        "trailing {} bytes after line {} byte offset {} are an incomplete next record and are excluded from the prefix (scanner: {})",
                        n,
                        complete_records,
                        complete_bytes,
                        e
                    ));
                    break;
                }
                prefix_valid = false;
                let cur_line = physical_line;
                notes.push(format!(
                    "invalid JSON record at line {cur_line} byte offset {complete_bytes}: {e}"
                ));
                complete_records += 1;
                complete_bytes += n as u64;
                continue;
            }
        };
        let cur_line = physical_line;
        if complete_records == 0 {
            match head {
                Head::Meta => {
                    let text = match std::str::from_utf8(data) {
                        Ok(t) => t,
                        Err(_) => {
                            prefix_valid = false;
                            notes.push("meta header at line 1 is not valid UTF-8".to_string());
                            ""
                        }
                    };
                    match MetaInfo::from_line(text.trim_end_matches('\r')) {
                        Ok(m) => meta = Some(m),
                        Err(e) => {
                            prefix_valid = false;
                            notes.push(format!("meta header rejected: {e}"));
                        }
                    }
                    meta_records += 1;
                }
                _ => {
                    prefix_valid = false;
                    notes.push(format!(
                        "first record at line {cur_line} byte offset {complete_bytes} is not a meta header"
                    ));
                }
            }
        } else {
            match head {
                Head::Meta => {
                    meta_records += 1;
                    prefix_valid = false;
                    notes.push(format!(
                        "unexpected second meta record at line {cur_line} byte offset {complete_bytes}"
                    ));
                }
                Head::Name(id) => {
                    let expected = name_records + 1;
                    if id != expected {
                        ids_contiguous = false;
                        prefix_valid = false;
                        notes.push(format!(
                            "name index {id} at line {cur_line} byte offset {complete_bytes} is not the expected next index {expected} (gap or duplicate)"
                        ));
                    }
                    name_records += 1;
                    if id > max_name_id {
                        max_name_id = id;
                    }
                }
                Head::Level(id) => {
                    let expected = level_records + 1;
                    if id != expected {
                        ids_contiguous = false;
                        prefix_valid = false;
                        notes.push(format!(
                            "level index {id} at line {cur_line} byte offset {complete_bytes} is not the expected next index {expected} (gap or duplicate)"
                        ));
                    }
                    level_records += 1;
                    if id > max_level_id {
                        max_level_id = id;
                    }
                }
                Head::Expr(id) => {
                    let expected = expr_records;
                    if id != expected {
                        ids_contiguous = false;
                        prefix_valid = false;
                        notes.push(format!(
                            "expression index {id} at line {cur_line} byte offset {complete_bytes} is not the expected next index {expected} (gap or duplicate)"
                        ));
                    }
                    expr_records += 1;
                    if id > max_expr_id {
                        max_expr_id = id;
                    }
                }
                Head::Decl(kind) => {
                    decls += 1;
                    kinds.add(kind);
                }
                Head::Unknown => {
                    prefix_valid = false;
                    notes.push(format!(
                        "unknown record shape at line {cur_line} byte offset {complete_bytes}"
                    ));
                }
            }
        }
        if !ended_nl {
            ended_without_newline = true;
        }
        complete_records += 1;
        complete_bytes += n as u64;
    }

    if meta.is_none() && complete_records == 0 && trailing_partial_bytes == 0 {
        prefix_valid = false;
        notes.push("empty input: missing meta header".to_string());
    }
    if meta.is_none() && complete_records > 0 && !notes.iter().any(|n| n.contains("meta")) {
        prefix_valid = false;
        notes.push("missing meta header".to_string());
    }
    let complete_input = trailing_partial_bytes == 0;
    if complete_input {
        if ended_without_newline {
            notes.push(
                "input ends at a complete record boundary without a trailing newline; the final record is complete".to_string(),
            );
        } else {
            notes.push(
                "input ends at a complete record boundary with a trailing newline".to_string(),
            );
        }
    }
    notes.push(
        "a prefix of a lean4export stream truncated at a record boundary is itself a valid lean4export prefix; checks performed: meta header format 3.1.x, JSON syntax of complete records, sequential unique Name/Level/Expr indices; no kernel type-checking, no dependency-closure proof, and no constant-reference-direction check are performed by prefix_info (use `validate` for forward/unresolved reference checks)"
            .to_string(),
    );
    if !(meta.is_some() && ids_contiguous && prefix_valid) {
        prefix_valid = false;
    }
    let limits = vec![
        "prefix counts and sizes are lower bounds for the full export; they do not establish full-export shard feasibility".to_string(),
        "the published export is a single zstd frame; shared-base versus solution split cannot be measured from a prefix".to_string(),
        "solution declarations sit last in topological order; a prefix contains only earlier declarations".to_string(),
        "format schema pinned to 3.1.x; format 3.2 may change record shapes".to_string(),
        "a valid prefix is still incomplete: it does not tell whether the whole export fits any checker".to_string(),
    ];
    Ok(PrefixInfo {
        bytes: total_bytes,
        complete_bytes,
        lines: complete_records,
        trailing_partial_bytes,
        complete_input,
        meta,
        decls,
        kinds,
        name_records,
        level_records,
        expr_records,
        meta_records,
        max_name_id,
        max_level_id,
        max_expr_id,
        ids_contiguous,
        prefix_valid,
        validity_notes: notes,
        limits,
    })
}
