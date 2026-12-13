//! Stage 3 progressive path tracing: WGSL accumulation and session state.

use bytemuck::Pod;

use super::aov::{
    images_from_accumulated, AovReadback, AovResolvePass, AovTextureSet, PathOutputs,
};
use super::error::RenderRtError;
use super::hash::{hash_camera, hash_environment, hash_scene, Hash128};
use super::hdri::RtHdriGpu;
use super::job::{CancellationToken, RenderOptions, RenderProgress, TilePlan};
use super::layout::{
    RtAccumPixelGpu, RtCameraGpu, RtRenderParamsGpu, RtSceneInfoGpu, MAX_RT_CDF_SAMPLES,
    MAX_RT_LIGHTS, MAX_RT_MATERIALS,
};
use super::scene::RtPreparedScene;

const SHADER: &str = r"
struct RtCamera {
    origin: vec4<f32>,
    forward: vec4<f32>,
    right: vec4<f32>,
    up: vec4<f32>,
    lens: vec4<f32>,
    viewport: vec4<u32>,
    hashes: vec4<u32>,
};

struct RtParams {
    viewport: vec4<u32>,
    tile: vec4<u32>,
    samples: vec4<u32>,
    scene_hash: vec4<u32>,
    camera_hash: vec4<u32>,
    environment: vec4<u32>,
};

struct RtVertex {
    position: vec4<f32>,
    normal: vec4<f32>,
    uv: vec4<f32>,
};

struct RtTriangle {
    indices: vec4<u32>,
};

struct RtBvhNode {
    bmin: vec4<f32>,
    bmax: vec4<f32>,
    node_meta: vec4<u32>,
};

struct RtInstance {
    world_to_local: mat4x4<f32>,
    local_to_world: mat4x4<f32>,
    ids: vec4<u32>,
};

struct RtMaterial {
    base_color: vec4<f32>,
    emissive: vec4<f32>,
    params: vec4<f32>,
    textures: vec4<u32>,
    flags: vec4<u32>,
};

struct RtLight {
    position: vec4<f32>,
    direction: vec4<f32>,
    colour_intensity: vec4<f32>,
    params: vec4<f32>,
    flags: vec4<u32>,
};

struct RtSceneInfo {
    counts: vec4<u32>,
    env: vec4<u32>,
    params: vec4<f32>,
};

struct HitData {
    data: vec4<f32>,
    normal: vec4<f32>,
    ids: vec4<u32>,
    position: vec4<f32>,
};

struct BsdfSample {
    direction: vec4<f32>,
    weight: vec4<f32>,
};

struct RtAccumPixel {
    beauty: vec4<f32>,
    albedo: vec4<f32>,
    normal_depth: vec4<f32>,
    position_id: vec4<f32>,
};

@group(0) @binding(0) var<uniform> camera: RtCamera;
@group(0) @binding(1) var<uniform> params: RtParams;
@group(0) @binding(2) var<storage, read> vertices: array<RtVertex>;
@group(0) @binding(3) var<storage, read> triangles: array<RtTriangle>;
@group(0) @binding(4) var<storage, read> blas_nodes: array<RtBvhNode>;
@group(0) @binding(5) var<storage, read> blas_order: array<u32>;
@group(0) @binding(6) var<storage, read> instances: array<RtInstance>;
";

// The raw string above is split only to keep the source readable; the full
// shader is concatenated below.
const SHADER_TAIL: &str = r"
@group(0) @binding(7) var<storage, read> tlas_nodes: array<RtBvhNode>;
@group(0) @binding(8) var<storage, read> tlas_order: array<u32>;
@group(0) @binding(9) var<uniform> scene_info: RtSceneInfo;
@group(0) @binding(10) var<uniform> materials: array<RtMaterial, 64>;
@group(0) @binding(11) var<uniform> lights: array<RtLight, 16>;
@group(0) @binding(12) var<uniform> cdf: array<vec4<f32>, 1024>;
@group(0) @binding(13) var env_tex: texture_2d<f32>;
@group(0) @binding(14) var env_sampler: sampler;
@group(0) @binding(15) var<storage, read_write> accum: array<RtAccumPixel>;

const PI: f32 = 3.14159265359;
const TAU: f32 = 6.28318530718;
const GOLDEN: u32 = 2654435769u;
const MAX_BOUNCES: u32 = 4u;
const STACK_SIZE: u32 = 64u;

fn pcg_hash(value: u32) -> u32 {
    let state = value * 747796405u + 2891336453u;
    let word = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
    return (word >> 22u) ^ word;
}

fn random01(seed: u32, dimension: u32) -> f32 {
    return f32(pcg_hash(seed ^ (dimension * GOLDEN))) / 4294967296.0;
}

fn halton(index: u32, base: u32) -> f32 {
    var value = index + 1u;
    var fraction = 1.0 / f32(base);
    var result = 0.0;
    loop {
        if (value == 0u) { break; }
        result = result + fraction * f32(value % base);
        value = value / base;
        fraction = fraction / f32(base);
    }
    return result;
}

fn sobol_component(index: u32, direction: ptr<function, array<u32, 16>>) -> f32 {
    var result = 0u;
    var value = index;
    var bit = 0u;
    loop {
        if (value == 0u || bit >= 16u) { break; }
        if ((value & 1u) != 0u) { result = result ^ (*direction)[bit]; }
        value = value >> 1u;
        bit = bit + 1u;
    }
    return f32(result) / 4294967296.0;
}

fn sample2d(sequence: u32, dimension: u32, index: u32, seed: u32) -> vec2<f32> {
    if (sequence == 1u) {
        return vec2<f32>(halton(index, 2u), halton(index, 3u));
    }
    if (sequence == 2u) {
        var xdir = array<u32, 16>(
            0x80000000u, 0x40000000u, 0x20000000u, 0x10000000u,
            0x08000000u, 0x04000000u, 0x02000000u, 0x01000000u,
            0x00800000u, 0x00400000u, 0x00200000u, 0x00100000u,
            0x00080000u, 0x00040000u, 0x00020000u, 0x00010000u);
        var ydir = array<u32, 16>(
            0x80000000u, 0xC0000000u, 0x60000000u, 0x30000000u,
            0x18000000u, 0x0C000000u, 0x06000000u, 0x03000000u,
            0x01800000u, 0x00C00000u, 0x00600000u, 0x00300000u,
            0x00180000u, 0x000C0000u, 0x00060000u, 0x00030000u);
        let x = fract(sobol_component(index, &xdir) + random01(seed, dimension) / 4096.0);
        let y = fract(sobol_component(index, &ydir) + random01(seed, dimension + 1u) / 4096.0);
        return vec2<f32>(x, y);
    }
    return vec2<f32>(random01(seed, dimension), random01(seed, dimension + 1u));
}

fn safe_inverse(d: vec3<f32>) -> vec3<f32> {
    let eps = 1.0e-7;
    let x = select(-eps, eps, d.x >= 0.0);
    let y = select(-eps, eps, d.y >= 0.0);
    let z = select(-eps, eps, d.z >= 0.0);
    return vec3<f32>(
        1.0 / select(x, d.x, abs(d.x) >= eps),
        1.0 / select(y, d.y, abs(d.y) >= eps),
        1.0 / select(z, d.z, abs(d.z) >= eps));
}

