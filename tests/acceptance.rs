use std::collections::HashSet;
use std::fs::{self, File};
use std::io::BufReader;
use std::path::PathBuf;
use std::process::Command;

use lean_export_shard::json::parse as parse_json;
use lean_export_shard::{
    prefix_info, validate, validate_report, Budget, CostBasis, ExportModel, ShardManifest,
    ShardPlan, COMPOSITION_CAVEAT, CON_RON_ACCEPTED_DECLS, CON_RON_ACCEPTED_LINES,
    CON_RON_DECLINED_AT_LINES, CON_RON_DECLINE_MESSAGE, CON_RON_TOTAL_DECLS,
};

const META: &str = r#"{"meta":{"exporter":{"name":"lean4export","version":"3.1.0"},"format":{"version":"3.1.0"},"lean":{"githash":"5045d0056413266e57c625dcd7c365b10e377c52","version":"4.34.1"}}}"#;

fn crate_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn fixture(name: &str) -> PathBuf {
    crate_dir().join("fixtures").join(name)
}

fn m4_fixture(name: &str) -> PathBuf {
    crate_dir().join("../../m4-scratch").join(name)
}

fn scratch(test: &str) -> PathBuf {
    let p = crate_dir()
        .join("target")
        .join("test-scratch")
        .join(format!("{}-{}", test, std::process::id()));
    fs::create_dir_all(&p).unwrap();
    p
}

fn forward_broken_shard() -> String {
    format!(
        "{}\n{}\n{}\n{}\n{}\n{}\n{}\n",
        META,
        r#"{"in":1,"str":{"pre":0,"str":"B"}}"#,
        r#"{"in":2,"str":{"pre":0,"str":"A"}}"#,
        r#"{"ie":0,"sort":0}"#,
        r#"{"ie":1,"const":{"name":1,"us":[]}}"#,
        r#"{"axiom":{"isUnsafe":false,"levelParams":[],"name":2,"type":1}}"#,
        r#"{"axiom":{"isUnsafe":false,"levelParams":[],"name":1,"type":0}}"#,
    )
}

fn line_offset(text: &str, line_no_1_based: usize) -> u64 {
    let mut off = 0u64;
    for (i, l) in text.split_inclusive('\n').enumerate() {
        if i + 1 == line_no_1_based {
            return off;
        }
        off += l.len() as u64;
    }
    panic!("line {line_no_1_based} not found");
}

#[test]
fn prefix_info_reproduces_real_prefix_goldens() {
    let p1 = m4_fixture("export-head.ndjson");
    let p8 = m4_fixture("export-head-8MiB.ndjson");
    if !p1.exists() || !p8.exists() {
        eprintln!(
            "SKIP prefix_info_reproduces_real_prefix_goldens: m4 fixture absent ({} / {})",
            p1.display(),
            p8.display()
        );
        return;
    }
    let info1 = prefix_info(BufReader::new(File::open(&p1).unwrap())).unwrap();
    assert_eq!(info1.bytes, 7_733_248);
    assert_eq!(info1.complete_bytes, 7_733_222);
    assert_eq!(info1.lines, 148_137);
    assert_eq!(info1.trailing_partial_bytes, 26);
    assert!(!info1.complete_input);
    assert_eq!(info1.decls, 2_275);
    assert_eq!(info1.kinds.axiom, 3);
    assert_eq!(info1.kinds.def, 953);
    assert_eq!(info1.kinds.thm, 1_143);
    assert_eq!(info1.kinds.opaque, 1);
    assert_eq!(info1.kinds.quot, 4);
    assert_eq!(info1.kinds.inductive, 171);
    assert_eq!(info1.name_records, 13_618);
    assert_eq!(info1.level_records, 87);
    assert_eq!(info1.expr_records, 132_156);
    assert_eq!(info1.max_expr_id, 132_155);
    assert!(info1.ids_contiguous);
    assert!(
        info1.prefix_valid,
        "1 MiB complete prefix should be valid: {:?}",
        info1.validity_notes
    );
    let m = info1.meta.as_ref().unwrap();
    assert_eq!(m.exporter_name, "lean4export");
    assert_eq!(m.format_version, "3.1.0");
    assert_eq!(m.lean_version, "4.34.1");
    assert!(info1
        .validity_notes
        .iter()
        .any(|n| n.contains("valid lean4export prefix")));
    assert!(info1.limits.iter().any(|n| n.contains("single zstd frame")));
    assert!(info1
        .limits
        .iter()
        .any(|n| n.contains("lower bounds") || n.contains("do not establish full-export")));
    // JSON serialization is valid and contains the goldens.
    let j = info1.to_json();
    let v = parse_json(j.as_bytes()).unwrap();
    assert_eq!(v.get("decls").unwrap().as_u64(), Some(2_275));
    assert_eq!(v.get("prefix_valid").unwrap().as_bool(), Some(true));

    let info8 = prefix_info(BufReader::new(File::open(&p8).unwrap())).unwrap();
    assert_eq!(info8.bytes, 62_914_560);
    assert_eq!(info8.complete_bytes, 62_914_560);
    assert_eq!(info8.lines, 1_191_740);
    assert_eq!(info8.trailing_partial_bytes, 0);
    assert!(info8.complete_input);
    assert_eq!(info8.decls, 12_877);
    assert_eq!(info8.kinds.axiom, 3);
    assert_eq!(info8.kinds.def, 3_755);
    assert_eq!(info8.kinds.thm, 8_646);
    assert_eq!(info8.kinds.opaque, 4);
    assert_eq!(info8.kinds.quot, 4);
    assert_eq!(info8.kinds.inductive, 465);
    assert_eq!(info8.name_records, 79_813);
    assert_eq!(info8.level_records, 405);
    assert_eq!(info8.expr_records, 1_098_644);
    assert!(info8.ids_contiguous);
    assert!(
        info8.prefix_valid,
        "8 MiB prefix should be valid: {:?}",
        info8.validity_notes
    );
    assert!(info8
        .validity_notes
        .iter()
        .any(|n| n.contains("without a trailing newline")));
}

