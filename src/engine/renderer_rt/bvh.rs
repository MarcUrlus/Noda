//! Deterministic CPU BVH builder with SAH split selection.
//!
//! The same flattened node format is uploaded to WGSL. Internal nodes store
//! both children explicitly in `meta.x` and `meta.w`; leaf nodes store a first
//! index into `order` and a primitive count.

use glam::Vec3;
use rayon::join;

use super::layout::RtBvhNodeGpu;

pub const DEFAULT_MAX_LEAF_SIZE: usize = 4;
pub const DEFAULT_MAX_DEPTH: usize = 32;

const TRAVERSAL_COST: f32 = 1.0;
const INTERSECTION_COST: f32 = 1.0;
const STACK_SIZE: usize = 64;
const EPSILON: f32 = 1.0e-7;

#[derive(Clone, Copy, Debug)]
pub struct BvhOptions {
    pub max_leaf_size: usize,
    pub max_depth: usize,
}

impl Default for BvhOptions {
    fn default() -> Self {
        Self {
            max_leaf_size: DEFAULT_MAX_LEAF_SIZE,
            max_depth: DEFAULT_MAX_DEPTH,
        }
    }
}

#[derive(Clone, Debug)]
pub struct BvhPrimitive {
    pub id: u32,
    pub bmin: Vec3,
    pub bmax: Vec3,
}

impl BvhPrimitive {
    pub fn new(id: u32, bmin: Vec3, bmax: Vec3) -> Self {
        Self { id, bmin, bmax }
    }

    fn centroid(&self) -> Vec3 {
        (self.bmin + self.bmax) * 0.5
    }
}

#[derive(Clone, Debug)]
pub struct Bvh {
    pub nodes: Vec<RtBvhNodeGpu>,
    pub order: Vec<u32>,
    pub root: u32,
}

