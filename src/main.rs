//! Command-line interface for `lean-export-shard`.
#![forbid(unsafe_code)]

use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use lean_export_shard as les;
use les::{Budget, ExportModel, ShardError, ShardManifest, ShardPlan};

fn install_broken_pipe_hook() {
    // A downstream consumer (e.g. `... | head -c 1`) can close stdout before we
    // finish printing; `println!`/`print!` then panic with a BrokenPipe error
    // (rc 101). Exit quietly (0) on a broken pipe, keep normal panics otherwise.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let lower = info.to_string().to_ascii_lowercase();
        if lower.contains("broken pipe") || lower.contains("failed printing to stdout") {
            std::process::exit(0);
        }
        default_hook(info);
    }));
}

fn usage() -> &'static str {
    "lean-export-shard 0.1.0 — dependency-closed, capacity-bounded shards for lean4export NDJSON prefixes\n\n\
USAGE:\n  \
  lean-export-shard plan <export.ndjson|index.idx> [--out <dir>]\n                      \
       [--max-decls N] [--max-lines N] [--max-bytes N] [--max-exprs N] [--json]\n  \
  lean-export-shard validate <shard.ndjson> [--json]\n  \
  lean-export-shard manifest <manifest.json> [--json]\n  \
  lean-export-shard prefix-info <export.ndjson> [--json]\n\n\
Budget fields use 0 (default) = unlimited. Planning an NDJSON prefix writes\n\
shard-0000.ndjson ... and manifest.json when --out is given. Planning an .idx\n\
only is declaration-record basis and cannot emit shards.\n\n\
HONESTY: mechanics validated; full-export feasibility unknown (shared-base size\n\
not measurable from prefixes; composition not checked).\n"
}

fn main() -> ExitCode {
    install_broken_pipe_hook();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" {
        print!("{}", usage());
        return ExitCode::SUCCESS;
    }
    if args[0] == "--version" {
        println!("lean-export-shard {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    match run(&args) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(1)
        }
    }
}

fn run(args: &[String]) -> Result<ExitCode, ShardError> {
    match args[0].as_str() {
        "plan" => cmd_plan(&args[1..]),
        "validate" => cmd_validate(&args[1..]),
        "manifest" => cmd_manifest(&args[1..]),
        "prefix-info" => cmd_prefix_info(&args[1..]),
        other => {
            eprintln!("unknown subcommand {other:?}\n\n{}", usage());
            Ok(ExitCode::from(2))
        }
    }
}

fn take_value(args: &[String], i: &mut usize, flag: &str) -> Result<String, ShardError> {
    *i += 1;
    args.get(*i)
        .cloned()
        .ok_or_else(|| ShardError::Usage(format!("missing value for {flag}")))
}

fn parse_u64_flag(v: &str, flag: &str) -> Result<u64, ShardError> {
    v.parse::<u64>()
        .map_err(|_| ShardError::Usage(format!("invalid value for {flag}: {v:?}")))
}

