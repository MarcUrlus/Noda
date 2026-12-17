//! V1 stroke-guided matting for the WizaM node.
//!
//! This is a clean-room, classical implementation. It uses no learned model,
//! no bundled weights and no network access. Foreground/background brush
//! stamps seed diagonal-covariance Gaussian mixture colour models; a binary
//! graph cut minimises a GrabCut-style unary + contrast-sensitive Potts
//! energy; the resulting hard labels are softened with the colour posteriors
//! and an edge-aware guided filter.
//!
//! Temporal reuse is deliberately conservative: a matte painted on one frame
//! is block-matched into another frame and used as a soft prior for a second
//! graph cut. It can be wrong on fast occlusion changes, but it never needs an
//! AI model and it degrades predictably.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

use super::{Format, Image};
use crate::model::{Node, Value};

pub const STROKES_PARAM: &str = "brush_strokes";
pub const LABEL_FOREGROUND: u8 = 0;
pub const LABEL_BACKGROUND: u8 = 1;
const UNKNOWN: u8 = 0xff;

/// One sampled brush position. Positions are normalised so proxy and full
/// resolution edits address the same point. `radius` is in source pixels at
/// the resolution the stroke was painted.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct RotoBrushStamp {
    pub frame: i32,
    pub label: u8,
    pub pos: [f32; 2],
    pub radius: f32,
    pub hardness: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Params {
    pub working_size: usize,
    pub iterations: usize,
    pub fg_balance: f32,
    pub detail_weight: f32,
    pub feather: f32,
    pub gamma: f32,
    pub propagate: bool,
    pub propagate_source: i32,
    pub search: usize,
    pub block: usize,
    pub step: usize,
}

impl Params {
    pub fn from_node(node: &Node) -> Self {
        Self {
            working_size: (node.i("working_size").max(64) as usize).clamp(64, 768),
            iterations: (node.i("iterations").max(1) as usize).clamp(1, 12),
            fg_balance: node.f("fg_balance").clamp(0.2, 4.0),
            detail_weight: node.f("detail_weight").clamp(0.0, 4.0),
            feather: node.f("edge_feather").clamp(0.0, 32.0),
            gamma: node.f("matte_gamma").clamp(0.25, 4.0),
            propagate: node.b("propagate"),
            propagate_source: node.i("propagate_source"),
            search: (node.i("flow_search").max(2) as usize).clamp(2, 80),
            block: (node.i("flow_block").max(4) as usize).clamp(4, 48),
            step: (node.i("flow_step").max(2) as usize).clamp(2, 16),
        }
    }

    fn signature(&self, node: &Node, frame: i32) -> String {
        format!(
            "{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
            frame,
            node.t(STROKES_PARAM),
            self.working_size,
            self.iterations,
            self.fg_balance,
            self.detail_weight,
            self.feather,
            self.gamma,
            self.propagate,
            self.propagate_source,
            self.search,
            self.block,
            self.step
        )
    }
}

pub fn cache_signature(node: &Node, frame: i32) -> String {
    Params::from_node(node).signature(node, frame)
}

/// Generic parameter grid does not show the serialised stroke table or the
/// mode selector: both are owned by the dedicated WizaM inspector.
pub fn is_managed_param(key: &str) -> bool {
    matches!(
        key,
        STROKES_PARAM | "brush_mode" | "brush_size" | "brush_hardness" | "brush_spacing"
    )
}

pub fn decode(node: &Node) -> Vec<RotoBrushStamp> {
    let raw = node.t(STROKES_PARAM);
    if raw.trim().is_empty() {
        return Vec::new();
    }
    serde_json::from_str::<Vec<RotoBrushStamp>>(&raw).unwrap_or_default()
}

pub fn encode(node: &mut Node, stamps: &[RotoBrushStamp]) {
    let json = serde_json::to_string(stamps).unwrap_or_else(|_| "[]".into());
    write_strokes_auto(node, &json, 0, false);
}

fn write_strokes_auto(node: &mut Node, json: &str, frame: i32, auto_key: bool) {
    if let Some(p) = node.param_mut(STROKES_PARAM) {
        if auto_key || p.is_animated() {
            let interp = p.key_interp_at(frame as f32);
            p.set_key(frame as f32, Value::Text(json.to_string()), interp);
        } else {
            p.value = Value::Text(json.to_string());
        }
    }
}

fn write_stamps(node: &mut Node, stamps: &[RotoBrushStamp], frame: i32, auto_key: bool) {
    let json = serde_json::to_string(stamps).unwrap_or_else(|_| "[]".into());
    write_strokes_auto(node, &json, frame, auto_key);
}

fn brush_number(node: &Node, key: &str, default: f32) -> f32 {
    node.param(key)
        .map(|p| p.value.as_f32())
        .unwrap_or(default)
}

/// First stamp of a new drag. Pressing always writes one sample even when the
/// pointer never moves, so a click is a valid point prompt.
pub fn begin_stroke(
    node: &mut Node,
    pos: [f32; 2],
    full_size: [usize; 2],
    frame: i32,
    auto_key: bool,
) -> bool {
    append_stamp_inner(node, pos, full_size, frame, auto_key, true)
}

