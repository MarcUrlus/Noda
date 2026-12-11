//! Closed Backdrops, drawn as a single `G_` group tile.
//!
//! An open Backdrop is a frame painted behind the nodes it holds. Closing it
//! freezes those nodes into `Node::members` and shrinks what is drawn to one
//! node box, the way a Nuke Group reads as a tile. This module owns everything
//! that only exists in the closed state: the tile's title strip, the thick
//! open/close arrow, and the boundary ports that keep noodles readable once
//! their real endpoints are hidden.

use std::collections::{HashMap, HashSet};

use egui::{Align2, Color32, FontId, Pos2, Rect, Rounding, Shape, Stroke, Vec2};

use crate::model::{Graph, Node, NodeId};
use crate::ui::theme;

/// Title strip of a Backdrop frame, in screen space. The painter and the arrow
/// hit test share this so they stay pixel-aligned at every zoom.
pub fn frame_header_rect(r: Rect, zoom: f32) -> Rect {
    let h = r.height().min(28.0_f32 * zoom.max(0.4)).max(12.0);
    Rect::from_min_size(r.min, Vec2::new(r.width(), h))
}

/// Click area of the open/close arrow. It is deliberately larger than the
/// triangle it contains: it is the only control on a group tile, and a 9 px
/// caret is not a comfortable target.
pub fn arrow_hit_rect(header: Rect, zoom: f32) -> Rect {
    let h = header
        .height()
        .min((26.0 * zoom).max(18.0))
        .max(12.0);
    Rect::from_min_max(
        Pos2::new(header.right() - h, header.center().y - h * 0.5),
        Pos2::new(header.right(), header.center().y + h * 0.5),
    )
}

/// Solid triangle: pointing up while the frame is open, down once it is
/// closed. Filled rather than stroked so it stays legible on a busy canvas.
pub fn draw_arrow(painter: &egui::Painter, header: Rect, zoom: f32, open: bool, hot: bool) {
    let c = arrow_hit_rect(header, zoom).center();
    let s = (10.0 * zoom).clamp(6.0, 12.0);
    let half_w = s * 0.62;
    let half_h = s * 0.44;
    let points = if open {
        vec![
            Pos2::new(c.x, c.y - half_h),
            Pos2::new(c.x - half_w, c.y + half_h),
            Pos2::new(c.x + half_w, c.y + half_h),
        ]
    } else {
        vec![
            Pos2::new(c.x, c.y + half_h),
            Pos2::new(c.x - half_w, c.y - half_h),
            Pos2::new(c.x + half_w, c.y - half_h),
        ]
    };
    let fill = if hot {
        Color32::WHITE
    } else {
        Color32::from_rgb(224, 224, 232)
    };
    painter.add(Shape::convex_polygon(
        points,
        fill,
        Stroke::new(1.0_f32, Color32::from_black_alpha(120)),
    ));
}

/// The Backdrop colour scaled for the tile's three surfaces: body, title strip
/// and border. Alpha is honoured so a translucent frame stays translucent.
fn tint(n: &Node, scale: f32) -> Color32 {
    let c = n.c("color");
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgba_unmultiplied(
        byte(c[0]),
        byte(c[1]),
        byte(c[2]),
        (byte(c[3]) as f32 * scale).round().clamp(1.0, 255.0) as u8,
    )
}