fn hit_aabb(node: RtBvhNode, origin: vec3<f32>, inv_d: vec3<f32>, t_max: f32) -> bool {
    let t0 = (node.bmin.xyz - origin) * inv_d;
    let t1 = (node.bmax.xyz - origin) * inv_d;
    let near = min(t0, t1);
    let far = max(t0, t1);
    let t_near = max(max(near.x, near.y), near.z);
    let t_far = min(min(far.x, far.y), far.z);
    return t_far >= max(t_near, 0.0) && t_near <= t_max;
}

fn triangle_hit(a: vec3<f32>, b: vec3<f32>, c: vec3<f32>, origin: vec3<f32>, direction: vec3<f32>, t_max: f32) -> f32 {
    let edge1 = b - a;
    let edge2 = c - a;
    let pvec = cross(direction, edge2);
    let det = dot(edge1, pvec);
    if (abs(det) < 1.0e-10) { return -1.0; }
    let inv_det = 1.0 / det;
    let tvec = origin - a;
    let u = dot(tvec, pvec) * inv_det;
    if (u < 0.0 || u > 1.0) { return -1.0; }
    let qvec = cross(tvec, edge1);
    let v = dot(direction, qvec) * inv_det;
    if (v < 0.0 || u + v > 1.0) { return -1.0; }
    let t = dot(edge2, qvec) * inv_det;
    if (t > 1.0e-5 && t < t_max) { return t; }
    return -1.0;
}

fn traverse_blas(
    root: u32,
    origin: vec3<f32>,
    direction: vec3<f32>,
    inst: RtInstance,
    best: ptr<function, HitData>,
) {
    var stack: array<u32, 64>;
    var stack_len = 0u;
    stack[stack_len] = root;
    stack_len = stack_len + 1u;
    let inv_d = safe_inverse(direction);

    loop {
        if (stack_len == 0u) { break; }
        stack_len = stack_len - 1u;
        let node = blas_nodes[stack[stack_len]];
        if (!hit_aabb(node, origin, inv_d, (*best).data.x)) { continue; }
        let count = node.node_meta.y;
        if (count > 0u) {
            let first = node.node_meta.x;
            for (var k = 0u; k < count; k = k + 1u) {
                let tri = triangles[blas_order[first + k]];
                let a = vertices[tri.indices.x].position.xyz;
                let b = vertices[tri.indices.y].position.xyz;
                let c = vertices[tri.indices.z].position.xyz;
                let t = triangle_hit(a, b, c, origin, direction, (*best).data.x);
                if (t > 0.0) {
                    let edge1 = b - a;
                    let edge2 = c - a;
                    var local_n = normalize(cross(edge1, edge2));
                    if (dot(edge1, cross(direction, edge2)) < 0.0) { local_n = -local_n; }
                    let m3 = mat3x3<f32>(
                        inst.world_to_local[0].xyz,
                        inst.world_to_local[1].xyz,
                        inst.world_to_local[2].xyz);
                    let world_n = normalize(transpose(m3) * local_n);
                    let world_p = (inst.local_to_world * vec4<f32>(origin + direction * t, 1.0)).xyz;
                    var material_id = tri.indices.w;
                    if (inst.ids.z != 0u) { material_id = inst.ids.z; }
                    (*best).data.x = t;
                    (*best).data.y = 1.0;
                    (*best).normal = vec4<f32>(world_n, 0.0);
                    (*best).ids = vec4<u32>(inst.ids.x, material_id, inst.ids.y, tri.indices.w);
                    (*best).position = vec4<f32>(world_p, 0.0);
                }
            }
        } else {
            if (stack_len + 2u < STACK_SIZE) {
                stack[stack_len] = node.node_meta.x;
                stack_len = stack_len + 1u;
                stack[stack_len] = node.node_meta.w;
                stack_len = stack_len + 1u;
            }
        }
    }
}

fn trace_scene(origin: vec3<f32>, direction: vec3<f32>, t_max: f32) -> HitData {
    var best: HitData;
    best.data = vec4<f32>(t_max, 0.0, 0.0, 0.0);
    best.normal = vec4<f32>(0.0);
    best.ids = vec4<u32>(0u);
    best.position = vec4<f32>(0.0);
    if (tlas_nodes[0].node_meta.y == 0u && tlas_nodes[0].node_meta.x == 0u) { return best; }

    var stack: array<u32, 64>;
    var stack_len = 0u;
    stack[stack_len] = 0u;
    stack_len = stack_len + 1u;
    let inv_d = safe_inverse(direction);

    loop {
        if (stack_len == 0u) { break; }
        stack_len = stack_len - 1u;
        let node = tlas_nodes[stack[stack_len]];
        if (!hit_aabb(node, origin, inv_d, best.data.x)) { continue; }
        let count = node.node_meta.y;
        if (count > 0u) {
            let first = node.node_meta.x;
            for (var k = 0u; k < count; k = k + 1u) {
                let inst = instances[tlas_order[first + k]];
                let local_origin = (inst.world_to_local * vec4<f32>(origin, 1.0)).xyz;
                let local_direction = (inst.world_to_local * vec4<f32>(direction, 0.0)).xyz;
                traverse_blas(inst.ids.x, local_origin, local_direction, inst, &best);
            }
        } else {
            if (stack_len + 2u < STACK_SIZE) {
                stack[stack_len] = node.node_meta.x;
                stack_len = stack_len + 1u;
                stack[stack_len] = node.node_meta.w;
                stack_len = stack_len + 1u;
            }
        }
    }
    return best;
}

fn direction_to_uv(direction: vec3<f32>) -> vec2<f32> {
    let d = normalize(direction);
    let rotation = scene_info.params.y / TAU;
    let u = fract(atan2(d.z, d.x) / TAU + 0.5 + rotation);
    let v = clamp(acos(clamp(d.y, -1.0, 1.0)) / PI, 0.0, 1.0);
    return vec2<f32>(u, v);
}

fn direction_from_uv(u: f32, v: f32) -> vec3<f32> {
    let rotation = scene_info.params.y;
    let longitude = (u - 0.5) * TAU - rotation;
    let theta = clamp(v, 0.0, 1.0) * PI;
    let s = sin(theta);
    return vec3<f32>(cos(longitude) * s, cos(theta), sin(longitude) * s);
}

fn cdf_value(index: u32) -> f32 {
    return cdf[index >> 2u][index & 3u];
}

fn upper_bound_cdf(start: u32, len: u32, value: f32) -> u32 {
    var low = 0u;
    var high = len;
    loop {
        if (low >= high) { break; }
        let mid = (low + high) / 2u;
        if (cdf_value(start + mid) < value) { low = mid + 1u; } else { high = mid; }
    }
    return low;
}

fn env_eval(direction: vec3<f32>) -> vec3<f32> {
    if (scene_info.env.x == 0u) { return vec3<f32>(0.0); }
    let uv = direction_to_uv(direction);
    return textureSampleLevel(env_tex, env_sampler, uv, 0.0).rgb * scene_info.params.x;
}

