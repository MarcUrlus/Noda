use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

use super::node::NodeKind;
use super::param::{MaskPoint, Param, Value};

pub type NodeId = u64;

/// Null nodes are deliberately compact routing markers, not regular node boxes.
pub const NULL_NODE_SIZE: f32 = 21.0;

/// A Switch starts with two inputs. More can be added without an upper bound.
pub const SWITCH_MIN_INPUTS: usize = 2;

/// A ContactSheet starts with one clip. Every completed connection leaves a
/// fresh spare socket, so AOV clips can be added one at a time. The upper bound
/// keeps the socket fan-out and saved projects manageable.
pub const CONTACT_MIN_INPUTS: usize = 1;
/// AOV extraction can produce more than thirty passes on a deep EXR. Keep
/// enough sockets for one beauty clip plus a full layer list.
pub const CONTACT_MAX_INPUTS: usize = 64;

/// A 3D Scene hub gathers plane objects, transforms and cameras. Like Fusion's
/// 3D merge it has no fixed object count, but the graph needs a bound for both
/// the socket layout and the inspector controls. Slot 0 is the dedicated CAM
/// socket: it has a stable index so growing the object list can never move a
/// camera connection. The remaining slots are Object 1…N.
pub const SCENE_MIN_INPUTS: usize = 2;
pub const SCENE_MAX_INPUTS: usize = 16;
pub const SCENE_CAM_SLOT: usize = 0;
pub const SCENE_OBJECT_START: usize = 1;

/// MultiMerge keeps BG at slot 0, then stores each foreground as a pair:
/// FG0, Mask0, FG1, Mask1 … up to ten pairs. There is no separate global Mask;
/// the first numbered matte is already Mask0. Growing the list appends a whole
/// pair, so a matte can never be separated from its foreground.
pub const MULTIMERGE_MIN_FOREGROUNDS: usize = 1;
pub const MULTIMERGE_MAX_FOREGROUNDS: usize = 10;
pub const MULTIMERGE_BG_SLOT: usize = 0;
pub const MULTIMERGE_FG_START: usize = 1;
pub const MULTIMERGE_PAIR_STRIDE: usize = 2;
pub const MULTIMERGE_MIN_INPUTS: usize = MULTIMERGE_FG_START + MULTIMERGE_PAIR_STRIDE;
pub const MULTIMERGE_MAX_INPUTS: usize =
    MULTIMERGE_FG_START + MULTIMERGE_PAIR_STRIDE * MULTIMERGE_MAX_FOREGROUNDS;

/// Slot of foreground `index`.
pub fn multimerge_fg_slot(index: usize) -> usize {
    MULTIMERGE_FG_START + index * MULTIMERGE_PAIR_STRIDE
}

/// Slot of the matte belonging to foreground `index`.
pub fn multimerge_fg_mask_slot(index: usize) -> usize {
    multimerge_fg_slot(index) + 1
}

/// Total slot count for a MultiMerge with `foregrounds` foreground pairs.
pub fn multimerge_slot_count(foregrounds: usize) -> usize {
    MULTIMERGE_FG_START + foregrounds * MULTIMERGE_PAIR_STRIDE
}

/// 3D Model has one data socket: the 3D Material used to override the GLB's
/// own metallic/roughness material. Keeping the index named means the compiler
/// and scripting never need to know the socket's visual position.
pub const MODEL_MATERIAL_SLOT: usize = 0;

/// 3D Text carries the same single data socket: a 3D Material that replaces the
/// node's flat colour with a full PBR description, including its image
/// channels. The text mesh ships automatic UVs, so those plates have a frame
/// to sample.
pub const TEXT_MATERIAL_SLOT: usize = 0;

/// 3D Material's five data sockets. Each one is an optional image that drives
/// one channel of the PBR material; the matching parameter is greyed out while
/// an image is connected. The indexes are stable so saved projects keep their
/// wiring when a channel is added.
pub const MATERIAL_HEIGHT_SLOT: usize = 0;
pub const MATERIAL_COLOR_SLOT: usize = 1;
pub const MATERIAL_METAL_SLOT: usize = 2;
pub const MATERIAL_ROUGH_SLOT: usize = 3;
pub const MATERIAL_CUTOFF_SLOT: usize = 4;
/// How many sockets a 3D Material always has.
pub const MATERIAL_INPUT_COUNT: usize = 5;

/// A collapsed Backdrop stops being a frame and becomes a single node box, the
/// way a Nuke Group reads as one tile. The box is wide enough for the `G_`
/// title plus the open/close arrow.
pub const GROUP_NODE_WIDTH: f32 = 172.0;
pub const GROUP_NODE_HEIGHT: f32 = 34.0;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Node {
    pub id: NodeId,
    pub kind: NodeKind,
    pub name: String,
    pub pos: [f32; 2],
    pub params: Vec<Param>,
    /// One slot per input, in `NodeKind::inputs()` order.
    pub inputs: Vec<Option<NodeId>>,
    #[serde(default)]
    pub bypass: bool,
    /// A Backdrop that is closed into a group. Its frame keeps its position
    /// and size; only what is drawn changes, so reopening restores the frame
    /// exactly where the artist left it.
    #[serde(default)]
    pub collapsed: bool,
    /// A source node whose thumbnail is hidden in the Node Graph. The node
    /// keeps its image and its output; only the preview box is folded away,
    /// which avoids re-uploading a plate that is not being inspected.
    #[serde(default)]
    pub preview_collapsed: bool,
    /// Contents frozen at the moment the frame was closed. Membership is a
    /// snapshot rather than a live hit test: a group must not gain or lose
    /// nodes while it is being dragged around the canvas.
    #[serde(default)]
    pub members: Vec<NodeId>,
    /// Nuke-style instance (clone): the node keeps its own position, name and
    /// input wires, but its knobs are shared with the node it points at. An
    /// edit made here is propagated to the master and every sibling instance.
    #[serde(default)]
    pub instance_of: Option<NodeId>,
}

impl Node {
    pub fn new(id: NodeId, kind: NodeKind, name: String, pos: [f32; 2]) -> Self {
        Node {
            id,
            kind,
            name,
            pos,
            params: kind.default_params(),
            inputs: vec![None; kind.inputs().len()],
            bypass: false,
            collapsed: false,
            preview_collapsed: false,
            members: Vec::new(),
            instance_of: None,
        }
    }

    /// True when this node is a Backdrop currently drawn as a group tile.
    pub fn is_collapsed_group(&self) -> bool {
        self.kind == NodeKind::Backdrop && self.collapsed
    }

