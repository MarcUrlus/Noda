//! Deterministic 3D particles with a shared CPU/GPU memory model.
//!
//! This is a clean-room system for Noda, not an adaptation of the earlier
//! Fyrox/Legacy/Blender emitters (those remain on their own branches). Every
//! particle state is a plain `repr(C)` record that can be uploaded straight
//! into a wgpu storage or instance buffer, and both backends use the same
//! hash, noise and integration formulas word for word.
//!
//! Scrubbing is the driving constraint. The cache keeps a snapshot every
//! [`SNAPSHOT_INTERVAL`] frames and advances with a fixed `1/fps` step, so
//! asking for frame N always replays from the same earlier snapshot and
//! reaches bit-identical state no matter which frames were visited first.

use bytemuck::{Pod, Zeroable};
use glam::{Vec3, Vec4};

/// Number of fixed steps between two state snapshots.
pub const SNAPSHOT_INTERVAL: i32 = 30;
/// Maximum pool size. Large enough for shot work, small enough to snapshot.
pub const MAX_PARTICLES: usize = 65536;

/// Shapes accepted by both backends.
pub const SHAPE_POINT: u32 = 0;
pub const SHAPE_SPHERE: u32 = 1;
pub const SHAPE_BOX: u32 = 2;
pub const SHAPE_OPTIONS: &[&str] = &["Point", "Sphere", "Box"];

/// One GPU-ready particle record: five 16-byte vectors, 80 bytes total.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable, PartialEq)]
pub struct Particle {
    /// `xyz` world position, `w` age in seconds.
    pub position_age: [f32; 4],
    /// `xyz` velocity, `w` total lifetime in seconds.
    pub velocity_life: [f32; 4],
    /// Linear RGBA tint already modulated by the lifetime opacity curve.
    pub tint: [f32; 4],
    /// `x` size, `y` opacity, `z` billboard rotation, `w` spin rate.
    pub shape: [f32; 4],
    /// `x` id, `y` seed, `z` alive flag, `w` shape index.
    pub meta: [u32; 4],
}

impl Particle {
    pub fn alive(self) -> bool {
        self.meta[2] != 0
    }

    pub fn position(self) -> Vec3 {
        Vec3::from_array([self.position_age[0], self.position_age[1], self.position_age[2]])
    }

    pub fn age(self) -> f32 {
        self.position_age[3]
    }

    pub fn tint(self) -> Vec4 {
        Vec4::from_array(self.tint)
    }

    pub fn size(self) -> f32 {
        self.shape[0]
    }
}

impl EmitterConfig {
    /// When off, sprites are born upright in the camera plane and never spin,
    /// so a loaded sprite reads as a vertical card. When on, the previous
    /// deterministic random orientation and spin rate are restored.
    pub fn random_rotation(&self) -> bool {
        self.header[3] != 0
    }
}

/// Emitter settings in the exact layout expected by `compute.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable, PartialEq)]
pub struct EmitterConfig {
    /// `shape`, `seed`, `max_particles`, `random rotation` flag.
    pub header: [u32; 4],
    /// `xyz` origin, `w` spawn rate per second.
    pub origin: [f32; 4],
    /// `radius`, `width`, `height`, `depth`.
    pub extents: [f32; 4],
    /// Base velocity `xyz`, `w` random speed variance.
    pub velocity: [f32; 4],
    /// Global gravity `xyz`, `w` reserved.
    pub gravity: [f32; 4],
    /// `drag`, `turbulence`, `noise scale`, `noise speed`.
    pub physics: [f32; 4],
    /// `life min`, `life max`, `size start`, `size end`.
    pub life_size: [f32; 4],
    /// `opacity start`, `opacity end`, `curve exponent`, `spin rate`.
    pub appearance: [f32; 4],
    pub colour_start: [f32; 4],
    pub colour_end: [f32; 4],
}

