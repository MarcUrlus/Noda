# Behaviour-only specification: warp, lens and keying operators

## 1. Scope

Rebuild these native operations from behaviour alone:

- radial/anamorphic lens distortion and its inverse;
- `STMap` and `IDistort` UV remapping;
- `EdgeDetect`, `Soften`, `DirectionalBlur` and `Godray`;
- `Speck` and `SpeckColor` clean-plate keying.

The implementer must not read the previous implementation, any transcript, any
version snapshot or any external source. Work only from this specification.

Shared helpers already available in the crate: `Image::sample(x, y, wrap)`,
`Image::get_transparent(x, y)`, `crate::engine::blur(img, radius, passes)`,
`lerp4(a, b, t)` and `straight_image(img)`. A new module may implement private
equivalents locally rather than changing shared code.

## 2. Lens distortion

### Public API

```rust
pub struct LensParams {
    pub k1: f32,
    pub k2: f32,
    pub center: [f32; 2],
    pub squeeze: f32,
    pub asymmetric: [f32; 2],
}
impl Default for LensParams { /* k1=k2=0, center=[0,0], squeeze=1, asymmetric=[0,0] */ }

pub struct LensDistortionParams {
    pub lens: LensParams,
    pub direction: usize,   // 0 = forward map, 1 = inverse map
    pub output_mode: usize, // 0 = image, 1 = UV map
    pub filter: usize,      // 0 = nearest, 1 = bilinear
    pub black_outside: bool,
    pub mix: f32,
}

pub fn radial_undistort(point: [f32; 2], params: LensParams) -> [f32; 2];
pub fn radial_distort(point: [f32; 2], params: LensParams) -> [f32; 2];
pub fn lens_distortion(img: &Image, params: LensDistortionParams) -> Image;
```

The old private/public names containing a vendor reference are not part of the
clean-room API. Use the names above and update call sites.

### Coordinate convention

- `point` is in units of half the largest image dimension, relative to the
  image centre. `center` is an offset in the same units.
- For an image of `w x h`, `half = max(w-1, h-1) * 0.5`.
- A pixel `(x, y)` maps to `p = [(x - (w-1)/2)/half, (y - (h-1)/2)/half]`.
- Mapped pixel coordinates are `sx = p'[0] * half / max(w-1,1) + 0.5`,
  `sy = p'[1] * half / max(h-1,1) + 0.5`.

### Radial map

Let `x = p[0] - cx`, `y = p[1] - cy`, `r2 = x*x + y*y`,
`base = k2*r2 + k1`, `sq = max(squeeze, 0.001)`.

```text
ky = 1 + base*r2 + asymmetric_y*x*x
kx = 1 + (base*r2 + asymmetric_x*y*y) / sq
y' = y / nonzero(ky) + cy
x' = x / nonzero(kx) + cx
```

`nonzero` replaces a value whose absolute value is below `1e-8` with `1e-8`
of the same sign. `radial_undistort` implements this map. `radial_distort`
solves its inverse by guarded Newton iteration with finite-difference
derivatives, at most 16 iterations, and falls back to the target point when
the Jacobian is singular.

### Render behaviour

- `direction = 0` uses `radial_undistort` as the output-to-source map;
  `direction = 1` uses `radial_distort`.
- `output_mode = 1` writes `[sx, 1 - sy, 0, 1]` into RGBA, clamped to `[0,1]`.
- Otherwise sample the source with nearest or bilinear filtering. When
  `black_outside` is false, clamp coordinates to the image instead of returning
  transparent black.
- Blend the sampled result with the original pixel using `mix.clamp(0,1)`.
- With zero coefficients the output must equal the input within small
  bilinear-sampling tolerance.

## 3. UV remapping

### `i_distort`

```rust
pub fn i_distort(
    img: &Image, uv: &Image,
    channel_u: usize, channel_v: usize, channel_a: usize,
    unpremult_uv: bool,
    uv_offset: [f32; 2], uv_scale: [f32; 2],
    filter: usize, clamp_output: bool, black_outside: bool,
    unpremult: bool, mix_amt: f32,
) -> Image;
```

- Output size is `img`'s size.
- Read UV at the same integer pixel. If `unpremult_uv` and alpha is greater
  than `1e-4`, divide RGB by alpha first.
- `u = (u_value - uv_offset[0]) * uv_scale[0]`; same for `v`.
- Sample `img` at `(x + u, y + v)` with the selected filter.
- Multiply sampled RGBA by the selected UV alpha channel.
- Clamp to `[0,1]` when `clamp_output`.
- If `unpremult`, multiply RGB by output alpha.
- Blend with the original pixel using `mix_amt`.

