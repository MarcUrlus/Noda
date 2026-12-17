//! wgpu compute backend for the deterministic particle system.
//!
//! The shader below is deliberately a line-for-line translation of
//! `particle_system.rs`: the same integer hash, the same value noise and the
//! same fixed-step integrator. A stable particle id is kept for the whole
//! simulation, which is what makes scrubbing reproducible. The two atomic
//! counters report the live/dead split of the pool after each dispatch.

use bytemuck::{Pod, Zeroable};

use super::particle_system::{
    EmitterConfig, Particle, ParticleSimulator, SNAPSHOT_INTERVAL, WGSL_COMMON,
};

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct StepParams {
    to_frame: u32,
    capacity: u32,
    fps_bits: u32,
    from_frame: u32,
}

const SHADER: &str = r"
struct StepParams {
    to_frame: u32,
    capacity: u32,
    fps_bits: u32,
    from_frame: u32,
};

@group(0) @binding(0) var<uniform> cfg: EmitterConfig;
@group(0) @binding(1) var<storage, read_write> particles: array<Particle>;
@group(0) @binding(2) var<storage, read_write> counters: array<atomic<u32>>;
@group(0) @binding(3) var<uniform> step: StepParams;

fn spawn_particle(id: u32, frame: u32, fps: f32) -> Particle {
    let seed = cfg.header[1] ^ hash_u32(id);
    let origin = vec3<f32>(cfg.origin.x, cfg.origin.y, cfg.origin.z);
    var position = origin;
    if (cfg.header.x == 1u) {
        for (var channel = 0u; channel < 32u; channel = channel + 1u) {
            let a = random01(seed, channel * 3u) * 2.0 - 1.0;
            let b = random01(seed, channel * 3u + 1u) * 2.0 - 1.0;
            let c = random01(seed, channel * 3u + 2u) * 2.0 - 1.0;
            let candidate = vec3<f32>(a, b, c);
            position = origin + candidate * cfg.extents.x;
            if (dot(candidate, candidate) <= 1.0) { break; }
        }
    } else if (cfg.header.x == 2u) {
        position = origin + vec3<f32>(
            (random01(seed, 1u) - 0.5) * cfg.extents.y,
            (random01(seed, 2u) - 0.5) * cfg.extents.z,
            (random01(seed, 3u) - 0.5) * cfg.extents.w);
    }
    let variance = max(cfg.velocity.w, 0.0);
    let velocity = vec3<f32>(cfg.velocity.x, cfg.velocity.y, cfg.velocity.z)
        + vec3<f32>(random01(seed, 10u) - 0.5,
                    random01(seed, 11u) - 0.5,
                    random01(seed, 12u) - 0.5) * variance;
    let life = mix(cfg.life_size.x, cfg.life_size.y, random01(seed, 20u));
    let random_rotation = cfg.header.w == 1u;
    let spin = select(0.0, (random01(seed, 21u) - 0.5) * 2.0 * cfg.appearance.w, random_rotation);
    let rotation = select(0.0, random01(seed, 22u) * 6.2831853, random_rotation);
    var p = Particle(
        vec4<f32>(position.x, position.y, position.z, 0.0),
        vec4<f32>(velocity.x, velocity.y, velocity.z, life),
        cfg.colour_start,
        vec4<f32>(cfg.life_size.z, cfg.appearance.x, rotation, spin),
        vec4<u32>(id, cfg.header.y, 1u, cfg.header.x),
    );
    // Newborn particles start at the beginning of their first fixed step.
    advance_particle(&p, 1.0 / max(fps, 0.001), f32(frame) / max(fps, 0.001));
    return p;
}

