# Behaviour-only specification: film grain and degrain

## 1. Scope

This specification covers two native features:

1. an upgrade to the grain stage of the existing `FilmLook` node; and
2. a new `Degrain` node that reduces noise with a temporal and spatial filter.

The only external information used to write this specification was the public,
README-level description of an MIT-licensed Rust film-simulation project and
general, published signal-processing concepts. No reference source, source
snapshot, shader, preset table, transcript, or vendor implementation was read.

The implementer must start with a fresh context and work only from:

- this specification;
- the project's `Image` data model and renderer conventions;
- the required public API given below.

The implementer must not read the previous grain implementation, any version
snapshot, the conversation transcript, or any external project. The implementer
must not fetch web pages and must not add trademarked film-stock presets. The
goal is equivalent observable behaviour and file compatibility, not source
similarity.

## 2. Shared data model and conventions

`Image` is in `crate::engine`. It has:

```rust
pub struct Image {
    pub w: usize,
    pub h: usize,
    pub px: Vec<[f32; 4]>,
    pub channels: BTreeMap<String, Vec<f32>>,
}
```

Pixels are row-major, linear-light RGBA. Auxiliary float planes live in
`channels` under qualified names such as `beauty.R` or `Z`.

All operations in this spec must:

- treat non-finite input values as zero for noise/filter calculations;
- leave the alpha plane of every output pixel equal to the current frame's
  input alpha;
- preserve the current frame's auxiliary channels unchanged;
- be deterministic: the same input images, parameters and frame index always
  produce the same output;
- use Rec.709 luminance `0.2126 R + 0.7152 G + 0.0722 B` when a scalar luma is
  needed, using the project's standard luma helper if one is available.

## 3. FilmLook grain upgrade

### 3.1 Public API

The existing call signature remains:

```rust
pub fn apply(img: &Image, p: &FilmLookParams) -> Image;
```

`FilmLookParams` keeps every existing field and gains exactly one new field:

```rust
pub grain_tone_response: f32,
```

The default is `0.35`. Unknown or non-finite values clamp to `[0, 1]`.

Existing grain keys keep their names so existing `.noda` and `.slt` projects
load unchanged. Their user-visible labels and meanings are refined as follows:

| Key | Type | Default | Range | New label | Group |
|---|---|---:|---:|---|---|
| `grain_amount` | float | `0.08` | `0..1` | `RMS Granularity` | `Grain` |
| `grain_size` | float | `1.0` | `0..8` | `Radius (px)` | `Grain` |
| `grain_color` | linear colour | `[1,1,1,1]` | `0..4` | `Colour` | `Grain` |
| `grain_seed` | int | `7` | `0..100000` | `Seed` | `Grain` |
| `grain_tone_response` | float | `0.35` | `0..1` | `Tone Response` | `Grain` |

`grain_size` may now be zero. Existing files containing `1` remain valid; their
appearance changes from hard square noise to correlated grain.

### 3.2 Grain field

The grain is a zero-mean scalar field generated once per frame, then coloured
per channel.

1. Let `frame_index = frame.round()` and `seed = grain_seed as u32`.
2. For each integer pixel `(x, y)`, compute a deterministic white-noise value
   from a pure integer hash of `(x, y, frame_index, seed)`. The same four inputs
   must always yield the same value, and changing `seed` or `frame_index` must
   change the field. Map the hash to the signed range `[-0.5, 0.5]`.
3. Let `radius = round(clamp(grain_size, 0, 8))`.
4. If `radius` is zero, use the white field directly. If `radius` is greater
   than zero, apply a separable box blur of that radius with clamped image
   edges. A radius of `r` averages the `2r + 1` samples centred on each pixel.
5. Subtract the field mean and divide by its RMS over the frame. If the RMS is
   less than `1e-6`, leave the field at zero. After this normalisation the
   field's RMS is one, so `grain_amount` directly controls RMS granularity.

The hash and blur are implementation details; their required observable
properties are determinism, zero mean, unit RMS and positive spatial
correlation for `radius > 0`.

### 3.3 Per-pixel application