fn env_sample(u1: f32, u2: f32) -> vec3<f32> {
    if (scene_info.env.x == 0u) { return vec3<f32>(0.0); }
    let cols = scene_info.env.y;
    let rows = scene_info.env.z;
    let row_base = rows * cols;
    let row = min(upper_bound_cdf(row_base, rows, u2), rows - 1u);
    var row_prior = 0.0;
    if (row > 0u) { row_prior = cdf_value(row_base + row - 1u); }
    let row_span = max(cdf_value(row_base + row) - row_prior, 1.0e-6);
    let sub_v = clamp((u2 - row_prior) / row_span, 0.0, 1.0);

    let col_start = row * cols;
    let col = min(upper_bound_cdf(col_start, cols, u1), cols - 1u);
    var col_prior = 0.0;
    if (col > 0u) { col_prior = cdf_value(col_start + col - 1u); }
    let col_span = max(cdf_value(col_start + col) - col_prior, 1.0e-6);
    let sub_u = clamp((u1 - col_prior) / col_span, 0.0, 1.0);

    let u = (f32(col) + sub_u) / f32(cols);
    let v = (f32(row) + sub_v) / f32(rows);
    let direction = direction_from_uv(u, v);
    let radiance = textureSampleLevel(env_tex, env_sampler, vec2<f32>(u, v), 0.0).rgb;
    let luma = dot(radiance, vec3<f32>(0.2126, 0.7152, 0.0722));
    let weight = max(luma, 0.0) * max(sin(v * PI), 1.0e-6);
    let pdf = max(
        weight * f32(cols * rows) / (2.0 * PI * PI * max(scene_info.params.z, 1.0e-6)),
        1.0e-8);
    return radiance * scene_info.params.x / pdf;
}

fn orthonormal_basis(n: vec3<f32>) -> mat3x3<f32> {
    var up = vec3<f32>(0.0, 1.0, 0.0);
    if (abs(n.y) > 0.999) { up = vec3<f32>(1.0, 0.0, 0.0); }
    let tangent = normalize(cross(up, n));
    let bitangent = cross(n, tangent);
    return mat3x3<f32>(tangent, bitangent, n);
}

fn cosine_hemisphere(n: vec3<f32>, u1: f32, u2: f32) -> vec3<f32> {
    let r = sqrt(max(u1, 0.0));
    let phi = TAU * u2;
    let basis = orthonormal_basis(n);
    return normalize(basis * vec3<f32>(r * cos(phi), r * sin(phi), sqrt(max(1.0 - u1, 0.0))));
}

/// Sample a visible normal from the isotropic GGX distribution using
/// Heitz's VNDF construction. `v` points away from the surface and `alpha`
/// is the squared roughness. At alpha = 1 the lobe is genuinely broad; a
/// cosine hemisphere mixed toward the normal is not, which left a readable
/// mirror image on rough floors.
fn sample_ggx_vndf(
    n: vec3<f32>,
    v: vec3<f32>,
    alpha: f32,
    u1: f32,
    u2: f32,
) -> vec3<f32> {
    let a = clamp(alpha, 1.0e-4, 1.0);
    let basis = orthonormal_basis(n);
    let vt = vec3<f32>(dot(v, basis[0]), dot(v, basis[1]), dot(v, basis[2]));
    let vh = normalize(vec3<f32>(a * vt.x, a * vt.y, max(vt.z, 1.0e-4)));
    let lensq = vh.x * vh.x + vh.y * vh.y;
    var t1: vec3<f32>;
    if (lensq > 1.0e-8) {
        t1 = vec3<f32>(-vh.y, vh.x, 0.0) / sqrt(lensq);
    } else {
        t1 = vec3<f32>(1.0, 0.0, 0.0);
    }
    let t2 = cross(vh, t1);
    let r = sqrt(clamp(u1, 0.0, 1.0));
    let phi = TAU * u2;
    var ct = r * cos(phi);
    var st = r * sin(phi);
    // Heitz section 4.2: collapse the projected disk onto the spherical cap
    // visible from the stretched view direction.
    st = mix(sqrt(max(1.0 - ct * ct, 0.0)), st, 0.5 * (1.0 + vh.z));
    let nh = ct * t1 + st * t2 + sqrt(max(1.0 - ct * ct - st * st, 0.0)) * vh;
    let h_tangent = normalize(vec3<f32>(a * nh.x, a * nh.y, max(nh.z, 0.0)));
    return normalize(basis * h_tangent);
}