fn assert_shards_closed(model: &ExportModel, plan: &ShardPlan) {
    for sh in &plan.shards {
        assert!(!sh.decls.is_empty());
        let set: HashSet<u32> = sh.decls.iter().copied().collect();
        assert_eq!(
            set.len(),
            sh.decls.len(),
            "shard {} has duplicate decl ordinals",
            sh.id
        );
        for &d in &sh.decls {
            for &dep in model.deps_of(d) {
                assert!(
                    set.contains(&dep),
                    "shard {} member {} depends on {} which is not in the same shard",
                    sh.id,
                    model.decl_name(d),
                    model.decl_name(dep)
                );
            }
        }
    }
}

#[test]
fn real_prefix_plan_split_validate_determinism() {
    let path = m4_fixture("export-head.ndjson");
    if !path.exists() {
        eprintln!(
            "SKIP real_prefix_plan_split_validate_determinism: {} not present",
            path.display()
        );
        return;
    }
    let model = ExportModel::parse_prefix(BufReader::new(File::open(&path).unwrap())).unwrap();
    assert_eq!(model.stats.decls, 2_275);
    assert_eq!(model.stats.lines, 148_137);
    assert_eq!(model.stats.source_bytes, 7_733_248);
    assert_eq!(model.stats.complete_bytes, 7_733_222);
    assert_eq!(model.stats.trailing_partial_bytes, 26);
    assert_eq!(model.stats.unresolved_const_refs, 0);
    assert_eq!(model.stats.forward_const_refs, 0);

    let budget = Budget {
        max_decls: 2000,
        max_lines: 0,
        max_bytes: 0,
        max_exprs: 0,
    };
    let plan = model.plan(&budget).unwrap();
    assert!(
        plan.shards.len() >= 2,
        "expected >=2 shards, got {}",
        plan.shards.len()
    );
    assert_eq!(plan.unique_covered, 2_275);
    assert!(plan.unplaceable.is_empty());
    assert!(plan.total_member_occurrences > plan.unique_covered);
    assert!(plan.duplication_factor > 1.0);
    assert!(!plan.duplicated.is_empty());
    let expect_factor = plan.total_member_occurrences as f64 / plan.unique_covered as f64;
    assert!((plan.duplication_factor - expect_factor).abs() < 1e-12);
    assert_shards_closed(&model, &plan);
    for sh in &plan.shards {
        assert!(sh.decls.len() as u64 <= budget.max_decls);
        assert_eq!(sh.projected_decls, sh.decls.len() as u64);
    }
    let plan_again = model.plan(&budget).unwrap();
    assert_eq!(plan, plan_again);
    assert_eq!(plan.to_json(), plan_again.to_json());

    // Tighter budget: some late declarations' single closure is too large.
    let tight = Budget {
        max_decls: 900,
        ..Budget::default()
    };
    let plan_tight = model.plan(&tight).unwrap();
    assert!(plan_tight.shards.len() >= 2);
    assert!(
        !plan_tight.unplaceable.is_empty(),
        "expected unplaceable names at max_decls=900"
    );
    assert!(plan_tight.unplaceable.iter().all(|u| u.closure_decls > 900));
    assert!(plan_tight.unplaceable.iter().all(|u| !u.name.is_empty()));
    assert!(plan_tight.unique_covered < 2_275);
    assert_shards_closed(&model, &plan_tight);
    let plan_tight2 = model.plan(&tight).unwrap();
    assert_eq!(plan_tight, plan_tight2);

    // Emit + validate + manifest round-trip and determinism.
    let dir_a = scratch("real-split-a");
    let dir_b = scratch("real-split-b");
    let res_a = model.split_to(&plan, &dir_a).unwrap();
    let res_b = model.split_to(&plan, &dir_b).unwrap();
    assert_eq!(res_a.shards.len(), plan.shards.len());
    assert_eq!(res_a.shards, res_b.shards);
    let meta_line = META;
    for sh in &res_a.shards {
        let p = dir_a.join(&sh.file);
        let bytes = fs::read(&p).unwrap();
        assert_eq!(bytes.len() as u64, sh.bytes);
        let first_line = bytes.split(|&b| b == b'\n').next().unwrap();
        assert_eq!(std::str::from_utf8(first_line).unwrap(), meta_line);
        let chk = validate(BufReader::new(File::open(&p).unwrap())).unwrap();
        assert!(chk.valid);
        assert_eq!(chk.decls, sh.decls);
        assert_eq!(chk.lines, sh.lines);
        assert_eq!(chk.bytes, sh.bytes);
        assert_eq!(chk.coverage.decls, sh.decls);
        assert_eq!(chk.coverage.lines, sh.lines);
        assert_eq!(chk.coverage.bytes, sh.bytes);
        assert_eq!(chk.coverage.exprs, sh.expr_records);
        assert_eq!(chk.coverage.names, sh.name_records);
        assert_eq!(chk.coverage.levels, sh.level_records);
        assert!(plan
            .budget
            .violated(
                chk.coverage.decls,
                chk.coverage.lines,
                chk.coverage.bytes,
                chk.coverage.exprs
            )
            .is_none());
        // Deterministic bytes across repeated runs.
        assert_eq!(bytes, fs::read(dir_b.join(&sh.file)).unwrap());
    }
    assert_eq!(
        fs::read(dir_a.join("manifest.json")).unwrap(),
        fs::read(dir_b.join("manifest.json")).unwrap()
    );
    let m = res_a.manifest.clone();
    assert_eq!(m.composition_caveat, COMPOSITION_CAVEAT);
    assert_eq!(
        m.composition_caveat,
        "shards passing individually does NOT prove the whole export passes because composition is not checked; feasibility blocked on unknown shared-base size (single zstd frame; solution declarations last in topological order)."
    );
    assert_eq!(m.checker_capacity.tool, "con-ron");
    assert_eq!(m.checker_capacity.accepted_lines, CON_RON_ACCEPTED_LINES);
    assert_eq!(m.checker_capacity.accepted_decls, CON_RON_ACCEPTED_DECLS);
    assert_eq!(m.checker_capacity.total_decls, CON_RON_TOTAL_DECLS);
    assert_eq!(
        m.checker_capacity.declined_at_lines,
        CON_RON_DECLINED_AT_LINES
    );
    assert_eq!(m.checker_capacity.decline_message, CON_RON_DECLINE_MESSAGE);
    assert_eq!(
        m.checker_capacity.decline_message,
        "declined: arena: expr constructor at capacity"
    );
    let expect_frac = CON_RON_ACCEPTED_DECLS as f64 / CON_RON_TOTAL_DECLS as f64;
    assert!((m.checker_capacity.accepted_decl_fraction - expect_frac).abs() < 1e-5);
    assert!(m
        .checker_capacity
        .arena_caveat
        .contains("per-expression arena/constructor capacity"));
    assert!(m
        .checker_capacity
        .arena_caveat
        .contains("per-declaration count"));
    assert!(m
        .checker_capacity
        .shared_base_caveat
        .contains("single zstd frame"));
    assert!(m
        .checker_capacity
        .shared_base_caveat
        .contains("solution declarations sit last"));
    assert_eq!(m.coverage.source_decls, 2_275);
    assert_eq!(m.coverage.covered_unique_decls, 2_275);
    assert_eq!(m.coverage.source_lines, 148_137);
    assert_eq!(m.coverage.source_bytes, 7_733_248);
    assert_eq!(m.coverage.total_shard_decls, plan.total_member_occurrences);
    let sum_lines: u64 = m.shards.iter().map(|s| s.lines).sum();
    let sum_bytes: u64 = m.shards.iter().map(|s| s.bytes).sum();
    assert_eq!(m.coverage.total_shard_lines, sum_lines);
    assert_eq!(m.coverage.total_shard_bytes, sum_bytes);
    assert!(m.coverage.decl_coverage_fraction > 0.999);
    assert!(!m.limits.is_empty());
    assert!(m
        .limits
        .iter()
        .any(|l| l.contains("composition is not checked") || l.contains(COMPOSITION_CAVEAT)));
    assert!(m
        .limits
        .iter()
        .any(|l| l.contains("3.1") && l.contains("3.2")));
    assert!(m.verify_shards(&dir_a).is_empty());
    // JSON round-trip.
    let text = m.to_json();
    let m2 = ShardManifest::from_json(&text).unwrap();
    assert_eq!(m, m2);
    assert_eq!(m.to_json(), m2.to_json());
    let disk = fs::read_to_string(dir_a.join("manifest.json")).unwrap();
    assert_eq!(disk, text);
}

