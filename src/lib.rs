//! `lean-export-shard` — dependency-closed, capacity-bounded shard planning,
//! writing and validation for lean4export 3.1.x NDJSON streams (bounded
//! prefixes).
//!
//! **Scope honesty:** this crate validates shard *mechanics* on bounded
//! prefixes and synthetic graphs. Whether splitting can actually help a
//! capacity-limited checker (e.g. con-ron) is **unknown**, because the shared
//! base size cannot be measured from prefixes of a single zstd frame and
//! solution declarations sit last in topological order. Shards passing
//! independently do NOT prove that the whole export passes: composition is not
//! checked. The fallback deliverable is a capacity report + checker-side ask.
//!
//! Zero external dependencies beyond the path dependency on
//! `lean-export-index` (for index I/O, meta parsing and sha256).
//! `#![forbid(unsafe_code)]`.

#![forbid(unsafe_code)]

pub mod error;
pub mod json;
pub mod manifest;
pub mod model;
pub mod plan;
pub mod prefix;
pub mod rewrite;
pub mod types;
pub mod validate;

pub use error::{ShardError, Violation};
pub use manifest::{
    EmittedShard, ShardManifest, SplitResult, COMPOSITION_CAVEAT, CON_RON_ACCEPTED_DECLS,
    CON_RON_ACCEPTED_LINES, CON_RON_DECLINED_AT_LINES, CON_RON_DECLINE_MESSAGE,
    CON_RON_TOTAL_DECLS,
};
pub use model::{ExportModel, PrimClosure, RefExample, SourceStats};
pub use plan::{CostBasis, ShardPlan, ShardSpec, Unplaceable};
pub use prefix::{prefix_info, PrefixInfo};
pub use types::{Budget, Coverage, DeclKind, KindCounts, MetaInfo};
pub use validate::{validate, validate_report, ShardCheck};