fn sample_bsdf(
    incoming: vec3<f32>,
    normal: vec3<f32>,
    material: RtMaterial,
    u1: f32,
    u2: f32,
    choose: f32,
) -> BsdfSample {
    let metallic = clamp(material.params.x, 0.0, 1.0);
    let roughness = clamp(material.params.y, 0.015, 1.0);
    let transmission = clamp(material.params.z, 0.0, 1.0);
    let base = clamp(material.base_color.rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    let view = -incoming;
    let ndotv = max(dot(view, normal), 1.0e-4);
    let f0 = mix(vec3<f32>(0.04), base, metallic);
    let grazing = pow(1.0 - ndotv, 5.0);
    let average_fresnel = f0 + (vec3<f32>(1.0) - f0) * grazing;
    // Dielectrics keep their 4% Fresnel sheen, but it is selected with the
    // true Fresnel probability instead of a fixed 25% specular path.
    let spec_probability = clamp(
        max(max(average_fresnel.r, average_fresnel.g), average_fresnel.b),
        0.0,
        1.0,
    );
    // Artistic override: emissive.w carries Material3D's Reflection slider.
    // Scaling the selection probability lets the diffuse branch reclaim the
    // energy instead of simply darkening the surface.
    let reflection = clamp(material.emissive.w, 0.0, 1.0);
    let p_spec = spec_probability * reflection;
    let p_diff = max(1.0 - transmission - p_spec, 0.0);
    var result: BsdfSample;
    result.direction = vec4<f32>(0.0);
    result.weight = vec4<f32>(0.0);

    if (choose < transmission && transmission > 0.0) {
        let front = dot(incoming, normal) < 0.0;
        var n = normal;
        var eta = 1.0 / 1.5;
        if (!front) { n = -normal; eta = 1.5; }
        var refracted = refract(-incoming, n, eta);
        if (dot(refracted, refracted) < 1.0e-8) { refracted = reflect(incoming, n); }
        result.direction = vec4<f32>(normalize(refracted), 0.0);
        result.weight = vec4<f32>(base / max(transmission, 1.0e-4), 0.0);
        return result;
    }

    if (choose < transmission + p_spec) {
        let alpha = roughness * roughness;
        let half_vector = sample_ggx_vndf(normal, view, alpha, u1, u2);
        let reflected = normalize(reflect(incoming, half_vector));
        if (dot(reflected, normal) <= 0.0) {
            // A visible-normal sample can still reflect below the surface at
            // very high roughness. That sample has zero BSDF contribution.
            // Reflecting it about the geometric normal instead reintroduced a
            // perfect mirror image on rough floors, so terminate it here.
            return result;
        }
        let cos_half = max(dot(view, half_vector), 0.0);
        let ndot_l = max(dot(reflected, normal), 1.0e-4);
        let fresnel = f0 + (vec3<f32>(1.0) - f0) * pow(1.0 - cos_half, 5.0);
        // VNDF sampling removes D and G from the BRDF/PDF ratio; the remaining
        // cosine term is required for energy conservation on rough surfaces.
        let weight = min(
            fresnel / (max(spec_probability, 1.0e-4) * ndot_l),
            vec3<f32>(8.0));
        result.direction = vec4<f32>(reflected, 0.0);
        result.weight = vec4<f32>(weight, 0.0);
        return result;
    }

    if (p_diff > 0.0) {
        let diffuse = cosine_hemisphere(normal, u1, u2);
        result.direction = vec4<f32>(diffuse, 0.0);
        result.weight = vec4<f32>(base * (1.0 - metallic) / p_diff, 0.0);
    }
    return result;
}

fn default_material() -> RtMaterial {
    var material: RtMaterial;
    material.base_color = vec4<f32>(0.8, 0.8, 0.8, 1.0);
    material.emissive = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    material.params = vec4<f32>(0.0, 0.8, 0.0, -1.0);
    material.textures = vec4<u32>(0u);
    material.flags = vec4<u32>(0u);
    return material;
}

fn direct_lights(position: vec3<f32>, normal: vec3<f32>, albedo: vec3<f32>) -> vec3<f32> {
    var sum = vec3<f32>(0.0);
    let count = min(scene_info.counts.w, 16u);
    for (var i = 0u; i < count; i = i + 1u) {
        let light = lights[i];
        let kind = light.flags.x;
        var l = vec3<f32>(0.0);
        var distance = 1.0e30;
        var attenuation = 1.0;
        if (kind == 0u || kind == 4u) {
            let delta = light.position.xyz - position;
            distance = length(delta);
            if (distance < 1.0e-4) { continue; }
            l = delta / distance;
            let range = max(light.params.x, 1.0);
            attenuation = 1.0 / (1.0 + (distance / range) * (distance / range));
            if (kind == 4u) {
                let axis = normalize(-light.direction.xyz);
                let cone = smoothstep(light.params.y, min(light.params.y + 0.15, 0.9999), dot(axis, -l));
                attenuation = attenuation * cone;
            }
        } else if (kind == 1u) {
            l = normalize(-light.direction.xyz);
        } else {
            continue;
        }
        let ndotl = max(dot(normal, l), 0.0);
        if (ndotl <= 0.0 || attenuation <= 0.0) { continue; }
        let shadow = trace_scene(position + normal * 1.0e-3, l, distance - 2.0e-3);
        if (shadow.data.y > 0.5) { continue; }
        sum = sum + albedo / PI * ndotl * attenuation * light.colour_intensity.rgb * light.colour_intensity.w;
    }
    return sum;
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let width = params.viewport.x;
    let height = params.viewport.y;
    let tile_x = params.tile.x + gid.x;
    let tile_y = params.tile.y + gid.y;
    if (tile_x >= width || tile_y >= height) { return; }
    let pixel_index = tile_y * width + tile_x;

    let spp_begin = params.tile.z;
    let spp_end = min(params.tile.w, params.samples.y);
    let sequence = params.samples.x;
    let frame = u32(max(camera.origin.w, 0.0));

    for (var sample_index = spp_begin; sample_index < spp_end; sample_index = sample_index + 1u) {
        let seed = pcg_hash(
            params.scene_hash.x ^ params.camera_hash.x ^ (frame * 747796405u) ^ sample_index);
        let jitter = sample2d(sequence, 0u, sample_index, seed);
        let pixel = vec2<f32>(f32(tile_x) + jitter.x, f32(tile_y) + jitter.y);
        let ndc = vec2<f32>(
            pixel.x / f32(width) * 2.0 - 1.0,
            1.0 - pixel.y / f32(height) * 2.0);
        var direction = normalize(
            camera.forward.xyz
            + camera.right.xyz * ndc.x * camera.lens.x
            + camera.up.xyz * ndc.y * camera.lens.y);
        var origin = camera.origin.xyz;
        var throughput = vec3<f32>(1.0);
        var radiance = vec3<f32>(0.0);

        for (var bounce = 0u; bounce < MAX_BOUNCES; bounce = bounce + 1u) {
            let hit = trace_scene(origin, direction, 1.0e30);
            if (hit.data.y < 0.5) {
                radiance = radiance + throughput * env_eval(direction);
                break;
            }

            var material = default_material();
            if (hit.ids.y < scene_info.counts.z) {
                material = materials[min(hit.ids.y, 63u)];
            }
            let distance = hit.data.x;
            let world_position = hit.position.xyz;
            var normal = normalize(hit.normal.xyz);
            if (bounce == 0u) {
                accum[pixel_index].albedo = accum[pixel_index].albedo + vec4<f32>(material.base_color.rgb, 1.0);
                accum[pixel_index].normal_depth = accum[pixel_index].normal_depth + vec4<f32>(normal, distance);
                accum[pixel_index].position_id = accum[pixel_index].position_id + vec4<f32>(world_position, f32(hit.ids.z));
            }
            if (dot(direction, normal) > 0.0) { normal = -normal; }

            radiance = radiance + throughput * material.emissive.rgb;

            let dim = 6u + bounce * 8u;
            let env_u = sample2d(sequence, dim, sample_index, seed);
            let cos_env = max(dot(normal, direction_from_uv(env_u.x, env_u.y)), 0.0);
            if (scene_info.env.x != 0u && cos_env > 0.0) {
                let env_dir = direction_from_uv(env_u.x, env_u.y);
                let shadow = trace_scene(world_position + normal * 1.0e-3, env_dir, 1.0e30);
                if (shadow.data.y < 0.5) {
                    let web = env_sample(env_u.x, env_u.y);
                    radiance = radiance + throughput * material.base_color.rgb / PI * cos_env * web;
                }
            }
            radiance = radiance + throughput * direct_lights(world_position, normal, material.base_color.rgb);

            let bsdf_u = sample2d(sequence, dim + 2u, sample_index, seed);
            let choose = random01(seed, dim + 4u);
            let bsdf = sample_bsdf(direction, normal, material, bsdf_u.x, bsdf_u.y, choose);
            if (dot(bsdf.direction.xyz, bsdf.direction.xyz) < 1.0e-8) { break; }
            throughput = throughput * clamp(bsdf.weight.rgb, vec3<f32>(0.0), vec3<f32>(8.0));
            origin = world_position + normal * 1.0e-3;
            direction = normalize(bsdf.direction.xyz);

            if (bounce >= 2u) {
                let q = clamp(max(max(throughput.r, throughput.g), throughput.b), 0.05, 0.95);
                if (random01(seed, dim + 5u) > q) { break; }
                throughput = throughput / q;
            }
        }

        accum[pixel_index].beauty = accum[pixel_index].beauty + vec4<f32>(radiance, 1.0);
    }
}
";

fn full_shader() -> String {
    let mut out = String::with_capacity(SHADER.len() + SHADER_TAIL.len());
    out.push_str(SHADER);
    out.push_str(SHADER_TAIL);
    out
}

/// Backward-compatible name for the AOV selector used by Stage 3 callers.
pub use super::aov::AovKind as PathAov;

struct SessionState {
    options: RenderOptions,
    tiles: TilePlan,
    tile_index: usize,
    spp_done: u32,
    camera_hash: Hash128,
    cancellation: CancellationToken,
}

/// Progressive offline path tracer using only WGSL compute.
pub struct PathTracer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
    gpu_scene: super::debug::RtGpuScene,
    camera_buffer: wgpu::Buffer,
    params_buffer: wgpu::Buffer,
    scene_info_buffer: wgpu::Buffer,
    materials_buffer: wgpu::Buffer,
    lights_buffer: wgpu::Buffer,
    cdf_buffer: wgpu::Buffer,
    _env_texture: wgpu::Texture,
    env_view: wgpu::TextureView,
    env_sampler: wgpu::Sampler,
    accum_buffer: wgpu::Buffer,
    aov_textures: AovTextureSet,
    aov_resolve: AovResolvePass,
    width: u32,
    height: u32,
    far_plane: f32,
    scene_hash: Hash128,
    environment_hash: Hash128,
    session: Option<SessionState>,
}