/// Continuation of a drag. Spacing is measured in source pixels so a fixed
/// brush knob behaves the same at every viewer zoom level.
pub fn append_stamp(
    node: &mut Node,
    pos: [f32; 2],
    full_size: [usize; 2],
    frame: i32,
    auto_key: bool,
) -> bool {
    append_stamp_inner(node, pos, full_size, frame, auto_key, false)
}

fn append_stamp_inner(
    node: &mut Node,
    pos: [f32; 2],
    full_size: [usize; 2],
    frame: i32,
    auto_key: bool,
    force: bool,
) -> bool {
    let label = if node.e("brush_mode") == 1 {
        LABEL_BACKGROUND
    } else {
        LABEL_FOREGROUND
    };
    let size = brush_number(node, "brush_size", 48.0).max(1.0);
    let hardness = brush_number(node, "brush_hardness", 0.6).clamp(0.0, 1.0);
    let spacing = brush_number(node, "brush_spacing", 0.18).clamp(0.02, 1.0);
    let mut stamps = decode(node);

    if !force {
        if let Some(last) = stamps
            .iter()
            .rev()
            .find(|s| s.frame == frame && s.label == label)
        {
            let w = full_size[0].max(1) as f32;
            let h = full_size[1].max(1) as f32;
            let dx = (pos[0] - last.pos[0]) * w;
            let dy = (pos[1] - last.pos[1]) * h;
            if dx.hypot(dy) < (size * spacing).max(1.0) {
                return false;
            }
        }
    }

    stamps.push(RotoBrushStamp {
        frame,
        label,
        pos: [pos[0].clamp(-0.1, 1.1), pos[1].clamp(-0.1, 1.1)],
        radius: size * 0.5,
        hardness,
    });
    write_stamps(node, &stamps, frame, auto_key);
    true
}

pub fn clear_frame(node: &mut Node, frame: i32) -> bool {
    let stamps = decode(node);
    let before = stamps.len();
    let kept: Vec<_> = stamps.into_iter().filter(|s| s.frame != frame).collect();
    if kept.len() == before {
        return false;
    }
    encode(node, &kept);
    true
}

pub fn clear_all(node: &mut Node) -> bool {
    if decode(node).is_empty() {
        return false;
    }
    encode(node, &[]);
    true
}

pub fn frame_has_strokes(node: &Node, frame: i32) -> bool {
    decode(node).iter().any(|s| s.frame == frame)
}

pub fn stamp_count(node: &Node, frame: i32) -> usize {
    decode(node).iter().filter(|s| s.frame == frame).count()
}

// ---------------------------------------------------------------------------
// Deterministic colour models
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
struct Gaussian {
    mean: [f32; 3],
    var: [f32; 3],
    weight: f32,
}

#[derive(Clone, Debug)]
struct Gmm {
    comps: Vec<Gaussian>,
}

