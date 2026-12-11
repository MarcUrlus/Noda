use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::graph::{Graph, Node, NodeId};
use super::node::NodeKind;
use super::param::Param;

/// On-disk version for `.custools` custom-tool definitions. This is independent
/// from the `.slt` project version so a tool library can evolve without
/// rewriting saved compositions.
pub const CUSTOOLS_VERSION: u32 = 1;
pub const CUSTOOLS_EXTENSION: &str = "custools";

/// One image socket exposed by a custom tool. Slate currently supports one
/// external image input plus the usual Mask socket on the instance node.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CustoolInput {
    pub name: String,
    pub node: NodeId,
    pub slot: usize,
}

/// A control on the instance that drives one parameter inside the inner graph.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CustoolBinding {
    pub key: String,
    pub label: String,
    pub group: String,
    pub node: NodeId,
    pub param: String,
}

/// A reusable custom tool. The definition owns a complete internal graph and a
/// list of controls that are safe to expose to the artist using the tool.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CustoolDefinition {
    pub version: u32,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub category: String,
    pub inputs: Vec<CustoolInput>,
    pub exposed: Vec<CustoolBinding>,
    pub graph: Graph,
    pub output: NodeId,
    #[serde(default)]
    pub saved_from: String,
}

/// A discovered `.custools` file, ready for the shelf or node picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LibraryEntry {
    pub path: PathBuf,
    pub name: String,
    pub description: String,
    pub category: String,
}

fn sanitize_identifier(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "value".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn ensure_extension(path: &Path) -> PathBuf {
    match path.extension().and_then(|e| e.to_str()) {
        Some(ext) if ext.eq_ignore_ascii_case(CUSTOOLS_EXTENSION) => path.to_path_buf(),
        _ => path.with_extension(CUSTOOLS_EXTENSION),
    }
}

impl CustoolDefinition {
    /// Validate a definition after loading it. Bad files must never reach the
    /// renderer or the shelf.
    pub fn validate(&self) -> Result<(), String> {
        if self.version == 0 || self.version > CUSTOOLS_VERSION {
            return Err(format!(
                "unsupported .custools version {} (this build supports {})",
                self.version, CUSTOOLS_VERSION
            ));
        }
        if self.name.trim().is_empty() {
            return Err("custom tool has no name".to_owned());
        }
        if self.graph.node(self.output).is_none() {
            return Err(format!("custom tool output node {} not found", self.output));
        }
        for input in &self.inputs {
            let node = self
                .graph
                .node(input.node)
                .ok_or_else(|| format!("custom tool input node {} not found", input.node))?;
            if input.slot >= node.inputs.len() {
                return Err(format!(
                    "custom tool input slot {} is out of range on node {}",
                    input.slot, input.node
                ));
            }
        }
        for binding in &self.exposed {
            let node = self
                .graph
                .node(binding.node)
                .ok_or_else(|| format!("custom tool control node {} not found", binding.node))?;
            if !node.params.iter().any(|p| p.key == binding.param) {
                return Err(format!(
                    "custom tool control {} references missing parameter {}",
                    binding.key, binding.param
                ));
            }
        }
        Ok(())
    }

    /// Save a definition atomically, keeping the previous file as a backup.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        self.validate()?;
        let path = ensure_extension(path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("create {}: {}", parent.display(), e))?;
        }
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| format!("encode custom tool: {}", e))?;
        let tmp = path.with_extension("custools.tmp");
        fs::write(&tmp, text).map_err(|e| format!("write {}: {}", tmp.display(), e))?;
        if path.exists() {
            let backup = path.with_extension("custools.bak");
            let _ = fs::remove_file(&backup);
            fs::rename(&path, &backup)
                .map_err(|e| format!("back up {}: {}", path.display(), e))?;
        }
        fs::rename(&tmp, &path).map_err(|e| format!("install {}: {}", path.display(), e))?;
        Ok(())
    }

    /// Load and validate a `.custools` definition.
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = fs::read_to_string(path)
            .map_err(|e| format!("read {}: {}", path.display(), e))?;
        let definition: Self = serde_json::from_str(&text)
            .map_err(|e| format!("parse {}: {}", path.display(), e))?;
        definition.validate()?;
        Ok(definition)
    }

    /// Clone of the internal parameter this exposed control drives.
    pub fn exposed_param(&self, binding: &CustoolBinding) -> Option<Param> {
        self.graph
            .node(binding.node)?
            .param(&binding.param)
            .cloned()
    }
}

