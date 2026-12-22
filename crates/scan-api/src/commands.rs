//! Domain-grouped command and event enums decoupling UI panels from backend execution.

use std::path::PathBuf;

use super::resolution::ResolutionMode;
use super::types::{
    AlignMethod, ButtonMappingConfig, CoordAlignAction, DecimateParams, DetectionTuning,
    ExportFormat, HoleFillParams, MeshGoals, MeshOutputTopology, MeshParams, PrimitiveKind,
    ReconstructionMethod, ScanMode, ScannerId, SceneNodeId, SelectionTool, ShadingMode,
    TrackingMode,
};

/// Top-level command envelope routed by domain.
#[derive(Debug, Clone)]
pub enum UiCommand {
    Capture(CaptureCmd),
    Scene(SceneCmd),
    Edit(EditCmd),
    Mesh(MeshCmd),
    Metrology(MetrologyCmd),
    Project(ProjectCmd),
}

/// Hardware discovery, scan modes, laser/LED parameters, and capture session controls.
#[derive(Debug, Clone)]
pub enum CaptureCmd {
    RefreshDevice,
    SelectScanner(ScannerId),
    /// Read local preferences only for the already active, disarmed scanner.
    ReloadScannerProfile(ScannerId),
    SetScanMode(ScanMode),
    SetTrackingMode(TrackingMode),
    SetColorMapping(bool),
    SetLaserEnabled(bool),
    SetLaserPower(u8),
    SetLedLevel(u8),
    /// 12 white texture/illumination LEDs (`0` = off, `1..=4` = brightness).
    SetWhiteLedLevel(u8),
    SetAutoExposure(bool),
    /// One-shot auto-exposure (Pentax Green Button): meter the live IR frame once,
    /// apply optimal exposure/gain, and lock into manual mode.
    AutoExposeOnce,
    SetExposureUs(u32),
    SetGain(u32),
    SetFusionRamMb(u32),
    SetMemoryPolicy { automatic: bool, manual_mb: u32, reserve_pct: u8 },
    SetNoiseFilter(crate::NoiseFilter),
    SetPruneNoiseVoxels(bool),
    SetDetectionTuning(DetectionTuning),
    SetLiveResolution(ResolutionMode),
    /// Manual two-level volume: coarse edge in mm, detail is exactly half.
    SetManualResolution(f32),
    SetButtonConfig(ButtonMappingConfig),
    StartScan,
    PauseScan,
    /// Same semantics as the physical scanner Start button: armed → active scanning,
    /// scanning → pause, paused → resume. Lets the user drive pause/resume from the UI
    /// without grabbing the scanner.
    ToggleScan,
    StopScan,
    ToggleRawRecording(Option<PathBuf>),
    StartBoardCalibration { qr_payload: Option<String> },
    SaveGlobalMarkers(PathBuf),
    LoadGlobalMarkers(PathBuf),
    ClearGlobalMarkers,
    /// Suspend or resume idle physical scanner button polling (e.g. while the dedicated
    /// CBR1 Calibration Wizard owns the USB scanner).
    SetIdleButtonsSuspended(bool),
}

/// Scene tree, viewport shading, selection tool, and undo/redo controls.
#[derive(Debug, Clone)]
pub enum SceneCmd {
    SelectNode(Option<SceneNodeId>),
    /// Restore the exact archived report without reconstruction. Changes active_node;
    /// scanner-follow camera policy remains the consumer's responsibility.
    SelectArchivedVariant(crate::ArchivedVariantSelection),
    /// Validate both partners before changing report, selection or visibility.
    ShowArchivedVariant(crate::ArchivedVariantShow),
    SetNodeVisible(SceneNodeId, bool),
    DeleteNode(SceneNodeId),
    RenameNode(SceneNodeId, String),
    SetSelectionTool(SelectionTool),
    SetShadingMode(ShadingMode),
    Undo,
    Redo,
}

