use serde::{Deserialize, Serialize};

use crate::context::LogicalRect;

/// Visual primitive rendered on Waypilot's click-through layer-shell overlay.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AnnotationKind {
    /// Pulsing target ring highlighting an interactive control.
    Ring,
    /// One-shot supervised menu navigation awaiting explicit approval.
    MenuPreview,
    /// Directional pointer arrow aimed at the target control center.
    Arrow { from_offset: (f64, f64) },
    /// Numbered step indicator badge.
    StepBadge { step_number: u32 },
}

/// A single grounded visual cue anchored in monitor-local logical coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Annotation {
    pub id: String,
    pub label: String,
    pub target_bounds: LogicalRect,
    pub confidence: f32,
    pub kind: AnnotationKind,
}

/// One step in a progressive software walkthrough.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GuidanceStep {
    pub index: u32,
    pub instruction: String,
    pub rationale: String,
    pub annotations: Vec<Annotation>,
    /// Private, snapshot-relative guidance. Never publish as desktop annotations.
    #[serde(skip)]
    pub snapshot_target: Option<crate::snapshot::SnapshotTarget>,
}

/// Structured guidance response produced by an inference provider or offline demo.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GuidancePlan {
    pub summary: String,
    pub provider_label: String,
    pub steps: Vec<GuidanceStep>,
}