### `stmap`

```rust
pub fn stmap(
    src: &Image, uv: &Image,
    channel_u: usize, channel_v: usize, channel_a: usize,
    unpremult_uv: bool,
    uv_offset: [f32; 2], uv_scale: [f32; 2],
    v_origin: usize, wrap_u: usize, wrap_v: usize,
    filter: usize, clamp_output: bool, black_outside: bool,
    unpremult: bool, mix_amt: f32,
) -> Image;
```

- Output size is `uv`'s size.
- `v_origin = 0` means V is bottom-up: convert to top-down by `1 - v`.
  `v_origin = 1` leaves V unchanged.
- Apply offset and scale before origin conversion.
- Address `src` in normalised coordinates; multiply U by `src.w-1` and V by
  `src.h-1`.
- `wrap_u` / `wrap_v`: 0 = clamp, 1 = repeat, 2 = mirror.
- Other behaviour matches `i_distort` for alpha, clamping, unpremultiply and
  mix. The baseline for Mix is the source pixel at the output coordinate,
  clamped to the source bounds.

Channel indices 0..3 mean R, G, B, A of the supplied image.

## 4. EdgeDetect

```rust
pub fn edge_detect(
    img: &Image, filter: usize, multi_channel: usize,
    blur_size: f32, erode_size: f32, nms: bool,
    unpremult: bool, mix_amt: f32,
) -> Image;
```

- `filter` selects central difference, Sobel, rotation-invariant derivative,
  or a pre-blurred derivative. Unknown values fall back to central difference.
- For filters at or above 3, pre-blur with radius 1.0 and two passes. If
  `blur_size > 0`, blur with that radius and two passes instead.
- Compute horizontal and vertical gradients for each of the four RGBA channels
  using clamped neighbours.
- `multi_channel = 0` uses alpha only; `1` averages the squared gradients of
  all four channels; other values use luminance of the gradient vector.
- Magnitude is the Euclidean length of the gradient.
- `erode_size > 0` shrinks the magnitude map with a rectangular minimum filter.
- `nms` suppresses non-maximal samples along the gradient direction.
- Output RGB is a grey matte of the magnitude; alpha is 1. Blend with the
  original using `mix_amt`.

## 5. Soften

```rust
pub fn soften(
    img: &Image, amount: f32, size: [f32; 2], uniform: bool,
    filter: usize, unpremult: bool, mix_amt: f32,
) -> Image;
```

- `sx = max(size[0], 0)`; `sy = max(if uniform { size[0] } else { size[1] }, 0)`.
- Average size is `(sx + sy) / 2`.
- Choose blur divisor/passes by filter: 2 -> (2.0, 1), 3 -> (3.0, 2),
  4 -> (2.4, 2), default -> (2.4, 3). Blur radius is average size / divisor.
- `amount` is clamped to `[0,1]` and blends the working image towards the blur.
- Restore alpha when `unpremultiply` is selected, then blend with the original
  by `mix_amt`.

## 6. DirectionalBlur

```rust
pub fn directional_blur(
    img: &Image, translate: [f32; 2], rotate: f32, scale: [f32; 2],
    uniform: bool, skew_x: f32, skew_y: f32, skew_order: usize,
    amount: f32, center: [f32; 2], invert: bool, filter: usize,
    samples: i32, centered: bool, fading: f32, clamp_output: bool,
    black_outside: bool, mix_amt: f32,
) -> Image;
```

- Transform vector for pixel `(x,y)` is the displacement caused by rotating,
  scaling and skewing around `center`, plus `translate`, minus `(x,y)`.
- Scale uses `scale[0]` for both axes when `uniform`, otherwise component-wise.
- Skew order 0 applies X then Y; order 1 applies Y then X.
- Multiply the vector by `amount`; negate it when `invert`.
- Take `clamp(samples, 1, 64)` samples along that vector. `centered` spans
  `-0.5..0.5`; otherwise `0..1`.
- Sample with the chosen filter and `black_outside`.
- `fading` biases weights towards earlier or later samples.
- Clamp output when requested, then blend with the original by `mix_amt`.

## 7. Godray

```rust
pub fn godray(
    img: &Image, rotate: f32, scale: [f32; 2], uniform: bool,
    skew_x: f32, skew_y: f32, skew_order: usize, amount: f32,
    center: [f32; 2], invert: bool, filter: usize,
    clamp_output: bool, black_outside: bool,
    from_color: [f32; 4], to_color: [f32; 4], gamma: [f32; 4],
    steps: i32, use_max: bool, mix_amt: f32,
) -> Image;
```

