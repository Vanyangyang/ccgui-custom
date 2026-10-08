//! Explicit workbench wire contracts. No arbitrary transport or executable route.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiError {
    pub code: String,
    pub retryable: bool,
    pub outcome_unknown: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ApiReply {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<ApiError>,
}

impl ApiReply {
    pub fn success(data: Value) -> Self {
        Self {
            ok: true,
            data: Some(data),
            error: None,
        }
    }
    pub fn failure(
        code: &str,
        retryable: bool,
        outcome_unknown: bool,
        request_id: Option<&str>,
    ) -> Self {
        Self {
            ok: false,
            data: None,
            error: Some(ApiError {
                code: code.into(),
                retryable,
                outcome_unknown,
                request_id: request_id.map(str::to_owned),
            }),
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkbenchRead {
    // Empty struct variants enforce deny_unknown_fields for no-argument reads.
    Projects {},
    Records {
        #[serde(rename = "projectId")]
        project_id: String,
        query: Option<String>,
        status: Option<String>,
        #[serde(rename = "includeArchived")]
        include_archived: Option<bool>,
    },
    Objects {
        #[serde(rename = "projectId")]
        project_id: String,
    },
    Record {
        #[serde(rename = "projectId")]
        project_id: String,
        id: String,
    },
    History {
        #[serde(rename = "projectId")]
        project_id: String,
        id: String,
    },
    Canvas {},
    Sigils {},
    Sigil {
        id: String,
    },
    BubbleEvents {
        #[serde(default)]
        since: u64,
    },
    MutationStatus {
        #[serde(rename = "requestId")]
        request_id: String,
    },
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkbenchMutation {
    PutRecord {
        #[serde(rename = "requestId")]
        request_id: String,
        #[serde(rename = "projectId")]
        project_id: String,
        id: String,
        #[serde(rename = "expectedRevision")]
        expected_revision: u64,
        fields: RecordFields,
    },
    CanvasBatch {
        #[serde(rename = "requestId")]
        request_id: String,
        reads: Vec<CanvasRead>,
        operations: Vec<CanvasOperation>,
    },
    SigilCreate {
        #[serde(rename = "requestId")]
        request_id: String,
        plan: SigilPlan,
    },
    SigilPutPlan {
        #[serde(rename = "requestId")]
        request_id: String,
        #[serde(rename = "sigilId")]
        sigil_id: String,
        #[serde(rename = "expectedRevision")]
        expected_revision: u64,
        plan: SigilPlan,
    },
    BubbleCreate {
        #[serde(rename = "requestId")]
        request_id: String,
        fields: BubbleFields,
    },
    /// Claim executor on a running Sigil through ClientWrite (paired remote OK).
    SigilClaim {
        #[serde(rename = "requestId")]
        request_id: String,
        #[serde(rename = "sigilId")]
        sigil_id: String,
        #[serde(default)]
        label: String,
    },
    /// Begin a step before edits; advances a claimed run.
    SigilStartStep {
        #[serde(rename = "requestId")]
        request_id: String,
        #[serde(rename = "sigilId")]
        sigil_id: String,
        #[serde(rename = "stepId")]
        step_id: String,
        #[serde(default, rename = "executorEpoch", skip_serializing_if = "Option::is_none")]
        executor_epoch: Option<u64>,
    },
    /// Report a step finished; Spellcast runs checks afterwards.
    SigilReportStep {
        #[serde(rename = "requestId")]
        request_id: String,
        #[serde(rename = "sigilId")]
        sigil_id: String,
        #[serde(rename = "stepId")]
        step_id: String,
        #[serde(default, rename = "executorEpoch", skip_serializing_if = "Option::is_none")]
        executor_epoch: Option<u64>,
        #[serde(default)]
        summary: String,
        #[serde(default)]
        evidence: Vec<String>,
    },
    /// Freeze and autonomously start a ClientWrite-authored draft (sigil_run).
    SigilExecute {
        #[serde(rename = "requestId")]
        request_id: String,
        #[serde(rename = "sigilId")]
        sigil_id: String,
        #[serde(rename = "expectedRevision")]
        expected_revision: u64,
    },
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecordFields {
    pub title: String,
    pub goal: String,
    pub scope: String,
    pub status: RecordStatus,
    pub result: String,
    pub boundaries: String,
    pub next_step: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub object_id: Option<String>,
    pub references: Vec<Reference>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordStatus {
    Planned,
    Active,
    Blocked,
    Done,
    Cancelled,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Reference {
    pub label: String,
    pub uri: String,
    pub version: String,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum TargetKind {
    Content,
    Presentation,
    Composition,
    Annotation,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CanvasRead {
    pub kind: TargetKind,
    pub id: String,
    pub revision: u64,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum NativeContent {
    Text {
        #[serde(default)]
        title: String,
        text: String,
    },
    Image {
        #[serde(default)]
        title: String,
        src: String,
        #[serde(default)]
        alt: String,
    },
    Shape {
        #[serde(default)]
        title: String,
        shape: Shape,
        fill: String,
        #[serde(default)]
        text: String,
    },
    WorkRecord {
        project_id: String,
        record_id: String,
    },
    Sigil {
        sigil_id: String,
    },
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    Rect,
    Ellipse,
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Appearance {
    Plain,
    Card,
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Arrangement {
    Free,
    SideBySide,
    FigureCaption,
    Sequence,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PlacementFields {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub y: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_scale: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub z: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub appearance: Option<Appearance>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub removed: Option<bool>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ContentFields {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub src: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fill: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Anchor {
    pub object_id: String,
    pub content_revision: u64,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum CanvasOperation {
    Create {
        id: String,
        content: NativeContent,
        #[serde(default)]
        placement: PlacementFields,
    },
    PatchContent {
        id: String,
        expected_revision: u64,
        fields: ContentFields,
    },
    Place {
        id: String,
        expected_revision: u64,
        fields: PlacementFields,
    },
    Compose {
        id: String,
        expected_revision: u64,
        #[serde(default)]
        title: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        arrangement: Option<Arrangement>,
        members: Vec<String>,
    },
    Annotate {
        id: String,
        expected_revision: u64,
        anchor: Anchor,
        text: String,
    },
    RemoveAnnotation {
        id: String,
        expected_revision: u64,
        removed: bool,
    },
    Ungroup {
        id: String,
        expected_revision: u64,
    },
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SigilLocation {
    Worktree,
    InPlace,
}
impl Default for SigilLocation {
    fn default() -> Self {
        Self::Worktree
    }
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SigilPlan {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub goal: String,
    #[serde(default)]
    pub repository: String,
    #[serde(default)]
    pub base_ref: String,
    #[serde(default)]
    pub location: SigilLocation,
    #[serde(default)]
    pub worktree_path: String,
    #[serde(default)]
    pub materials: Vec<Anchor>,
    #[serde(default)]
    pub open_questions: Vec<String>,
    #[serde(default)]
    pub steps: Vec<SigilStep>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SigilStep {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub instructions: String,
    #[serde(default)]
    pub inputs: Vec<String>,
    #[serde(default)]
    pub scope: Vec<String>,
    #[serde(default)]
    pub checks: Vec<SigilCheck>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub stop_when: Vec<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SigilCheck {
    Command {
        label: String,
        argv: Vec<String>,
        timeout_s: u32,
    },
    Manual {
        label: String,
        #[serde(default)]
        description: String,
    },
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BubbleFields {
    pub tease: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shape: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
}

pub fn valid_local_id(id: &str) -> bool {
    super::super::valid_id(id)
}
pub fn valid_project_id(id: &str) -> bool {
    super::super::valid_project_id(id)
}
pub fn valid_canvas_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 160
        && id != "."
        && id != ".."
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':' | b'.'))
}
pub fn valid_sigil_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 40
        && !id.starts_with('-')
        && !id.ends_with('-')
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}
pub fn valid_request_id(id: &str) -> bool {
    id.len() <= 120 && valid_canvas_id(id)
}
fn text(value: &str, max_chars: usize) -> bool {
    value.chars().count() <= max_chars && !value.contains('\0')
}
pub fn safe_image(src: &str) -> bool {
    use base64::Engine;
    let Some((mime, data)) = src
        .strip_prefix("data:")
        .and_then(|value| value.split_once(";base64,"))
    else {
        return false;
    };
    matches!(mime, "image/png" | "image/jpeg" | "image/webp")
        && !data.is_empty()
        && data.len() <= 2 * 1024 * 1024
        && base64::engine::general_purpose::STANDARD
            .decode(data)
            .is_ok()
}
fn fill(value: &str) -> bool {
    value
        .strip_prefix('#')
        .is_some_and(|hex| matches!(hex.len(), 3 | 6) && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}
fn placement(fields: &PlacementFields) -> bool {
    [fields.x, fields.y]
        .into_iter()
        .flatten()
        .all(|n| n.is_finite() && n.abs() <= 1_000_000.0)
        && [fields.width, fields.height]
            .into_iter()
            .flatten()
            .all(|n| n.is_finite() && (48.0..=2400.0).contains(&n))
        && fields
            .content_scale
            .map_or(true, |n| n.is_finite() && (0.01..=100.0).contains(&n))
        && fields.z.map_or(true, |n| n.abs_diff(0) <= 1_000_000)
}
impl NativeContent {
    fn valid(&self) -> bool {
        match self {
            Self::Text { title, text: body } => {
                text(title, 160) && !body.trim().is_empty() && text(body, 64_000)
            }
            Self::Image { title, src, alt } => {
                text(title, 160) && text(alt, 4_000) && safe_image(src)
            }
            Self::Shape {
                title,
                fill: color,
                text: body,
                ..
            } => text(title, 160) && text(body, 4_000) && fill(color),
            Self::WorkRecord {
                project_id,
                record_id,
            } => valid_project_id(project_id) && valid_local_id(record_id),
            Self::Sigil { sigil_id } => valid_sigil_id(sigil_id),
        }
    }
}
impl SigilPlan {
    pub fn valid(&self) -> bool {
        let mut ids = HashSet::new();
        self.steps.len() <= 64
            && self.materials.len() <= 128
            && self.open_questions.len() <= 128
            && text(&self.title, 512)
            && text(&self.goal, 32_000)
            && [&self.repository, &self.worktree_path, &self.base_ref]
                .into_iter()
                .all(|s| text(s, 2048) && !s.chars().any(char::is_control))
            && self
                .materials
                .iter()
                .all(|a| valid_canvas_id(&a.object_id) && a.content_revision > 0)
            && self.open_questions.iter().all(|s| text(s, 4000))
            && self.steps.iter().all(|step| {
                valid_sigil_id(&step.id)
                    && ids.insert(&step.id)
                    && text(&step.title, 512)
                    && text(&step.instructions, 32_000)
                    && [&step.inputs, &step.scope, &step.depends_on, &step.stop_when]
                        .into_iter()
                        .all(|v| v.len() <= 128 && v.iter().all(|s| text(s, 4000)))
                    && step.checks.len() <= 64
                    && step.checks.iter().all(|c| match c {
                        SigilCheck::Command {
                            label,
                            argv,
                            timeout_s,
                        } => {
                            text(label, 512)
                                && !argv.is_empty()
                                && argv.len() <= 128
                                && argv.iter().all(|s| text(s, 4000))
                                && *timeout_s > 0
                                && *timeout_s <= 3600
                        }
                        SigilCheck::Manual { label, description } => {
                            text(label, 512) && text(description, 4000)
                        }
                    })
            })
    }
}
impl WorkbenchMutation {
    pub fn request_id(&self) -> &str {
        match self {
            Self::PutRecord { request_id, .. }
            | Self::CanvasBatch { request_id, .. }
            | Self::SigilCreate { request_id, .. }
            | Self::SigilPutPlan { request_id, .. }
            | Self::BubbleCreate { request_id, .. }
            | Self::SigilClaim { request_id, .. }
            | Self::SigilStartStep { request_id, .. }
            | Self::SigilReportStep { request_id, .. }
            | Self::SigilExecute { request_id, .. } => request_id,
        }
    }
    pub fn is_delegated(&self) -> bool {
        matches!(
            self,
            Self::PutRecord { .. }
                | Self::SigilCreate { .. }
                | Self::SigilPutPlan { .. }
                | Self::SigilClaim { .. }
                | Self::SigilStartStep { .. }
                | Self::SigilReportStep { .. }
                | Self::SigilExecute { .. }
        )
    }
    pub fn valid(&self) -> bool {
        if !valid_request_id(self.request_id()) {
            return false;
        }
        match self {
            Self::PutRecord {
                project_id,
                id,
                fields,
                ..
            } => {
                valid_project_id(project_id)
                    && valid_local_id(id)
                    && !fields.title.trim().is_empty()
                    && text(&fields.title, 512)
                    && [
                        &fields.goal,
                        &fields.scope,
                        &fields.result,
                        &fields.boundaries,
                        &fields.next_step,
                    ]
                    .into_iter()
                    .all(|s| s.len() <= 32 * 1024 && !s.contains('\0'))
                    && fields.object_id.as_deref().map_or(true, valid_local_id)
                    && fields.references.len() <= 128
                    && fields
                        .references
                        .iter()
                        .all(|r| text(&r.label, 512) && text(&r.uri, 4096) && text(&r.version, 512))
            }
            Self::CanvasBatch {
                reads, operations, ..
            } => {
                let mut read_keys = HashSet::new();
                reads.len() <= 128
                    && !operations.is_empty()
                    && operations.len() <= 64
                    && reads
                        .iter()
                        .all(|r| valid_canvas_id(&r.id) && read_keys.insert((r.kind, &r.id)))
                    && operations.iter().all(|op| match op {
                        CanvasOperation::Create {
                            id,
                            content,
                            placement: p,
                        } => valid_canvas_id(id) && content.valid() && placement(p),
                        CanvasOperation::PatchContent {
                            id,
                            expected_revision,
                            fields,
                        } => {
                            valid_canvas_id(id)
                                && *expected_revision > 0
                                && (fields.title.is_some()
                                    || fields.text.is_some()
                                    || fields.src.is_some()
                                    || fields.alt.is_some()
                                    || fields.fill.is_some())
                                && fields.title.as_deref().map_or(true, |s| text(s, 160))
                                && fields.text.as_deref().map_or(true, |s| text(s, 64_000))
                                && fields.src.as_deref().map_or(true, safe_image)
                                && fields.alt.as_deref().map_or(true, |s| text(s, 4_000))
                                && fields.fill.as_deref().map_or(true, fill)
                        }
                        CanvasOperation::Place {
                            id,
                            expected_revision,
                            fields,
                        } => valid_canvas_id(id) && *expected_revision > 0 && placement(fields),
                        CanvasOperation::Compose {
                            id,
                            title,
                            description,
                            members,
                            ..
                        } => {
                            valid_canvas_id(id)
                                && text(title, 160)
                                && description.as_deref().map_or(true, |s| text(s, 4000))
                                && !members.is_empty()
                                && members.len() <= 64
                                && {
                                    let mut unique = HashSet::new();
                                    members
                                        .iter()
                                        .all(|s| s != id && valid_canvas_id(s) && unique.insert(s))
                                }
                        }
                        CanvasOperation::Annotate {
                            id,
                            anchor,
                            text: body,
                            ..
                        } => {
                            valid_canvas_id(id)
                                && valid_canvas_id(&anchor.object_id)
                                && anchor.content_revision > 0
                                && !body.trim().is_empty()
                                && text(body, 8000)
                        }
                        CanvasOperation::RemoveAnnotation {
                            id,
                            expected_revision,
                            ..
                        }
                        | CanvasOperation::Ungroup {
                            id,
                            expected_revision,
                        } => valid_canvas_id(id) && *expected_revision > 0,
                    })
            }
            Self::SigilCreate { plan, .. } => plan.valid(),
            Self::SigilPutPlan {
                sigil_id,
                expected_revision,
                plan,
                ..
            } => valid_sigil_id(sigil_id) && *expected_revision > 0 && plan.valid(),
            Self::BubbleCreate { fields, .. } => {
                !fields.tease.trim().is_empty()
                    && text(&fields.tease, 500)
                    && fields.title.as_deref().map_or(true, |s| text(s, 160))
                    && fields.body.as_deref().map_or(true, |s| text(s, 8000))
                    && fields.node_id.as_deref().map_or(true, valid_canvas_id)
                    && fields.kind.as_deref().map_or(true, |s| {
                        matches!(s, "idea" | "question" | "risk" | "action" | "insight")
                    })
                    && fields.shape.as_deref().map_or(true, |s| {
                        matches!(s, "orb" | "pill" | "card" | "sticky" | "speech" | "code")
                    })
                    && fields
                        .size
                        .as_deref()
                        .map_or(true, |s| matches!(s, "whisper" | "note" | "flare"))
            }
            Self::SigilClaim {
                sigil_id,
                label,
                ..
            } => valid_sigil_id(sigil_id) && label.chars().count() <= 160 && !label.contains('\0'),
            Self::SigilStartStep {
                sigil_id, step_id, ..
            } => valid_sigil_id(sigil_id) && valid_local_id(step_id),
            Self::SigilReportStep {
                sigil_id,
                step_id,
                summary,
                evidence,
                ..
            } => {
                valid_sigil_id(sigil_id)
                    && valid_local_id(step_id)
                    && summary.chars().count() <= 4_000
                    && !summary.contains('\0')
                    && evidence.len() <= 16
                    && evidence.iter().all(|item| item.chars().count() <= 1_000 && !item.contains('\0'))
            }
            Self::SigilExecute { sigil_id, .. } => valid_sigil_id(sigil_id),
        }
    }
}

// Incoming projections ignore unknown/provenance fields, including complete private
// subtrees, without deserializing them into ChatMessage or arbitrary Value objects.
#[derive(Debug, Deserialize, Serialize)]
pub struct ProjectSummary {
    pub id: String,
    pub name: String,
    pub revision: u64,
    pub archived: bool,
}
#[derive(Debug, Deserialize, Serialize)]
pub struct BoardView {
    pub canvas: CanvasView,
    #[serde(default)]
    pub nodes: Vec<NodeView>,
    #[serde(default)]
    pub replies: Vec<ReplyView>,
}
#[derive(Debug, Deserialize, Serialize)]
pub struct CanvasView {
    pub revision: u64,
    pub objects: Vec<ObjectView>,
    pub items: Vec<PlacementView>,
    pub compositions: Vec<CompositionView>,
    pub annotations: Vec<AnnotationView>,
}
#[derive(Debug, Deserialize, Serialize)]
pub struct ObjectView {
    pub id: String,
    pub content_revision: u64,
    pub content: ContentView,
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentView {
    Node {
        id: String,
    },
    Reply {
        id: String,
    },
    WorkRecord {
        project_id: String,
        record_id: String,
    },
    Sigil {
        sigil_id: String,
    },
    Text {
        title: String,
        text: String,
    },
    Image {
        title: String,
        src: String,
        alt: String,
    },
    Shape {
        title: String,
        shape: Shape,
        fill: String,
        text: String,
    },
    SourceTable {},
    SourceSkeleton {},
    Block {},
    #[serde(other)]
    Unsupported,
}
#[derive(Debug, Deserialize, Serialize)]
pub struct PlacementView {
    pub item_id: String,
    pub revision: u64,
    pub z: i32,
    pub removed: bool,
    pub delete_locked: bool,
    pub appearance: Appearance,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub content_scale: f64,
}
#[derive(Debug, Deserialize, Serialize)]
pub struct CompositionView {
    pub id: String,
    pub revision: u64,
    pub title: String,
    pub description: String,
    pub arrangement: Arrangement,
    pub members: Vec<String>,
}
#[derive(Debug, Deserialize, Serialize)]
pub struct AnchorView {
    pub object_id: String,
    pub content_revision: u64,
}
#[derive(Debug, Deserialize, Serialize)]
pub struct AnnotationView {
    pub id: String,
    pub revision: u64,
    pub anchor: AnchorView,
    pub text: String,
    pub removed: bool,
    pub status: AnnotationStatus,
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AnnotationStatus {
    Pending,
    Handled,
}
#[derive(Debug, Deserialize, Serialize)]
pub struct NodeView {
    pub id: String,
    pub revision: u64,
    pub title: String,
    pub body: String,
    pub kind: String,
}
#[derive(Debug, Deserialize, Serialize)]
pub struct ReplyView {
    pub id: String,
    pub revision: u64,
    pub title: String,
    pub blocks: Vec<BlockView>,
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BlockView {
    Text {
        id: String,
        title: String,
        text: String,
    },
    Comparison {
        id: String,
    },
    Graph {
        id: String,
    },
    Sequence {
        id: String,
    },
    Artifact {
        id: String,
    },
    #[serde(other)]
    Unsupported,
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SigilState {
    Draft,
    Frozen,
    Running,
    Paused,
    Completed,
    Aborted,
    Archived,
}
#[derive(Debug, Deserialize, Serialize)]
pub struct SigilSummary {
    pub id: String,
    pub title: String,
    pub state: SigilState,
    pub revision: u64,
    pub steps: usize,
    pub updated_at_ms: u64,
}
#[derive(Debug)]
pub struct SigilViewRaw {
    pub id: String,
    pub plan: SigilPlanRead,
    pub state: SigilState,
    pub revision: u64,
    pub executor_epoch: Option<u64>,
}
// Only the public fencing counter crosses the workbench privacy projection.
#[derive(Debug, Deserialize)]
struct SigilRunFence {
    #[serde(default)]
    executor_epoch: Option<u64>,
}
// A plain struct projection skips unknown private subtrees with IgnoredAny.
// Avoid serde flatten, which would buffer unknown run/actor content internally.
impl<'de> Deserialize<'de> for SigilViewRaw {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Raw {
            id: String,
            state: SigilState,
            revision: u64,
            #[serde(default)]
            run: Option<SigilRunFence>,
            title: String,
            goal: String,
            repository: String,
            base_ref: String,
            location: SigilLocation,
            worktree_path: String,
            materials: Vec<AnchorView>,
            open_questions: Vec<String>,
            steps: Vec<SigilStepRead>,
        }
        let raw = Raw::deserialize(deserializer)?;
        Ok(Self {
            id: raw.id,
            state: raw.state,
            revision: raw.revision,
            executor_epoch: raw.run.and_then(|run| run.executor_epoch),
            plan: SigilPlanRead {
                title: raw.title,
                goal: raw.goal,
                repository: raw.repository,
                base_ref: raw.base_ref,
                location: raw.location,
                worktree_path: raw.worktree_path,
                materials: raw.materials,
                open_questions: raw.open_questions,
                steps: raw.steps,
            },
        })
    }
}
#[derive(Debug, Deserialize, Serialize)]
pub struct SigilPlanRead {
    pub title: String,
    pub goal: String,
    pub repository: String,
    pub base_ref: String,
    pub location: SigilLocation,
    pub worktree_path: String,
    pub materials: Vec<AnchorView>,
    pub open_questions: Vec<String>,
    pub steps: Vec<SigilStepRead>,
}
#[derive(Debug, Deserialize, Serialize)]
pub struct SigilStepRead {
    pub id: String,
    pub title: String,
    pub instructions: String,
    pub inputs: Vec<String>,
    pub scope: Vec<String>,
    pub checks: Vec<SigilCheck>,
    pub depends_on: Vec<String>,
    pub stop_when: Vec<String>,
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StepLight {
    Pending,
    Ready,
    Running,
    Verifying,
    Passed,
    DoneUnverified,
    Failed,
    NeedsYou,
    Skipped,
}
#[derive(Debug, Deserialize)]
pub struct SigilEnvelope {
    pub sigil: SigilViewRaw,
    pub lights: BTreeMap<String, StepLight>,
}
#[derive(Debug, Deserialize, Serialize)]
pub struct EventView {
    pub kind: String,
    pub seq: u64,
    pub at_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bubble_id: Option<String>,
}
#[derive(Debug, Deserialize, Serialize)]
pub struct EventsView {
    pub events: Vec<EventView>,
    pub last_seq: u64,
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BatchStatus {
    Applied,
    Proposed,
    Dismissed,
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetState {
    Ready,
    Conflict,
    Invalid,
    Protected,
}
#[derive(Debug, Deserialize, Serialize)]
pub struct TargetResult {
    pub kind: TargetKind,
    pub id: String,
    pub status: TargetState,
    pub expected_revision: Option<u64>,
    pub actual_revision: Option<u64>,
}
#[derive(Debug, Deserialize, Serialize)]
pub struct BatchResult {
    pub request_id: String,
    pub status: BatchStatus,
    pub targets: Vec<TargetResult>,
}
#[derive(Debug, Deserialize)]
pub struct RecordEnvelope {
    pub record: crate::spellcast::WorkRecord,
    #[serde(default)]
    pub replayed: bool,
}
#[derive(Debug, Deserialize)]
pub struct SigilMutationEnvelope {
    pub sigil_id: String,
    pub sigil: SigilViewRaw,
    pub created: bool,
    pub deleted: bool,
    pub replayed: bool,
}
#[derive(Debug, Deserialize)]
pub struct BubbleEnvelope {
    pub bubble: BubbleView,
    pub outcome: String,
    pub last_seq: u64,
}
#[derive(Debug, Deserialize, Serialize)]
pub struct BubbleView {
    pub id: String,
    pub node_id: Option<String>,
    pub tease: String,
    pub title: String,
    pub body: String,
    pub kind: String,
    pub size: String,
    pub shape: String,
}