/// Paint a closed group as a node tile: body, tinted title strip with the `G_`
/// name, arrow, and the selection ring other nodes get.
pub fn draw_tile(
    painter: &egui::Painter,
    n: &Node,
    r: Rect,
    header: Rect,
    zoom: f32,
    selected: bool,
    arrow_hot: bool,
) {
    let round = (6.0 * zoom).clamp(3.0, 7.0);
    let body = tint(n, 0.30);
    let head_col = tint(n, 0.62);

    painter.rect_filled(
        r.translate(Vec2::new(2.0, 2.0)),
        round,
        Color32::from_black_alpha(80),
    );
    painter.rect_filled(r, round, theme::NODE_BODY);
    // A wash of the frame colour keeps the tile recognisable next to the open
    // frame it came from.
    painter.rect_filled(r, round, body);

    let head = header;
    painter.rect_filled(
        head,
        Rounding {
            nw: round,
            ne: round,
            sw: 0.0,
            se: 0.0,
        },
        head_col,
    );
    painter.rect_stroke(r, round, Stroke::new(1.0_f32, tint(n, 0.95)));

    let title_area = Rect::from_min_max(
        head.min,
        Pos2::new(head.right() - arrow_hit_rect(head, zoom).width(), head.bottom()),
    );
    if zoom > 0.42 {
        painter.text(
            title_area.center(),
            Align2::CENTER_CENTER,
            n.group_title(),
            FontId::proportional(theme::scaled((11.0 * zoom).clamp(7.5, 13.5))),
            Color32::from_rgb(242, 242, 242),
        );
    }
    draw_arrow(painter, head, zoom, false, arrow_hot);

    if selected {
        painter.rect_stroke(r.expand(1.0), round, Stroke::new(1.5_f32, theme::ACCENT));
    }
}

/// World-space rectangle of a node, mirroring the graph view's helper.
fn rect_of(n: &Node) -> Rect {
    let s = n.size();
    Rect::from_min_size(Pos2::new(n.pos[0], n.pos[1]), Vec2::new(s[0], s[1]))
}

fn area(r: Rect) -> f32 {
    r.width() * r.height()
}

/// One closed group and the ports noodles use to cross its border.
#[derive(Clone, Debug)]
pub struct GroupPorts {
    pub id: NodeId,
    pub rect: Rect,
    /// One entry per distinct external source feeding the group, left to
    /// right along the top edge.
    pub inputs: Vec<(NodeId, Pos2)>,
    /// One entry per internal source that feeds something outside, left to
    /// right along the bottom edge.
    pub outputs: Vec<(NodeId, Pos2)>,
}

/// Ports for every closed group in the graph. Links whose two ends are both
/// inside a group are dropped; the rest are rerouted onto these ports so the
/// canvas keeps reading as a wired graph.
#[derive(Clone, Debug, Default)]
pub struct Boundary {
    pub groups: Vec<GroupPorts>,
}

impl Boundary {
    /// Bottom-edge port standing in for an internal source.
    pub fn output_port(&self, internal: NodeId) -> Option<Pos2> {
        self.groups
            .iter()
            .find_map(|g| g.outputs.iter().find(|(id, _)| *id == internal).map(|(_, p)| *p))
    }

    /// The group a hidden node is drawn inside, used to highlight its border
    /// noodles along with the tile.
    pub fn owner_of(&self, internal: NodeId) -> Option<NodeId> {
        self.groups
            .iter()
            .find(|g| g.outputs.iter().any(|(id, _)| *id == internal))
            .map(|g| g.id)
    }

    pub fn is_empty(&self) -> bool {
        self.groups.iter().all(|g| g.inputs.is_empty() && g.outputs.is_empty())
    }
}

/// Sort key for port ordering: left to right, then top to bottom, then id so
/// the layout is stable across runs.
fn order_key(graph: &Graph, id: NodeId) -> (f32, f32, u64) {
    match graph.node(id) {
        Some(n) => (n.pos[0], n.pos[1], n.id),
        None => (f32::MAX, f32::MAX, id),
    }
}

/// Evenly spread `n` ports along the top or bottom edge of a rect.
fn spread(rect: Rect, n: usize, top: bool) -> Vec<Pos2> {
    (0..n)
        .map(|i| {
            let x = rect.left() + rect.width() * (i as f32 + 1.0) / (n as f32 + 1.0);
            Pos2::new(x, if top { rect.top() } else { rect.bottom() })
        })
        .collect()
}