#[test]
fn synthetic_graph_plan_closed_shards_dup_unplaceable_deterministic() {
    let path = fixture("synth-small.ndjson");
    let model = ExportModel::parse_prefix(BufReader::new(File::open(&path).unwrap())).unwrap();
    assert_eq!(model.stats.decls, 4);
    let b3 = Budget {
        max_decls: 3,
        ..Budget::default()
    };
    let plan = model.plan(&b3).unwrap();
    assert!(plan.shards.len() >= 2, "expected >=2 shards");
    assert!(plan.unplaceable.is_empty());
    assert_eq!(plan.unique_covered, 4);
    assert_eq!(plan.total_member_occurrences, 6);
    assert!((plan.duplication_factor - 1.5).abs() < 1e-12);
    assert_eq!(plan.duplicated, vec!["A".to_string(), "C".to_string()]);
    assert_shards_closed(&model, &plan);
    for sh in &plan.shards {
        assert_eq!(sh.decls.len(), 3);
    }
    assert_eq!(plan, model.plan(&b3).unwrap());

    // Emit and validate; every dependency is in the same shard (closure).
    let out = scratch("synth-out");
    let res = model.split_to(&plan, &out).unwrap();
    assert_eq!(res.shards.len(), plan.shards.len());
    for sh in &res.shards {
        let p = out.join(&sh.file);
        let chk = validate(BufReader::new(File::open(&p).unwrap())).unwrap();
        assert!(chk.valid);
        assert_eq!(chk.decls, 3);
    }
    // Unplaceable case.
    let b2 = Budget {
        max_decls: 2,
        ..Budget::default()
    };
    let plan2 = model.plan(&b2).unwrap();
    assert_eq!(plan2.shards.len(), 2);
    assert_eq!(plan2.unplaceable.len(), 1);
    assert_eq!(plan2.unplaceable[0].name, "D");
    assert_eq!(plan2.unplaceable[0].ordinal, 3);
    assert!(plan2.unplaceable[0].reason.contains("max_decls"));
    assert_eq!(plan2.unplaceable[0].closure_decls, 3);
    assert_shards_closed(&model, &plan2);
    assert_eq!(plan2, model.plan(&b2).unwrap());

    // Line budget (max_lines=6 fits shard {A,B} exactly: meta+2 names+1 expr+2 decls).
    let line_budget = Budget {
        max_lines: 6,
        ..Budget::default()
    };
    let plan_l = model.plan(&line_budget).unwrap();
    assert_eq!(plan_l.shards.len(), 1);
    assert_eq!(plan_l.shards[0].projected_lines, 6);
    assert_eq!(plan_l.shards[0].decls.len(), 2);
    let unpl: Vec<String> = plan_l.unplaceable.iter().map(|u| u.name.clone()).collect();
    assert_eq!(unpl, vec!["C".to_string(), "D".to_string()]);
    assert!(plan_l.unplaceable[0].reason.contains("max_lines"));
    // Expr budget: C/D closures need 2+ expressions, A/B closure needs 1.
    let expr_budget = Budget {
        max_exprs: 1,
        ..Budget::default()
    };
    let plan_e = model.plan(&expr_budget).unwrap();
    assert_eq!(plan_e.shards.len(), 1);
    assert_eq!(plan_e.shards[0].projected_exprs, 1);
    let unpl_e: Vec<String> = plan_e.unplaceable.iter().map(|u| u.name.clone()).collect();
    assert_eq!(unpl_e, vec!["C".to_string(), "D".to_string()]);
    // Tiny byte budget makes everything unplaceable, citing max_bytes.
    let byte_budget = Budget {
        max_bytes: 10,
        ..Budget::default()
    };
    let plan_b = model.plan(&byte_budget).unwrap();
    assert!(plan_b.shards.is_empty());
    assert_eq!(plan_b.unplaceable.len(), 4);
    assert!(plan_b
        .unplaceable
        .iter()
        .all(|u| u.reason.contains("max_bytes")));
}