impl Gmm {
    /// Fixed-seed farthest-point initialisation followed by short k-means.
    /// Determinism matters: the same comp and strokes must give the same matte.
    fn fit(samples: &[[f32; 3]], k: usize, prefer_bright: bool) -> Self {
        if samples.is_empty() {
            let mean = if prefer_bright {
                [0.8, 0.8, 0.8]
            } else {
                [0.05, 0.05, 0.05]
            };
            return Gmm {
                comps: vec![Gaussian {
                    mean,
                    var: [0.05, 0.05, 0.05],
                    weight: 1.0,
                }],
            };
        }
        let k = k.clamp(1, samples.len());
        let mut by_luma: Vec<usize> = (0..samples.len()).collect();
        by_luma.sort_by(|a, b| {
            luma(samples[*a])
                .partial_cmp(&luma(samples[*b]))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let first = if prefer_bright {
            *by_luma.last().unwrap()
        } else {
            by_luma[0]
        };
        let mut means = vec![samples[first]];
        let mut state = 0x9e3779b97f4a7c15u64;
        while means.len() < k {
            // Deterministic pseudo-random tie-break keeps large flat areas
            // from always selecting the same scanline neighbour.
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let jitter = (state >> 33) as f32 / u32::MAX as f32;
            let mut best = 0usize;
            let mut best_dist = -1.0f32;
            for (i, sample) in samples.iter().enumerate() {
                let nearest = means
                    .iter()
                    .map(|m| dist2(*m, *sample))
                    .fold(f32::INFINITY, f32::min);
                let score = nearest * (0.9 + 0.2 * jitter);
                if score > best_dist {
                    best_dist = score;
                    best = i;
                }
            }
            means.push(samples[best]);
        }

        let mut labels = vec![0usize; samples.len()];
        for _ in 0..8 {
            for (i, sample) in samples.iter().enumerate() {
                labels[i] = means
                    .iter()
                    .enumerate()
                    .min_by(|a, b| {
                        dist2(*a.1, *sample)
                            .partial_cmp(&dist2(*b.1, *sample))
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .map(|(i, _)| i)
                    .unwrap_or(0);
            }
            for (c, mean) in means.iter_mut().enumerate() {
                let mut sum = [0.0; 3];
                let mut count = 0usize;
                for (i, sample) in samples.iter().enumerate() {
                    if labels[i] == c {
                        for ch in 0..3 {
                            sum[ch] += sample[ch];
                        }
                        count += 1;
                    }
                }
                if count > 0 {
                    for ch in 0..3 {
                        mean[ch] = sum[ch] / count as f32;
                    }
                }
            }
        }

        let mut comps = Vec::with_capacity(means.len());
        for (c, mean) in means.iter().enumerate() {
            let mut var = [0.0; 3];
            let mut count = 0usize;
            for (i, sample) in samples.iter().enumerate() {
                if labels[i] == c {
                    for ch in 0..3 {
                        var[ch] += (sample[ch] - mean[ch]).powi(2);
                    }
                    count += 1;
                }
            }
            if count == 0 {
                var = [0.02; 3];
            } else {
                for v in var.iter_mut() {
                    *v = (*v / count as f32 + 0.002).max(0.002);
                }
            }
            comps.push(Gaussian {
                mean: *mean,
                var,
                weight: (count.max(1) as f32) / samples.len() as f32,
            });
        }
        Gmm { comps }
    }

    fn score(&self, color: [f32; 3]) -> f32 {
        let mut best = f32::NEG_INFINITY;
        for comp in &self.comps {
            let mut value = comp.weight.ln();
            for ch in 0..3 {
                let d = color[ch] - comp.mean[ch];
                value -= 0.5 * (d * d / comp.var[ch] + comp.var[ch].ln());
            }
            if value > best {
                best = value;
            }
        }
        best.clamp(-80.0, 30.0)
    }
}

fn luma(c: [f32; 3]) -> f32 {
    c[0] * 0.2126 + c[1] * 0.7152 + c[2] * 0.0722
}

fn dist2(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)
}

// ---------------------------------------------------------------------------
// Max-flow / min-cut on the 4-neighbour pixel lattice
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Edge {
    to: usize,
    rev: usize,
    cap: f32,
}

struct MaxFlow {
    graph: Vec<Vec<Edge>>,
}

impl MaxFlow {
    fn new(n: usize) -> Self {
        MaxFlow {
            graph: vec![Vec::with_capacity(6); n],
        }
    }

    fn add_edge(&mut self, from: usize, to: usize, cap: f32) {
        if !cap.is_finite() || cap <= 1.0e-7 || from == to {
            return;
        }
        let forward = Edge {
            to,
            rev: self.graph[to].len(),
            cap,
        };
        let backward = Edge {
            to: from,
            rev: self.graph[from].len(),
            cap: 0.0,
        };
        self.graph[from].push(forward);
        self.graph[to].push(backward);
    }

    fn bfs(&self, source: usize, sink: usize, level: &mut [i32]) -> bool {
        level.fill(-1);
        let mut queue = VecDeque::new();
        level[source] = 0;
        queue.push_back(source);
        while let Some(v) = queue.pop_front() {
            for edge in &self.graph[v] {
                if edge.cap > 1.0e-7 && level[edge.to] < 0 {
                    level[edge.to] = level[v] + 1;
                    queue.push_back(edge.to);
                }
            }
        }
        level[sink] >= 0
    }

    fn dfs(
        &mut self,
        v: usize,
        sink: usize,
        pushed: f32,
        level: &[i32],
        next: &mut [usize],
    ) -> f32 {
        if v == sink || pushed <= 1.0e-7 {
            return pushed;
        }
        while next[v] < self.graph[v].len() {
            let index = next[v];
            let (to, rev, cap) = {
                let edge = self.graph[v][index];
                if edge.cap <= 1.0e-7 || level[edge.to] != level[v] + 1 {
                    next[v] += 1;
                    continue;
                }
                (edge.to, edge.rev, edge.cap)
            };
            let flow = self.dfs(to, sink, pushed.min(cap), level, next);
            if flow > 1.0e-7 {
                self.graph[v][index].cap -= flow;
                self.graph[to][rev].cap += flow;
                return flow;
            }
            next[v] += 1;
        }
        0.0
    }

    fn max_flow(&mut self, source: usize, sink: usize) -> f32 {
        let mut level = vec![0i32; self.graph.len()];
        let mut total = 0.0f32;
        while self.bfs(source, sink, &mut level) {
            let mut next = vec![0usize; self.graph.len()];
            loop {
                let pushed = self.dfs(source, sink, f32::INFINITY, &level, &mut next);
                if pushed <= 1.0e-7 {
                    break;
                }
                total += pushed;
                if total > 1.0e12 {
                    return total;
                }
            }
        }
        total
    }

    fn reachable_from(&self, source: usize) -> Vec<bool> {
        let mut seen = vec![false; self.graph.len()];
        let mut queue = VecDeque::new();
        seen[source] = true;
        queue.push_back(source);
        while let Some(v) = queue.pop_front() {
            for edge in &self.graph[v] {
                if edge.cap > 1.0e-7 && !seen[edge.to] {
                    seen[edge.to] = true;
                    queue.push_back(edge.to);
                }
            }
        }
        seen
    }
}

// ---------------------------------------------------------------------------
// Segmentation
// ---------------------------------------------------------------------------

fn working_dimensions(w: usize, h: usize, max_side: usize) -> (usize, usize) {
    let longest = w.max(h).max(1);
    let scale = (max_side as f32 / longest as f32).min(1.0);
    (
        ((w as f32 * scale).round() as usize).clamp(8, max_side),
        ((h as f32 * scale).round() as usize).clamp(8, max_side),
    )
}

fn working_color(img: &Image) -> Vec<[f32; 3]> {
    img.px
        .iter()
        .map(|p| {
            let a = p[3].clamp(0.0, 1.0);
            [p[0].clamp(0.0, 4.0) * a, p[1].clamp(0.0, 4.0) * a, p[2].clamp(0.0, 4.0) * a]
        })
        .collect()
}

fn constraints_and_prior(
    w: usize,
    h: usize,
    stamps: &[RotoBrushStamp],
    src_w: usize,
    src_h: usize,
    working_scale: f32,
) -> (Vec<u8>, Vec<f32>) {
    let mut labels = vec![UNKNOWN; w * h];
    let mut prior = vec![0.0f32; w * h];
    if stamps.is_empty() {
        return (labels, prior);
    }
    let sx = working_scale * src_w.max(1) as f32 / w.max(1) as f32;
    let sy = working_scale * src_h.max(1) as f32 / h.max(1) as f32;
    for stamp in stamps {
        let cx = stamp.pos[0] * w as f32;
        let cy = stamp.pos[1] * h as f32;
        let rx = (stamp.radius * sx).max(1.0);
        let ry = (stamp.radius * sy).max(1.0);
        let outer = rx.max(ry) * 1.6;
        let x0 = (cx - outer).floor().max(0.0) as usize;
        let x1 = (cx + outer).ceil().min(w.saturating_sub(1) as f32) as usize;
        let y0 = (cy - outer).floor().max(0.0) as usize;
        let y1 = (cy + outer).ceil().min(h.saturating_sub(1) as f32) as usize;
        let sign = if stamp.label == LABEL_BACKGROUND {
            -1.0
        } else {
            1.0
        };
        for y in y0..=y1 {
            for x in x0..=x1 {
                let dx = (x as f32 + 0.5 - cx) / rx;
                let dy = (y as f32 + 0.5 - cy) / ry;
                let d = dx * dx + dy * dy;
                let i = y * w + x;
                if d <= 0.36 {
                    labels[i] = stamp.label;
                    prior[i] = sign;
                } else {
                    let falloff = ((-(d - 0.36) * 1.4).exp() * (1.0 - stamp.hardness * 0.4))
                        .clamp(0.0, 1.0);
                    if falloff > prior[i].abs() {
                        prior[i] = sign * falloff;
                    }
                }
            }
        }
    }
    (labels, prior)
}

fn unary_costs(
    colors: &[[f32; 3]],
    labels: &[u8],
    prior: &[f32],
    iterations: usize,
    balance: f32,
) -> (Vec<f32>, Vec<f32>, Vec<f32>) {
    let mut fg_samples = Vec::new();
    let mut bg_samples = Vec::new();
    for (i, color) in colors.iter().enumerate() {
        match labels[i] {
            LABEL_FOREGROUND => fg_samples.push(*color),
            LABEL_BACKGROUND => bg_samples.push(*color),
            _ => {
                // Regions outside all strokes are probable background, which
                // gives BG a useful model even when only FG was painted.
                if prior[i] <= 0.0 {
                    bg_samples.push(*color);
                }
            }
        }
    }
    let mut fg = Gmm::fit(&fg_samples, 5, true);
    let mut bg = Gmm::fit(&bg_samples, 5, false);
    let mut d_fg = vec![0.0; colors.len()];
    let mut d_bg = vec![0.0; colors.len()];
    let mut posterior = vec![0.0; colors.len()];

    for _ in 0..iterations.max(1) {
        for i in 0..colors.len() {
            let a = fg.score(colors[i]) + balance.ln();
            let b = bg.score(colors[i]);
            let m = a.max(b);
            let denom = ((a - m).exp() + (b - m).exp()).ln() + m;
            let p_fg = (a - denom).exp().clamp(1.0e-4, 1.0 - 1.0e-4);
            posterior[i] = p_fg;
            let soft = prior[i].clamp(-1.0, 1.0);
            let bias = 1.0 + soft.abs() * 1.6;
            d_fg[i] = (-(p_fg.ln()) * bias).clamp(0.0, 24.0);
            d_bg[i] = ((-(1.0 - p_fg).ln()) * bias).clamp(0.0, 24.0);
        }

        let mut next_fg = Vec::new();
        let mut next_bg = Vec::new();
        for i in 0..colors.len() {
            if labels[i] == LABEL_FOREGROUND {
                next_fg.push(colors[i]);
            } else if labels[i] == LABEL_BACKGROUND {
                next_bg.push(colors[i]);
            } else if d_fg[i] < d_bg[i] {
                next_fg.push(colors[i]);
            } else {
                next_bg.push(colors[i]);
            }
        }
        if !next_fg.is_empty() {
            fg = Gmm::fit(&next_fg, 5, true);
        }
        if !next_bg.is_empty() {
            bg = Gmm::fit(&next_bg, 5, false);
        }
    }

    // Final posterior after the last model refit, used for soft edge blending.
    for i in 0..colors.len() {
        let a = fg.score(colors[i]) + balance.ln();
        let b = bg.score(colors[i]);
        let m = a.max(b);
        let denom = ((a - m).exp() + (b - m).exp()).ln() + m;
        posterior[i] = (a - denom).exp();
    }
    (d_fg, d_bg, posterior)
}

fn cut_labels(
    w: usize,
    h: usize,
    colors: &[[f32; 3]],
    labels: &[u8],
    prior: &[f32],
    d_fg: &[f32],
    d_bg: &[f32],
    detail: f32,
) -> Vec<u8> {
    let n = w * h;
    let source = n;
    let sink = n + 1;
    let inf = 1.0e8f32;
    let mut flow = MaxFlow::new(n + 2);

    for i in 0..n {
        match labels[i] {
            LABEL_FOREGROUND => {
                flow.add_edge(source, i, inf);
                flow.add_edge(i, sink, 0.0);
            }
            LABEL_BACKGROUND => {
                flow.add_edge(source, i, 0.0);
                flow.add_edge(i, sink, inf);
            }
            _ => {
                // source->pixel is the cost of BG; pixel->sink is the cost of FG.
                flow.add_edge(source, i, d_bg[i]);
                flow.add_edge(i, sink, d_fg[i]);
            }
        }
    }

    let mut beta_sum = 0.0f32;
    let mut beta_count = 0usize;
    for y in 0..h {
        for x in 1..w {
            let i = y * w + x;
            beta_sum += dist2(colors[i], colors[i - 1]);
            beta_count += 1;
        }
    }
    let beta = if beta_count > 0 && beta_sum > 1.0e-6 {
        1.0 / (2.0 * (beta_sum / beta_count as f32))
    } else {
        0.5
    };
    let strength = 6.0 + detail * 8.0;
    let pair = |a: usize, b: usize| -> f32 {
        let d = dist2(colors[a], colors[b]);
        (strength * (-beta * d).exp()).clamp(0.02, strength)
    };
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if x + 1 < w {
                let p = pair(i, i + 1);
                flow.add_edge(i, i + 1, p);
                flow.add_edge(i + 1, i, p);
            }
            if y + 1 < h {
                let p = pair(i, i + w);
                flow.add_edge(i, i + w, p);
                flow.add_edge(i + w, i, p);
            }
        }
    }

    flow.max_flow(source, sink);
    let reachable = flow.reachable_from(source);
    let mut out = vec![LABEL_BACKGROUND; n];
    for i in 0..n {
        if reachable[i] {
            out[i] = LABEL_FOREGROUND;
        } else if labels[i] == LABEL_FOREGROUND && prior[i] > 0.9 {
            // A hard prompt can be cut away only if an equally hard competing
            // prompt touched the same pixel; keep the last stroke authoritative.
            out[i] = LABEL_FOREGROUND;
        }
    }
    out
}

fn box_blur(values: &[f32], w: usize, h: usize, radius: usize) -> Vec<f32> {
    if radius == 0 || w == 0 || h == 0 {
        return values.to_vec();
    }
    let r = radius as i32;
    let mut temp = vec![0.0f32; w * h];
    for y in 0..h {
        let mut sum = 0.0f32;
        for dx in -r..=r {
            sum += values[y * w + dx.clamp(0, w as i32 - 1) as usize];
        }
        let inv = 1.0 / (2 * r + 1) as f32;
        for x in 0..w {
            temp[y * w + x] = sum * inv;
            let out = (x as i32 - r).clamp(0, w as i32 - 1) as usize;
            let incoming = (x as i32 + r + 1).clamp(0, w as i32 - 1) as usize;
            sum += values[y * w + incoming] - values[y * w + out];
        }
    }
    let mut out = vec![0.0f32; w * h];
    for x in 0..w {
        let mut sum = 0.0f32;
        for dy in -r..=r {
            sum += temp[dy.clamp(0, h as i32 - 1) as usize * w + x];
        }
        let inv = 1.0 / (2 * r + 1) as f32;
        for y in 0..h {
            out[y * w + x] = sum * inv;
            let outgoing = (y as i32 - r).clamp(0, h as i32 - 1) as usize;
            let incoming = (y as i32 + r + 1).clamp(0, h as i32 - 1) as usize;
            sum += temp[incoming * w + x] - temp[outgoing * w + x];
        }
    }
    out
}

fn guided_filter(colors: &[[f32; 3]], alpha: &[f32], w: usize, h: usize, params: &Params) -> Vec<f32> {
    if params.feather <= 0.0 || params.detail_weight <= 0.0 {
        return alpha.to_vec();
    }
    let radius = (params.feather.round() as usize).clamp(1, 24);
    let guide: Vec<f32> = colors.iter().map(|c| luma(*c)).collect();
    let mean_g = box_blur(&guide, w, h, radius);
    let mean_a = box_blur(alpha, w, h, radius);
    let mut gg = vec![0.0f32; w * h];
    let mut ga = vec![0.0f32; w * h];
    for i in 0..w * h {
        gg[i] = guide[i] * guide[i];
        ga[i] = guide[i] * alpha[i];
    }
    let mean_gg = box_blur(&gg, w, h, radius);
    let mean_ga = box_blur(&ga, w, h, radius);
    let eps = (0.08 / params.detail_weight.max(0.01)).clamp(0.0005, 0.5);
    let mut out = Vec::with_capacity(w * h);
    for i in 0..w * h {
        let var = (mean_gg[i] - mean_g[i] * mean_g[i]).max(0.0);
        let cov = mean_ga[i] - mean_g[i] * mean_a[i];
        let a = cov / (var + eps);
        let b = mean_a[i] - a * mean_g[i];
        out.push((a * guide[i] + b).clamp(0.0, 1.0));
    }
    out
}

fn sample_bilinear(values: &[f32], w: usize, h: usize, x: f32, y: f32) -> f32 {
    if w == 0 || h == 0 {
        return 0.0;
    }
    let x = x.clamp(0.0, w as f32 - 1.0);
    let y = y.clamp(0.0, h as f32 - 1.0);
    let x0 = x.floor() as usize;
    let y0 = y.floor() as usize;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let top = values[y0 * w + x0] * (1.0 - fx) + values[y0 * w + x1] * fx;
    let bottom = values[y1 * w + x0] * (1.0 - fx) + values[y1 * w + x1] * fx;
    top * (1.0 - fy) + bottom * fy
}

fn grayscale(img: &Image) -> Vec<f32> {
    img.px
        .iter()
        .map(|p| luma([p[0], p[1], p[2]]))
        .collect()
}

/// Inverse block matching: for every target block find the most similar patch
/// in the reference frame, then sample the reference matte there.
fn warp_alpha(
    reference: &Image,
    target: &Image,
    reference_alpha: &[f32],
    params: &Params,
) -> Vec<f32> {
    let w = target.w;
    let h = target.h;
    if reference.w != w || reference.h != h || reference_alpha.len() != w * h {
        return vec![0.0; w * h];
    }
    let ref_gray = grayscale(reference);
    let target_gray = grayscale(target);
    let block = params.block.min(w.min(h).max(4)) / 2 * 2;
    let block = block.max(4);
    let step = params.step.max(2);
    let cols = (w + step - 1) / step + 1;
    let rows = (h + step - 1) / step + 1;
    let mut flow_x = vec![0.0f32; cols * rows];
    let mut flow_y = vec![0.0f32; cols * rows];

    for gy in 0..rows {
        for gx in 0..cols {
            let tx = (gx * step).min(w - 1);
            let ty = (gy * step).min(h - 1);
            let half = (block / 2) as i32;
            let mut best = (f32::INFINITY, tx as f32, ty as f32);
            for sy in (-(params.search as i32)..=params.search as i32).step_by(params.step) {
                for sx in (-(params.search as i32)..=params.search as i32).step_by(params.step) {
                    let rx = tx as i32 + sx;
                    let ry = ty as i32 + sy;
                    if rx < half || ry < half || rx >= w as i32 - half || ry >= h as i32 - half {
                        continue;
                    }
                    let mut cost = 0.0f32;
                    let mut count = 0usize;
                    for oy in (-half..=half).step_by(2) {
                        for ox in (-half..=half).step_by(2) {
                            let ty_sample = (ty as i32 + oy).clamp(0, h as i32 - 1) as usize;
                            let tx_sample = (tx as i32 + ox).clamp(0, w as i32 - 1) as usize;
                            let a = target_gray[ty_sample * w + tx_sample];
                            let b = ref_gray[(ry + oy) as usize * w + (rx + ox) as usize];
                            cost += (a - b).abs();
                            count += 1;
                        }
                    }
                    cost /= count.max(1) as f32;
                    if cost < best.0 {
                        best = (cost, rx as f32, ry as f32);
                    }
                }
            }
            let i = gy * cols + gx;
            flow_x[i] = best.1 - tx as f32;
            flow_y[i] = best.2 - ty as f32;
        }
    }

    let mut out = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            let gx = (x / step).min(cols - 1);
            let gy = (y / step).min(rows - 1);
            let gx1 = (gx + 1).min(cols - 1);
            let gy1 = (gy + 1).min(rows - 1);
            let fx = (x % step) as f32 / step as f32;
            let fy = (y % step) as f32 / step as f32;
            let top_x = flow_x[gy * cols + gx] * (1.0 - fx) + flow_x[gy * cols + gx1] * fx;
            let bottom_x = flow_x[gy1 * cols + gx] * (1.0 - fx) + flow_x[gy1 * cols + gx1] * fx;
            let top_y = flow_y[gy * cols + gx] * (1.0 - fx) + flow_y[gy * cols + gx1] * fx;
            let bottom_y = flow_y[gy1 * cols + gx] * (1.0 - fx) + flow_y[gy1 * cols + gx1] * fx;
            let dx = top_x * (1.0 - fy) + bottom_x * fy;
            let dy = top_y * (1.0 - fy) + bottom_y * fy;
            out.push(sample_bilinear(
                reference_alpha,
                w,
                h,
                x as f32 + 0.5 + dx,
                y as f32 + 0.5 + dy,
            ));
        }
    }
    out
}

