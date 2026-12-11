# Behaviour-only specification: automatic 2D track seeding and relevance scoring

## 1. Purpose

Define a deterministic autotrack workflow for Noda's native `Tracking2D`
node. The user chooses how many trackers to create; Noda seeds them from image
features, tracks each seed forward and backward, evaluates the quality of each
track independently, exposes that quality in the tracker UI, and passes it to
the 3D camera solver as a track weight.

This is a clean-room, behaviour-only specification. It describes observable
workflow and measurable outcomes only. No source code, file format, parameter
name or implementation detail from Nuke, Voodoo, PFTrack or any other product
is copied. The reference tools are used only as examples of the expected
artist-facing behaviour: automatic feature seeding, bidirectional tracking,
per-track quality display and rejection of unreliable tracks.

## 2. User-visible workflow

1. The user connects an image or sequence to a `Tracking2D` node.
2. The user sets **Auto Tracks** to the desired number of generated trackers.
3. The user presses **Auto Track**.
4. Noda samples the source at the current frame and detects at most that many
   distinctive, spatially separated feature candidates.
5. Noda replaces the tracker point list with those candidates and analyses the
   shot in both directions from the current frame.
6. Each generated track receives a relevance score in `[0, 1]`. The score is
   shown in the tracker list and in the per-track readout.
7. A Camera Tracker 3D downstream of that node uses the relevance as a weight
   for the corresponding 2D observation. Existing hand-placed tracks stay at
   neutral weight until they are analysed.

The number of generated trackers is a ceiling, not a promise. A flat, empty or
transparent frame legitimately yields fewer candidates.

## 3. Feature detection

Detection runs on the same analysis frame used by manual tracking, so pattern
and search sizes keep their pixel meaning. It is deterministic and depends
only on the rendered source image and the options below.

- Convert RGB to luminance using the same perceptual weights as the viewer.
- Compute horizontal and vertical gradients with central differences on the
  clamped image.
- Accumulate the 2x2 structure tensor over a square window whose radius is the
  larger of the configured pattern radii, capped at 16 pixels.
- Use the Shi-Tomasi response `min(lambda1, lambda2)`. This favours corners and
  textured intersections while suppressing flat areas and single edges.
- Reject samples whose distance to the frame border is smaller than the
  pattern radius, and samples whose alpha is below `1e-3`.
- Apply non-maximum suppression in a descending-response pass. A candidate is
  accepted when no already accepted candidate lies within the configured
  minimum separation.
- Convert accepted pixel positions back to normalised track coordinates with
  `clamp_track_position`.
- Return at most the requested count, ordered by descending response. Ties are
  broken by row, then column, so a given frame always yields the same set.

The detector is exposed as a pure function over `Image`, making it testable
without a graph or UI.

## 4. Bidirectional analysis and relevance

For every track `i`, the analysis records:

- `score_sum` and `score_count` from accepted `Match` samples;
- `held_frames`, `stop_frames` and `total_frames`;
- the reference position at the seed frame;
- the position reached at each end of the shot;
- a round-trip error when both directions are available.

Match scores are normalised to `[0, 1]`. Correlation metrics that can return a
negative value contribute zero for that sample. Held and stopped samples do
not contribute to `score_sum`, because their reported position is an
extrapolation rather than a measurement.

Round-trip validation re-seeds a matcher from each endpoint and tracks back to
the reference frame. The error is the pixel distance between the returned
position and the original seed. The worse of the two directions is included in
the score so one bad direction cannot be hidden by the other:

```text
agreement = valid_ratio * clamp(1 - (mean_error + 0.5 * max_error) / tolerance, 0, 1)
```

`tolerance` is the larger of four analysis pixels and half the smaller search
radius. When only one direction is analysed, agreement is neutral (`1.0`) and
the stored score is marked as one-sided by keeping the neutral value. It is
still multiplied by `valid_ratio`, so a fully held track cannot earn credit
from a round trip it never measured.

The final relevance is:

```text
match_quality = clamp(score_sum / max(score_count, 1), 0, 1)
valid_ratio   = (total_frames - held_frames - stop_frames) / max(total_frames, 1)
penalty       = 1 - clamp(held_frames / max(total_frames, 1), 0, 1)

relevance = clamp(
    0.45 * match_quality
  + 0.20 * valid_ratio
  + 0.20 * agreement
  + 0.15 * penalty
  - 0.30 * clamp(stop_frames / max(total_frames, 1), 0, 1),
  0, 1)
```

A perfect bidirectional track scores `1.0`. A track that is held on every
frame scores `0.0`. A stopped track is penalised even when its earlier matches
were strong.

The score is recomputed from the current analysis each time **Auto Track** or
**Both** runs. Manual point edits keep the last stored score until a new
analysis replaces it.

## 5. Data storage and compatibility

`MaskPoint` gains an optional `track_confidence: f32` field:

- new and deserialised points default to `1.0`, the neutral value;
- masks, roto splines and legacy projects are therefore unchanged in meaning;
- only tracker analysis writes values below `1.0`;
- the field is interpolated by `MaskPoint::lerp`, so a keyed track has a score
  at every sampled frame;
- it is deliberately not exposed as an extra curve-editor component, so the
  existing X/Y/Feather channel indices and project scripts remain stable.

`TrackObservation` gains a `weight: f32` field with a default of `1.0`. The
2D→3D adapter samples `track_confidence` from each keyed point and clamps it to
`[0, 1]`. Existing observations created with the four-argument constructor
remain neutral.

## 6. 3D solver weighting

Weights are used where the solver already supports weighted Kabsch fits:

- bootstrap frame correspondences for the second camera;
- camera-pass refinement against the current 3D cloud;
- robust pose scoring and inlier refinement.

Triangulation stays unweighted: the current ray-intersection routine has no
noise model, and inventing one here would be a larger mathematical change. A
low-confidence track therefore has less influence on the camera pose while
still being allowed to contribute a 3D point.

The existing RANSAC threshold, inlier count and RMS report are unchanged.
Default weights of `1.0` reproduce current behaviour exactly.

## 7. UI exposure

The `Tracking2D` inspector gains:

- an integer **Auto Tracks** control, range `1..=64`, default `20`;
- a float **Auto Separation** control in pixels, range `3..=512`, default `24`;
- an **Auto Track** button next to the existing directional buttons.

The tracker list hover text and selected-track readout append the stored
relevance as `confidence 0.00..1.00`. No separate score animation channel is
created.

## 8. Regression tests

The implementation must cover:

1. a textured image yields the requested number of separated candidates;
2. a flat image yields no candidates;
3. candidate order is deterministic for identical input;
4. a stable translated patch scores high after a bidirectional analysis;
5. a held or stopped track scores low;
6. legacy `MaskPoint` JSON loads with neutral confidence;
7. confidence survives key interpolation and project serialization;
8. the adapter maps confidence to observation weight;
9. weighted observations change the solver only when confidence is not neutral;
10. existing unweighted solver tests still pass unchanged.