/// Build a definition from a selection. External links are replaced by the
/// tool's Input socket; links inside the selection are preserved.
pub fn build_from_graph(
    graph: &Graph,
    selected: &[NodeId],
    name: &str,
    saved_from: &str,
) -> Result<CustoolDefinition, String> {
    let mut unique = Vec::new();
    for id in selected {
        if graph.node(*id).is_some() && !unique.contains(id) {
            unique.push(*id);
        }
    }
    if unique.is_empty() {
        return Err("select at least one node to save as a custom tool".to_owned());
    }
    if unique
        .iter()
        .any(|id| graph.node(*id).is_some_and(|n| n.kind.is_output()))
    {
        return Err("FileOut cannot be included in a custom tool".to_owned());
    }
    unique.sort_by_key(|id| {
        let n = graph.node(*id).unwrap();
        let pos = n.pos;
        ((pos[0] * 10.0) as i64, (pos[1] * 10.0) as i64)
    });
    let selected_set: HashSet<NodeId> = unique.iter().copied().collect();

    let entry = unique
        .iter()
        .copied()
        .find(|id| {
            graph
                .node(*id)
                .and_then(|n| n.inputs.first().copied().flatten())
                .is_some_and(|src| !selected_set.contains(&src))
        })
        .or_else(|| {
            unique.iter().copied().find(|id| {
                graph
                    .node(*id)
                    .is_some_and(|n| n.inputs.iter().flatten().any(|src| !selected_set.contains(src)))
            })
        })
        .unwrap_or(unique[0]);

    let mut consumers: HashSet<NodeId> = HashSet::new();
    for id in &unique {
        if let Some(node) = graph.node(*id) {
            for src in node.inputs.iter().flatten() {
                if selected_set.contains(src) {
                    consumers.insert(*src);
                }
            }
        }
    }
    let output = unique
        .iter()
        .rev()
        .copied()
        .find(|id| !consumers.contains(id))
        .unwrap_or(unique[unique.len() - 1]);

    let min_x = unique
        .iter()
        .filter_map(|id| graph.node(*id))
        .map(|n| n.pos[0])
        .fold(f32::INFINITY, f32::min);
    let min_y = unique
        .iter()
        .filter_map(|id| graph.node(*id))
        .map(|n| n.pos[1])
        .fold(f32::INFINITY, f32::min);

    let mut remap = BTreeMap::new();
    let mut next = 2u64;
    for id in &unique {
        remap.insert(*id, next);
        next += 1;
    }

    let mut inner = Graph::new();
    let input_node = Node::new(
        1,
        NodeKind::Null,
        "Custool Input".to_owned(),
        [min_x - 220.0, min_y],
    );
    inner.nodes.push(input_node);
    inner.next_id = next;

    let mut exposed = Vec::new();
    let mut keys = HashSet::new();
    for old in &unique {
        let mut node = graph.node(*old).ok_or_else(|| format!("node {} vanished", old))?.clone();
        node.id = remap[old];
        node.pos = [node.pos[0] - min_x, node.pos[1] - min_y];
        // A saved frame cannot carry a frozen group: the ids it points at do
        // not exist in the new graph, so it is stored as an ordinary frame.
        if node.kind == NodeKind::Backdrop {
            node.collapsed = false;
            node.members.clear();
        }
        for (slot, src) in node.inputs.iter_mut().enumerate() {
            // The entry node always receives the tool's injected image, even
            // when its original Input socket was left unconnected.
            if *old == entry && slot == 0 {
                *src = Some(1);
                continue;
            }
            let Some(previous) = *src else { continue };
            if let Some(new) = remap.get(&previous) {
                *src = Some(*new);
            } else {
                *src = None;
            }
        }
        let node_name = node.name.clone();
        for param in &node.params {
            if matches!(
                param.key.as_str(),
                "strength" | "mask_channel" | "mask_invert" | "mask_combine" | "gpu" | "plugin"
            ) {
                continue;
            }
            let base = format!("{}_{}", sanitize_identifier(&node_name), sanitize_identifier(&param.key));
            let mut key = base.clone();
            let mut suffix = 2;
            while !keys.insert(key.clone()) {
                key = format!("{}_{}", base, suffix);
                suffix += 1;
            }
            exposed.push(CustoolBinding {
                key: key.clone(),
                label: format!("{} · {}", node_name, param.label),
                group: node_name.clone(),
                node: node.id,
                param: param.key.clone(),
            });
        }
        inner.nodes.push(node);
    }

    let definition = CustoolDefinition {
        version: CUSTOOLS_VERSION,
        name: name.trim().to_owned(),
        description: String::new(),
        category: String::new(),
        inputs: vec![CustoolInput {
            name: "Input".to_owned(),
            node: 1,
            slot: 0,
        }],
        exposed,
        graph: inner,
        output: remap[&output],
        saved_from: saved_from.to_owned(),
    };
    definition.validate()?;
    Ok(definition)
}