impl EmitterConfig {
    /// Read the emitter knobs from a `Particle3D` node. Old Fyrox/Legacy keys
    /// are not consulted: Master deliberately dropped those models.
    pub fn from_node(n: &crate::model::Node) -> Self {
        let mut config = Self {
            header: [
                n.i("shape").max(0).min(2) as u32,
                n.i("seed").max(0) as u32,
                n.i("max_particles").max(1) as u32,
                u32::from(n.b("random_rotation")),
            ],
            origin: [
                n.f("translate_x"),
                n.f("translate_y"),
                n.f("translate_z"),
                n.f("birth_rate"),
            ],
            extents: [
                n.f("radius").max(0.0),
                n.f("width").max(0.0),
                n.f("height").max(0.0),
                n.f("depth").max(0.0),
            ],
            velocity: [
                n.f("velocity_x"),
                n.f("velocity_y"),
                n.f("velocity_z"),
                n.f("velocity_variance"),
            ],
            gravity: [n.f("gravity_x"), n.f("gravity_y"), n.f("gravity_z"), 0.0],
            physics: [
                n.f("drag"),
                n.f("turbulence"),
                n.f("noise_scale"),
                n.f("noise_speed"),
            ],
            life_size: [
                n.f("life_min"),
                n.f("life_max"),
                n.f("size_start"),
                n.f("size_end"),
            ],
            appearance: [
                n.f("opacity_start"),
                n.f("opacity_end"),
                n.f("curve_exponent"),
                n.f("spin"),
            ],
            colour_start: n.c("colour_start"),
            colour_end: n.c("colour_end"),
        };
        if config.colour_start[..3] == [0.0, 0.0, 0.0] {
            // An old project has none of these keys; `Node::c` returns opaque
            // black, which would otherwise render an invisible black sprite.
            let fallback = Self::default();
            config.colour_start = fallback.colour_start;
            config.colour_end = fallback.colour_end;
        }
        config.validated()
    }

    pub fn shape(self) -> u32 {
        self.header[0]
    }

    pub fn seed(self) -> u32 {
        self.header[1]
    }

    pub fn max(self) -> usize {
        self.header[2] as usize
    }

    pub fn spawn_rate(self) -> f32 {
        self.origin[3].max(0.0)
    }

    pub fn validated(mut self) -> Self {
        self.header[0] = self.header[0].min(2);
        self.header[2] = (self.header[2] as usize).min(MAX_PARTICLES) as u32;
        self.origin[3] = self.spawn_rate();
        self.life_size[0] = self.life_size[0].max(1.0 / 240.0);
        self.life_size[1] = self.life_size[1].max(self.life_size[0]);
        self.life_size[2] = self.life_size[2].max(0.0);
        self.life_size[3] = self.life_size[3].max(0.0);
        self.appearance[2] = self.appearance[2].max(0.01);
        self
    }
}

impl Default for EmitterConfig {
    fn default() -> Self {
        Self {
            header: [SHAPE_SPHERE, 1, 4096, 0],
            origin: [0.0, 0.0, 0.0, 30.0],
            extents: [0.5, 1.0, 1.0, 1.0],
            velocity: [0.0, 1.0, 0.0, 0.2],
            gravity: [0.0, -1.8, 0.0, 0.0],
            physics: [0.1, 0.0, 1.0, 1.0],
            life_size: [1.0, 3.0, 0.12, 0.0],
            appearance: [1.0, 0.0, 1.0, 0.0],
            colour_start: [1.0, 0.8, 0.3, 1.0],
            colour_end: [0.8, 0.1, 0.05, 0.0],
        }
    }
}

/// Fast integer hash. The WGSL twin in [`WGSL_COMMON`] is character-for-character
/// equivalent: xor-shift, wrapping multiply, xor-shift, wrapping multiply.
pub fn hash_u32(value: u32) -> u32 {
    let mut v = value;
    v ^= v >> 16;
    v = v.wrapping_mul(0x7feb_352d);
    v ^= v >> 15;
    v = v.wrapping_mul(0x846c_a68b);
    v ^= v >> 16;
    v
}