fn segment_alpha(
    source: &Image,
    stamps: &[RotoBrushStamp],
    params: &Params,
    prior: Option<&[f32]>,
) -> (Vec<f32>, usize, usize) {
    let (ww, hh) = working_dimensions(source.w, source.h, params.working_size);
    let working = source.resized(ww, hh);
    let colors = working_color(&working);
    let scale = (ww as f32 / source.w.max(1) as f32 + hh as f32 / source.h.max(1) as f32) * 0.5;
    let (labels, mut stamp_prior) =
        constraints_and_prior(ww, hh, stamps, source.w, source.h, scale);
    if let Some(prior) = prior {
        if prior.len() == ww * hh {
            for i in 0..ww * hh {
                if labels[i] == UNKNOWN {
                    // A propagated matte is a soft prior only: strong strokes
                    // always win, but motion fills the unlabelled area.
                    stamp_prior[i] = ((prior[i] * 2.0 - 1.0) * 0.75).clamp(-1.0, 1.0);
                }
            }
        }
    }
    if labels.iter().all(|l| *l == UNKNOWN) && stamp_prior.iter().all(|p| p.abs() < 0.01) {
        return (vec![0.0; ww * hh], ww, hh);
    }

    let (d_fg, d_bg, posterior) = unary_costs(
        &colors,
        &labels,
        &stamp_prior,
        params.iterations,
        params.fg_balance,
    );
    let cut = cut_labels(
        ww, hh, &colors, &labels, &stamp_prior, &d_fg, &d_bg, params.detail_weight,
    );

    let mut alpha = Vec::with_capacity(ww * hh);
    for i in 0..ww * hh {
        let soft = posterior[i].clamp(0.0, 1.0);
        let base = if cut[i] == LABEL_FOREGROUND {
            0.65 + 0.35 * soft
        } else {
            0.35 * soft
        };
        alpha.push(base);
    }
    let alpha = guided_filter(&colors, &alpha, ww, hh, params);
    let alpha: Vec<f32> = alpha
        .into_iter()
        .map(|a| a.powf(params.gamma).clamp(0.0, 1.0))
        .collect();
    (alpha, ww, hh)
}