#[test]
fn validate_rejects_broken_and_accepts_emitted_shards() {
    // Explicit forward-referencing shard with known lines/offsets.
    let forward = forward_broken_shard();
    let off6 = line_offset(&forward, 6);
    let chk = validate_report(forward.as_bytes()).unwrap();
    assert!(!chk.valid);
    let fwd = chk
        .violations
        .iter()
        .find(|v| v.message.contains("forward reference") && v.name.as_deref() == Some("B"))
        .unwrap_or_else(|| panic!("no forward-ref violation for B: {:#?}", chk.violations));
    assert_eq!(fwd.line, 6);
    assert_eq!(fwd.offset, off6);
    assert!(fwd.message.contains("`B`"));
    let err = validate(forward.as_bytes()).unwrap_err();
    let es = err.to_string();
    assert!(es.contains("forward reference"), "{es}");
    assert!(es.contains("`B`"), "{es}");
    assert!(es.contains("line 6"), "{es}");
    assert!(es.contains(&format!("byte offset {off6}")), "{es}");

    // Duplicate expr index + duplicate declaration name, both derived from an
    // actually emitted real-prefix shard.
    let synth_model = ExportModel::parse_prefix(BufReader::new(
        File::open(fixture("synth-small.ndjson")).unwrap(),
    ))
    .unwrap();
    let plan = synth_model
        .plan(&Budget {
            max_decls: 3,
            ..Budget::default()
        })
        .unwrap();
    let out = scratch("validate-broken");
    let res = synth_model.split_to(&plan, &out).unwrap();
    for sh in &res.shards {
        let check = validate(BufReader::new(File::open(out.join(&sh.file)).unwrap())).unwrap();
        assert!(check.valid);
    }
    let shard1_path = out.join(&res.shards[1].file);
    let shard1 = fs::read_to_string(&shard1_path).unwrap();
    // shard1 is {A, C, D}: lines 2..4 names A,C,D; line5 expr0 sort;
    // line6 axiom A; line7 expr1 const A; line8 def C; line9 expr2 const C; line10 def D.
    let lines: Vec<&str> = shard1.lines().collect();
    assert_eq!(lines.len(), 10, "shard1 layout: {}", shard1);
    assert!(lines[6].contains(r#""const":{"name":1,"us":[]}"#) && lines[6].contains(r#""ie":1"#));
    assert!(lines[7].contains(r#""def""#) && lines[7].contains(r#""name":2"#));

    // (a) Forward reference: point expr1's const at D (name id 3), declared at line 10.
    let mut mut_lines = lines.clone();
    mut_lines[6] = r#"{"const":{"name":3,"us":[]},"ie":1}"#;
    let mut_fwd = format!("{}\n", mut_lines.join("\n"));
    let off = line_offset(&mut_fwd, 8);
    let rep = validate_report(mut_fwd.as_bytes()).unwrap();
    assert!(!rep.valid);
    let v = rep
        .violations
        .iter()
        .find(|v| v.message.contains("forward reference") && v.name.as_deref() == Some("D"))
        .unwrap_or_else(|| panic!("expected forward reference to D: {:#?}", rep.violations));
    assert_eq!(v.line, 8);
    assert_eq!(v.offset, off);
    assert!(v.message.contains("`D`"));
    assert!(validate(mut_fwd.as_bytes()).is_err());

    // (b) Duplicate index: rewrite expr1's ie from 1 to 0 (duplicate expr index 0).
    let mut dup_lines = lines.clone();
    dup_lines[6] = r#"{"const":{"name":1,"us":[]},"ie":0}"#;
    let dup = format!("{}\n", dup_lines.join("\n"));
    let off_dup = line_offset(&dup, 7);
    let rep = validate_report(dup.as_bytes()).unwrap();
    assert!(!rep.valid);
    let dv = rep
        .violations
        .iter()
        .find(|v| v.message.contains("duplicate expr index 0"))
        .unwrap_or_else(|| panic!("expected duplicate expr index: {:#?}", rep.violations));
    assert_eq!(dv.line, 7);
    assert_eq!(dv.offset, off_dup);
    let err = validate(dup.as_bytes()).unwrap_err().to_string();
    assert!(err.contains("duplicate expr index 0"), "{err}");
    assert!(err.contains("line 7"), "{err}");
    assert!(err.contains(&format!("byte offset {off_dup}")), "{err}");

    // (b2) Duplicate name index.
    let mut dupn = lines.clone();
    dupn[2] = r#"{"in":1,"str":{"pre":0,"str":"C"}}"#;
    let dupn_text = format!("{}\n", dupn.join("\n"));
    let repn = validate_report(dupn_text.as_bytes()).unwrap();
    assert!(!repn.valid);
    assert!(repn
        .violations
        .iter()
        .any(|v| v.message.contains("duplicate name index 1")));
    let off_n = line_offset(&dupn_text, 3);
    let nv = repn
        .violations
        .iter()
        .find(|v| v.message.contains("duplicate name index 1"))
        .unwrap();
    assert_eq!(nv.line, 3);
    assert_eq!(nv.offset, off_n);

    // (c) Duplicate declaration name: rewrite def C's name id 2 -> 1 (name `A`).
    let mut dupd: Vec<String> = lines.iter().map(|s| s.to_string()).collect();
    dupd[7] = dupd[7].replace(r#""name":2"#, r#""name":1"#);
    let dupd_text = format!("{}\n", dupd.join("\n"));
    let off_d = line_offset(&dupd_text, 8);
    let repd = validate_report(dupd_text.as_bytes()).unwrap();
    assert!(!repd.valid);
    let dd = repd
        .violations
        .iter()
        .find(|v| v.message.contains("duplicate declaration name `A`"))
        .unwrap_or_else(|| panic!("expected duplicate decl name: {:#?}", repd.violations));
    assert_eq!(dd.line, 8);
    assert_eq!(dd.offset, off_d);
    assert_eq!(dd.name.as_deref(), Some("A"));
}

#[test]
fn from_index_matches_model_plan_and_edges() {
    let m4 = m4_fixture("export-head.ndjson");
    if !m4.exists() {
        eprintln!(
            "SKIP from_index_matches_model_plan_and_edges: {} not present",
            m4.display()
        );
        return;
    }
    let idx_dir = scratch("from-index");
    let idx_path = idx_dir.join("prefix.idx");
    let tmp_dir = idx_dir.join("tmp");
    fs::create_dir_all(&tmp_dir).unwrap();
    let reader = BufReader::with_capacity(
        256 * 1024,
        File::open(m4_fixture("export-head.ndjson")).unwrap(),
    );
    let opts = lean_export_index::BuildOptions {
        tmp_dir: Some(tmp_dir),
        ..Default::default()
    };
    let (_stats, summary) = lean_export_index::build_index(reader, &idx_path, opts).unwrap();
    assert_eq!(summary.decl_records, 2_275);
    let idx = lean_export_index::Index::open(&idx_path).unwrap();
    assert_eq!(idx.record_count(), 2_275);
    let model = ExportModel::parse_prefix(BufReader::new(
        File::open(m4_fixture("export-head.ndjson")).unwrap(),
    ))
    .unwrap();
    // Cross-check dependency edges for every declaration against the index.
    for i in 0..2_275u32 {
        let rec = idx.record(i).unwrap();
        assert_eq!(
            rec.edges,
            model.deps_of(i),
            "edge mismatch at ordinal {i} ({})",
            model.decl_name(i)
        );
    }
    let b = Budget {
        max_decls: 2000,
        ..Budget::default()
    };
    let plan_idx = ShardPlan::from_index(&idx, &b).unwrap();
    let plan_model = model.plan(&b).unwrap();
    assert_eq!(plan_idx.cost_basis, CostBasis::IndexDeclarationRecordsOnly);
    assert_eq!(plan_model.cost_basis, CostBasis::ExactPrefixStream);
    assert_eq!(plan_idx.shards.len(), plan_model.shards.len());
    for (a, bsh) in plan_idx.shards.iter().zip(plan_model.shards.iter()) {
        assert_eq!(a.decls, bsh.decls);
        assert_eq!(a.file, bsh.file);
    }
    assert_eq!(plan_idx.unique_covered, plan_model.unique_covered);
    assert_eq!(
        plan_idx.total_member_occurrences,
        plan_model.total_member_occurrences
    );
    assert_eq!(plan_idx.duplication_factor, plan_model.duplication_factor);
    assert_eq!(plan_idx.duplicated, plan_model.duplicated);
    assert_eq!(plan_idx.unplaceable.len(), plan_model.unplaceable.len());
    // Tight budget comparison on decls/unplaceable names.
    let btight = Budget {
        max_decls: 900,
        ..Budget::default()
    };
    let pi = ShardPlan::from_index(&idx, &btight).unwrap();
    let pm = model.plan(&btight).unwrap();
    let ni: Vec<&str> = pi.unplaceable.iter().map(|u| u.name.as_str()).collect();
    let nm: Vec<&str> = pm.unplaceable.iter().map(|u| u.name.as_str()).collect();
    assert_eq!(ni, nm);
    assert_eq!(pi.shards.len(), pm.shards.len());
}

#[test]
fn version_gate_and_nonclosed_source_rejected() {
    let meta32 = r#"{"meta":{"exporter":{"name":"lean4export","version":"3.1.0"},"format":{"version":"3.2.0"},"lean":{"githash":"5045d0056413266e57c625dcd7c365b10e377c52","version":"4.34.1"}}}"#;
    let text = format!("{meta32}\n{}\n", r#"{"ie":0,"sort":0}"#);
    let err = ExportModel::parse_prefix(text.as_bytes())
        .unwrap_err()
        .to_string();
    assert!(err.contains("unsupported export format 3.2.0"), "{err}");
    assert!(err.contains("3.1"), "{err}");

    let forward = forward_broken_shard();
    let model = ExportModel::parse_prefix(forward.as_bytes()).unwrap();
    assert_eq!(model.stats.forward_const_refs, 1);
    assert_eq!(model.forward_ref_examples[0].name, "B");
    assert_eq!(model.forward_ref_examples[0].line, 6);
    let err = model.plan(&Budget::default()).unwrap_err().to_string();
    assert!(err.contains("not declaration-dependency closed"), "{err}");
    assert!(err.contains("forward"), "{err}");
    assert!(err.contains("`B`"), "{err}");
    assert!(err.contains("line 6"), "{err}");
}

fn run_cli(args: &[&str]) -> std::process::Output {
    let bin = env!("CARGO_BIN_EXE_lean-export-shard");
    Command::new(bin).args(args).output().expect("spawn CLI")
}

fn out_text(o: &std::process::Output) -> String {
    let mut s = String::from_utf8_lossy(&o.stdout).into_owned();
    s.push_str(&String::from_utf8_lossy(&o.stderr));
    s
}

#[test]
fn cli_plan_validate_manifest_prefix_info_work() {
    let out_a = scratch("cli-out-a");
    let out_b = scratch("cli-out-b");
    let synth = fixture("synth-small.ndjson");
    let synth_s = synth.to_str().unwrap();
    let a_s = out_a.to_str().unwrap();
    let b_s = out_b.to_str().unwrap();

    let o = run_cli(&["plan", synth_s, "--out", a_s, "--max-decls", "3", "--json"]);
    assert!(o.status.success(), "plan failed: {}", out_text(&o));
    let pv = parse_json(&o.stdout).unwrap();
    assert_eq!(
        pv.get("schema").unwrap().as_str(),
        Some("lean-export-shard/plan/v1")
    );
    assert_eq!(pv.get("shards").unwrap().as_array().unwrap().len(), 2);
    assert!((pv.get("duplication_factor").unwrap().as_f64().unwrap() - 1.5).abs() < 1e-6);
    assert_eq!(pv.get("unplaceable").unwrap().as_array().unwrap().len(), 0);
    let o2 = run_cli(&["plan", synth_s, "--out", b_s, "--max-decls", "3", "--json"]);
    assert!(o2.status.success(), "plan2 failed: {}", out_text(&o2));
    assert_eq!(o.stdout, o2.stdout);
    assert_eq!(
        fs::read(out_a.join("manifest.json")).unwrap(),
        fs::read(out_b.join("manifest.json")).unwrap()
    );
    for i in 0..2 {
        let f = format!("shard-{:04}.ndjson", i);
        assert_eq!(
            fs::read(out_a.join(&f)).unwrap(),
            fs::read(out_b.join(&f)).unwrap()
        );
        let vp = out_a.join(&f);
        let vo = run_cli(&["validate", vp.to_str().unwrap()]);
        assert!(
            vo.status.success(),
            "validate emitted failed: {}",
            out_text(&vo)
        );
        assert!(out_text(&vo).contains("valid: true"));
        assert!(out_text(&vo).contains("coverage: decls=3"));
    }
    // Broken shard via CLI.
    let bad_path = out_a.join("broken-forward.ndjson");
    let bad = forward_broken_shard();
    fs::write(&bad_path, &bad).unwrap();
    let vo = run_cli(&["validate", bad_path.to_str().unwrap()]);
    assert!(!vo.status.success());
    let txt = out_text(&vo);
    assert!(txt.contains("forward reference"), "{txt}");
    assert!(txt.contains("`B`"), "{txt}");
    assert!(txt.contains("line 6"), "{txt}");
    assert!(txt.contains("byte offset"), "{txt}");
    // Manifest CLI: verifies JSON round-trip and shard digests.
    let mp = out_a.join("manifest.json");
    let mo = run_cli(&["manifest", mp.to_str().unwrap()]);
    assert!(mo.status.success(), "manifest failed: {}", out_text(&mo));
    let mtxt = out_text(&mo);
    assert!(mtxt.contains("json round-trip: ok"), "{mtxt}");
    assert!(mtxt.contains("shard verification: ok"), "{mtxt}");
    assert!(
        mtxt.contains("does NOT prove the whole export passes"),
        "{mtxt}"
    );
    let mj = run_cli(&["manifest", mp.to_str().unwrap(), "--json"]);
    assert!(
        mj.status.success(),
        "manifest --json failed: {}",
        out_text(&mj)
    );
    let mv = parse_json(&mj.stdout).unwrap();
    assert_eq!(
        mv.get("composition_caveat").unwrap().as_str(),
        Some(COMPOSITION_CAVEAT)
    );
    // prefix-info CLI on the real 1 MiB prefix. Skipped when the m4 fixture is
    // absent, as it is inside a packaged .crate (matches the index crate's
    // optional-golden convention).
    let p1 = m4_fixture("export-head.ndjson");
    if !p1.exists() {
        eprintln!(
            "SKIP prefix-info CLI assertions: {} not present",
            p1.display()
        );
        return;
    }
    let po = run_cli(&["prefix-info", p1.to_str().unwrap(), "--json"]);
    assert!(po.status.success(), "prefix-info failed: {}", out_text(&po));
    let pv = parse_json(&po.stdout).unwrap();
    assert_eq!(pv.get("decls").unwrap().as_u64(), Some(2_275));
    assert_eq!(pv.get("lines").unwrap().as_u64(), Some(148_137));
    assert_eq!(pv.get("prefix_valid").unwrap().as_bool(), Some(true));
}
// ---------------------------------------------------------------------------
// Regression tests for reviewer-confirmed defects (SH-G1/G2/G3/G7, IE-5/6).
// ---------------------------------------------------------------------------

#[test]
fn from_index_rejects_unresolved_forward_refs() {
    let idx_dir = scratch("from-index-unresolved");
    let tmp = idx_dir.join("tmp");
    fs::create_dir_all(&tmp).unwrap();
    let idx_path = idx_dir.join("prefix.idx");
    let opts = lean_export_index::BuildOptions {
        tmp_dir: Some(tmp),
        ..Default::default()
    };
    let (stats, _summary) = lean_export_index::build_index(
        BufReader::new(forward_broken_shard().as_bytes()),
        &idx_path,
        opts,
    )
    .unwrap();
    assert!(stats.unresolved_const_refs > 0);
    let idx = lean_export_index::Index::open(&idx_path).unwrap();
    assert!(idx.header().unresolved_const_refs > 0);
    let err = ShardPlan::from_index(&idx, &Budget::default()).unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("unresolved/forward"), "{msg}");
    // A closed source still plans from the index (existing test covers parity).
}

#[test]
fn prefix_info_is_structural_not_closure_checked() {
    let forward = forward_broken_shard();
    let info = prefix_info(forward.as_bytes()).unwrap();
    // Structurally valid (sequential ids, valid JSON), so prefix_valid stays
    // true even though validate rejects the forward reference. This is now
    // documented honestly in the module doc and validity notes.
    assert!(info.prefix_valid, "{:?}", info.validity_notes);
    assert!(info
        .validity_notes
        .iter()
        .any(|n| n.contains("constant-reference-direction")));
    let err = validate(forward.as_bytes()).unwrap_err();
    assert!(err.to_string().contains("forward reference"), "{err}");
}

#[test]
fn validate_rejects_malformed_leaf_payloads() {
    let cases: &[&str] = &[
        r#"{"ie":1,"bvar":"not-an-int"}"#,
        r#"{"ie":1,"bvar":-1}"#,
        r#"{"ie":1,"natVal":"not-an-int"}"#,
        r#"{"ie":1,"strVal":123}"#,
        r#"{"ie":1,"sort":"x"}"#,
    ];
    for (i, leaf) in cases.iter().enumerate() {
        let s = format!("{META}\n{}\n{leaf}\n", r#"{"ie":0,"sort":0}"#);
        let chk = validate_report(s.as_bytes()).unwrap();
        assert!(
            !chk.valid,
            "case {i} ({leaf}): expected invalid, got {:#?}",
            chk.violations
        );
    }
    // Well-formed leaves still validate.
    let ok = format!(
        "{META}\n{}\n{}\n{}\n{}\n",
        r#"{"ie":0,"sort":0}"#,
        r#"{"ie":1,"bvar":0}"#,
        r#"{"ie":2,"natVal":"7"}"#,
        r#"{"ie":3,"strVal":"hi"}"#,
    );
    assert!(validate(ok.as_bytes()).unwrap().valid);
}

#[test]
fn blank_lines_skipped_in_validate_and_prefix_info() {
    let mut s = String::new();
    s.push_str(META);
    s.push('\n');
    s.push_str(r#"{"in":1,"str":{"pre":0,"str":"A"}}"#);
    s.push('\n');
    s.push('\n'); // blank line
    s.push_str(r#"{"ie":0,"sort":0}"#);
    s.push('\n');
    s.push_str(r#"{"axiom":{"isUnsafe":false,"levelParams":[],"name":1,"type":0}}"#);
    s.push('\n');
    let chk = validate_report(s.as_bytes()).unwrap();
    assert!(chk.valid, "{:#?}", chk.violations);
    assert_eq!(chk.lines, 4); // meta + name + expr + decl (blank line excluded)
    let info = prefix_info(s.as_bytes()).unwrap();
    assert!(info.prefix_valid, "{:?}", info.validity_notes);
    assert_eq!(info.lines, 4);
}

#[test]
fn manifest_verification_catches_tampering() {
    let synth = fixture("synth-small.ndjson");
    let model = ExportModel::parse_prefix(BufReader::new(File::open(&synth).unwrap())).unwrap();
    let plan = model
        .plan(&Budget {
            max_decls: 3,
            ..Budget::default()
        })
        .unwrap();
    let out = scratch("manifest-tamper");
    let res = model.split_to(&plan, &out).unwrap();
    assert!(res.manifest.verify_shards(&out).is_empty());

    // Corrupt a shard file on disk (sha256/bytes mismatch).
    let shard0 = out.join(&res.shards[0].file);
    let orig = fs::read_to_string(&shard0).unwrap();
    fs::write(&shard0, format!("{orig}\n")).unwrap();
    assert!(!res.manifest.verify_shards(&out).is_empty());
    fs::write(&shard0, &orig).unwrap();
    assert!(res.manifest.verify_shards(&out).is_empty());

    let tamper = |mut f: Box<dyn FnMut(&mut ShardManifest)>| {
        let mut m = res.manifest.clone();
        f(&mut m);
        m
    };
    // decls, lines, coverage, duplication_factor, plan.shards, budget,
    // checker_capacity, composition_caveat each fail verification.
    let mut m = tamper(Box::new(|m| m.shards[0].decls += 3));
    assert!(!m.verify_shards(&out).is_empty(), "decls tamper undetected");
    m = tamper(Box::new(|m| m.shards[0].lines += 100));
    assert!(!m.verify_shards(&out).is_empty(), "lines tamper undetected");
    m = tamper(Box::new(|m| m.coverage.covered_unique_decls = 999));
    assert!(
        !m.verify_shards(&out).is_empty(),
        "coverage tamper undetected"
    );
    m = tamper(Box::new(|m| m.plan.duplication_factor = 9.99));
    assert!(
        !m.verify_shards(&out).is_empty(),
        "dup_factor tamper undetected"
    );
    m = tamper(Box::new(|m| m.plan.shards = 99));
    assert!(
        !m.verify_shards(&out).is_empty(),
        "plan.shards tamper undetected"
    );
    m = tamper(Box::new(|m| m.budget.max_decls = 1));
    assert!(
        !m.verify_shards(&out).is_empty(),
        "budget tamper undetected"
    );
    m = tamper(Box::new(|m| m.checker_capacity.accepted_decls = 1));
    assert!(
        !m.verify_shards(&out).is_empty(),
        "checker_capacity tamper undetected"
    );
    m = tamper(Box::new(|m| {
        m.composition_caveat =
            "shards compose compositionally; whole export is proven to pass.".to_string();
    }));
    assert!(
        !m.verify_shards(&out).is_empty(),
        "composition_caveat tamper undetected"
    );
}

#[test]
fn byte_budget_uses_exact_renumbered_bytes() {
    let path = m4_fixture("export-head.ndjson");
    if !path.exists() {
        eprintln!(
            "SKIP byte_budget_uses_exact_renumbered_bytes: {} not present",
            path.display()
        );
        return;
    }
    let model = ExportModel::parse_prefix(BufReader::new(File::open(&path).unwrap())).unwrap();
    let plan = model
        .plan(&Budget {
            max_decls: 2000,
            ..Budget::default()
        })
        .unwrap();
    assert!(plan.shards.len() >= 2);
    let out = scratch("byte-exact");
    let res = model.split_to(&plan, &out).unwrap();
    let actual_last = res.shards.last().unwrap().bytes;
    // Planning at the exact actual byte size of the second shard must not
    // over-split into a third shard (the conservative upper bound previously
    // rejected the fit).
    let b = Budget {
        max_decls: 2000,
        max_bytes: actual_last,
        ..Budget::default()
    };
    let plan2 = model.plan(&b).unwrap();
    assert_eq!(
        plan2.shards.len(),
        2,
        "expected 2 shards at exact byte budget, got {}",
        plan2.shards.len()
    );
}
// ---------------------------------------------------------------------------
// Re-verification #2 residuals (D1, D2, D3, D4, D5, D7).
// ---------------------------------------------------------------------------

#[test]
fn validate_rejects_blank_only_no_meta() {
    for input in ["\n\n", "   \n\t\n", "\r\n"] {
        let chk = validate_report(input.as_bytes()).unwrap();
        assert!(
            !chk.valid,
            "blank-only input {input:?} must be invalid: {:#?}",
            chk.violations
        );
        assert!(
            chk.violations.iter().any(|v| v.message.contains("meta")),
            "{input:?}: {:#?}",
            chk.violations
        );
    }
}

#[test]
fn prefix_info_rejects_non_object_json_tail_without_newline() {
    for tail in ["123", "[]", "null", "true", "\"x\""] {
        let mut s = String::new();
        s.push_str(META);
        s.push('\n');
        s.push_str(r#"{"in":1,"str":{"pre":0,"str":"A"}}"#);
        s.push('\n');
        s.push_str(tail); // no trailing newline
        let info = prefix_info(s.as_bytes()).unwrap();
        assert!(
            !info.prefix_valid,
            "tail {tail}: should be invalid, notes={:?}",
            info.validity_notes
        );
        assert_eq!(info.trailing_partial_bytes, 0, "tail {tail}: not a partial");
    }
    // Truncated JSON without newline remains a trailing-partial boundary.
    let mut s = String::new();
    s.push_str(META);
    s.push('\n');
    s.push_str("{\"ie\":3,\"sort\":"); // truncated
    let info = prefix_info(s.as_bytes()).unwrap();
    assert!(info.prefix_valid, "{:?}", info.validity_notes);
    assert!(info.trailing_partial_bytes > 0);
}

#[test]
fn validate_coverage_counts_full_bytes_after_malformed_json() {
    let mut s = String::new();
    s.push_str(META);
    s.push('\n');
    s.push_str(r#"{"in":1,"str":{"pre":0,"str":"A"}}"#);
    s.push('\n');
    s.push_str(r#"{"in":2,"str":{"pre":0,"str":"B"}}"#);
    s.push('\n');
    s.push_str("{not json}\n"); // malformed at line 4
    s.push_str(r#"{"ie":0,"sort":0}"#);
    s.push('\n'); // line 5 (after the violation)
    let full_len = s.len() as u64;
    let chk = validate_report(s.as_bytes()).unwrap();
    assert!(!chk.valid);
    assert_eq!(
        chk.bytes, full_len,
        "coverage bytes should cover the full input"
    );
}

#[test]
fn first_record_diagnostic_uses_physical_line() {
    let mut s = String::new();
    s.push('\n'); // blank line 1
    s.push_str(r#"{"in":1,"str":{"pre":0,"str":"A"}}"#);
    s.push('\n'); // non-meta at physical line 2, offset 1
    let chk = validate_report(s.as_bytes()).unwrap();
    assert!(!chk.valid);
    let v = chk
        .violations
        .iter()
        .find(|v| v.message.contains("first record"))
        .expect("first-record violation");
    assert_eq!(v.line, 2);
    assert_eq!(v.offset, 1);
    let info = prefix_info(s.as_bytes()).unwrap();
    assert!(!info.prefix_valid);
    assert!(
        info.validity_notes
            .iter()
            .any(|n| n.contains("line 2") && n.contains("byte offset 1")),
        "{:?}",
        info.validity_notes
    );
}

#[test]
fn manifest_verification_catches_narrative_and_order_tampering() {
    let synth = fixture("synth-small.ndjson");
    let model = ExportModel::parse_prefix(BufReader::new(File::open(&synth).unwrap())).unwrap();
    let plan = model
        .plan(&Budget {
            max_decls: 2,
            ..Budget::default()
        })
        .unwrap();
    let out = scratch("manifest-narrative");
    let res = model.split_to(&plan, &out).unwrap();
    assert!(res.manifest.verify_shards(&out).is_empty());

    let check = |m: ShardManifest| m.verify_shards(&out);

    let mut m = res.manifest.clone();
    m.checker_capacity.budget_model = "FALSE: budgets guarantee acceptance".into();
    assert!(!check(m).is_empty(), "budget_model tamper undetected");
    m = res.manifest.clone();
    m.checker_capacity.arena_caveat = "FALSE".into();
    assert!(!check(m).is_empty(), "arena_caveat tamper undetected");
    m = res.manifest.clone();
    m.checker_capacity.shared_base_caveat = "FALSE".into();
    assert!(!check(m).is_empty(), "shared_base_caveat tamper undetected");
    m = res.manifest.clone();
    m.checker_capacity.fallback_deliverable = "NONE".into();
    assert!(
        !check(m).is_empty(),
        "fallback_deliverable tamper undetected"
    );

    m = res.manifest.clone();
    m.coverage.note = "FALSE: full-export coverage".into();
    assert!(!check(m).is_empty(), "coverage.note tamper undetected");

    m = res.manifest.clone();
    m.plan.rationale = "FALSE: independently verified".into();
    assert!(!check(m).is_empty(), "plan.rationale tamper undetected");

    m = res.manifest.clone();
    m.plan.cost_basis = "index_declaration_records_only".into();
    assert!(!check(m).is_empty(), "plan.cost_basis tamper undetected");
    m = res.manifest.clone();
    m.plan.cost_basis = "bogus".into();
    assert!(!check(m).is_empty(), "plan.cost_basis unknown undetected");

    m = res.manifest.clone();
    m.limits.clear();
    assert!(!check(m).is_empty(), "limits emptied undetected");
    m = res.manifest.clone();
    m.limits.push("FALSE claim".into());
    assert!(!check(m).is_empty(), "limits appended undetected");

    m = res.manifest.clone();
    m.plan.unplaceable_decl_count = 0;
    m.plan.unplaceable_names.clear();
    assert!(!check(m).is_empty(), "unplaceable emptied undetected");

    m = res.manifest.clone();
    m.shards[0].id = 99;
    assert!(!check(m).is_empty(), "shard id tamper undetected");
    m = res.manifest.clone();
    m.shards.swap(0, 1);
    assert!(!check(m).is_empty(), "shard order tamper undetected");

    // Extra unlisted shard file in the directory.
    fs::write(out.join("shard-0099.ndjson"), "\n").unwrap();
    assert!(
        !res.manifest.verify_shards(&out).is_empty(),
        "extra shard file undetected"
    );
    fs::remove_file(out.join("shard-0099.ndjson")).unwrap();
}