    /// Title of a collapsed group: `G_` followed by the label the artist typed
    /// on the frame, or the node name when the label is empty. A Backdrop added
    /// from the shelf keeps the placeholder label `Backdrop`; fall back to the
    /// numbered node name there too, so the default tile reads `G_Backdrop1`.
    /// The prefix is never doubled, so renaming to `G_Keying` keeps its title.
    pub fn group_title(&self) -> String {
        let label = self.t("label");
        let label = label.trim();
        let raw = if label.is_empty() || label == "Backdrop" {
            self.name.trim()
        } else {
            label
        };
        let raw = raw.lines().next().unwrap_or("").trim();
        if raw.is_empty() {
            return "G_Group".to_string();
        }
        if raw.to_ascii_uppercase().starts_with("G_") {
            raw.to_string()
        } else {
            format!("G_{raw}")
        }
    }

    /// Full extent of a Backdrop frame, regardless of its collapsed state.
    /// Collapsing never rewrites the size parameters, so this is what the
    /// frame restores to when it is opened again.
    pub fn frame_size(&self) -> [f32; 2] {
        [self.f("width").max(120.0), self.f("height").max(100.0)]
    }

    /// Clone with every parameter resolved to its value at `frame`.
    ///
    /// The renderer now uses `script::eval_node` so expressions and animation
    /// resolve together, but this remains useful for tools and tests that only
    /// need to bake keyframes.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn at_frame(&self, frame: i32) -> Node {
        let mut out = self.clone();
        for p in &mut out.params {
            if p.is_animated() {
                p.value = p.value_at(frame as f32);
            }
        }
        out
    }

    /// Natron's script names are accepted alongside Noda's snake_case keys.
    /// This keeps translated projects and expression snippets readable while
    /// preserving the existing on-disk format.
    fn canonical_param_key(key: &str) -> &str {
        match key {
            "firstFrame" => "frame",
            "rowsColumns" => "rows_columns",
            "frameRange" => "frame_range",
            "frameRangeAbsolute" => "absolute",
            "selectionInput" => "selection_input",
            "selectionFrame" => "selection_frame",
            "multiChannel" => "multi_channel",
            "blurSize" => "blur_size",
            "erodeSize" => "erode_size",
            "maskInvert" => "mask_invert",
            "unpremultUV" => "unpremult_uv",
            "projectFilename" => "project",
            "outputNode" => "output_node",
            "writeNode" => "write_node",
            "onError" => "on_error",
            _ => key,
        }
    }

    pub fn param(&self, key: &str) -> Option<&Param> {
        let key = Self::canonical_param_key(key);
        self.params.iter().find(|p| p.key == key)
    }
    pub fn param_mut(&mut self, key: &str) -> Option<&mut Param> {
        let key = Self::canonical_param_key(key);
        self.params.iter_mut().find(|p| p.key == key)
    }
    pub fn f(&self, key: &str) -> f32 {
        self.param(key).map(|p| p.value.as_f32()).unwrap_or(0.0)
    }
    /// Float accessor for parameters added after existing comps were saved.
    pub fn f_or(&self, key: &str, default: f32) -> f32 {
        self.param(key).map(|p| p.value.as_f32()).unwrap_or(default)
    }
    pub fn i(&self, key: &str) -> i32 {
        self.param(key).map(|p| p.value.as_i32()).unwrap_or(0)
    }
    pub fn b(&self, key: &str) -> bool {
        self.param(key).map(|p| p.value.as_bool()).unwrap_or(false)
    }
    pub fn c(&self, key: &str) -> [f32; 4] {
        self.param(key)
            .map(|p| p.value.as_color())
            .unwrap_or([0.0, 0.0, 0.0, 1.0])
    }
    pub fn v2(&self, key: &str) -> [f32; 2] {
        self.param(key)
            .map(|p| p.value.as_vec2())
            .unwrap_or([0.0, 0.0])
    }
    pub fn e(&self, key: &str) -> usize {
        self.param(key).map(|p| p.value.as_i32() as usize).unwrap_or(0)
    }
    pub fn t(&self, key: &str) -> String {
        self.param(key).map(|p| p.value.as_text()).unwrap_or_default()
    }
    pub fn points(&self, key: &str) -> Vec<MaskPoint> {
        match self.param(key).map(|p| &p.value) {
            Some(Value::Points(v)) => v.clone(),
            _ => Vec::new(),
        }
    }
    pub fn set_f(&mut self, key: &str, v: f32) {
        if let Some(p) = self.param_mut(key) {
            p.value = super::param::Value::Float(v);
        }
    }
    pub fn set_text(&mut self, key: &str, v: &str) {
        if let Some(p) = self.param_mut(key) {
            p.value = super::param::Value::Text(v.to_string());
        }
    }
    pub fn set_vec2(&mut self, key: &str, v: [f32; 2]) {
        if let Some(p) = self.param_mut(key) {
            p.value = Value::Vec2(v);
        }
    }
    pub fn set_points(&mut self, key: &str, v: Vec<MaskPoint>) {
        if let Some(p) = self.param_mut(key) {
            p.value = Value::Points(v);
        }
    }

    /// Input captions in slot order. Switch, ContactSheet, MultiMerge and 3D
    /// Scene captions follow their live slot count; all other kinds use the
    /// static definition.
    pub fn input_labels(&self) -> Vec<String> {
        match self.kind {
            NodeKind::Switch => (0..self.inputs.len())
                .map(|i| format!("Input {i}"))
                .collect(),
            NodeKind::ContactSheet => (0..self.inputs.len())
                .map(|i| format!("Input {}", i + 1))
                .collect(),
            NodeKind::MultiMerge => {
                let mut labels = vec!["Background".to_string()];
                let foregrounds = crate::model::multimerge_foreground_count(self.inputs.len());
                for i in 0..foregrounds {
                    labels.push(format!("FG{i}"));
                    labels.push(format!("Mask{i}"));
                }
                labels
            }
            NodeKind::Scene3D => std::iter::once("CAM".to_string())
                .chain(
                    (SCENE_OBJECT_START..self.inputs.len())
                        .map(|i| format!("Object {}", i - SCENE_OBJECT_START + 1)),
                )
                .collect(),
            _ => self
                .kind
                .inputs()
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
        }
    }

    /// Resize a variadic input list. Switch clamps its selector to the new
    /// range; 3D Scene and ContactSheet have no selector, only growing slots.
    fn set_variadic_inputs(&mut self, count: usize) -> bool {
        let (min, max) = match self.kind {
            NodeKind::Switch => (SWITCH_MIN_INPUTS, usize::MAX),
            NodeKind::Scene3D => (SCENE_MIN_INPUTS, SCENE_MAX_INPUTS),
            NodeKind::ContactSheet => (CONTACT_MIN_INPUTS, CONTACT_MAX_INPUTS),
            _ => return false,
        };
        let wanted = count.clamp(min, max);
        if wanted == self.inputs.len() {
            return false;
        }
        self.inputs.resize(wanted, None);
        if self.kind == NodeKind::Switch {
            let last = wanted.saturating_sub(1).min(i32::MAX as usize) as i32;
            if let Some(p) = self.param_mut("which") {
                p.value = Value::Int(p.value.as_i32().clamp(0, last));
                for k in &mut p.keys {
                    k.value = Value::Int(k.value.as_i32().clamp(0, last));
                }
            }
        }
        true
    }

    /// Resize a Switch's input list, keeping the selector in range. Returns
    /// true when anything actually changed.
    pub fn set_switch_inputs(&mut self, count: usize) -> bool {
        if self.kind != NodeKind::Switch {
            return false;
        }
        self.set_variadic_inputs(count)
    }

    /// Resize a 3D Scene hub's object list. Returns true when anything changed.
    pub fn set_scene_inputs(&mut self, count: usize) -> bool {
        if self.kind != NodeKind::Scene3D {
            return false;
        }
        self.set_variadic_inputs(count)
    }

    /// Resize a ContactSheet's clip list. Returns true when anything changed.
    pub fn set_contact_inputs(&mut self, count: usize) -> bool {
        if self.kind != NodeKind::ContactSheet {
            return false;
        }
        self.set_variadic_inputs(count)
    }

    /// Resize a MultiMerge's foreground list. `foregrounds` is the number of
    /// FG/Mask pairs; BG always stays at slot 0.
    pub fn set_multimerge_inputs(&mut self, foregrounds: usize) -> bool {
        if self.kind != NodeKind::MultiMerge {
            return false;
        }
        let wanted = foregrounds.clamp(MULTIMERGE_MIN_FOREGROUNDS, MULTIMERGE_MAX_FOREGROUNDS);
        let count = multimerge_slot_count(wanted);
        if count == self.inputs.len() {
            return false;
        }
        self.inputs.resize(count, None);
        true
    }

    /// Size of the node box in graph space.
    pub fn size(&self) -> [f32; 2] {
        if self.kind == NodeKind::Null {
            [NULL_NODE_SIZE, NULL_NODE_SIZE]
        } else if self.kind == NodeKind::Switch {
            [180.0, 34.0]
        } else if self.kind == NodeKind::Speck {
            // Six inputs share the left edge. Give them room for readable
            // captions instead of stacking them inside a 34 px box.
            [150.0, 120.0]
        } else if self.kind == NodeKind::SpeckColor {
            [150.0, 56.0]
        } else if self.kind == NodeKind::MultiMerge {
            // One graph row per foreground socket. BG enters from the top and
            // the numbered mattes from the right, so neither needs a left-edge row.
            let foregrounds = crate::model::multimerge_foreground_count(self.inputs.len())
                .max(MULTIMERGE_MIN_FOREGROUNDS) as f32;
            [150.0, (20.0 * foregrounds).max(34.0)]
        } else if self.kind == NodeKind::Scene3D {
            // One graph row per object socket plus the CAM row. A hub shrunk
            // to one object stays close to the old 34 px tile; every added
            // object gives its left-edge socket its own row.
            let objects = self
                .inputs
                .len()
                .saturating_sub(SCENE_OBJECT_START)
                .max(1) as f32;
            [150.0, (20.0 * (objects + 1.0)).max(34.0)]
        } else if self.kind == NodeKind::Material3D {
            // Five data sockets share the left edge, so the tile grows one row
            // per socket exactly like a 3D Scene hub. Height sits with the
            // displacement controls, the other four drive PBR channels.
            let sockets = self.inputs.len().max(1) as f32;
            [150.0, (20.0 * sockets).max(34.0)]
        } else if self.kind == NodeKind::Backdrop {
            if self.collapsed {
                [GROUP_NODE_WIDTH, GROUP_NODE_HEIGHT]
            } else {
                self.frame_size()
            }
        } else if self.kind.shows_source_thumbnail() {
            if self.preview_collapsed {
                [150.0, 34.0]
            } else {
                [150.0, 96.0]
            }
        } else {
            [150.0, 34.0]
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Graph {
    pub nodes: Vec<Node>,
    pub next_id: NodeId,
    /// Last synchronised knob state per instance family, keyed by master id.
    /// Never saved: an instance family is always reconciled from the project
    /// itself when it is first edited after load or undo.
    #[serde(skip)]
    instance_baseline: HashMap<NodeId, String>,
}

impl Graph {
    pub fn new() -> Self {
        Graph {
            nodes: Vec::new(),
            next_id: 1,
            instance_baseline: HashMap::new(),
        }
    }

    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }
    pub fn node_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        self.nodes.iter_mut().find(|n| n.id == id)
    }
    pub fn by_name(&self, name: &str) -> Option<&Node> {
        self.nodes
            .iter()
            .find(|n| n.name.eq_ignore_ascii_case(name))
    }

    pub fn unique_name(&self, base: &str) -> String {
        let mut i = 1;
        loop {
            let candidate = format!("{}{}", base, i);
            if !self
                .nodes
                .iter()
                .any(|n| n.name.eq_ignore_ascii_case(&candidate))
            {
                return candidate;
            }
            i += 1;
        }
    }

    pub fn add_node(&mut self, kind: NodeKind, pos: [f32; 2]) -> NodeId {
        let name = self.unique_name(kind.display_name());
        self.add_node_named(kind, &name, pos)
    }

    pub fn add_node_named(&mut self, kind: NodeKind, name: &str, pos: [f32; 2]) -> NodeId {
        let id = self.next_id;
        self.next_id += 1;
        let base = if name.trim().is_empty() {
            kind.display_name().to_string()
        } else {
            name.trim().to_string()
        };
        let name = if self.by_name(&base).is_some() {
            self.unique_name(&base)
        } else {
            base
        };
        self.nodes.push(Node::new(id, kind, name, pos));
        id
    }

    /// True when the node shares its knobs with another node.
    pub fn is_instance(&self, id: NodeId) -> bool {
        self.node(id)
            .and_then(|n| n.instance_of)
            .is_some_and(|master| self.node(master).is_some())
    }

    /// Ultimate master of an instance chain. A stale marker (for example a
    /// saved project whose master was deleted by an older build) is ignored so
    /// the node is treated as an ordinary independent node.
    pub fn instance_master(&self, id: NodeId) -> Option<NodeId> {
        let mut current = id;
        let mut seen = HashSet::new();
        while let Some(next) = self.node(current).and_then(|n| n.instance_of) {
            if !seen.insert(current) || self.node(next).is_none() {
                return None;
            }
            current = next;
        }
        (current != id).then_some(current)
    }

    /// Detach an instance: it keeps the knobs it currently displays but stops
    /// following its master. Equivalent to Nuke's Declone.
    pub fn make_independent(&mut self, id: NodeId) -> bool {
        let Some(node) = self.node_mut(id) else {
            return false;
        };
        if node.instance_of.is_none() {
            return false;
        }
        node.instance_of = None;
        let masters: HashSet<NodeId> = self.nodes.iter().filter_map(|n| n.instance_of).collect();
        self.instance_baseline
            .retain(|master, _| masters.contains(master));
        true
    }

    /// Clone a node's knobs into a separate graph tile. The new node owns its
    /// position, name and input wires, but edits to any of its knobs are shared
    /// with the master and with every sibling instance.
    pub fn add_instance(&mut self, source: NodeId, at: [f32; 2]) -> Option<(NodeId, NodeId)> {
        let master = self.instance_master(source).unwrap_or(source);
        let mut clone = self.node(source)?.clone();
        let name = self.unique_name(&clone.name);
        clone.id = self.next_id;
        clone.name = name;
        clone.pos = at;
        clone.instance_of = Some(master);
        // A frame's frozen membership belongs to the original frame only.
        if clone.kind == NodeKind::Backdrop {
            clone.collapsed = false;
            clone.members.clear();
        }
        let new_id = clone.id;
        self.next_id += 1;
        self.nodes.push(clone);
        Some((new_id, master))
    }

    /// Copy nodes in graph order. Internal references are kept so pasting can
    /// rewire them; external references are kept as-is. Copies are always
    /// independent of any instance relationship the source may have had.
    pub fn copy_nodes(&self, ids: &[NodeId]) -> Vec<Node> {
        let wanted: HashSet<NodeId> = ids.iter().copied().collect();
        self.nodes
            .iter()
            .filter(|n| wanted.contains(&n.id))
            .cloned()
            .map(|mut n| {
                n.instance_of = None;
                if n.kind == NodeKind::Backdrop {
                    n.collapsed = false;
                    n.members.clear();
                }
                n
            })
            .collect()
    }

    /// Paste a previously copied node set with its centre at `at`. Nodes keep
    /// their knobs and wires inside the copied set; wires to nodes outside it
    /// are preserved when those nodes still exist in this graph.
    pub fn paste_nodes(&mut self, copied: &[Node], at: [f32; 2]) -> Vec<NodeId> {
        if copied.is_empty() {
            return Vec::new();
        }
        let centre = copied.iter().fold([0.0f32, 0.0f32], |acc, n| {
            [acc[0] + n.pos[0], acc[1] + n.pos[1]]
        });
        let centre = [centre[0] / copied.len() as f32, centre[1] / copied.len() as f32];
        let offset = [at[0] - centre[0], at[1] - centre[1]];
        let mut remap: HashMap<NodeId, NodeId> = HashMap::new();
        let mut new_ids = Vec::with_capacity(copied.len());
        for n in copied {
            let id = self.next_id;
            self.next_id += 1;
            remap.insert(n.id, id);
            new_ids.push(id);
        }
        for (n, new_id) in copied.iter().zip(new_ids.iter().copied()) {
            let mut node = n.clone();
            node.id = new_id;
            node.name = self.unique_name(&n.name);
            node.pos = [n.pos[0] + offset[0], n.pos[1] + offset[1]];
            node.instance_of = None;
            for slot in &mut node.inputs {
                if let Some(old) = *slot {
                    *slot = remap
                        .get(&old)
                        .copied()
                        .or_else(|| self.node(old).map(|_| old));
                }
            }
            self.nodes.push(node);
        }
        new_ids
    }

    /// Knob state shared by an instance family. Wires and node positions are
    /// deliberately excluded: an instance can sit anywhere and feed a
    /// different downstream branch while its knobs stay in sync.
    fn shared_state(node: &Node) -> String {
        serde_json::to_string(&(node.bypass, &node.params)).unwrap_or_default()
    }

    fn apply_shared_state(node: &mut Node, source: &Node) {
        node.bypass = source.bypass;
        node.params = source.params.clone();
    }

    /// Reconcile all instance families after a UI frame. Whichever member was
    /// edited since the last sync becomes the new source of truth; normally
    /// that is the master, but Nuke also allows editing an instance directly.
    /// Returns true when any knob changed, so the caller can mark the project
    /// dirty and refresh the viewer.
    pub fn sync_instances(&mut self) -> bool {
        let mut families: HashMap<NodeId, Vec<NodeId>> = HashMap::new();
        for node in &self.nodes {
            if node.instance_of.is_some() {
                if let Some(master) = self.instance_master(node.id) {
                    families.entry(master).or_default().push(node.id);
                }
            }
        }
        self.instance_baseline
            .retain(|master, _| families.contains_key(master));

        let mut changed_any = false;
        for (master, instances) in families {
            let mut members = vec![master];
            members.extend(instances);
            let states: Vec<(NodeId, String)> = members
                .iter()
                .filter_map(|id| self.node(*id).map(|n| (*id, Self::shared_state(n))))
                .collect();
            let Some(baseline) = self.instance_baseline.get(&master).cloned() else {
                self.instance_baseline
                    .insert(master, Self::shared_state(self.node(master).unwrap()));
                continue;
            };
            let edited: Vec<NodeId> = states
                .iter()
                .filter(|(_, state)| *state != baseline)
                .map(|(id, _)| *id)
                .collect();
            if edited.is_empty() {
                continue;
            }
            // The master wins when both it and an instance were edited in the
            // same frame; otherwise the first edited instance is authoritative.
            let source_id = if edited.contains(&master) {
                master
            } else {
                edited[0]
            };
            let Some(source) = self.node(source_id).cloned() else {
                continue;
            };
            let state = Self::shared_state(&source);
            for id in members {
                if let Some(node) = self.node_mut(id) {
                    Self::apply_shared_state(node, &source);
                }
            }
            self.instance_baseline.insert(master, state);
            changed_any = true;
        }
        changed_any
    }

    pub fn remove_node(&mut self, id: NodeId) {
        self.nodes.retain(|n| n.id != id);
        self.instance_baseline.remove(&id);
        for n in &mut self.nodes {
            for slot in &mut n.inputs {
                if *slot == Some(id) {
                    *slot = None;
                }
            }
            // Deleting a master turns its instances into independent copies
            // instead of leaving markers pointing at a node that no longer
            // exists.
            if n.instance_of == Some(id) {
                n.instance_of = None;
            }
            // A closed group must not keep pointing at a node that no longer
            // exists; a stale id would silently hide nothing and leave the
            // frame with a membership list the artist cannot see.
            n.members.retain(|m| *m != id);
        }
    }

    /// Everything whose centre sits inside a Backdrop's frame, in graph order.
    /// Collapsing freezes this list into `Node::members` so the contents stay
    /// hidden while the frame is drawn as a single tile.
    pub fn frame_members(&self, backdrop: NodeId) -> Vec<NodeId> {
        let Some(frame) = self.node(backdrop) else {
            return Vec::new();
        };
        if frame.kind != NodeKind::Backdrop {
            return Vec::new();
        }
        let s = frame.frame_size();
        let (x0, y0) = (frame.pos[0], frame.pos[1]);
        let (x1, y1) = (x0 + s[0], y0 + s[1]);
        self.nodes
            .iter()
            .filter(|n| n.id != backdrop)
            .filter(|n| {
                let ns = n.size();
                let cx = n.pos[0] + ns[0] * 0.5;
                let cy = n.pos[1] + ns[1] * 0.5;
                cx >= x0 && cx <= x1 && cy >= y0 && cy <= y1
            })
            .map(|n| n.id)
            .collect()
    }

    /// Every node the graph view must not draw or pick: the contents of each
    /// closed group, plus the contents of any frame nested inside one. The
    /// loop settles instead of recursing so a cyclic or stale membership list
    /// can never spin.
    pub fn hidden_ids(&self) -> HashSet<NodeId> {
        let mut hidden: HashSet<NodeId> = HashSet::new();
        loop {
            let mut added = false;
            for n in &self.nodes {
                if n.kind != NodeKind::Backdrop {
                    continue;
                }
                let contents: Vec<NodeId> = if n.collapsed {
                    n.members.clone()
                } else if hidden.contains(&n.id) {
                    // An open frame inside a closed group would otherwise leak
                    // its own contents onto the canvas.
                    self.frame_members(n.id)
                } else {
                    Vec::new()
                };
                for m in contents {
                    if m != n.id && self.node(m).is_some() && hidden.insert(m) {
                        added = true;
                    }
                }
            }
            if !added {
                return hidden;
            }
        }
    }

    /// True when `id` is inside a closed group and therefore invisible.
    pub fn is_hidden(&self, id: NodeId) -> bool {
        self.hidden_ids().contains(&id)
    }

    /// Returns true if `to` is reachable by walking upstream from `from`.
    /// Public because UI actions need to know whether a newly created node
    /// can change the Viewer's pixels before deciding to invalidate a render.
    pub fn reaches(&self, from: NodeId, to: NodeId) -> bool {
        if from == to {
            return true;
        }
        let mut stack = vec![from];
        let mut seen = HashSet::new();
        while let Some(cur) = stack.pop() {
            if !seen.insert(cur) {
                continue;
            }
            if cur == to {
                return true;
            }
            if let Some(n) = self.node(cur) {
                for slot in n.inputs.iter().flatten() {
                    stack.push(*slot);
                }
            }
        }
        false
    }

    pub fn can_connect(&self, from: NodeId, to: NodeId) -> bool {
        from != to && !self.reaches(from, to)
    }

    /// Connect `from`'s output into input `slot` of `to`.
    pub fn connect(&mut self, from: NodeId, to: NodeId, slot: usize) -> Result<(), String> {
        if self.node(from).is_none() {
            return Err("no source node".into());
        }
        if !self.can_connect(from, to) {
            return Err("connection would create a cycle".into());
        }
        let Some(target) = self.node_mut(to) else {
            return Err("no target node".into());
        };
        if slot >= target.inputs.len() {
            return Err("no such input".into());
        }
        target.inputs[slot] = Some(from);
        // Wiring an object into a 3D Scene hub always leaves one fresh spare
        // object socket behind. CAM is excluded so the camera index stays
        // stable no matter how many objects are added.
        if target.kind == NodeKind::Scene3D
            && slot >= SCENE_OBJECT_START
            && target.inputs.len() < SCENE_MAX_INPUTS
        {
            let next = target.inputs.len() + 1;
            target.set_scene_inputs(next);
        }
        // Every completed AOV connection leaves one fresh socket, starting
        // from a single input on a newly created node.
        if target.kind == NodeKind::ContactSheet && target.inputs.len() < CONTACT_MAX_INPUTS {
            let next = target.inputs.len() + 1;
            target.set_contact_inputs(next);
        }
        // Every completed foreground connection leaves a fresh spare FG/Mask
        // pair behind. BG slot 0 and earlier pairs never move.
        if target.kind == NodeKind::MultiMerge
            && slot >= MULTIMERGE_FG_START
            && (slot - MULTIMERGE_FG_START) % MULTIMERGE_PAIR_STRIDE == 0
            && target.inputs.len() < MULTIMERGE_MAX_INPUTS
        {
            let pairs = crate::model::multimerge_foreground_count(target.inputs.len());
            target.set_multimerge_inputs(pairs + 1);
        }
        Ok(())
    }

    /// First free input slot, or slot 0. Scene hubs never offer CAM here: a
    /// drop onto the tile body means another object, not a new camera.
    pub fn free_input(&self, id: NodeId) -> usize {
        if let Some(n) = self.node(id) {
            if n.kind == NodeKind::MultiMerge {
                if n.inputs.get(MULTIMERGE_BG_SLOT).copied().flatten().is_none() {
                    return MULTIMERGE_BG_SLOT;
                }
                let pairs = crate::model::multimerge_foreground_count(n.inputs.len());
                for i in 0..pairs {
                    let slot = crate::model::multimerge_fg_slot(i);
                    if n.inputs[slot].is_none() {
                        return slot;
                    }
                }
                return crate::model::multimerge_fg_slot(pairs)
                    .min(n.inputs.len().saturating_sub(1));
            }
            if n.kind == NodeKind::Scene3D {
                for i in SCENE_OBJECT_START..n.inputs.len() {
                    if n.inputs[i].is_none() {
                        return i;
                    }
                }
                return SCENE_OBJECT_START.min(n.inputs.len().saturating_sub(1));
            }
            for (i, s) in n.inputs.iter().enumerate() {
                if s.is_none() {
                    return i;
                }
            }
            if !n.inputs.is_empty() {
                return 0;
            }
        }
        0
    }

    pub fn bounds(&self) -> Option<([f32; 2], [f32; 2])> {
        // Nodes inside a closed group are not on the canvas, so they must not
        // stretch the framing rectangle over empty space.
        let hidden = self.hidden_ids();
        let mut it = self.nodes.iter().filter(|n| !hidden.contains(&n.id));
        let first = it.next()?;
        let mut min = first.pos;
        let mut max = [
            first.pos[0] + first.size()[0],
            first.pos[1] + first.size()[1],
        ];
        for n in it {
            let s = n.size();
            min[0] = min[0].min(n.pos[0]);
            min[1] = min[1].min(n.pos[1]);
            max[0] = max[0].max(n.pos[0] + s[0]);
            max[1] = max[1].max(n.pos[1] + s[1]);
        }
        Some((min, max))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Interp, NodeKind};

    #[test]
    fn channels_manager_nodes_use_the_display_name() {
        let mut g = Graph::new();
        let id = g.add_node(NodeKind::ChannelsManager, [0.0, 0.0]);
        assert_eq!(g.node(id).unwrap().name, "Channels Manager1");
    }

    #[test]
    fn generator_nodes_use_their_generator_names() {
        let mut g = Graph::new();
        let depth = g.add_node(NodeKind::DepthMap, [0.0, 0.0]);
        let normal = g.add_node(NodeKind::NormalMap, [200.0, 0.0]);
        assert_eq!(g.node(depth).unwrap().name, "Depth Map Generator1");
        assert_eq!(g.node(normal).unwrap().name, "Normal Map Generator1");
    }

    #[test]
    fn rejects_cycles_and_dangling_sources() {
        let mut g = Graph::new();
        let a = g.add_node(NodeKind::Blur, [0.0, 0.0]);
        let b = g.add_node(NodeKind::Gamma, [100.0, 0.0]);

        assert!(g.connect(a, b, 0).is_ok());
        assert!(g.connect(b, a, 0).is_err());
        assert!(g.connect(999, b, 0).is_err());
        assert_eq!(g.node(b).unwrap().inputs[0], Some(a));
    }

    #[test]
    fn removing_a_node_clears_downstream_links() {
        let mut g = Graph::new();
        let a = g.add_node(NodeKind::Ramp, [0.0, 0.0]);
        let b = g.add_node(NodeKind::Merge, [100.0, 0.0]);
        g.connect(a, b, 0).unwrap();
        g.connect(a, b, 1).unwrap();

        g.remove_node(a);

        assert!(g.node(a).is_none());
        assert!(g.node(b).unwrap().inputs.iter().all(|s| s.is_none()));
    }

    #[test]
    fn multimerge_grows_foregrounds_without_moving_bg_or_earlier_pairs() {
        let mut g = Graph::new();
        let bg = g.add_node(NodeKind::Ramp, [0.0, 0.0]);
        let fg0 = g.add_node(NodeKind::Ramp, [0.0, 80.0]);
        let fg1 = g.add_node(NodeKind::Ramp, [0.0, 160.0]);
        let merge = g.add_node_named(NodeKind::MultiMerge, "MultiMerge1".into(), [200.0, 0.0]);

        assert_eq!(
            g.node(merge).unwrap().input_labels(),
            vec!["Background", "FG0", "Mask0"]
        );
        g.connect(bg, merge, MULTIMERGE_BG_SLOT).unwrap();
        g.connect(fg0, merge, multimerge_fg_slot(0)).unwrap();

        // A completed FG connection appends a whole FG/Mask pair; BG and FG0
        // never move, and there is no separate global Mask socket.
        let node = g.node(merge).unwrap();
        assert_eq!(node.inputs[MULTIMERGE_BG_SLOT], Some(bg));
        assert_eq!(node.inputs[multimerge_fg_slot(0)], Some(fg0));
        assert_eq!(node.inputs[multimerge_fg_mask_slot(0)], None);
        assert_eq!(node.inputs.len(), multimerge_slot_count(2));
        assert_eq!(
            node.input_labels(),
            vec!["Background", "FG0", "Mask0", "FG1", "Mask1"]
        );

        g.connect(fg1, merge, multimerge_fg_slot(1)).unwrap();
        let node = g.node(merge).unwrap();
        assert_eq!(node.inputs[multimerge_fg_slot(1)], Some(fg1));
        assert_eq!(node.inputs.len(), multimerge_slot_count(3));
        assert_eq!(
            node.input_labels(),
            vec![
                "Background", "FG0", "Mask0", "FG1", "Mask1", "FG2", "Mask2"
            ]
        );
    }

    #[test]
    fn multimerge_free_input_skips_the_numbered_matte_sockets() {
        let mut g = Graph::new();
        let merge = g.add_node(NodeKind::MultiMerge, [0.0, 0.0]);
        assert_eq!(g.free_input(merge), MULTIMERGE_BG_SLOT);

        let bg = g.add_node(NodeKind::Ramp, [0.0, 0.0]);
        let fg0 = g.add_node(NodeKind::Ramp, [0.0, 80.0]);
        let mask0 = g.add_node(NodeKind::Ramp, [0.0, 160.0]);
        g.connect(bg, merge, MULTIMERGE_BG_SLOT).unwrap();
        assert_eq!(g.free_input(merge), multimerge_fg_slot(0));

        g.connect(fg0, merge, multimerge_fg_slot(0)).unwrap();
        assert_eq!(g.free_input(merge), multimerge_fg_slot(1));

        g.connect(mask0, merge, multimerge_fg_mask_slot(0)).unwrap();
        assert_eq!(g.free_input(merge), multimerge_fg_slot(1));
    }

    #[test]
    fn multimerge_caps_at_ten_foregrounds() {
        let mut node = Node::new(
            1,
            NodeKind::MultiMerge,
            "MultiMerge1".into(),
            [0.0, 0.0],
        );
        assert!(node.set_multimerge_inputs(MULTIMERGE_MAX_FOREGROUNDS + 5));
        assert_eq!(node.inputs.len(), MULTIMERGE_MAX_INPUTS);
        assert_eq!(
            node.inputs[multimerge_fg_slot(MULTIMERGE_MAX_FOREGROUNDS - 1)],
            None
        );
        assert_eq!(
            node.input_labels().last().map(String::as_str),
            Some("Mask9")
        );
        assert!(!node.set_multimerge_inputs(MULTIMERGE_MAX_FOREGROUNDS));
    }

    #[test]
    fn unique_names_ignore_case() {
        let mut g = Graph::new();
        g.add_node_named(NodeKind::Blur, "Blur1", [0.0, 0.0]);
        assert_eq!(g.unique_name("blur"), "blur2");
        assert_eq!(g.unique_name("Gamma"), "Gamma1");
    }

    #[test]
    fn at_frame_resolves_text_and_discrete_parameters() {
        let mut node = Node::new(1, NodeKind::Text, "Text1".into(), [0.0, 0.0]);
        node.param_mut("text")
            .unwrap()
            .set_key(1.0, Value::Text("first".into()), Interp::Constant);
        node.param_mut("text")
            .unwrap()
            .set_key(10.0, Value::Text("second".into()), Interp::Constant);
        node.param_mut("bold")
            .unwrap()
            .set_key(1.0, Value::Bool(false), Interp::Constant);
        node.param_mut("bold")
            .unwrap()
            .set_key(5.0, Value::Bool(true), Interp::Constant);

        assert_eq!(node.at_frame(1).t("text"), "first");
        assert_eq!(node.at_frame(5).t("text"), "first");
        assert_eq!(node.at_frame(10).t("text"), "second");
        assert!(!node.at_frame(1).b("bold"));
        assert!(node.at_frame(5).b("bold"));
    }

    #[test]
    fn null_is_a_compact_marker() {
        let n = Node::new(1, NodeKind::Null, "Null".into(), [0.0, 0.0]);
        assert_eq!(n.size(), [NULL_NODE_SIZE, NULL_NODE_SIZE]);
        assert_eq!(n.size()[0], 21.0);
    }

    #[test]
    fn camera_3d_uses_the_compact_transform_style_body() {
        let camera = Node::new(1, NodeKind::Camera3D, "Camera".into(), [0.0, 0.0]);
        let transform = Node::new(2, NodeKind::Transform3D, "Transform".into(), [0.0, 0.0]);
        let file_in = Node::new(3, NodeKind::FileIn, "FileIn".into(), [0.0, 0.0]);
        assert_eq!(camera.size(), [150.0, 34.0]);
        assert_eq!(camera.size(), transform.size());
        assert_eq!(file_in.size(), [150.0, 96.0]);
    }

    #[test]
    fn scene_3d_grows_with_its_object_sockets() {
        let mut n = Node::new(1, NodeKind::Scene3D, "Scene3D1".into(), [0.0, 0.0]);
        // A fresh hub has CAM plus two object sockets.
        assert_eq!(n.inputs.len(), 3);
        assert_eq!(n.size(), [150.0, 60.0]);

        // Five object sockets need a 120 px body: one 20 px row each, plus
        // the CAM row, so the left-edge dots never collapse into each other.
        assert!(n.set_scene_inputs(6));
        assert_eq!(n.inputs.len(), 6);
        assert_eq!(n.size(), [150.0, 120.0]);

        assert!(n.set_scene_inputs(SCENE_MIN_INPUTS));
        assert_eq!(n.size(), [150.0, 40.0]);
    }

    #[test]
    fn material_3d_grows_with_its_channel_sockets() {
        let n = Node::new(1, NodeKind::Material3D, "Material1".into(), [0.0, 0.0]);
        // HEIGHT, COLOR, METAL, ROUGH and CO need one 20 px row each so the
        // left-edge captions stay readable.
        assert_eq!(n.inputs.len(), MATERIAL_INPUT_COUNT);
        assert_eq!(n.size(), [150.0, 100.0]);
    }

    #[test]
    fn backdrop_size_comes_from_its_parameters() {
        let mut n = Node::new(1, NodeKind::Backdrop, "Backdrop1".into(), [0.0, 0.0]);
        assert_eq!(n.size(), [360.0, 220.0]);
        n.set_f("width", 640.0);
        n.set_f("height", 180.0);
        assert_eq!(n.size(), [640.0, 180.0]);
    }

    #[test]
    fn a_collapsed_backdrop_becomes_a_group_tile() {
        let mut n = Node::new(1, NodeKind::Backdrop, "Backdrop1".into(), [0.0, 0.0]);
        n.set_text("label", "Backdrop1");
        n.set_f("width", 640.0);
        n.set_f("height", 180.0);
        assert!(!n.is_collapsed_group());
        assert_eq!(n.group_title(), "G_Backdrop1");

        n.collapsed = true;
        assert!(n.is_collapsed_group());
        assert_eq!(n.size(), [GROUP_NODE_WIDTH, GROUP_NODE_HEIGHT]);
        // Collapsing must not rewrite the frame, or reopening would lose the
        // size the artist had dragged out.
        assert_eq!(n.frame_size(), [640.0, 180.0]);
        assert_eq!(n.f("width"), 640.0);

        // A title the artist already prefixed is not prefixed twice.
        n.set_text("label", "G_Keying");
        assert_eq!(n.group_title(), "G_Keying");
        // An empty label falls back to the node name.
        n.set_text("label", "");
        n.name = "Beauty".into();
        assert_eq!(n.group_title(), "G_Beauty");
        // A shelf-created Backdrop still carries the placeholder label; its
        // numbered node name is the useful default for the tile.
        n.set_text("label", "Backdrop");
        n.name = "Backdrop1".into();
        assert_eq!(n.group_title(), "G_Backdrop1");
    }

    #[test]
    fn closing_a_group_freezes_its_contents() {
        let mut g = Graph::new();
        let frame = g.add_node(NodeKind::Backdrop, [0.0, 0.0]);
        let inside = g.add_node(NodeKind::Blur, [100.0, 80.0]);
        let outside = g.add_node(NodeKind::Gamma, [900.0, 80.0]);

        assert_eq!(g.frame_members(frame), vec![inside]);
        assert!(g.hidden_ids().is_empty(), "an open frame hides nothing");

        let members = g.frame_members(frame);
        g.node_mut(frame).unwrap().members = members;
        g.node_mut(frame).unwrap().collapsed = true;

        let hidden = g.hidden_ids();
        assert!(hidden.contains(&inside));
        assert!(!hidden.contains(&outside));
        assert!(!hidden.contains(&frame), "the group tile stays visible");
        assert!(g.is_hidden(inside));

        // Membership is a snapshot: a node dragged into the frame afterwards
        // must not join the group behind the artist's back.
        g.node_mut(outside).unwrap().pos = [120.0, 90.0];
        assert!(!g.hidden_ids().contains(&outside));

        // Framing ignores what is not on the canvas.
        let (min, _) = g.bounds().unwrap();
        assert_eq!(min[0], 0.0);
        g.node_mut(inside).unwrap().pos = [-400.0, -400.0];
        let (min, _) = g.bounds().unwrap();
        assert_eq!(min[0], 0.0, "a hidden node must not stretch the frame");
    }

    #[test]
    fn a_frame_nested_in_a_closed_group_is_hidden_with_its_contents() {
        let mut g = Graph::new();
        let outer = g.add_node(NodeKind::Backdrop, [0.0, 0.0]);
        let inner = g.add_node(NodeKind::Backdrop, [40.0, 40.0]);
        g.node_mut(inner).unwrap().set_f("width", 200.0);
        g.node_mut(inner).unwrap().set_f("height", 160.0);
        let deep = g.add_node(NodeKind::Blur, [80.0, 80.0]);

        let members = g.frame_members(outer);
        g.node_mut(outer).unwrap().members = members;
        g.node_mut(outer).unwrap().collapsed = true;

        let hidden = g.hidden_ids();
        assert!(hidden.contains(&inner));
        assert!(hidden.contains(&deep), "nesting must not leak contents");
    }

    #[test]
    fn deleting_a_node_prunes_group_membership() {
        let mut g = Graph::new();
        let frame = g.add_node(NodeKind::Backdrop, [0.0, 0.0]);
        let inside = g.add_node(NodeKind::Blur, [100.0, 80.0]);
        g.node_mut(frame).unwrap().members = vec![inside];
        g.remove_node(inside);
        assert!(g.node(frame).unwrap().members.is_empty());
    }

    #[test]
    fn group_fields_are_optional_in_saved_projects() {
        // A project written before groups existed has neither `collapsed` nor
        // `members`; it must still load, with the frame open.
        let json = r#"{"id":7,"kind":"Backdrop","name":"Backdrop1",
            "pos":[10.0,20.0],"params":[],"inputs":[]}"#;
        let node: Node = serde_json::from_str(json).expect("legacy node loads");
        assert!(!node.collapsed);
        assert!(node.members.is_empty());
        assert!(node.instance_of.is_none());
        assert!(!node.is_collapsed_group());
        assert_eq!(node.group_title(), "G_Backdrop1");

        let mut round = node.clone();
        round.collapsed = true;
        round.members = vec![3, 4];
        let text = serde_json::to_string(&round).unwrap();
        let back: Node = serde_json::from_str(&text).unwrap();
        assert!(back.collapsed);
        assert_eq!(back.members, vec![3, 4]);
    }

    #[test]
    fn a_source_preview_can_be_folded_without_touching_the_image() {
        let mut g = Graph::new();
        let file = g.add_node(NodeKind::FileIn, [10.0, 20.0]);
        assert_eq!(g.node(file).unwrap().size(), [150.0, 96.0]);

        g.node_mut(file).unwrap().preview_collapsed = true;
        assert_eq!(g.node(file).unwrap().size(), [150.0, 34.0]);
        assert_eq!(
            g.node(file).unwrap().inputs.len(),
            NodeKind::FileIn.inputs().len()
        );
        assert!(g.node(file).unwrap().params.iter().any(|p| p.key == "path"));

        let text = serde_json::to_string(g.node(file).unwrap()).unwrap();
        let back: Node = serde_json::from_str(&text).unwrap();
        assert!(back.preview_collapsed);

        // Projects saved before this field existed still show their previews.
        let legacy = r#"{"id":7,"kind":"FileIn","name":"FileIn1",
            "pos":[10.0,20.0],"params":[],"inputs":[]}"#;
        let node: Node = serde_json::from_str(legacy).unwrap();
        assert!(!node.preview_collapsed);
        assert_eq!(node.size(), [150.0, 96.0]);
    }

    #[test]
    fn wiring_a_scene_object_leaves_a_fresh_spare_and_keeps_cam_at_slot_zero() {
        let mut g = Graph::new();
        let cam = g.add_node(NodeKind::Camera3D, [0.0, 0.0]);
        let card = g.add_node(NodeKind::Card3D, [0.0, 0.0]);
        let hub = g.add_node(NodeKind::Scene3D, [200.0, 0.0]);
        assert_eq!(g.node(hub).unwrap().input_labels()[0], "CAM");

        g.connect(cam, hub, SCENE_CAM_SLOT).unwrap();
        assert_eq!(g.node(hub).unwrap().inputs.len(), 3);
        g.connect(card, hub, SCENE_OBJECT_START).unwrap();
        let n = g.node(hub).unwrap();
        assert_eq!(n.inputs.len(), 4);
        assert_eq!(n.inputs[0], Some(cam));
        assert_eq!(n.inputs[1], Some(card));
        assert_eq!(n.inputs[2], None, "a spare object socket must remain");
        assert_eq!(n.input_labels()[3], "Object 3");

        let spare = g.free_input(hub);
        assert_eq!(spare, 2, "a drop onto the tile body must not target CAM");
        g.connect(card, hub, spare).unwrap();
        assert_eq!(g.node(hub).unwrap().inputs.len(), 5);
        assert_eq!(g.node(hub).unwrap().inputs[0], Some(cam));
    }

    #[test]
    fn wiring_a_contact_sheet_appends_an_aov_input() {
        let mut g = Graph::new();
        let a = g.add_node(NodeKind::Background, [0.0, 0.0]);
        let b = g.add_node(NodeKind::Background, [200.0, 0.0]);
        let c = g.add_node(NodeKind::Background, [400.0, 0.0]);
        let sheet = g.add_node(NodeKind::ContactSheet, [600.0, 0.0]);

        assert_eq!(g.node(sheet).unwrap().inputs.len(), 1);
        assert_eq!(g.node(sheet).unwrap().input_labels(), vec!["Input 1"]);

        g.connect(a, sheet, 0).unwrap();
        assert_eq!(g.node(sheet).unwrap().inputs.len(), 2);
        assert_eq!(g.node(sheet).unwrap().input_labels(), vec!["Input 1", "Input 2"]);
        assert_eq!(g.node(sheet).unwrap().inputs[1], None);

        g.connect(b, sheet, 1).unwrap();
        g.connect(c, sheet, 2).unwrap();
        let n = g.node(sheet).unwrap();
        assert_eq!(n.inputs.len(), 4);
        assert_eq!(n.inputs[0], Some(a));
        assert_eq!(n.inputs[1], Some(b));
        assert_eq!(n.inputs[2], Some(c));
        assert_eq!(n.inputs[3], None, "a fresh AOV socket must remain");
    }

    #[test]
    fn natron_script_names_resolve_to_noda_parameters() {
        let mut node = Node::new(1, NodeKind::FrameHold, "FrameHold1".into(), [0.0, 0.0]);
        node.param_mut("firstFrame").unwrap().value = Value::Int(12);
        assert_eq!(node.i("frame"), 12);
        assert_eq!(node.i("firstFrame"), 12);

        let mut sheet = Node::new(2, NodeKind::ContactSheet, "Sheet1".into(), [0.0, 0.0]);
        sheet.param_mut("rowsColumns").unwrap().value = Value::Vec2([4.0, 2.0]);
        assert_eq!(sheet.v2("rows_columns"), [4.0, 2.0]);
    }

    #[test]
    fn copy_paste_remaps_internal_links_and_keeps_originals() {
        let mut g = Graph::new();
        let source = g.add_node(NodeKind::Background, [0.0, 0.0]);
        let blur = g.add_node(NodeKind::Blur, [180.0, 0.0]);
        let merge = g.add_node(NodeKind::Merge, [360.0, 0.0]);
        g.connect(source, blur, 0).unwrap();
        g.connect(blur, merge, 0).unwrap();
        g.connect(source, merge, 1).unwrap();
        g.node_mut(blur).unwrap().set_f("radius", 9.0);

        let copied = g.copy_nodes(&[source, blur]);
        let pasted = g.paste_nodes(&copied, [800.0, 200.0]);
        assert_eq!(pasted.len(), 2);
        let pasted_source = pasted[0];
        let pasted_blur = pasted[1];
        assert_eq!(g.node(pasted_blur).unwrap().inputs[0], Some(pasted_source));
        assert_eq!(g.node(pasted_blur).unwrap().f("radius"), 9.0);
        assert_ne!(
            g.node(pasted_blur).unwrap().name,
            g.node(blur).unwrap().name
        );
        assert_eq!(g.node(merge).unwrap().inputs[0], Some(blur));
        assert_eq!(g.node(merge).unwrap().inputs[1], Some(source));
    }

    #[test]
    fn instances_share_knobs_but_not_wires() {
        let mut g = Graph::new();
        let master = g.add_node(NodeKind::Blur, [0.0, 0.0]);
        g.node_mut(master).unwrap().set_f("radius", 2.0);
        let (instance, resolved) = g.add_instance(master, [220.0, 0.0]).unwrap();
        assert_eq!(resolved, master);
        assert!(g.is_instance(instance));
        assert!(!g.sync_instances(), "creation must not count as an edit");

        g.node_mut(master).unwrap().set_f("radius", 8.0);
        assert!(g.sync_instances());
        assert_eq!(g.node(instance).unwrap().f("radius"), 8.0);

        g.node_mut(instance).unwrap().set_f("radius", 4.0);
        assert!(g.sync_instances());
        assert_eq!(g.node(master).unwrap().f("radius"), 4.0);

        let source = g.add_node(NodeKind::Background, [-200.0, 0.0]);
        g.connect(source, instance, 0).unwrap();
        assert!(!g.sync_instances());
        assert!(g.node(master).unwrap().inputs[0].is_none());

        assert!(g.make_independent(instance));
        assert!(!g.is_instance(instance));
        g.node_mut(master).unwrap().set_f("radius", 15.0);
        assert!(!g.sync_instances());
        assert_eq!(g.node(instance).unwrap().f("radius"), 4.0);
    }
}
