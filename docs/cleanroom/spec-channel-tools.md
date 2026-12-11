# Behaviour-only specification: channel and colour tools

## 1. Scope

This spec covers three native operations that must be rebuilt from behaviour
alone:

1. `Shuffle` — choose named channels from two images and write them to RGBA or
   to a named output layer.
2. `ColorSuppress` — remove primary/secondary tints and optionally extract a
   matte.
3. `Checkerboard` — generate a centred two-colour checker pattern.

The implementer must not read the previous module, any transcript, any version
snapshot or any external source. Work only from this specification.

## 2. Shuffle public API

```rust
pub fn channel_options(a_channels: &[String], b_channels: &[String]) -> Vec<String>;
pub fn gba_from_r(options: &[String], r_selector: &str) -> [String; 3];
pub fn render(
    a: &Image,
    b: &Image,
    selectors: &[String; 4],
    components: usize,
    unpremultiply: bool,
    output_layer: &str,
) -> Image;
```

`Image` is in `crate::engine`; it has `w`, `h`, `px: Vec<[f32; 4]>` and
`channels: BTreeMap<String, Vec<f32>>`. The map contains auxiliary float planes
with qualified names such as `beauty.R`.

### Selector syntax

Selectors are case-insensitive strings:

- `A.Color.R`, `A.Color.G`, `A.Color.B`, `A.Color.A`
- `B.Color.R`, `B.Color.G`, `B.Color.B`, `B.Color.A`
- `Zero`, `One`
- `A.<layer>.<component>` or `B.<layer>.<component>` for sidecar channels.

An unknown or empty selector resolves to zero. A sidecar alpha selector whose
channel is absent resolves to one, matching the alpha fallback used when
building RGBA selectors from an R selector. An empty RGBA selector is replaced
by its default: R from `A.Color.R`, G from `A.Color.G`, B from `A.Color.B`,
A from `A.Color.A`.

### `channel_options`

Return this exact order:

1. `A.Color.R`, `A.Color.G`, `A.Color.B`, `A.Color.A`, `Zero`, `One`
2. `B.Color.R`, `B.Color.G`, `B.Color.B`, `B.Color.A`
3. qualified sidecar names discovered in A, then in B.

Skip bare `R`, `G`, `B`, `A` sidecar names because the colour plane already
covers them. Deduplicate while preserving first-seen order.

### `gba_from_r`

Given a selector ending in `.r`, return the matching layer's `.g`, `.b` and
`.a` selectors. Missing green/blue fall back to `Zero`; missing alpha falls
back to `One`. A selector that does not end in `.r` returns
`[Zero, Zero, One]`.

### `render`

- Output size is A's size. B may be any size; sample B by pixel index when
  sizes match, otherwise use its value at the clamped index.
- Build four source streams from the selectors. Each stream is one of:
  constant 0, constant 1, one component of the RGBA pixels, or one sidecar
  channel.
- `components`: 0 = RGBA, 1 = RGB (alpha set to 1), 2 = Alpha only
  (RGB set to 0, alpha from the fourth stream).
- When `unpremultiply` is true, divide RGB by alpha when alpha is greater than
  `1e-4`; otherwise leave RGB unchanged.
- If `output_layer` is empty or equals `Color`, write the result to `px`.
  Otherwise write the four streams to `channels["<layer>.R"]`, `.G`, `.B`,
  `.A` and leave `px` copied from A.
- Preserve A's auxiliary channels when writing to `px`.

## 3. Checkerboard public API

```rust
pub fn checker(w: usize, h: usize, a: [f32; 4], b: [f32; 4], size: f32) -> Image;
```

- Cell size is `max(size, 1.0)`.
- The pattern is centred on the image: calculate cell coordinates from
  `(x - w/2) / cell_size` and `(y - h/2) / cell_size`, flooring each.
- If `(cell_x + cell_y)` is even use colour `a`; otherwise use colour `b`.
- Return an image of exactly `w * h` pixels in row-major order.
- Do not clamp or premultiply either colour.

## 4. Colour suppress public API

```rust
pub fn color_suppress(
    img: &Image,
    red: f32,
    green: f32,
    blue: f32,
    cyan: f32,
    magenta: f32,
    yellow: f32,
    output_mode: usize,
    preserve_luma: bool,
    luma_math: usize,
    unpremult: bool,
    mix_amt: f32,
) -> Image;
```

All six suppression amounts are clamped to `[0,1]`. `mix_amt` is clamped to
`[0,1]`.

### Luminance formulas

`luma_math` indices are the order of `crate::engine::LUMA_MATH_OPTIONS`:
Rec.709, Rec.2020, ACES AP0, ACES AP1, CCIR 601, Average, Max. Implement these
as standard weighted sums of linear RGB, in that order, with Average as
`(r+g+b)/3` and Max as `max(r,g,b)`. Unknown indices fall back to Rec.709.

### Per-pixel algorithm

1. If `unpremult` is true, convert the source pixel to straight RGB by dividing
   by alpha when alpha is greater than `1e-4`.
2. Store the original pixel luminance if `preserve_luma` is true.
3. Start from the working RGB values and a `removed` accumulator at 0.
4. Apply secondary removals only when the named colour is the darkest channel:
   - yellow when blue is less than green and red: reduce green and red by
     `min((g-b)*amount, (r-b)*amount)`.
   - magenta when green is less than blue and red: reduce blue and red by
     `min((b-g)*amount, (r-g)*amount)`.
   - cyan when red is less than green and blue: reduce green and blue by
     `min((g-r)*amount, (b-r)*amount)`.
   Add the absolute reduction to `removed`.
5. Apply primary removals only when the named colour is the brightest channel:
   - red: reduce red by `(r - max(g,b)) * amount`.
   - green: reduce green by `(g - max(b,r)) * amount`.
   - blue: reduce blue by `(b - max(g,r)) * amount`.
   Add the absolute reduction to `removed`.
6. If `preserve_luma`, shift all three RGB channels by
   `original_luma - luma(modified_rgb)`.
7. Output:
   - mode 0: modified RGB, original alpha.
   - mode 1: original RGB, `removed` as alpha.
   - mode 2: modified RGB, `removed` as alpha.
8. If `unpremult` is true, multiply output RGB by the original alpha.
9. Blend between the original pixel and the result using `mix_amt`.

## 5. Tests

Write unit tests for:

1. `channel_options` ordering and deduplication.
2. `gba_from_r` with a complete layer and with missing green/blue/alpha.
3. `render` moving `A.Color.R` into every RGBA component.
4. `render` writing a named sidecar output layer.
5. `checker` parity and cell size around the image centre.
6. `color_suppress` fully removing a saturated red at amount 1.
7. `color_suppress` alpha output representing removed colour.
8. `color_suppress` with `mix_amt = 0` returning the input unchanged.

Existing Noda tests must continue to pass after the module is swapped.