Grain is applied after halation, bleach, tint, vignette and dust, and before
any `.cube` LUT and final `mix`, preserving the current FilmLook stage order.

For each pixel, using the pre-grain RGB value `c` and clamped luma `l`:

```text
tone_weight = 1 - grain_tone_response * smoothstep(0.65, 1.0, l)
grain_rgb[k] = field * grain_amount * tone_weight * grain_color[k]
c[k] = c[k] + grain_rgb[k]       for k in 0, 1, 2
```

`grain_color[3]` is ignored. Alpha is unchanged. `tone_weight` is clamped to
`[0, 1]`. With `grain_tone_response = 0`, all tones receive equal grain; with
higher values, highlights receive progressively less grain while shadows and
midtones retain it.

If `grain_amount` is zero or non-finite, skip grain generation entirely.

### 3.4 FilmLook grain tests

An implementation must pass tests that verify:

1. increasing `grain_amount` increases the measured deviation from a flat
   constant image;
2. `grain_size = 2` produces lower pixel-to-pixel variation than
   `grain_size = 0` for the same seed and frame;
3. identical seed, frame and parameters produce bit-identical output;
4. changing `grain_seed` changes the grain field;
5. with `grain_tone_response = 1`, a bright flat pixel receives less grain than
   a mid-grey flat pixel;
6. alpha remains unchanged;
7. `mix = 0` remains an exact identity operation.

## 4. Degrain node

### 4.1 Node identity

| Property | Value |
|---|---|
| `NodeKind` | `Degrain` |
| Class / script name | `Degrain` |
| Display name | `Degrain` |
| Description | `Temporal and spatial noise reduction with motion and edge rejection` |
| Category | `Filter` |
| Inputs | `Input`, `Mask` |
| Output | one image |

The universal `Mask` input is applied by the renderer after degrain, exactly as
for other filter nodes. Accepted script aliases are `Degrain` and `DeGrain`.

### 4.2 Public API

```rust
pub const DEGRAIN_METHOD_OPTIONS: &[&str] =
    &["Temporal + Spatial", "Temporal", "Spatial"];

pub struct DegrainParams {
    pub method: usize,
    pub temporal_frames: usize,
    pub temporal_amount: f32,
    pub spatial_amount: f32,
    pub spatial_radius: f32,
    pub motion_threshold: f32,
    pub edge_threshold: f32,
    pub mix: f32,
}

pub fn render(current: &Image, neighbours: &[Option<&Image>], p: &DegrainParams) -> Image;
```

`neighbours` contains exactly `2 * temporal_frames` entries ordered from oldest
to newest with the current frame omitted. For `temporal_frames = r`, the order
is:

```text
-r, -(r-1), ..., -1, +1, ..., +(r-1), +r
```

An unavailable neighbour is represented by `None`. `render` must skip `None`
entries and must not substitute a blank image.

### 4.3 Parameters

| Key | Type | Default | Range / options | UI label | Group |
|---|---|---:|---|---|---|
| `method` | enumeration | `0` | `DEGRAIN_METHOD_OPTIONS` | `Method` | `Method` |
| `temporal_frames` | int | `1` | `0..3` | `Neighbour Frames` | `Temporal` |
| `temporal_amount` | float | `0.70` | `0..1` | `Temporal Amount` | `Temporal` |
| `motion_threshold` | float | `0.08` | `0..1` | `Motion Threshold` | `Temporal` |
| `spatial_amount` | float | `0.35` | `0..1` | `Spatial Amount` | `Spatial` |
| `spatial_radius` | float | `1.0` | `0..8` | `Radius (px)` | `Spatial` |
| `edge_threshold` | float | `0.12` | `0..1` | `Edge Threshold` | `Spatial` |
| `mix` | float | `1.0` | `0..1` | `Mix` | `Options` |

All method indices outside `0..2` fall back to `0`.

### 4.4 Temporal stage

For each current pixel and each supplied neighbour pixel at the same index:

1. Compute the per-channel absolute RGB difference. Use the maximum of the
   three channel differences as `motion`.
