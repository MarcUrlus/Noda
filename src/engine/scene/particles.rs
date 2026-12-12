//! Deterministic CPU particle simulation for `Particle3D`.
//!
//! Two models live side by side:
//!
//! * `Legacy` is the original Effect-Craft-style emitter: fixed 60 Hz replay,
//!   seeded per-particle randomness, an ellipsoidal producer, continuous birth
//!   rate, exponential resistance and simple sprite shapes. Old projects keep
//!   this model through project version 25.
//! * `Fyrox` mirrors the open-source Fyrox engine's particle system: a base
//!   emitter with cuboid/sphere/cylinder shapes, independent ranges for
//!   lifetime, size, growth, velocity, rotation and spin, a system-wide
//!   acceleration and colour-over-lifetime gradient, local/world coordinates
//!   and a seeded deterministic RNG. Fyrox's `StdRng` is replaced here by an
//!   integer hash so a frame can be replayed from zero without hidden state.
//!   Its cylinder emitter is also fixed to initialise the base particle fields
//!   (upstream forgot to call `BaseEmitter::emit`).
//!
//! Simulation happens at render time. A project never carries mutable
//! simulation state, so scrubbing and headless range renders are reproducible.

use super::math::{Mat4, Vec3};
use crate::engine::Image;
use crate::model::Node;

/// Steps simulated per second of comp time. Matches the 60 Hz convention used
/// by Fyrox and the classic particle effects Effect Craft reproduces.
const SPS: f32 = 60.0;

/// Upper bound on replayed steps. Ten comp seconds at 60 Hz is enough for any
/// particle whose longevity is under a minute and keeps a late-frame scrub from
/// burning unbounded CPU.
const MAX_STEPS: usize = 600;

/// Shape of the volume in which a Fyrox-style emitter gives birth to particles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmitterShape {
    Cuboid,
    Sphere,
    Cylinder,
    /// Flat rectangle in the emitter's XY plane. Our own addition, useful for
    /// sheets of sparks, rain curtains and particle-fed card fields.
    Plane,
}

impl EmitterShape {
    pub fn from_i32(value: i32) -> Self {
        match value {
            0 => Self::Cuboid,
            2 => Self::Cylinder,
            3 => Self::Plane,
            _ => Self::Sphere,
        }
    }

    pub fn as_i32(self) -> i32 {
        match self {
            Self::Cuboid => 0,
            Self::Sphere => 1,
            Self::Cylinder => 2,
            Self::Plane => 3,
        }
    }
}

/// A closed min/max range. Fyrox uses `std::ops::Range`, but a compositing
/// inspector needs editable endpoints and must survive a reversed drag.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FxRange {
    pub min: f32,
    pub max: f32,
}

impl FxRange {
    fn new(a: f32, b: f32) -> Self {
        if a <= b {
            Self { min: a, max: b }
        } else {
            Self { min: b, max: a }
        }
    }

    fn random(self, id: u32, channel: u32, seed: u32) -> f32 {
        self.min + (self.max - self.min) * h(id, channel, seed)
    }
}

/// All Fyrox emitter and system controls for one `Particle3D` node.
#[derive(Clone, Debug)]
pub struct FxEmitter {
    pub shape: EmitterShape,
    pub position: Vec3,
    pub spawn_rate: f32,
    pub max_particles: usize,
    pub life: FxRange,
    pub size: FxRange,
    pub size_modifier: FxRange,
    pub velocity: [FxRange; 3],
    pub rotation_speed: FxRange,
    pub rotation: FxRange,
    pub resurrect: bool,
    pub acceleration: Vec3,
    pub radius: f32,
    pub width: f32,
    pub height: f32,
    pub depth: f32,
    pub colour_start: [f32; 4],
    pub colour_end: [f32; 4],
    pub world_space: bool,
    pub face_camera: bool,
    pub visible_distance: f32,
    pub fadeout_margin: f32,
    pub seed: u32,
}