/// Give an instance node the file, metadata and exposed controls of a loaded
/// definition. Existing control values, keys and expressions are preserved so
/// editing a `.custools` file and reloading does not destroy artist work.
pub fn apply_definition(node: &mut Node, definition: &CustoolDefinition, path: &str) {
    let old: Vec<Param> = node.params.clone();
    node.params.retain(|p| !p.group.starts_with("Custool · "));

    let mut set_text = |key: &str, label: &str, value: &str| {
        if let Some(p) = node.param_mut(key) {
            p.value = super::param::Value::Text(value.to_owned());
        } else {
            node.params.push(Param::text(key, label, value));
        }
    };
    set_text("custools_file", "Custom Tool", path);
    set_text("custools_name", "Tool Name", &definition.name);
    set_text("custools_description", "Description", &definition.description);

    for binding in &definition.exposed {
        let Some(mut param) = definition.exposed_param(binding) else { continue };
        param.key = binding.key.clone();
        param.label = binding.label.clone();
        param.group = format!("Custool · {}", binding.group);
        if let Some(previous) = old.iter().find(|p| p.key == binding.key) {
            param.value = previous.value.clone();
            param.keys = previous.keys.clone();
            param.expression = previous.expression.clone();
            param.expression_language = previous.expression_language;
            param.pre_repeat = previous.pre_repeat;
            param.post_repeat = previous.post_repeat;
        }
        node.params.push(param);
    }
}

/// Replace a graph selection with one instance of a saved custom tool and
/// reconnect its external image, mask and downstream links.
pub fn replace_selection_with_tool(
    graph: &mut Graph,
    selected: &[NodeId],
    definition: &CustoolDefinition,
    path: &str,
) -> Result<NodeId, String> {
    let selected_set: HashSet<NodeId> = selected.iter().copied().collect();
    let mut image_input = None;
    let mut mask_input = None;
    let mut centre = [0.0f32, 0.0f32];
    let mut count = 0usize;
    for id in &selected_set {
        let Some(node) = graph.node(*id) else { continue };
        centre[0] += node.pos[0];
        centre[1] += node.pos[1];
        count += 1;
        if let Some(src) = node.inputs.first().copied().flatten() {
            if !selected_set.contains(&src) && image_input.is_none() {
                image_input = Some(src);
            }
        }
        let mask = node.kind.mask_slot();
        if mask != usize::MAX {
            if let Some(src) = node.inputs.get(mask).copied().flatten() {
                if !selected_set.contains(&src) && mask_input.is_none() {
                    mask_input = Some(src);
                }
            }
        }
    }
    if count == 0 {
        return Err("no nodes to replace".to_owned());
    }
    centre[0] /= count as f32;
    centre[1] /= count as f32;

    let mut downstream = Vec::new();
    for node in &graph.nodes {
        if selected_set.contains(&node.id) {
            continue;
        }
        for (slot, src) in node.inputs.iter().enumerate() {
            if let Some(src) = *src {
                if selected_set.contains(&src) {
                    downstream.push((node.id, slot));
                }
            }
        }
    }

    for id in &selected_set {
        graph.remove_node(*id);
    }
    let id = graph.add_node(NodeKind::Custools, centre);
    let unique_name = graph.unique_name(&definition.name);
    if let Some(node) = graph.node_mut(id) {
        node.name = unique_name;
        apply_definition(node, definition, path);
    }
    if let Some(src) = image_input {
        let _ = graph.connect(src, id, 0);
    }
    if let Some(src) = mask_input {
        let _ = graph.connect(src, id, NodeKind::Custools.mask_slot());
    }
    for (to, slot) in downstream {
        let _ = graph.connect(id, to, slot);
    }
    Ok(id)
}

/// Library folders searched by the shelf and node picker.
pub fn library_paths(project_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(dir) = project_dir {
        paths.push(dir.join("custools"));
    }
    if let Ok(cwd) = std::env::current_dir() {
        let local = cwd.join("custools");
        if !paths.contains(&local) {
            paths.push(local);
        }
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let appdata = PathBuf::from(appdata);
        for folder in ["Noda", "Slate"] {
            let user = appdata.join(folder).join("custools");
            if !paths.contains(&user) {
                paths.push(user);
            }
        }
    }
    paths
}