impl PathTracer {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        prepared: &RtPreparedScene,
        environment: Option<&RtHdriGpu>,
        width: u32,
        height: u32,
    ) -> Result<Self, RenderRtError> {
        if width == 0 || height == 0 {
            return Err(RenderRtError::InvalidResolution(width, height));
        }
        let scene_hash = hash_scene(prepared);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Noda RT path WGSL"),
            source: wgpu::ShaderSource::Wgsl(full_shader().into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Noda RT path bindings"),
            entries: &[
                uniform(0),
                uniform(1),
                storage(2),
                storage(3),
                storage(4),
                storage(5),
                storage(6),
                storage(7),
                storage(8),
                uniform(9),
                uniform_array(
                    10,
                    std::mem::size_of::<super::layout::RtMaterialGpu>() * MAX_RT_MATERIALS,
                ),
                uniform_array(
                    11,
                    std::mem::size_of::<super::layout::RtLightGpu>() * MAX_RT_LIGHTS,
                ),
                uniform_array(12, MAX_RT_CDF_SAMPLES * 4),
                wgpu::BindGroupLayoutEntry {
                    binding: 13,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 14,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 15,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Noda RT path pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("Noda RT path pass"),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });

        let gpu_scene = super::debug::RtGpuScene::new(device, queue, &prepared.gpu);
        let camera_buffer =
            empty_uniform(device, std::mem::size_of::<RtCameraGpu>(), "Noda RT camera");
        let params_buffer = empty_uniform(
            device,
            std::mem::size_of::<RtRenderParamsGpu>(),
            "Noda RT params",
        );

        let material_bytes =
            padded_bytes::<super::layout::RtMaterialGpu>(&prepared.gpu.materials, MAX_RT_MATERIALS);
        let light_bytes =
            padded_bytes::<super::layout::RtLightGpu>(&prepared.gpu.lights, MAX_RT_LIGHTS);
        let materials_buffer = upload_raw(
            device,
            queue,
            &material_bytes,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            "Noda RT materials",
        );
        let lights_buffer = upload_raw(
            device,
            queue,
            &light_bytes,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            "Noda RT lights",
        );

        let (env_texture, env_view, env_sampler, cdf_bytes, scene_info) = match environment {
            Some(env) => {
                let (pixels, bytes_per_row) = half_image_bytes(&env.image);
                let texture = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("Noda RT environment"),
                    size: wgpu::Extent3d {
                        width: env.image.w as u32,
                        height: env.image.h as u32,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba16Float,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                });
                queue.write_texture(
                    texture.as_image_copy(),
                    &pixels,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(bytes_per_row),
                        rows_per_image: Some(env.image.h as u32),
                    },
                    wgpu::Extent3d {
                        width: env.image.w as u32,
                        height: env.image.h as u32,
                        depth_or_array_layers: 1,
                    },
                );
                let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
                    label: Some("Noda RT environment sampler"),
                    address_mode_u: wgpu::AddressMode::Repeat,
                    address_mode_v: wgpu::AddressMode::ClampToEdge,
                    mag_filter: wgpu::FilterMode::Linear,
                    min_filter: wgpu::FilterMode::Linear,
                    ..Default::default()
                });
                let info = RtSceneInfoGpu {
                    counts: [
                        prepared.gpu.vertices.len() as u32,
                        prepared.gpu.triangles.len() as u32,
                        prepared.gpu.materials.len() as u32,
                        prepared.gpu.lights.len() as u32,
                    ],
                    env: [1, env.cdf_width as u32, env.cdf_height as u32, 0],
                    params: [
                        env.intensity,
                        env.rotation_radians,
                        env.total_weight,
                        1000.0,
                    ],
                };
                (
                    texture,
                    view,
                    sampler,
                    bytemuck::cast_slice(&env.cdf).to_vec(),
                    info,
                )
            }
            None => {
                let image = crate::engine::Image::filled(2, 2, [0.0, 0.0, 0.0, 1.0]);
                let (pixels, bytes_per_row) = half_image_bytes(&image);
                let texture = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("Noda RT empty environment"),
                    size: wgpu::Extent3d {
                        width: 2,
                        height: 2,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba16Float,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                });
                queue.write_texture(
                    texture.as_image_copy(),
                    &pixels,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(bytes_per_row),
                        rows_per_image: Some(2),
                    },
                    wgpu::Extent3d {
                        width: 2,
                        height: 2,
                        depth_or_array_layers: 1,
                    },
                );
                let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                let sampler = device.create_sampler(&Default::default());
                let info = RtSceneInfoGpu {
                    counts: [
                        prepared.gpu.vertices.len() as u32,
                        prepared.gpu.triangles.len() as u32,
                        prepared.gpu.materials.len() as u32,
                        prepared.gpu.lights.len() as u32,
                    ],
                    env: [0, 1, 1, 0],
                    params: [0.0, 0.0, 1.0, 1000.0],
                };
                (
                    texture,
                    view,
                    sampler,
                    vec![0u8; MAX_RT_CDF_SAMPLES * 4],
                    info,
                )
            }
        };

        let environment_hash = match environment {
            Some(env) => {
                let info = RtSceneInfoGpu {
                    counts: [
                        prepared.gpu.vertices.len() as u32,
                        prepared.gpu.triangles.len() as u32,
                        prepared.gpu.materials.len() as u32,
                        prepared.gpu.lights.len() as u32,
                    ],
                    env: [1, env.cdf_width as u32, env.cdf_height as u32, 0],
                    params: [
                        env.intensity,
                        env.rotation_radians,
                        env.total_weight,
                        1000.0,
                    ],
                };
                hash_environment(&info, &env.cdf)
            }
            None => [0; 4],
        };
        let scene_info_buffer = upload_struct(device, queue, &scene_info, "Noda RT scene info");
        let cdf_buffer = upload_raw(
            device,
            queue,
            &cdf_bytes,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            "Noda RT environment CDF",
        );
        let accum_size =
            (width as u64) * (height as u64) * std::mem::size_of::<RtAccumPixelGpu>() as u64;
        let accum_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Noda RT accumulation"),
            size: accum_size,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let aov_textures = AovTextureSet::new(device, width, height)?;
        let aov_resolve = AovResolvePass::new(device, queue)?;

        Ok(Self {
            device: device.clone(),
            queue: queue.clone(),
            pipeline,
            layout,
            gpu_scene,
            camera_buffer,
            params_buffer,
            scene_info_buffer,
            materials_buffer,
            lights_buffer,
            cdf_buffer,
            _env_texture: env_texture,
            env_view,
            env_sampler,
            accum_buffer,
            aov_textures,
            aov_resolve,
            width,
            height,
            far_plane: scene_info.params[3],
            scene_hash,
            environment_hash,
            session: None,
        })
    }

    pub fn begin(
        &mut self,
        camera: &RtCameraGpu,
        options: RenderOptions,
        cancellation: CancellationToken,
    ) -> Result<(), RenderRtError> {
        let options = options.validated();
        let tiles = TilePlan::new(self.width, self.height, options.tile_size);
        self.queue
            .write_buffer(&self.camera_buffer, 0, bytemuck::bytes_of(camera));
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.clear_buffer(&self.accum_buffer, 0, None);
        self.queue.submit(Some(encoder.finish()));
        self.session = Some(SessionState {
            options,
            tiles,
            tile_index: 0,
            spp_done: 0,
            camera_hash: hash_camera(camera),
            cancellation,
        });
        Ok(())
    }

    pub fn step(&mut self) -> Result<RenderProgress, RenderRtError> {
        let Some(session) = self.session.as_mut() else {
            return Err(RenderRtError::InvalidScene(
                "render has not begun".to_string(),
            ));
        };
        if session.cancellation.is_cancelled() {
            return Err(RenderRtError::Cancelled);
        }
        if session.spp_done >= session.options.max_spp {
            return Ok(self.progress());
        }

        let tile = session.tiles.tiles[session.tile_index];
        let params = RtRenderParamsGpu {
            viewport: [self.width, self.height, 8, 8],
            tile: [
                tile.x,
                tile.y,
                session.spp_done,
                (session.spp_done + session.options.samples_per_dispatch)
                    .min(session.options.max_spp),
            ],
            samples: [
                session.options.sample_sequence.index(),
                session.options.max_spp,
                0,
                0,
            ],
            scene_hash: self.scene_hash,
            camera_hash: session.camera_hash,
            environment: self.environment_hash,
        };
        self.queue
            .write_buffer(&self.params_buffer, 0, bytemuck::bytes_of(&params));

        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Noda RT path frame"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.camera_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.params_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.gpu_scene.vertices.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: self.gpu_scene.triangles.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: self.gpu_scene.blas_nodes.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: self.gpu_scene.blas_order.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: self.gpu_scene.instances.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: self.gpu_scene.tlas_nodes.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: self.gpu_scene.tlas_order.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: self.scene_info_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 10,
                    resource: self.materials_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 11,
                    resource: self.lights_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 12,
                    resource: self.cdf_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 13,
                    resource: wgpu::BindingResource::TextureView(&self.env_view),
                },
                wgpu::BindGroupEntry {
                    binding: 14,
                    resource: wgpu::BindingResource::Sampler(&self.env_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 15,
                    resource: self.accum_buffer.as_entire_binding(),
                },
            ],
        });

        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(tile.width.div_ceil(8), tile.height.div_ceil(8), 1);
        }
        self.queue.submit(Some(encoder.finish()));

        let session = self.session.as_mut().expect("session was checked above");
        session.tile_index += 1;
        if session.tile_index >= session.tiles.tiles.len() {
            session.tile_index = 0;
            session.spp_done = params.tile[3];
        }
        Ok(self.progress())
    }

    pub fn progress(&self) -> RenderProgress {
        let Some(session) = &self.session else {
            return RenderProgress {
                spp_done: 0,
                samples_per_dispatch: 0,
                max_spp: 0,
                tile_index: 0,
                tile_total: 1,
                cancelled: false,
            };
        };
        RenderProgress {
            spp_done: session.spp_done,
            samples_per_dispatch: session.options.samples_per_dispatch,
            max_spp: session.options.max_spp,
            tile_index: session.tile_index,
            tile_total: session.tiles.tiles.len(),
            cancelled: session.cancellation.is_cancelled(),
        }
    }

    /// Resolved `Rgba32Float` GPU textures for downstream compositing nodes.
    pub fn aov_textures(&self) -> &AovTextureSet {
        &self.aov_textures
    }

    /// Run the WGSL resolve pass over the current accumulation buffer.
    pub fn resolve_textures(&self) -> Result<(), RenderRtError> {
        self.aov_resolve
            .resolve(&self.accum_buffer, &self.aov_textures, self.far_plane)
    }

    /// Resolve to GPU textures, then start a non-blocking readback for EXR export.
    pub fn begin_readback(&self) -> Result<AovReadback, RenderRtError> {
        self.resolve_textures()?;
        AovReadback::begin(&self.device, &self.queue, &self.aov_textures)
    }

    pub fn result(&self) -> Result<PathOutputs, RenderRtError> {
        let size =
            self.width as u64 * self.height as u64 * std::mem::size_of::<RtAccumPixelGpu>() as u64;
        let staging = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Noda RT accumulation readback"),
            size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(&self.accum_buffer, 0, &staging, 0, size);
        self.queue.submit(Some(encoder.finish()));
        let (sender, receiver) = std::sync::mpsc::channel();
        staging.map_async(wgpu::MapMode::Read, .., move |result| {
            let _ = sender.send(result);
        });
        let _ = self.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        let mapped = receiver
            .recv()
            .ok()
            .and_then(|result| result.ok())
            .is_some();
        if !mapped {
            return Err(RenderRtError::Readback(
                "path-traced accumulation was not readable".to_string(),
            ));
        }
        let view = staging
            .slice(..)
            .get_mapped_range()
            .map_err(|error| RenderRtError::Readback(error.to_string()))?;
        let pixels: Vec<RtAccumPixelGpu> = bytemuck::cast_slice(&view).to_vec();
        drop(view);
        staging.unmap();

        Ok(images_from_accumulated(
            &pixels,
            self.width,
            self.height,
            self.far_plane,
        ))
    }
}