fn upsample_alpha(alpha: &[f32], w: usize, h: usize, ow: usize, oh: usize) -> Vec<f32> {
    if w == ow && h == oh {
        return alpha.to_vec();
    }
    let mut out = Vec::with_capacity(ow * oh);
    for y in 0..oh {
        let sy = (y as f32 + 0.5) * h as f32 / oh as f32 - 0.5;
        for x in 0..ow {
            let sx = (x as f32 + 0.5) * w as f32 / ow as f32 - 0.5;
            out.push(sample_bilinear(alpha, w, h, sx, sy));
        }
    }
    out
}

fn matte_image(alpha: &[f32], w: usize, h: usize) -> Image {
    let mut out = Image::new(w, h);
    for (i, a) in alpha.iter().enumerate() {
        out.px[i] = [*a, *a, *a, *a];
    }
    out
}

/// Inputs for WizaM temporal reuse. Both slices are optional: the engine
/// supplies the reference plate and, on repeat frames, an already computed
/// matte for that reference frame.
pub struct RotoBrushContext<'a> {
    pub reference_source: Option<&'a Image>,
    pub reference_matte: Option<&'a Image>,
}

/// Render the matte at `frame`. Source is the plate at that frame.
pub fn render(
    node: &Node,
    source: &Image,
    frame: i32,
    fmt: &Format,
    ctx: &RotoBrushContext<'_>,
) -> Image {
    let params = Params::from_node(node);
    let stamps = decode(node);
    let (ow, oh) = (fmt.width.max(1) as usize, fmt.height.max(1) as usize);
    let here: Vec<_> = stamps.iter().copied().filter(|s| s.frame == frame).collect();

    let prior = if params.propagate && here.is_empty() && frame != params.propagate_source {
        let reference_matte_owned: Option<Image>;
        let reference_matte = if let Some(matte) = ctx.reference_matte {
            Some(matte)
        } else if let Some(reference) = ctx.reference_source {
            let ref_stamps: Vec<_> = stamps
                .iter()
                .copied()
                .filter(|s| s.frame == params.propagate_source)
                .collect();
            let (alpha, ww, hh) = segment_alpha(reference, &ref_stamps, &params, None);
            reference_matte_owned = Some(matte_image(&alpha, ww, hh));
            reference_matte_owned.as_ref()
        } else {
            None
        };
        match (ctx.reference_source, reference_matte) {
            (Some(reference), Some(matte)) if reference.w == source.w && reference.h == source.h => {
                let (rw, rh) = working_dimensions(source.w, source.h, params.working_size);
                let ref_scaled = reference.resized(rw, rh);
                let matte_scaled = matte.resized(rw, rh);
                let ref_alpha: Vec<f32> = matte_scaled.px.iter().map(|p| p[3]).collect();
                Some(warp_alpha(
                    &ref_scaled,
                    &source.resized(rw, rh),
                    &ref_alpha,
                    &params,
                ))
            }
            _ => None,
        }
    } else {
        None
    };

    let effective_stamps = if here.is_empty() && prior.is_none() {
        // No prompts on this frame: fall back to the nearest painted frame so
        // a single-keyed reference still drives neighbouring frames when
        // propagation is deliberately switched off.
        let mut best_frame: Option<i32> = None;
        for stamp in &stamps {
            let distance = (stamp.frame - frame).abs();
            if best_frame.map_or(true, |best| distance < (best - frame).abs()) {
                best_frame = Some(stamp.frame);
            }
        }
        best_frame
            .map(|f| {
                stamps
                    .iter()
                    .copied()
                    .filter(|s| s.frame == f)
                    .collect()
            })
            .unwrap_or_default()
    } else {
        here
    };

    let (alpha, ww, hh) = segment_alpha(source, &effective_stamps, &params, prior.as_deref());
    matte_image(&upsample_alpha(&alpha, ww, hh, ow, oh), ow, oh)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Node, NodeKind};

    fn brush() -> Node {
        let mut node = Node::new(1, NodeKind::RotoBrush, "RotoBrush1".into(), [0.0, 0.0]);
        for param in NodeKind::RotoBrush.default_params() {
            node.params.push(param);
        }
        node
    }

    fn set_int(node: &mut Node, key: &str, value: i32) {
        if let Some(p) = node.param_mut(key) {
            p.value = Value::Int(value);
        }
    }

    fn synthetic(w: usize, h: usize) -> Image {
        let mut img = Image::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let fg = x >= w / 3 && x < w * 2 / 3 && y >= h / 4 && y < h * 3 / 4;
                img.px[y * w + x] = if fg {
                    [0.9, 0.08, 0.05, 1.0]
                } else {
                    [0.03, 0.08, 0.7, 1.0]
                };
            }
        }
        img
    }

    #[test]
    fn stamps_round_trip_and_respect_brush_spacing() {
        let mut node = brush();
        assert!(begin_stroke(&mut node, [0.5, 0.5], [1920, 1080], 12, false));
        assert!(!append_stamp(&mut node, [0.501, 0.5], [1920, 1080], 12, false));
        assert!(append_stamp(&mut node, [0.62, 0.5], [1920, 1080], 12, false));
        let stamps = decode(&node);
        assert_eq!(stamps.len(), 2);
        assert_eq!(stamps[0].frame, 12);
        assert_eq!(stamps[0].label, LABEL_FOREGROUND);
        set_int(&mut node, "brush_mode", 1);
        assert!(begin_stroke(&mut node, [0.2, 0.2], [1920, 1080], 12, false));
        assert_eq!(decode(&node)[2].label, LABEL_BACKGROUND);
    }

    #[test]
    fn graph_cut_extracts_a_stroked_foreground() {
        let img = synthetic(120, 80);
        let mut node = brush();
        set_int(&mut node, "working_size", 96);
        set_int(&mut node, "iterations", 3);
        node.set_f("edge_feather", 0.0);
        let stamps = vec![
            RotoBrushStamp {
                frame: 0,
                label: LABEL_FOREGROUND,
                pos: [0.5, 0.5],
                radius: 14.0,
                hardness: 0.6,
            },
            RotoBrushStamp {
                frame: 0,
                label: LABEL_BACKGROUND,
                pos: [0.08, 0.08],
                radius: 14.0,
                hardness: 0.6,
            },
        ];
        let (alpha, w, h) = segment_alpha(&img, &stamps, &Params::from_node(&node), None);
        assert_eq!((w, h), (96, 64));
        let centre = alpha[(h / 2) * w + w / 2];
        let corner = alpha[(h / 8) * w + w / 8];
        assert!(centre > 0.85, "foreground centre was {centre}");
        assert!(corner < 0.15, "background corner was {corner}");
    }

    #[test]
    fn render_emits_a_full_size_matte_from_stored_strokes() {
        let img = synthetic(120, 80);
        let mut node = brush();
        set_int(&mut node, "working_size", 96);
        set_int(&mut node, "iterations", 3);
        node.set_f("edge_feather", 0.0);
        let stamps = vec![
            RotoBrushStamp {
                frame: 3,
                label: LABEL_FOREGROUND,
                pos: [0.5, 0.5],
                radius: 14.0,
                hardness: 0.6,
            },
            RotoBrushStamp {
                frame: 3,
                label: LABEL_BACKGROUND,
                pos: [0.08, 0.08],
                radius: 14.0,
                hardness: 0.6,
            },
        ];
        encode(&mut node, &stamps);
        let fmt = Format {
            width: 120,
            height: 80,
            ..Format::default()
        };
        let ctx = RotoBrushContext {
            reference_source: None,
            reference_matte: None,
        };
        let out = render(&node, &img, 3, &fmt, &ctx);
        assert_eq!((out.w, out.h), (120, 80));
        assert!(out.px[(80 / 2) * 120 + 60][3] > 0.8);
        assert!(out.px[(80 / 8) * 120 + 8][3] < 0.2);
    }

    #[test]
    fn propagation_finds_a_translated_matte() {
        let base = synthetic(96, 64);
        let mut shifted = Image::new(96, 64);
        for y in 0..64 {
            for x in 0..96 {
                let sx = (x as i32 - 8).clamp(0, 95) as usize;
                shifted.px[y * 96 + x] = base.px[y * 96 + sx];
            }
        }
        let params = Params {
            working_size: 96,
            iterations: 2,
            fg_balance: 1.0,
            detail_weight: 1.0,
            feather: 0.0,
            gamma: 1.0,
            propagate: true,
            propagate_source: 0,
            search: 12,
            block: 12,
            step: 4,
        };
        let stamps = vec![
            RotoBrushStamp {
                frame: 0,
                label: LABEL_FOREGROUND,
                pos: [0.5, 0.5],
                radius: 10.0,
                hardness: 0.6,
            },
            RotoBrushStamp {
                frame: 0,
                label: LABEL_BACKGROUND,
                pos: [0.08, 0.08],
                radius: 10.0,
                hardness: 0.6,
            },
        ];
        let (reference_alpha, w, h) = segment_alpha(&base, &stamps, &params, None);
        let warped = warp_alpha(&base, &shifted, &reference_alpha, &params);
        let centre = warped[(h / 2) * w + w / 2];
        assert!(centre > 0.6, "shifted matte centre was {centre}");
    }
}
