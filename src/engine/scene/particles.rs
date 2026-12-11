//! Deterministic CPU particle simulation for `Particle3D`.
//!
//! Effect Craft (MIT/Apache) was studied for *behaviour only*: a fixed 60 Hz
//! step, seeded per-particle randomness, an ellipsoidal producer, continuous
//! birth rate, gravity with exponential resistance, and simple sprite sprites.
//! No Effect Craft source is used here. The simulator replays from time zero on
//! every render, so scrubbing and headless range renders are reproducible and
//! a project never carries hidden mutable simulation state.

use super::math::{Mat4, Vec3};
use crate::engine::Image;
use crate::model::Node;

/// Steps simulated per second of comp time. Matches the 60 Hz convention used
/// by the classic particle effects Effect Craft reproduces.
const SPS: f32 = 60.0;

/// Upper bound on replayed steps. Ten comp seconds at 60 Hz is enough for any
/// particle whose longevity is under a minute and keeps a late-frame scrub from
/// burning unbounded CPU.
const MAX_STEPS: usize = 600;

/// A compiled billboard instance. The renderer and viewport orient it towards
/// their active camera, so only the world position and size are stored here.
#[derive(Clone, Debug)]
pub struct ParticleSprite {
    pub position: Vec3,
    pub size: f32,
    pub shape: usize,
}

/// One live particle.
#[derive(Clone, Debug)]
pub struct Particle {
    pub p: Vec3,
    pub v: Vec3,
    pub age: f32,
    pub life: f32,
    /// Stable per-particle random in `[0, 1)`, used for colour jitter.
    pub rnd: f32,
}

/// All the knobs the simulator needs, copied from a node once per compile.
#[derive(Clone, Debug)]
pub struct EmitterParams {
    pub rate: f32,
    pub life: f32,
    pub radius: Vec3,
    pub speed: f32,
    pub gravity: Vec3,
    pub resistance: f32,
    pub axis: Vec3,
    pub spread_deg: f32,
    pub seed: u32,
    pub max: usize,
    pub offset: Vec3,
    pub scale: f32,
}

impl EmitterParams {
    /// Read the emitter knobs from a `Particle3D` node.
    pub fn from_node(n: &Node) -> Self {
        Self {
            rate: n.f("birth_rate").max(0.0),
            life: n.f("longevity").max(0.01),
            radius: Vec3::new(
                n.f("radius_x").max(0.0),
                n.f("radius_y").max(0.0),
                n.f("radius_z").max(0.0),
            ),
            speed: n.f("velocity").max(0.0),
            gravity: Vec3::new(n.f("gravity_x"), n.f("gravity_y"), n.f("gravity_z")),
            resistance: n.f("resistance").max(0.0),
            axis: Vec3::new(n.f("axis_x"), n.f("axis_y"), n.f("axis_z")),
            spread_deg: n.f("spread").clamp(0.0, 180.0),
            seed: n.i("seed").max(0) as u32,
            max: n.i("max_particles").clamp(1, 20000) as usize,
            offset: Vec3::new(n.f("translate_x"), n.f("translate_y"), n.f("translate_z")),
            scale: n.f("scale").max(1e-3),
        }
    }
}

/// Integer hash to a stable float. No global RNG means the same node, seed and
/// frame always produce the same particle, whatever else has been rendered.
fn h(id: u32, channel: u32, seed: u32) -> f32 {
    let mut x = id
        .wrapping_mul(0x9e37_79b9)
        ^ channel.wrapping_mul(0x85eb_ca6b)
        ^ seed.wrapping_mul(0xc2b2_ae35);
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x as f32 / u32::MAX as f32
}

fn rand_dir(id: u32, channel: u32, seed: u32) -> Vec3 {
    let z = h(id, channel, seed) * 2.0 - 1.0;
    let a = h(id, channel + 1, seed) * std::f32::consts::TAU;
    let r = (1.0 - z * z).max(0.0).sqrt();
    Vec3::new(r * a.cos(), r * a.sin(), z)
}

fn normalize(v: Vec3) -> Vec3 {
    let len = (v.x * v.x + v.y * v.y + v.z * v.z).sqrt();
    if len > 1e-6 {
        Vec3::new(v.x / len, v.y / len, v.z / len)
    } else {
        Vec3::new(0.0, 1.0, 0.0)
    }
}

fn spawn(p: &EmitterParams, id: u32) -> Particle {
    // Uniform inside the producer ellipsoid.
    let dir = rand_dir(id, 1, p.seed);
    let rr = h(id, 3, p.seed).powf(1.0 / 3.0);
    let position = Vec3::new(
        dir.x * p.radius.x * rr,
        dir.y * p.radius.y * rr,
        dir.z * p.radius.z * rr,
    );
    let jitter = rand_dir(id, 5, p.seed);
    let spread = (p.spread_deg * 0.5).to_radians().tan();
    let base = if p.axis.length_squared() > 1e-8 {
        normalize(p.axis)
    } else {
        jitter
    };
    let direction = normalize(Vec3::new(
        base.x + jitter.x * spread,
        base.y + jitter.y * spread,
        base.z + jitter.z * spread,
    ));
    let speed = p.speed * (0.5 + 0.5 * h(id, 9, p.seed));
    Particle {
        p: position + p.offset,
        v: direction * speed,
        age: 0.0,
        life: p.life * (0.8 + 0.4 * h(id, 10, p.seed)),
        rnd: h(id, 11, p.seed),
    }
}