/// A compiled billboard instance. The renderer and viewport orient it towards
/// their active camera, so only the world position and size are stored here.
#[derive(Clone, Debug)]
pub struct ParticleSprite {
    pub position: Vec3,
    pub size: f32,
    pub shape: usize,
}

/// One live particle. The legacy fields are deliberately kept first so old
/// code that reads `p`, `v`, `age` or `life` stays unchanged.
#[derive(Clone, Debug)]
pub struct Particle {
    pub p: Vec3,
    pub v: Vec3,
    pub age: f32,
    pub life: f32,
    /// Stable per-particle random in `[0, 1)`, used for colour jitter.
    pub rnd: f32,
    /// Fyrox sprite size, size growth, billboard rotation and spin.
    pub size: f32,
    pub size_modifier: f32,
    pub rotation: f32,
    pub rotation_speed: f32,
    /// Colour evaluated from the system's over-lifetime gradient.
    pub colour: [f32; 4],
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
    /// `None` selects the legacy emitter. New nodes carry the Fyrox controls.
    pub fx: Option<FxEmitter>,
}

impl EmitterParams {
    /// Read the emitter knobs from a `Particle3D` node.
    pub fn from_node(n: &Node) -> Self {
        use crate::model::node::{
            PARTICLE_EMITTER_KEY, PARTICLE_FACE_CAMERA_KEY, PARTICLE_MODEL_FYROX,
            PARTICLE_MODEL_KEY,
        };
        let fx = if n.e(PARTICLE_MODEL_KEY) == PARTICLE_MODEL_FYROX {
            let velocity = |axis: &str| {
                FxRange::new(n.f(&format!("fx_vel_{axis}_min")), n.f(&format!("fx_vel_{axis}_max")))
            };
            Some(FxEmitter {
                shape: EmitterShape::from_i32(n.e(PARTICLE_EMITTER_KEY) as i32),
                position: Vec3::new(
                    n.f("fx_offset_x"),
                    n.f("fx_offset_y"),
                    n.f("fx_offset_z"),
                ),
                spawn_rate: n.f("fx_spawn_rate").max(0.0),
                max_particles: n.i("fx_max_particles").clamp(1, 20000) as usize,
                life: FxRange::new(n.f("fx_life_min").max(0.01), n.f("fx_life_max").max(0.01)),
                size: FxRange::new(n.f("fx_size_min").max(0.0), n.f("fx_size_max").max(0.0)),
                size_modifier: FxRange::new(
                    n.f("fx_size_mod_min"),
                    n.f("fx_size_mod_max"),
                ),
                velocity: [velocity("x"), velocity("y"), velocity("z")],
                rotation_speed: FxRange::new(
                    n.f("fx_rot_speed_min"),
                    n.f("fx_rot_speed_max"),
                ),
                rotation: FxRange::new(n.f("fx_rot_min"), n.f("fx_rot_max")),
                resurrect: n.b("fx_resurrect"),
                acceleration: Vec3::new(
                    n.f("fx_accel_x"),
                    n.f("fx_accel_y"),
                    n.f("fx_accel_z"),
                ),
                radius: n.f("fx_radius").max(0.0),
                width: n.f("fx_width").max(0.0),
                height: n.f("fx_height").max(0.0),
                depth: n.f("fx_depth").max(0.0),
                colour_start: n.c("color"),
                colour_end: n.c("end_color"),
                world_space: n.e("fx_coordinate_system") == 1,
                face_camera: n.b(PARTICLE_FACE_CAMERA_KEY),
                visible_distance: n.f("fx_visible_distance").max(0.0),
                fadeout_margin: n.f("fx_fadeout_margin").max(0.0),
                seed: n.i("seed").max(0) as u32,
            })
        } else {
            None
        };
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
            fx,
        }
    }

    /// True when the Fyrox model is active for this node.
    pub fn is_fyrox(&self) -> bool {
        self.fx.is_some()
    }

    /// True when particles keep their emitted world position instead of moving
    /// with the emitter transform.
    pub fn world_space(&self) -> bool {
        self.fx.as_ref().is_some_and(|fx| fx.world_space)
    }

    /// True when sprites are turned towards the active camera. The legacy
    /// emitter always faced the camera and has no knob to change that.
    pub fn face_camera(&self) -> bool {
        self.fx.as_ref().map_or(true, |fx| fx.face_camera)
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

fn rand_in(min: f32, max: f32, id: u32, channel: u32, seed: u32) -> f32 {
    FxRange::new(min, max).random(id, channel, seed)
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

fn spawn_legacy(p: &EmitterParams, id: u32) -> Particle {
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
        size: 1.0,
        size_modifier: 0.0,
        rotation: 0.0,
        rotation_speed: 0.0,
        colour: [1.0, 1.0, 1.0, 1.0],
    }
}

/// Replay the legacy emitter from the start of the comp to `frame` at `fps`.
fn simulate_legacy(p: &EmitterParams, frame: i32, fps: f32) -> Vec<Particle> {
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
            parts.push(spawn_legacy(p, next_id));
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

/// Initialise the base fields of a Fyrox particle, then place it in the
/// emitter's volume. The volume formulas match Fyrox's cuboid, sphere and
/// cylinder emitters; the cylinder also gets the base initialisation that is
/// missing upstream.
fn spawn_fyrox(fx: &FxEmitter, id: u32, parent: Mat4) -> Particle {
    let mut q = Particle {
        p: Vec3::ZERO,
        v: Vec3::ZERO,
        age: 0.0,
        life: fx.life.random(id, 1, fx.world_seed()),
        rnd: h(id, 11, fx.world_seed()),
        size: fx.size.random(id, 2, fx.world_seed()),
        size_modifier: fx.size_modifier.random(id, 3, fx.world_seed()),
        rotation: fx.rotation.random(id, 4, fx.world_seed()),
        rotation_speed: fx.rotation_speed.random(id, 5, fx.world_seed()),
        colour: fx.colour_start,
    };
    q.v = Vec3::new(
        fx.velocity[0].random(id, 6, fx.world_seed()),
        fx.velocity[1].random(id, 7, fx.world_seed()),
        fx.velocity[2].random(id, 8, fx.world_seed()),
    );
    let position = match fx.shape {
        EmitterShape::Cuboid => Vec3::new(
            rand_in(-fx.width * 0.5, fx.width * 0.5, id, 20, fx.world_seed()),
            rand_in(-fx.height * 0.5, fx.height * 0.5, id, 21, fx.world_seed()),
            rand_in(-fx.depth * 0.5, fx.depth * 0.5, id, 22, fx.world_seed()),
        ),
        EmitterShape::Sphere => {
            let phi = rand_in(0.0, std::f32::consts::PI, id, 20, fx.world_seed());
            let theta = rand_in(0.0, std::f32::consts::TAU, id, 21, fx.world_seed());
            let radius = rand_in(0.0, fx.radius, id, 22, fx.world_seed());
            Vec3::new(
                radius * theta.sin() * phi.cos(),
                radius * theta.sin() * phi.sin(),
                radius * theta.cos(),
            )
        }
        EmitterShape::Cylinder => {
            let scale = rand_in(0.0, 1.0, id, 20, fx.world_seed());
            let theta = rand_in(0.0, std::f32::consts::TAU, id, 21, fx.world_seed());
            let radius = scale.sqrt() * fx.radius;
            Vec3::new(
                radius * theta.cos(),
                radius * theta.sin(),
                rand_in(0.0, fx.height, id, 22, fx.world_seed()),
            )
        }
        EmitterShape::Plane => Vec3::new(
            rand_in(-fx.width * 0.5, fx.width * 0.5, id, 20, fx.world_seed()),
            rand_in(-fx.depth * 0.5, fx.depth * 0.5, id, 21, fx.world_seed()),
            0.0,
        ),
    };
    q.p = fx.position + position;
    if fx.world_space {
        q.p = parent.transform_point(q.p);
    }
    q
}

impl FxEmitter {
    /// Fyrox keeps a single seed on the particle system, not on each emitter.
    /// Noda stores it on the node and hands it to the emitter at compile time.
    fn world_seed(&self) -> u32 {
        self.seed
    }
}

/// Replay the Fyrox model to `frame`. The tick math follows Fyrox exactly:
/// acceleration is a per-tick offset scaled by `dt*dt`, position advances by
/// the whole velocity each tick, and the colour gradient is sampled at
/// `lifetime / initial_lifetime`.
fn simulate_fyrox(p: &EmitterParams, frame: i32, fps: f32, parent: Mat4) -> Vec<Particle> {
    let Some(fx) = p.fx.as_ref() else {
        return simulate_legacy(p, frame, fps);
    };
    let time_seconds = frame as f32 / fps.max(1.0);
    if fx.spawn_rate <= 0.0 || time_seconds <= 0.0 {
        return Vec::new();
    }
    let steps = ((time_seconds * SPS).floor() as usize).min(MAX_STEPS);
    let dt = 1.0 / SPS;
    let accel_offset = fx.acceleration * (dt * dt);
    let mut parts: Vec<Particle> = Vec::new();
    let mut carry = 0.0_f32;
    let mut next_id = 0_u32;
    let mut respawn_cursor = 0_usize;
    let mut spawned = 0_u64;
    for _ in 0..steps {
        carry += fx.spawn_rate * dt;
        while carry >= 1.0 {
            carry -= 1.0;
            if !fx.resurrect && spawned >= fx.max_particles as u64 {
                carry = 0.0;
                break;
            }
            let q = spawn_fyrox(fx, next_id, parent);
            next_id = next_id.wrapping_add(1);
            spawned += 1;
            if parts.len() < fx.max_particles {
                parts.push(q);
            } else {
                // Resurrect the oldest live slot, the way Fyrox reuses its
                // free-particle pool for endless effects.
                let slot = respawn_cursor % parts.len();
                parts[slot] = q;
                respawn_cursor += 1;
            }
        }
        for q in &mut parts {
            q.age += dt;
            q.v = q.v + accel_offset;
            q.p = q.p + q.v;
            q.size += q.size_modifier * dt;
            if q.size < 0.0 {
                q.size = 0.0;
            }
            q.rotation += q.rotation_speed * dt;
            let t = (q.age / q.life.max(1e-6)).clamp(0.0, 1.0);
            for channel in 0..4 {
                q.colour[channel] = fx.colour_start[channel]
                    + (fx.colour_end[channel] - fx.colour_start[channel]) * t;
            }
        }
        parts.retain(|q| q.age < q.life);
        if respawn_cursor > parts.len() {
            respawn_cursor = 0;
        }
    }
    parts
}

/// Replay the active emitter from the start of the comp to `frame` at `fps`.
pub fn simulate_particles(p: &EmitterParams, frame: i32, fps: f32, parent: Mat4) -> Vec<Particle> {
    if p.is_fyrox() {
        simulate_fyrox(p, frame, fps, parent)
    } else {
        simulate_legacy(p, frame, fps)
    }
}

/// Build an object-to-world matrix for a camera-facing sprite. `right` and
/// `up` come from the active camera/view, so the quad always presents its
/// texture square to the eye. `billboard_world_rotated` spins that quad inside
/// its own plane, which Fyrox does per particle.
pub fn billboard_world(right: Vec3, up: Vec3, position: Vec3, size: f32) -> Mat4 {
    billboard_world_rotated(right, up, position, size, 0.0)
}

pub fn billboard_world_rotated(
    right: Vec3,
    up: Vec3,
    position: Vec3,
    size: f32,
    rotation: f32,
) -> Mat4 {
    let (c, s) = (rotation.cos(), rotation.sin());
    let right = right * c + up * s;
    let up = up * c - right * s;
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

/// Build a sprite matrix in the emitter's own plane instead of facing the
/// camera. This is the opt-out for shot-specific flat particle sheets: the
/// quad inherits the parent transform's X/Y axes and only carries the
/// per-particle spin.
pub fn sprite_world_emitter(parent: Mat4, position: Vec3, size: f32, rotation: f32) -> Mat4 {
    let right = parent.transform_vector(Vec3::X).normalized();
    let up = parent.transform_vector(Vec3::Y).normalized();
    billboard_world_rotated(right, up, position, size, rotation)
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
    use crate::model::{Graph, NodeKind, Value};

    fn legacy_params() -> EmitterParams {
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
            fx: None,
        }
    }

    #[test]
    fn simulation_is_deterministic_and_bounded() {
        let p = legacy_params();
        let a = simulate_particles(&p, 12, 24.0, Mat4::IDENTITY);
        let b = simulate_particles(&p, 12, 24.0, Mat4::IDENTITY);
        assert_eq!(a.len(), 30);
        assert_eq!(a.len(), b.len());
        for (x, y) in a.iter().zip(b.iter()) {
            assert_eq!(x.p, y.p);
            assert_eq!(x.v, y.v);
        }
    }

    #[test]
    fn gravity_and_resistance_change_the_path() {
        let mut p = legacy_params();
        p.spread_deg = 180.0;
        let free = simulate_particles(&p, 12, 24.0, Mat4::IDENTITY);
        p.gravity = Vec3::new(0.0, -5.0, 0.0);
        p.resistance = 2.0;
        let falling = simulate_particles(&p, 12, 24.0, Mat4::IDENTITY);
        assert_ne!(free[0].p, falling[0].p);
        assert!(falling[0].p.y < free[0].p.y);
    }

    #[test]
    fn max_particles_caps_the_buffer() {
        let mut p = legacy_params();
        p.rate = 1000.0;
        p.max = 25;
        p.life = 60.0;
        assert_eq!(simulate_particles(&p, 24, 24.0, Mat4::IDENTITY).len(), 25);
    }

    #[test]
    fn node_params_are_read() {
        let mut g = Graph::new();
        let id = g.add_node(NodeKind::Particle3D, [0.0, 0.0]);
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

    fn fyrox_params() -> EmitterParams {
        let mut g = Graph::new();
        let id = g.add_node(NodeKind::Particle3D, [0.0, 0.0]);
        let n = g.node_mut(id).unwrap();
        n.param_mut("fx_spawn_rate").unwrap().value = Value::Float(60.0);
        n.param_mut("fx_life_min").unwrap().value = Value::Float(2.0);
        n.param_mut("fx_life_max").unwrap().value = Value::Float(2.0);
        n.param_mut("fx_max_particles").unwrap().value = Value::Int(200);
        n.param_mut("fx_radius").unwrap().value = Value::Float(0.25);
        n.param_mut("fx_width").unwrap().value = Value::Float(2.0);
        n.param_mut("fx_height").unwrap().value = Value::Float(2.0);
        n.param_mut("fx_depth").unwrap().value = Value::Float(2.0);
        n.param_mut("fx_accel_x").unwrap().value = Value::Float(0.0);
        n.param_mut("fx_accel_y").unwrap().value = Value::Float(0.0);
        n.param_mut("fx_accel_z").unwrap().value = Value::Float(0.0);
        n.param_mut("end_color").unwrap().value = Value::Color([1.0, 1.0, 1.0, 1.0]);
        EmitterParams::from_node(n)
    }

    #[test]
    fn new_particles_use_the_fyrox_model() {
        let p = fyrox_params();
        assert!(p.is_fyrox());
        assert!(!p.world_space());
        let fx = p.fx.as_ref().unwrap();
        assert_eq!(fx.shape, EmitterShape::Sphere);
        assert_eq!(fx.spawn_rate, 60.0);
        assert_eq!(fx.max_particles, 200);
    }

    #[test]
    fn plane_emitter_and_camera_option_are_read_from_the_node() {
        let mut g = Graph::new();
        let id = g.add_node(NodeKind::Particle3D, [0.0, 0.0]);
        let n = g.node_mut(id).unwrap();
        n.param_mut("emitter_shape").unwrap().value = Value::Int(3);
        n.param_mut("fx_face_camera").unwrap().value = Value::Bool(false);
        let p = EmitterParams::from_node(n);
        let fx = p.fx.as_ref().unwrap();
        assert_eq!(fx.shape, EmitterShape::Plane);
        assert!(!p.face_camera());
        assert!(!fx.face_camera);
    }

    #[test]
    fn fixed_sprite_axes_follow_the_emitter_not_the_camera() {
        let right = Mat4::rotation_y(90.0).transform_vector(Vec3::X).normalized();
        let up = Mat4::rotation_y(90.0).transform_vector(Vec3::Y).normalized();
        let billboard = billboard_world_rotated(Vec3::X, Vec3::Y, Vec3::new(1.0, 2.0, 3.0), 2.0, 0.0);
        let fixed = sprite_world_emitter(
            Mat4::rotation_y(90.0),
            Vec3::new(1.0, 2.0, 3.0),
            2.0,
            0.0,
        );
        assert_ne!(billboard.row(0), fixed.row(0));
        let expected = Vec3::new(right.x * 2.0, right.y * 2.0, right.z * 2.0);
        assert!((fixed.at(0, 0) - expected.x).abs() < 1e-5);
        assert!((fixed.at(0, 1) - expected.y).abs() < 1e-5);
        assert!((fixed.at(0, 2) - expected.z).abs() < 1e-5);
        assert!((fixed.at(1, 0) - up.x * 2.0).abs() < 1e-5);
    }

    #[test]
    fn legacy_model_can_still_be_selected() {
        let mut g = Graph::new();
        let id = g.add_node(NodeKind::Particle3D, [0.0, 0.0]);
        let n = g.node_mut(id).unwrap();
        n.param_mut("particle_model").unwrap().value = Value::Int(1);
        let p = EmitterParams::from_node(n);
        assert!(!p.is_fyrox());
    }

    #[test]
    fn fyrox_emitter_shapes_stay_inside_their_volume() {
        for shape in [
            EmitterShape::Cuboid,
            EmitterShape::Sphere,
            EmitterShape::Cylinder,
            EmitterShape::Plane,
        ] {
            let mut p = fyrox_params();
            p.fx.as_mut().unwrap().shape = shape;
            if shape == EmitterShape::Plane {
                p.fx.as_mut().unwrap().velocity[2] = FxRange::new(0.0, 0.0);
            }
            for q in simulate_particles(&p, 1, 24.0, Mat4::IDENTITY) {
                let limit = match shape {
                    EmitterShape::Cuboid | EmitterShape::Plane => 1.01,
                    EmitterShape::Sphere | EmitterShape::Cylinder => 0.26,
                };
                assert!(q.p.x.abs() <= limit && q.p.y.abs() <= limit, "{shape:?}");
                if shape == EmitterShape::Plane {
                    assert_eq!(q.p.z, 0.0, "Plane emitter must stay in XY");
                }
            }
        }
    }

    #[test]
    fn fyrox_particles_carry_size_spin_and_gradient_color() {
        let mut p = fyrox_params();
        p.fx.as_mut().unwrap().size_modifier = FxRange::new(1.0, 1.0);
        p.fx.as_mut().unwrap().rotation_speed = FxRange::new(2.0, 2.0);
        let parts = simulate_particles(&p, 1, 24.0, Mat4::IDENTITY);
        let q = &parts[0];
        assert!(q.size >= 0.125);
        assert!(q.rotation.abs() <= std::f32::consts::PI + 0.1);
        assert_eq!(q.colour[3], 1.0);
    }

    #[test]
    fn fyrox_replay_is_deterministic_and_respects_the_cap() {
        let mut p = fyrox_params();
        p.fx.as_mut().unwrap().life = FxRange::new(60.0, 60.0);
        p.fx.as_mut().unwrap().max_particles = 5;
        let a = simulate_particles(&p, 12, 24.0, Mat4::IDENTITY);
        let b = simulate_particles(&p, 12, 24.0, Mat4::IDENTITY);
        assert_eq!(a.len(), 5);
        assert_eq!(a[0].p, b[0].p);
        assert_eq!(a[0].colour, b[0].colour);
    }
}
