use clap::{ArgGroup, Args, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

/// Emit mode for output
#[derive(Debug, Clone, ValueEnum, Default)]
pub enum EmitMode {
    /// JSON mapping artifact (default)
    #[default]
    Json,
    /// CSV with canonical column appended
    Csv,
}

/// Emit mode for registry reporting subcommands
#[derive(Debug, Clone, ValueEnum, Default)]
pub enum RegistryEmitMode {
    /// Structured registry JSON (default)
    #[default]
    Json,
    /// Human-readable registry summary
    Summary,
}

/// Emit mode for registry commands that default to shell-composable text
#[derive(Debug, Clone, ValueEnum, Default)]
pub enum RegistryPlainJsonEmitMode {
    /// Plain text value for shell composition (default)
    #[default]
    Plain,
    /// Structured registry JSON
    Json,
}

/// Registry version bump mode
#[derive(Debug, Clone, Copy, ValueEnum, PartialEq, Eq)]
pub enum RegistryVersionBumpMode {
    /// Increment MAJOR.MINOR.PATCH patch component
    Patch,
    /// Increment minor and reset patch
    Minor,
    /// Increment major and reset minor/patch
    Major,
}

/// Emit mode for entity artifact subcommands
#[derive(Debug, Clone, ValueEnum, Default)]
pub enum EntityEmitMode {
    /// Structured entity JSON artifact (default)
    #[default]
    Json,
    /// Human-readable entity summary
    Summary,
}

/// Output mode for deterministic session samples and label scores.
#[derive(Debug, Clone, ValueEnum, Default)]
pub enum EntitySessionSampleEmitMode {
    /// One header followed by one sample or label row per line
    #[default]
    Jsonl,
    /// One structured JSON object
    Json,
    /// Human-readable summary
    Summary,
}

/// Entity index cache mode for artifact-backed entity runs
#[derive(Debug, Clone, Copy, ValueEnum, Default, PartialEq, Eq)]
pub enum EntityCacheModeArg {
    /// Read and write verified entity index cache artifacts
    #[default]
    Enabled,
    /// Bypass cache reads and emit a disabled-cache receipt
    Disabled,
}

/// Emit mode for project ergonomics subcommands
#[derive(Debug, Clone, ValueEnum, Default)]
pub enum ProjectEmitMode {
    /// Structured project JSON artifact (default)
    #[default]
    Json,
    /// Human-readable project summary
    Summary,
}

/// Emit mode for entity streaming subcommands
#[derive(Debug, Clone, ValueEnum, Default)]
pub enum EntityStreamEmitMode {
    /// Line-delimited entity records (default)
    #[default]
    Jsonl,
    /// Human-readable entity summary
    Summary,
}

/// Emit mode for entity review export
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Default)]
pub enum EntityReviewExportEmitMode {
    /// Structured review JSON artifact (default)
    #[default]
    Json,
    /// Human-reviewable CSV artifact
    Csv,
    /// Offline native review HTML artifact
    Html,
}

/// Artifact contract for entity review export
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Default)]
pub enum EntityReviewExportArtifact {
    /// Existing queue/v1/legacy review contracts (default)
    #[default]
    Queue,
    /// Native offline review artifact contract
    #[value(name = "native-review")]
    NativeReview,
}

/// Optional grouping mode for entity review export presentation
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum EntityReviewGroupBy {
    /// Group native review items by deterministic evidence signature
    Signature,
}

/// Include selector for entity review export
#[derive(Debug, Clone, ValueEnum, Default)]
pub enum EntityReviewInclude {
    /// Resolved and promotable entities
    Resolved,
    /// Escrowed abstentions
    Escrow,
    /// Contradiction records
    Contradictions,
    /// All reviewable items
    #[default]
    All,
}

#[derive(Debug, Clone, Copy, ValueEnum, Default)]
pub enum StrategyGradeArg {
    /// Lightweight operator attestation without verify/assess/airlock artifacts
    #[value(name = "operator-attested")]
    OperatorAttested,
    /// Proof-gated attestation with verify, assess, and airlock artifacts
    #[default]
    #[value(name = "proof-attested")]
    ProofAttested,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum StrategyStatusArg {
    /// Active entries participate in resolution
    Active,
    /// Deprecated entries are preserved but ignored by resolution
    Deprecated,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum StrategyKeyTypeArg {
    /// Schema/profile keyed entries
    Schema,
    /// Task/intent keyed entries
    Task,
}

#[derive(Subcommand, Debug, Clone)]
pub enum CanonCommand {
    /// Read-only health, capabilities, and robot-oriented diagnostics
    Doctor(DoctorArgs),
    /// Emit the machine-readable operator.v1 contract (`--json` is the same document as `--describe`)
    Capabilities(CapabilitiesArgs),
    /// Agent-oriented usage notes
    #[command(name = "robot-docs")]
    RobotDocs(RobotDocsCli),
    /// Registry maintenance and inspection commands
    Registry(RegistryCommand),
    /// Evidence sessions: ingest observations, assert evidence, solve, commit to a registry
    Session(EntitySessionCommand),
    // The groups below still run when called. They are left out of `--help`
    // and of the public operator.v1 document; `operator.all.json` has their
    // rows. `entity session` is the earlier spelling of `session` and takes
    // the same arguments.
    /// Local package archive operations
    #[command(hide = true)]
    Package(PackageCli),
    /// Project bootstrap, validation, and description commands
    #[command(hide = true)]
    Project(ProjectCli),
    /// Bounded geospatial composition, evidence admission, and evaluation commands
    #[cfg(feature = "geo")]
    #[command(hide = true)]
    Geo(GeoCli),
    /// Unresolved inbox triage, review export, and bounded entity planning
    #[command(hide = true)]
    Inbox(InboxCli),
    /// Compile dated identity assertions into an exact-lookup snapshot
    #[command(hide = true)]
    Temporal(crate::temporal::cli::TemporalCli),
    /// Profiled entity workbench commands
    #[command(name = "entity", hide = true)]
    Entity(EntityCommand),
    /// Frozen script strategy registry commands
    #[command(hide = true)]
    Strategy(StrategyCommand),
}

#[derive(Args, Debug, Clone)]
pub struct PackageCli {
    #[command(subcommand)]
    pub command: PackageSubcommand,
}

#[derive(Args, Debug, Clone)]
pub struct ProjectCli {
    #[command(subcommand)]
    pub command: ProjectSubcommand,
}

#[cfg(feature = "geo")]
mod geo_root_args {
    use super::*;

    #[derive(Args, Debug, Clone)]
    #[command(
    subcommand_help_heading = "Primary",
    after_help = GEO_STAGE_LEAF_HELP
)]
    pub struct GeoCli {
        #[command(subcommand)]
        pub command: GeoSubcommand,
    }

    const GEO_STAGE_LEAF_HELP: &str = "\
Agent guide: canon geo capabilities --guide
  Installed input schemas, supported clue types, and a runnable offline example.

Stage leaves (used by geo run and Demo 0):
  link-sources                    Materialize three or more named sources into one budgeted consistency artifact
  materialize-home-cells          Derive auditable H3 home cells from release-bound representative points
  tile-work                       Build one bounded H3 center-plus-halo feature work unit
  reconcile-tiles                 Reconcile independently solved tile decisions under one ownership rule
  solve                           Solve the exact hard-feasible parcel/building residual for a composition request
  materialize-geometry            Normalize and budget source geometry into canonical tile-local values
  materialize-warehouse-geometry  Decode release-pinned warehouse WKB into a verified source-plane geometry tile
  materialize-evidence            Fold release-pinned warehouse rows into a typed evidence request
  materialize-address-evidence    Parse an address, test PAD membership, and emit a typed parcel-evidence bridge
  compile-evidence                Admit versioned rho observations into a bounded composition request
  stack-evidence                  Accrete truth-blind evidence onto an exact bounded population";

    /// Emit mode for Geo capability inspection
    #[derive(Debug, Clone, ValueEnum, Default)]
    pub enum GeoCapabilitiesEmitMode {
        /// Structured canon_geo_capabilities.v0 JSON
        #[default]
        Json,
    }
}

#[cfg(feature = "geo")]
pub use geo_root_args::*;

#[derive(Args, Debug, Clone)]
pub struct InboxCli {
    #[command(subcommand)]
    pub command: InboxSubcommand,
}

#[derive(Subcommand, Debug, Clone)]
pub enum PackageSubcommand {
    /// Create a deterministic local package archive from canonical package bytes
    Pack(PackagePackCli),
    /// Extract structured package inventory and metadata without writing files
    Inspect(PackageInspectCli),
    /// Verify package archive digests and semantic package contracts
    Verify(PackageVerifyCli),
    /// Unpack a verified package archive into an existing empty target directory
    Unpack(PackageUnpackCli),
    /// Publish a verified local package archive to an OCI registry by immutable digest
    Push(PackagePushCli),
    /// Pull and verify a package from an OCI registry into an external content cache
    Pull(PackagePullCli),
}

#[derive(Subcommand, Debug, Clone)]
pub enum ProjectSubcommand {
    /// Create a minimal neutral project manifest in an explicit empty directory
    Init(ProjectInitCli),
    /// Validate a project manifest and report deterministic diagnostics
    Validate(ProjectValidateCli),
    /// Describe project capabilities, state flags, side effects, and next commands
    Describe(ProjectDescribeCli),
    /// Manage project lock artifacts
    Lock(ProjectLockCli),
    /// Compile a validated project plan from a manifest and lock
    Plan(ProjectPlanCli),
    /// Validate a project plan, reuse valid v2 receipts, and run supported pending nodes
    Run(ProjectRunCli),
}

#[derive(Args, Debug, Clone)]
pub struct ProjectLockCli {
    #[command(subcommand)]
    pub command: ProjectLockSubcommand,
}

#[derive(Subcommand, Debug, Clone)]
pub enum ProjectLockSubcommand {
    /// Refresh a project lock from current manifest and declared local source bytes
    Refresh(ProjectLockRefreshCli),
}

#[cfg(feature = "geo")]
mod geo_leaf_args {
    use super::*;

    #[derive(Subcommand, Debug, Clone)]
    pub enum GeoSubcommand {
        /// Emit compiled offline Canon Geo capability contracts
        Capabilities(GeoCapabilitiesCli),
        /// Compile a deterministic offline Geo plan from declared local inputs
        Plan(GeoPlanCli),
        /// Run a Geo plan offline with explicit local input bindings
        Run(GeoRunCli),
        /// Satisfy one acquisition request, publish an inventory advancement, and replan
        #[command(name = "replan-from-acquisition")]
        ReplanFromAcquisition(GeoReplanFromAcquisitionCli),
        /// Inspect a Geo run's sections, receipts, and residual state from stored artifacts
        Inspect(GeoInspectCli),
        /// Validate Geo physical collateral ledger artifacts
        Ledger(GeoLedgerCli),
        /// Evaluate labeled composition cases without exposing labels to composition logic
        Evaluate(GeoEvaluateCli),
        /// Materialize three or more named sources into one budgeted consistency artifact
        #[command(name = "link-sources", hide = true)]
        LinkSources(GeoLinkSourcesCli),
        /// Derive auditable H3 home cells from release-bound representative points
        #[command(name = "materialize-home-cells", hide = true)]
        MaterializeHomeCells(GeoMaterializeHomeCellsCli),
        /// Build one bounded H3 center-plus-halo feature work unit
        #[command(name = "tile-work", hide = true)]
        TileWork(GeoTileWorkCli),
        /// Reconcile independently solved tile decisions under one ownership rule
        #[command(name = "reconcile-tiles", hide = true)]
        ReconcileTiles(GeoReconcileTilesCli),
        /// Solve the exact hard-feasible parcel/building residual for a composition request
        #[command(hide = true)]
        Solve(GeoSolveCli),
        /// Normalize and budget source geometry into canonical tile-local values
        #[command(name = "materialize-geometry", hide = true)]
        MaterializeGeometry(GeoMaterializeGeometryCli),
        /// Decode release-pinned warehouse WKB into a verified source-plane geometry tile
        #[command(name = "materialize-warehouse-geometry", hide = true)]
        MaterializeWarehouseGeometry(GeoMaterializeWarehouseGeometryCli),
        /// Fold release-pinned warehouse rows into a typed evidence request
        #[command(name = "materialize-evidence", hide = true)]
        MaterializeEvidence(GeoMaterializeEvidenceCli),
        /// Parse an address, test PAD membership, and emit a typed parcel-evidence bridge
        #[command(name = "materialize-address-evidence", hide = true)]
        MaterializeAddressEvidence(GeoMaterializeAddressEvidenceCli),
        /// Materialize controlling Appendix H.7 multi-parcel rows into a labeled population
        #[command(name = "materialize-h7-population", hide = true)]
        MaterializeH7Population(GeoMaterializeH7PopulationCli),
        /// Materialize H.7 NYC staging-profile rows through the population adapter
        #[command(name = "materialize-h7-staging-batch", hide = true)]
        MaterializeH7StagingBatch(GeoMaterializeH7StagingBatchCli),
        /// Materialize an H.7 PIP-block export without a warehouse JSON-wrapper pass
        #[command(name = "materialize-h7-pip-block-batch", hide = true)]
        MaterializeH7PipBlockBatch(GeoMaterializeH7PipBlockBatchCli),
        /// Admit versioned rho observations into a bounded composition request
        #[command(name = "compile-evidence", hide = true)]
        CompileEvidence(GeoCompileEvidenceCli),
        /// Accrete truth-blind evidence onto an exact bounded population
        #[command(name = "stack-evidence", hide = true)]
        StackEvidence(GeoStackEvidenceCli),
    }

    #[derive(Args, Debug, Clone)]
    pub struct GeoCapabilitiesCli {
        /// Emit the installed agent guide, schemas, and synthetic workflow example
        #[arg(long)]
        pub guide: bool,
        /// Output mode
        #[arg(long, value_enum, default_value = "json")]
        pub emit: GeoCapabilitiesEmitMode,
    }

    #[derive(Args, Debug, Clone)]
    pub struct GeoPlanCli {
        /// JSON file holding a canon_geo_question.v0 question
        #[arg(long)]
        pub question: PathBuf,
        /// JSON file holding a canon_geo_capabilities.v0 capability artifact
        #[arg(long)]
        pub capabilities: PathBuf,
        /// JSON file holding a canon_geo_regional_inventory.v1 inventory
        #[arg(long)]
        pub inventory: PathBuf,
        /// JSON file holding a canon_geo_composition_profile.v0 profile
        #[arg(long)]
        pub profile: PathBuf,
        /// JSON file holding a canon_geo_resource_budget.v0 budget
        #[arg(long)]
        pub budget: PathBuf,
    }

    #[derive(Args, Debug, Clone)]
    pub struct GeoRunCli {
        /// JSON file holding a canon_geo_plan.v0 plan
        #[arg(long)]
        pub plan: PathBuf,
        /// Directory used as the Geo run workspace
        #[arg(long = "work-dir")]
        pub work_dir: PathBuf,
        /// Local typed input binding as NODE_ID:BINDING_ID=PATH; repeatable
        #[arg(long = "input", value_name = "NODE_ID:BINDING_ID=PATH")]
        pub input: Vec<String>,
        /// Acquisition satisfaction as REQUEST_ID=RECEIPT.json; repeatable
        #[arg(long = "satisfy", value_name = "REQUEST_ID=RECEIPT.json")]
        pub satisfy: Vec<String>,
    }

    #[derive(Args, Debug, Clone)]
    pub struct GeoInspectCli {
        /// Geo run workspace root holding .canon/geo-run
        #[arg(long = "run")]
        pub run: PathBuf,
        /// Optional bounded component identifier to focus detail refs
        #[arg(long)]
        pub component: Option<String>,
        /// Optional second Geo run workspace to compare against
        #[arg(long)]
        pub compare: Option<PathBuf>,
        /// Read retained continuation actions and optional next-evidence state; never generates actions
        #[arg(long = "recommend-next")]
        pub recommend_next: bool,
        /// Output mode
        #[arg(long, value_enum, default_value = "json")]
        pub emit: RegistryEmitMode,
    }