/// Replay the emitter from the start of the comp to `frame` at `fps`.
pub fn simulate_particles(p: &EmitterParams, frame: i32, fps: f32) -> Vec<Particle> {
    let time_seconds = frame as f32 / fps.max(1.0);
    if p.rate <= 0.0 || time_seconds <= 0.0 {
        return Vec::new();
    }
    let steps = ((time_seconds * SPS).floor() as usize).min(MAX_STEPS);
    let dt = 1.0 / SPS;
    let mut parts = Vec::new();
    let mut carry = 0.0_f32;
    let mut next_id = 0_u32;
    let damp = (-p.resistance * dt).exp();
    for _ in 0..steps {
        carry += p.rate * dt;
        while carry >= 1.0 && parts.len() < p.max {
            carry -= 1.0;
            parts.push(spawn(p, next_id));
            next_id = next_id.wrapping_add(1);
        }
        for q in &mut parts {
            q.age += dt;
            q.v = (q.v + p.gravity * dt) * damp;
            q.p = q.p + q.v * dt;
        }
        parts.retain(|q| q.age < q.life);
    }
    parts
}

/// Build an object-to-world matrix for a camera-facing sprite. `right` and
/// `up` come from the active camera/view, so the quad always presents its
/// texture square to the eye.
pub fn billboard_world(right: Vec3, up: Vec3, position: Vec3, size: f32) -> Mat4 {
    let normal = Vec3::new(
        right.y * up.z - right.z * up.y,
        right.z * up.x - right.x * up.z,
        right.x * up.y - right.y * up.x,
    );
    Mat4::from_rows([
        [right.x * size, right.y * size, right.z * size, position.x],
        [up.x * size, up.y * size, up.z * size, position.y],
        [normal.x * size, normal.y * size, normal.z * size, position.z],
        [0.0, 0.0, 0.0, 1.0],
    ])
}

/// A small premultiplied-white sprite used by every particle of one shape.
/// Per-particle colour and fade are applied through the card tint.
pub fn sprite_image(shape: usize) -> Image {
    const N: usize = 32;
    let mut img = Image::new(N, N);
    for y in 0..N {
        for x in 0..N {
            let u = (x as f32 + 0.5) / N as f32 * 2.0 - 1.0;
            let v = (y as f32 + 0.5) / N as f32 * 2.0 - 1.0;
            let r = (u * u + v * v).sqrt();
            let a = match shape {
                1 => (0.92 - r).clamp(0.0, 1.0) * 12.0, // hard disc
                2 => {
                    if u.abs() < 0.8 && v.abs() < 0.8 {
                        1.0
                    } else {
                        0.0
                    }
                }
                3 => {
                    let arm = u.abs().max(v.abs());
                    let diag = (u.abs() + v.abs()) * 0.55;
                    (1.0 - arm.min(diag)).clamp(0.0, 1.0) * 5.0
                }
                _ => (-r * r * 4.0).exp(), // soft falloff
            }
            .clamp(0.0, 1.0);
            img.px[y * N + x] = [a, a, a, a];
        }
    }
    img
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Value;

    fn params() -> EmitterParams {
        EmitterParams {
            rate: 60.0,
            life: 1.0,
            radius: Vec3::ZERO,
            speed: 1.0,
            gravity: Vec3::ZERO,
            resistance: 0.0,
            axis: Vec3::new(0.0, 1.0, 0.0),
            spread_deg: 0.0,
            seed: 7,
            max: 200,
            offset: Vec3::ZERO,
            scale: 1.0,
        }
    }

    #[test]
    fn simulation_is_deterministic_and_bounded() {
        let p = params();
        let a = simulate_particles(&p, 12, 24.0);
        let b = simulate_particles(&p, 12, 24.0);
        assert_eq!(a.len(), 30);
        assert_eq!(a.len(), b.len());
        for (x, y) in a.iter().zip(b.iter()) {
            assert_eq!(x.p, y.p);
            assert_eq!(x.v, y.v);
        }
    }

    #[test]
    fn gravity_and_resistance_change_the_path() {
        let mut p = params();
        p.spread_deg = 180.0;
        let free = simulate_particles(&p, 12, 24.0);
        p.gravity = Vec3::new(0.0, -5.0, 0.0);
        p.resistance = 2.0;
        let falling = simulate_particles(&p, 12, 24.0);
        assert_ne!(free[0].p, falling[0].p);
        assert!(falling[0].p.y < free[0].p.y);
    }

    #[test]
    fn max_particles_caps_the_buffer() {
        let mut p = params();
        p.rate = 1000.0;
        p.max = 25;
        p.life = 60.0;
        assert_eq!(simulate_particles(&p, 24, 24.0).len(), 25);
    }

    #[test]
    fn node_params_are_read() {
        let mut g = crate::model::Graph::new();
        let id = g.add_node(crate::model::NodeKind::Particle3D, [0.0, 0.0]);
        let n = g.node_mut(id).unwrap();
        n.param_mut("birth_rate").unwrap().value = Value::Float(12.0);
        n.param_mut("gravity_y").unwrap().value = Value::Float(-3.0);
        let p = EmitterParams::from_node(n);
        assert_eq!(p.rate, 12.0);
        assert_eq!(p.gravity.y, -3.0);
    }

    #[test]
    fn sprites_have_visible_centres() {
        for shape in 0..4 {
            let img = sprite_image(shape);
            assert!(img.pixel_at(16, 16)[3] > 0.5, "shape {shape}");
        }
    }
}