/// Uniform random float in `[0, 1)` from a seed and a stable channel index.
pub fn random01(seed: u32, channel: u32) -> f32 {
    let mixed = seed ^ channel.wrapping_mul(0x9e37_79b9);
    hash_u32(mixed) as f32 / 4294967296.0
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Smooth value noise with a hashed lattice, identical in Rust and WGSL.
pub fn value_noise(x: f32, y: f32, z: f32) -> f32 {
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let iz = z.floor() as i32;
    let fx = x - ix as f32;
    let fy = y - iy as f32;
    let fz = z - iz as f32;
    let sx = fx * fx * (3.0 - 2.0 * fx);
    let sy = fy * fy * (3.0 - 2.0 * fy);
    let sz = fz * fz * (3.0 - 2.0 * fz);
    let corner = |dx: i32, dy: i32, dz: i32| -> f32 {
        let mut h = (ix + dx) as u32;
        h = h.wrapping_mul(0x27d4_eb2d) ^ ((iy + dy) as u32).wrapping_mul(0x85eb_ca6b);
        h ^= ((iz + dz) as u32).wrapping_mul(0xc2b2_ae35);
        hash_u32(h) as f32 / 4294967296.0 * 2.0 - 1.0
    };
    let x00 = lerp(corner(0, 0, 0), corner(1, 0, 0), sx);
    let x10 = lerp(corner(0, 1, 0), corner(1, 1, 0), sx);
    let x01 = lerp(corner(0, 0, 1), corner(1, 0, 1), sx);
    let x11 = lerp(corner(0, 1, 1), corner(1, 1, 1), sx);
    lerp(lerp(x00, x10, sy), lerp(x01, x11, sy), sz)
}

/// Curl of the value-noise field, finite-differenced so both backends agree.
pub fn curl_noise(p: Vec3, scale: f32, time: f32) -> Vec3 {
    let e = 0.35;
    let q = p * scale + Vec3::new(time, time * 0.7, -time * 0.5);
    let n = |x: f32, y: f32, z: f32| value_noise(x, y, z);
    let dx = (n(q.x + e, q.y, q.z) - n(q.x - e, q.y, q.z)) / (2.0 * e);
    let dy = (n(q.x, q.y + e, q.z) - n(q.x, q.y - e, q.z)) / (2.0 * e);
    let dz = (n(q.x, q.y, q.z + e) - n(q.x, q.y, q.z - e)) / (2.0 * e);
    // A cheap divergence-light field built from the three gradient components.
    Vec3::new(dy - dz, dz - dx, dx - dy)
}

/// First frame on which particle `id` is born, derived solely from the id.
pub fn birth_frame(config: &EmitterConfig, id: u32, fps: f32) -> Option<i32> {
    let rate = config.spawn_rate();
    if rate <= 0.0 || fps <= 0.0 {
        return None;
    }
    // Multiply before dividing and add a tiny bias: GPU drivers may fold the
    // rate/fps division differently, and a value a hair below an integer would
    // otherwise give birth one frame early on one backend only.
    let raw = id as f32 * fps / rate;
    Some((raw * 1.000_001 + 1e-4).floor() as i32)
}

fn spawn(config: &EmitterConfig, id: u32, frame: i32, fps: f32, out: &mut Particle) {
    let seed = config.seed() ^ hash_u32(id);
    let ext = config.extents;
    let origin = Vec3::from_array([config.origin[0], config.origin[1], config.origin[2]]);
    let position = match config.shape() {
        SHAPE_SPHERE => {
            // Rejection sampling inside the unit ball, deterministic per id.
            let mut p = Vec3::ZERO;
            for channel in 0..32u32 {
                let a = random01(seed, channel * 3) * 2.0 - 1.0;
                let b = random01(seed, channel * 3 + 1) * 2.0 - 1.0;
                let c = random01(seed, channel * 3 + 2) * 2.0 - 1.0;
                p = Vec3::new(a, b, c);
                if p.length_squared() <= 1.0 {
                    break;
                }
            }
            origin + p * ext[0]
        }
        SHAPE_BOX => {
            origin
                + Vec3::new(
                    (random01(seed, 1) - 0.5) * ext[1],
                    (random01(seed, 2) - 0.5) * ext[2],
                    (random01(seed, 3) - 0.5) * ext[3],
                )
        }
        _ => origin,
    };
    let variance = config.velocity[3].max(0.0);
    let velocity = Vec3::from_array([config.velocity[0], config.velocity[1], config.velocity[2]])
        + Vec3::new(
            random01(seed, 10) - 0.5,
            random01(seed, 11) - 0.5,
            random01(seed, 12) - 0.5,
        )
            * variance;
    let life = lerp(
        config.life_size[0],
        config.life_size[1],
        random01(seed, 20),
    );
    let random_rotation = config.random_rotation();
    let spin = if random_rotation {
        (random01(seed, 21) - 0.5) * 2.0 * config.appearance[3]
    } else {
        0.0
    };
    let rotation = if random_rotation {
        random01(seed, 22) * 6.2831853
    } else {
        0.0
    };
    *out = Particle {
        position_age: [position.x, position.y, position.z, 0.0],
        velocity_life: [velocity.x, velocity.y, velocity.z, life],
        tint: config.colour_start,
        shape: [config.life_size[2], config.appearance[0], rotation, spin],
        meta: [id, config.seed(), 1, config.shape()],
    };
    // Newborn particles start at the beginning of their first fixed step.
    advance(config, out, 1.0 / fps.max(1e-3), frame as f32 / fps.max(1e-3));
}

fn advance(config: &EmitterConfig, particle: &mut Particle, dt: f32, time: f32) {
    let mut position = particle.position();
    let mut velocity = Vec3::from_array([
        particle.velocity_life[0],
        particle.velocity_life[1],
        particle.velocity_life[2],
    ]);
    let gravity = Vec3::from_array([config.gravity[0], config.gravity[1], config.gravity[2]]);
    let drag = config.physics[0].max(0.0);
    let turbulence = config.physics[1];
    if turbulence != 0.0 {
        let force = curl_noise(
            position,
            config.physics[2].max(0.01),
            time * config.physics[3],
        );
        velocity += force * turbulence * dt;
    }
    velocity += gravity * dt;
    velocity *= (1.0 + drag * dt).recip();
    position += velocity * dt;

    let age = particle.position_age[3] + dt;
    let life = particle.velocity_life[3];
    if age >= life {
        particle.meta[2] = 0;
        particle.position_age[3] = life;
        return;
    }
    particle.position_age = [position.x, position.y, position.z, age];
    particle.velocity_life = [velocity.x, velocity.y, velocity.z, life];

    let t = (age / life).clamp(0.0, 1.0);
    let curved = t.powf(config.appearance[2]);
    particle.shape[0] = lerp(config.life_size[2], config.life_size[3], curved);
    particle.shape[1] = lerp(config.appearance[0], config.appearance[1], curved);
    particle.shape[2] += particle.shape[3] * dt;
    for c in 0..4 {
        particle.tint[c] = lerp(config.colour_start[c], config.colour_end[c], curved);
    }
    particle.tint[3] *= particle.shape[1].clamp(0.0, 1.0);
}

/// Convert a simulated position into the scene graph's own vector type.
/// Simulation uses `glam` for a direct WGSL twin; scene transforms use their
/// local `math::Vec3`, so this is the single explicit bridge.
pub fn scene_vec3(v: Vec3) -> super::Vec3 {
    super::Vec3::new(v.x, v.y, v.z)
}

/// Common behaviour for both simulation backends.
pub trait ParticleSimulator {
    /// Fill `out` with the state at `frame`. `out.len()` is the pool capacity.
    fn simulate_into(&mut self, config: &EmitterConfig, frame: i32, fps: f32, out: &mut [Particle]);

    /// Convenience wrapper for callers that can allocate.
    fn simulate(&mut self, config: &EmitterConfig, frame: i32, fps: f32) -> Vec<Particle> {
        let mut out = vec![Particle::zeroed(); out_len(config)];
        self.simulate_into(config, frame, fps, &mut out);
        out.retain(|p| p.alive());
        out
    }
}

fn out_len(config: &EmitterConfig) -> usize {
    config.max().min(MAX_PARTICLES).max(1)
}

/// State snapshots plus the CPU stepping engine.
pub struct CpuSimulator {
    snapshots: Vec<(i32, Vec<Particle>)>,
    interval: i32,
}

impl CpuSimulator {
    pub fn new() -> Self {
        Self::with_interval(SNAPSHOT_INTERVAL)
    }

    pub fn with_interval(interval: i32) -> Self {
        Self {
            snapshots: Vec::new(),
            interval: interval.max(1),
        }
    }

    pub fn snapshot_count(&self) -> usize {
        self.snapshots.len()
    }

    pub fn clear(&mut self) {
        self.snapshots.clear();
    }

    /// Advance a caller-owned buffer by exactly one fixed step. No allocation.
    pub fn step(&self, config: &EmitterConfig, frame: i32, fps: f32, pool: &mut [Particle]) {
        let max = config.max().min(pool.len());
        let dt = 1.0 / fps.max(1e-3);
        let time = frame as f32 * dt;
        for (index, particle) in pool.iter_mut().enumerate().take(max) {
            if !particle.alive() {
                if birth_frame(config, index as u32, fps) == Some(frame) {
                    spawn(config, index as u32, frame, fps, particle);
                }
                continue;
            }
            advance(config, particle, dt, time);
        }
    }

    fn ensure_snapshot(&mut self, config: &EmitterConfig, target: i32, fps: f32, capacity: usize) {
        if self
            .snapshots
            .iter()
            .any(|(f, _)| *f == target)
        {
            return;
        }
        let previous = self
            .snapshots
            .iter()
            .filter(|(f, _)| *f < target)
            .max_by_key(|(f, _)| *f)
            .map(|(f, p)| (*f, p.clone()));
        let (mut frame, mut pool) = previous.unwrap_or((0, vec![Particle::zeroed(); capacity]));
        if frame < 0 {
            frame = 0;
        }
        if !self.snapshots.iter().any(|(f, _)| *f == frame) {
            self.snapshots.push((frame, pool.clone()));
        }
        while frame < target {
            self.step(config, frame, fps, &mut pool);
            frame += 1;
            if frame % self.interval == 0 && !self.snapshots.iter().any(|(f, _)| *f == frame) {
                self.snapshots.push((frame, pool.clone()));
            }
        }
        if !self.snapshots.iter().any(|(f, _)| *f == target) {
            self.snapshots.push((target, pool));
        }
        self.snapshots.sort_by_key(|(f, _)| *f);
    }
}

impl Default for CpuSimulator {
    fn default() -> Self {
        Self::new()
    }
}

impl ParticleSimulator for CpuSimulator {
    fn simulate_into(&mut self, config: &EmitterConfig, frame: i32, fps: f32, out: &mut [Particle]) {
        let capacity = out.len();
        let target = frame.max(0) / self.interval * self.interval;
        self.ensure_snapshot(config, target, fps, capacity);
        if target == frame.max(0) {
            let snapshot = self
                .snapshots
                .iter()
                .find(|(f, _)| *f == target)
                .map(|(_, p)| p);
            if let Some(snapshot) = snapshot {
                out.copy_from_slice(&snapshot[..capacity]);
                return;
            }
        }
        let (_, snapshot) = self
            .snapshots
            .iter()
            .filter(|(f, _)| *f <= frame.max(0))
            .max_by_key(|(f, _)| *f)
            .expect("the snapshot pass just populated one");
        out.copy_from_slice(&snapshot[..capacity]);
        let from = self.snapshots.iter().filter(|(f, _)| *f <= frame.max(0)).map(|(f, _)| *f).max().unwrap_or(0);
        for f in from..frame.max(0) {
            self.step(config, f, fps, out);
        }
    }
}

/// WGSL shared by the compute and render pipelines. Kept beside the Rust
/// implementations so a diff of the two formulas is easy to review.
pub const WGSL_COMMON: &str = r"
struct Particle {
    position_age: vec4<f32>,
    velocity_life: vec4<f32>,
    tint: vec4<f32>,
    shape: vec4<f32>,
    identity: vec4<u32>,
};

struct EmitterConfig {
    header: vec4<u32>,
    origin: vec4<f32>,
    extents: vec4<f32>,
    velocity: vec4<f32>,
    gravity: vec4<f32>,
    physics: vec4<f32>,
    life_size: vec4<f32>,
    appearance: vec4<f32>,
    colour_start: vec4<f32>,
    colour_end: vec4<f32>,
};

fn hash_u32(value: u32) -> u32 {
    var v = value;
    v = v ^ (v >> 16u);
    v = v * 0x7feb352du;
    v = v ^ (v >> 15u);
    v = v * 0x846ca68bu;
    v = v ^ (v >> 16u);
    return v;
}

fn random01(seed: u32, channel: u32) -> f32 {
    let mixed = seed ^ (channel * 0x9e3779b9u);
    return f32(hash_u32(mixed)) / 4294967296.0;
}

fn noise_corner(ix: i32, iy: i32, iz: i32) -> f32 {
    var h = u32(ix) * 0x27d4eb2du ^ u32(iy) * 0x85ebca6bu;
    h = h ^ (u32(iz) * 0xc2b2ae35u);
    return f32(hash_u32(h)) / 4294967296.0 * 2.0 - 1.0;
}

fn value_noise(x: f32, y: f32, z: f32) -> f32 {
    let ix = i32(floor(x));
    let iy = i32(floor(y));
    let iz = i32(floor(z));
    let fx = x - f32(ix);
    let fy = y - f32(iy);
    let fz = z - f32(iz);
    let sx = fx * fx * (3.0 - 2.0 * fx);
    let sy = fy * fy * (3.0 - 2.0 * fy);
    let sz = fz * fz * (3.0 - 2.0 * fz);
    let x00 = mix(noise_corner(ix, iy, iz), noise_corner(ix + 1, iy, iz), sx);
    let x10 = mix(noise_corner(ix, iy + 1, iz), noise_corner(ix + 1, iy + 1, iz), sx);
    let x01 = mix(noise_corner(ix, iy, iz + 1), noise_corner(ix + 1, iy, iz + 1), sx);
    let x11 = mix(noise_corner(ix, iy + 1, iz + 1), noise_corner(ix + 1, iy + 1, iz + 1), sx);
    return mix(mix(x00, x10, sy), mix(x01, x11, sy), sz);
}

fn curl_noise(p: vec3<f32>, scale: f32, time: f32) -> vec3<f32> {
    let e = 0.35;
    let q = p * scale + vec3<f32>(time, time * 0.7, -time * 0.5);
    let dx = (value_noise(q.x + e, q.y, q.z) - value_noise(q.x - e, q.y, q.z)) / (2.0 * e);
    let dy = (value_noise(q.x, q.y + e, q.z) - value_noise(q.x, q.y - e, q.z)) / (2.0 * e);
    let dz = (value_noise(q.x, q.y, q.z + e) - value_noise(q.x, q.y, q.z - e)) / (2.0 * e);
    return vec3<f32>(dy - dz, dz - dx, dx - dy);
}
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_match_wgpu_alignment() {
        assert_eq!(std::mem::size_of::<Particle>(), 80);
        assert_eq!(std::mem::align_of::<Particle>(), 4);
        assert_eq!(std::mem::size_of::<EmitterConfig>(), 160);
        assert_eq!(std::mem::size_of::<Particle>() % 16, 0);
        assert_eq!(std::mem::size_of::<EmitterConfig>() % 16, 0);
    }

    #[test]
    fn hash_is_deterministic_and_channel_separated() {
        assert_eq!(hash_u32(12345), hash_u32(12345));
        assert_ne!(hash_u32(1), hash_u32(2));
        assert_ne!(random01(7, 1), random01(7, 2));
        for seed in 0..32u32 {
            for channel in 0..8u32 {
                let r = random01(seed, channel);
                assert!((0.0..1.0).contains(&r));
            }
        }
    }

    #[test]
    fn noise_is_bounded_and_smooth() {
        let a = value_noise(1.2, -0.4, 3.1);
        let b = value_noise(1.21, -0.4, 3.1);
        assert!((-1.0..=1.0).contains(&a));
        assert!((a - b).abs() < 0.05, "{a} -> {b}");
        let c = curl_noise(Vec3::new(0.5, 1.0, -2.0), 1.0, 0.0);
        assert!(c.is_finite());
    }

    #[test]
    fn frame_order_does_not_change_the_state() {
        let config = EmitterConfig::default().validated();
        let mut forwards = CpuSimulator::with_interval(10);
        let mut backwards = CpuSimulator::with_interval(10);
        let mut a = forwards.simulate(&config, 145, 24.0);
        for frame in [0, 90, 20, 140, 50, 145] {
            let _ = backwards.simulate(&config, frame, 24.0);
        }
        let mut b = backwards.simulate(&config, 145, 24.0);
        assert_eq!(a.len(), b.len());
        a.sort_by_key(|p| p.meta[0]);
        b.sort_by_key(|p| p.meta[0]);
        assert_eq!(a, b);
    }

    #[test]
    fn particles_age_and_die_on_schedule() {
        let config = EmitterConfig {
            header: [SHAPE_POINT, 1, 8, 0],
            origin: [0.0, 0.0, 0.0, 24.0],
            life_size: [0.5, 0.5, 0.1, 0.1],
            gravity: [0.0, 0.0, 0.0, 0.0],
            ..EmitterConfig::default()
        }
        .validated();
        let mut sim = CpuSimulator::with_interval(100);
        let live = sim.simulate(&config, 5, 24.0);
        assert_eq!(live.len(), 5);
        for p in &live {
            assert!(p.age() <= 0.5, "{:?}", p.age());
        }
        let later = sim.simulate(&config, 20, 24.0);
        assert!(later.is_empty(), "life 0.5s at 24fps must be dead by frame 20");
    }

    #[test]
    fn sprites_are_upright_unless_random_rotation_is_requested() {
        let upright = EmitterConfig {
            header: [SHAPE_POINT, 7, 8, 0],
            origin: [0.0, 0.0, 0.0, 192.0],
            appearance: [1.0, 0.0, 1.0, 45.0],
            life_size: [2.0, 2.0, 0.1, 0.1],
            ..EmitterConfig::default()
        }
        .validated();
        let random = EmitterConfig { header: [SHAPE_POINT, 7, 8, 1], ..upright };
        let mut sim = CpuSimulator::with_interval(1000);
        let plain = sim.simulate(&upright, 1, 24.0);
        assert_eq!(plain.len(), 8);
        assert!(
            plain.iter().all(|p| p.shape[2] == 0.0 && p.shape[3] == 0.0),
            "default sprites must stay upright in the camera plane"
        );

        let spun = sim.simulate(&random, 1, 24.0);
        assert!(
            spun.iter().any(|p| p.shape[2] > 1e-6),
            "Random Rotation must restore the per-particle initial angle"
        );
        assert!(
            spun.iter().any(|p| p.shape[3].abs() > 1e-6),
            "Random Rotation must restore the per-particle spin rate"
        );
    }

    #[test]
    fn snapshot_states_reproduce_direct_stepping() {
        let config = EmitterConfig::default().validated();
        let mut cached = CpuSimulator::with_interval(5);
        let mut direct = CpuSimulator::with_interval(1000);
        let mut a = cached.simulate(&config, 47, 30.0);
        let mut b = direct.simulate(&config, 47, 30.0);
        a.sort_by_key(|p| p.meta[0]);
        b.sort_by_key(|p| p.meta[0]);
        assert_eq!(a, b);
        assert!(cached.snapshot_count() >= 9);
    }
}