fn uniform(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn uniform_array(binding: u32, size: usize) -> wgpu::BindGroupLayoutEntry {
    let _ = size;
    uniform(binding)
}

fn storage(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn empty_uniform(device: &wgpu::Device, size: usize, label: &str) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size.max(16) as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn upload_struct<T: Pod>(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    value: &T,
    label: &str,
) -> wgpu::Buffer {
    let buffer = empty_uniform(device, std::mem::size_of::<T>(), label);
    queue.write_buffer(&buffer, 0, bytemuck::bytes_of(value));
    buffer
}

fn upload_raw(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    bytes: &[u8],
    usage: wgpu::BufferUsages,
    label: &str,
) -> wgpu::Buffer {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: bytes.len().max(16) as u64,
        usage,
        mapped_at_creation: false,
    });
    queue.write_buffer(&buffer, 0, bytes);
    buffer
}

fn padded_bytes<T: Pod + Copy + Default>(values: &[T], capacity: usize) -> Vec<u8> {
    let mut padded = vec![T::default(); capacity];
    for (slot, value) in padded.iter_mut().zip(values) {
        *slot = *value;
    }
    bytemuck::cast_slice(&padded).to_vec()
}

fn half_image_bytes(image: &crate::engine::Image) -> (Vec<u8>, u32) {
    let bytes_per_row = ((image.w as u32 * 8).div_ceil(256)) * 256;
    let mut bytes = vec![0u8; (bytes_per_row * image.h as u32) as usize];
    for y in 0..image.h {
        let row = y * bytes_per_row as usize;
        for x in 0..image.w {
            let pixel = image.px[y * image.w + x];
            let offset = row + x * 8;
            for channel in 0..4 {
                let half = half::f16::from_f32(pixel[channel]).to_bits();
                bytes[offset + channel * 2..offset + channel * 2 + 2]
                    .copy_from_slice(&half.to_le_bytes());
            }
        }
    }
    (bytes, bytes_per_row)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::renderer_rt::bvh::BvhOptions;
    use crate::engine::renderer_rt::hdri::RtHdriGpu;
    use crate::engine::renderer_rt::job::CancellationToken;
    use crate::engine::renderer_rt::sampling::SampleSequence;
    use crate::engine::renderer_rt::layout::RtMaterialGpu;
    use crate::engine::renderer_rt::scene::{
        quad_test_scene, RtGeometry, RtInstanceCpu, RtSceneCpu, RtTriangleCpu, RtVertexCpu,
    };
    use crate::engine::scene::Camera;
    use crate::engine::Image;
    use glam::{Mat4, Vec3};

    fn device() -> Option<(
        std::sync::MutexGuard<'static, ()>,
        wgpu::Device,
        wgpu::Queue,
    )> {
        let guard = crate::engine::scene::gpu::DEVICE_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            ..Default::default()
        }))
        .ok()?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("Noda RT path test"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            experimental_features: wgpu::ExperimentalFeatures::default(),
            memory_hints: wgpu::MemoryHints::default(),
            trace: wgpu::Trace::default(),
        }))
        .ok()?;
        Some((guard, device, queue))
    }

    fn reflection_scene(roughness: f32, reflection: f32) -> RtSceneCpu {
        let floor = RtGeometry {
            name: "floor".into(),
            vertices: vec![
                RtVertexCpu {
                    position: Vec3::new(-2.0, -2.0, -3.0),
                    normal: Vec3::Z,
                    uv: [0.0, 0.0],
                },
                RtVertexCpu {
                    position: Vec3::new(2.0, -2.0, -3.0),
                    normal: Vec3::Z,
                    uv: [1.0, 0.0],
                },
                RtVertexCpu {
                    position: Vec3::new(2.0, 2.0, -3.0),
                    normal: Vec3::Z,
                    uv: [1.0, 1.0],
                },
                RtVertexCpu {
                    position: Vec3::new(-2.0, 2.0, -3.0),
                    normal: Vec3::Z,
                    uv: [0.0, 1.0],
                },
            ],
            triangles: vec![
                RtTriangleCpu {
                    indices: [0, 1, 2],
                    material: 0,
                },
                RtTriangleCpu {
                    indices: [0, 2, 3],
                    material: 0,
                },
            ],
        };
        let emitter = RtGeometry {
            name: "emitter".into(),
            vertices: vec![
                RtVertexCpu {
                    position: Vec3::new(-0.05, 0.60, -2.0),
                    normal: Vec3::Z,
                    uv: [0.0, 0.0],
                },
                RtVertexCpu {
                    position: Vec3::new(0.05, 0.60, -2.0),
                    normal: Vec3::Z,
                    uv: [1.0, 0.0],
                },
                RtVertexCpu {
                    position: Vec3::new(0.05, 0.70, -2.0),
                    normal: Vec3::Z,
                    uv: [1.0, 1.0],
                },
                RtVertexCpu {
                    position: Vec3::new(-0.05, 0.70, -2.0),
                    normal: Vec3::Z,
                    uv: [0.0, 1.0],
                },
            ],
            triangles: vec![
                RtTriangleCpu {
                    indices: [0, 1, 2],
                    material: 1,
                },
                RtTriangleCpu {
                    indices: [0, 2, 3],
                    material: 1,
                },
            ],
        };
        RtSceneCpu {
            geometries: vec![floor, emitter],
            instances: vec![
                RtInstanceCpu {
                    geometry: 0,
                    world: Mat4::IDENTITY,
                    object_id: 1,
                    material_override: 0,
                },
                RtInstanceCpu {
                    geometry: 1,
                    world: Mat4::IDENTITY,
                    object_id: 2,
                    material_override: 0,
                },
            ],
            materials: vec![
                RtMaterialGpu {
                    base_color: [0.0, 0.0, 0.0, 1.0],
                    emissive: [0.0, 0.0, 0.0, reflection],
                    params: [0.0, roughness, 0.0, -1.0],
                    textures: [0; 4],
                    flags: [1, 0, 0, 0],
                },
                RtMaterialGpu {
                    base_color: [0.0, 0.0, 0.0, 1.0],
                    emissive: [32.0, 32.0, 32.0, 1.0],
                    params: [0.0, 1.0, 0.0, -1.0],
                    textures: [0; 4],
                    flags: [1, 0, 0, 0],
                },
            ],
            lights: Vec::new(),
        }
    }

    fn render_beauty(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: RtSceneCpu,
        size: u32,
        spp: u32,
    ) -> Image {
        let prepared = scene.prepare(BvhOptions::default());
        let mut tracer = PathTracer::new(&device, &queue, &prepared, None, size, size)
            .expect("reflection test pipeline must build");
        let camera = RtCameraGpu::from_camera(&Camera::default(), size, size, 0);
        tracer
            .begin(
                &camera,
                RenderOptions {
                    max_spp: spp,
                    samples_per_dispatch: 4,
                    tile_size: 16,
                    sample_sequence: SampleSequence::Sobol,
                },
                CancellationToken::default(),
            )
            .expect("reflection test must begin");
        loop {
            if tracer.step().expect("step must dispatch").finished() {
                break;
            }
        }
        tracer.result().expect("result must read back").beauty
    }

    /// The direct emitter sits at the very top of the frame; its virtual image
    /// through the plane lands in this upper-middle band.
    fn reflection_band_max(image: &Image) -> f32 {
        let mut best = 0.0f32;
        for y in (image.h / 5)..(image.h * 3 / 7) {
            for x in (image.w / 3)..(image.w * 2 / 3) {
                let px = image.pixel_at(x, y);
                best = best.max((px[0] + px[1] + px[2]) / 3.0);
            }
        }
        best
    }

    #[test]
    fn progressive_path_tracer_accumulates_beauty_and_aovs() {
        let Some((_guard, device, queue)) = device() else {
            return;
        };
        let prepared = quad_test_scene().prepare(BvhOptions::default());
        let image = crate::engine::Image::filled(8, 4, [1.0, 1.0, 1.0, 1.0]);
        let environment = RtHdriGpu::from_image(&image, 1.0, 0.0);
        let mut tracer = PathTracer::new(&device, &queue, &prepared, Some(&environment), 16, 16)
            .expect("path pipeline must build");
        let camera = RtCameraGpu::from_camera(&Camera::default(), 16, 16, 0);
        let options = RenderOptions {
            max_spp: 16,
            samples_per_dispatch: 4,
            tile_size: 16,
            sample_sequence: SampleSequence::Sobol,
        };
        tracer
            .begin(&camera, options, CancellationToken::default())
            .expect("render must begin");
        loop {
            let progress = tracer.step().expect("step must dispatch");
            if progress.finished() {
                break;
            }
        }
        let outputs = tracer.result().expect("output must read back");
        let centre = 8 * 16 + 8;
        assert!(outputs.beauty.px[centre][0] > 0.0);
        assert!((outputs.normal.px[centre][2] - 1.0).abs() < 0.05);
        assert!((outputs.depth.px[centre][0] - 3.0).abs() < 0.1);
        assert!(outputs.albedo.px[centre][0] > 0.5);
    }

    #[test]
    fn aov_textures_and_async_readback_match_cpu_result() {
        let Some((_guard, device, queue)) = device() else {
            return;
        };
        let prepared = quad_test_scene().prepare(BvhOptions::default());
        let mut tracer = PathTracer::new(&device, &queue, &prepared, None, 16, 16)
            .expect("path pipeline must build");
        let camera = RtCameraGpu::from_camera(&Camera::default(), 16, 16, 0);
        let options = RenderOptions {
            max_spp: 4,
            samples_per_dispatch: 2,
            tile_size: 16,
            sample_sequence: SampleSequence::Pcg,
        };
        tracer
            .begin(&camera, options, CancellationToken::default())
            .expect("render must begin");
        loop {
            let progress = tracer.step().expect("step must dispatch");
            if progress.finished() {
                break;
            }
        }

        let cpu_outputs = tracer.result().expect("CPU result must read back");
        let textures = tracer.aov_textures();
        assert_eq!(
            textures.get(PathAov::Beauty).format(),
            wgpu::TextureFormat::Rgba32Float
        );
        assert!(textures
            .get(PathAov::Beauty)
            .texture()
            .usage()
            .contains(wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC));

        let mut readback = tracer.begin_readback().expect("readback must start");
        for _ in 0..512 {
            if readback.poll() {
                break;
            }
            std::thread::yield_now();
        }
        let gpu_outputs = if readback.is_ready() {
            readback.finish().expect("ready readback must decode")
        } else {
            readback
                .finish_blocking()
                .expect("blocking fallback must decode")
        };

        let centre = 8 * 16 + 8;
        for aov in [
            PathAov::Beauty,
            PathAov::Albedo,
            PathAov::Normal,
            PathAov::Depth,
            PathAov::Position,
            PathAov::ObjectId,
        ] {
            let expected = cpu_outputs.image(aov).px[centre];
            let actual = gpu_outputs.image(aov).px[centre];
            for channel in 0..4 {
                assert!(
                    (expected[channel] - actual[channel]).abs() < 1.0e-4,
                    "{aov:?} channel {channel} differed: {expected:?} vs {actual:?}"
                );
            }
        }
    }

    #[test]
    fn roughness_changes_path_traced_reflection() {
        let Some((_guard, device, queue)) = device() else {
            return;
        };
        let sharp = render_beauty(&device, &queue, reflection_scene(0.02, 1.0), 64, 512);
        let rough = render_beauty(&device, &queue, reflection_scene(1.0, 1.0), 64, 512);
        let mut changed = 0;
        for y in 0..sharp.h {
            for x in 0..sharp.w {
                let a = sharp.pixel_at(x, y);
                let b = rough.pixel_at(x, y);
                if (a[0] - b[0]).abs() > 0.01
                    || (a[1] - b[1]).abs() > 0.01
                    || (a[2] - b[2]).abs() > 0.01
                {
                    changed += 1;
                }
            }
        }
        assert!(
            changed > 16,
            "roughness must change the path-traced reflection, got {changed} pixels"
        );
        let sharp_max = reflection_band_max(&sharp);
        let rough_max = reflection_band_max(&rough);
        assert!(sharp_max > 0.0, "smooth material must show a reflection");
        assert!(
            rough_max < sharp_max * 0.5,
            "rough material must suppress the coherent reflection: smooth={sharp_max} rough={rough_max}"
        );
    }

    #[test]
    fn zero_reflection_strength_removes_the_specular_image() {
        let Some((_guard, device, queue)) = device() else {
            return;
        };
        let full = render_beauty(&device, &queue, reflection_scene(0.02, 1.0), 64, 256);
        let disabled = render_beauty(&device, &queue, reflection_scene(0.02, 0.0), 64, 256);
        let full_max = reflection_band_max(&full);
        let disabled_max = reflection_band_max(&disabled);
        assert!(full_max > 0.0, "the control scene must show a reflection");
        assert!(
            disabled_max < full_max * 0.1,
            "Reflection 0 must remove the specular image: full={full_max} disabled={disabled_max}"
        );
    }

    #[test]
    fn shader_samples_ggx_visible_normals() {
        let shader = full_shader();
        assert!(shader.contains("sample_ggx_vndf"), "GGX VNDF sampler missing");
        assert!(
            shader.contains("let alpha = roughness * roughness;"),
            "roughness must be squared into GGX alpha"
        );
        assert!(
            shader.contains("st = mix(sqrt(max(1.0 - ct * ct, 0.0)), st, 0.5 * (1.0 + vh.z));"),
            "Heitz VNDF spherical-cap mapping must be present"
        );
        assert!(
            shader.contains("fresnel / (max(spec_probability, 1.0e-4) * ndot_l)"),
            "Schlick Fresnel and the VNDF cosine term must weight the specular lobe"
        );
        assert!(
            shader.contains("let p_spec = spec_probability * reflection;"),
            "Material3D Reflection must scale the specular selection probability"
        );
        assert!(
            !shader.contains("reflected = normalize(reflect(incoming, normal));"),
            "invalid VNDF samples must not fall back to a perfect mirror"
        );
        assert!(
            !shader.contains("max(metallic, 0.25)"),
            "fixed 25% dielectric specular path must be gone"
        );
        assert!(
            !shader.contains("mix(normal, cosine_hemisphere(normal, u1, u2), roughness)"),
            "cosine-hemisphere specular approximation must be gone"
        );
    }

    #[test]
    fn cancellation_prevents_further_dispatches() {
        let Some((_guard, device, queue)) = device() else {
            return;
        };
        let prepared = quad_test_scene().prepare(BvhOptions::default());
        let mut tracer = PathTracer::new(&device, &queue, &prepared, None, 16, 16)
            .expect("path pipeline must build");
        let camera = RtCameraGpu::from_camera(&Camera::default(), 16, 16, 0);
        let token = CancellationToken::default();
        tracer
            .begin(&camera, RenderOptions::default(), token.clone())
            .expect("render must begin");
        token.cancel();
        assert!(matches!(tracer.step(), Err(RenderRtError::Cancelled)));
    }
}