    #[derive(Args, Debug, Clone)]
    pub struct GeoReplanFromAcquisitionCli {
        /// JSON file holding the base canon_geo_plan.v0 plan
        #[arg(long = "base-plan")]
        pub base_plan: PathBuf,
        /// JSON file holding the base canon_geo_regional_inventory.v1 inventory
        #[arg(long = "base-inventory")]
        pub base_inventory: PathBuf,
        /// JSON file holding the original canon_geo_question.v0 question
        #[arg(long)]
        pub question: PathBuf,
        /// JSON file holding the original canon_geo_capabilities.v0 capabilities
        #[arg(long)]
        pub capabilities: PathBuf,
        /// JSON file holding the original canon_geo_composition_profile.v0 profile
        #[arg(long)]
        pub profile: PathBuf,
        /// JSON file holding the original canon_geo_resource_budget.v0 budget
        #[arg(long)]
        pub budget: PathBuf,
        /// Acquisition satisfaction as REQUEST_ID=RECEIPT.json
        #[arg(long = "satisfy", value_name = "REQUEST_ID=RECEIPT.json")]
        pub satisfy: String,
        /// Local typed acquisition artifact as LOCAL_ARTIFACT_ID=PATH; repeatable
        #[arg(
            long = "local-artifact",
            value_name = "LOCAL_ARTIFACT_ID=PATH",
            required = true
        )]
        pub local_artifact: Vec<String>,
        /// Local result digest artifact as DIGEST_ID=PATH; repeatable
        #[arg(long = "result", value_name = "DIGEST_ID=PATH")]
        pub result: Vec<String>,
        /// Owned output path for canon_geo_regional_inventory_advancement.v0
        #[arg(long = "advancement-out")]
        pub advancement_out: PathBuf,
    }

    #[derive(Args, Debug, Clone)]
    pub struct GeoLedgerCli {
        #[command(subcommand)]
        pub command: Option<GeoLedgerSubcommand>,
    }

    #[derive(Subcommand, Debug, Clone)]
    pub enum GeoLedgerSubcommand {
        /// Build a physical collateral ledger from seed rows and bound solve/evidence artifacts
        Build(GeoLedgerBuildCli),
        /// Build an offline visual evidence-card data artifact from stored Geo artifacts
        Card(GeoLedgerCardCli),
        /// Report cross-deal parcel/building collisions and block concentration from ledgers
        Collision(GeoLedgerCollisionCli),
        /// Join a pinned wind-radii advisory to exact ledger building geometry
        Exposure(GeoLedgerExposureCli),
        /// Validate a physical collateral ledger artifact and emit canonical bytes
        Validate(GeoLedgerValidateCli),
    }

    #[derive(Args, Debug, Clone)]
    pub struct GeoLedgerBuildCli {
        /// JSON file holding a canon_geo_collateral_ledger_seed.v0 seed artifact
        #[arg(long)]
        pub seed: PathBuf,
        /// Bound solve artifact as ARTIFACT_ID=COMPOSITION.json; repeatable
        #[arg(long = "composition", value_name = "ARTIFACT_ID=COMPOSITION.json")]
        pub composition: Vec<String>,
        /// Bound evidence artifact as ARTIFACT_ID=EVIDENCE.json; repeatable
        #[arg(long = "evidence", value_name = "ARTIFACT_ID=EVIDENCE.json")]
        pub evidence: Vec<String>,
    }

    #[derive(Args, Debug, Clone)]
    pub struct GeoLedgerValidateCli {
        /// JSON file holding a canon_geo_collateral_ledger.v0 artifact
        #[arg(long)]
        pub ledger: PathBuf,
    }

    #[derive(Args, Debug, Clone)]
    pub struct GeoLedgerCardCli {
        /// Subject identifier to copy into the evidence-card artifact
        #[arg(long = "subject-id")]
        pub subject_id: String,
        /// JSON file holding a GeoEvidenceCardBuildContext
        #[arg(long)]
        pub context: PathBuf,
        /// JSON file holding one canon_geo_image_tile_pin.v0 row artifact
        #[arg(long = "ortho-pin")]
        pub ortho_pin: PathBuf,
        /// JSON file holding a canon_geo_composition.v0 artifact; omitted only for reach-none cards
        #[arg(long)]
        pub composition: Option<PathBuf>,
        /// JSON file holding a canon_geo_evidence_compilation.v0 artifact; omitted only for reach-none cards
        #[arg(long)]
        pub evidence: Option<PathBuf>,
        /// JSON object mapping candidate ids to canon_geo_geometry_value.v0 values; omitted only for reach-none cards
        #[arg(long)]
        pub geometry: Option<PathBuf>,
        /// Optional canon_geo_explanation.v0 artifact chained to a conflict or not-conflict composition
        #[arg(long)]
        pub explanation: Option<PathBuf>,
        /// Emit the full evidence-card artifact instead of the default redacted projection
        #[arg(long)]
        pub explicit: bool,
    }

    #[derive(Args, Debug, Clone)]
    pub struct GeoLedgerCollisionCli {
        /// Two or more JSON files holding canon_geo_collateral_ledger.v0 artifacts
        #[arg(long = "ledgers", value_name = "LEDGER.json", num_args = 2..)]
        pub ledgers: Vec<PathBuf>,
        /// Optional JSON array of source-pinned pari passu declarations
        #[arg(long = "pari-passu")]
        pub pari_passu: Option<PathBuf>,
        /// Optional JSON object mapping parcel ids to adjacency block ids
        #[arg(long)]
        pub adjacency: Option<PathBuf>,
    }

    #[derive(Args, Debug, Clone)]
    pub struct GeoLedgerExposureCli {
        /// JSON file holding a canon_geo_collateral_ledger.v0 artifact
        #[arg(long)]
        pub ledger: PathBuf,
        /// JSON file holding a pinned advisory with wind-radius rings
        #[arg(long)]
        pub advisory: PathBuf,
        /// JSON file holding frame_id plus building polygons or typed building geometries
        #[arg(long)]
        pub geometry: PathBuf,
        /// JSON file holding archived advisory source pins and advisory numbers
        #[arg(long)]
        pub archive: PathBuf,
    }

    #[derive(Args, Debug, Clone)]
    pub struct GeoLinkSourcesCli {
        /// JSON file holding a canon_geo_multisource_request.v0 request
        #[arg(long)]
        pub request: PathBuf,
        /// CSV path for the deterministic merged source rows
        #[arg(long = "rows-out")]
        pub rows_out: PathBuf,
    }

    #[derive(Args, Debug, Clone)]
    pub struct GeoTileWorkCli {
        /// JSON file holding a canon_geo_tile_work_request.v1 request
        #[arg(long)]
        pub request: PathBuf,
    }

    #[derive(Args, Debug, Clone)]
    pub struct GeoMaterializeHomeCellsCli {
        /// JSON file holding canon_geo_home_cell_rows.v1 rows
        #[arg(long)]
        pub rows: PathBuf,
    }

    #[derive(Args, Debug, Clone)]
    pub struct GeoReconcileTilesCli {
        /// JSON file holding a canon_geo_tile_reconciliation_request.v1 request
        #[arg(long)]
        pub request: PathBuf,
    }

    #[derive(Args, Debug, Clone)]
    pub struct GeoSolveCli {
        /// JSON file holding a composition request or evidence-compilation artifact
        #[arg(long)]
        pub request: PathBuf,
    }

    #[derive(Args, Debug, Clone)]
    pub struct GeoMaterializeGeometryCli {
        /// JSON file holding a canon_geo_geometry_request.v0 request
        #[arg(long)]
        pub request: PathBuf,
    }

    #[derive(Args, Debug, Clone)]
    pub struct GeoMaterializeWarehouseGeometryCli {
        /// JSON file holding canon_geo_warehouse_geometry_rows.v0 rows
        #[arg(long)]
        pub rows: PathBuf,
    }

    #[derive(Args, Debug, Clone)]
    pub struct GeoCompileEvidenceCli {
        /// JSON file holding a canon_geo_evidence_request.v0 request
        #[arg(long)]
        pub request: PathBuf,
    }

    #[derive(Args, Debug, Clone)]
    pub struct GeoMaterializeEvidenceCli {
        /// JSON file holding canon_geo_warehouse_rows.v0 rows
        #[arg(long)]
        pub rows: PathBuf,
    }

    #[derive(Args, Debug, Clone)]
    pub struct GeoMaterializeAddressEvidenceCli {
        /// JSON file holding canon_geo_address_parcel_evidence_request.v0
        #[arg(long)]
        pub request: PathBuf,
    }

    #[derive(Args, Debug, Clone)]
    pub struct GeoMaterializeH7PopulationCli {
        /// JSON file holding canon_geo_h7_population_rows.v0 rows
        #[arg(long)]
        pub rows: PathBuf,
    }

    #[derive(Args, Debug, Clone)]
    pub struct GeoMaterializeH7StagingBatchCli {
        /// JSON file holding an H.7 NYC staging-profile batch
        #[arg(long)]
        pub batch: PathBuf,
    }

    #[derive(Args, Debug, Clone)]
    pub struct GeoMaterializeH7PipBlockBatchCli {
        /// JSON file holding canon_geo_h7_pip_block_population_batch.v0
        #[arg(long)]
        pub batch: PathBuf,
    }

    #[derive(Args, Debug, Clone)]
    pub struct GeoEvaluateCli {
        /// JSON file holding a population request or validated evidence-stack artifact
        #[arg(long)]
        pub population: PathBuf,

        /// Optional directory for per-case evidence and solve artifacts
        #[arg(long)]
        pub artifact_dir: Option<PathBuf>,

        /// Optional deed-truth artifact to bind into matching population cases for scoring
        #[arg(long, requires = "truth_plane")]
        pub truth: Option<PathBuf>,

        /// Truth plane for the optional --truth artifact
        #[arg(long = "truth-plane", requires = "truth")]
        pub truth_plane: Option<String>,

        /// Optional output path for the E4 gate assessment sidecar
        #[arg(long = "e4-assessment-out")]
        pub e4_assessment_out: Option<PathBuf>,

        /// Existing E4 assessment, population request, H7 population, or stack baseline to compare
        /// against
        #[arg(long = "e4-before-assessment", requires = "e4_rescore_out")]
        pub e4_before_assessment: Option<PathBuf>,

        /// Optional output path for the E4 before/after rescore comparison sidecar
        #[arg(long = "e4-rescore-out", requires = "e4_before_assessment")]
        pub e4_rescore_out: Option<PathBuf>,
    }

    #[derive(Args, Debug, Clone)]
    pub struct GeoStackEvidenceCli {
        /// JSON file holding a population request or validated prior stack artifact
        #[arg(long)]
        pub population: PathBuf,
        /// JSON file holding canon_geo_population_evidence_stack_request.v0
        #[arg(long)]
        pub overlay: PathBuf,
    }
}

#[cfg(feature = "geo")]
pub use geo_leaf_args::*;

#[derive(Subcommand, Debug, Clone)]
pub enum InboxSubcommand {
    /// List ranked unresolved inbox items with deterministic pagination
    List(InboxListCli),
    /// Show one unresolved inbox item and its next commands
    Show(InboxShowCli),
    /// Explain one item's priority score components and provenance
    Explain(InboxExplainCli),
    /// Summarize inbox counts and ranking coverage
    Stats(InboxStatsCli),
    /// Export a stable review queue for selected inbox items
    #[command(name = "export-review")]
    ExportReview(InboxExportReviewCli),
    /// Apply explicit review decisions into a grouped unresolved artifact
    #[command(name = "apply-review")]
    ApplyReview(InboxApplyReviewCli),
    /// Plan a bounded entity workbench request without deciding identity
    #[command(name = "plan-entity")]
    PlanEntity(InboxPlanEntityCli),
}

#[derive(Args, Debug, Clone)]
pub struct InboxListCli {
    /// Unresolved inbox JSON artifact
    #[arg(long)]
    pub inbox: PathBuf,

    /// Optional priority policy JSON; defaults to a deterministic baseline policy
    #[arg(long)]
    pub policy: Option<PathBuf>,

    /// Maximum items to return
    #[arg(long, default_value_t = 20)]
    pub limit: usize,

    /// Cursor from a previous list/export page
    #[arg(long)]
    pub cursor: Option<String>,

    /// Filter by event kind; repeatable
    #[arg(long = "event-kind")]
    pub event_kind: Vec<String>,

    /// Filter by reason code; repeatable
    #[arg(long = "reason-code")]
    pub reason_code: Vec<String>,

    /// Filter by field role; repeatable
    #[arg(long = "field-role")]
    pub field_role: Vec<String>,