fn advance_particle(p: ptr<function, Particle>, dt: f32, time: f32) {
    let position = (*p).position_age.xyz;
    var velocity = (*p).velocity_life.xyz;
    let drag = max(cfg.physics.x, 0.0);
    if (cfg.physics.y != 0.0) {
        let force = curl_noise(position, max(cfg.physics.z, 0.01), time * cfg.physics.w);
        velocity = velocity + force * cfg.physics.y * dt;
    }
    velocity = velocity + cfg.gravity.xyz * dt;
    velocity = velocity / (1.0 + drag * dt);
    let next = position + velocity * dt;

    let age = (*p).position_age.w + dt;
    let life = (*p).velocity_life.w;
    if (age >= life) {
        (*p).identity.z = 0u;
        (*p).position_age.w = life;
        return;
    }
    (*p).position_age = vec4<f32>(next.x, next.y, next.z, age);
    (*p).velocity_life = vec4<f32>(velocity.x, velocity.y, velocity.z, life);

    let t = clamp(age / life, 0.0, 1.0);
    let curved = pow(t, cfg.appearance.z);
    (*p).shape.x = mix(cfg.life_size.z, cfg.life_size.w, curved);
    (*p).shape.y = mix(cfg.appearance.x, cfg.appearance.y, curved);
    (*p).shape.z = (*p).shape.z + (*p).shape.w * dt;
    (*p).tint = vec4<f32>(
        mix(cfg.colour_start.x, cfg.colour_end.x, curved),
        mix(cfg.colour_start.y, cfg.colour_end.y, curved),
        mix(cfg.colour_start.z, cfg.colour_end.z, curved),
        mix(cfg.colour_start.w, cfg.colour_end.w, curved),
    );
    (*p).tint.w = (*p).tint.w * clamp((*p).shape.y, 0.0, 1.0);
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let id = gid.x;
    if (id >= step.capacity) { return; }
    let fps = bitcast<f32>(step.fps_bits);
    let dt = 1.0 / max(fps, 0.001);
    var p = particles[id];
    for (var frame = step.from_frame; frame < step.to_frame; frame = frame + 1u) {
        if (p.identity.z == 0u) {
            if (cfg.origin.w > 0.0) {
                // Keep in step with birth_frame() in particle_system.rs.
                let raw = f32(id) * fps / cfg.origin.w;
                let birth = u32(floor(raw * 1.000001 + 0.0001));
                if (birth == frame) {
                    p = spawn_particle(id, frame, fps);
                }
            }
        } else {
            advance_particle(&p, dt, f32(frame) * dt);
        }
    }
    particles[id] = p;
    if (p.identity.z != 0u) {
        atomicAdd(&counters[0], 1u);
    } else {
        atomicAdd(&counters[1], 1u);
    }
}
";

fn concat_shader() -> String {
    let mut out = String::with_capacity(WGSL_COMMON.len() + SHADER.len());
    out.push_str(WGSL_COMMON);
    out.push('\n');
    out.push_str(SHADER);
    out
}

fn buffer(device: &wgpu::Device, size: u64, usage: wgpu::BufferUsages, label: &str) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage,
        mapped_at_creation: false,
    })
}

/// Compute-backed simulator. Snapshots live on the host; each frame request
/// restores the nearest one and runs a single compute dispatch over the gap.
/// The full pool (including dead slots) is kept in each snapshot so replay is
/// bit-identical no matter which frames were visited first.
pub struct GpuParticleSimulator {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
    particle_buffer: wgpu::Buffer,
    counter_buffer: wgpu::Buffer,
    config_buffer: wgpu::Buffer,
    step_buffer: wgpu::Buffer,
    staging: wgpu::Buffer,
    capacity: usize,
    snapshots: Vec<(i32, Vec<Particle>)>,
    interval: i32,
}