- Sample count is `2^clamp(steps, 0, 8)`.
- `center` is normalised `[0,1]` and converted to pixel coordinates.
- For each sample `t` in `0..1`, zoom around the centre by
  `z = 1 + (scale - 1) * amount * t`, inverted when `invert`.
- Apply rotation and skew around the centre before sampling.
- Accumulate either the average or the maximum sample, depending on `use_max`.
- Map the accumulated luminance through `from_color`, `to_color` and `gamma`.
- Clamp output when requested, then blend with the original by `mix_amt`.

## 8. Speck and SpeckColor

Preserve these public types and their enum index mappings: `SpeckScreen`,
`SpeckReplace`, `SpeckSourceAlpha`, `SpeckOutput`, `SpeckParams`,
`SpeckColorParams`, and these functions:

```rust
pub fn speck_key(
    fg: &Image, pfg: Option<&Image>, clean: Option<&Image>,
    bg: Option<&Image>, inside: Option<&Image>, outside: Option<&Image>,
    p: &SpeckParams,
) -> Image;
pub fn speck_color(src: &Image, inside: Option<&Image>, p: &SpeckColorParams) -> Image;
```

### Speck behaviour

- Work in straight RGB. Alpha <= `1e-4` produces black RGB.
- When a PFg clip is supplied, it supplies the colour used for screen-key
  measurement; Fg supplies the source pixel used for output and replacement.
  Without PFg, Fg supplies both roles.
- Compute the foreground key as `1 - source_key / screen_key`, following PIK.
  Green screen uses green minus red/blue; blue screen uses blue minus
  red/green, weighted by `red_weight` and `complement_weight`. A non-positive
  source or screen key makes the pixel fully foreground. This key is 0 on a
  pure screen and 1 on an opaque subject, and feeds Combined Matte directly.
- Normalise `alpha_bias` to unit Rec. 709 luminance and divide both the keyed
  source and the screen reference by it before the key. `despill_bias` is
  applied afterwards; when `use_alpha_bias_for_despill`, reuse the alpha bias.
  Screen Type `Pick` uses the Screen Colour parameter as the reference and
  ignores the C clip, as PIK does.
- `screen_subtraction` removes the residual screen colour; `clamp_alpha`
  clamps the matte; `clip_black` and `clip_white` snap low and high values.
- `inside` and `outside` masks use PIK coverage semantics: the inside mask
  fills holes in the key, the outside mask removes areas last, and an
  unconnected inside mask is absent while an unconnected outside mask is
  fully open. `source_alpha` either ignores source alpha or adds it to the
  inside mask.
- `screen_replace` and `inside_replace` choose None, source, hard colour or
  soft colour replacement, but apply only to the portion of the matte raised
  by the screen clip or inside mask. They must never wash an already opaque
  foreground towards the replace colour.
- `output` selects Source, SourceAlpha, CleanPlate, ScreenMatte, InsideMask,
  OutsideMask, CombinedMatte, Status, Intermediate, Premultiplied,
  Unpremultiplied or Composite, preserving current index order.

### SpeckColor behaviour

- Build a pseudo clean plate from the source: remove foreground pixels using a
  unity-weight screen key and the optional inside holdout, then blur the
  remaining screen colour across the emptied area.
- `size` controls sample neighbourhood, `darks`/`lights` the grading range,
  `erode` the holdout shrink, `patch_black` the black-point clamp, `filter`
  whether to blur the result, and `level` the output lift.
- Green screen output tends towards green; blue screen output tends towards
  blue. The result must be finite and stable for constant-colour images.

## 9. Tests

Write unit tests for:

1. Zero lens coefficients leave a gradient unchanged.
2. Lens UV output has `[0.5, 0.5]` at the centre and bottom-up V at top-left.
3. Lens distort/undistort round-trip within 1e-2 for non-degenerate coefficients.
4. `mix = 0` returns the original image for lens, STMap and edge detect.
5. STMap identity map preserves a gradient when U/V are centre coordinates.
6. EdgeDetect returns a grey matte with alpha 1.
7. Soften with amount 0 returns the original image.
8. Speck on a pure green frame produces a near-zero screen matte.
9. SpeckColor on a constant frame is finite and does not stall.

Existing Noda tests must continue to pass after each module is swapped.
