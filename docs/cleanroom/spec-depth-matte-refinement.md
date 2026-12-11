# Behaviour-only specification: depth matte refinement

This specification describes observable behaviour for an in-house refinement
stage in the native Depth Map Generator. It is a provenance boundary.

## Source boundary

The only external references consulted were:

- the public DaVinci Resolve 20 Colorist Guide, “Isolating a Grade to a Depth
  Plane”, which describes an AI Depth Map as a scene analysis that produces a
  black-and-white matte: foreground light grey, mountains darker grey, sky
  almost black, with user controls for map levels and finesse;
- the user-supplied images `ImageOriginale.jpg`, `Z_Depth_Fusion.jpg` and
  `ZD_Noda.jpg`, used only as visual references for tonal layering.

No vendor source, binary, preset, project file, implementation description or
internal algorithm was read. The estimator and refinement maths below are
original work.

## Purpose

The procedural Depth Map Generator often produces a technically valid but
visually flat plane, because a few extreme texture pixels dominate min/max
normalization. The node must instead produce a readable matte with three
observable layers:

1. sky is near black;
2. distant ridges, haze and clouds are dark-to-mid grey;
3. foreground surfaces are light grey to white.

This is a relative matte for grading, masking and compositing, not a metric
depth measurement.

## Public interface

The node exposes these additions:

```text
method          : Shading | Focus | Motion | Landscape   default Landscape
adjust_levels   : off | on                               default off
near_limit      : 0.0 … 0.95                             default 0.20
gamma           : 0.10 … 2.00                            default 1.00
postprocessing  : off | on                               default off
edge_blur       : 0.0 … 16.0 px                          default 0.75
contract_expand : -1.0 … 1.0                             default 0.00
```

`Landscape` is appended after the existing methods so saved indices
`0..=2` keep their historical meanings. New nodes default to `Landscape`.
Legacy projects created before the new method existed and lacking a stored
`method` parameter keep `Shading`.

`adjust_levels` enables `near_limit` and `gamma`. `postprocessing` enables
`edge_blur` and `contract_expand`. Disabled groups apply no operation.

## Normalization

The existing `normalize = true` path must use robust low/high percentiles
instead of absolute min/max. The recommended window is 2%–98% of the finite
plane. Values outside the window clamp to 0 and 1. This prevents isolated sun,
cloud-edge or ridge pixels from flattening the whole matte.

`normalize = false` keeps the existing `v / (1 + v)` compression. `invert`
continues to reverse the final plane after all refinement steps.

## Landscape estimator

The estimator returns one 0..1 scalar plane at source resolution and must be
deterministic, CPU-only and independent of files, networks, models, runtimes
and environment variables. Raw values use the existing polarity: higher values
are farther away, so the default `invert = true` produces the expected dark sky
and bright foreground.

The plane is formed from four cues:

1. **Upper-region prior.** The upper part of a landscape is more likely to be
   sky than the lower part. The prior must be soft and must not override strong
   foreground evidence.
2. **Broad brightness.** Smooth luminance identifies bright sky and haze. The
   cue uses a broad blurred field, not individual pixels.
3. **Low local contrast.** Sky and distant haze have less high-frequency
   detail than foreground rock or foliage. Local contrast is measured against
   a broad smoothed copy.
4. **Ground/nearness prior.** In non-sky regions, lower image positions and
   higher local contrast read as nearer.

Sky evidence must beat the ground prior where the upper region is bright and
low-contrast. A strong ridge silhouette must survive smoothing. The output
must be bounded and non-finite intermediates must become zero.

The estimator may use one or two scratch planes and a bounded blur radius. It
must not allocate more than a small fixed multiple of the source plane.

## Refinement behaviour

After the shared invert/clamp step:

- **Near Limit** performs a black-point adjustment. Decreasing it brightens
  foreground and mid-grey areas; increasing it removes more low-level haze.
  At the default `0.20`, it is a mild adjustment.
- **Gamma** performs a power-curve adjustment. Values below 1 brighten the
  middle of the matte; values above 1 darken it. At `1.00`, it is identity.
- **Edge Blur** softens plane boundaries without changing overall polarity.
  Zero is identity.
- **Contract / Expand** shifts the matte threshold. Negative values contract
  bright regions and reduce halos. Positive values expand bright regions.
  Zero is identity.

Refinement must preserve the output contract: one 0..1 plane, no NaN or
infinite values, unchanged alpha and unchanged sidecar handling. It must apply
to every provider, so ONNX and procedural results can be finished the same way.

## Cache identity

The depth cache key must include every control that changes the estimate or
the final plane, including method, provider, detail, model key, adjust_levels,
near_limit, gamma, postprocessing, edge_blur and contract_expand. Switching any
control must not reuse a stale plane.

## Required observable tests

1. A new DepthMap node renders a non-constant plane with no model or runtime.
2. On a bright upper sky, a mid-grey distant ridge and a dark lower foreground,
   the final matte orders sky < ridge < foreground.
3. Robust normalization keeps a flat field flat even when one pixel is extreme.
4. Lowering Near Limit brightens a mid-grey foreground pixel.
5. Gamma below 1 raises mid-grey more than near-black.
6. Edge Blur reduces an isolated one-pixel step but preserves a broad plane.
7. Negative Contract / Expand shrinks a bright region; positive grows it.
8. Changing any refinement control bypasses the cached plane.
9. Existing methods and project indices `0..=2` keep their prior meanings.