/// Scan every library folder and return valid `.custools` definitions.
pub fn scan(project_dir: Option<&Path>) -> Vec<LibraryEntry> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for dir in library_paths(project_dir) {
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let is_tool = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case(CUSTOOLS_EXTENSION));
            if !is_tool || !seen.insert(path.clone()) {
                continue;
            }
            if let Ok(def) = CustoolDefinition::load(&path) {
                out.push(LibraryEntry {
                    path,
                    name: def.name,
                    description: def.description,
                    category: def.category,
                });
            }
        }
    }
    out.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{NodeKind, Param};

    fn fixture() -> (Graph, [NodeId; 3]) {
        let mut graph = Graph::new();
        let a = graph.add_node(NodeKind::Background, [0.0, 0.0]);
        let b = graph.add_node(NodeKind::Add, [200.0, 0.0]);
        let c = graph.add_node(NodeKind::Blur, [400.0, 0.0]);
        graph.connect(a, b, 0).unwrap();
        graph.connect(b, c, 0).unwrap();
        if let Some(node) = graph.node_mut(b) {
            node.param_mut("color").unwrap().value = super::super::param::Value::Color([
                0.25, 0.5, 0.75, 1.0,
            ]);
        }
        (graph, [a, b, c])
    }

    #[test]
    fn build_and_round_trip_a_custool() {
        let (graph, ids) = fixture();
        let def = build_from_graph(&graph, &ids[1..], "Warm blur", "test.slt").unwrap();
        assert_eq!(def.graph.nodes.len(), 3);
        assert_eq!(def.inputs.len(), 1);
        assert!(!def.exposed.is_empty());
        let dir = std::env::temp_dir().join("slate-custool-tests");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("WarmBlur.custools");
        def.save(&path).unwrap();
        let loaded = CustoolDefinition::load(&path).unwrap();
        assert_eq!(loaded.name, "Warm blur");
        assert_eq!(loaded.exposed.len(), def.exposed.len());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn applying_a_definition_preserves_existing_control_values() {
        let (graph, ids) = fixture();
        let def = build_from_graph(&graph, &ids[1..], "Warm blur", "test.slt").unwrap();
        let mut node = Node::new(50, NodeKind::Custools, "Warm blur".into(), [0.0, 0.0]);
        apply_definition(&mut node, &def, "WarmBlur.custools");
        let key = def.exposed[0].key.clone();
        if let Some(p) = node.param_mut(&key) {
            p.value = super::super::param::Value::Float(0.42);
        }
        apply_definition(&mut node, &def, "WarmBlur.custools");
        assert_eq!(node.param(&key).unwrap().value.as_f32(), 0.42);
        assert_eq!(node.t("custools_name"), "Warm blur");
    }

    #[test]
    fn replacing_a_selection_keeps_external_and_downstream_links() {
        let mut graph = Graph::new();
        let source = graph.add_node(NodeKind::Background, [-200.0, 0.0]);
        let add = graph.add_node(NodeKind::Add, [0.0, 0.0]);
        let blur = graph.add_node(NodeKind::Blur, [200.0, 0.0]);
        let out = graph.add_node(NodeKind::Null, [400.0, 0.0]);
        graph.connect(source, add, 0).unwrap();
        graph.connect(add, blur, 0).unwrap();
        graph.connect(blur, out, 0).unwrap();
        let def = CustoolDefinition {
            version: CUSTOOLS_VERSION,
            name: "Tool".to_owned(),
            description: String::new(),
            category: String::new(),
            inputs: vec![CustoolInput { name: "Input".into(), node: 1, slot: 0 }],
            exposed: Vec::new(),
            graph: Graph::new(),
            output: 1,
            saved_from: String::new(),
        };
        let id = replace_selection_with_tool(&mut graph, &[add, blur], &def, "Tool.custools").unwrap();
        assert_eq!(graph.node(id).unwrap().inputs[0], Some(source));
        assert_eq!(graph.node(out).unwrap().inputs[0], Some(id));
    }

    #[test]
    fn invalid_definitions_are_rejected() {
        let mut def = CustoolDefinition {
            version: CUSTOOLS_VERSION + 1,
            name: "Future".to_owned(),
            description: String::new(),
            category: String::new(),
            inputs: Vec::new(),
            exposed: Vec::new(),
            graph: Graph::new(),
            output: 1,
            saved_from: String::new(),
        };
        assert!(def.validate().is_err());
        def.version = CUSTOOLS_VERSION;
        assert!(def.validate().is_err());
    }

    #[test]
    fn library_paths_include_the_project_custools_folder() {
        let project = std::env::temp_dir().join("slate-custool-project-path");
        let paths = library_paths(Some(&project));
        assert_eq!(paths.first(), Some(&project.join("custools")));
    }

    #[test]
    fn exposed_parameters_are_fully_cloned() {
        let (graph, ids) = fixture();
        let def = build_from_graph(&graph, &ids[1..], "Tool", "test.slt").unwrap();
        let binding = def.exposed.first().unwrap();
        let param = def.exposed_param(binding).unwrap();
        assert_eq!(param.key, binding.param);
        assert_eq!(param.label, "Colour".to_owned());
        let _ = Param::text("unused", "unused", "");
    }
}