impl Bvh {
    pub fn is_empty(&self) -> bool {
        self.nodes
            .first()
            .is_some_and(|node| node.meta[1] == 0 && self.order.is_empty())
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Ray {
    pub origin: Vec3,
    pub direction: Vec3,
    pub inverse: Vec3,
    pub t_max: f32,
}

impl Ray {
    pub fn new(origin: Vec3, direction: Vec3, t_max: f32) -> Self {
        let direction = direction.normalize();
        let inverse = safe_inverse(direction);
        Self {
            origin,
            direction,
            inverse,
            t_max: t_max.max(0.0),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RayHit {
    pub t: f32,
    pub normal: Vec3,
    pub primitive: u32,
}

#[derive(Clone, Copy, Debug)]
struct Aabb {
    min: Vec3,
    max: Vec3,
}

impl Aabb {
    fn empty() -> Self {
        Self {
            min: Vec3::splat(f32::INFINITY),
            max: Vec3::splat(f32::NEG_INFINITY),
        }
    }

    fn union(self, other: Aabb) -> Aabb {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }

    fn area(&self) -> f32 {
        if self.min.x > self.max.x || self.min.y > self.max.y || self.min.z > self.max.z {
            return 0.0;
        }
        let d = self.max - self.min;
        2.0 * (d.x * d.y + d.y * d.z + d.z * d.x)
    }

    fn from_primitive(primitive: &BvhPrimitive) -> Aabb {
        Aabb {
            min: primitive.bmin,
            max: primitive.bmax,
        }
    }
}

#[derive(Debug)]
struct BuildNode {
    bounds: Aabb,
    left: Option<usize>,
    right: Option<usize>,
    primitives: Vec<u32>,
    axis: u32,
}

fn safe_inverse(direction: Vec3) -> Vec3 {
    fn component(value: f32) -> f32 {
        if value.abs() < EPSILON {
            if value.is_sign_negative() {
                -1.0 / EPSILON
            } else {
                1.0 / EPSILON
            }
        } else {
            1.0 / value
        }
    }
    Vec3::new(
        component(direction.x),
        component(direction.y),
        component(direction.z),
    )
}

/// Build a BVH from primitives. Construction is parallel but byte-for-byte
/// deterministic: each split is sorted by centroid then primitive id, and the
/// left result is always concatenated before the right.
pub fn build_bvh(primitives: Vec<BvhPrimitive>, options: BvhOptions) -> Bvh {
    let (tree, order) = build_node(primitives, 0, &options);
    let mut nodes = Vec::with_capacity(tree.len());
    let mut flat_order = Vec::with_capacity(order.len());
    let root = flatten(0, &tree, &mut nodes, &mut flat_order);
    Bvh {
        nodes,
        order: flat_order,
        root,
    }
}

fn build_node(
    primitives: Vec<BvhPrimitive>,
    depth: usize,
    options: &BvhOptions,
) -> (Vec<BuildNode>, Vec<u32>) {
    if primitives.is_empty() {
        return (
            vec![BuildNode {
                bounds: Aabb::empty(),
                left: None,
                right: None,
                primitives: Vec::new(),
                axis: 0,
            }],
            Vec::new(),
        );
    }

    let mut bounds = Aabb::empty();
    for primitive in &primitives {
        bounds = bounds.union(Aabb::from_primitive(primitive));
    }

    if primitives.len() <= options.max_leaf_size.max(1) || depth >= options.max_depth {
        let order: Vec<u32> = primitives.iter().map(|p| p.id).collect();
        return (
            vec![BuildNode {
                bounds,
                left: None,
                right: None,
                primitives: order.clone(),
                axis: 0,
            }],
            order,
        );
    }

    let Some((axis, split)) = best_split(&primitives, bounds) else {
        let order: Vec<u32> = primitives.iter().map(|p| p.id).collect();
        return (
            vec![BuildNode {
                bounds,
                left: None,
                right: None,
                primitives: order.clone(),
                axis: 0,
            }],
            order,
        );
    };

    let mut left_primitives = Vec::new();
    let mut right_primitives = Vec::new();
    for primitive in primitives {
        if primitive.centroid()[axis] < split {
            left_primitives.push(primitive);
        } else {
            right_primitives.push(primitive);
        }
    }
    if left_primitives.is_empty() || right_primitives.is_empty() {
        let all = left_primitives
            .into_iter()
            .chain(right_primitives)
            .collect::<Vec<_>>();
        let order: Vec<u32> = all.iter().map(|p| p.id).collect();
        return (
            vec![BuildNode {
                bounds,
                left: None,
                right: None,
                primitives: order.clone(),
                axis: 0,
            }],
            order,
        );
    }

    left_primitives.sort_by_key(|p| (p.centroid()[axis].to_bits(), p.id));
    right_primitives.sort_by_key(|p| (p.centroid()[axis].to_bits(), p.id));

    let options_copy = *options;
    let ((mut left_tree, left_order), (mut right_tree, right_order)) = join(
        || build_node(left_primitives, depth + 1, &options_copy),
        || build_node(right_primitives, depth + 1, &options_copy),
    );

    // Both subtrees contain indices relative to their own root. Once they are
    // appended under this node every child index must be shifted by the
    // subtree's base offset. Without this, nested subtrees keep pointing at
    // index 1 and flattening follows a self-loop instead of a tree.
    let left_root = 1usize;
    let right_root = 1usize + left_tree.len();
    let mut tree = Vec::with_capacity(1 + left_tree.len() + right_tree.len());
    tree.push(BuildNode {
        bounds,
        left: Some(left_root),
        right: Some(right_root),
        primitives: Vec::new(),
        axis: axis as u32,
    });
    rebase_children(&mut left_tree, left_root);
    rebase_children(&mut right_tree, right_root);
    tree.extend(left_tree);
    tree.extend(right_tree);

    let mut order = left_order;
    order.extend(right_order);
    (tree, order)
}

fn rebase_children(tree: &mut [BuildNode], offset: usize) {
    for node in tree {
        if let Some(left) = node.left {
            node.left = Some(left + offset);
        }
        if let Some(right) = node.right {
            node.right = Some(right + offset);
        }
    }
}

fn best_split(primitives: &[BvhPrimitive], bounds: Aabb) -> Option<(usize, f32)> {
    let parent_area = bounds.area();
    if parent_area <= 0.0 {
        return None;
    }

    let leaf_cost = INTERSECTION_COST * primitives.len() as f32;
    let mut best_cost = leaf_cost;
    let mut best = None;

    for axis in 0..3 {
        let mut sorted: Vec<&BvhPrimitive> = primitives.iter().collect();
        sorted.sort_by_key(|p| (p.centroid()[axis].to_bits(), p.id));

        let n = sorted.len();
        if n < 2 {
            continue;
        }

        let mut prefix = vec![Aabb::empty(); n];
        let mut suffix = vec![Aabb::empty(); n];
        for (i, primitive) in sorted.iter().enumerate() {
            let boxed = Aabb::from_primitive(primitive);
            prefix[i] = if i == 0 {
                boxed
            } else {
                prefix[i - 1].union(boxed)
            };
        }
        for (i, primitive) in sorted.iter().enumerate().rev() {
            let boxed = Aabb::from_primitive(primitive);
            suffix[i] = if i + 1 == n {
                boxed
            } else {
                suffix[i + 1].union(boxed)
            };
        }

        for i in 0..n - 1 {
            let left_area = prefix[i].area();
            let right_area = suffix[i + 1].area();
            let cost = TRAVERSAL_COST
                + (left_area * (i + 1) as f32 + right_area * (n - i - 1) as f32) / parent_area;
            if cost < best_cost {
                best_cost = cost;
                let a = sorted[i].centroid()[axis];
                let b = sorted[i + 1].centroid()[axis];
                best = Some((axis, (a + b) * 0.5));
            }
        }
    }

    best
}

#[derive(Clone, Copy)]
struct FlattenFrame {
    node_index: usize,
    flat_index: u32,
    next_child: u8,
}

fn push_flat_node(
    node: &BuildNode,
    nodes: &mut Vec<RtBvhNodeGpu>,
    order: &mut Vec<u32>,
) -> u32 {
    let flat_index = nodes.len() as u32;
    nodes.push(RtBvhNodeGpu {
        bmin: [node.bounds.min.x, node.bounds.min.y, node.bounds.min.z, 0.0],
        bmax: [node.bounds.max.x, node.bounds.max.y, node.bounds.max.z, 0.0],
        meta: [0, 0, node.axis, 0],
    });
    if !node.primitives.is_empty() {
        let first = order.len() as u32;
        order.extend_from_slice(&node.primitives);
        nodes[flat_index as usize].meta[0] = first;
        nodes[flat_index as usize].meta[1] = node.primitives.len() as u32;
    }
    flat_index
}

/// Flatten without recursion. The old recursive walk could exhaust the stack
/// when an index was wrong; an explicit stack keeps depth bounded by the
/// number of nodes and makes malformed indices skippable.
fn flatten(
    root: usize,
    tree: &[BuildNode],
    nodes: &mut Vec<RtBvhNodeGpu>,
    order: &mut Vec<u32>,
) -> u32 {
    let root_flat = push_flat_node(&tree[root], nodes, order);
    let mut stack = vec![FlattenFrame {
        node_index: root,
        flat_index: root_flat,
        next_child: 0,
    }];

    while let Some(frame) = stack.last_mut() {
        let node = &tree[frame.node_index];
        let leaf = !node.primitives.is_empty() || (node.left.is_none() && node.right.is_none());
        if leaf || frame.next_child >= 2 {
            stack.pop();
            continue;
        }

        let slot = frame.next_child;
        let child = if slot == 0 { node.left } else { node.right };
        let parent_flat = frame.flat_index;
        frame.next_child += 1;

        if let Some(child_index) = child {
            if child_index >= tree.len() {
                continue;
            }
            let child_flat = push_flat_node(&tree[child_index], nodes, order);
            nodes[parent_flat as usize].meta[if slot == 0 { 0 } else { 3 }] = child_flat;
            stack.push(FlattenFrame {
                node_index: child_index,
                flat_index: child_flat,
                next_child: 0,
            });
        }
    }
    root_flat
}

fn aabb_hit(node: &RtBvhNodeGpu, ray: &Ray, t_max: f32) -> bool {
    let inv = ray.inverse;
    let t0 = Vec3::new(
        (node.bmin[0] - ray.origin.x) * inv.x,
        (node.bmin[1] - ray.origin.y) * inv.y,
        (node.bmin[2] - ray.origin.z) * inv.z,
    );
    let t1 = Vec3::new(
        (node.bmax[0] - ray.origin.x) * inv.x,
        (node.bmax[1] - ray.origin.y) * inv.y,
        (node.bmax[2] - ray.origin.z) * inv.z,
    );
    let near = t0.min(t1);
    let far = t0.max(t1);
    let t_near = near.x.max(near.y).max(near.z);
    let t_far = far.x.min(far.y).min(far.z);
    t_far >= t_near.max(0.0) && t_near <= t_max
}

/// Walk a flattened BVH, calling `visit` once per primitive in a hit leaf.
pub fn traverse_closest(
    bvh: &Bvh,
    ray: Ray,
    mut visit: impl FnMut(u32, f32) -> Option<RayHit>,
) -> Option<RayHit> {
    if bvh.nodes.is_empty() {
        return None;
    }
    let mut stack = [0u32; STACK_SIZE];
    let mut stack_len = 0usize;
    stack[stack_len] = bvh.root;
    stack_len += 1;

    let mut best: Option<RayHit> = None;
    let mut t_max = ray.t_max;

    while stack_len > 0 {
        stack_len -= 1;
        let node = &bvh.nodes[stack[stack_len] as usize];
        if !aabb_hit(node, &ray, t_max) {
            continue;
        }
        if node.meta[1] > 0 {
            let first = node.meta[0] as usize;
            let count = node.meta[1] as usize;
            for index in first..first.saturating_add(count).min(bvh.order.len()) {
                if let Some(hit) = visit(bvh.order[index], t_max) {
                    if hit.t > EPSILON && hit.t < t_max {
                        t_max = hit.t;
                        best = Some(hit);
                    }
                }
            }
        } else {
            for child in [node.meta[0], node.meta[3]] {
                if stack_len + 1 < STACK_SIZE {
                    stack[stack_len] = child;
                    stack_len += 1;
                }
            }
        }
    }
    best
}

/// Two-sided Möller–Trumbore intersection used by tests and CPU reference code.
pub fn intersect_triangle(a: Vec3, b: Vec3, c: Vec3, ray: &Ray, t_max: f32) -> Option<RayHit> {
    let edge1 = b - a;
    let edge2 = c - a;
    let pvec = ray.direction.cross(edge2);
    let det = edge1.dot(pvec);
    if det.abs() < 1.0e-10 {
        return None;
    }
    let inv_det = 1.0 / det;
    let tvec = ray.origin - a;
    let u = tvec.dot(pvec) * inv_det;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let qvec = tvec.cross(edge1);
    let v = ray.direction.dot(qvec) * inv_det;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = edge2.dot(qvec) * inv_det;
    if t <= EPSILON || t >= t_max {
        return None;
    }
    let mut normal = edge1.cross(edge2);
    if normal.length_squared() <= 0.0 {
        return None;
    }
    normal = normal.normalize();
    if det < 0.0 {
        normal = -normal;
    }
    Some(RayHit {
        t,
        normal,
        primitive: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn triangle_soup(count: usize) -> (Vec<BvhPrimitive>, Vec<[Vec3; 3]>) {
        let mut primitives = Vec::new();
        let mut triangles = Vec::new();
        for i in 0..count {
            let z = -(i as f32) - 1.0;
            let a = Vec3::new(-1.0, -1.0, z);
            let b = Vec3::new(1.0, -1.0, z);
            let c = Vec3::new(0.0, 1.0, z);
            primitives.push(BvhPrimitive::new(
                i as u32,
                a.min(b).min(c),
                a.max(b).max(c),
            ));
            triangles.push([a, b, c]);
        }
        (primitives, triangles)
    }

    /// A grid of small triangles forces several recursive splits, which is
    /// where subtree indices must be rebased before flattening.
    fn nested_soup() -> Vec<BvhPrimitive> {
        let mut primitives = Vec::new();
        for z in 0..2 {
            for y in 0..8 {
                for x in 0..8 {
                    let id = primitives.len() as u32;
                    let c = Vec3::new(x as f32, y as f32, z as f32 * 2.0);
                    let a = c + Vec3::new(-0.2, -0.2, 0.0);
                    let b = c + Vec3::new(0.2, -0.2, 0.0);
                    let d = c + Vec3::new(0.0, 0.2, 0.0);
                    primitives.push(BvhPrimitive::new(
                        id,
                        a.min(b).min(d),
                        a.max(b).max(d),
                    ));
                }
            }
        }
        primitives
    }

    #[test]
    fn empty_scene_builds_a_single_leaf() {
        let bvh = build_bvh(Vec::new(), BvhOptions::default());
        assert!(bvh.is_empty());
        assert_eq!(bvh.nodes.len(), 1);
        assert_eq!(bvh.nodes[0].meta[1], 0);
    }

    #[test]
    fn flattened_leaf_order_covers_every_primitive_once() {
        let (primitives, _) = triangle_soup(17);
        let bvh = build_bvh(primitives, BvhOptions::default());
        let mut seen = vec![false; 17];
        for id in &bvh.order {
            let slot = &mut seen[*id as usize];
            assert!(!*slot, "primitive {id} appears twice");
            *slot = true;
        }
        assert!(seen.into_iter().all(|value| value));
    }

    #[test]
    fn nested_subtree_indices_are_rebased_before_flattening() {
        let primitives = nested_soup();
        let options = BvhOptions::default();
        let (tree, _) = build_node(primitives.clone(), 0, &options);
        assert!(tree.len() > 3, "fixture must force nested BVH splits");

        for (index, node) in tree.iter().enumerate() {
            if !node.primitives.is_empty() {
                continue;
            }
            if let Some(left) = node.left {
                assert!(left > index, "node {index} points back to {left}");
            }
            if let Some(right) = node.right {
                assert!(right > index, "node {index} points back to {right}");
            }
        }

        let bvh = build_bvh(primitives, options);
        assert_eq!(bvh.nodes.len(), tree.len());
        let mut seen = vec![false; 128];
        for id in &bvh.order {
            let slot = &mut seen[*id as usize];
            assert!(!*slot, "primitive {id} appears twice");
            *slot = true;
        }
        assert!(seen.into_iter().all(|value| value));
    }

    #[test]
    fn parallel_build_is_byte_deterministic() {
        let (primitives, _) = triangle_soup(31);
        let a = build_bvh(primitives.clone(), BvhOptions::default());
        let b = build_bvh(primitives, BvhOptions::default());
        assert_eq!(a.root, b.root);
        assert_eq!(a.order, b.order);
        for (left, right) in a.nodes.iter().zip(&b.nodes) {
            assert_eq!(left.bmin, right.bmin);
            assert_eq!(left.bmax, right.bmax);
            assert_eq!(left.meta, right.meta);
        }
    }

    #[test]
    fn bvh_matches_brute_force_closest_hit() {
        let (primitives, triangles) = triangle_soup(12);
        let bvh = build_bvh(primitives, BvhOptions::default());

        for (x, y) in [(-0.4, 0.0), (0.0, 0.2), (0.5, -0.4)] {
            let ray = Ray::new(Vec3::new(x, y, 0.0), Vec3::new(0.0, 0.0, -1.0), 100.0);
            let bvh_hit = traverse_closest(&bvh, ray, |id, t_max| {
                let [a, b, c] = triangles[id as usize];
                intersect_triangle(a, b, c, &ray, t_max).map(|mut hit| {
                    hit.primitive = id;
                    hit
                })
            });

            let mut brute: Option<RayHit> = None;
            for (id, [a, b, c]) in triangles.iter().enumerate() {
                if let Some(mut hit) = intersect_triangle(*a, *b, *c, &ray, 100.0) {
                    hit.primitive = id as u32;
                    let better = match brute {
                        None => true,
                        Some(current) => hit.t < current.t,
                    };
                    if better {
                        brute = Some(hit);
                    }
                }
            }

            let hit = bvh_hit.expect("centre ray must hit the triangle stack");
            let expected = brute.expect("brute force must hit the same stack");
            assert!((hit.t - expected.t).abs() < 1.0e-5);
            assert_eq!(hit.primitive, expected.primitive);
        }
    }
}