pub fn boundary(graph: &Graph, hidden: &HashSet<NodeId>) -> Boundary {
    let closed: Vec<&Node> = graph
        .nodes
        .iter()
        .filter(|n| n.is_collapsed_group())
        .collect();
    if closed.is_empty() {
        return Boundary::default();
    }

    // A node nested in two closed frames belongs to the outermost one, which
    // is the tile the artist can actually see it disappear into. The frozen
    // membership list decides; the frame rectangle is the fallback for nodes
    // hidden through a frame nested inside a closed group.
    let frame_rect = |g: &Node| {
        Rect::from_min_size(Pos2::new(g.pos[0], g.pos[1]), Vec2::from(g.frame_size()))
    };
    let owner = |id: NodeId| -> Option<NodeId> {
        let centre = graph.node(id).map(|n| rect_of(n).center())?;
        closed
            .iter()
            .filter(|g| g.members.contains(&id) || frame_rect(g).contains(centre))
            .max_by(|a, b| {
                area(frame_rect(a))
                    .partial_cmp(&area(frame_rect(b)))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|g| g.id)
    };

    let mut incoming: HashMap<NodeId, Vec<NodeId>> = HashMap::new();
    let mut outgoing: HashMap<NodeId, Vec<NodeId>> = HashMap::new();

    for n in &graph.nodes {
        if hidden.contains(&n.id) {
            let Some(group) = owner(n.id) else { continue };
            for slot in n.inputs.iter().flatten() {
                if hidden.contains(slot) || graph.node(*slot).is_none() {
                    continue;
                }
                let list = incoming.entry(group).or_default();
                if !list.contains(slot) {
                    list.push(*slot);
                }
            }
        } else {
            for slot in n.inputs.iter().flatten() {
                if !hidden.contains(slot) || graph.node(*slot).is_none() {
                    continue;
                }
                let list = outgoing.entry(*slot).or_default();
                if !list.contains(&n.id) {
                    list.push(n.id);
                }
            }
        }
    }

    let mut groups: Vec<GroupPorts> = closed
        .iter()
        .map(|g| GroupPorts {
            id: g.id,
            rect: rect_of(g),
            inputs: Vec::new(),
            outputs: Vec::new(),
        })
        .collect();

    for gp in &mut groups {
        let mut sources = incoming.remove(&gp.id).unwrap_or_default();
        sources.sort_by(|a, b| {
            order_key(graph, *a)
                .partial_cmp(&order_key(graph, *b))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let ports = spread(gp.rect, sources.len(), true);
        gp.inputs = sources.into_iter().zip(ports).collect();
    }

    // Output ports are keyed by the internal source so a single port feeds
    // every outside consumer of that source, exactly like the real fan-out.
    let mut per_group: HashMap<NodeId, Vec<NodeId>> = HashMap::new();
    for internal in outgoing.keys().copied() {
        if let Some(g) = owner(internal) {
            per_group.entry(g).or_default().push(internal);
        }
    }
    for gp in &mut groups {
        let mut internals = per_group.remove(&gp.id).unwrap_or_default();
        internals.sort_by(|a, b| {
            order_key(graph, *a)
                .partial_cmp(&order_key(graph, *b))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let count = internals.len();
        gp.outputs = internals.into_iter().zip(spread(gp.rect, count, false)).collect();
    }

    Boundary { groups }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::NodeKind;

    /// Close a frame the way the app does: freeze its contents, then flip the
    /// flag. Membership is never recomputed afterwards.
    fn close(graph: &mut Graph, id: NodeId) {
        let members = graph.frame_members(id);
        let n = graph.node_mut(id).expect("frame exists");
        n.members = members;
        n.collapsed = true;
    }

    fn framed() -> (Graph, NodeId) {
        let mut g = Graph::new();
        let frame = g.add_node(NodeKind::Backdrop, [0.0, 0.0]);
        g.node_mut(frame).unwrap().set_f("width", 400.0);
        g.node_mut(frame).unwrap().set_f("height", 300.0);
        (g, frame)
    }

    #[test]
    fn a_closed_group_keeps_one_port_per_crossing_link() {
        let (mut g, frame) = framed();
        let source = g.add_node(NodeKind::Background, [-300.0, 40.0]);
        let inside = g.add_node(NodeKind::Blur, [60.0, 60.0]);
        let outside = g.add_node(NodeKind::Gamma, [520.0, 60.0]);
        g.connect(source, inside, 0).unwrap();
        g.connect(inside, outside, 0).unwrap();

        assert!(
            boundary(&g, &g.hidden_ids()).is_empty(),
            "an open frame has no boundary ports"
        );

        close(&mut g, frame);
        let hidden = g.hidden_ids();
        let b = boundary(&g, &hidden);
        assert_eq!(b.groups.len(), 1);
        let gp = &b.groups[0];
        assert_eq!(gp.inputs.len(), 1);
        assert_eq!(gp.inputs[0].0, source);
        assert_eq!(gp.outputs.len(), 1);
        assert_eq!(gp.outputs[0].0, inside);

        // Inputs enter from above, outputs leave below, like any node.
        let r = gp.rect;
        assert!((gp.inputs[0].1.y - r.top()).abs() < 1e-3);
        assert!((gp.outputs[0].1.y - r.bottom()).abs() < 1e-3);
        assert!(gp.inputs[0].1.x > r.left() && gp.inputs[0].1.x < r.right());

        assert_eq!(b.output_port(inside), Some(gp.outputs[0].1));
        assert_eq!(b.owner_of(inside), Some(frame));
        assert_eq!(b.owner_of(outside), None);
    }

    #[test]
    fn links_that_stay_inside_a_closed_group_leave_no_ports() {
        let (mut g, frame) = framed();
        let a = g.add_node(NodeKind::Blur, [60.0, 60.0]);
        let b = g.add_node(NodeKind::Gamma, [60.0, 180.0]);
        g.connect(a, b, 0).unwrap();
        close(&mut g, frame);

        let bd = boundary(&g, &g.hidden_ids());
        assert!(bd.groups[0].inputs.is_empty());
        assert!(bd.groups[0].outputs.is_empty());
    }

    #[test]
    fn several_ports_spread_along_the_edge_without_overlapping() {
        let (mut g, frame) = framed();
        for i in 0..3 {
            let src = g.add_node(NodeKind::Background, [-400.0, 20.0 + i as f32 * 120.0]);
            let dst = g.add_node(NodeKind::Blur, [60.0, 30.0 + i as f32 * 60.0]);
            g.connect(src, dst, 0).unwrap();
        }
        close(&mut g, frame);
        let bd = boundary(&g, &g.hidden_ids());
        let gp = &bd.groups[0];
        assert_eq!(gp.inputs.len(), 3);
        let mut xs: Vec<f32> = gp.inputs.iter().map(|(_, p)| p.x).collect();
        xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
        for pair in xs.windows(2) {
            assert!(pair[1] - pair[0] > 1.0, "ports must not stack on one point");
        }
        // Ordering follows the sources left to right.
        let ordered: Vec<NodeId> = gp.inputs.iter().map(|(id, _)| *id).collect();
        let mut sorted = ordered.clone();
        sorted.sort_by(|a, b| {
            super::order_key(&g, *a)
                .partial_cmp(&super::order_key(&g, *b))
                .unwrap()
        });
        assert_eq!(ordered, sorted);
    }

    #[test]
    fn the_arrow_stays_inside_the_title_strip_at_every_zoom() {
        let r = Rect::from_min_size(Pos2::new(10.0, 20.0), Vec2::new(300.0, 200.0));
        for zoom in [0.3_f32, 0.6, 1.0, 2.0] {
            let header = frame_header_rect(r, zoom);
            let hit = arrow_hit_rect(header, zoom);
            assert!(
                header.contains_rect(hit),
                "arrow spills out of the header at zoom {zoom}"
            );
            assert!(
                (hit.right() - header.right()).abs() < 0.001,
                "the arrow belongs at the right end of the strip"
            );
            assert!(hit.height() >= 11.0, "the target must stay clickable");
        }
    }
}