    /// Filter by ranking partition key; repeatable
    #[arg(long)]
    pub partition: Vec<String>,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct InboxShowCli {
    /// Unresolved inbox JSON artifact
    #[arg(long)]
    pub inbox: PathBuf,

    /// Event key to inspect
    #[arg(long = "event-key")]
    pub event_key: String,

    /// Optional priority policy JSON; defaults to a deterministic baseline policy
    #[arg(long)]
    pub policy: Option<PathBuf>,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct InboxExplainCli {
    /// Unresolved inbox JSON artifact
    #[arg(long)]
    pub inbox: PathBuf,

    /// Event key to explain
    #[arg(long = "event-key")]
    pub event_key: String,

    /// Optional priority policy JSON; defaults to a deterministic baseline policy
    #[arg(long)]
    pub policy: Option<PathBuf>,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct InboxStatsCli {
    /// Unresolved inbox JSON artifact
    #[arg(long)]
    pub inbox: PathBuf,

    /// Optional priority policy JSON; defaults to a deterministic baseline policy
    #[arg(long)]
    pub policy: Option<PathBuf>,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct InboxExportReviewCli {
    /// Unresolved inbox JSON artifact
    #[arg(long)]
    pub inbox: PathBuf,

    /// Explicit output file for the review artifact; stdout is used when omitted
    #[arg(long)]
    pub out: Option<PathBuf>,

    /// Optional priority policy JSON; defaults to a deterministic baseline policy
    #[arg(long)]
    pub policy: Option<PathBuf>,

    /// Maximum items to export
    #[arg(long, default_value_t = 100)]
    pub limit: usize,

    /// Cursor from a previous list/export page
    #[arg(long)]
    pub cursor: Option<String>,

    /// Filter by event kind; repeatable
    #[arg(long = "event-kind")]
    pub event_kind: Vec<String>,

    /// Filter by reason code; repeatable
    #[arg(long = "reason-code")]
    pub reason_code: Vec<String>,

    /// Filter by field role; repeatable
    #[arg(long = "field-role")]
    pub field_role: Vec<String>,

    /// Filter by ranking partition key; repeatable
    #[arg(long)]
    pub partition: Vec<String>,

    /// Output mode for the receipt/stdout artifact
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct InboxApplyReviewCli {
    /// Unresolved inbox JSON artifact
    #[arg(long)]
    pub inbox: PathBuf,

    /// Review decision JSON from canon inbox export-review or an operator-edited equivalent
    #[arg(long)]
    pub review: PathBuf,

    /// Expected inbox artifact hash; refuses stale review application
    #[arg(long = "expected-inbox-hash")]
    pub expected_inbox_hash: String,

    /// Explicit grouped artifact output path
    #[arg(long)]
    pub out: PathBuf,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryEmitMode,
}

#[derive(Debug, Clone, Copy, ValueEnum, Default)]
pub enum InboxEntityPlanMode {
    /// Build a cluster-mode entity request
    #[default]
    Cluster,
    /// Build a link-mode entity request
    Link,
}

#[derive(Args, Debug, Clone)]
pub struct InboxPlanEntityCli {
    /// Unresolved inbox JSON artifact
    #[arg(long)]
    pub inbox: PathBuf,

    /// Expected inbox artifact hash; refuses stale planning inputs
    #[arg(long = "expected-inbox-hash")]
    pub expected_inbox_hash: String,

    /// Explicit entity request output path
    #[arg(long)]
    pub out: PathBuf,

    /// Optional priority policy JSON; defaults to a deterministic baseline policy
    #[arg(long)]
    pub policy: Option<PathBuf>,

    /// Event key to include; repeatable. Defaults to top ranked item.
    #[arg(long = "event-key")]
    pub event_key: Vec<String>,

    /// Maximum ranked items to include when --event-key is omitted
    #[arg(long, default_value_t = 1)]
    pub limit: usize,

    /// Entity workbench mode to request
    #[arg(long, value_enum, default_value = "cluster")]
    pub mode: InboxEntityPlanMode,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct ProjectInitCli {
    /// Empty or missing project directory to initialize
    pub directory: PathBuf,

    /// Neutral project identifier to write into the generated manifest
    #[arg(long = "project-id", default_value = "project.synthetic.alpha")]
    pub project_id: String,

    /// External mapping/profile reference for the sample source declaration
    #[arg(long = "mapping-profile", default_value = "pkg.synthetic:contacts")]
    pub mapping_profile: String,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: ProjectEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct ProjectValidateCli {
    /// Project directory containing the manifest
    pub directory: PathBuf,

    /// Manifest path, relative to the project directory unless absolute
    #[arg(long, default_value = "canon.project.toml")]
    pub manifest: PathBuf,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: ProjectEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct ProjectDescribeCli {
    /// Project directory containing the manifest
    pub directory: PathBuf,

    /// Manifest path, relative to the project directory unless absolute
    #[arg(long, default_value = "canon.project.toml")]
    pub manifest: PathBuf,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: ProjectEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct ProjectLockRefreshCli {
    /// Project manifest path to lock
    #[arg(long)]
    pub manifest: PathBuf,

    /// Lock artifact output path
    #[arg(long)]
    pub out: PathBuf,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: ProjectEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct ProjectPlanCli {
    /// Project manifest path
    #[arg(long)]
    pub manifest: PathBuf,

    /// Project lock artifact path
    #[arg(long)]
    pub lock: PathBuf,

    /// Optional plan artifact output path
    #[arg(long)]
    pub out: Option<PathBuf>,

    /// Node id whose existing cache entry should be treated as a hit
    #[arg(long = "cache-hit")]
    pub cache_hits: Vec<String>,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: ProjectEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct ProjectRunCli {
    /// Project plan artifact path for validated execution or receipt reuse
    #[arg(long)]
    pub plan: Option<PathBuf>,

    /// Project manifest path used when compiling a plan inline for execution or reuse
    #[arg(long)]
    pub manifest: Option<PathBuf>,

    /// Project lock artifact path used when compiling a plan inline for execution or reuse
    #[arg(long)]
    pub lock: Option<PathBuf>,

    /// Node id to execute or reuse, including its dependencies
    #[arg(long = "node")]
    pub nodes: Vec<String>,

    /// Workspace root containing existing v2 receipts and declared relative outputs
    #[arg(long, default_value = ".")]
    pub workspace: PathBuf,

    /// Work directory under the workspace containing v2 receipts
    #[arg(long = "work-dir", default_value = "work")]
    pub work_dir: PathBuf,

    /// Deterministic scheduler-width ceiling; the current executor loop is serial
    #[arg(long = "max-parallelism", default_value_t = 1)]
    pub max_parallelism: usize,

    /// Permit declared network effects at the policy gate; internal executors remain offline
    #[arg(long = "allow-network")]
    pub allow_network: bool,

    /// Permit declared mutation gates at the policy gate; a registered executor is still required
    #[arg(long = "allow-mutation-gates")]
    pub allow_mutation_gates: bool,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: ProjectEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct PackagePackCli {
    /// Package root directory to normalize and archive
    #[arg(long)]
    pub root: PathBuf,

    /// Canonical package JSON bytes to bind into package.json
    #[arg(long)]
    pub package: PathBuf,

    /// Single-file local archive output path
    #[arg(long)]
    pub out: PathBuf,
}

#[derive(Args, Debug, Clone)]
pub struct PackageInspectCli {
    /// Local package archive to inspect
    pub archive: PathBuf,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct PackageVerifyCli {
    /// Local package archive to verify
    pub archive: PathBuf,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct PackageUnpackCli {
    /// Local package archive to unpack
    pub archive: PathBuf,

    /// Existing empty target directory
    #[arg(long)]
    pub target: PathBuf,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct PackagePushCli {
    /// Local package archive to verify and publish
    #[arg(long)]
    pub archive: PathBuf,

    /// OCI Distribution registry base URL, for example http://127.0.0.1:5000
    #[arg(long)]
    pub registry: String,

    /// OCI repository name, for example canon/registry
    #[arg(long)]
    pub repository: String,

    /// Optional mutable tag to write after uploading the immutable digest
    #[arg(long)]
    pub tag: Option<String>,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryEmitMode,
}

#[derive(Args, Debug, Clone)]
#[command(group(ArgGroup::new("reference").required(true).multiple(false).args(["digest", "tag"])))]
pub struct PackagePullCli {
    /// OCI Distribution registry base URL, for example http://127.0.0.1:5000
    #[arg(long)]
    pub registry: String,

    /// OCI repository name, for example canon/registry
    #[arg(long)]
    pub repository: String,

    /// External content cache directory to materialize verified package bytes into
    #[arg(long)]
    pub cache: PathBuf,

    /// Immutable OCI manifest digest to pull, such as sha256:<64 lowercase hex>
    #[arg(long)]
    pub digest: Option<String>,

    /// Mutable tag to resolve exactly once before pulling by the resolved digest
    #[arg(long)]
    pub tag: Option<String>,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct DoctorArgs {
    /// Deprecated alias of `doctor triage --json`
    #[arg(long = "robot-triage")]
    pub robot_triage: bool,

    /// Emit the cmdrvl.doctor.v1 health report as JSON when no doctor subcommand is provided
    #[arg(long)]
    pub json: bool,

    #[command(subcommand)]
    pub command: Option<DoctorCommand>,
}

#[derive(Subcommand, Debug, Clone)]
pub enum DoctorCommand {
    /// Deprecated alias of `doctor [--json]`: report compiled manifest and read-only contract health
    Health(DoctorJsonArgs),
    /// Describe doctor commands, exit codes, side effects, and fixers; `--json` embeds the operator.v1 contract
    Capabilities(DoctorJsonArgs),
    /// Report health with next actions for an agent that has to decide what to run next
    Triage(DoctorJsonArgs),
    /// Emit concise machine-oriented usage notes
    #[command(name = "robot-docs")]
    RobotDocs,
}

#[derive(Args, Debug, Clone)]
pub struct DoctorJsonArgs {
    /// Emit JSON instead of concise text
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Debug, Clone)]
pub struct CapabilitiesArgs {
    /// Emit JSON instead of concise text
    #[arg(long)]
    pub json: bool,

    /// With --json, also list the hidden command groups (geo, entity, strategy,
    /// inbox, package, project, temporal)
    #[arg(long, requires = "json")]
    pub all: bool,
}

#[derive(Args, Debug, Clone)]
pub struct RobotDocsCli {
    #[command(subcommand)]
    pub command: RobotDocsSubcommand,
}

#[derive(Subcommand, Debug, Clone)]
pub enum RobotDocsSubcommand {
    /// Emit the agent-oriented markdown guide to canon's discovery surfaces
    Guide,
}

#[derive(Args, Debug, Clone)]
pub struct RegistryCommand {
    #[command(subcommand)]
    pub command: RegistrySubcommand,
}

#[derive(Args, Debug, Clone)]
pub struct EntityCommand {
    #[command(subcommand)]
    pub command: EntitySubcommand,
}

#[derive(Args, Debug, Clone)]
pub struct EntityProfileCommand {
    #[command(subcommand)]
    pub command: EntityProfileSubcommand,
}

#[derive(Args, Debug, Clone)]
pub struct EntityReviewCommand {
    #[command(subcommand)]
    pub command: EntityReviewSubcommand,
}

#[derive(Args, Debug, Clone)]
pub struct EntityIndexCommand {
    #[command(subcommand)]
    pub command: EntityIndexSubcommand,
}

#[derive(Args, Debug, Clone)]
pub struct EntityCalibrateCommand {
    #[command(subcommand)]
    pub command: EntityCalibrateSubcommand,
}

#[derive(Args, Debug, Clone)]
pub struct StrategyCommand {
    #[command(subcommand)]
    pub command: StrategySubcommand,
}

#[derive(Subcommand, Debug, Clone)]
pub enum RegistrySubcommand {
    /// Create an empty self-authored registry with its default ID scheme
    Init(RegistryInitCli),
    /// Export a registry as a downstream serving or transform artifact
    Export(RegistryExportCli),
    /// Suggest the next canonical ID for a self-authored registry namespace
    #[command(name = "next-id")]
    NextId(RegistryNextIdCli),
    /// Verify an agent-friendly id (check symbols, kind prefix) and resolve it
    #[command(name = "check-id")]
    CheckId(RegistryCheckIdCli),
    /// Print a registry directory's hand-off identity, or check a pinned reference against it
    Identity(RegistryIdentityCli),
    /// Append one exact alias entry to a self-authored registry
    #[command(name = "add-entry")]
    AddEntry(RegistryAddEntryCli),
    /// Attach many exact aliases to existing canonical IDs in one versioned write
    #[command(name = "add-entries")]
    AddEntries(RegistryAddEntriesCli),
    /// Mint one self-authored canonical ID with one or more starting aliases
    Mint(RegistryMintCli),
    /// Mint many self-authored canonical IDs from a JSONL file in one registry version
    #[command(name = "mint-batch")]
    MintBatch(RegistryMintBatchCli),
    /// Persist a registry's default self-authored canonical ID scheme
    #[command(name = "default-id-scheme")]
    DefaultIdScheme(RegistryDefaultIdSchemeCli),
    /// Opt a registry into optional scope dimensions (bare lookup allowed; scoped lookup falls back to the unscoped entry)
    #[command(name = "scope-policy")]
    ScopePolicy(RegistryScopePolicyCli),
    /// Compare two registry versions and report what changed
    Diff(RegistryDiffCli),
    /// Audit a seed corpus against a registry for authoring workflows
    Audit(RegistryAuditCli),
    /// Materialize a registry from a provider and seed corpus
    Build(RegistryBuildCli),
    /// Capture or replay provider evidence from a seed column
    Search(RegistrySearchCli),
    /// Match cached OpenFIGI candidates and emit evidence for an existing session
    SearchEvidence(RegistrySearchEvidenceCli),
    /// Refresh an offline provider index or query a pinned snapshot
    ProviderIndex(RegistryProviderIndexCli),
    /// Check registry health before production use
    Lint(RegistryLintCli),
    /// List registry providers available for materialization or candidate search
    Providers(RegistryProvidersCli),
    /// Merge two canonical IDs as a reviewed registry version; the retired ID resolves to the survivor
    Correct(RegistryCorrectCli),
    /// Show the --provider-config option schema for one provider
    #[command(name = "provider-schema")]
    ProviderSchema(RegistryProviderSchemaCli),
}

#[derive(Debug, Clone, ValueEnum)]
pub enum RegistryExportFormatCli {
    /// Deterministic CSV seed for dbt or SQL transform tools; Parquet is available with --parquet
    #[value(name = "dbt-seed")]
    DbtSeed,
    /// Self-describing SQLite search artifact for serving endpoints
    #[value(name = "search-index")]
    SearchIndex,
    /// Deterministic key-to-key CSV: one row per canonical ID, one column per key namespace; Parquet is available with --parquet
    #[value(name = "key-crosswalk")]
    KeyCrosswalk,
    /// One directed fact per row, retaining raw and resolved endpoints and provenance
    #[value(name = "relations-seed")]
    RelationsSeed,
    /// One deterministic JSON entity card per canonical ID, including relation and distinct context
    #[value(name = "entity-card")]
    EntityCard,
    /// The lookup index as one JSON document, for in-memory lookup (the canon-core library)
    #[value(name = "lookup-snapshot")]
    LookupSnapshot,
    /// How two things are linked, answered from the registry alone: the chain of committed outcomes
    #[value(name = "link-evidence")]
    LinkEvidence,
}

#[derive(Args, Debug, Clone)]
pub struct RegistryExportCli {
    /// Registry directory to export
    #[arg(long, required_unless_present = "registries")]
    pub registry: Option<PathBuf>,

    /// Registries map (kind to registry); only valid with --format link-evidence
    #[arg(long, conflicts_with = "registry")]
    pub registries: Option<PathBuf>,

    /// Start of a link-evidence question: an exact surface, key:<namespace>:<value> or a canonical id
    #[arg(long)]
    pub from: Option<String>,

    /// End of a link-evidence question
    #[arg(long)]
    pub to: Option<String>,

    /// Export format
    #[arg(long, value_enum)]
    pub format: RegistryExportFormatCli,

    /// Write dbt-seed, key-crosswalk or relations-seed as Parquet; CSV remains the default
    #[arg(long)]
    pub parquet: bool,

    /// Output artifact path; optional for link-evidence, whose answer goes to stdout
    #[arg(long)]
    pub out: Option<PathBuf>,

    /// Required context namespace for dbt-seed exports; optional metadata for search-index exports
    #[arg(long)]
    pub namespace: Option<String>,

    /// Include only entries from this root-level mapping file; repeatable
    #[arg(long = "source-file")]
    pub source_files: Vec<String>,

    /// Include only entries with this canonical_type; repeatable
    #[arg(long = "canonical-type")]
    pub canonical_types: Vec<String>,

    /// Include only entries whose rule_id starts with this prefix; repeatable
    #[arg(long = "rule-id-prefix")]
    pub rule_id_prefixes: Vec<String>,

    /// Prefix used to materialize canonical_iri from a bare canonical_id
    #[arg(long = "canonical-iri-prefix", default_value = "cmdrvl:")]
    pub canonical_iri_prefix: String,

    /// Optional companion dbt schema.yml path; only valid with --format dbt-seed
    #[arg(long = "schema-out")]
    pub schema_out: Option<PathBuf>,

    /// Optional dbt singular test SQL path guarding normalized-key collapse
    #[arg(long = "anti-collapse-test-out")]
    pub anti_collapse_test_out: Option<PathBuf>,

    /// Restrict entity-card output to these canonical IDs; only valid with --format entity-card
    #[arg(long = "id")]
    pub ids: Vec<String>,

    /// Maximum bytes per entity-card JSON document; only valid with --format entity-card
    #[arg(long = "max-bytes")]
    pub max_bytes: Option<usize>,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryEmitMode,

    /// Shorthand for `--emit json`; refused when combined with `--emit`
    #[arg(long, conflicts_with = "emit")]
    pub json: bool,
}

#[derive(Args, Debug, Clone)]
pub struct RegistryInitCli {
    /// Registry directory to create
    #[arg(long)]
    pub registry: PathBuf,

    /// Stable registry identifier
    #[arg(long = "registry-id")]
    pub registry_id: String,

    /// Default canonical ID prefix
    #[arg(long)]
    pub prefix: String,

    /// Zero-padding width for the numeric suffix (default: 3)
    #[arg(long = "zero-pad")]
    pub zero_pad: Option<usize>,

    /// Human-readable registry description
    #[arg(long)]
    pub description: Option<String>,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryEmitMode,

    /// Shorthand for `--emit json`; refused when combined with `--emit`
    #[arg(long, conflicts_with = "emit")]
    pub json: bool,
}

#[derive(Args, Debug, Clone)]
#[command(group(
    ArgGroup::new("version")
        .required(true)
        .args(["next_version", "bump"])
))]
pub struct RegistryCorrectCli {
    /// Registry directory to correct
    #[arg(long)]
    pub registry: PathBuf,

    /// Corrections JSONL written by a reviewer: one {"op":"merge",...} line per merge
    #[arg(long = "from")]
    pub from: PathBuf,

    /// Explicit next registry version
    #[arg(long = "next-version")]
    pub next_version: Option<String>,

    /// Registry version component to bump
    #[arg(long, value_enum, conflicts_with = "next_version")]
    pub bump: Option<RegistryVersionBumpMode>,

    /// Rule table; with it a merge of ids carrying different authoritative single-valued keys is refused
    #[arg(long)]
    pub rules: Option<PathBuf>,

    /// Refuse with base_moved unless the registry directory's content_hash is this value
    #[arg(long = "expect-base")]
    pub expect_base: Option<String>,

    /// Print the plan and leave every file byte-identical
    #[arg(long = "dry-run")]
    pub dry_run: bool,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryEmitMode,

    /// Shorthand for `--emit json`; refused when combined with `--emit`
    #[arg(long, conflicts_with = "emit")]
    pub json: bool,
}

#[derive(Args, Debug, Clone)]
pub struct RegistryProvidersCli {
    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryEmitMode,

    /// Shorthand for `--emit json`; refused when combined with `--emit`
    #[arg(long, conflicts_with = "emit")]
    pub json: bool,
}

#[derive(Args, Debug, Clone)]
pub struct RegistryProviderSchemaCli {
    /// Provider id to describe, such as openfigi or mock
    pub provider: String,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryEmitMode,

    /// Shorthand for `--emit json`; refused when combined with `--emit`
    #[arg(long, conflicts_with = "emit")]
    pub json: bool,
}

#[derive(Args, Debug, Clone)]
pub struct RegistryCheckIdCli {
    /// Agent id, optionally followed by ~label (for example org_7k3m9q2xh43z~ares-capital)
    pub id: String,

    /// Registry directory to resolve the id against
    #[arg(long, conflicts_with = "registries")]
    pub registry: Option<PathBuf>,

    /// Registries map YAML: the kinds' agent prefixes are the known kinds
    #[arg(long)]
    pub registries: Option<PathBuf>,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryEmitMode,

    /// Shorthand for `--emit json`; refused when combined with `--emit`
    #[arg(long, conflicts_with = "emit")]
    pub json: bool,
}

#[derive(Args, Debug, Clone)]
pub struct RegistryIdentityCli {
    /// Registry directory to describe
    #[arg(long)]
    pub registry: PathBuf,

    /// Pinned reference [<registry id>:]<canonical id>@<registry version>#<closure hash> to check
    #[arg(long = "ref")]
    pub reference: Option<String>,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryEmitMode,

    /// Shorthand for `--emit json`; refused when combined with `--emit`
    #[arg(long, conflicts_with = "emit")]
    pub json: bool,
}

#[derive(Args, Debug, Clone)]
pub struct RegistryNextIdCli {
    /// Canonical ID prefix to allocate under, such as PPL or CPTY
    pub prefix: Option<String>,

    /// Registry directory to inspect
    #[arg(long)]
    pub registry: PathBuf,

    /// Zero-padding width for the numeric suffix
    #[arg(long = "zero-pad")]
    pub zero_pad: Option<usize>,

    /// Output mode
    #[arg(
        long,
        value_enum,
        default_value = "plain",
        default_value_if("json", clap::builder::ArgPredicate::IsPresent, "json")
    )]
    pub emit: RegistryPlainJsonEmitMode,

    /// Shorthand for `--emit json`; refused when combined with `--emit`
    #[arg(long, conflicts_with = "emit")]
    pub json: bool,
}

#[derive(Args, Debug, Clone)]
#[command(group(
    ArgGroup::new("version_update")
        .multiple(false)
        .args(["bump", "next_version"])
))]
pub struct RegistryAddEntryCli {
    /// Registry directory to update
    #[arg(long)]
    pub registry: PathBuf,

    /// Existing root-level mapping file to append to
    #[arg(long = "alias-file")]
    pub alias_file: String,

    /// Canonical ID to map the input alias to
    #[arg(long = "canonical-id")]
    pub canonical_id: String,

    /// Exact input alias to write
    #[arg(long)]
    pub input: String,

    /// Rule ID for this authored alias
    #[arg(long = "rule-id")]
    pub rule_id: String,

    /// Canonical type; inferred only for an existing canonical ID with one type
    #[arg(long = "canonical-type")]
    pub canonical_type: Option<String>,

    /// Exact lookup scope binding, repeatable: DIMENSION=VALUE
    #[arg(long = "scope")]
    pub scope: Vec<String>,

    /// Numeric semver bump to apply; defaults to patch when --next-version is absent
    #[arg(long, value_enum)]
    pub bump: Option<RegistryVersionBumpMode>,

    /// Explicit next registry version for non-numeric or calendar versions
    #[arg(long = "next-version")]
    pub next_version: Option<String>,

    /// Skip standard registry lint before accepting the write
    #[arg(long = "no-lint")]
    pub no_lint: bool,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryPlainJsonEmitMode,

    /// Shorthand for `--emit json`; refused when combined with `--emit`
    #[arg(long, conflicts_with = "emit")]
    pub json: bool,
}

#[derive(Args, Debug, Clone)]
#[command(group(
    ArgGroup::new("version_update")
        .multiple(false)
        .args(["bump", "next_version"])
))]
pub struct RegistryAddEntriesCli {
    /// Registry directory to update
    #[arg(long)]
    pub registry: PathBuf,

    /// JSONL file containing canonical_id, alias_file, input, and rule_id objects
    #[arg(long)]
    pub from: PathBuf,

    /// Numeric semver bump to apply; defaults to patch when --next-version is absent
    #[arg(long, value_enum)]
    pub bump: Option<RegistryVersionBumpMode>,

    /// Explicit next registry version for non-numeric or calendar versions
    #[arg(long = "next-version")]
    pub next_version: Option<String>,

    /// Skip standard registry lint before accepting the write
    #[arg(long = "no-lint")]
    pub no_lint: bool,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryPlainJsonEmitMode,

    /// Shorthand for `--emit json`; refused when combined with `--emit`
    #[arg(long, conflicts_with = "emit")]
    pub json: bool,
}

#[derive(Args, Debug, Clone)]
#[command(group(
    ArgGroup::new("version_update")
        .multiple(false)
        .args(["bump", "next_version"])
))]
pub struct RegistryMintBatchCli {
    /// Registry directory to update
    #[arg(long)]
    pub registry: PathBuf,

    /// Prefix override for allocation; defaults to the registry's default_id_scheme
    #[arg(long)]
    pub prefix: Option<String>,

    /// Default canonical type for batch items that do not name their own
    #[arg(long = "canonical-type")]
    pub canonical_type: String,

    /// JSONL file: one {"with_alias": ["FILE=INPUT:RULE_ID", ...]} object per line
    #[arg(long)]
    pub from: PathBuf,

    /// Numeric semver bump to apply; defaults to patch when --next-version is absent
    #[arg(long, value_enum)]
    pub bump: Option<RegistryVersionBumpMode>,

    /// Explicit next registry version for non-numeric or calendar versions
    #[arg(long = "next-version")]
    pub next_version: Option<String>,

    /// Skip standard registry lint before accepting the write
    #[arg(long = "no-lint")]
    pub no_lint: bool,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryPlainJsonEmitMode,

    /// Shorthand for `--emit json`; refused when combined with `--emit`
    #[arg(long, conflicts_with = "emit")]
    pub json: bool,
}

#[derive(Args, Debug, Clone)]
#[command(group(
    ArgGroup::new("mint_id")
        .multiple(false)
        .args(["canonical_id", "prefix"])
))]
#[command(group(
    ArgGroup::new("version_update")
        .multiple(false)
        .args(["bump", "next_version"])
))]
pub struct RegistryMintCli {
    /// Registry directory to update
    #[arg(long)]
    pub registry: PathBuf,

    /// Explicit canonical ID; omit to allocate with next-id
    #[arg(long = "canonical-id")]
    pub canonical_id: Option<String>,

    /// Prefix override for allocation when --canonical-id is omitted
    #[arg(long)]
    pub prefix: Option<String>,

    /// Canonical type for the minted entity
    #[arg(long = "canonical-type")]
    pub canonical_type: String,

    /// Alias spec, repeatable: FILE=INPUT:RULE_ID
    #[arg(long = "with-alias")]
    pub with_alias: Vec<String>,

    /// Exact lookup scope binding, repeatable: DIMENSION=VALUE
    #[arg(long = "scope")]
    pub scope: Vec<String>,

    /// Numeric semver bump to apply; defaults to patch when --next-version is absent
    #[arg(long, value_enum)]
    pub bump: Option<RegistryVersionBumpMode>,

    /// Explicit next registry version for non-numeric or calendar versions
    #[arg(long = "next-version")]
    pub next_version: Option<String>,

    /// Skip standard registry lint before accepting the write
    #[arg(long = "no-lint")]
    pub no_lint: bool,

    /// Create any --with-alias root alias file that does not exist yet (starts as []); rolled back on failure
    #[arg(long = "create-alias-file")]
    pub create_alias_file: bool,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryPlainJsonEmitMode,

    /// Shorthand for `--emit json`; refused when combined with `--emit`
    #[arg(long, conflicts_with = "emit")]
    pub json: bool,
}

#[derive(Args, Debug, Clone)]
#[command(group(
    ArgGroup::new("version_update")
        .multiple(false)
        .args(["bump", "next_version"])
))]
pub struct RegistryDefaultIdSchemeCli {
    /// Registry directory to update
    #[arg(long)]
    pub registry: PathBuf,

    /// Canonical ID prefix to store as the default scheme
    #[arg(long)]
    pub prefix: String,

    /// Zero-padding width for the numeric suffix
    #[arg(long = "zero-pad")]
    pub zero_pad: Option<usize>,

    /// Refuse instead of warning when existing in-namespace IDs are out of scheme
    #[arg(long)]
    pub strict: bool,

    /// Numeric semver bump to apply; defaults to patch when --next-version is absent
    #[arg(long, value_enum)]
    pub bump: Option<RegistryVersionBumpMode>,

    /// Explicit next registry version for non-numeric or calendar versions
    #[arg(long = "next-version")]
    pub next_version: Option<String>,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryPlainJsonEmitMode,

    /// Shorthand for `--emit json`; refused when combined with `--emit`
    #[arg(long, conflicts_with = "emit")]
    pub json: bool,
}

#[derive(Args, Debug, Clone)]
#[command(group(
    ArgGroup::new("version_update")
        .multiple(false)
        .args(["bump", "next_version"])
))]
pub struct RegistryScopePolicyCli {
    /// Registry directory to update
    #[arg(long)]
    pub registry: PathBuf,

    /// Scope dimension to declare optional (repeatable; supported: role)
    #[arg(long = "optional-dimension")]
    pub optional_dimension: Vec<String>,

    /// Scope dimension to take off the optional list (repeatable)
    #[arg(long = "remove-dimension")]
    pub remove_dimension: Vec<String>,

    /// Numeric semver bump to apply; defaults to patch when --next-version is absent
    #[arg(long, value_enum)]
    pub bump: Option<RegistryVersionBumpMode>,

    /// Explicit next registry version for non-numeric or calendar versions
    #[arg(long = "next-version")]
    pub next_version: Option<String>,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryPlainJsonEmitMode,

    /// Shorthand for `--emit json`; refused when combined with `--emit`
    #[arg(long, conflicts_with = "emit")]
    pub json: bool,
}

#[derive(Subcommand, Debug, Clone)]
pub enum EntitySubcommand {
    /// Create a session workspace and bind it to one registry
    Session(EntitySessionCommand),
    /// Run the full entity orchestration flow
    Run(EntityRunCli),
    /// Validate and project profile-mapped observations for entity preparation
    Prepare(EntityPrepareCli),
    /// Build artifact-backed entity indexes
    Index(EntityIndexCommand),
    /// Generate candidate neighborhoods
    Block(EntityBlockCli),
    /// Evaluate candidate retrieval recall against sealed public gold labels
    #[command(name = "candidate-recall")]
    CandidateRecall(EntityCandidateRecallCli),
    /// Sweep entity threshold tuples against gold labels and recommend a read-only strategy fragment
    Calibrate(EntityCalibrateCommand),
    /// Score typed evidence for candidate pairs
    Evidence(EntityEvidenceCli),
    /// Solve entity identity assignments from evidence artifacts
    Solve(EntitySolveCli),
    /// Link two row sets through the artifact-backed entity workbench
    #[cfg(feature = "workbench")]
    Link(EntityLinkCli),
    /// Audit an entity result artifact against a suite
    Audit(EntityAuditCli),
    /// Promote an audited entity result into the registry and escrow sidecars
    Promote(EntityPromoteCli),
    /// Replay accepted entity assignments onto input rows
    Apply(EntityApplyCli),
    /// Explain one entity row, canonical entity, or escrow entity
    Explain(EntityExplainCli),
    /// List and initialize built-in entity profile templates
    Profile(EntityProfileCommand),
    /// Export and import human adjudication review queues
    Review(EntityReviewCommand),
}