2. If `motion >= motion_threshold`, that neighbour contributes zero.
3. Otherwise its weight is:

   ```text
   similarity = 1 - motion / motion_threshold
   ```

   multiplied by a symmetric temporal weight. For neighbour index `i` in
   `0..neighbours.len()`, use `temporal_weight = 1 / (abs(signed_offset) + 1)`,
   where `signed_offset` is derived from the order in section 4.2.
4. Add the current pixel with weight `1`. If the accumulated neighbour weight
   is zero, the temporal stage is the current pixel.
5. The temporal result is the weighted mean of RGB. This is a rejection filter,
   not motion compensation; no transform or tracker is used.

`temporal_amount` blends between the current pixel and this temporal result.
When `temporal_amount` is zero, the temporal stage is an identity.

### 4.5 Spatial stage

The spatial stage operates on the temporal result.

1. Let `radius = round(clamp(spatial_radius, 0, 8))`. At radius zero the spatial
   stage is an identity.
2. Compute a normalized separable box blur of the stage image using clamped
   image edges.
3. Compute a local edge measure at each pixel from the stage image luma. Use
   one-pixel and two-pixel centred differences:

   ```text
   g1 = max(abs(luma(x+1,y) - luma(x-1,y)),
            abs(luma(x,y+1) - luma(x,y-1)))
   g2 = max(abs(luma(x+2,y) - luma(x-2,y)),
            abs(luma(x,y+2) - luma(x,y-2)))
   edge = min(g1, g2)
   ```

   Taking the smaller of the two scales keeps sustained edges protected while
   letting isolated one-pixel impulses be smoothed. Border pixels use the
   nearest in-range sample on each side.
4. Protect edges and fine detail with:

   ```text
   edge_hi = max(edge_threshold * 2, edge_threshold + 0.01)
   protect = 1 - smoothstep(edge_threshold, edge_hi, edge)
   ```

   The spatial result is `lerp(stage_pixel, blurred_pixel, protect)`.
5. `spatial_amount` blends between the stage pixel and this spatial result.
   When `spatial_amount` is zero, the spatial stage is an identity.

### 4.6 Method selection and final output

- Method `0` applies temporal then spatial.
- Method `1` applies temporal only; spatial parameters are ignored.
- Method `2` applies spatial only; temporal parameters and neighbour frames are
  ignored.

Final output is:

```text
out.rgb = lerp(current.rgb, filtered.rgb, mix)
out.a = current.a
out.channels = current.channels
```

Clamp `mix` to `[0, 1]`. Do not clamp RGB to `[0, 1]`; preserve the project's
float working range.

### 4.7 Renderer contract

- Neighbour frames are evaluated at `frame + offset`, clamped to the project's
  `format.start` and `format.end`.
- The current frame is never included in `neighbours`.
- If a neighbour cannot be evaluated, omit it rather than substituting a blank
  image.
- Different image sizes between current and neighbour frames are an error case;
  renderers should fall back to the current frame unchanged rather than sample
  out of bounds.
- The node must work on a single-frame project: with no neighbours, temporal
  filtering becomes an identity and spatial filtering can still run.

### 4.8 Degrain tests

An implementation must pass tests that verify:

1. identical static neighbours and default parameters leave a flat image
   unchanged within `1e-5`;
2. `mix = 0` and `temporal_amount = 0, spatial_amount = 0` each produce exact
   identity;
3. method `1` with no neighbours is identity;
4. a moving bright edge above `motion_threshold` is not blended into the
   current frame;
5. an isolated one-pixel impulse is reduced by method `2` while a wide step edge
   remains above `0.8` of its original contrast when `edge_threshold = 0`;
6. alpha and auxiliary channels are preserved;
7. repeated renders with the same inputs are bit-identical.

## 5. Release evidence

After implementation, update `PROVENANCE.md`, `README.md`, the Q1 data-loss
register and the workspace memory log. Validation must include:

- `cargo check --all-targets`;
- `cargo test --all-targets`;
- `cargo build --release`;
- the existing `--selftest` and headless project renders;
- the interaction benchmark;
- a new version snapshot containing the release hash and module hashes.
