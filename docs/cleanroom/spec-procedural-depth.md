# Behaviour-only specification: procedural depth provider

This specification describes observable behaviour for an in-house,
model-free depth estimator inside the native Depth Map Generator node. It is a
provenance boundary: the implementation must be written from this description
only, without reading reference source, vendor nodes, transcripts or snapshots.

## Purpose

The Depth Map Generator must produce a usable relative-depth plate without a
user-supplied model or runtime. The model-based ONNX path remains available as
an optional provider for compatibility, but new nodes must work immediately
after creation.

## Public interface

The node exposes:

```text
provider : Procedural | ONNX                       default Procedural
method   : Shading | Focus | Motion                default Shading
detail   : 0.0 … 1.0                               default 0.5
```

`provider` selects the estimator. `method` selects the procedural cue.
`detail` controls the spatial scale of the cue: low values use broader
smoothing, high values preserve finer variation. Existing depth presentation
controls (`invert`, `normalize`, `smooth`, `output`, `write_z`, `mix`) behave
identically for every provider.

Projects saved before this provider existed that contain a non-empty ONNX
model or runtime path must load with `provider = ONNX`, so their rendered result
does not change. New nodes default to `provider = Procedural`.

## Output contract

Every provider returns one 0..1 scalar plane at the source image resolution.
The plane is written to the `Z` sidecar when `write_z` is enabled, and is shown
as grey, false colour or passthrough according to `output`. Missing or
transparent pixels resolve to zero. Non-finite intermediate values must never
reach the output.

The existing normalization rules apply:

- `normalize = true` maps the frame minimum to 0 and maximum to 1;
- `normalize = false` compresses positive values with `v / (1 + v)`;
- `invert = true` reverses the result after scaling;
- `smooth` applies the shared edge-safe box blur after scaling.

## Procedural cues

### Shading

Estimate broad luminance from the source, assuming a light from the upper-left.
A surface that faces the light receives a higher score. Local high-frequency
contrast is added as a smaller near-detail cue. Large flat areas produce a
smooth, low-contrast field rather than random noise.

### Focus

Estimate local high-pass energy by comparing the source luminance with a
broader smoothed copy. Sharper regions receive a higher score than softer
regions. The cue scale follows `detail`. A deliberately blurred area must score
below an equally lit sharp area.

### Motion

When a neighbouring frame is available, estimate local block displacement by
matching small patches against that frame. Larger displacement receives a
higher score, which approximates motion parallax for footage with camera
translation. Scores from block positions are interpolated to full resolution.
When no neighbour exists, or the image is too small for patch matching, the
estimator falls back to the Shading cue rather than failing.

## Determinism and performance

- The same image, neighbour set, parameter values and frame must always return
  the same plane.
- No file, network, model, environment variable or native runtime is consulted
  by procedural providers.
- Work is bounded by image area and a small fixed search radius; pathological
  inputs must not allocate beyond the source plane and one or two scratch
  planes.
- The existing frame cache may store finished procedural planes. Cache keys
  must include provider, method and detail so switching modes cannot reuse a
  stale result.

## Failure behaviour

Procedural estimation must not report a setup error. If the source is empty,
the output plane is empty. If a provider produces no usable variation, the
normalized result is a mid-grey plane.

The ONNX provider keeps its existing setup messages and still reports a missing
model or runtime through the status log, without crashing.

## Required observable tests

1. A new DepthMap node renders a non-constant depth plane with no model or
   runtime configured.
2. Shading responds to a synthetic upper-left-lit slope and does not depend on
   absolute brightness alone.
3. Focus scores a sharp region above a blurred region of equal mean luminance.
4. Motion returns a non-constant plane when a shifted neighbour is supplied and
   falls back cleanly when no neighbour is available.
5. Switching provider, method or detail cannot reuse a cached plane from the
   previous setting.
6. A legacy project with a saved model path loads with `provider = ONNX`.
7. `write_z`, `output` and `mix` behave the same for procedural and ONNX
   providers.