#[derive(Args, Debug, Clone)]
pub struct EntitySessionCommand {
    #[command(subcommand)]
    pub command: EntitySessionSubcommand,
}

#[derive(Subcommand, Debug, Clone)]
pub enum EntitySessionSubcommand {
    /// Create a session workspace and bind it to one registry
    Init(EntitySessionInitCli),
    /// Append observation JSONL to an evidence session, rejecting bad rows individually
    Ingest(EntitySessionIngestCli),
    /// Append typed evidence JSONL or import reviewed YAML decisions
    Assert(EntitySessionAssertCli),
    /// Solve session observations and evidence with a declared deterministic rule table
    Solve(EntitySessionSolveCli),
    /// Mint registry entries for accepted session clusters
    Commit(EntitySessionCommitCli),
    /// Report where an evidence session stands without opening its artifacts
    Status(EntitySessionStatusCli),
    /// Explain a session observation, surface, or cluster from the recorded solve
    Explain(EntitySessionExplainCli),
    /// State what the session still leaves unresolved, and the evidence kinds that would settle each part
    Frontier(EntitySessionFrontierCli),
    /// Plain rendering of the session frontier (same as frontier --emit summary)
    Next(EntitySessionNextCli),
    /// Write the evidence behind each committed outcome as deterministic local files
    Export(EntitySessionExportCli),
    /// Run Canon's entity operators over the session's observations and append their findings as evidence
    Derive(EntitySessionDeriveCli),
    /// Draw a deterministic tier sample or score operator labels
    Sample(EntitySessionSampleCli),
    /// Initialize or validate the deterministic session rule table
    Rules(EntitySessionRulesCommand),
}

#[derive(Args, Debug, Clone)]
pub struct EntitySessionRulesCommand {
    #[command(subcommand)]
    pub command: EntitySessionRulesSubcommand,
}

#[derive(Subcommand, Debug, Clone)]
pub enum EntitySessionRulesSubcommand {
    /// Write the versioned session rule-table template
    Init(EntitySessionRulesInitCli),
    /// Validate a versioned session rule-table YAML file
    Validate(EntitySessionRulesValidateCli),
}

#[derive(Args, Debug, Clone)]
pub struct EntitySessionRulesInitCli {
    /// Optional output path; without it, print the YAML template
    #[arg(long)]
    pub out: Option<PathBuf>,

    /// Output mode for the result envelope when --out is used
    #[arg(long, value_enum, default_value = "json")]
    pub emit: EntityEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct EntitySessionRulesValidateCli {
    /// YAML rule table to validate
    pub rules: PathBuf,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: EntityEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct EntitySessionInitCli {
    /// Session goal
    #[arg(long)]
    pub goal: String,

    /// Registry directory to use or create (one-kind short form)
    #[arg(
        long,
        required_unless_present = "registries",
        conflicts_with = "registries"
    )]
    pub registry: Option<PathBuf>,

    /// Registries map YAML (canon.session.registries.v1): one registry per entity kind
    #[arg(long, conflicts_with_all = ["registry", "entity_kind", "registry_id", "prefix", "zero_pad"])]
    pub registries: Option<PathBuf>,

    /// Session work directory
    #[arg(long = "work-dir")]
    pub work_dir: PathBuf,

    /// Entity kind stored in the session registry binding
    #[arg(long = "entity-kind", default_value = "organisation")]
    pub entity_kind: String,

    /// Registry identifier, required when --registry/registry.json is absent
    #[arg(long = "registry-id")]
    pub registry_id: Option<String>,

    /// Registry default canonical ID prefix, required when the registry is absent
    #[arg(long)]
    pub prefix: Option<String>,

    /// Registry default ID zero-padding width (default: 3)
    #[arg(long = "zero-pad")]
    pub zero_pad: Option<usize>,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: EntityEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct EntitySessionIngestCli {
    /// Session work directory
    pub session: PathBuf,

    /// Observation JSONL file, or '-' for stdin
    pub observations: PathBuf,

    /// Require the input bytes to have this BLAKE3 digest
    #[arg(long = "expect-digest")]
    pub expect_digest: Option<String>,

    /// Evidence Machine artifact.v0 JSON whose byte_hash names the input
    #[arg(long)]
    pub artifact: Option<PathBuf>,

    /// Evidence Machine receipt.v0 JSON that must list the artifact
    #[arg(long, requires = "artifact")]
    pub receipt: Option<PathBuf>,

    /// Array field in a warehouse_read payload
    #[arg(long = "rows-field", requires = "column_map")]
    pub rows_field: Option<String>,

    /// YAML column map for projecting warehouse rows to observations
    #[arg(long = "column-map", requires = "rows_field")]
    pub column_map: Option<PathBuf>,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: EntityEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct EntitySessionAssertCli {
    /// Session work directory
    pub session: PathBuf,

    /// Evidence JSONL file, or '-' for stdin
    #[arg(required_unless_present = "adjudications")]
    pub evidence: Option<PathBuf>,

    /// Import a reviewed canon.session.adjudications.v1 YAML document
    #[arg(long, conflicts_with_all = ["evidence", "expect_digest", "artifact", "receipt", "column_map", "rows_field"])]
    pub adjudications: Option<PathBuf>,

    /// Require the input bytes to have this BLAKE3 digest
    #[arg(long = "expect-digest")]
    pub expect_digest: Option<String>,

    /// Evidence Machine artifact.v0 JSON whose byte_hash names the input
    #[arg(long)]
    pub artifact: Option<PathBuf>,

    /// Evidence Machine receipt.v0 JSON that must list the artifact
    #[arg(long, requires = "artifact")]
    pub receipt: Option<PathBuf>,

    /// Array field in a warehouse_read payload
    #[arg(long = "rows-field", requires = "column_map")]
    pub rows_field: Option<String>,

    /// YAML column map for projecting warehouse rows to evidence assertions
    #[arg(long = "column-map", requires = "rows_field")]
    pub column_map: Option<PathBuf>,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: EntityEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct EntitySessionSolveCli {
    /// Session work directory
    pub session: PathBuf,

    /// YAML rule table declaring authoritative keys and evidence tiers
    #[arg(long)]
    pub rules: PathBuf,

    /// Extra observation/assertion JSONL to evaluate in an isolated what-if copy
    #[arg(long = "what-if")]
    pub what_if: Option<PathBuf>,

    /// Opt in to review candidates from a typed, dated relationship profile
    #[arg(
        long,
        conflicts_with = "what_if",
        long_help = "Opt in to bounded review candidates from typed, dated relationships. See https://github.com/cmdrvl/canon/blob/main/docs/ENTITY_WORKBENCH_AGENT_GUIDE.md#find-alternate-spellings-from-shared-relationships"
    )]
    pub relationship_profile: Option<PathBuf>,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: EntityEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct EntitySessionExplainCli {
    /// Session work directory
    pub session: PathBuf,

    /// Observation id, exact surface, or cluster:<cluster_id>
    pub query: String,

    /// Inspect dated relationship witnesses.
    #[arg(
        long,
        long_help = "Inspect dated relationship witnesses with a YAML profile. The walkthrough includes copyable rows and commands at https://github.com/cmdrvl/canon/blob/main/docs/ENTITY_WORKBENCH_AGENT_GUIDE.md#inspect-relationship-witnesses"
    )]
    pub relationship_profile: Option<PathBuf>,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: EntityEmitMode,
}

#[derive(Args, Debug, Clone)]
#[command(args_conflicts_with_subcommands = true, subcommand_negates_reqs = true)]
pub struct EntitySessionFrontierCli {
    #[command(subcommand)]
    pub command: Option<EntitySessionFrontierSubcommand>,

    /// Session work directory
    pub session: Option<PathBuf>,

    /// Restrict the frontier to one entity's neighbourhood: a surface or canonical id
    #[arg(long = "seed-entity")]
    pub seed_entity: Option<String>,

    /// Select one deterministic shard, written as INDEX/TOTAL
    #[arg(long, value_parser = crate::entity::session_frontier::FrontierShard::parse)]
    pub shard: Option<crate::entity::session_frontier::FrontierShard>,

    /// Return at most this many frontier items after sharding
    #[arg(long)]
    pub limit: Option<usize>,

    /// Include discovery candidates that still need independent corroboration
    #[arg(long)]
    pub include_candidates: bool,

    /// Rank and plan external evidence requests using a local JSON inventory and budget.
    #[arg(long)]
    pub guidance: Option<PathBuf>,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: EntityEmitMode,
}

#[derive(Subcommand, Debug, Clone)]
pub enum EntitySessionFrontierSubcommand {
    /// Record external acquisition attempts against an existing claim.
    Record {
        /// Session work directory
        session: PathBuf,
        /// Guidance JSON containing the attempts and their claim IDs
        #[arg(long)]
        guidance: PathBuf,
    },
    /// Claim a disjoint batch of unclaimed frontier items for a worker
    Claim(EntitySessionFrontierClaimCli),
    /// Release an active frontier lease
    Release(EntitySessionFrontierReleaseCli),
}

#[derive(Args, Debug, Clone)]
pub struct EntitySessionFrontierClaimCli {
    /// Session work directory
    pub session: PathBuf,

    /// Stable worker identifier
    #[arg(long)]
    pub worker: String,

    /// Maximum frontier items to claim
    #[arg(long)]
    pub limit: usize,

    /// Lease lifetime in seconds
    #[arg(long = "ttl-secs")]
    pub ttl_secs: u64,

    /// Include discovery candidates after existing review and key work
    #[arg(long)]
    pub include_candidates: bool,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: EntityEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct EntitySessionFrontierReleaseCli {
    /// Session work directory
    pub session: PathBuf,

    /// Claim identifier returned by `frontier claim`
    #[arg(long = "claim-id")]
    pub claim_id: String,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: EntityEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct EntitySessionDeriveCli {
    /// Session work directory
    #[arg(required_unless_present = "show_profile")]
    pub session: Option<PathBuf>,

    /// Entity profile (YAML or package JSON) declaring the operators to run.
    /// Omit both profile options to run the default name profile
    #[arg(long, conflicts_with = "builtin_profile")]
    pub profile: Option<String>,

    /// Use a profile included with the installed binary
    #[arg(long, value_enum)]
    pub builtin_profile: Option<EntitySessionBuiltinProfileCli>,

    /// Print an included profile and sample input as JSON without opening a session
    #[arg(long, value_enum, conflicts_with_all = ["session", "profile", "builtin_profile", "strategy", "no_registry_candidates"])]
    pub show_profile: Option<EntitySessionBuiltinProfileCli>,

    /// Entity strategy YAML (blocking and budget configuration). Omit it to
    /// run the built-in strategy
    #[arg(long)]
    pub strategy: Option<PathBuf>,

    /// Do not use the registry's aliases as candidates for the session's surfaces
    #[arg(long = "no-registry-candidates")]
    pub no_registry_candidates: bool,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: EntityEmitMode,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum EntitySessionBuiltinProfileCli {
    /// Find organization spelling variants for review using n-grams and Jaro-Winkler
    OrganizationNameReview,
}

#[derive(Debug, Clone, ValueEnum)]
pub enum EntitySessionExportFormatCli {
    /// One closure directory per outcome of the latest commit, ready for `pack seal`
    #[value(name = "evidence-closure")]
    EvidenceClosure,
}

#[derive(Args, Debug, Clone)]
pub struct EntitySessionExportCli {
    /// Session work directory
    pub session: PathBuf,

    /// Export format
    #[arg(long, value_enum)]
    pub format: EntitySessionExportFormatCli,

    /// Directory to write the closure directories into
    #[arg(long)]
    pub out: PathBuf,

    /// Write only this outcome's closure (its outcome_ref, as printed by commit)
    #[arg(long)]
    pub outcome: Option<String>,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: EntityEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct EntitySessionNextCli {
    /// Session work directory
    pub session: PathBuf,

    /// Restrict the frontier to one entity's neighbourhood: a surface or canonical id
    #[arg(long = "seed-entity")]
    pub seed_entity: Option<String>,
}

#[derive(Args, Debug, Clone)]
#[command(group(
    ArgGroup::new("version")
        .required(true)
        .args(["next_version", "bump"])
))]
pub struct EntitySessionCommitCli {
    /// Session work directory
    pub session: PathBuf,

    /// Explicit registry version to write
    #[arg(long = "next-version", conflicts_with = "bump")]
    pub next_version: Option<String>,

    /// Registry version component to bump
    #[arg(long, value_enum, conflicts_with = "next_version")]
    pub bump: Option<RegistryVersionBumpMode>,

    /// Refuse with base_moved unless the registry directory's content_hash is this value
    /// (kind=hash,kind=hash for a session with several registries)
    #[arg(long = "expect-base")]
    pub expect_base: Option<String>,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: EntityEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct EntitySessionStatusCli {
    /// Session work directory
    pub session: PathBuf,

    /// Optional rules YAML; when given, status also reports rule drift against the solve
    #[arg(long)]
    pub rules: Option<PathBuf>,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: EntityEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct EntitySessionSampleCli {
    /// Session work directory
    pub session: PathBuf,

    /// Tier or population stratum to sample
    #[arg(long, default_value = "tier_b")]
    pub stratum: String,

    /// Number of pairs to return; a short population is returned whole
    #[arg(long, default_value_t = 20)]
    pub count: usize,

    /// Stable sampling seed
    #[arg(long)]
    pub seed: Option<String>,

    /// Restrict the sample to one entity type
    #[arg(long = "entity-type")]
    pub entity_type: Option<String>,

    /// Omit tier and evidence fields so a labeller cannot see the stratum
    #[arg(long)]
    pub blind: bool,

    /// Seed surface or canonical id for the neighbourhood stratum
    #[arg(long = "seed-entity")]
    pub seed_entity: Option<String>,

    /// JSONL labels to score instead of drawing a sample
    #[arg(long)]
    pub score: Option<PathBuf>,

    /// Output mode
    #[arg(long, value_enum, default_value = "jsonl")]
    pub emit: EntitySessionSampleEmitMode,
}

#[derive(Subcommand, Debug, Clone)]
pub enum EntityIndexSubcommand {
    /// Build deterministic index artifacts for a work directory
    Build(EntityIndexBuildCli),
}

#[derive(Subcommand, Debug, Clone)]
pub enum EntityCalibrateSubcommand {
    /// Estimate support evidence weights from aggregated agreement patterns
    Em(EntityCalibrateEmCli),
    /// Sweep deterministic integer threshold tuples against gold labels
    Sweep(EntityCalibrateSweepCli),
}

#[derive(Subcommand, Debug, Clone)]
pub enum StrategySubcommand {
    /// Derive a deterministic schema profile from CSV, TSV, JSONL, or NDJSON input
    Profile(StrategyProfileCli),
    /// Audit a frozen script against a deterministic fixture suite
    Audit(StrategyAuditCli),
    /// Resolve a schema shape and skill hash to a frozen champion script
    Resolve(StrategyResolveCli),
    /// Register a verified frozen champion script for a schema shape and skill hash
    Register(StrategyRegisterCli),
    /// Update an active strategy champion in place with a version bump
    Update(StrategyUpdateCli),
    /// Deprecate a champion so active resolution ignores it without deleting history
    Deprecate(StrategyDeprecateCli),
    /// Promote an operator-attested champion to proof-attested
    Promote(StrategyPromoteCli),
    /// List strategy champions, provenance, grades, and lifecycle status
    List(StrategyListCli),
    /// Explain active and ignored entries for one strategy key
    Explain(StrategyExplainCli),
    /// Compare two frozen-script strategy registry versions
    Diff(StrategyDiffCli),
}

#[derive(Args, Debug, Clone)]
pub struct RegistryDiffCli {
    /// Older registry directory
    #[arg(long)]
    pub old: PathBuf,

    /// Newer registry directory
    #[arg(long)]
    pub new: PathBuf,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryEmitMode,

    /// Shorthand for `--emit json`; refused when combined with `--emit`
    #[arg(long, conflicts_with = "emit")]
    pub json: bool,
}

#[derive(Args, Debug, Clone)]
pub struct RegistryAuditCli {
    /// Seed CSV or JSONL file to audit (use '-' for stdin with JSONL)
    pub seed: PathBuf,

    /// Registry directory to audit against
    #[arg(long)]
    pub registry: PathBuf,

    /// Column containing seed identifiers
    #[arg(long)]
    pub column: String,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryEmitMode,

    /// Shorthand for `--emit json`; refused when combined with `--emit`
    #[arg(long, conflicts_with = "emit")]
    pub json: bool,

    /// Refuse if input exceeds N data rows
    #[arg(long)]
    pub max_rows: Option<usize>,

    /// Refuse if input exceeds N bytes
    #[arg(long)]
    pub max_bytes: Option<u64>,
}

#[derive(Args, Debug, Clone)]
pub struct RegistryBuildCli {
    /// Provider source name
    #[arg(long)]
    pub source: String,

    /// Seed CSV or JSONL file to materialize from
    #[arg(long)]
    pub seed: PathBuf,

    /// Column containing seed identifiers
    #[arg(long)]
    pub seed_column: String,

    /// Output registry directory
    #[arg(long)]
    pub output: PathBuf,

    /// Registry version to write into registry.json
    #[arg(long)]
    pub version: String,

    /// Carry forward existing registry entries and fetch only new identifiers
    #[arg(long)]
    pub incremental: bool,

    /// Refuse if input exceeds N data rows
    #[arg(long)]
    pub max_rows: Option<usize>,

    /// Refuse if input exceeds N bytes
    #[arg(long)]
    pub max_bytes: Option<u64>,

    /// Override provider batch size
    #[arg(long)]
    pub batch_size: Option<usize>,

    /// Override provider rate limit delay in milliseconds
    #[arg(long)]
    pub rate_limit_ms: Option<u64>,

    /// Provider-specific key=value option (repeatable), e.g. OpenFIGI id_type/base_url/api_key/exchCode
    #[arg(long = "provider-config", value_name = "KEY=VALUE")]
    pub provider_config: Vec<String>,

    /// Accepted so `--json` works on every registry command; the output is always JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Debug, Clone)]
pub struct RegistrySearchCli {
    /// Provider that captures or replays candidate sets
    #[arg(long, default_value = "openfigi-search")]
    pub source: String,

    /// Seed CSV or JSONL file containing search queries
    #[arg(long)]
    pub seed: PathBuf,

    /// Column containing the provider's identifiers or search text
    #[arg(long)]
    pub seed_column: String,

    /// Directory holding request receipts and verified response bytes
    #[arg(long)]
    pub cache: PathBuf,

    /// Require cached responses and use no network
    #[arg(long)]
    pub replay: bool,

    /// Override the delay between provider requests in milliseconds
    #[arg(long)]
    pub rate_limit_ms: Option<u64>,

    /// Provider option from registry provider-schema, such as max_pages=10
    #[arg(long, value_name = "KEY=VALUE")]
    pub provider_config: Vec<String>,
}

#[derive(Args, Debug, Clone)]
pub struct RegistryProviderIndexCli {
    /// Dedicated SQLite database for one source, scope and selector
    #[arg(long)]
    pub database: PathBuf,
    /// Full provider manifest or ordered delta, for refresh
    #[arg(
        long,
        conflicts_with = "snapshot",
        requires = "profile",
        required_unless_present = "snapshot"
    )]
    pub input_manifest: Option<PathBuf>,
    /// Profile pinned by the input manifest
    #[arg(long, requires = "input_manifest")]
    pub profile: Option<PathBuf>,
    /// Expected snapshot digest for a cached candidate query
    #[arg(long, required_unless_present = "input_manifest")]
    pub snapshot: Option<String>,
    /// Normalized identifier in the declared namespace
    #[arg(long, requires="snapshot", conflicts_with="candidate", required_unless_present_any=["input_manifest","candidate"])]
    pub key: Option<String>,
    /// Exact value of the declared candidate field
    #[arg(long, requires = "snapshot")]
    pub candidate: Option<String>,
    /// Refuse to emit a partial candidate set above this size
    #[arg(long, default_value_t = 100)]
    pub max_fanout: usize,
}

#[derive(Args, Debug, Clone)]
pub struct RegistrySearchEvidenceCli {
    /// Provider that interprets verified candidate sets offline
    #[arg(long, default_value = "openfigi-search")]
    pub source: String,