/// Point cloud cleanup and multi-scan alignment commands.
#[derive(Debug, Clone)]
pub enum EditCmd {
    SelectPoints {
        target: SceneNodeId,
        indices: Vec<u32>,
        additive: bool,
        deselect: bool,
    },
    InvertSelection {
        target: SceneNodeId,
    },
    ClearSelection {
        target: SceneNodeId,
    },
    DeleteSelectedPoints,
    AutoRemoveFloor {
        target: SceneNodeId,
        distance_mm: f32,
    },
    RemoveFloorPlane {
        target: SceneNodeId,
        plane_normal: [f32; 3],
        plane_d: f32,
        distance_mm: f32,
        remove_below: bool,
    },
    DeleteMarkers {
        target: SceneNodeId,
        indices: Vec<usize>,
    },
    RemoveOutliers {
        target: SceneNodeId,
        std_ratio: f32,
    },
    RemoveIsolatedComponents {
        target: SceneNodeId,
        min_ratio: f32,
    },
    RemoveLowQualityPoints {
        target: SceneNodeId,
        /// Minimum scan quality in `0.0..=1.0` required to keep a point.
        min_quality: f32,
    },
    PreviewCleanup {
        target: SceneNodeId,
        std_ratio: Option<f32>,
        min_island_ratio: Option<f32>,
        min_quality: Option<f32>,
    },
    AlignToCoordSystem {
        target: SceneNodeId,
        action: CoordAlignAction,
    },
    AlignScans {
        sources: Vec<SceneNodeId>,
        method: AlignMethod,
    },
    AlignPairByPoints {
        reference: SceneNodeId,
        moving: SceneNodeId,
        /// `(reference_point_mm, moving_point_mm)` correspondence pairs (at least 3).
        pairs: Vec<([f32; 3], [f32; 3])>,
        refine_icp: bool,
    },
    MergeScans {
        sources: Vec<SceneNodeId>,
        voxel_mm: f32,
    },
}

/// Surface reconstruction, mesh repair, decimation, and UV texture mapping commands.
#[derive(Debug, Clone)]
pub enum MeshCmd {
    /// Store the shared mesh resolution mode (persisted with scan profiles; displayed
    /// in the meshing panel and reported with every generated mesh).
    SetResolution {
        mode: ResolutionMode,
    },
    ReconstructMeasured {
        raw: PathBuf,
        derived: PathBuf,
        mode: ResolutionMode,
        project_epoch: u64,
    },
    FuseAndMesh {
        source: SceneNodeId,
        params: MeshParams,
    },
    /// Goal-directed reconstruction from the retained scan-time TSDF volume (falls
    /// back to re-integrating the point cloud for imported nodes). The eight goal
    /// axes drive extraction method, topology, quality-adaptive smoothing, burr
    /// suppression, edge sharpening, hole filling, and decimation; the result
    /// carries a per-vertex deviation map against the original scan surface.
    GoalMesh {
        source: SceneNodeId,
        goals: MeshGoals,
        /// Optional user override of the recipe-derived face topology.
        topology: Option<MeshOutputTopology>,
        /// Optional user override of the recipe-derived reconstruction method.
        method: Option<ReconstructionMethod>,
    },
    /// Recompute the per-vertex deviation map of an existing mesh against a
    /// reference (retained TSDF volume preferred, reference cloud otherwise).
    AnalyzeDeviation {
        mesh: SceneNodeId,
        reference: SceneNodeId,
    },
    FillHoles {
        target: SceneNodeId,
        params: HoleFillParams,
    },
    SmoothMesh {
        target: SceneNodeId,
        iterations: u32,
        lambda: f32,
    },
    DecimateMesh {
        target: SceneNodeId,
        params: DecimateParams,
    },
    ComputeTexture {
        target: SceneNodeId,
    },
}

/// Pro reverse-engineering and metrology inspection commands.
#[derive(Debug, Clone)]
pub enum MetrologyCmd {
    ImportCadStep(PathBuf),
    FitPrimitive {
        target: SceneNodeId,
        kind: PrimitiveKind,
    },
    DatumAlign321 {
        target: SceneNodeId,
    },
    ComputeDeviationMap {
        scan: SceneNodeId,
        reference: SceneNodeId,
    },
    SliceCrossSection {
        target: SceneNodeId,
        plane_normal: [f32; 3],
        offset_mm: f32,
    },
}


#[derive(Debug, Clone)]
pub enum ProjectCmd {
    NewProject,
    OpenProject(PathBuf),
    SaveProject(PathBuf),
    ExportNode {
        target: SceneNodeId,
        format: ExportFormat,
        path: PathBuf,
    },
    /// Portable archive export (T11): saves the current project, bundles it
    /// with the listed raw/derived side files, and writes one relocatable
    /// archive with per-entry CRC32 integrity checks.
    ExportPortable {
        out: PathBuf,
        extras: Vec<PathBuf>,
    },
}

/// Asynchronous notifications emitted by [`super::ScannerBackend`] for toasts, dialogs, and redraws.
#[derive(Debug, Clone)]
pub enum BackendEvent {
    ToastInfo(String),
    ToastWarning(String),
    ToastError(String),
    NodeCreated(SceneNodeId),
    ViewportZoom(f32),
    NodeUpdated(SceneNodeId),
    CameraFrameUpdated,
}