impl GpuParticleSimulator {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, capacity: usize) -> Self {
        Self::with_interval(device, queue, capacity, SNAPSHOT_INTERVAL)
    }

    pub fn with_interval(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        capacity: usize,
        interval: i32,
    ) -> Self {
        let capacity = capacity.clamp(1, 65536);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Noda particle compute"),
            source: wgpu::ShaderSource::Wgsl(concat_shader().into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Noda particle compute bindings"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Noda particle compute layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("Noda particle step"),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let size = (capacity * std::mem::size_of::<Particle>()) as u64;
        let particle_buffer = buffer(
            device,
            size,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
            "Noda particle pool",
        );
        let counter_buffer = buffer(
            device,
            8,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
            "Noda particle counters",
        );
        let config_buffer = buffer(
            device,
            std::mem::size_of::<EmitterConfig>() as u64,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            "Noda particle config",
        );
        let step_buffer = buffer(
            device,
            std::mem::size_of::<StepParams>() as u64,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            "Noda particle step params",
        );
        let staging = buffer(
            device,
            size,
            wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            "Noda particle readback",
        );
        Self {
            device: device.clone(),
            queue: queue.clone(),
            pipeline,
            layout,
            particle_buffer,
            counter_buffer,
            config_buffer,
            step_buffer,
            staging,
            capacity,
            snapshots: Vec::new(),
            interval: interval.max(1),
        }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn snapshot_count(&self) -> usize {
        self.snapshots.len()
    }

    pub fn clear(&mut self) {
        self.snapshots.clear();
    }

    /// Bind the particle storage buffer to a caller-provided bind group layout.
    /// Exposed so the billboard renderer can use exactly the same pool without
    /// a copy when both passes live on one device.
    pub fn particle_buffer(&self) -> &wgpu::Buffer {
        &self.particle_buffer
    }

    fn read_back(&self) -> Vec<Particle> {
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(
            &self.particle_buffer,
            0,
            &self.staging,
            0,
            (self.capacity * std::mem::size_of::<Particle>()) as u64,
        );
        self.queue.submit(Some(encoder.finish()));

        // wgpu 30 reports map completion through a callback, not a future.
        let (sender, receiver) = std::sync::mpsc::channel();
        self.staging.map_async(wgpu::MapMode::Read, .., move |result| {
            let _ = sender.send(result);
        });
        let _ = self
            .device
            .poll(wgpu::PollType::Wait { submission_index: None, timeout: None });
        let mapped = receiver.recv().ok().and_then(|r| r.ok());
        if mapped.is_none() {
            return vec![Particle::zeroed(); self.capacity];
        }
        let Ok(view) = self.staging.slice(..).get_mapped_range() else {
            return vec![Particle::zeroed(); self.capacity];
        };
        let particles: Vec<Particle> = bytemuck::cast_slice(&view).to_vec();
        drop(view);
        self.staging.unmap();
        particles
    }

    /// Run the compute shader from `from` to `to`. Returns the entire pool,
    /// including dead slots, so callers can cache a complete snapshot.
    pub fn dispatch(
        &mut self,
        config: &EmitterConfig,
        from: i32,
        to: i32,
        fps: f32,
        source: &[Particle],
    ) -> Vec<Particle> {
        let config = config.validated();
        let max = config.max().min(self.capacity);
        let mut pool = source.to_vec();
        pool.resize(self.capacity, Particle::zeroed());
        self.queue.write_buffer(&self.particle_buffer, 0, bytemuck::cast_slice(&pool));
        self.queue.write_buffer(&self.config_buffer, 0, bytemuck::bytes_of(&config));
        self.queue.write_buffer(&self.counter_buffer, 0, &[0u8; 8]);
        let params = StepParams {
            to_frame: to.max(0) as u32,
            capacity: max as u32,
            fps_bits: fps.max(1e-3).to_bits(),
            from_frame: from.max(0) as u32,
        };
        self.queue.write_buffer(&self.step_buffer, 0, bytemuck::bytes_of(&params));
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Noda particle compute frame"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.config_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.particle_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.counter_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: self.step_buffer.as_entire_binding(),
                },
            ],
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(max.div_ceil(64) as u32, 1, 1);
        }
        self.queue.submit(Some(encoder.finish()));
        let mut out = self.read_back();
        out.truncate(max);
        out.resize(self.capacity, Particle::zeroed());
        out
    }

    /// Live-only view of a compute range, useful for tests and callers that do
    /// not need a snapshot.
    pub fn simulate_range(
        &mut self,
        config: &EmitterConfig,
        from: i32,
        to: i32,
        fps: f32,
        source: &[Particle],
    ) -> Vec<Particle> {
        self.dispatch(config, from, to, fps, source)
            .into_iter()
            .filter(|p| p.alive())
            .collect()
    }

    fn ensure_snapshot(&mut self, config: &EmitterConfig, target: i32, fps: f32) {
        if self.snapshots.iter().any(|(f, _)| *f == target) {
            return;
        }
        let previous = self
            .snapshots
            .iter()
            .filter(|(f, _)| *f < target)
            .max_by_key(|(f, _)| *f)
            .map(|(f, p)| (*f, p.clone()));
        let (mut frame, mut pool) =
            previous.unwrap_or((0, vec![Particle::zeroed(); self.capacity]));
        if frame < 0 {
            frame = 0;
        }
        if !self.snapshots.iter().any(|(f, _)| *f == frame) {
            self.snapshots.push((frame, pool.clone()));
        }
        while frame < target {
            pool = self.dispatch(config, frame, frame + 1, fps, &pool);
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

impl ParticleSimulator for GpuParticleSimulator {
    fn simulate_into(&mut self, config: &EmitterConfig, frame: i32, fps: f32, out: &mut [Particle]) {
        if out.is_empty() {
            return;
        }
        let frame = frame.max(0);
        let target = frame / self.interval * self.interval;
        self.ensure_snapshot(config, target, fps);
        let (from, snapshot) = self
            .snapshots
            .iter()
            .filter(|(f, _)| *f <= frame)
            .max_by_key(|(f, _)| *f)
            .cloned()
            .unwrap_or((0, vec![Particle::zeroed(); out.len()]));
        let mut pool = snapshot;
        pool.resize(self.capacity, Particle::zeroed());
        if from < frame {
            pool = self.dispatch(config, from, frame, fps, &pool);
        }
        let n = out.len().min(pool.len());
        out[..n].copy_from_slice(&pool[..n]);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Headless device for compute-only tests. Returns `None` when the machine
    /// has no usable adapter so the suite still passes on CPU-only CI.
    pub(crate) fn test_device(
    ) -> Option<(std::sync::MutexGuard<'static, ()>, wgpu::Device, wgpu::Queue)> {
        // The GPU scene tests already serialise adapter creation; share that
        // lock so headless drivers never see concurrent device requests.
        let guard = super::super::gpu::DEVICE_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            ..Default::default()
        }))
        .ok()?;
        let limits = adapter.limits();
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("Noda particle compute test"),
            required_features: wgpu::Features::empty(),
            required_limits: limits,
            experimental_features: wgpu::ExperimentalFeatures::default(),
            memory_hints: wgpu::MemoryHints::default(),
            trace: wgpu::Trace::default(),
        }))
        .ok()
        .map(|(d, q)| (guard, d, q))
    }

    #[test]
    fn compute_shader_compiles_and_steps_a_particle() {
        let Some((_guard, device, queue)) = test_device() else { return };
        let config = EmitterConfig {
            header: [0, 7, 16, 0],
            origin: [0.0, 0.0, 0.0, 24.0],
            gravity: [0.0, 0.0, 0.0, 0.0],
            life_size: [1.0, 1.0, 0.1, 0.1],
            ..EmitterConfig::default()
        }
        .validated();
        let mut sim = GpuParticleSimulator::new(&device, &queue, 16);
        let pool = vec![Particle::zeroed(); 16];
        let live = sim.simulate_range(&config, 0, 10, 24.0, &pool);
        assert!(!live.is_empty(), "24/s for 10 frames should emit particles");
        assert!(live.iter().all(|p| p.alive()));
        assert_eq!(sim.capacity(), 16);
    }

    #[test]
    fn compute_matches_cpu_for_the_same_range() {
        let Some((_guard, device, queue)) = test_device() else { return };
        let config = EmitterConfig {
            header: [1, 11, 32, 0],
            origin: [0.0, 0.0, 0.0, 30.0],
            extents: [0.75, 1.0, 1.0, 1.0],
            velocity: [0.0, 1.5, 0.0, 0.4],
            gravity: [0.0, -1.8, 0.0, 0.0],
            physics: [0.05, 0.4, 1.0, 1.0],
            life_size: [0.8, 1.6, 0.1, 0.02],
            ..EmitterConfig::default()
        }
        .validated();
        let mut cpu = super::super::particle_system::CpuSimulator::with_interval(1000);
        let expected = cpu.simulate(&config, 24, 30.0);
        let mut gpu = GpuParticleSimulator::new(&device, &queue, 32);
        let actual = gpu.simulate(&config, 24, 30.0);
        assert_eq!(actual.len(), expected.len());
        let mut a = expected;
        let mut b = actual;
        a.sort_by_key(|p| p.meta[0]);
        b.sort_by_key(|p| p.meta[0]);
        for (lhs, rhs) in a.iter().zip(b.iter()) {
            assert_eq!(lhs.meta, rhs.meta, "particle identity diverged");
            for (field, x, y) in [
                ("pos", lhs.position_age, rhs.position_age),
                ("vel", lhs.velocity_life, rhs.velocity_life),
                ("tint", lhs.tint, rhs.tint),
                ("shape", lhs.shape, rhs.shape),
            ] {
                for c in 0..4 {
                    assert!(
                        (x[c] - y[c]).abs() <= 1e-3 * (1.0 + x[c].abs()),
                        "{}[{}] diverged: {} vs {}",
                        field, c, x[c], y[c]
                    );
                }
            }
        }
    }
}