    /// Filing observations in Canon session JSONL format
    #[arg(long)]
    pub observations: PathBuf,

    /// YAML matching profile for the selected source
    #[arg(long)]
    pub profile: PathBuf,

    /// OpenFIGI search cache directory or a pinned offline provider index
    #[arg(long)]
    pub cache: Option<PathBuf>,

    /// Local provider input manifest for frozen or an offline identity provider
    #[arg(long)]
    pub input_manifest: Option<PathBuf>,

    /// Capture options for OpenFIGI or snapshot=DIGEST for a pinned index
    #[arg(long, value_name = "KEY=VALUE")]
    pub provider_config: Vec<String>,

    /// Emit a match report, provider observation JSONL, or evidence JSONL
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistrySearchEvidenceEmit,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum RegistrySearchEvidenceEmit {
    Json,
    Observations,
    Evidence,
}

#[derive(Debug, Clone, ValueEnum, Default)]
pub enum RegistryLintProfile {
    /// Infer strategy, org, or standard registry linting from sidecars
    #[default]
    Auto,
    /// Standard exact-match mapping registry
    Standard,
    /// Organization identity registry with aliases and sidecars
    Org,
    /// Frozen-script strategy registry
    Strategy,
}

#[derive(Args, Debug, Clone)]
pub struct RegistryLintCli {
    /// Registry directory to lint
    pub registry: PathBuf,

    /// Registry profile to lint
    #[arg(long, value_enum, default_value = "auto")]
    pub profile: RegistryLintProfile,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryEmitMode,

    /// Shorthand for `--emit json`; refused when combined with `--emit`
    #[arg(long, conflicts_with = "emit")]
    pub json: bool,
}

#[derive(Args, Debug, Clone)]
pub struct StrategyProfileCli {
    /// CSV, TSV, JSONL, or NDJSON input to profile (use '-' for JSONL stdin)
    pub input: PathBuf,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryEmitMode,

    /// Refuse if input exceeds N data rows
    #[arg(long)]
    pub max_rows: Option<usize>,

    /// Refuse if input exceeds N bytes
    #[arg(long)]
    pub max_bytes: Option<u64>,
}

#[derive(Args, Debug, Clone)]
pub struct StrategyAuditCli {
    /// Schema/profile JSON file describing the input shape
    #[arg(long)]
    pub schema: PathBuf,

    /// Frozen script executable to audit
    #[arg(long)]
    pub script: PathBuf,

    /// Deterministic fixture suite directory
    #[arg(long)]
    pub suite: PathBuf,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryEmitMode,
}

#[derive(Args, Debug, Clone)]
#[command(group(
    ArgGroup::new("skill_identity")
        .required(true)
        .multiple(false)
        .args(["skill", "skill_hash"])
))]
#[command(group(
    ArgGroup::new("strategy_key")
        .required(true)
        .multiple(false)
        .args(["schema", "task"])
))]
pub struct StrategyResolveCli {
    /// Strategy registry directory
    #[arg(long)]
    pub registry: PathBuf,

    /// Schema/profile JSON file describing the input shape
    #[arg(long)]
    pub schema: Option<PathBuf>,

    /// Exact task/intent key to resolve
    #[arg(long)]
    pub task: Option<String>,

    /// Skill file whose bytes define the authoring context
    #[arg(long)]
    pub skill: Option<PathBuf>,

    /// Precomputed BLAKE3 skill hash
    #[arg(long = "skill-hash")]
    pub skill_hash: Option<String>,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryEmitMode,
}

#[derive(Args, Debug, Clone)]
#[command(group(
    ArgGroup::new("skill_identity")
        .required(true)
        .multiple(false)
        .args(["skill", "skill_hash"])
))]
#[command(group(
    ArgGroup::new("strategy_key")
        .required(true)
        .multiple(false)
        .args(["schema", "task"])
))]
pub struct StrategyRegisterCli {
    /// Strategy registry directory
    #[arg(long)]
    pub registry: PathBuf,

    /// Schema/profile JSON file describing the input shape
    #[arg(long)]
    pub schema: Option<PathBuf>,

    /// Exact task/intent key to register
    #[arg(long)]
    pub task: Option<String>,

    /// Skill file whose bytes define the authoring context
    #[arg(long)]
    pub skill: Option<PathBuf>,

    /// Precomputed BLAKE3 skill hash
    #[arg(long = "skill-hash")]
    pub skill_hash: Option<String>,

    /// Frozen script file that passed verify, assess, and airlock
    #[arg(long)]
    pub script: PathBuf,

    /// Stable script identifier to store in the registry
    #[arg(long = "script-id")]
    pub script_id: String,

    /// Script language/runtime label
    #[arg(long)]
    pub language: String,

    /// Attestation grade to record
    #[arg(long, value_enum, default_value = "proof-attested")]
    pub grade: StrategyGradeArg,

    /// Operator identity for operator-attested entries and lifecycle receipts
    #[arg(long)]
    pub operator: Option<String>,

    /// Single-line operator reason for operator-attested entries and lifecycle receipts
    #[arg(long)]
    pub reason: Option<String>,

    /// Explicit RFC3339 timestamp for deterministic tests and reproducible receipts
    #[arg(long = "attested-at")]
    pub attested_at: Option<String>,

    /// Verify artifact proving the script passed verification
    #[arg(long)]
    pub verify: Option<PathBuf>,

    /// Assess artifact proving the script should proceed
    #[arg(long)]
    pub assess: Option<PathBuf>,

    /// Airlock artifact proving the script cleared airlock
    #[arg(long)]
    pub airlock: Option<PathBuf>,

    /// Explicit next registry version
    #[arg(long = "next-version")]
    pub next_version: String,

    /// Rule identifier for this registration
    #[arg(long = "rule-id")]
    pub rule_id: Option<String>,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryEmitMode,

    /// Suppress witness ledger append for this registry mutation
    #[arg(long)]
    pub no_witness: bool,
}

#[derive(Args, Debug, Clone)]
#[command(group(
    ArgGroup::new("skill_identity")
        .required(true)
        .multiple(false)
        .args(["skill", "skill_hash"])
))]
#[command(group(
    ArgGroup::new("strategy_key")
        .required(true)
        .multiple(false)
        .args(["schema", "task"])
))]
pub struct StrategyUpdateCli {
    /// Strategy registry directory
    #[arg(long)]
    pub registry: PathBuf,
    /// Schema/profile JSON file describing the input shape
    #[arg(long)]
    pub schema: Option<PathBuf>,
    /// Exact task/intent key to update
    #[arg(long)]
    pub task: Option<String>,
    /// Skill file whose bytes define the authoring context
    #[arg(long)]
    pub skill: Option<PathBuf>,
    /// Precomputed BLAKE3 skill hash
    #[arg(long = "skill-hash")]
    pub skill_hash: Option<String>,
    /// Replacement frozen script file
    #[arg(long)]
    pub script: PathBuf,
    /// Stable script identifier to store in the registry
    #[arg(long = "script-id")]
    pub script_id: String,
    /// Script language/runtime label
    #[arg(long)]
    pub language: String,
    /// Operator identity for the update attestation
    #[arg(long)]
    pub operator: Option<String>,
    /// Single-line update reason
    #[arg(long)]
    pub reason: Option<String>,
    /// Explicit RFC3339 timestamp for deterministic tests
    #[arg(long = "attested-at")]
    pub attested_at: Option<String>,
    /// Verify artifact for updating proof-attested entries
    #[arg(long)]
    pub verify: Option<PathBuf>,
    /// Assess artifact for updating proof-attested entries
    #[arg(long)]
    pub assess: Option<PathBuf>,
    /// Airlock artifact for updating proof-attested entries
    #[arg(long)]
    pub airlock: Option<PathBuf>,
    /// Explicit next registry version
    #[arg(long = "next-version")]
    pub next_version: String,
    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryEmitMode,
    /// Suppress witness ledger append for this registry mutation
    #[arg(long)]
    pub no_witness: bool,
}

#[derive(Args, Debug, Clone)]
#[command(group(
    ArgGroup::new("skill_identity")
        .required(true)
        .multiple(false)
        .args(["skill", "skill_hash"])
))]
#[command(group(
    ArgGroup::new("strategy_key")
        .required(true)
        .multiple(false)
        .args(["schema", "task"])
))]
pub struct StrategyDeprecateCli {
    #[arg(long)]
    pub registry: PathBuf,
    #[arg(long)]
    pub schema: Option<PathBuf>,
    #[arg(long)]
    pub task: Option<String>,
    #[arg(long)]
    pub skill: Option<PathBuf>,
    #[arg(long = "skill-hash")]
    pub skill_hash: Option<String>,
    #[arg(long)]
    pub operator: String,
    #[arg(long)]
    pub reason: String,
    #[arg(long = "attested-at")]
    pub attested_at: Option<String>,
    #[arg(long = "next-version")]
    pub next_version: String,
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryEmitMode,
    #[arg(long)]
    pub no_witness: bool,
}

#[derive(Args, Debug, Clone)]
#[command(group(
    ArgGroup::new("skill_identity")
        .required(true)
        .multiple(false)
        .args(["skill", "skill_hash"])
))]
#[command(group(
    ArgGroup::new("strategy_key")
        .required(true)
        .multiple(false)
        .args(["schema", "task"])
))]
pub struct StrategyPromoteCli {
    #[arg(long)]
    pub registry: PathBuf,
    #[arg(long)]
    pub schema: Option<PathBuf>,
    #[arg(long)]
    pub task: Option<String>,
    #[arg(long)]
    pub skill: Option<PathBuf>,
    #[arg(long = "skill-hash")]
    pub skill_hash: Option<String>,
    #[arg(long)]
    pub verify: PathBuf,
    #[arg(long)]
    pub assess: PathBuf,
    #[arg(long)]
    pub airlock: PathBuf,
    #[arg(long = "next-version")]
    pub next_version: String,
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryEmitMode,
    #[arg(long)]
    pub no_witness: bool,
}

#[derive(Args, Debug, Clone)]
pub struct StrategyListCli {
    #[arg(long)]
    pub registry: PathBuf,
    #[arg(long = "key-type", value_enum)]
    pub key_type: Option<StrategyKeyTypeArg>,
    #[arg(long, value_enum)]
    pub grade: Option<StrategyGradeArg>,
    #[arg(long, value_enum)]
    pub status: Option<StrategyStatusArg>,
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryEmitMode,
}