fn cmd_plan(args: &[String]) -> Result<ExitCode, ShardError> {
    if args.is_empty() {
        eprintln!("{}", usage());
        return Ok(ExitCode::from(2));
    }
    let input = PathBuf::from(&args[0]);
    let mut out: Option<PathBuf> = None;
    let mut budget = Budget::default();
    let mut json = false;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--out" => out = Some(PathBuf::from(take_value(args, &mut i, "--out")?)),
            "--max-decls" => {
                budget.max_decls =
                    parse_u64_flag(&take_value(args, &mut i, "--max-decls")?, "--max-decls")?
            }
            "--max-lines" => {
                budget.max_lines =
                    parse_u64_flag(&take_value(args, &mut i, "--max-lines")?, "--max-lines")?
            }
            "--max-bytes" => {
                budget.max_bytes =
                    parse_u64_flag(&take_value(args, &mut i, "--max-bytes")?, "--max-bytes")?
            }
            "--max-exprs" => {
                budget.max_exprs =
                    parse_u64_flag(&take_value(args, &mut i, "--max-exprs")?, "--max-exprs")?
            }
            "--json" => json = true,
            other => {
                eprintln!("unknown plan flag {other}\n\n{}", usage());
                return Ok(ExitCode::from(2));
            }
        }
        i += 1;
    }
    let is_idx = input
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("idx"))
        .unwrap_or(false);
    if is_idx {
        let idx = lean_export_index::Index::open(&input)?;
        let plan = ShardPlan::from_index(&idx, &budget)?;
        if out.is_some() {
            return Err(ShardError::Usage(
                "--out with an .idx input cannot emit shards: index-only planning lacks primitive records; pass the NDJSON prefix source".into(),
            ));
        }
        if json {
            print!("{}", plan.to_json());
        } else {
            print_plan_summary(&plan, plan.cost_basis.as_str());
        }
        return Ok(ExitCode::SUCCESS);
    }
    let reader = BufReader::with_capacity(256 * 1024, File::open(&input)?);
    let model = ExportModel::parse_prefix(reader)?;
    let plan = model.plan(&budget)?;
    let mut split_info = None;
    if let Some(dir) = &out {
        let res = model.split_to(&plan, dir)?;
        split_info = Some(res);
    }
    if json {
        print!("{}", plan.to_json());
        if let Some(res) = &split_info {
            eprintln!(
                "wrote {} shard(s) and {} to {}",
                res.shards.len(),
                res.manifest_path.display(),
                res.out_dir.display()
            );
        }
    } else {
        print_plan_summary(&plan, plan.cost_basis.as_str());
        if let Some(res) = &split_info {
            println!(
                "wrote {} shard(s) and manifest to {}",
                res.shards.len(),
                res.out_dir.display()
            );
            for sh in &res.shards {
                println!(
                    "  {}: {} decls, {} lines, {} bytes, sha256 {}",
                    sh.file, sh.decls, sh.lines, sh.bytes, sh.sha256
                );
            }
            println!("  manifest: {} sha256 {}", res.manifest_path.display(), {
                use lean_export_index::sha256::{hex, Sha256};
                let bytes = std::fs::read(&res.manifest_path)?;
                let mut h = Sha256::new();
                h.update(&bytes);
                hex(&h.finalize())
            });
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn print_plan_summary(plan: &ShardPlan, basis: &str) {
    println!(
        "plan: {} shard(s); cost_basis={}; budget max_decls={} max_lines={} max_bytes={} max_exprs={} (0=unlimited)",
        plan.shards.len(),
        basis,
        plan.budget.max_decls,
        plan.budget.max_lines,
        plan.budget.max_bytes,
        plan.budget.max_exprs
    );
    println!(
        "coverage: unique {}/{} decls; member_occurrences={}; duplication_factor={:.6}; duplicated_decls={}; unplaceable={}",
        plan.unique_covered,
        plan.source_decls,
        plan.total_member_occurrences,
        plan.duplication_factor,
        plan.duplicated.len(),
        plan.unplaceable.len()
    );
    for sh in &plan.shards {
        println!(
            "  {}: {} decls; projected {} lines, {} bytes (upper bound), {} expr records, {} names, {} levels",
            sh.file,
            sh.decls.len(),
            sh.projected_lines,
            sh.projected_bytes,
            sh.projected_exprs,
            sh.projected_names,
            sh.projected_levels
        );
    }
    for u in &plan.unplaceable {
        println!(
            "  unplaceable: {} (record {}): {}",
            u.name, u.ordinal, u.reason
        );
    }
    if plan.cost_basis == les::CostBasis::IndexDeclarationRecordsOnly {
        println!("  NOTE: index-only cost basis counts declaration records only; emitted shards also contain shared primitive records.");
    }
    println!("  rationale: {}", plan.rationale);
}

fn cmd_validate(args: &[String]) -> Result<ExitCode, ShardError> {
    if args.is_empty() {
        eprintln!("{}", usage());
        return Ok(ExitCode::from(2));
    }
    let path = PathBuf::from(&args[0]);
    let mut json = false;
    for a in &args[1..] {
        match a.as_str() {
            "--json" => json = true,
            other => {
                eprintln!("unknown validate flag {other}\n\n{}", usage());
                return Ok(ExitCode::from(2));
            }
        }
    }
    let reader = BufReader::with_capacity(256 * 1024, File::open(&path)?);
    let check = les::validate_report(reader)?;
    if json {
        print!("{}", check.to_json());
    } else {
        if check.valid {
            println!("valid: true");
        } else {
            println!("valid: false ({} violation(s))", check.violations.len());
        }
        println!(
            "coverage: decls={} lines={} bytes={} names={} levels={} exprs={}",
            check.coverage.decls,
            check.coverage.lines,
            check.coverage.bytes,
            check.coverage.names,
            check.coverage.levels,
            check.coverage.exprs
        );
        println!(
            "kinds: axiom={} def={} thm={} opaque={} quot={} inductive={}",
            check.kinds.axiom,
            check.kinds.def,
            check.kinds.thm,
            check.kinds.opaque,
            check.kinds.quot,
            check.kinds.inductive
        );
        if let Some(m) = &check.meta {
            println!(
                "meta: exporter={} {} format={} lean={}",
                m.exporter_name, m.exporter_version, m.format_version, m.lean_version
            );
        }
    }
    if check.valid {
        Ok(ExitCode::SUCCESS)
    } else {
        if !json {
            for v in &check.violations {
                eprintln!("violation: {v}");
            }
        }
        Ok(ExitCode::from(1))
    }
}

fn cmd_manifest(args: &[String]) -> Result<ExitCode, ShardError> {
    if args.is_empty() {
        eprintln!("{}", usage());
        return Ok(ExitCode::from(2));
    }
    let path = PathBuf::from(&args[0]);
    let mut json = false;
    for a in &args[1..] {
        match a.as_str() {
            "--json" => json = true,
            other => {
                eprintln!("unknown manifest flag {other}\n\n{}", usage());
                return Ok(ExitCode::from(2));
            }
        }
    }
    let text = std::fs::read_to_string(&path)?;
    let m = ShardManifest::from_json(&text)?;
    let canonical = m.to_json();
    let m2 = ShardManifest::from_json(&canonical)?;
    let roundtrip_ok = m2.to_json() == canonical;
    let dir: &Path = path.parent().unwrap_or_else(|| Path::new("."));
    let problems = m.verify_shards(dir);
    if json {
        print!("{}", canonical);
        if !roundtrip_ok {
            eprintln!("manifest JSON round-trip: FAILED");
        }
        for p in &problems {
            eprintln!("shard verification: {p}");
        }
    } else {
        println!(
            "manifest: schema={} tool={} {}",
            m.schema, m.tool_name, m.tool_version
        );
        println!(
            "source: {} decls, {} lines, {} bytes (complete {}, trailing partial {}, complete_input={})",
            m.source.decls,
            m.source.lines,
            m.source.bytes,
            m.source.complete_bytes,
            m.source.trailing_partial_bytes,
            m.source.complete_input
        );
        println!(
            "shards: {}; dup_factor={:.6}; covered_unique={}/{}; unplaceable={}",
            m.shards.len(),
            m.plan.duplication_factor,
            m.coverage.covered_unique_decls,
            m.coverage.source_decls,
            m.plan.unplaceable_decl_count
        );
        for sh in &m.shards {
            println!(
                "  {}: {} decls, {} lines, {} bytes, sha256 {}",
                sh.file, sh.decls, sh.lines, sh.bytes, sh.sha256
            );
        }
        println!("composition_caveat: {}", m.composition_caveat);
        println!(
            "checker_capacity: {} accepted {}/{} decls ({:.4}) at {} lines, declined at {} lines with `{}`",
            m.checker_capacity.tool,
            m.checker_capacity.accepted_decls,
            m.checker_capacity.total_decls,
            m.checker_capacity.accepted_decl_fraction,
            m.checker_capacity.accepted_lines,
            m.checker_capacity.declined_at_lines,
            m.checker_capacity.decline_message
        );
        println!(
            "json round-trip: {}",
            if roundtrip_ok { "ok" } else { "FAILED" }
        );
        if problems.is_empty() {
            println!("shard verification: ok ({} shard(s))", m.shards.len());
        } else {
            for p in &problems {
                eprintln!("shard verification: {p}");
            }
        }
    }
    if !roundtrip_ok || !problems.is_empty() {
        Ok(ExitCode::from(1))
    } else {
        Ok(ExitCode::SUCCESS)
    }
}

fn cmd_prefix_info(args: &[String]) -> Result<ExitCode, ShardError> {
    if args.is_empty() {
        eprintln!("{}", usage());
        return Ok(ExitCode::from(2));
    }
    let path = PathBuf::from(&args[0]);
    let mut json = false;
    for a in &args[1..] {
        match a.as_str() {
            "--json" => json = true,
            other => {
                eprintln!("unknown prefix-info flag {other}\n\n{}", usage());
                return Ok(ExitCode::from(2));
            }
        }
    }
    let reader = BufReader::with_capacity(256 * 1024, File::open(&path)?);
    let info = les::prefix_info(reader)?;
    if json {
        print!("{}", info.to_json());
    } else {
        println!(
            "bytes={} complete_bytes={} lines={} trailing_partial_bytes={} complete_input={}",
            info.bytes,
            info.complete_bytes,
            info.lines,
            info.trailing_partial_bytes,
            info.complete_input
        );
        if let Some(m) = &info.meta {
            println!(
                "meta: exporter={} {} format={} lean={} githash={}",
                m.exporter_name,
                m.exporter_version,
                m.format_version,
                m.lean_version,
                m.lean_githash
            );
        }
        println!(
            "decls={} (axiom={} def={} thm={} opaque={} quot={} inductive={})",
            info.decls,
            info.kinds.axiom,
            info.kinds.def,
            info.kinds.thm,
            info.kinds.opaque,
            info.kinds.quot,
            info.kinds.inductive
        );
        println!(
            "records: meta={} name={} level={} expr={}; max ids: name={} level={} expr={}; ids_contiguous={}",
            info.meta_records, info.name_records, info.level_records, info.expr_records,
            info.max_name_id, info.max_level_id, info.max_expr_id, info.ids_contiguous
        );
        println!("prefix_valid={}", info.prefix_valid);
        for n in &info.validity_notes {
            println!("note: {n}");
        }
        for l in &info.limits {
            println!("limit: {l}");
        }
    }
    if info.prefix_valid {
        Ok(ExitCode::SUCCESS)
    } else {
        Ok(ExitCode::from(1))
    }
}
