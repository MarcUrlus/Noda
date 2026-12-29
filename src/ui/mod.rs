pub mod anim;
pub mod color_lookup;
pub mod color_picker;
pub mod graphview;
pub mod grouping;
pub mod params;
pub mod preferences;
pub mod project_settings;
pub mod retime;
pub mod roto;
pub mod roto_brush;
pub mod shelf;
pub mod theme;
pub mod timeline;
pub mod vdb;
pub mod viewer;
pub mod viewport3d;

use std::path::PathBuf;

use crate::engine::{CameraExportKind, TrackDirection, TrackExportKind};
use crate::model::{NodeId, NodeKind};

/// A colour swatch waiting for a viewer pixel or region sample.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColorPickerTarget {
    pub node: NodeId,
    pub key: String,
}

#[derive(Clone, Debug)]
pub enum Action {
    Select(NodeId),
    SelectMany(Vec<NodeId>),
    /// Clear both the app selection and GraphView's local copy. Empty-space
    /// clicks and marquees must not be re-selected by the next sync frame.
    DeselectAll,
    /// Explicitly feed a node's output into the active Viewer node.
    SendToViewer(NodeId),
    /// Feed a graph node into a Viewer node's A (0) or B (1) compare buffer.
    SetViewerInput(NodeId, usize, NodeId),
    SetViewerCompare(NodeId, bool),
    SetViewerWipe(NodeId, f32),
    /// Open or close the extra floating Viewer used as a control monitor.
    ToggleDuplicateViewer,
    CloseDuplicateViewer,
    Delete(NodeId),
    Duplicate(NodeId),
    /// Copy the current graph selection into Noda's internal node clipboard.
    CopyNodes,
    /// Paste the copied nodes with their centre at the graph cursor.
    PasteNodes,
    /// Create Nuke-style instances whose knobs stay linked to the source.
    CreateInstances(Vec<NodeId>),
    /// Break an instance's knob link, keeping its current values.
    DecloneInstance(NodeId),
    Disconnect(NodeId, usize),
    Connect(NodeId, NodeId, usize),
    /// Drop an existing node onto a connection: replace `from -> to` with
    /// `from -> inserted -> to`.
    InsertNodeIntoConnection(NodeId, NodeId, NodeId, usize),
    /// Shake a node left/right to pull it out of the tree while keeping the
    /// node itself on the canvas: `from -> shaken -> to` becomes `from -> to`,
    /// and the shaken node is left unconnected.
    ShakeDisconnect(NodeId),
    /// Add (+) or remove (-) one Switch input, clamped to 2..10.
    SwitchInput(NodeId, i32),
    /// Add (+) or remove (-) one 3D Scene Object socket, clamped to 2..16.
    SceneInput(NodeId, i32),
    /// Add (+) or remove (-) one MultiMerge FG socket, clamped to 1..10.
    MultiMergeInput(NodeId, i32),
    /// Toggle the selected node's bypass flag (B).
    ToggleBypass(NodeId),
    /// Exchange the Foreground and Background inputs (Shift+X).
    SwapForegroundBackground(NodeId),
    /// Analyse a Tracking2D or PlanarTracker node in one/both directions.
    Track(NodeId, TrackDirection),
    /// Seed Tracking2D from image features, then analyse in both directions.
    AutoTrack(NodeId),
    /// Create a keyed Transform node for matchmove or stabilisation.
    TrackTransformNode(NodeId, TrackExportKind),
    /// Solve 3D Camera Tracker and write the move to its CAM target.
    SolveCameraTracker(NodeId),
    /// Build a 3D Scene with the solved camera and a reference cube.
    BuildSolveValidationScene(NodeId),
    /// Cancel the background camera solve, if one is running.
    CancelCameraSolve,
    /// Export the stored camera solve snapshot in an interchange format.
    ExportCameraSolve(NodeId, CameraExportKind),
    AddNodeAuto(NodeKind),
    AddOfx(String),
    /// Add an instance of a saved `.custools` custom tool.
    AddCustools(PathBuf),
    /// Add a saved custom tool at a graph-view world position.
    AddCustoolsAt(PathBuf, [f32; 2]),
    /// Replace the supplied selection with an instance of a saved custom tool.
    ExportCustools(Vec<NodeId>),
    /// Add a tool with its centre at the given world position, used by the
    /// node view's right-click menu so the node lands where the user pointed.
    AddNodeAt(NodeKind, [f32; 2]),
    AddOfxAt(String, [f32; 2]),
    /// Create a Backdrop around the supplied nodes and move them with it.
    AddBackdrop(Vec<NodeId>),
    /// Close a Backdrop into a single `G_` group tile, or open it again. The
    /// arrow in the frame's title bar and the inspector both route here.
    SetBackdropCollapsed(NodeId, bool),
    /// Hide or restore the thumbnail of a source node such as File In. The
    /// image itself stays connected and renderable; only the graph box shrinks.
    SetPreviewCollapsed(NodeId, bool),
    RenderCurrent,
    /// Render one frame of a specific FileOut, used by the inspector button so
    /// it can never write a different output node than the one being edited.
    RenderNode(NodeId),
    /// Render the selected Timeline range. The inspector passes its own
    /// FileOut so Range cannot silently target a different output node.
    RenderRange(Option<NodeId>),
    CancelRender,
    CancelTrack,
    /// Undo/redo the last 32 project edits. Selection and playhead changes are
    /// deliberately not recorded as edits.
    Undo,
    Redo,
    NewProject,
    OpenProject,
    /// Reopen a project straight from the File › Open Recent submenu.
    OpenRecentProject(std::path::PathBuf),
    /// Empty the Open Recent submenu and persist the change.
    ClearRecentProjects,
    ImportMedia,
    /// Offer to treat a selected still as the first frame of an image sequence.
    /// The flag is true when the user pressed the inspector's manual Seq button.
    DetectSequence(NodeId, String, bool),
    /// Create one Channels Manager per logical EXR pass of a FileIn clip,
    /// connected to that FileIn and stacked to its right.
    CreateChannelManagers(NodeId),
    /// Build 1/2, 1/4 and 1/8 proxies for a File In still in the background.
    BuildFileProxies(NodeId),
    /// Rename a graph node from the double-click title editor.
    RenameNode(NodeId, String),
    /// Store the current static parameter values of one node under a name.
    SaveNodePreset(NodeId, String),
    /// Restore a named parameter snapshot onto one node.
    LoadNodePreset(NodeId, String),
    /// Remove a named snapshot from the shared preset library.
    DeleteNodePreset(String, String),
    /// Set the persisted tool shelf icon multiplier (1.0–3.0).
    SetToolIconScale(f32),
    /// Move the playhead to the previous or next key of one parameter and
    /// select that key in the Dope Sheet / Curve Editor.
    GoToKey(NodeId, String, i32),
    /// Arm the viewer eyedropper for one colour parameter.
    PickColor(NodeId, String),
    /// Write a sampled viewer pixel or region average into the armed swatch.
    ApplyPickedColor(NodeId, String, [f32; 4]),
    CancelColorPick,
    /// Arm the viewer to pick a Cryptomatte object under the cursor.
    PickCrypto(NodeId),
    /// Add the object found at a normalised viewer position to the selection.
    ApplyCryptoPick(NodeId, [f32; 2]),
    SaveProject,
    SaveProjectAs,
    /// Open the application preferences window from the Edit menu.
    OpenPreferences,
    Quit,
}