#[derive(Args, Debug, Clone)]
#[command(group(
    ArgGroup::new("skill_identity")
        .required(true)
        .multiple(false)
        .args(["skill", "skill_hash"])
))]
#[command(group(
    ArgGroup::new("strategy_key")
        .required(true)
        .multiple(false)
        .args(["schema", "task"])
))]
pub struct StrategyExplainCli {
    #[arg(long)]
    pub registry: PathBuf,
    #[arg(long)]
    pub schema: Option<PathBuf>,
    #[arg(long)]
    pub task: Option<String>,
    #[arg(long)]
    pub skill: Option<PathBuf>,
    #[arg(long = "skill-hash")]
    pub skill_hash: Option<String>,
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct StrategyDiffCli {
    /// Older strategy registry directory
    #[arg(long)]
    pub old: PathBuf,

    /// Newer strategy registry directory
    #[arg(long)]
    pub new: PathBuf,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct EntityRunCli {
    /// Input CSV or JSONL rows
    pub rows: PathBuf,

    /// Entity profile id or YAML path for artifact-backed runs
    #[arg(long)]
    pub profile: Option<String>,

    /// Strategy YAML file
    #[arg(long)]
    pub strategy: PathBuf,

    /// Entity registry directory
    #[arg(long)]
    pub registry: PathBuf,

    /// Work directory for artifact-backed runs
    #[arg(long = "work-dir")]
    pub work_dir: Option<PathBuf>,

    /// Entity index cache mode
    #[arg(long = "cache-mode", value_enum, default_value = "enabled")]
    pub cache_mode: EntityCacheModeArg,

    /// Frozen evaluation suite directory
    #[arg(long)]
    pub suite: Option<PathBuf>,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: EntityEmitMode,

    /// Suppress witness ledger append
    #[arg(long)]
    pub no_witness: bool,
}

#[derive(Args, Debug, Clone)]
pub struct EntityPrepareCli {
    /// Input CSV or JSONL rows
    pub rows: PathBuf,

    /// Entity profile id or YAML path
    #[arg(long)]
    pub profile: String,

    /// Entity registry directory
    #[arg(long)]
    pub registry: PathBuf,

    /// Work directory for prepare artifacts
    #[arg(long = "work-dir")]
    pub work_dir: PathBuf,
}

#[derive(Args, Debug, Clone)]
pub struct EntityIndexBuildCli {
    /// Input CSV or JSONL rows
    pub rows: PathBuf,

    /// Entity profile id or YAML path
    #[arg(long)]
    pub profile: Option<String>,

    /// Strategy YAML file
    #[arg(long)]
    pub strategy: PathBuf,

    /// Entity registry directory
    #[arg(long)]
    pub registry: PathBuf,

    /// Work directory for artifact-backed stages
    #[arg(long = "work-dir")]
    pub work_dir: Option<PathBuf>,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: EntityEmitMode,
}

#[derive(Args, Debug, Clone)]
#[command(args_conflicts_with_subcommands = true, subcommand_negates_reqs = true)]
pub struct EntityBlockCli {
    #[command(subcommand)]
    pub command: Option<EntityBlockSubcommand>,

    /// Input CSV or JSONL rows
    pub rows: Option<PathBuf>,

    /// Entity profile id or YAML path for artifact-backed dispatch
    #[arg(long)]
    pub profile: Option<String>,

    /// Strategy YAML file
    #[arg(long)]
    pub strategy: Option<PathBuf>,

    /// Entity registry directory
    #[arg(long)]
    pub registry: Option<PathBuf>,

    /// Work directory for artifact-backed stages
    #[arg(long = "work-dir")]
    pub work_dir: Option<PathBuf>,

    /// Output mode
    #[arg(long, value_enum, default_value = "jsonl")]
    pub emit: EntityStreamEmitMode,
}

#[derive(Subcommand, Debug, Clone)]
pub enum EntityBlockSubcommand {
    /// Estimate block candidate cardinality and skew without running the stage
    Preflight(EntityBlockPreflightCli),
}

#[derive(Args, Debug, Clone)]
pub struct EntityBlockPreflightCli {
    /// Input CSV or JSONL rows
    pub rows: PathBuf,

    /// Entity profile id or YAML path
    #[arg(long)]
    pub profile: String,

    /// Strategy YAML file
    #[arg(long)]
    pub strategy: PathBuf,

    /// Deterministic hash-mod sample percentage
    #[arg(long = "sample-pct", default_value_t = 100)]
    pub sample_pct: u8,

    /// Optional existing work directory for one preflight artifact
    #[arg(long = "work-dir")]
    pub work_dir: Option<PathBuf>,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: EntityEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct EntityCandidateRecallCli {
    /// Public quality manifest containing sealed must-link labels keyed by observation IDs
    #[arg(long)]
    pub manifest: PathBuf,

    /// JSON array or native JSONL of block candidate records
    #[arg(long)]
    pub candidates: PathBuf,

    /// JSON block candidate generation diagnostics
    #[arg(long)]
    pub diagnostics: PathBuf,

    /// Compact exact buckets emitted alongside candidates
    #[arg(long = "exact-bucket-count")]
    pub exact_bucket_count: u64,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: EntityEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct EntityCalibrateSweepCli {
    /// Entity result, evidence, or calibration-pair artifact to score
    pub result: PathBuf,

    /// Gold JSONL labels for calibration pairs
    #[arg(long)]
    pub gold: PathBuf,

    /// Strategy YAML file used as the read-only source of current thresholds
    #[arg(long)]
    pub strategy: PathBuf,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: EntityEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct EntityCalibrateEmCli {
    /// Entity evidence JSON or JSONL artifact to aggregate before EM
    pub evidence: PathBuf,

    /// Strategy YAML file used as the read-only source of support operator IDs
    #[arg(long)]
    pub strategy: PathBuf,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: EntityEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct EntityEvidenceCli {
    /// Input CSV or JSONL rows
    pub rows: PathBuf,

    /// Entity profile id or YAML path for artifact-backed dispatch
    #[arg(long)]
    pub profile: Option<String>,

    /// Strategy YAML file
    #[arg(long)]
    pub strategy: PathBuf,

    /// Candidate block artifact
    #[arg(long)]
    pub candidates: PathBuf,

    /// Entity registry directory
    #[arg(long)]
    pub registry: PathBuf,

    /// Work directory for artifact-backed stages
    #[arg(long = "work-dir")]
    pub work_dir: Option<PathBuf>,

    /// Output mode
    #[arg(long, value_enum, default_value = "jsonl")]
    pub emit: EntityStreamEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct EntitySolveCli {
    /// Input CSV or JSONL rows
    pub rows: PathBuf,

    /// Entity profile id or YAML path for artifact-backed dispatch
    #[arg(long)]
    pub profile: Option<String>,

    /// Strategy YAML file
    #[arg(long)]
    pub strategy: PathBuf,

    /// Evidence artifact
    #[arg(long)]
    pub evidence: PathBuf,

    /// Entity registry directory
    #[arg(long)]
    pub registry: PathBuf,

    /// Work directory for artifact-backed stages
    #[arg(long = "work-dir")]
    pub work_dir: Option<PathBuf>,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: EntityEmitMode,
}

#[cfg(feature = "workbench")]
#[derive(Args, Debug, Clone)]
pub struct EntityLinkCli {
    /// Reference rows
    pub reference: PathBuf,

    /// Target rows
    pub target: PathBuf,

    /// Entity profile id or YAML path; required for successful execution
    #[arg(long)]
    pub profile: Option<String>,

    /// Strategy YAML file
    #[arg(long)]
    pub strategy: PathBuf,

    /// Entity registry directory
    #[arg(long)]
    pub registry: PathBuf,

    /// Gold cross-reference JSONL file for link scoring
    #[arg(long)]
    pub gold: Option<PathBuf>,

    /// Write matched ID pairs back into a new registry mapping file
    #[arg(long = "write-back")]
    pub write_back: bool,

    /// Refuse if a target record has more than N surviving candidates
    #[arg(long)]
    pub max_candidates: Option<usize>,

    /// Refuse if either input exceeds N data rows
    #[arg(long)]
    pub max_rows: Option<usize>,

    /// Refuse if either input exceeds N bytes
    #[arg(long)]
    pub max_bytes: Option<u64>,

    /// Work directory for artifact-backed stages; required for successful execution
    #[arg(long = "work-dir")]
    pub work_dir: Option<PathBuf>,

    /// Entity index cache mode
    #[arg(long = "cache-mode", value_enum, default_value = "enabled")]
    pub cache_mode: EntityCacheModeArg,

    /// Run a frozen audit suite and write audit.json under --work-dir
    #[arg(long)]
    pub suite: Option<PathBuf>,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: EntityEmitMode,

    /// Suppress witness ledger append
    #[arg(long)]
    pub no_witness: bool,
}

#[derive(Args, Debug, Clone)]
pub struct EntityAuditCli {
    /// Entity solve or run artifact
    pub result: PathBuf,

    /// Frozen evaluation suite directory
    #[arg(long)]
    pub suite: PathBuf,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: EntityEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct EntityPromoteCli {
    /// Entity solve or run artifact
    pub result: PathBuf,

    /// Audit artifact
    #[arg(long)]
    pub audit: PathBuf,

    /// Entity registry directory
    #[arg(long)]
    pub registry: PathBuf,

    /// Explicit next registry version
    #[arg(long)]
    pub next_version: String,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: EntityEmitMode,
}

#[derive(Args, Debug, Clone)]
#[command(group(
    ArgGroup::new("apply_resolution_policy")
        .args(["require_full_resolution", "allow_partial_output"])
        .multiple(false)
))]
pub struct EntityApplyCli {
    /// Entity solve or run artifact
    pub result: PathBuf,

    /// Input CSV or JSONL rows to replay
    #[arg(long)]
    pub rows: PathBuf,

    /// Entity registry directory
    #[arg(long)]
    pub registry: PathBuf,

    /// Input column to exact-match against the promoted registry
    #[arg(long)]
    pub column: Option<String>,

    /// Output path for canonicalized rows
    #[arg(long, alias = "output")]
    pub out: Option<PathBuf>,

    /// Work directory for artifact-backed stages
    #[arg(long = "work-dir")]
    pub work_dir: Option<PathBuf>,

    /// Refuse before writing output if any row remains unresolved (default)
    #[arg(long = "require-full-resolution")]
    pub require_full_resolution: bool,

    /// Permit partial replay output; exits 1 when unresolved rows remain
    #[arg(long = "allow-partial-output")]
    pub allow_partial_output: bool,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: EntityEmitMode,
}

#[derive(Subcommand, Debug, Clone)]
pub enum EntityProfileSubcommand {
    /// List built-in entity profile templates
    List(EntityProfileListCli),
    /// Write a built-in entity profile template to disk
    Init(EntityProfileInitCli),
}

#[derive(Args, Debug, Clone)]
pub struct EntityProfileListCli {
    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: RegistryEmitMode,
}

#[derive(Args, Debug, Clone)]
pub struct EntityProfileInitCli {
    /// Built-in profile id
    pub profile: String,

    /// Output YAML path to write
    #[arg(long)]
    pub output: PathBuf,
}

#[derive(Subcommand, Debug, Clone)]
pub enum EntityReviewSubcommand {
    /// Export reviewable entity clusters from a solve/run artifact
    Export(EntityReviewExportCli),
    /// Import adjudicated review decisions into a registry version
    Import(EntityReviewImportCli),
}

#[derive(Args, Debug, Clone)]
pub struct EntityReviewExportCli {
    /// Entity solve or run artifact
    pub result: PathBuf,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: EntityReviewExportEmitMode,

    /// Review artifact contract to emit
    #[arg(long, value_enum, default_value = "queue")]
    pub artifact: EntityReviewExportArtifact,

    /// Which reviewable records to include
    #[arg(long, value_enum, default_value = "all")]
    pub include: EntityReviewInclude,

    /// Presentation grouping for native review artifacts
    #[arg(long = "group-by", value_enum)]
    pub group_by: Option<EntityReviewGroupBy>,
}

#[derive(Args, Debug, Clone)]
pub struct EntityReviewImportCli {
    /// Review JSON or CSV artifact
    pub review: PathBuf,

    /// Entity registry directory for non-session registry imports
    #[arg(long, required_unless_present = "session")]
    pub registry: Option<PathBuf>,

    /// Explicit next registry version
    #[arg(long = "next-version", default_value = "")]
    pub next_version: String,

    /// Session work directory for returning review decisions as evidence
    #[arg(long)]
    pub session: Option<PathBuf>,

    /// Human reviewer name used as the evidence asserter in session mode
    #[arg(long)]
    pub reviewer: Option<String>,

    /// Audit artifact required for alias/anchor promotion decisions
    #[arg(long)]
    pub audit: Option<PathBuf>,

    /// Source canon_entity_native_review.v0 artifact for native decision import
    #[arg(long = "source-review")]
    pub source_review: Option<PathBuf>,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: EntityEmitMode,
}

#[derive(Args, Debug, Clone)]
#[command(group(
    ArgGroup::new("query")
        .required(true)
        .multiple(false)
        .args(["row", "surface_id", "canon_id", "escrow_id"])
))]
pub struct EntityExplainCli {
    /// Entity solve or run artifact
    pub result: PathBuf,

    /// Explain a source row by source_row_id
    #[arg(long)]
    pub row: Option<String>,

    /// Explain a prepared surface by surface_id
    #[arg(long = "surface-id")]
    pub surface_id: Option<String>,

    /// Explain a resolved entity by canonical ID
    #[arg(long)]
    pub canon_id: Option<String>,

    /// Explain an escrow entity by escrow ID
    #[arg(long)]
    pub escrow_id: Option<String>,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: EntityEmitMode,
}

const ROOT_AFTER_HELP: &str = "\
Start here:
  canon <INPUT> --registry <DIR> --column <COLUMN>   exact lookup of one column
  canon registry --help                              build and maintain a registry
  canon session --help                               resolve names and places with evidence
  canon robot-docs guide                             agent guide

Other command groups (geo, entity, strategy, inbox, package, project, temporal)
still run when called and print their own --help. They are not listed here or in
canon --describe.";

#[derive(Parser, Debug)]
#[command(name = "canon")]
#[command(version = env!("CARGO_PKG_VERSION"))]
#[command(about = "Resolve messy identifiers to canonical IDs using versioned registries")]
#[command(after_help = ROOT_AFTER_HELP)]
#[command(disable_version_flag = true)]
#[command(subcommand_negates_reqs = true)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<CanonCommand>,

    /// Input CSV, JSONL, Parquet or XLSX file (use '-' for stdin with JSONL)
    pub input: Option<PathBuf>,

    /// Registry directory (versioned)
    #[arg(long, required_unless_present_any = ["version", "describe", "schema", "robot_triage"])]
    pub registry: Option<PathBuf>,

    /// Column containing IDs to resolve
    #[arg(long, required_unless_present_any = ["version", "describe", "schema", "robot_triage"])]
    pub column: Option<String>,

    /// Worksheet of a .xlsx input, by exact name or 0-based index
    #[arg(long)]
    pub sheet: Option<String>,

    /// Exact lookup scope binding, repeatable: DIMENSION=VALUE
    #[arg(long = "scope")]
    pub scope: Vec<String>,

    /// Output mode
    #[arg(long, value_enum, default_value = "json")]
    pub emit: EmitMode,

    /// Shorthand for `--emit json`; refused when combined with `--emit`
    #[arg(long, conflicts_with = "emit")]
    pub json: bool,

    /// Name of appended canonical column (CSV mode only)
    #[arg(long)]
    pub canon_column: Option<String>,

    /// Write JSON mapping artifact to file (CSV mode only)
    #[arg(long)]
    pub map_out: Option<PathBuf>,

    /// Record unresolved lookup values as canon.unresolved.inbox.v1 items in this file (merged if it exists)
    #[arg(long = "inbox-out")]
    pub inbox_out: Option<PathBuf>,

    /// Project reference stored on inbox occurrences (required with --inbox-out)
    #[arg(long = "inbox-project", requires = "inbox_out")]
    pub inbox_project: Option<String>,

    /// Run reference stored on inbox occurrences (required with --inbox-out)
    #[arg(long = "inbox-run", requires = "inbox_out")]
    pub inbox_run: Option<String>,

    /// RFC 3339 timestamp stored on inbox occurrences; canon reads no clock (required with --inbox-out)
    #[arg(long = "inbox-seen-at", requires = "inbox_out")]
    pub inbox_seen_at: Option<String>,

    /// Attach an external reference to the input file and column to each inbox item (never the value itself)
    #[arg(long = "inbox-raw-ref", requires = "inbox_out")]
    pub inbox_raw_ref: bool,

    /// Refuse if input exceeds N data rows
    #[arg(long)]
    pub max_rows: Option<usize>,

    /// Refuse if input exceeds N bytes
    #[arg(long)]
    pub max_bytes: Option<u64>,

    /// Suppress witness ledger append
    #[arg(long)]
    pub no_witness: bool,

    /// Show entity names and identifiers in JSON output (default: redacted for zero-retention safety)
    #[arg(long)]
    pub explicit: bool,

    /// With --explicit JSON output, emit UTF-8 values without the u8: prefix and include encoding metadata
    #[arg(long = "plain-json-values", requires = "explicit")]
    pub plain_json_values: bool,

    /// Print version and exit
    #[arg(long)]
    pub version: bool,

    /// Emit operator.json to stdout and exit
    #[arg(long)]
    pub describe: bool,

    /// Print JSON Schema for mapping artifact and exit
    #[arg(long)]
    pub schema: bool,

    /// Deprecated alias of `doctor triage --json`: emit the triage report and exit
    #[arg(long = "robot-triage")]
    pub robot_triage: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    fn registry_command(cli: Cli) -> Option<RegistryCommand> {
        let command = cli.command;
        assert!(
            matches!(&command, Some(CanonCommand::Registry(_))),
            "expected registry command"
        );
        match command {
            Some(CanonCommand::Registry(command)) => Some(command),
            _ => None,
        }
    }

    fn strategy_command(cli: Cli) -> Option<StrategyCommand> {
        let command = cli.command;
        assert!(
            matches!(&command, Some(CanonCommand::Strategy(_))),
            "expected strategy command"
        );
        match command {
            Some(CanonCommand::Strategy(command)) => Some(command),
            _ => None,
        }
    }

    fn entity_command(cli: Cli) -> Option<EntityCommand> {
        let command = cli.command;
        assert!(
            matches!(&command, Some(CanonCommand::Entity(_))),
            "expected entity command"
        );
        match command {
            Some(CanonCommand::Entity(command)) => Some(command),
            _ => None,
        }
    }

    #[test]
    fn test_emit_mode_default() {
        assert!(matches!(EmitMode::default(), EmitMode::Json));
    }

    #[test]
    fn test_entity_emit_mode_defaults() {
        assert!(matches!(EntityEmitMode::default(), EntityEmitMode::Json));
        assert!(matches!(
            EntityStreamEmitMode::default(),
            EntityStreamEmitMode::Jsonl
        ));
    }

    #[test]
    fn test_cli_info_commands() {
        // Test version flag
        let args = ["canon", "--version"];
        let cli = Cli::try_parse_from(args).unwrap();
        assert!(cli.version);

        // Test describe flag
        let args = ["canon", "--describe"];
        let cli = Cli::try_parse_from(args).unwrap();
        assert!(cli.describe);

        // Test schema flag
        let args = ["canon", "--schema"];
        let cli = Cli::try_parse_from(args).unwrap();
        assert!(cli.schema);
    }

    #[test]
    fn test_cli_basic_parsing() {
        let args = [
            "canon",
            "input.csv",
            "--registry",
            "registries/test",
            "--column",
            "id",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        assert_eq!(cli.input, Some(PathBuf::from("input.csv")));
        assert_eq!(cli.registry, Some(PathBuf::from("registries/test")));
        assert_eq!(cli.column, Some("id".to_string()));
        assert!(cli.scope.is_empty());
        assert!(matches!(cli.emit, EmitMode::Json));
        assert!(!cli.plain_json_values);
    }

    #[test]
    fn test_cli_scoped_lookup_parsing() {
        let args = [
            "canon",
            "input.csv",
            "--registry",
            "registries/test",
            "--column",
            "asset_number",
            "--scope",
            "deal=CIK1690255",
            "--scope",
            "source_system=sec_abs_ee",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        assert_eq!(
            cli.scope,
            vec![
                "deal=CIK1690255".to_string(),
                "source_system=sec_abs_ee".to_string()
            ]
        );
    }

    #[test]
    fn test_cli_plain_json_values_parsing() {
        let args = [
            "canon",
            "input.csv",
            "--registry",
            "registries/test",
            "--column",
            "id",
            "--explicit",
            "--plain-json-values",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        assert!(cli.explicit);
        assert!(cli.plain_json_values);
    }

    #[test]
    fn test_cli_top_level_robot_triage_needs_no_lookup_args() {
        let cli = Cli::try_parse_from(["canon", "--robot-triage"]).unwrap();
        assert!(cli.robot_triage);
        assert!(cli.command.is_none());
        assert!(cli.registry.is_none() && cli.column.is_none());

        // Without the flag a lookup still requires --registry and --column.
        assert!(Cli::try_parse_from(["canon", "tape.csv"]).is_err());
    }

    #[test]
    fn test_cli_top_level_capabilities_and_robot_docs_parsing() {
        let cli = Cli::try_parse_from(["canon", "capabilities", "--json"]).unwrap();
        assert!(matches!(
            cli.command,
            Some(CanonCommand::Capabilities(CapabilitiesArgs {
                json: true,
                all: false
            }))
        ));

        let cli = Cli::try_parse_from(["canon", "robot-docs", "guide"]).unwrap();
        assert!(matches!(
            cli.command,
            Some(CanonCommand::RobotDocs(RobotDocsCli {
                command: RobotDocsSubcommand::Guide
            }))
        ));

        // robot-docs has no default leaf: `guide` must be named.
        assert!(Cli::try_parse_from(["canon", "robot-docs"]).is_err());
    }

    #[test]
    fn test_cli_doctor_parsing() {
        let args = ["canon", "doctor", "capabilities", "--json"];
        let cli = Cli::try_parse_from(args).unwrap();

        let command = cli.command;
        assert!(matches!(&command, Some(CanonCommand::Doctor(_))));
        if let Some(CanonCommand::Doctor(doctor)) = command {
            assert!(!doctor.robot_triage);
            assert!(!doctor.json);
            assert!(matches!(
                doctor.command,
                Some(DoctorCommand::Capabilities(DoctorJsonArgs { json: true }))
            ));
        }

        let args = ["canon", "doctor", "--robot-triage"];
        let cli = Cli::try_parse_from(args).unwrap();
        let command = cli.command;
        assert!(matches!(&command, Some(CanonCommand::Doctor(_))));
        if let Some(CanonCommand::Doctor(doctor)) = command {
            assert!(doctor.robot_triage);
            assert!(doctor.command.is_none());
        }
    }

    #[test]
    fn test_cli_doctor_family_spellings_parse() {
        // Canonical spine-rules family forms.
        let cli = Cli::try_parse_from(["canon", "doctor", "--json"]).unwrap();
        let command = cli.command;
        assert!(matches!(&command, Some(CanonCommand::Doctor(_))));
        if let Some(CanonCommand::Doctor(doctor)) = command {
            assert!(doctor.json && doctor.command.is_none() && !doctor.robot_triage);
        }

        let cli = Cli::try_parse_from(["canon", "doctor", "triage", "--json"]).unwrap();
        let command = cli.command;
        assert!(matches!(&command, Some(CanonCommand::Doctor(_))));
        if let Some(CanonCommand::Doctor(doctor)) = command {
            assert!(matches!(
                doctor.command,
                Some(DoctorCommand::Triage(DoctorJsonArgs { json: true }))
            ));
        }

        // Deprecated aliases keep parsing.
        let cli = Cli::try_parse_from(["canon", "doctor", "health", "--json"]).unwrap();
        let command = cli.command;
        assert!(matches!(&command, Some(CanonCommand::Doctor(_))));
        if let Some(CanonCommand::Doctor(doctor)) = command {
            assert!(matches!(
                doctor.command,
                Some(DoctorCommand::Health(DoctorJsonArgs { json: true }))
            ));
        }
    }

    #[test]
    fn test_cli_lookup_json_alias_conflicts_with_emit() {
        let lookup = ["canon", "in.csv", "--registry", "r", "--column", "c"];

        // Alone, `--json` is accepted and leaves the (already JSON) default emit.
        let cli = Cli::try_parse_from(lookup.iter().copied().chain(["--json"])).unwrap();
        assert!(cli.json);
        assert!(matches!(cli.emit, EmitMode::Json));

        // Without it nothing changes.
        let cli = Cli::try_parse_from(lookup).unwrap();
        assert!(!cli.json);

        // Combined with any explicit `--emit` it is refused, naming both flags.
        for emit in ["json", "csv"] {
            let error =
                Cli::try_parse_from(lookup.iter().copied().chain(["--json", "--emit", emit]))
                    .unwrap_err();
            assert_eq!(error.kind(), clap::error::ErrorKind::ArgumentConflict);
            let message = error.to_string();
            assert!(
                message.contains("--json") && message.contains("--emit"),
                "conflict message must name both flags: {message}"
            );
        }
    }

    /// Minimal valid argv for every `canon registry` leaf, after `canon registry`.
    const REGISTRY_LEAVES: [&[&str]; 18] = [
        &["check-id", "ID", "--registry", "r"],
        &["identity", "--registry", "r"],
        &["next-id", "PPL", "--registry", "r"],
        &[
            "add-entry",
            "--registry",
            "r",
            "--alias-file",
            "a.json",
            "--canonical-id",
            "C-1",
            "--input",
            "x",
            "--rule-id",
            "R",
        ],
        &["add-entries", "--registry", "r", "--from", "f.jsonl"],
        &["mint", "--registry", "r", "--canonical-type", "T"],
        &[
            "correct",
            "--registry",
            "r",
            "--from",
            "c.jsonl",
            "--bump",
            "patch",
        ],
        &[
            "mint-batch",
            "--registry",
            "r",
            "--canonical-type",
            "T",
            "--from",
            "f.jsonl",
        ],
        &["default-id-scheme", "--registry", "r", "--prefix", "PPL"],
        &[
            "scope-policy",
            "--registry",
            "r",
            "--optional-dimension",
            "role",
        ],
        &[
            "build",
            "--source",
            "s",
            "--seed",
            "s.csv",
            "--seed-column",
            "c",
            "--output",
            "o",
            "--version",
            "1",
        ],
        &[
            "init",
            "--registry",
            "r",
            "--registry-id",
            "id",
            "--prefix",
            "PPL",
        ],
        &["export", "--format", "dbt-seed", "--registry", "r"],
        &["providers"],
        &["provider-schema", "openfigi"],
        &["diff", "--old", "a", "--new", "b"],
        &["audit", "seed.csv", "--registry", "r", "--column", "c"],
        &["lint", "dir"],
    ];

    fn registry_leaf_argv<'a>(leaf: &[&'a str], extra: &[&'a str]) -> Vec<&'a str> {
        ["canon", "registry"]
            .into_iter()
            .chain(leaf.iter().copied())
            .chain(extra.iter().copied())
            .collect()
    }

    #[test]
    fn test_cli_registry_leaves_accept_json_alias() {
        for leaf in REGISTRY_LEAVES {
            let name = leaf[0];
            let plain = Cli::try_parse_from(registry_leaf_argv(leaf, &[]));
            assert!(
                plain.is_ok(),
                "registry {name} base argv: {:?}",
                plain.err()
            );
            let aliased = Cli::try_parse_from(registry_leaf_argv(leaf, &["--json"]));
            assert!(
                aliased.is_ok(),
                "registry {name} --json must parse: {:?}",
                aliased.err()
            );
        }
    }

    #[test]
    fn test_cli_registry_leaves_refuse_json_with_emit() {
        for leaf in REGISTRY_LEAVES {
            let name = leaf[0];
            if name == "build" {
                // build has no --emit: its output is always JSON.
                continue;
            }
            // Which of these `--emit` values a leaf takes depends on its enum
            // (json|summary or json|plain), so ask the parser instead of listing them.
            let mut refused = 0;
            for emit in ["json", "plain", "summary"] {
                if Cli::try_parse_from(registry_leaf_argv(leaf, &["--emit", emit])).is_err() {
                    continue;
                }
                let error =
                    Cli::try_parse_from(registry_leaf_argv(leaf, &["--json", "--emit", emit]))
                        .unwrap_err();
                assert_eq!(
                    error.kind(),
                    clap::error::ErrorKind::ArgumentConflict,
                    "registry {name} --json --emit {emit}: {error}"
                );
                let message = error.to_string();
                assert!(
                    message.contains("--json") && message.contains("--emit"),
                    "conflict message must name both flags: {message}"
                );
                refused += 1;
            }
            assert_eq!(refused, 2, "registry {name} takes two --emit values");
        }
    }

    #[test]
    fn test_cli_registry_next_id_json_alias_selects_json_output() {
        let next_id = |extra: &[&str]| {
            let cli = Cli::try_parse_from(registry_leaf_argv(
                &["next-id", "PPL", "--registry", "r"],
                extra,
            ))
            .unwrap();
            match registry_command(cli).map(|command| command.command) {
                Some(RegistrySubcommand::NextId(next_id)) => Some(next_id),
                _ => None,
            }
        };

        // Plain stays the default; `--json` is the only way to flip it besides `--emit json`.
        let default = next_id(&[]).unwrap();
        assert!(matches!(default.emit, RegistryPlainJsonEmitMode::Plain));
        assert!(!default.json);
        let aliased = next_id(&["--json"]).unwrap();
        assert!(matches!(aliased.emit, RegistryPlainJsonEmitMode::Json));
        assert!(aliased.json);
        let explicit = next_id(&["--emit", "json"]).unwrap();
        assert!(matches!(explicit.emit, RegistryPlainJsonEmitMode::Json));
        assert!(!explicit.json);
    }

    #[test]
    fn test_cli_registry_diff_parsing() {
        let args = [
            "canon",
            "registry",
            "diff",
            "--old",
            "registries/test-v1",
            "--new",
            "registries/test-v2",
            "--emit",
            "summary",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        let Some(command) = registry_command(cli) else {
            return;
        };
        let subcommand = command.command;
        assert!(matches!(&subcommand, RegistrySubcommand::Diff(_)));
        if let RegistrySubcommand::Diff(diff) = subcommand {
            assert_eq!(diff.old, PathBuf::from("registries/test-v1"));
            assert_eq!(diff.new, PathBuf::from("registries/test-v2"));
            assert!(matches!(diff.emit, RegistryEmitMode::Summary));
        }
    }

    #[test]
    fn test_cli_registry_next_id_parsing() {
        let args = [
            "canon",
            "registry",
            "next-id",
            "PPL",
            "--registry",
            "registries/people",
            "--zero-pad",
            "5",
            "--emit",
            "json",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        let Some(command) = registry_command(cli) else {
            return;
        };
        let subcommand = command.command;
        assert!(matches!(&subcommand, RegistrySubcommand::NextId(_)));
        if let RegistrySubcommand::NextId(next_id) = subcommand {
            assert_eq!(next_id.prefix.as_deref(), Some("PPL"));
            assert_eq!(next_id.registry, PathBuf::from("registries/people"));
            assert_eq!(next_id.zero_pad, Some(5));
            assert!(matches!(next_id.emit, RegistryPlainJsonEmitMode::Json));
        }
    }

    #[test]
    fn test_cli_registry_add_entry_parsing() {
        let args = [
            "canon",
            "registry",
            "add-entry",
            "--registry",
            "registries/people",
            "--alias-file",
            "aliases.json",
            "--canonical-id",
            "PPL-001",
            "--input",
            "Jane Doe",
            "--rule-id",
            "MANUAL",
            "--canonical-type",
            "person",
            "--scope",
            "deal=CIK1690255",
            "--bump",
            "minor",
            "--emit",
            "plain",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        let Some(command) = registry_command(cli) else {
            return;
        };
        let subcommand = command.command;
        assert!(matches!(&subcommand, RegistrySubcommand::AddEntry(_)));
        if let RegistrySubcommand::AddEntry(add_entry) = subcommand {
            assert_eq!(add_entry.registry, PathBuf::from("registries/people"));
            assert_eq!(add_entry.alias_file, "aliases.json");
            assert_eq!(add_entry.canonical_id, "PPL-001");
            assert_eq!(add_entry.input, "Jane Doe");
            assert_eq!(add_entry.rule_id, "MANUAL");
            assert_eq!(add_entry.canonical_type.as_deref(), Some("person"));
            assert_eq!(add_entry.scope, vec!["deal=CIK1690255".to_string()]);
            assert_eq!(add_entry.bump, Some(RegistryVersionBumpMode::Minor));
            assert!(add_entry.next_version.is_none());
            assert!(!add_entry.no_lint);
            assert!(matches!(add_entry.emit, RegistryPlainJsonEmitMode::Plain));
        }
    }

    #[test]
    fn test_cli_registry_mint_parsing() {
        let args = [
            "canon",
            "registry",
            "mint",
            "--registry",
            "registries/people",
            "--prefix",
            "PPL",
            "--canonical-type",
            "person",
            "--with-alias",
            "aliases.json=Jane Doe:MANUAL",
            "--with-alias",
            "aliases.json=J. Doe:ALIAS",
            "--scope",
            "deal=CIK1690255",
            "--bump",
            "minor",
            "--emit",
            "plain",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        let Some(command) = registry_command(cli) else {
            return;
        };
        let subcommand = command.command;
        assert!(matches!(&subcommand, RegistrySubcommand::Mint(_)));
        if let RegistrySubcommand::Mint(mint) = subcommand {
            assert_eq!(mint.registry, PathBuf::from("registries/people"));
            assert_eq!(mint.canonical_id, None);
            assert_eq!(mint.prefix.as_deref(), Some("PPL"));
            assert_eq!(mint.canonical_type, "person");
            assert_eq!(mint.with_alias.len(), 2);
            assert_eq!(mint.scope, vec!["deal=CIK1690255".to_string()]);
            assert_eq!(mint.bump, Some(RegistryVersionBumpMode::Minor));
            assert!(mint.next_version.is_none());
            assert!(!mint.no_lint);
            assert!(matches!(mint.emit, RegistryPlainJsonEmitMode::Plain));
        }
    }

    #[test]
    fn test_cli_registry_default_id_scheme_parsing() {
        let args = [
            "canon",
            "registry",
            "default-id-scheme",
            "--registry",
            "registries/people",
            "--prefix",
            "PPL",
            "--zero-pad",
            "5",
            "--strict",
            "--bump",
            "major",
            "--emit",
            "plain",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        let Some(command) = registry_command(cli) else {
            return;
        };
        let subcommand = command.command;
        assert!(matches!(
            &subcommand,
            RegistrySubcommand::DefaultIdScheme(_)
        ));
        if let RegistrySubcommand::DefaultIdScheme(id_scheme) = subcommand {
            assert_eq!(id_scheme.registry, PathBuf::from("registries/people"));
            assert_eq!(id_scheme.prefix, "PPL");
            assert_eq!(id_scheme.zero_pad, Some(5));
            assert!(id_scheme.strict);
            assert_eq!(id_scheme.bump, Some(RegistryVersionBumpMode::Major));
            assert!(id_scheme.next_version.is_none());
            assert!(matches!(id_scheme.emit, RegistryPlainJsonEmitMode::Plain));
        }
    }

    #[test]
    fn test_cli_registry_audit_parsing() {
        let args = [
            "canon",
            "registry",
            "audit",
            "seeds.csv",
            "--registry",
            "registries/test",
            "--column",
            "cusip",
            "--emit",
            "summary",
            "--max-rows",
            "10",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        let Some(command) = registry_command(cli) else {
            return;
        };
        let subcommand = command.command;
        assert!(matches!(&subcommand, RegistrySubcommand::Audit(_)));
        if let RegistrySubcommand::Audit(audit) = subcommand {
            assert_eq!(audit.seed, PathBuf::from("seeds.csv"));
            assert_eq!(audit.registry, PathBuf::from("registries/test"));
            assert_eq!(audit.column, "cusip");
            assert!(matches!(audit.emit, RegistryEmitMode::Summary));
            assert_eq!(audit.max_rows, Some(10));
        }
    }

    #[test]
    fn test_cli_registry_build_parsing() {
        let args = [
            "canon",
            "registry",
            "build",
            "--source",
            "mock",
            "--seed",
            "seeds.csv",
            "--seed-column",
            "cusip",
            "--output",
            "registries/mock-cusip",
            "--version",
            "2026.03.13",
            "--incremental",
            "--batch-size",
            "25",
            "--rate-limit-ms",
            "100",
            "--provider-config",
            "id_type=ID_CUSIP",
            "--provider-config",
            "base_url=http://127.0.0.1:8080/v3/mapping",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        let Some(command) = registry_command(cli) else {
            return;
        };
        let subcommand = command.command;
        assert!(matches!(&subcommand, RegistrySubcommand::Build(_)));
        if let RegistrySubcommand::Build(build) = subcommand {
            assert_eq!(build.source, "mock");
            assert_eq!(build.seed, PathBuf::from("seeds.csv"));
            assert_eq!(build.seed_column, "cusip");
            assert_eq!(build.output, PathBuf::from("registries/mock-cusip"));
            assert_eq!(build.version, "2026.03.13");
            assert!(build.incremental);
            assert_eq!(build.batch_size, Some(25));
            assert_eq!(build.rate_limit_ms, Some(100));
            assert_eq!(
                build.provider_config,
                vec![
                    "id_type=ID_CUSIP".to_string(),
                    "base_url=http://127.0.0.1:8080/v3/mapping".to_string(),
                ]
            );
        }
    }

    #[test]
    fn test_cli_registry_lint_parsing() {
        let args = [
            "canon",
            "registry",
            "lint",
            "registries/org",
            "--profile",
            "org",
            "--emit",
            "summary",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        let Some(command) = registry_command(cli) else {
            return;
        };
        let subcommand = command.command;
        assert!(matches!(&subcommand, RegistrySubcommand::Lint(_)));
        if let RegistrySubcommand::Lint(lint) = subcommand {
            assert_eq!(lint.registry, PathBuf::from("registries/org"));
            assert!(matches!(lint.profile, RegistryLintProfile::Org));
            assert!(matches!(lint.emit, RegistryEmitMode::Summary));
        }
    }

    #[test]
    fn test_cli_strategy_resolve_parsing() {
        let args = [
            "canon",
            "strategy",
            "resolve",
            "--registry",
            "registries/strategies",
            "--schema",
            "profile.json",
            "--skill",
            "SKILL.md",
            "--emit",
            "summary",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        let Some(command) = strategy_command(cli) else {
            return;
        };
        let subcommand = command.command;
        assert!(matches!(&subcommand, StrategySubcommand::Resolve(_)));
        if let StrategySubcommand::Resolve(resolve) = subcommand {
            assert_eq!(resolve.registry, PathBuf::from("registries/strategies"));
            assert_eq!(resolve.schema, Some(PathBuf::from("profile.json")));
            assert_eq!(resolve.task, None);
            assert_eq!(resolve.skill, Some(PathBuf::from("SKILL.md")));
            assert_eq!(resolve.skill_hash, None);
            assert!(matches!(resolve.emit, RegistryEmitMode::Summary));
        }
    }

    #[test]
    fn test_cli_strategy_profile_parsing() {
        let args = [
            "canon",
            "strategy",
            "profile",
            "rows.ndjson",
            "--emit",
            "summary",
            "--max-rows",
            "100",
            "--max-bytes",
            "4096",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        let Some(command) = strategy_command(cli) else {
            return;
        };
        let subcommand = command.command;
        assert!(matches!(&subcommand, StrategySubcommand::Profile(_)));
        if let StrategySubcommand::Profile(profile) = subcommand {
            assert_eq!(profile.input, PathBuf::from("rows.ndjson"));
            assert!(matches!(profile.emit, RegistryEmitMode::Summary));
            assert_eq!(profile.max_rows, Some(100));
            assert_eq!(profile.max_bytes, Some(4096));
        }
    }

    #[test]
    fn test_cli_strategy_audit_parsing() {
        let args = [
            "canon",
            "strategy",
            "audit",
            "--schema",
            "profile.json",
            "--script",
            "script.sh",
            "--suite",
            "suite",
            "--emit",
            "summary",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        let Some(command) = strategy_command(cli) else {
            return;
        };
        let subcommand = command.command;
        assert!(matches!(&subcommand, StrategySubcommand::Audit(_)));
        if let StrategySubcommand::Audit(audit) = subcommand {
            assert_eq!(audit.schema, PathBuf::from("profile.json"));
            assert_eq!(audit.script, PathBuf::from("script.sh"));
            assert_eq!(audit.suite, PathBuf::from("suite"));
            assert!(matches!(audit.emit, RegistryEmitMode::Summary));
        }
    }

    #[test]
    fn test_cli_strategy_register_parsing() {
        let args = [
            "canon",
            "strategy",
            "register",
            "--registry",
            "registries/strategies",
            "--schema",
            "profile.json",
            "--skill-hash",
            "blake3:abc",
            "--script",
            "script.py",
            "--script-id",
            "procurement-total.v1",
            "--language",
            "python",
            "--verify",
            "verify.json",
            "--assess",
            "assess.json",
            "--airlock",
            "airlock.json",
            "--next-version",
            "0.2.0",
            "--rule-id",
            "PROCUREMENT_TOTAL",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        let Some(command) = strategy_command(cli) else {
            return;
        };
        let subcommand = command.command;
        assert!(matches!(&subcommand, StrategySubcommand::Register(_)));
        if let StrategySubcommand::Register(register) = subcommand {
            assert_eq!(register.registry, PathBuf::from("registries/strategies"));
            assert_eq!(register.schema, Some(PathBuf::from("profile.json")));
            assert_eq!(register.task, None);
            assert_eq!(register.skill, None);
            assert_eq!(register.skill_hash.as_deref(), Some("blake3:abc"));
            assert_eq!(register.script, PathBuf::from("script.py"));
            assert_eq!(register.script_id, "procurement-total.v1");
            assert_eq!(register.language, "python");
            assert_eq!(register.verify, Some(PathBuf::from("verify.json")));
            assert_eq!(register.assess, Some(PathBuf::from("assess.json")));
            assert_eq!(register.airlock, Some(PathBuf::from("airlock.json")));
            assert_eq!(register.next_version, "0.2.0");
            assert_eq!(register.rule_id.as_deref(), Some("PROCUREMENT_TOTAL"));
        }
    }

    #[test]
    fn test_cli_strategy_diff_parsing() {
        let args = [
            "canon",
            "strategy",
            "diff",
            "--old",
            "registries/strategies-v1",
            "--new",
            "registries/strategies-v2",
            "--emit",
            "summary",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        let Some(command) = strategy_command(cli) else {
            return;
        };
        let subcommand = command.command;
        assert!(matches!(&subcommand, StrategySubcommand::Diff(_)));
        if let StrategySubcommand::Diff(diff) = subcommand {
            assert_eq!(diff.old, PathBuf::from("registries/strategies-v1"));
            assert_eq!(diff.new, PathBuf::from("registries/strategies-v2"));
            assert!(matches!(diff.emit, RegistryEmitMode::Summary));
        }
    }

    #[test]
    fn test_cli_entity_run_parsing() {
        let args = [
            "canon",
            "entity",
            "run",
            "rows.csv",
            "--strategy",
            "strategy.yaml",
            "--registry",
            "registries/entity",
            "--profile",
            "entity_profile",
            "--work-dir",
            "work/entity",
            "--cache-mode",
            "disabled",
            "--suite",
            "suite",
            "--emit",
            "summary",
            "--no-witness",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        let Some(command) = entity_command(cli) else {
            return;
        };
        let subcommand = command.command;
        assert!(matches!(&subcommand, EntitySubcommand::Run(_)));
        if let EntitySubcommand::Run(run) = subcommand {
            assert_eq!(run.rows, PathBuf::from("rows.csv"));
            assert_eq!(run.profile.as_deref(), Some("entity_profile"));
            assert_eq!(run.strategy, PathBuf::from("strategy.yaml"));
            assert_eq!(run.registry, PathBuf::from("registries/entity"));
            assert_eq!(run.work_dir, Some(PathBuf::from("work/entity")));
            assert!(matches!(run.cache_mode, EntityCacheModeArg::Disabled));
            assert_eq!(run.suite, Some(PathBuf::from("suite")));
            assert!(matches!(run.emit, EntityEmitMode::Summary));
            assert!(run.no_witness);
        }
    }

    #[test]
    fn test_cli_entity_run_cache_mode_defaults_to_enabled() {
        let args = [
            "canon",
            "entity",
            "run",
            "rows.csv",
            "--strategy",
            "strategy.yaml",
            "--registry",
            "registries/entity",
            "--profile",
            "entity_profile",
            "--work-dir",
            "work/entity",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        let Some(command) = entity_command(cli) else {
            return;
        };
        let EntitySubcommand::Run(run) = command.command else {
            panic!("expected entity run command");
        };
        assert!(matches!(run.cache_mode, EntityCacheModeArg::Enabled));
    }

    #[test]
    fn test_cli_entity_cache_mode_rejects_unknown_value() {
        let args = [
            "canon",
            "entity",
            "run",
            "rows.csv",
            "--strategy",
            "strategy.yaml",
            "--registry",
            "registries/entity",
            "--profile",
            "entity_profile",
            "--work-dir",
            "work/entity",
            "--cache-mode",
            "auto",
        ];
        assert!(Cli::try_parse_from(args).is_err());
    }

    #[test]
    fn test_cli_entity_prepare_parsing() {
        let args = [
            "canon",
            "entity",
            "prepare",
            "rows.csv",
            "--profile",
            "cmbs_tenant_label",
            "--registry",
            "registries/cmbs-tenants",
            "--work-dir",
            "work/entity",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        let Some(command) = entity_command(cli) else {
            return;
        };
        let subcommand = command.command;
        assert!(matches!(&subcommand, EntitySubcommand::Prepare(_)));
        if let EntitySubcommand::Prepare(prepare) = subcommand {
            assert_eq!(prepare.rows, PathBuf::from("rows.csv"));
            assert_eq!(prepare.profile, "cmbs_tenant_label");
            assert_eq!(prepare.registry, PathBuf::from("registries/cmbs-tenants"));
            assert_eq!(prepare.work_dir, PathBuf::from("work/entity"));
        }
    }

    #[test]
    fn test_cli_entity_index_build_parsing() {
        let args = [
            "canon",
            "entity",
            "index",
            "build",
            "rows.csv",
            "--profile",
            "entity_profile",
            "--strategy",
            "strategy.yaml",
            "--registry",
            "registries/entity",
            "--work-dir",
            "work/entity",
            "--emit",
            "summary",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        let Some(command) = entity_command(cli) else {
            return;
        };
        let subcommand = command.command;
        assert!(matches!(&subcommand, EntitySubcommand::Index(_)));
        if let EntitySubcommand::Index(index) = subcommand {
            let EntityIndexSubcommand::Build(build) = index.command;
            assert_eq!(build.rows, PathBuf::from("rows.csv"));
            assert_eq!(build.profile.as_deref(), Some("entity_profile"));
            assert_eq!(build.strategy, PathBuf::from("strategy.yaml"));
            assert_eq!(build.registry, PathBuf::from("registries/entity"));
            assert_eq!(build.work_dir, Some(PathBuf::from("work/entity")));
            assert!(matches!(build.emit, EntityEmitMode::Summary));
        }
    }

    #[test]
    fn test_cli_entity_block_parsing() {
        let args = [
            "canon",
            "entity",
            "block",
            "rows.csv",
            "--profile",
            "entity_profile",
            "--strategy",
            "strategy.yaml",
            "--registry",
            "registries/entity",
            "--work-dir",
            "work/entity",
            "--emit",
            "summary",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        let Some(command) = entity_command(cli) else {
            return;
        };
        let subcommand = command.command;
        assert!(matches!(&subcommand, EntitySubcommand::Block(_)));
        if let EntitySubcommand::Block(block) = subcommand {
            assert!(block.command.is_none());
            assert_eq!(block.rows, Some(PathBuf::from("rows.csv")));
            assert_eq!(block.profile.as_deref(), Some("entity_profile"));
            assert_eq!(block.strategy, Some(PathBuf::from("strategy.yaml")));
            assert_eq!(block.registry, Some(PathBuf::from("registries/entity")));
            assert_eq!(block.work_dir, Some(PathBuf::from("work/entity")));
            assert!(matches!(block.emit, EntityStreamEmitMode::Summary));
        }
    }

    #[test]
    fn test_cli_entity_block_preflight_parsing() {
        let args = [
            "canon",
            "entity",
            "block",
            "preflight",
            "rows.csv",
            "--profile",
            "entity_profile",
            "--strategy",
            "strategy.yaml",
            "--sample-pct",
            "50",
            "--work-dir",
            "work/entity",
            "--emit",
            "summary",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        let Some(command) = entity_command(cli) else {
            return;
        };
        let subcommand = command.command;
        assert!(matches!(&subcommand, EntitySubcommand::Block(_)));
        if let EntitySubcommand::Block(block) = subcommand {
            let Some(EntityBlockSubcommand::Preflight(preflight)) = block.command else {
                panic!("expected entity block preflight command");
            };
            assert_eq!(preflight.rows, PathBuf::from("rows.csv"));
            assert_eq!(preflight.profile, "entity_profile");
            assert_eq!(preflight.strategy, PathBuf::from("strategy.yaml"));
            assert_eq!(preflight.sample_pct, 50);
            assert_eq!(preflight.work_dir, Some(PathBuf::from("work/entity")));
            assert!(matches!(preflight.emit, EntityEmitMode::Summary));
        }
    }

    #[test]
    fn test_cli_entity_block_preflight_requires_profile() {
        let args = [
            "canon",
            "entity",
            "block",
            "preflight",
            "rows.csv",
            "--strategy",
            "strategy.yaml",
        ];
        assert!(Cli::try_parse_from(args).is_err());
    }

    #[test]
    fn test_cli_entity_calibrate_sweep_parsing() {
        let args = [
            "canon",
            "entity",
            "calibrate",
            "sweep",
            "result.jsonl",
            "--gold",
            "gold.jsonl",
            "--strategy",
            "strategy.yaml",
            "--emit",
            "summary",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        let Some(command) = entity_command(cli) else {
            return;
        };
        let subcommand = command.command;
        assert!(matches!(&subcommand, EntitySubcommand::Calibrate(_)));
        if let EntitySubcommand::Calibrate(calibrate) = subcommand {
            let EntityCalibrateSubcommand::Sweep(sweep) = calibrate.command else {
                panic!("expected calibrate sweep subcommand");
            };
            assert_eq!(sweep.result, PathBuf::from("result.jsonl"));
            assert_eq!(sweep.gold, PathBuf::from("gold.jsonl"));
            assert_eq!(sweep.strategy, PathBuf::from("strategy.yaml"));
            assert!(matches!(sweep.emit, EntityEmitMode::Summary));
        }
    }

    #[test]
    fn test_cli_entity_calibrate_sweep_requires_gold() {
        let args = [
            "canon",
            "entity",
            "calibrate",
            "sweep",
            "result.jsonl",
            "--strategy",
            "strategy.yaml",
        ];
        assert!(Cli::try_parse_from(args).is_err());
    }

    #[test]
    fn test_cli_entity_calibrate_em_parsing() {
        let args = [
            "canon",
            "entity",
            "calibrate",
            "em",
            "evidence.jsonl",
            "--strategy",
            "strategy.yaml",
            "--emit",
            "summary",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        let Some(command) = entity_command(cli) else {
            return;
        };
        let subcommand = command.command;
        assert!(matches!(&subcommand, EntitySubcommand::Calibrate(_)));
        if let EntitySubcommand::Calibrate(calibrate) = subcommand {
            let EntityCalibrateSubcommand::Em(em) = calibrate.command else {
                panic!("expected calibrate em subcommand");
            };
            assert_eq!(em.evidence, PathBuf::from("evidence.jsonl"));
            assert_eq!(em.strategy, PathBuf::from("strategy.yaml"));
            assert!(matches!(em.emit, EntityEmitMode::Summary));
        }
    }

    #[test]
    fn test_cli_entity_calibrate_em_requires_strategy() {
        let args = ["canon", "entity", "calibrate", "em", "evidence.jsonl"];
        assert!(Cli::try_parse_from(args).is_err());
    }

    #[test]
    fn test_cli_entity_evidence_parsing() {
        let args = [
            "canon",
            "entity",
            "evidence",
            "rows.csv",
            "--profile",
            "entity_profile",
            "--strategy",
            "strategy.yaml",
            "--candidates",
            "block.jsonl",
            "--registry",
            "registries/entity",
            "--work-dir",
            "work/entity",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        let Some(command) = entity_command(cli) else {
            return;
        };
        let subcommand = command.command;
        assert!(matches!(&subcommand, EntitySubcommand::Evidence(_)));
        if let EntitySubcommand::Evidence(evidence) = subcommand {
            assert_eq!(evidence.rows, PathBuf::from("rows.csv"));
            assert_eq!(evidence.profile.as_deref(), Some("entity_profile"));
            assert_eq!(evidence.strategy, PathBuf::from("strategy.yaml"));
            assert_eq!(evidence.candidates, PathBuf::from("block.jsonl"));
            assert_eq!(evidence.registry, PathBuf::from("registries/entity"));
            assert_eq!(evidence.work_dir, Some(PathBuf::from("work/entity")));
            assert!(matches!(evidence.emit, EntityStreamEmitMode::Jsonl));
        }
    }

    #[test]
    fn test_cli_entity_solve_parsing() {
        let args = [
            "canon",
            "entity",
            "solve",
            "rows.csv",
            "--profile",
            "entity_profile",
            "--strategy",
            "strategy.yaml",
            "--evidence",
            "evidence.jsonl",
            "--registry",
            "registries/entity",
            "--work-dir",
            "work/entity",
            "--emit",
            "summary",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        let Some(command) = entity_command(cli) else {
            return;
        };
        let subcommand = command.command;
        assert!(matches!(&subcommand, EntitySubcommand::Solve(_)));
        if let EntitySubcommand::Solve(solve) = subcommand {
            assert_eq!(solve.rows, PathBuf::from("rows.csv"));
            assert_eq!(solve.profile.as_deref(), Some("entity_profile"));
            assert_eq!(solve.strategy, PathBuf::from("strategy.yaml"));
            assert_eq!(solve.evidence, PathBuf::from("evidence.jsonl"));
            assert_eq!(solve.registry, PathBuf::from("registries/entity"));
            assert_eq!(solve.work_dir, Some(PathBuf::from("work/entity")));
            assert!(matches!(solve.emit, EntityEmitMode::Summary));
        }
    }

    #[cfg(feature = "workbench")]
    #[test]
    fn test_cli_entity_link_parsing() {
        let args = [
            "canon",
            "entity",
            "link",
            "reference.csv",
            "target.csv",
            "--profile",
            "entity_profile",
            "--strategy",
            "strategy.yaml",
            "--registry",
            "registries/entity",
            "--gold",
            "gold/link_matches.jsonl",
            "--write-back",
            "--max-candidates",
            "25",
            "--max-rows",
            "1000",
            "--max-bytes",
            "1048576",
            "--work-dir",
            "work/entity-link",
            "--cache-mode",
            "disabled",
            "--suite",
            "suite",
            "--emit",
            "summary",
            "--no-witness",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        let Some(command) = entity_command(cli) else {
            return;
        };
        let subcommand = command.command;
        assert!(matches!(&subcommand, EntitySubcommand::Link(_)));
        if let EntitySubcommand::Link(link) = subcommand {
            assert_eq!(link.reference, PathBuf::from("reference.csv"));
            assert_eq!(link.target, PathBuf::from("target.csv"));
            assert_eq!(link.profile.as_deref(), Some("entity_profile"));
            assert_eq!(link.strategy, PathBuf::from("strategy.yaml"));
            assert_eq!(link.registry, PathBuf::from("registries/entity"));
            assert_eq!(link.gold, Some(PathBuf::from("gold/link_matches.jsonl")));
            assert!(link.write_back);
            assert_eq!(link.max_candidates, Some(25));
            assert_eq!(link.max_rows, Some(1000));
            assert_eq!(link.max_bytes, Some(1_048_576));
            assert_eq!(link.work_dir, Some(PathBuf::from("work/entity-link")));
            assert!(matches!(link.cache_mode, EntityCacheModeArg::Disabled));
            assert_eq!(link.suite, Some(PathBuf::from("suite")));
            assert!(matches!(link.emit, EntityEmitMode::Summary));
            assert!(link.no_witness);
        }
    }

    #[cfg(feature = "workbench")]
    #[test]
    fn test_cli_entity_link_cache_mode_defaults_to_enabled() {
        let args = [
            "canon",
            "entity",
            "link",
            "reference.csv",
            "target.csv",
            "--profile",
            "entity_profile",
            "--strategy",
            "strategy.yaml",
            "--registry",
            "registries/entity",
            "--work-dir",
            "work/entity-link",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        let Some(command) = entity_command(cli) else {
            return;
        };
        let EntitySubcommand::Link(link) = command.command else {
            panic!("expected entity link command");
        };
        assert!(matches!(link.cache_mode, EntityCacheModeArg::Enabled));
    }

    #[test]
    fn test_cli_entity_audit_parsing() {
        let args = [
            "canon",
            "entity",
            "audit",
            "result.json",
            "--suite",
            "suite",
            "--emit",
            "summary",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        let Some(command) = entity_command(cli) else {
            return;
        };
        let subcommand = command.command;
        assert!(matches!(&subcommand, EntitySubcommand::Audit(_)));
        if let EntitySubcommand::Audit(audit) = subcommand {
            assert_eq!(audit.result, PathBuf::from("result.json"));
            assert_eq!(audit.suite, PathBuf::from("suite"));
            assert!(matches!(audit.emit, EntityEmitMode::Summary));
        }
    }

    #[test]
    fn test_cli_entity_promote_parsing() {
        let args = [
            "canon",
            "entity",
            "promote",
            "result.json",
            "--audit",
            "audit.json",
            "--registry",
            "registries/org",
            "--next-version",
            "2026.03.23",
            "--emit",
            "summary",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        let Some(command) = entity_command(cli) else {
            return;
        };
        let subcommand = command.command;
        assert!(matches!(&subcommand, EntitySubcommand::Promote(_)));
        if let EntitySubcommand::Promote(promote) = subcommand {
            assert_eq!(promote.result, PathBuf::from("result.json"));
            assert_eq!(promote.audit, PathBuf::from("audit.json"));
            assert_eq!(promote.registry, PathBuf::from("registries/org"));
            assert_eq!(promote.next_version, "2026.03.23");
            assert!(matches!(promote.emit, EntityEmitMode::Summary));
        }
    }

    #[test]
    fn test_cli_entity_review_export_parsing() {
        let args = [
            "canon",
            "entity",
            "review",
            "export",
            "result.json",
            "--emit",
            "csv",
            "--include",
            "escrow",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        let Some(command) = entity_command(cli) else {
            return;
        };
        let subcommand = command.command;
        assert!(matches!(&subcommand, EntitySubcommand::Review(_)));
        if let EntitySubcommand::Review(review) = subcommand {
            let review_subcommand = review.command;
            assert!(matches!(
                &review_subcommand,
                EntityReviewSubcommand::Export(_)
            ));
            if let EntityReviewSubcommand::Export(export) = review_subcommand {
                assert_eq!(export.result, PathBuf::from("result.json"));
                assert!(matches!(export.emit, EntityReviewExportEmitMode::Csv));
                assert!(matches!(export.artifact, EntityReviewExportArtifact::Queue));
                assert!(matches!(export.include, EntityReviewInclude::Escrow));
            }
        }
    }

    #[test]
    fn test_cli_entity_review_native_export_parsing() {
        let args = [
            "canon",
            "entity",
            "review",
            "export",
            "result.json",
            "--artifact",
            "native-review",
            "--emit",
            "html",
            "--group-by",
            "signature",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        let Some(command) = entity_command(cli) else {
            return;
        };
        if let EntitySubcommand::Review(review) = command.command
            && let EntityReviewSubcommand::Export(export) = review.command
        {
            assert_eq!(export.result, PathBuf::from("result.json"));
            assert!(matches!(
                export.artifact,
                EntityReviewExportArtifact::NativeReview
            ));
            assert!(matches!(export.emit, EntityReviewExportEmitMode::Html));
            assert!(matches!(export.include, EntityReviewInclude::All));
            assert!(matches!(
                export.group_by,
                Some(EntityReviewGroupBy::Signature)
            ));
        }
    }

    #[test]
    fn test_cli_entity_review_import_parsing() {
        let args = [
            "canon",
            "entity",
            "review",
            "import",
            "review.csv",
            "--registry",
            "registries/org",
            "--next-version",
            "2026.05.06",
            "--audit",
            "audit.json",
            "--source-review",
            "native-review.json",
            "--emit",
            "summary",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        let Some(command) = entity_command(cli) else {
            return;
        };
        let subcommand = command.command;
        assert!(matches!(&subcommand, EntitySubcommand::Review(_)));
        if let EntitySubcommand::Review(review) = subcommand {
            let review_subcommand = review.command;
            assert!(matches!(
                &review_subcommand,
                EntityReviewSubcommand::Import(_)
            ));
            if let EntityReviewSubcommand::Import(import) = review_subcommand {
                assert_eq!(import.review, PathBuf::from("review.csv"));
                assert_eq!(import.registry, Some(PathBuf::from("registries/org")));
                assert_eq!(import.next_version, "2026.05.06");
                assert_eq!(import.audit, Some(PathBuf::from("audit.json")));
                assert_eq!(
                    import.source_review,
                    Some(PathBuf::from("native-review.json"))
                );
                assert!(matches!(import.emit, EntityEmitMode::Summary));
            }
        }
    }

    #[test]
    fn test_cli_entity_explain_parsing() {
        let args = [
            "canon",
            "entity",
            "explain",
            "result.json",
            "--canon-id",
            "ORG-0001",
            "--emit",
            "summary",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        let Some(command) = entity_command(cli) else {
            return;
        };
        let subcommand = command.command;
        assert!(matches!(&subcommand, EntitySubcommand::Explain(_)));
        if let EntitySubcommand::Explain(explain) = subcommand {
            assert_eq!(explain.result, PathBuf::from("result.json"));
            assert_eq!(explain.canon_id.as_deref(), Some("ORG-0001"));
            assert_eq!(explain.row, None);
            assert_eq!(explain.surface_id, None);
            assert_eq!(explain.escrow_id, None);
            assert!(matches!(explain.emit, EntityEmitMode::Summary));
        }
    }

    #[test]
    fn test_cli_entity_explain_surface_id_parsing() {
        let args = [
            "canon",
            "entity",
            "explain",
            "result.json",
            "--surface-id",
            "surf:cmbs_tenant_label:abc",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        let Some(command) = entity_command(cli) else {
            return;
        };
        let subcommand = command.command;
        assert!(matches!(&subcommand, EntitySubcommand::Explain(_)));
        if let EntitySubcommand::Explain(explain) = subcommand {
            assert_eq!(explain.result, PathBuf::from("result.json"));
            assert_eq!(
                explain.surface_id.as_deref(),
                Some("surf:cmbs_tenant_label:abc")
            );
            assert_eq!(explain.row, None);
            assert_eq!(explain.canon_id, None);
            assert_eq!(explain.escrow_id, None);
        }
    }

    #[test]
    fn test_cli_entity_explain_requires_exactly_one_selector() {
        let args = [
            "canon",
            "entity",
            "explain",
            "result.json",
            "--row",
            "row-1",
            "--canon-id",
            "ORG-0001",
        ];

        assert!(Cli::try_parse_from(args).is_err());
    }

    #[test]
    fn test_cli_entity_profile_list_parsing() {
        let args = ["canon", "entity", "profile", "list", "--emit", "summary"];
        let cli = Cli::try_parse_from(args).unwrap();

        let Some(command) = entity_command(cli) else {
            return;
        };
        let subcommand = command.command;
        assert!(matches!(&subcommand, EntitySubcommand::Profile(_)));
        if let EntitySubcommand::Profile(profile) = subcommand {
            let profile_subcommand = profile.command;
            assert!(matches!(
                &profile_subcommand,
                EntityProfileSubcommand::List(_)
            ));
            if let EntityProfileSubcommand::List(list) = profile_subcommand {
                assert!(matches!(list.emit, RegistryEmitMode::Summary));
            }
        }
    }

    #[test]
    fn test_cli_entity_profile_init_parsing() {
        let args = [
            "canon",
            "entity",
            "profile",
            "init",
            "cmbs_tenant_label",
            "--output",
            "strategy.yaml",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        let Some(command) = entity_command(cli) else {
            return;
        };
        let subcommand = command.command;
        assert!(matches!(&subcommand, EntitySubcommand::Profile(_)));
        if let EntitySubcommand::Profile(profile) = subcommand {
            let profile_subcommand = profile.command;
            assert!(matches!(
                &profile_subcommand,
                EntityProfileSubcommand::Init(_)
            ));
            if let EntityProfileSubcommand::Init(init) = profile_subcommand {
                assert_eq!(init.profile, "cmbs_tenant_label");
                assert_eq!(init.output, PathBuf::from("strategy.yaml"));
            }
        }
    }

    #[test]
    fn test_cli_csv_mode() {
        let args = [
            "canon",
            "input.csv",
            "--registry",
            "registries/test",
            "--column",
            "id",
            "--emit",
            "csv",
            "--canon-column",
            "id_canon",
            "--map-out",
            "mapping.json",
        ];
        let cli = Cli::try_parse_from(args).unwrap();

        assert!(matches!(cli.emit, EmitMode::Csv));
        assert_eq!(cli.canon_column, Some("id_canon".to_string()));
        assert_eq!(cli.map_out, Some(PathBuf::from("mapping.json")));
    }

    #[test]
    fn test_cli_package_local_argument_shapes() {
        let pack = Cli::try_parse_from([
            "canon",
            "package",
            "pack",
            "--root",
            "pkg-root",
            "--package",
            "package.json",
            "--out",
            "pkg.canonpkg",
        ])
        .unwrap();
        let Some(CanonCommand::Package(package)) = pack.command else {
            panic!("expected package command");
        };
        assert!(matches!(package.command, PackageSubcommand::Pack(_)));
        if let PackageSubcommand::Pack(args) = package.command {
            assert_eq!(args.root, PathBuf::from("pkg-root"));
            assert_eq!(args.package, PathBuf::from("package.json"));
            assert_eq!(args.out, PathBuf::from("pkg.canonpkg"));
        }

        let unpack = Cli::try_parse_from([
            "canon",
            "package",
            "unpack",
            "pkg.canonpkg",
            "--target",
            "target",
            "--emit",
            "summary",
        ])
        .unwrap();
        let Some(CanonCommand::Package(package)) = unpack.command else {
            panic!("expected package command");
        };
        assert!(matches!(package.command, PackageSubcommand::Unpack(_)));
        if let PackageSubcommand::Unpack(args) = package.command {
            assert_eq!(args.archive, PathBuf::from("pkg.canonpkg"));
            assert_eq!(args.target, PathBuf::from("target"));
            assert!(matches!(args.emit, RegistryEmitMode::Summary));
        }
    }

    #[test]
    fn test_cli_package_remote_argument_shapes() {
        let push = Cli::try_parse_from([
            "canon",
            "package",
            "push",
            "--archive",
            "pkg.canonpkg",
            "--registry",
            "http://127.0.0.1:5000",
            "--repository",
            "canon/registry",
            "--tag",
            "latest",
            "--emit",
            "summary",
        ])
        .unwrap();
        let Some(CanonCommand::Package(package)) = push.command else {
            panic!("expected package command");
        };
        assert!(matches!(package.command, PackageSubcommand::Push(_)));
        if let PackageSubcommand::Push(args) = package.command {
            assert_eq!(args.archive, PathBuf::from("pkg.canonpkg"));
            assert_eq!(args.registry, "http://127.0.0.1:5000");
            assert_eq!(args.repository, "canon/registry");
            assert_eq!(args.tag.as_deref(), Some("latest"));
            assert!(matches!(args.emit, RegistryEmitMode::Summary));
        }

        let pull = Cli::try_parse_from([
            "canon",
            "package",
            "pull",
            "--registry",
            "http://127.0.0.1:5000",
            "--repository",
            "canon/registry",
            "--cache",
            "cache",
            "--digest",
            "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        ])
        .unwrap();
        let Some(CanonCommand::Package(package)) = pull.command else {
            panic!("expected package command");
        };
        assert!(matches!(package.command, PackageSubcommand::Pull(_)));
        if let PackageSubcommand::Pull(args) = package.command {
            assert_eq!(args.registry, "http://127.0.0.1:5000");
            assert_eq!(args.repository, "canon/registry");
            assert_eq!(args.cache, PathBuf::from("cache"));
            assert_eq!(
                args.digest.as_deref(),
                Some("sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
            );
            assert_eq!(args.tag, None);
            assert!(matches!(args.emit, RegistryEmitMode::Json));
        }

        let missing_reference = Cli::try_parse_from([
            "canon",
            "package",
            "pull",
            "--registry",
            "http://127.0.0.1:5000",
            "--repository",
            "canon/registry",
            "--cache",
            "cache",
        ]);
        assert!(missing_reference.is_err());
    }
}
