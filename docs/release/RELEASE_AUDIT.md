# Noda full release audit

Audit date: 2026-12-01  
Updated: 2026-12-04 — Spotlight added; full Cargo rerun pending sandbox approval  
Source baseline: `Developpement/versions/2026-12-01-1415-post-bezier-overshoot/`  
Scope: Q1 2D compositor core, native tools, project format, assets, licences,
dependencies, build outputs and publication hygiene.

This is an engineering audit, not legal advice. It records what was checked,
what passed, and what still requires a maintainer decision or signature.

## Verdict

**Conditional pass.** The tree is technically releasable: the clean-room
programme is complete, the full regression suite passes, the release binary
builds and self-tests, representative project renders are clean, and no
third-party code, model, runtime or plugin is bundled.

Publication is **not yet final** because three maintainer actions remain:

1. Obtain a software-IP legal review if the maintainer wants that step before
   public distribution.
2. Stage and commit the intended source/doc/asset tree; the working tree still
   contains 32 modified and 92 untracked intended publication files.
3. Record the Q1 sign-off names and dates in `evidence/q1/data_loss_register.md`.

The licence choice was resolved on 2026-12-02: Noda's own code is MIT, with
Apache-2.0 notices retained for third-party components and user-supplied models.
None of these are code defects. They are release-control actions.

## 1. Licence and provenance

| Check | Result | Evidence |
|---|---|---|
| `Cargo.toml` declares a permissive licence | Pass | `license = "MIT"` after the 2026-12-02 decision |
| MIT text present | Pass | `LICENSE-MIT`, `Copyright (c) 2026 Noda contributors` |
| Apache-2.0 text present | Pass | `LICENSE-APACHE` |
| NOTICE explains MIT and third-party Apache-2.0 classes | Pass | `NOTICE` lines 1–12 |
| README licence statement matches Cargo/NOTICE | Pass | README “Licensing and sponsorship” section |
| Clean-room protocol exists | Pass | `docs/cleanroom/README.md` |
| Behaviour-only specs present | Pass | four specs listed below |
| Affected native operators marked `CLEAN` | Pass | `docs/cleanroom/PROVENANCE.md` module table |
| Remaining tables/UI marked `REVIEWED` | Pass | same module table |
| No `TAINTED`, `SPECIFIED` or `REBUILT` row left unresolved | Pass | module table contains only `CLEAN` / `REVIEWED` statuses |
| No tainted/reference source, vendor implementation or copied snapshot bundled | Pass | repository tree contains only project Rust sources, assets, docs and fixtures |
| Natron/EffectCraft/filmr references in comments | Accepted | behaviour/compatibility vocabulary only; no copied source; documented in `NOTICE` and provenance |

Behaviour-only spec hashes from the provenance record:

```text
spec-tracker.md             69098d32b005ff10c8d8cf4b9984884d08ea5d3b4d0f58d6797287e9049aa669
spec-channel-tools.md       4f6926f7604a7525e51b71168243484d4cf358024553eeb5431111d8e606cda9
spec-warp-keying.md         8a6fa42d1da7b2063da573a8356fb09b0c5b1aab95d96b7940ae8979dbe37ef5
spec-film-grain-degrain.md  88c05e33fd9e0ca92449504e5739066a60446868e0cd4263226a15a46402730c
```

## 2. Dependencies and third-party notices

Resolved dependency graph from `cargo metadata`: **376 packages**.

The only licenses containing a copyleft term are two `r-efi` versions:

```text
r-efi 5.3.0  MIT OR Apache-2.0 OR LGPL-2.1-or-later
r-efi 6.0.0  MIT OR Apache-2.0 OR LGPL-2.1-or-later
```

Noda uses the MIT/Apache option; this is already stated in `NOTICE`. No
GPL/AGPL-only crate is present in the resolved graph. Other resolved licenses
are permissive (MIT, Apache-2.0, BSD, ISC, Zlib, Unicode-3.0, OFL/UFL font
licences and Unlicense variants).

| Check | Result | Evidence |
|---|---|---|
| NOTICE covers crate licence classes | Pass | `NOTICE` “Third-party software” |
| Font notices retained | Pass | `assets/Eurofurence-License.txt`; epaint default font notices remain in the dependency distribution |
| Srip icon credit retained | Pass | README line 3 and About dialog in `src/app.rs` |
| Noda icon is project-owned | Pass | `assets/noda.ico`, `assets/noda.png`, `assets/noda.rc` |
| Tool PNG artwork is user-supplied project artwork | Pass | 75 mapped, decodable tiles; shelf regression tests |
| `assets/filmlook-warm.cube` is project-owned | Pass | header `Slate Film Look sample: warm print-style LUT`; README describes it as a supplied 9³ sample |
| No bundled OFX plugins | Pass | no `.ofx`/plugin binaries in the tree; plugins are discovered at runtime |
| No bundled ONNX model or runtime | Pass | no `.onnx`, `.dll`, `.so` or `.dylib` in the publication tree |
| OpenFX plugin licence policy stated | Pass | `NOTICE` “OpenFX plugins are discovered at runtime…” |
| Sponsorship does not grant extra rights | Pass | `NOTICE` “Sponsorship” |

## 3. Publication hygiene

`.gitignore` was tightened during this audit. It now excludes:

```text
/target/
/Developpement/target-verify/
*.exe
/Developpement/LUTS/
/Developpement/output/
/Developpement/render/
/Developpement/generated-images/
/Developpement/versions/
/.workbuddy-ai/
```

`git check-ignore` confirms all of those paths are ignored. The previously
ignored `Developpement/LUTS/` collection contains 13 third-party `.cube` files with mixed
and in some cases restricted terms; it is not part of the distribution.

The working tree still has:

```text
32 modified intended files
92 untracked intended publication files
```

These are source, assets, docs, fixtures, workflows and project files that
must be staged and committed before a public release. No commit was made
during this audit. Build artifacts, version snapshots and local scratch are no
longer part of that set.

## 4. Build and runtime validation

All commands were run from `C:\Users\MU\Documents\Strata\Workspace\shaker`
on the audited source tree.

| Check | Result |
|---|---|
| `cargo check --all-targets` | Pass |
| `cargo test --all-targets` | Pass — 554 library + 2 binary tests, 0 failures |
| `cargo bench --bench interaction` (debug) | `status: pass`, `graph_eval_p95_ms=88.68`, `full_frame_render_ms=92.00` |
| `cargo bench --bench interaction` (release) | `status: pass`, `graph_eval_p95_ms=87.88`, `full_frame_render_ms=93.84` |
| `cargo bench --bench interaction` (final release rerun) | `status: pass`, `graph_eval_p95_ms=88.42`, `full_frame_render_ms=85.58` |
| Shared benchmark constraints | `viewer_latency_p95_ms=0.00`, `cache_reuse_p95_ms=0.00`, `memory_peak_bytes=58982400` |
| `cargo build --release` | Pass |
| `--selftest` | Pass; wrote the expected demo `selftest.png` |
| Headless project renders | Four renders passed, all `logs=None` |

Two non-fatal incremental-lock warnings appeared during `cargo check`/`test`
because the previously built app holds a lock file. Exit codes were 0 and the
suite result was clean; a fresh machine will not see this.

Headless 0.25-scale renders:

```text
FilmLook.slt                    node 3, frame 0 → [0.30570653, 0.50734574, 0.7565317, 1.0], 95 ms
Comps/Relight2DDemo.noda        node 3, frame 0 → [0.5009441, 0.5009441, 0.5009441, 1.0], 2 ms
Comps/NormalMapDemo.noda        node 3, frame 0 → [0.4969237, 0.5, 0.9999905, 1.0], 2 ms
Developpement/Comps/FileInProb.noda           node 1, frame 0 → [0.982666, 0.50720215, 0.21594238, 1.0], 190 ms
```

### Release binary

The audited release artifact is `target/release/noda.exe`:

```text
SHA-256 1039bc0bbdbb2de70afbcd62a4c2f6f212039a090e73d6721c04e8830595431f
```

`slate.exe`, `shark.exe`, `shark_shake.exe` and `slate_shake.exe` were
synchronised in both `target/release/` and `Developpement/target-verify/release/`.

Note: a rebuild with no source change produced a different PE hash
(`9db05e727b146eb061fc21c7889411af2d1a200f478444661576a024ba1f0102` before
this audit's rebuild). The PE timestamp/resource step is not bit-reproducible;
publish the artifact whose hash is recorded above and use that hash as the
release identity.

## 5. Data-loss and documentation audit

| Check | Result | Evidence |
|---|---|---|
| Q1 open data-loss paths | Pass | `evidence/q1/data_loss_register.md` “Open paths: None known” |
| DL-01…DL-04 closed with regression tests | Pass | Q1 register table; tests pass in the full suite |
| Atomic save and corruption recovery | Pass | `Project::save`, `Project::load_recovered`, regression tests |
| Legacy project extensions remain readable | Pass | `.noda`, `.slt`, `.slate`, `.shk`, `.cfp`, `.json` covered by project tests |
| `PROJECT_VERSION` | Pass | 19; forward versions rejected, older versions migrated |
| CI Q1 workflow exists | Pass | `.github/workflows/q1-gate.yml` |
| CI fixture paths exist | Pass | `tests/fixtures/corrupt/*.shk` all present |
| README feature claims spot-checked | Pass | Channels Manager, both map generators, Relight2D, Degrain, Bezier overshoot, FilmLook, FileIn all documented |
| About attribution | Pass | Srip credit present in README and About dialog |
| Formal Q1 sign-off | Pending | sign-off table still shows `_pending_` owner, date and decision |

## 6. Remaining maintainer decisions

- **Licence form — resolved.** The maintainer chose MIT on 2026-12-02.
  `Cargo.toml`, README and NOTICE declare MIT for Noda's own code;
  `LICENSE-APACHE` is retained only for third-party Apache-2.0 components and
  user-supplied models.
- **Legal review.** Optional software-IP review before public distribution.
- **Git publication.** Stage and commit the 32 modified and 92 untracked
  intended files; do not publish from the current partially tracked tree.
- **Q1 sign-off.** Fill the owner, date and decision row.
- **DepthMap runtime.** Real inference still needs an artist-supplied ONNX
  model and ONNX Runtime shared library. This is documented, not a blocker.
- **Group node.** A Nuke-style in-project `Group` node remains a future design
  item and is not promised in this release.

## Audit conclusion

The code, licences, provenance, dependencies, assets and validation evidence
are consistent with a permissively licensed Q1 compositor release. The release
can proceed once the four publication-control items in the Verdict section are
completed. No further engineering defect was found in this audit pass.

## Addendum — procedural depth provider (2026-12-01)

After the audit, the maintainer said the ONNX dependency was annoying and
preferred an in-house solution, then selected **Procedural first**. This
addendum records the post-audit source change. The original report above
remains the baseline audit; the verdict and the four maintainer publication
actions are unchanged.

| Check | Result | Evidence |
|---|---|---|
| Fifth behaviour-only spec exists and is model-free | Pass | `docs/cleanroom/spec-procedural-depth.md`, SHA-256 `21ad83ecaf2381ea4213fd287503dcc6219704765c9a43cb786a1c70f6cc369e` |
| Procedural estimator is in-house and clean-room | Pass | `src/engine/procedural_depth.rs`, SHA-256 `8ebfc3ae4ea04e3e24506baa4aacbf60dea7082520bf6ad8cf757ce9e3cbaad3`; marked `CLEAN` in `docs/cleanroom/PROVENANCE.md` |
| New nodes work without ONNX model or runtime | Pass | `Provider=Procedural` default; `Comps/ProceduralDepthDemo.noda` headless render returned `logs=None` |
| Legacy ONNX projects do not silently change provider | Pass | `provider_for()` and project migration load non-empty model/runtime paths as `Provider=ONNX`; regression test passes |
| Cache invalidation covers the new controls | Pass | cache key includes provider, method, detail bits and model key; regression test passes |
| No new dependency, model, runtime or bundled binary | Pass | only existing `ort` dynamic-loading dependency remains for the optional provider; no `.onnx` or runtime binary added |
| Full validation after the change | Pass | `cargo check --all-targets`; 561 library + 2 binary tests, 0 failures; benchmark `status: pass`; release build; `--selftest`; five headless renders with `logs=None` |

Benchmark values after the change:

```text
test profile:    graph_eval_p95_ms=82.48  full_frame_render_ms=77.99
release profile: graph_eval_p95_ms=79.72  full_frame_render_ms=76.53
viewer_latency_p95_ms=0.00
cache_reuse_p95_ms=0.00
memory_peak_bytes=58982400
```

The post-audit release artifact is `target/release/noda.exe`:

```text
SHA-256 54ccfac59c7e61d7ce9cc5ada7ade3432e6642561da5b893708c7a117586922d
```

`slate.exe`, `shark.exe`, `shark_shake.exe` and `slate_shake.exe` were
synchronised in both `target/release/` and `Developpement/target-verify/release/`. As noted in
section 4, PE timestamps are not bit-reproducible; this hash identifies the
post-audit artifact that was validated. The earlier hash
`1039bc0bbdbb2de70afbcd62a4c2f6f212039a090e73d6721c04e8830595431f` identifies
the artifact audited before the procedural provider was added.

Publication still needs the same maintainer actions: optional legal review,
git staging/commit of the intended tree, and Q1 sign-off. The licence choice
was resolved to MIT on 2026-12-02.
Real ONNX inference is now optional rather than required for DepthMap.

## Addendum — depth matte refinement (2026-12-01)

The maintainer then supplied the original landscape plate, a Fusion depth
matte and the earlier Noda matte, and asked to improve the in-house tool. The
request was to look at how Fusion behaves and get inspired, not to copy it.
Only the public DaVinci Resolve 20 Colorist Guide description of AI Depth Map
and the supplied images were consulted. No vendor source, binary, preset,
project file or implementation description was read. A sixth behaviour-only
spec governs the change.

| Check | Result | Evidence |
|---|---|---|
| Sixth behaviour-only spec exists and records the source boundary | Pass | `docs/cleanroom/spec-depth-matte-refinement.md`, SHA-256 `50253d1299ad2844b05e4677b728fae111407fdab7d2d84bbeee739c58e4405b`; marked `CLEAN` in `docs/cleanroom/PROVENANCE.md` |
| New landscape matte is in-house and model-free | Pass | `src/engine/procedural_depth.rs` SHA-256 `91519d91d51fcc5802e40ed35caefacdd7bf5e6b211827bfc89cf0f40eb9f151`; `Landscape` is method index 3 and new-node default |
| Legacy method indices and project files remain compatible | Pass | indices 0–2 unchanged; projects without a stored method keep `Shading`; regressions pass |
| Matte controls apply after normalization and affect both providers | Pass | `DepthFinish` in `src/engine/depth_map.rs` SHA-256 `c65f28880c8046bc679166de53cf95084b576618e16f7b2c8258cf5ab1178388`; robust 2%–98% range; ONNX and procedural paths both call `postprocess_with_finish()` |
| Cache identity covers every new control | Pass | `DepthKey` includes method, finish booleans and bit-preserved float values; cache-bypass regression passes |
| Inspector exposes only active controls and the controls remain keyable | Pass | grouped hiding for Matte and Finesse; node-definition regression asserts all new params are animatable |
| Visual comparison against the supplied Fusion matte | Pass with note | gentle levels give black sky, mid-grey ridges and bright foreground; strong contraction removes ridge detail and is documented as an artist control, not a default |
| Full validation after the change | Pass | `cargo check --all-targets`; 567 library + 2 binary tests, 0 failures; benchmark `status: pass`; release build; `--selftest`; eight headless renders with `logs=None` |

Benchmark values after this change:

```text
test profile:    graph_eval_p95_ms=92.25  full_frame_render_ms=85.49
release profile: graph_eval_p95_ms=89.31  full_frame_render_ms=90.79
viewer_latency_p95_ms=0.00
cache_reuse_p95_ms=0.00
memory_peak_bytes=58982400
```

The release artifact for this addendum is `target/release/noda.exe`:

```text
SHA-256 097731c3f98ad7e238913ccd4ec6e02eacd6e716465d39f452e6f0682fc48fba
```

`slate.exe`, `shark.exe`, `shark_shake.exe` and `slate_shake.exe` were
synchronised in both `target/release/` and `Developpement/target-verify/release/`. As before,
PE timestamps are not bit-reproducible; this hash identifies the artifact that
was validated after the refinement change.

Publication still needs the same maintainer actions: optional legal review,
git staging/commit of the intended tree, and Q1 sign-off. The licence choice
was resolved to MIT on 2026-12-02.
No new dependency, model, runtime or third-party asset was added.

## Addendum — learned Depth Anything V2 Small recommendation (2026-12-01)

The maintainer then said the procedural direction still did not perform well
enough, asked which technologies exist for generating depth from a picture, and
approved the next step. A clean-room bake-off compared publicly available
learned models, the existing procedural estimator and the earlier matte
refinement against the supplied Fusion matte. Only public model cards, published
tensor contracts and the supplied images were used; no vendor source, binary,
preset, project file or implementation description was read.

All candidates were normalised to the same 2%–98% percentile range before
comparison. The result ordering is:

| Candidate | Pearson correlation | Mean absolute error |
|---|---:|---:|
| Depth Anything V2 Small | 0.9885 | 10.08 |
| MiDaS Hybrid | 0.9298 | 31.32 |
| DA3 Small ONNX | 0.9173 | 45.28 |
| MiDaS Tiny | 0.8719 | 32.21 |
| Noda procedural Landscape | 0.8310 | 86.32 |
| Noda gentle matte refinement | 0.8205 | 74.42 |

DA2 Small was visually closest to the Fusion reference: sky, ridge and
foreground layering matched, with much weaker halos. Procedural Landscape
remains useful as a deterministic artistic fallback, but it is no longer
presented as the primary estimator for photographic depth.

The code change is deliberately narrow. The existing ONNX provider now prefers
Apache-2.0 DA2 Small export names, searches nested `Depth-Anything-V2-Small/`
folders, sorts ambiguous ONNX discoveries so DA2 Small wins, and reports the
licence in setup hints and inspector text. New nodes still store
`Provider=Procedural`, so the generator stays usable with no model or runtime;
the `provider_for()` fallback only auto-selects ONNX for imported nodes that
omit the parameter and either carry model/runtime text or have discoverable
DA2 files. The artist opts in explicitly for photographic depth.

| Check | Result | Evidence |
|---|---|---|
| Learned-provider discovery and hints | Pass | `src/engine/depth_map.rs` SHA-256 `8561d0bc0b712c256b6c9b65ff5146cf0ce3aca12757bdc3766d047bc3fe56f8`; `recommended_depth_anything_v2_small_names_are_recognised` passes |
| Explicit procedural default retained | Pass | `src/model/node.rs` SHA-256 `8b8ebe143eaa868d1c01cc6310d2e0f65b19b7e6fb7fb134a8952a9d38bb5fa0`; catalog test now asserts the stored default is `DEPTH_PROVIDER_PROCEDURAL` |
| Inspector wording matches the recommendation | Pass | `src/ui/params.rs` SHA-256 `9b4c59375985cdc7ab3109c81031e641385d908898ae7fd95779351a2d920ea4` |
| Documentation and licence notices updated | Pass | README SHA-256 `d9623ee2dae93060cc285291270adb63ec5e08aa92c7faac085ebe7146142c78`; NOTICE SHA-256 `3b5d1559ded42f27c42d2a48d1de4809b6ad149a2efb9a43463d6387372ceae6`; `docs/cleanroom/README.md` SHA-256 `6303de0bb62713e80d54fc8ae2a46640640525131dfde48f9f4cb736d2f2af3d` |
| Bake-off evidence recorded | Pass | `target/depth-bakeoff/bakeoff_summary.json` SHA-256 `27cacf52612d33a5fa797ae134d7e9cb3b4889be97e59f49dbcdb6c9588e4875`; scratch artifacts stay under gitignored `target/` |
| No new dependency, model, runtime or bundled binary | Pass | only the existing `ort` dynamic-loading dependency is used; no `.onnx`, runtime shared library or model checkpoint added to the publication tree |
| Full validation after the change | Pass | `cargo check --all-targets`; 568 library + 2 binary tests, 0 failures; benchmark pass in both profiles; release build; `--selftest`; five headless renders with `logs=None` |

Benchmark values after this change:

```text
test profile:    graph_eval_p95_ms=90.76  full_frame_render_ms=85.66
release profile: graph_eval_p95_ms=90.40  full_frame_render_ms=84.27
viewer_latency_p95_ms=0.00
cache_reuse_p95_ms=0.00
memory_peak_bytes=58982400
```

Headless 0.25-scale renders returned `logs=None`: `ProceduralDepthDemo.noda`
node 3 centre `[0.50578994, 0.50578994, 0.50578994, 1.0]` (2 ms), `FilmLook.slt`
node 3 centre `[0.30570653, 0.50734574, 0.7565317, 1.0]` (96 ms),
`Relight2DDemo.noda` node 3 centre `[0.5009441, 0.5009441, 0.5009441, 1.0]`
(2 ms), `NormalMapDemo.noda` node 3 centre
`[0.4969237, 0.5, 0.9999905, 1.0]` (2 ms), and `FileInProb.noda` node 1 centre
`[0.982666, 0.50720215, 0.21594238, 1.0]` (191 ms).

The release artifact for this addendum is `target/release/noda.exe`:

```text
SHA-256 44c8e321d2777873fa366cf22dcdfb37cb1091c6a678a6f37d991a464bfd0308
```

`slate.exe`, `shark.exe`, `shark_shake.exe` and `slate_shake.exe` were
synchronised in both `target/release/` and `Developpement/target-verify/release/`. As before,
PE timestamps are not bit-reproducible; this hash identifies the artifact that
was validated after the learned-provider change.

One validation limitation remains unchanged: a full DA2 Small inference pass
through Noda's ONNX engine requires the artist-supplied `.onnx` file and ONNX
Runtime shared library. No such files are bundled, so that end-to-end path was
not exercised here. The model output itself was validated in the bake-off, and
Noda's pure preprocessing, postprocessing, sizing, caching and discovery helpers
are covered by the full Rust suite. A missing model or runtime continues to be
reported through the status log rather than crashing.

Publication still needs the same maintainer actions: optional legal review,
git staging/commit of the intended tree, and Q1 sign-off. The licence choice
was resolved to MIT on 2026-12-02.

### Addendum: on-demand DepthMap installer for non-admin deployments

`tools/Install-DepthMap.cmd` was added after the learned-provider addendum. It
is an opt-in Windows helper for deployments where the user cannot write to
`Program Files` and must install the DepthMap dependencies without elevation.
It downloads the Apache-2.0 Depth Anything V2 Small ONNX pair (`model.onnx`
renamed to `depth_anything_v2_vits.onnx`, with `model.onnx_data` kept beside it)
and the MIT-licensed ONNX Runtime DLL, then writes a `Noda-Depth.cmd` launcher
that exports `NODA_DEPTH_MODEL` and `NODA_ONNX_RUNTIME`. It never changes the
PATH, registry or system directories, and it does not bundle either third-party
component with Noda.

| Check | Result | Evidence |
|---|---|---|
| Installer syntax and path resolution | Pass | `tools/Install-DepthMap.cmd` SHA-256 `7ddbb796f31630b232e92a3335010c6f063c45dfec803568f40e5e5a30c385b2`; `/check` and `/user /check` report the portable and per-user paths with exit code 0 |
| No-network full-flow rehearsal | Pass | preseeded model/data and the ONNX Runtime archive: the script skipped downloads, extracted `runtimes/win-x64/native/onnxruntime.dll`, copied `onnxruntime_providers_shared.dll`, and wrote the launcher and notice with exit code 0 |
| No admin and no bundling | Pass | writes only beside `noda.exe` when writable, otherwise `%LOCALAPPDATA%\Noda\DepthMap`; no `.onnx`, checkpoint or runtime binary added to the publication tree |
| README documents the helper | Pass | README SHA-256 `9e734122615f2e5789cb065da8f0c7723453054c27edf556c494a8e425b9cbe2` after the MIT statement update |

This addendum changes no Rust source, so the release hash from the previous
addendum remains the validated binary:
`44c8e321d2777873fa366cf22dcdfb37cb1091c6a678a6f37d991a464bfd0308`.

### Addendum: MIT licence decision

The maintainer chose MIT as the final licence for Noda on 2026-12-02. Apache-2.0
components remain usable, but they keep their own licence and notices;
`LICENSE-APACHE` is therefore retained as third-party notice text rather than
as an alternative licence for Noda's own code.

| Check | Result | Evidence |
|---|---|---|
| Cargo metadata switched to MIT | Pass | `Cargo.toml` SHA-256 `4e992a21b1815f3f6bb7e0cf22d84d25be6e369f024f2fffe42b236c8bc787b5`; `license = "MIT"` |
| README and NOTICE agree | Pass | README SHA-256 `9e734122615f2e5789cb065da8f0c7723453054c27edf556c494a8e425b9cbe2`; NOTICE SHA-256 `3bb1cfbb40a7718a9e00a49a38a01e3573169ef1edafcca8847dfc3f6b79f24a` |
| Provenance and Q1 record the decision | Pass | `docs/cleanroom/PROVENANCE.md` SHA-256 `0773af87c36aab8895f4e455ebcd8bc647f649949eb4412e3153cd451f196b37`; `evidence/q1/data_loss_register.md` SHA-256 `3262d26e07f01276765aa3bbd908647dd9ad501787c662564886d27f4e5679cb` |
| Apache-2.0 text retained for third parties | Pass | `LICENSE-APACHE` still present; NOTICE explains it does not apply to Noda's own source |
| No source or binary change | Pass | release hash remains `44c8e321d2777873fa366cf22dcdfb37cb1091c6a678a6f37d991a464bfd0308` |

### Addendum: expression and Python hardening

Following the maintainer's choice of **Trusted + erreurs**, expression failures
are now structured and visible rather than silently falling back to a stored
value. `ExpressionError` carries node name, parameter label, language, source
text, frame and cause; `Display` renders the same context used by the Script
console, the expression editor, the renderer log and the status bar. CPU and
GPU render paths both call `eval_node_with_errors`, report each failure through
`Renderer::report_expression_error`, and keep rendering with the stored value
for that frame. No sandbox or allow-list was added: Python remains trusted
in-process code with full process access, as documented in README.

| Check | Result | Evidence |
|---|---|---|
| Structured runtime failure | Pass | `python_runtime_errors_carry_full_expression_context` asserts node, parameter label, Python language, expression text, frame `100.00`, `ZeroDivisionError` cause and the rendered message |
| Failure visible in render path | Pass | `expression_failure_is_logged_and_surfaced_to_the_status` asserts the renderer log and `take_last_expression_error()` both receive the failure, and that the status event is consumed once |
| Batch repeatability | Pass | `python_expression_evaluation_is_deterministic_per_frame` and `native_and_python_expression_renders_are_deterministic`; both languages produce identical values and pixels for the same project and frame |
| Trusted-code policy explicit | Pass | README states that no sandbox is applied, that only trusted projects should be opened, and that expressions using clocks/randomness/external state are outside the repeatability guarantee |
| Full validation after the change | Pass | `cargo check --all-targets`; 572 library + 2 binary tests, 0 failures; benchmark `pass` in debug and release profiles; `cargo build --release`; `--selftest`; five headless 0.25-scale renders with `logs=None` |

Benchmark values after this change:

```text
debug profile:   graph_eval_p95_ms=97.26  full_frame_render_ms=88.68
release profile: graph_eval_p95_ms=93.17  full_frame_render_ms=86.28
viewer_latency_p95_ms=0.00
cache_reuse_p95_ms=0.00
memory_peak_bytes=58982400
```

Headless 0.25-scale renders returned `logs=None`: `ProceduralDepthDemo.noda`
node 3 centre `[0.50578994, 0.50578994, 0.50578994, 1.0]` (2 ms),
`Relight2DDemo.noda` node 3 centre `[0.5009441, 0.5009441, 0.5009441, 1.0]`
(3 ms), `NormalMapDemo.noda` node 3 centre
`[0.4969237, 0.5, 0.9999905, 1.0]` (2 ms), `FileInProb.noda` node 1 centre
`[0.982666, 0.50720215, 0.21594238, 1.0]` (3484 ms), and `FilmLook.slt`
node 3 centre `[0.30570653, 0.50734574, 0.7565317, 1.0]` (96 ms).

The release artifact for this addendum is `target/release/noda.exe`:

```text
SHA-256 1f44242a2c347bb1a3ec3a069ffd44a618b0d0700486ef6270c39bdee03ee03a
```

`slate.exe`, `shark.exe`, `shark_shake.exe` and `slate_shake.exe` were
synchronised in both `target/release/` and `Developpement/target-verify/release/`. PE
timestamps are not bit-reproducible, so this hash identifies the artifact
validated after the hardening change.

Publication controls are unchanged: optional legal review, git staging/commit
of the intended tree, and Q1 sign-off names/dates remain outstanding.

### Addendum: portable Windows distribution with embedded Python

A locked-down Windows machine without Python or administrator rights could not
launch the plain `noda.exe` build. `dist/Noda-Portable/` and
`dist/Noda-Portable-2026-12-02.zip` now provide a no-install distribution: the
official CPython 3.13.14 Windows embeddable runtime, its `.pyd` modules and ZIP
library, and the required Visual C++ runtime DLLs are placed directly beside
`noda.exe`. `Noda.cmd` sets only `PYTHONUTF8`, `PYTHONNOUSERSITE` and
`PYTHONDONTWRITEBYTECODE`; it does not touch PATH, the registry or system
directories.

During validation, putting a Python directory on PATH changed which
`python3.dll` PyO3 resolved: `--selftest` still passed, but `--project-render`
returned no image with an empty log. The final layout avoids that failure by
keeping the runtime files beside the executable and leaving PATH unchanged.
This is documented in `VERSION-Portable.md` and `LISEZ-MOI-Portable.txt`.

| Check | Result | Evidence |
|---|---|---|
| No system Python required | Pass | `--selftest`, a Python-expression project render, a deliberate Python-error render and the installer `/check` all passed with `PATH` reduced to Windows system directories only |
| Python really active | Pass | the error fixture reported `ZeroDivisionError` with node, parameter label, frame and expression text: `Python expression error: Viewer1.Wipe at frame 12.00: ...` |
| No admin and no PATH mutation | Pass | `Install-DepthMap.cmd //check //nopause` found `noda.exe` in the portable root, chose the portable folder and downloaded nothing; `Noda.cmd` only sets three Python safety variables |
| Archive integrity | Pass | `unzip -t` reported no errors; extraction with Windows `Expand-Archive`, then `--selftest` and the Python-expression render, both passed with system Python absent from PATH |
| Third-party notices | Pass | `LICENSE.txt` (CPython PSF licence), `THIRD_PARTY-NOTICES-Portable.txt`, `LICENSE-MIT`, `LICENSE-APACHE` and `NOTICE` are all in the distribution |
| No model or runtime bundled | Pass | the optional DA2 Small ONNX pair and ONNX Runtime remain artist-supplied; a full installer run was not performed on the final folder |

Validation output with minimal PATH:

```text
noda.exe --selftest                                  PASS
Noda.cmd --project-render Examples\PythonExpression.noda 3 12 0.25
    -> project render id=3 frame=12 scale=0.25 -> 160x90 logs=None
Noda.cmd --project-render PythonError.noda 3 12 0.25
    -> Python expression error: Viewer1.Wipe at frame 12.00:
       ZeroDivisionError: float division by zero | expression: 1 / (frame - 12)
Install-DepthMap.cmd //check //nopause               PASS, no download
ZIP extraction + selftest + Python render            PASS
```

Key hashes for the portable build:

```text
noda.exe       6dde00d46b2fa8f78133c4e995974514a47499d214ca536bc03c478df978fa9c
python3.dll    16f109e8411bc08341497c87704b7cf0d22a2678f1e3a7dca416ea7bff995469
python313.dll  3a7a6170ea840bf2a2a76d05b687b946fcdc8d0cfedfe159012b38f1e8959a7c
python313.zip  080084107afc68721db190b71c2c344a348509687083629b5728f587ef3f8939
SHA256SUMS.txt 64a737edb0248f87072e241c8e5a7e5cdb7a8c515fe9b7a7a4699fd227156bf7
dist/Noda-Portable-2026-12-02.zip
SHA-256        163d51be62c82c5dc0d85d8a61fcad738ed3bf695c767357545e6c1ccd8614e9
```

No Rust source changed for this addendum. `src/main.rs` is byte-identical to
the Python-hardening snapshot; the executable hash differs only because PE
timestamps are not bit-reproducible. `README.md` documents the distribution
and `.gitignore` treats `dist/` as generated output.

## Addendum — EXR named-layer extraction and proxy sidecars (2026-12-02)

The maintainer supplied `Comps/EXR Extraction.noda`, built with the portable
`target/portable-zip-verify2/Noda-Portable/noda.exe`, and reported that the
EXR's channels were visible in the UI but Channels Manager did not extract
them. The file's actual channel list includes
`View Layer.CryptoObject00.r/g/b/a` alongside `View Layer.Combined.RGBA`,
`View Layer.Normal.X/Y/Z`, `View Layer.Depth.Z` and many Blender AOVs. The
saved node sets `Output Layer` to `View Layer.CryptoObject00`, which the
inspector and README both describe as an extraction request.

Two implementation defects were found:

1. `channels_manager::render()` treated every non-`Color` output layer as a
   sidecar destination. It wrote selected channels under that layer name but
   left `Image::px` unchanged, so the Viewer kept showing the beauty plane.
2. `Image::resized()` rebuilt only RGBA pixels for proxy renders and dropped
   every named channel. At 0.25 scale the extraction then fell back even after
   the first fix was applied.

`channels_manager::layer_planes()` now builds RGBA planes from a named layer's
sidecars. It accepts uppercase and lowercase leaves, Blender's `r/g/b/a`,
vector `x/y/z/w` and single-plane layers such as `Depth.Z` (greyscale RGB with
opaque alpha). A named layer found on either input wins over the R/G/B/A
selectors; an unknown layer keeps the legacy sidecar-write behaviour. The
inspector hint now states both paths. `Image::resized()` resamples every named
channel with the same bilinear mapping used for RGBA, so interaction proxies
no longer lose EXR sidecars.

New regressions: `named_output_layer_extracts_blender_cryptomatte_to_rgba` and
`resized_images_keep_resampled_sidecar_channels`.

| Check | Result | Evidence |
|---|---|---|
| Named Blender layer extracted to visible RGBA | Pass | supplied comp, Viewer node 7 and Channels Manager node 9 both render centre `[3.89863e-8, 0.9873047, 0, 0]` at 0.25 scale |
| Proxy scale keeps sidecars | Pass | same centre at scale 1.0 is `[3.89863e-8, 0.98046875, 0, 0]`; before the resize fix, scale 0.25 returned the beauty pixel |
| Full validation | Pass | `cargo check --all-targets`, 574 library + 2 binary tests, benchmark `pass` in debug (`graph_eval_p95_ms=86.51`, `full_frame_render_ms=84.68`) and release (`84.15`, `83.67`), `memory_peak_bytes=58982400` |
| Release and diagnostics | Pass | `cargo build --release`, `--selftest`, and six headless renders with `logs=None`, including the supplied EXR comp |
| Portable distribution refreshed | Pass | binaries, README and `Comps/EXR Extraction.noda` copied into `dist/Noda-Portable/`; checksums regenerated; ZIP rebuilt and verified with `PATH` limited to Windows system directories |

Release and distribution hashes:

```text
target/release/noda.exe  SHA-256 43bce1479bddefb6b5ad67e63b7ea47013093e83d757053ce8bd61f1d14b0eac
dist/Noda-Portable/noda.exe
                         SHA-256 43bce1479bddefb6b5ad67e63b7ea47013093e83d757053ce8bd61f1d14b0eac
SHA256SUMS.txt           SHA-256 0d41c8c6830aa047fe4e84364f503ca5c7bcf4293c8cc9869b7393c4b65098de
dist/Noda-Portable-2026-12-02.zip
                         SHA-256 18c47ead4bf6ffb7e3a063a30770beb1edf3e9d3332aad84c365377477081be1
```

No project version, node kind, socket, parameter key or alias changed. The
saved comp opens unchanged; the correction aligns runtime behaviour with the
documented meaning of `Output Layer`. Snapshot:
`Developpement/versions/2026-12-02-1503-exr-named-layer-extraction/`.

## Addendum — FileIn EXR channel expansion and node rename (2026-12-02)

The maintainer asked for a FileIn inspector action that creates one Channels
Manager per EXR channel/pass, connects each to the FileIn, stacks them roughly
80 px to its right, and names them from the channels they contain. They also
asked to rename graph nodes by double-clicking their titles.

`exr_io::pass_names()` groups Blender/Cryptomatte `R/G/B/A`, `r/g/b/a` and
vector `X/Y/Z/W` leaves under their EXR layer while treating unqualified
channels as the built-in `Color` pass. A new **Channels** button appears in the
FileIn inspector when the path is an EXR still or sequence with readable
channels. `Action::CreateChannelManagers` reads the resolved frame path,
creates one named Channels Manager per pass, sets `Output Layer` to that pass,
connects it to input A of the FileIn, and places the new nodes in a collision-
aware vertical column `CHANNEL_MANAGER_GAP` (80 px) right of the source.

Double-clicking a node title now opens an inline editor. Enter or focus loss
commits, Escape cancels, duplicate names gain a numeric suffix, and
`rename_expression_references()` rewrites native `Node.param` plus Python
`nodes["Node"]` / `node("Node")` references so existing animation links survive
the rename. Double-clicking the node body or the ▸ button keeps the previous
Send-to-Viewer behaviour.

New regressions: `pass_names_group_blender_components_and_plain_channels`,
`pass_names_keep_file_order_without_plain_channels`,
`channel_managers_stack_to_the_right_and_skip_occupied_slots`,
`rename_hit_area_is_the_title_strip_only`,
`renaming_a_node_rewrites_native_and_python_references` and
`renaming_a_node_does_not_rewrite_a_longer_name`.

| Check | Result | Evidence |
|---|---|---|
| Full validation | Pass | `cargo check --all-targets`; `cargo test --all-targets`: 580 library + 2 binary tests, 0 failures |
| Benchmark | Pass | debug `graph_eval_p95_ms=105.44`, `full_frame_render_ms=92.88`; release `100.72`, `93.69`; `memory_peak_bytes=58982400` |
| Release and diagnostics | Pass | `cargo build --release`, `--selftest`, and the supplied EXR comp at frame 10, scale 0.25, Viewer node 7: `center=[3.89863e-8, 0.9873047, 0, 0]`, `logs=None` |
| Portable distribution refreshed | Pass | binaries, README and VERSION-Portable updated; checksums regenerated; ZIP rebuilt and extracted with a minimal Windows-only PATH; selftest and the EXR render passed from the extracted copy |

Release and distribution hashes:

```text
target/release/noda.exe  SHA-256 5c6a9ed4e0950cfaced8081a448ce1e15ca6ef8db061d32786dde949a8039732
dist/Noda-Portable/noda.exe
                         SHA-256 5c6a9ed4e0950cfaced8081a448ce1e15ca6ef8db061d32786dde949a8039732
SHA256SUMS.txt           SHA-256 8b5fb2d5d60960940ad7070f1abb18944eda6ae81a28888c37523cde28dba117
dist/Noda-Portable-2026-12-02.zip
                         SHA-256 c0c049c52e1dadb75ffc70b436e20c7eb2b98fc0d6e4de4cfe1b4be75ee4e79a
```

No project version, node kind, socket, parameter key or alias changed. The new
button only adds nodes and links in memory; the rename action keeps expressions
pointing at the renamed node. Snapshot:
`Developpement/versions/2026-12-02-1633-filein-channel-managers/`.

## Addendum — development folder organisation (2026-12-02)

The maintainer asked to separate final-release material from development-only
files. A new ignored `Developpement/` folder now contains:

```text
Developpement/LUTS/                 third-party .cube collection, excluded from publication
Developpement/output/               local render scratch
Developpement/render/               local render scratch
Developpement/generated-images/     generated previews
Developpement/target-verify/        earlier verification build
Developpement/versions/             all rollback snapshots, including the latest one
Developpement/Comps/                regression/fixture comps and .bak files
Developpement/Docs/                 Shark planning documents
Developpement/Config/               illustrative target template
```

Release-relevant roots stay where they were: `Cargo.toml`, `Cargo.lock`,
`src/`, `assets/`, `benches/`, `tests/`, `tools/`, `docs/`, `evidence/`,
`.github/`, `Comps/` demo comps, README, licences and NOTICE. `targets.toml`
also stays at the root: `benches/interaction.rs` and the Q1 CI workflow read it
directly. `target/` and `dist/` remain generated build/distribution outputs so
current previews and the portable package are not invalidated.

Documentation paths for snapshots, LUTs, scratch folders and `FileInProb.noda`
were updated. Older prose that names a fixture without a path is historical
validation evidence; the current location of every moved item is listed in
`Developpement/README.md`. No Rust source, project format, asset, licence or
binary changed, so the release hash from the previous addendum remains valid.

## Addendum — UVA extraction (2026-12-02 18:03)

The maintainer reported that the Blender `View Layer.UV` pass rendered nearly
white in Noda while the supplied reference showed a pink/yellow/orange UV pass.
Inspection of `BlenderTest__0010.exr` found `View Layer.UV.U`, `.V` and `.A`
with U ≈ -0.087…1.022, V ≈ 0…0.984 and A ≈ 0…1. `component_index()` only
recognised `R/G/B/A` and `X/Y/Z/W`, so `layer_planes()` saw only the alpha
plane and replicated it into RGB. That produced the washed-out greyscale
result.

`component_index()` now also recognises `U` and `V`. The first iteration
mapped `U/V/A` directly to the UVA display; the final dual-convention
behaviour is recorded in the next addendum. Lowercase and uppercase leaves
are accepted. Vector `X/Y/Z/W` layers keep their existing RGBA mapping, and
single-plane AOVs remain grey.

Initial UVA regressions were added at that stage and revised by the next
addendum.

| Check | Result | Evidence |
|---|---|---|
| Full validation | Pass | `cargo check --all-targets`; `cargo test --all-targets`: 582 library + 2 binary tests, 0 failures |
| Benchmark | Pass | `cargo bench --bench interaction`: `graph_eval_p95_ms=90.61`, `full_frame_render_ms=81.25`, `memory_peak_bytes=58982400`, `status: pass` |
| Release render | Pass | `cargo build --release`, `--selftest`, and `Comps/EXR Extraction2.noda` Channels Manager node 37 at frame 10, scale 1: `center=[0.98046875, 0.7739097, 0.21383178, 0.98046875]`, `logs=None` |
| Visual comparison | Pass | `Developpement/generated-images/UV_Corrected_Noda.png` (1920×1080) matches the supplied `GoodUV.jpg` structure and colour families; previous washed-out alpha-only output replaced |
| Portable distribution refreshed | Pass | release `noda.exe` and legacy aliases copied into `dist/Noda-Portable/`, README/VERSION updated, `EXR Extraction2.noda` added, checksums regenerated, ZIP rebuilt; selftest and UV render from the portable folder pass |

Release and distribution hashes:

```text
target/release/noda.exe  SHA-256 4da9b075e829a1947f1f431b210d6b2f4efd65cc10bd81fc656f91bb27af106c
dist/Noda-Portable/noda.exe
                         SHA-256 4da9b075e829a1947f1f431b210d6b2f4efd65cc10bd81fc656f91bb27af106c
SHA256SUMS.txt           SHA-256 51687e4d27c4e6646146406abd757958e802bcf20dad462709a9d1ef83102e0a
dist/Noda-Portable-2026-12-02.zip
                         SHA-256 8e880cd27b5892715b5a76ff704e6be6b4253fafcf6d9543eca0bd04dbc341f7
```

No project version, node kind, socket, parameter key or alias changed. The
change only affects how named `U/V/A` layers are presented to the visible RGBA
plane. Snapshot:
`Developpement/versions/2026-12-02-1803-uv-pass-uva-mapping/`.

## Addendum — Explicit UVWA / UVA mapping (2026-12-02 18:10)

The maintainer clarified the general convention: UV passes are normally
`U=R, V=G`, and 3DS Max/Maya UVW adds `W=B`. The previous reference-looking
result was a display convention, not the right default for downstream UV
consumers such as STMap and IDistort.

Channels Manager now has a **UV Mapping** control with `UVWA` (default) and
`UVA` options. `channels_manager::UvMapping::from_index()` converts the saved
enumeration; `Renderer` passes it through `render_with_uv_mapping()`. In
`layer_planes()`:

* `UVWA` maps `R=U, G=V, B=W, A=A`, with blue zero when W is absent.
* `UVA` maps `R=A, G=U, B=V, A=A`, preserving the supplied GoodUV reference.

Old projects receive the new parameter from the standard default-merge path,
so any saved Channels Manager starts in `UVWA`. The supplied
`Comps/EXR Extraction2.noda` explicitly sets node 37 to `UVA` so its UV pass
still renders like the supplied reference.

Revised/new regressions: `named_uva_layer_uses_uvwa_mapping_by_default`,
`named_uva_layer_can_use_uva_display`, `named_uvw_layer_uses_w_for_blue`,
`uv_pass_extracts_uvwa_rgba` and `uv_pass_can_extract_uva_display`.

| Check | Result | Evidence |
|---|---|---|
| Full validation | Pass | `cargo check --all-targets`; `cargo test --all-targets`: 585 library + 2 binary tests, 0 failures |
| Benchmark | Pass | `cargo bench --bench interaction`: `graph_eval_p95_ms=89.93`, `full_frame_render_ms=90.69`, `memory_peak_bytes=58982400`, `status: pass` |
| Release render | Pass | `cargo build --release`, `--selftest`, and `Comps/EXR Extraction2.noda` node 37 at frame 10, scale 1: `center=[0.98046875, 0.7739097, 0.21383178, 0.98046875]`, `logs=None` |
| Portable distribution refreshed | Pass | release binaries, README, VERSION and reference comp copied; checksums regenerated and verified; ZIP rebuilt; selftest and UV render from portable folder pass |

Release and distribution hashes:

```text
target/release/noda.exe  SHA-256 c64b4bd554d9e6725c621423a9210e6051cae118b2ec8076b27a821c3c31b9e6
dist/Noda-Portable/noda.exe
                         SHA-256 c64b4bd554d9e6725c621423a9210e6051cae118b2ec8076b27a821c3c31b9e6
SHA256SUMS.txt           SHA-256 339e17f63d6223e9e5e245c9b196ae92ad6a25a760f7cfed348a423cea71c720
dist/Noda-Portable-2026-12-02.zip
                         SHA-256 93ce1bfb5bb3da29212f096a208de566b724a031fc37c40d15a10dd9436d0d04
```

No project version, node kind, socket, parameter key or alias changed. The new
enumeration is additive and defaults to `UVWA`. Snapshot:
`Developpement/versions/2026-12-02-1810-uvwa-uva-mapping/`.

## Addendum — UVWA / UVA naming (2026-12-02 18:35)

The maintainer asked that the UV control stop referring to a third-party
application and use the pass names instead. The enumeration options are now
`UVWA` and `UVA`; the Rust variants are `UvMapping::Uvwa` and `UvMapping::Uva`.

Only labels changed. `UV_MAPPING_OPTIONS`, `UvMapping::from_index()`, the
parameter key `uv_mapping`, the stored indices (`0 = UVWA`, `1 = UVA`) and every
rendered pixel are identical. The generic project loader normally discards a
parameter whose saved option list differs from the current one; without a
migration that would have reset every project saved by the previous build to
`UVWA`. `src/model/project.rs` now recognises the two former labels on Channels
Manager and carries the saved index over to the new option list. The migration
keys on the saved labels rather than on the value, so it is idempotent: after
one save the project has the new labels and no further migration runs.

Test names were normalised at the same time:
`named_uva_layer_uses_uvwa_mapping_by_default`,
`named_uva_layer_can_use_uva_display`, `named_uvw_layer_uses_w_for_blue`,
`uv_pass_extracts_uvwa_rgba`, `uv_pass_can_extract_uva_display`.

Files touched: `src/engine/channels_manager.rs`, `src/engine/exr_io.rs`,
`src/engine/mod.rs`, `src/model/node.rs`, `src/model/project.rs`, `README.md`,
`Comps/EXR Extraction2.noda`,
`dist/Noda-Portable/` (binaries, README, VERSION, reference comp, checksums,
ZIP), plus the snapshot renamed to `2026-12-02-1810-uvwa-uva-mapping/`.

Vendor names remain only as documented compatibility vocabulary for node
behaviour (for example the `V Origin` values that describe an established
bottom-left UV convention); no label introduced by this UV work names a
third-party product.

| Check | Result | Evidence |
|---|---|---|
| Compile | Pass | `cargo check --all-targets` |
| Full validation | Pass | `cargo test --all-targets`: 587 library + 2 binary tests, 0 failures, including `renamed_uv_mapping_keeps_the_saved_convention` and `renamed_uv_mapping_defaults_to_uvwa_for_new_nodes` |
| Benchmark | Pass | `cargo bench --bench interaction`: `graph_eval_p95_ms=90.42`, `full_frame_render_ms=84.98`, `memory_peak_bytes=58982400`, `status: pass` |
| Release render | Pass | `cargo build --release`, `--selftest`, `Comps/EXR Extraction2.noda` node 37 frame 10 scale 1: `center=[0.98046875, 0.7739097, 0.21383178, 0.98046875]`, `logs=None` |
| Stale-label project | Pass | the archived comp with `["Standard UVW", "Natron UVA"]` saved in its options renders to the same `center=[0.98046875, 0.7739097, 0.21383178, 0.98046875]` after the migration |
| Portable folder | Pass | binaries, README, VERSION and reference comp refreshed; `sha256sum -c SHA256SUMS.txt` clean over 172 files; portable `--selftest` and UV render pass |
| Portable archive | Pass | ZIP rebuilt with the migrated binary; extracted with `Expand-Archive`, checksums clean, selftest and UV render pass from the extracted folder |
| Portable completeness | Pass | 173 files: 92 assets and 1 Custools script matching the source tree, 29 reference comps, `Examples/PythonExpression.noda`, all five binaries, full CPython 3.13.14 embeddable runtime (`python3.dll`, `python313.dll`, `python313.zip`, `python313._pth`, 20 `.pyd`, VC++ runtime), README/NOTICE/MIT+Apache licences, French guide, both `.cmd` launchers, `VERSION-Portable.md`, `SHA256SUMS.txt` |
| Portable without Python | Pass | with `PATH` limited to Windows system dirs and no `python` visible: `--selftest`, UV render, Python expression render, Python error reporting (`ZeroDivisionError`) and `Install-DepthMap.cmd /check /nopause` all pass with no download |

Release and distribution hashes:

```text
target/release/noda.exe  SHA-256 a71be1ce879e53ed84d012ed762f702be9699dcaac803e741c39a774ac3f9b9b
dist/Noda-Portable/noda.exe
                         SHA-256 a71be1ce879e53ed84d012ed762f702be9699dcaac803e741c39a774ac3f9b9b
SHA256SUMS.txt           SHA-256 25acd20da8984c5819a7ab5c5650e762bfe3edd08d07ced7911fb83f9a52c0eb
dist/Noda-Portable-2026-12-02.zip
                         SHA-256 74cdde5ce330f056d5f12df39462eecefa8abd6982708a6e24715d923bc2bda5
```

No project version, node kind, socket, parameter key or alias changed. Snapshot:
`Developpement/versions/2026-12-02-1835-uvwa-uva-naming/`.

## Addendum — Freshly distributed UV passes (2026-12-02 19:25)

The maintainer created a new comp, redistributed the EXR passes with the File
In **Channels** button and still saw an incorrect UV pass. Two separate causes
were identified:

1. The executable used was `target/portable-zip-verify-final/noda.exe` (SHA-256
   `5c6a9ed4e0950cfaced8081a448ce1e15ca6ef8db061d32786dde949a8039732`, built
   at 16:19). It predates both UV fixes from 18:03 and 18:10, so it has neither
   U/V channel recognition nor the UV mapping control.
2. Even in the current build, the **Channels** button created every Channels
   Manager with the default `UVWA` mapping. A freshly generated UV node therefore
   displayed `R=U, G=V, B=0` instead of the expected three-plane UV view.

`channels_manager::uv_mapping_index_for_pass()` now inspects the EXR channel
list and selects `UVA` when the layer really carries named `U` and `V` planes;
other layers keep `UVWA`. `SlateApp::configure_generated_channel_manager()`
applies that choice when the **Channels** button creates nodes. The value stays
editable on the node, and detection is case-insensitive.

Regressions added: `generated_passes_select_the_uv_display_only_for_uv_layers`,
`generated_uv_pass_detection_ignores_case`, `discovered_uv_pass_selects_uva_display`
and `generated_uv_channel_manager_starts_in_uva_display`.

| Check | Result | Evidence |
|---|---|---|
| Compile | Pass | `cargo check --all-targets` |
| Full validation | Pass | `cargo test --all-targets`: 591 library + 2 binary tests, 0 failures |
| Benchmark | Pass | `cargo bench --bench interaction`: `graph_eval_p95_ms=91.06`, `full_frame_render_ms=84.22`, `memory_peak_bytes=58982400`, `status: pass` |
| Release render | Pass | `cargo build --release`, `--selftest`, `Comps/EXR Extraction2.noda` node 37 frame 10 scale 1: `center=[0.98046875, 0.7739097, 0.21383178, 0.98046875]`, `logs=None` |
| Portable | Pass | binaries, README, VERSION, reference comp refreshed; `sha256sum -c SHA256SUMS.txt` clean over 172 files |

Release and distribution hashes:

```text
target/release/noda.exe  SHA-256 49ac6f5c7e89f10a669ec9b968c5d9e4d370de9ec7a26603458cd69672f04ec9
dist/Noda-Portable/noda.exe
                         SHA-256 49ac6f5c7e89f10a669ec9b968c5d9e4d370de9ec7a26603458cd69672f04ec9
SHA256SUMS.txt           SHA-256 8e43d2500b65730d6b040507b49db97cc6c0a1c4fbdc5f7f8a35f7a3693131a0
dist/Noda-Portable-2026-12-02.zip
                         SHA-256 1550d84062b44afe55d564a8acd04d05efdbb50e4b4f31b1f80a62aa57d813a9
```

No project version, node kind, socket, parameter key or alias changed. Snapshot:
`Developpement/versions/2026-12-02-1925-generated-uv-passes/`.

## Addendum — Cryptomatte combined view and picker (2026-12-02 19:55)

Connecting a Cryptomatte node straight to a File In used to produce a black
image: with no object selected, `decode_matte()` summed zero coverage. The
supplied reference shows the expected behaviour — a coloured ID view plus a
tool to choose objects from the image.

`exr_io` now exposes `CRYPTO_VIEW_COMBINED` / `CRYPTO_VIEW_MATTE`,
`decode_combined()`, `id_color()` and `pick_id_at()`. Combined mode assigns a
stable colour to every ID and weights it by coverage, so the pass is visible
immediately without a selection. The node's **View Mode** parameter defaults
to Combined; Matte keeps the previous premultiplied white matte behaviour.
The inspector adds a **Pick** button: the viewer cursor becomes a crosshair,
a click maps the displayed pixel to normalised EXR coordinates, the ID with the
greatest coverage is resolved against the header manifest (or its raw hex ID
when no manifest exists), and the name is appended to **Objects**. Picking
switches the node to Matte so the result is visible at once. **Esc** or a
right-click cancels.

Regressions added/updated: `discovers_and_decodes_a_cryptomatte_set` (combined
decode, stable ID colours, picker), `cryptomatte_node_shows_combined_view_without_a_selection`,
`cryptomatte_pick_adds_each_object_once` and the Cryptomatte node default check.
Added `Comps/Crypto Object.noda` as a headless reference comp.

| Check | Result | Evidence |
|---|---|---|
| Compile | Pass | `cargo check --all-targets` |
| Full validation | Pass | `cargo test --all-targets`: 593 library + 2 binary tests, 0 failures |
| Benchmark | Pass | `cargo bench --bench interaction`: `graph_eval_p95_ms=101.31`, `full_frame_render_ms=86.59`, `memory_peak_bytes=58982400`, `status: pass` |
| Real multilayer EXR | Pass | node 2 of `Comps/Crypto Object.noda`, frame 10, scale 0.25: `center=[0.32104826, 0.45764476, 0.5356999, 0.9873047]`, `logs=None` |
| Reference render | Pass | `Comps/EXR Extraction2.noda` node 37 frame 10 still returns `center=[0.98046875, 0.7739097, 0.21383178, 0.98046875]`, `logs=None` |
| Portable | Pass | binaries, README, VERSION, both reference comps refreshed; `sha256sum -c SHA256SUMS.txt` clean over 173 files |

Release and distribution hashes:

```text
target/release/noda.exe  SHA-256 eccb220fc9d15bb9af098c032b7c912956fa9d327331dc04a38e59402e652335
dist/Noda-Portable/noda.exe
                         SHA-256 eccb220fc9d15bb9af098c032b7c912956fa9d327331dc04a38e59402e652335
SHA256SUMS.txt           SHA-256 0c58f75938375a2ab97b0b98fd243fbd6b4b1a64e74d87b77470e3bb4e669285
dist/Noda-Portable-2026-12-02.zip
                         SHA-256 a0469a3f895b50cf4301ff2e763a9d706b3c7d457a812c225f512832306ab1f7
```

No project version, node kind, socket, parameter key or alias changed; the new
`view_mode` parameter is additive and old projects merge to Combined. Snapshot:
`Developpement/versions/2026-12-02-1955-cryptomatte-combined-picker/`.

## Addendum — native OpenColorIO / ACES colour management (2026-12-02 23:10)

Adds colour management as a core 2D deliverable. Noda now reads `.ocio`
configuration files directly and evaluates their transforms on the CPU. Nothing
links against, vendors or requires the OpenColorIO library at build or run
time.

### What changed

* **New engine**, `src/engine/ocio/`: a YAML reader for the OCIO subset, the
  colourimetry (primaries, matrices, transfer functions), the transform types
  the ACES and studio configs use, and a full ACES 2.0 output transform. About
  3 000 lines plus 34 tests.
* **Bundled config.** `assets/ocio/cg-config-v4.0.0_aces-v2.0_ocio-v2.5.ocio`,
  the official CG config from OpenColorIO-Config-ACES v4.0.0, is compiled into
  the binary with `include_str!`. Its BSD-3-Clause licence ships beside it.
* **Viewer.** A **View:** menu in the viewer toolbar selects display device and
  view transform. The `LUT` and gamma controls are disabled while OCIO is on,
  because the view transform owns the encoding.
* **`ColorSpace` node.** New `OCIO` mode (index 4, appended so existing comps
  keep their meaning) converts between two colour spaces named from the config.
  Two additive parameters, `source_space` and `dest_space`, store names rather
  than indices.
* **Output.** `write_still_display` routes PNG, TIFF, TGA, DPX and movies
  through the comp's display transform. EXR stays scene-linear on purpose.
* **Persistence.** `Project` gained an optional `colour` field
  (`ColourSettings`). It is additive with behaviour-preserving defaults, so
  `PROJECT_VERSION` stays at 20 and older builds ignore the field harmlessly.
* **Headless.** `--project-render` gained an optional sixth argument that
  overrides the view, and now writes the PNG through the display transform.
* **Portable distribution** ships a readable copy of the config under
  `config/` plus its licence. It is not required at runtime.

### Licence and provenance

| Component | Licence | Status |
|---|---|---|
| `cg-config-v4.0.0_aces-v2.0_ocio-v2.5.ocio` | BSD-3-Clause, Copyright Contributors to the OpenColorIO Project | Bundled, licence text in `assets/ocio/LICENSE-OpenColorIO-Config-ACES` |
| ACES 2.0 specification and reference transforms | Apache-2.0 (Academy of Motion Picture Arts and Sciences) | Numerical re-implementation; compatible with Noda's MIT |
| OpenColorIO | BSD-3-Clause | Used as a validation oracle only; no source ported |
| Blender `config.ocio` | GPL-2.0-or-later | **Not copied.** Consulted as a usage reference only |

`NOTICE` gained an "OpenColorIO and ACES" section recording all four rows.

### Validation

| Check | Result | Evidence |
|---|---|---|
| Compile | Pass | `cargo check --all-targets`, no warnings |
| Full validation | Pass | `cargo test --all-targets`: 633 library + 2 binary tests, 0 failures, 2 ignored diagnostics |
| Benchmark | Pass | `cargo bench --bench interaction`: `graph_eval_p95_ms=92.80`, `full_frame_render_ms=90.29`, `memory_peak_bytes=58982400`, `status: pass` |
| Analytic agreement | Pass | 34 OCIO unit tests; ACES 2.0 SDR/P3/HDR presets match PyOpenColorIO 2.6 to 2e-6 |
| End-to-end agreement | Pass | `Comps/OCIO Reference.noda`, 12 sampled bytes across 2 views, **all 12 identical** to OCIO |
| Default is a no-op | Pass | `default_settings_reproduce_the_legacy_srgb_encode`, `ocio_display_encode_matches_the_gamma_path_by_default` |
| `ColorSpace` node | Pass | `colorspace_node_converts_through_the_config`, `colorspace_node_without_a_config_passes_through` |
| Persistence | Pass | `colour_settings_round_trip_through_json`, `comps_without_colour_settings_load_with_the_neutral_defaults` |
| Fallback | Pass | `a_missing_config_falls_back_to_the_bundled_one`, `a_missing_config_reports_instead_of_panicking` |
| Selftest | Pass | `noda.exe --selftest` |
| Portable, restricted PATH | Pass | `PATH` reduced to system directories: selftest, ACES view and un-tone-mapped view all pass |
| Archive extracted | Pass | `Expand-Archive` then selftest plus both views; render byte-identical to the evidence PNG |

Reference values (PyOpenColorIO 2.6, `OPTIMIZATION_NONE`, `ACEScg` →
`sRGB - Display`):

```text
input      Un-tone-mapped   ACES 2.0 SDR 100 nits (Rec.709)
0.00417    13               0
0.50417    188              145
1.00417    255              180
2.00417    255              209
4.00417    255              229
7.99583    255              242
```

Noda's rendered PNGs reproduce every one of those bytes. Full detail and the
comparison image are in `evidence/q1/ocio/`.

### Measured cost

Full-HD display encode, 24 cores, release build: legacy sRGB curve 9 ms,
`Un-tone-mapped` 12 ms, `ACES 2.0 - SDR 100 nits (Rec.709)` 102 ms. The GPU
preview shader only implements the four legacy transfer functions, so
colour-managed comps use the CPU display path; the float node chain is still
cached and only the display encode moves. A baked 3D LUT is the recorded
follow-up.

### Known limits

* Looks are not applied. The bundled config's only look,
  `ACES 1.3 Reference Gamut Compression`, is an unimplemented builtin style; it
  parses as a warning and is not selectable. It is a creative LMT, not part of
  the viewing chain.
* Transform coverage is the set the CG config uses. A config built on
  `FileTransform`, `FixedFunctionTransform` or `GradingPrimaryTransform` loads
  but reports those transforms as warnings instead of approximating them.
* The GPU display shader does not evaluate OCIO transforms.

### Hashes

The shipped copies are the reference: they are the files a user receives and
the only ones whose digests are stable. Rust does not produce bit-identical
binaries across rebuilds in this environment (embedded paths and codegen unit
ordering vary), so a locally rebuilt `target/release/noda.exe` will not match
the shipped digest even from identical sources. Compare behaviour, not bytes,
for a local build; the two renders below are the check for that.

```text
dist/Noda-Portable/noda.exe
                         SHA-256 754aefafeaa96a21ce1091001e0baac9af2b0baa3d76be98704927c750a635a8
dist/Noda-Portable/config/cg-config-v4.0.0_aces-v2.0_ocio-v2.5.ocio
                         SHA-256 9e3ec773a7fbc0bb6666e428dedd8ccec4f59b8b6d40506c825cc7a8c02ff2ff
SHA256SUMS.txt           SHA-256 f5ac1043480b26305c92d1a31f02ade0e214dc6fecc720c9d3665132e6bf7aa9
dist/Noda-Portable-2026-12-02.zip
                         SHA-256 2ba79247fb57204ae28883b691e8503d0c645061454b8edece1dfd51d9a177c1
```

177 files in the portable folder, `sha256sum -c SHA256SUMS.txt` clean.

Rebuild equivalence, checked with the shipped binary and again with a fresh
`cargo build --release` (different bytes, same result):

```text
Un-tone-mapped            410ed736f3305ab6d451d2a89eda124dc6b0889d4e86aa0b14455a6597a4e198
ACES 2.0 - SDR 100 nits   790e01ff409b6bfee138e22a8a7167e55dfb5deab51b7327eb42cc3ade934097
```

Both match `evidence/q1/ocio/view-untonemapped.png` and `view-aces2-sdr.png`
byte for byte.

No project version, node kind, socket, parameter key or alias changed. The new
`colour` project field and the `source_space` / `dest_space` node parameters are
additive; `ColorSpace` mode 4 is a new enumeration entry appended after the four
existing ones. Snapshot:
`Developpement/versions/2026-12-02-2310-ocio-colour-management/`.

## Addendum — 3D space: cards, cameras and scanline rendering (2026-12-03 07:15)

Adds the first 3D milestone: image-carrying cards placed in space, rendered
through one or more cameras back into the ordinary image stream. The scope was
set by the maintainer — **CPU first, cards and cameras only, a dedicated 3D
viewport** — and Fyrox was named as a technique reference.

### What changed

* **New engine**, `src/engine/scene/`: `math.rs` (Vec3/Vec4/Mat4, ZXY Euler,
  look-at, general inverse), `camera.rs` (focal length + film back, perspective
  and orthographic projection, frustum corners), `compile.rs` (scene compiler)
  and `raster.rs` (CPU scanline rasteriser). About 3 900 lines including the
  viewport, with 76 unit tests across the five files.
* **Four node kinds** in a new **3D** shelf category: `Camera3D` (no inputs),
  `Card3D` (**Source**, now named **IMG**), `Transform3D` (**Input**) and `ScanlineRender`
  (**Scene**, **Camera**, **Mask**). `NodeKind::ALL` grows from 76 to 80 and
  `Category::ALL` from 8 to 9.
* **Scene as a reading of the graph.** There is no second document. The
  renderer walks upstream from `ScanlineRender`'s **Scene** socket with a
  transform stack, a visited set and a depth cap, so cards inside `Grade`,
  `Null`, `Merge` or Custools wrappers are still found, shared cards are counted
  once and cycles terminate. Cards live on the normal undo stack and save into
  the same `.noda` file.
* **Rasteriser.** Backface culling in world space, painter's sort, Sutherland–
  Hodgman near clip, projection carrying `1/w`, scanline fill with edge
  functions, `z/w` depth test, perspective-correct UVs, premultiplied `over`,
  and box-filtered supersampling at 1–8 samples per axis.
* **Viewport**, `src/ui/viewport3d.rs`: a **Viewer / 3D** switch in the viewer
  panel. Orbit camera, 1-2-5 grid stepping, look-through a scene camera, camera
  frustum wireframes, card picking, and translate/rotate/scale gizmos whose axes
  come from the card's parent transform.
* **Reference comp**, `Comps/3D Cards.noda`, and evidence under
  `evidence/q1/3d/`.

### Correction found during validation

The first orthographic projection derived its scale from the lens, which framed
about 0.86 world units — useless for a scene laid out in units of one to ten.
The projection now ignores the lens (a focal length describes an angle, and an
orthographic camera has none) and uses an explicit **Ortho Height** parameter,
default 10 world units, the way a DCC exposes an orthographic width. The
viewport's look-through gained the matching orthographic branch, so it shows the
same framing the render produces. `ortho_height` is additive; a project without
it falls back to 10, so `PROJECT_VERSION` stays at 20.

### Licence and provenance

| Component | Licence | Status |
|---|---|---|
| Fyrox | MIT | Technique reference only. Not linked, not vendored, no source copied. |
| Blender (OCIO usage) | GPL-2.0-or-later | Reference only, as already recorded. |

Fyrox builds on `wgpu` and `winit`; Noda's window is `eframe`/`egui` on `glow`
and its renderer is headless, so linking it would duplicate both stacks. The
same reasoning applied to Blender for colour management. Noda's 3D code is
original: vector maths, camera model, compiler, rasteriser and viewport.
`NOTICE` and the README provenance section record this.

### Validation

```text
cargo check --all-targets                       PASS, no warnings
cargo test --all-targets                        721 lib + 2 bin, 0 failures, 2 ignored
cargo bench --bench interaction                 status: pass
                                                graph_eval_p95_ms 96.54
                                                full_frame_render_ms 85.80
                                                memory_peak_bytes 58982400
cargo build --release                           PASS
noda.exe --selftest                             PASS
--project-render "Comps/3D Cards.noda"          PASS, 1280x720, 65-94 ms
    perspective                                 byte-identical to evidence/q1/3d/cards-full.png
    orthographic                                byte-identical to evidence/q1/3d/cards-orthographic.png
portable, PATH=system only, selftest + both     PASS
archive extracted, selftest + 3D + Python       PASS
sha256sum -c SHA256SUMS.txt                     PASS, 178 files
```

The 3D tests cover, among others: frame-edge projection, the 39.5978° field of
view, ZXY rotation order, general matrix inverse, near-plane clipping with
interpolated UVs, perspective-correct texture ratio, depth-test order, backface
culling, texture origin, orthographic framing, scene scoping through nested
transforms, cycle termination, camera selection by socket, gizmo hit-testing and
drag arithmetic.

### Determinism

The rasteriser produces byte-identical output from the debug build, the release
build and the portable binary:

```text
cards-full.png          2af4eda9f5e31bdd243f7f794acdeccc9ecb167ebfbf8b300427a2267407f39c
cards-orthographic.png  aedc3ca773be05b54c5a231a6f6947c36783b4da2b097a213cdb0c2a45900d38
```

### Known limits

* Cards and cameras only. No meshes, lights, shadows, materials or raytracing.
* `ScanlineRender` returns RGBA; it does not emit a Z pass, so 2D defocus still
  reads depth from a depth plate.
* At this milestone the rasteriser was CPU-only. The opt-in `wgpu` backend and
  CPU/GPU shadows were added later; this CPU implementation remains the
  reference.
* Cards are single quads and cannot bend. Subdivision is not implemented.
* The 3D viewport draws card textures capped at 512 px for interaction cost; the
  render always samples the full-resolution image.

### Hashes

```text
dist/Noda-Portable/noda.exe
                         SHA-256 9f1ca971c2d124e8f78ceaff75318fce19057680758ee4334915701e84c593c0
dist/Noda-Portable/Comps/3D Cards.noda
                         SHA-256 ba6b35229956d1e02768de1fc65c7290ae2cdfd48ab5c71a63d29c571ed5a515
SHA256SUMS.txt           SHA-256 48af82049b7477fa8d299dbe1e4f8bf02239f275a81d627a846ded5fb57de5cb
dist/Noda-Portable-2026-12-03.zip
                         SHA-256 c976e762175fdb0d5be8032eeec7dbd5d8a6842c68833d4123d1731b4c7544aa
```

Rust does not produce bit-identical binaries across rebuilds in this
environment, so a local `target/release/noda.exe` will not match the shipped
digest even from identical sources. Compare renders instead; the two PNG
digests above are the check.

`PROJECT_VERSION` stays at 20. The four node kinds are appended to
`NodeKind::ALL`, the `3D` category is appended to `Category::ALL`, and
`ortho_height` is additive. Existing comps are unaffected; `Comps/3D Cards.noda`
is new. Snapshot:
`Developpement/versions/2026-12-03-0715-3d-space/`.

## Addendum — Backdrop / Group hybrid (2026-12-03 12:55)

### Request and behaviour

A Backdrop now doubles as a Group. It still behaves exactly as before while
open — a resizable frame painted behind its contents, with a label and colour —
but its title bar carries a thick arrow: **▲** while the frame is open and
**▼** once it is closed. Clicking the arrow toggles the state. A closed frame
is drawn as one ordinary-looking node tile whose title is `G_` plus the label
the artist gave the Backdrop. A shelf-created Backdrop keeps the placeholder
label `Backdrop`, so it falls back to the numbered node name and reads
`G_Backdrop1`; `Backdrop Selection` already copies the node name into the
label. Renaming the tile updates both node name and label, so the `G_` title
follows. The inspector exposes the same switch as a **Group** checkbox next to
Bypass.

### Model and persistence

`Node` gains two additive, `#[serde(default)]` fields: `collapsed: bool` and
`members: Vec<NodeId>`. No node kind, category or file-version constant
changed, so `PROJECT_VERSION` stays at 20 and a project written before this
feature loads as an open Backdrop.

Closing snapshots membership with `Graph::frame_members()` — the nodes whose
centres sit inside the frame at that moment — into `members`. Membership is
frozen rather than recomputed: a group cannot silently gain or lose contents
when something is moved nearby, and dragging the tile carries exactly the
nodes it was closed with. The frame's `pos`, `width` and `height` are never
rewritten, so reopening restores the original rectangle. Deleting the tile
does not delete its contents; deleting a member prunes its id from the frozen
list. Duplicating a Backdrop and exporting one into a Custool both reset the
group state, so copies start open with no inherited membership.

`Graph::hidden_ids()` returns every node that must not be drawn or picked: the
frozen members of each closed group plus the contents of any open frame nested
inside one. It iterates to a fixed point instead of recursing, so a cyclic or
stale list cannot spin. Graph bounds, marquee, finder, framing and viewer
buttons all skip those ids.

### Graph-view integration

Open Backdrops remain in the background pass. Closed ones are painted with the
nodes, as a tile with a tinted title strip, the `G_` title and the arrow. The
painter and the hit test share `grouping::arrow_hit_rect()`, and a unit test
checks that the target stays inside the title strip at zooms 0.3, 0.6, 1.0 and
2.0. Boundary ports are derived from links crossing a closed group's border:
incoming sources map to evenly spaced points on the tile's top edge, outgoing
internal sources to its bottom edge, and links with both ends hidden produce
no port. Noodles are shortened to those ports so the canvas still reads as a
wired graph. `Action::SetBackdropCollapsed` is the single mutation path, so
opening and closing are undoable with the existing full-project snapshot.

### Reference comp and evidence

`Comps/Backdrop Group.noda` is saved with a closed `G_Beauty Pass` tile holding
two frozen members, with a Viewer outside still connected through a boundary
port. Evidence and the headless-vs-interactive testing rationale are in
`evidence/q1/groups/README.md`.

### Validation

```text
cargo test --lib --bins                        both test targets compiled
lib tests (run directly)                       735 passed, 0 failed, 2 ignored
                                                finished in 889.04 s
bin tests (run directly)                       2 passed, 0 failed
targeted group-title test after the fix        1 passed, 736 filtered out
cargo build --release                          PASS, finished in 8 m 55 s
noda.exe --selftest                            PASS
--project-render "Comps/Backdrop Group.noda" 3 0 1
    -> 640x360 center=[0.060111213, 0.2355143, 0.3105835, 1.0]
       elapsed_ms=25, logs=None                PASS
portable, PATH=system only, selftest + render  PASS
archive extracted, selftest + render           PASS
sha256sum -c SHA256SUMS.txt                    PASS, 179 files
```

The Windows build cache stalled Cargo twice after it had already produced the
test and release binaries — a recurrence of the stale-lock issue recorded in
the 3D addendum, not a source error. The stalled processes were stopped and
the compiled test binaries were executed directly. The final `cargo build
--release` and the targeted `cargo test --lib` both completed normally, the
latter rebuilding the library test target after the naming fix.

The group tests cover, among others: the tile size and `G_` title, the
placeholder-label fallback, no doubled prefix, frame size preserved after
collapse, frozen membership, hidden nested frames, membership pruning on
delete, legacy serde load, boundary ports for crossing links, no ports for
internal links, port spread and ordering, arrow hit area at zooms 0.3–2.0, a
closed group picked as a node, dragging a group with its contents, noodles
into hidden groups not being clickable, and hidden nodes not stretching finder
or framing bounds.

### Known limits

* Boundary ports are visual only. They are not yet drop targets for rewiring
  a noodle into or out of a closed group; opening the group is the current way
  to edit internal connections.
* Reopening clears the frozen list. The next close recomputes it from the
  frame's current contents, which is the intended behaviour for a group whose
  membership is a snapshot rather than a stored subgraph.
* A closed group has no image sockets of its own and does not change rendering;
  it is a graph-organisation feature only.

### Hashes and snapshot

```text
dist/Noda-Portable/noda.exe
                        SHA-256 b4a2dbc39b63fcf124c727b45aa719e7646b0215c145258ce7c619b6496592f7
Comps/Backdrop Group.noda
                        SHA-256 6473daa80a617ca354fe2c1eccbc1e84f0204a60dd1c180068698a15c5213ae9
dist/Noda-Portable/SHA256SUMS.txt
                        SHA-256 ee0179078c7320bb1582f3e9c6ae88d95d98e2da9b1930cb8fb77fad518367c2
dist/Noda-Portable-2026-12-03.zip
                        SHA-256 21c53cd2f92b3eaf3a1af2c76b6011af2104dcf98a831112d636e2c82765bf97
```

As recorded in the 3D addendum, Rust does not produce bit-identical binaries
across rebuilds here, so compare renders rather than a locally rebuilt
`target/release/noda.exe`.

`PROJECT_VERSION` stays at 20. The two new `Node` fields are additive and
serde-defaulted, and no node kind or category was added. Existing comps are
unaffected; `Comps/Backdrop Group.noda` is new. Snapshot:
`Developpement/versions/2026-12-03-1305-backdrop-group/`.

## Addendum — Scene 3D hub and plane objects (2026-12-03 13:50)

### Request and reference model

After pausing further 3D work for the Backdrop/Group feature, the maintainer
asked for a **Scene 3D** node that connects the 3D elements to each other, the
way Fusion does, and clarified that the 3D cards are plane objects. Blackmagic's
own Fusion description was used as the reference: a 3D merge "lets you add an
unlimited number of objects, lights and cameras into your scene", and 2D images
are placed in 3D "on 3D shapes such as image planes". Noda already had the
plane (`Card3D`) and the camera; the missing piece was the explicit gather node.

### Implementation

* **New node kind** `Scene3D` (`Scene 3D`, aliases `scene`, `merge3d`) in the
  existing `3D` category. `NodeKind::ALL` grows from 80 to 81; `Category::ALL`
  is unchanged.
* **Variadic Object sockets.** `SCENE_MIN_INPUTS = 2`,
  `SCENE_MAX_INPUTS = 16`. `Node::input_labels()` calls them `Object 1…N`, and
  `set_scene_inputs()` grows or shrinks the socket list. The inspector offers
  **+ Object** / **− Object**; the action is undoable like other graph edits.
  Project loading clamps a saved hub to the same range, and script creation
  grows the hub so a call can wire every object at once.
* **Cards are plane objects.** `Card3D` keeps its class name for compatibility
  and gains the `plane3d` alias; its description, README entry and compiler
  comments now call it the textured plane that carries an image into space.
* **Compiler.** `Scene3D` is transparent to the scene walk except that every
  Object socket is visited and the optional **Inherit Transform** flag can
  reset the parent matrix. Cameras connected into the hub join the same scene,
  so a render can use them without a separate Camera socket. Nested hubs are
  flattened by the existing visited set; cycles and depth are still bounded.
* **Rendering.** `Scene3D` evaluates as a pass-through on its own, so a
  half-wired scene does not black out the viewer. `ScanlineRender` needs no
  change: its **Scene** socket now simply points at the hub instead of a 2D
  Merge. `PROJECT_VERSION` stays at 20 — the node is additive and old comps
  keep working through the direct Scene-socket walk.
* **Reference comp** `Comps/3D Scene.noda` uses one `Scene3D` node to gather
  two plane objects, a `Transform 3D` branch and the camera. It renders
  byte-identically to `Comps/3D Cards.noda`, which still uses a 2D Merge.

### Validation

```text
cargo check --all-targets                       PASS, no warnings
cargo test --all-targets                        739 lib + 2 bin tests
                                                0 failures, 2 ignored
cargo bench --bench interaction                 status: pass
                                                graph_eval_p95_ms 88.58
                                                full_frame_render_ms 86.36
                                                memory_peak_bytes 58982400
cargo build --release                           PASS, finished in 1 m 37 s
noda.exe --selftest                             PASS
--project-render "Comps/3D Cards.noda" 8 0 1
    -> 1280x720 center=[0.84999996, 0.55, 0.25, 1.0]  PASS, logs=None
--project-render "Comps/3D Scene.noda" 8 0 1
    -> 1280x720 center=[0.84999996, 0.55, 0.25, 1.0]  PASS, logs=None
    PNG byte-identical to the Cards comp and to evidence/q1/3d/cards-full.png
portable, PATH=system only, selftest + scene render   PASS
archive extracted, scene render                  PASS
sha256sum -c SHA256SUMS.txt                     PASS, 180 files
```

The new tests cover the variadic socket range and captions, class aliases, no
Strength control, gathering planes/transforms/cameras from several sockets,
nested hubs, transform inheritance on and off, and the absence of geometry on
the hub itself.

### Determinism

`scene-hub.png` and `cards-full.png` share the same digest:

```text
2af4eda9f5e31bdd243f7f794acdeccc9ecb167ebfbf8b300427a2267407f39c
```

The scene hub changes how the objects are gathered, not how they are sorted,
projected or rasterised, so this equality is expected.

### Known limits

* The hub gathers what the compiler understands today: plane objects,
  transforms, cameras and nested hubs. Lights, meshes and materials are not
  implemented yet.
* Object sockets are ordinary graph sockets; removing one with **− Object**
  drops its connection. There is no separate scene-editor document.
* `Inherit Transform` affects the whole hub; per-object transform isolation is
  done with `Transform 3D` nodes instead.

### Hashes and snapshot

```text
dist/Noda-Portable/noda.exe
                        SHA-256 82487b6b80ef17fc85620d4491dd3b57ecd32556b5e9c1b7dccb5c802ba4cfaf
Comps/3D Scene.noda
                        SHA-256 df07083214372418645491710242649561ccf492094a7c8bf96b0223cbc3124f
evidence/q1/3d/scene-hub.png
                        SHA-256 2af4eda9f5e31bdd243f7f794acdeccc9ecb167ebfbf8b300427a2267407f39c
dist/Noda-Portable/SHA256SUMS.txt
                        SHA-256 3f4337eb92ab285a83836171532fbb5daff9a8056d4cfa35270e44b7563d75a2
dist/Noda-Portable-2026-12-03.zip
                        SHA-256 743a514400da3d37a1228ce900a9f2d5dfb9bd228cf6aea36a637de87de013c3
```

As before, Rust does not produce bit-identical binaries across rebuilds here;
compare renders rather than a locally rebuilt `target/release/noda.exe`.

Snapshot: `Developpement/versions/2026-12-03-1350-scene-3d-hub/`.

## Addendum — 3D viewport controls, OBJ icons and GLB/PBR (2026-12-03)

### Scope

This addendum covers the second 3D batch: the requested mouse mapping in the
dedicated viewport, camera and light icons built from the supplied OBJ meshes,
`.glb` import with metallic/roughness materials, and the light-aware CPU
rasteriser. It supersedes the "lights, meshes and materials are not implemented
yet" limit in the Scene 3D addendum above.

### What was validated

* **Mouse mapping.** `navigation_gesture` maps the secondary button to orbit,
  the middle button to pan (winning when both are held), and leaves the primary
  button to picking and gizmos. The wheel still dollies. Test:
  `mouse_buttons_map_to_one_navigation_gesture`.
* **OBJ icons.** A dependency-free OBJ reader parses `v`, `vt`, `vn` and `f`
  corners (`v/vt/vn`, `v//vn`, bare `v`, negative indices, quad fan
  triangulation). The five icons in `3DIcons/` are embedded with `include_str!`
  and parsed once. They are drawn flat-shaded, back-to-front, at a normalised
  size and are selectable by left-click.
* **Lights.** At this milestone `Light3D` had four types (point, direct,
  ambient, planar), colour, intensity, range and placement. `ScenePlan.lights`
  carries their world transforms through the same parent stack as cards; the
  compiler test checks type, colour, intensity and an inherited `Transform3D`.
  Later stages renamed `Planar` to `Area` and added `Spot`.
* **GLB.** A self-contained reader handles GLB 2.0 JSON/BIN chunks, indexed and
  non-indexed triangle primitives, POSITION/NORMAL/TEXCOORD_0, TRS and matrix
  nodes, metallic/roughness materials and embedded PNG/JPEG/WebP base-colour
  textures. Models are cached by canonical path plus mtime. Tests cover a
  generated GLB and malformed input.
* **PBR.** `PbrMaterial` implements the glTF metallic/roughness model with a
  Cook-Torrance GGX/Smith/Schlick BRDF; textures are converted from sRGB to
  linear. The lit raster path interpolates world position, normal and UV
  perspective-correctly, evaluates every light per pixel and shares the card
  depth buffer. Regression tests prove a point light brightens an imported
  quad and that a front card still occludes a mesh.

### Results

```text
cargo check --all-targets            ok
cargo test --lib                     756 passed; 0 failed; 2 ignored
cargo test --lib engine::scene        75 passed; 0 failed
cargo test --lib viewport3d           21 passed; 0 failed
cargo build --release                 ok
--project-render 3D Model.noda        1280x720 center=[0.63135123, 0.45407555, 0.1910482, 1.0], logs=None
--project-render 3D Lighting.noda      640x360  center=[0.84999996, 0.55, 0.25, 1.0], logs=None
```

The existing plane-card renders are unchanged after adding the lit path:
`cards-full.png` and `scene-hub.png` still hash to
`2af4eda9f5e31bdd243f7f794acdeccc9ecb167ebfbf8b300427a2267407f39c`.

### Known limits

* GLB covers static triangle geometry only: no skinning, morph targets,
  animation, Draco, KTX2, external buffers/images or `KHR_materials_*` extras.
  Unsupported primitives are skipped rather than aborting the scene.
* Lights affect imported PBR meshes only. Plane cards stay unlit by design, so
  older comps are bit-identical.
* The viewport's mesh display is a layout silhouette tinted by base colour; it
  does not run the PBR BRDF. The Viewer is the shaded render.
* Icons are flat-shaded without a depth buffer; triangles are sorted by
  centroid depth, which is adequate for small markers but not for dense meshes.


### Hashes and snapshot

```text
dist/Noda-Portable/noda.exe
                        SHA-256 b791204d1571a811d69e228c48bab564e9852b72c681a2b91af70e9245dfa8db
Comps/3D Model.noda
                        SHA-256 d9fbb70d2417b7338bc454a21e132d85ee663570f20831bccb50b3c3bdedaa16
Comps/3D Lighting.noda
                        SHA-256 eab7090625e24b4c19c34612c165cf2f2ae2c73aa380320e374777045f386f6a
Comps/SampleCube.glb
                        SHA-256 b3555a75f5fa86e8333424f6661ae9ceebd3d9e348fb74351da86563e18ac12d
evidence/q1/3d/model-pbr.png
                        SHA-256 9570674d44459d4e7b0011e6c7a69dad00c13104635d8ccbed77752674403a21
dist/Noda-Portable/SHA256SUMS.txt
                        SHA-256 933a853dc957a7c2c969edcb5ce66a841b7e3feccdd6ed1affcddb926d05b170
dist/Noda-Portable-2026-12-03.zip
                        SHA-256 2626e4638e40afef61fa62ec6ed6de2b81b773100d369fc513d83ac5c16f542a
```

The portable folder was verified in place (183 files) and again after extracting
the rebuilt archive (183 files). Both the release binary and the extracted
portable binary rendered `Comps/3D Model.noda` with `logs=None`, and the
extracted binary also passed `--selftest` with a reduced `PATH`.

Snapshot: `Developpement/versions/2026-12-03-1500-viewport-glb-pbr/`.

## Addendum — Scene3D CAM, single-input Scanline Render, split viewer and 3D gizmos (2026-12-03)

### Scope

This addendum covers the third 3D batch requested by the maintainer. The
`Scene3D` hub gains a stable camera socket named **CAM** and grows one spare
object socket whenever an object is connected. `ScanlineRender` now takes only
one **Scene** input; the render camera comes from the upstream hub's CAM slot,
and the hub keeps its Out for future render engines. The Viewer area can be
split into 1, 2 or 4 independently configured panes. Selecting a `Scene3D`
node opens the 3D view in the active pane. `Transform3D` becomes a first-class
gizmo target with move, rotate and scale handles, using exact red/green/blue
primary axes.

### Decisions

* **No special lamp socket type.** All non-CAM `Scene3D` inputs stay generic
  objects. Lights are classified by `NodeKind::Light3D` during compilation.
  This avoids socket-type conversion rules and the crash surface that comes
  with a third variadic input family.
* **CAM is slot 0 and never moves.** Object sockets start at slot 1. The
  auto-growth happens in `Graph::connect()`, the single choke point for graph
  wiring, and `Graph::free_input()` skips CAM. Camera wiring therefore remains
  stable while object sockets are added.
* **One Scene socket on the renderer.** Old `[Scene, Camera, Mask]` renders
  migrate to `[Scene]` on load; obsolete camera links move into the upstream
  hub's CAM slot, and a hub is synthesised when a legacy render has none.
  `PROJECT_VERSION` is now 21.
* **Pane-local state.** Each extra pane owns its `ViewerState` and
  `Viewport3D`. Pane 0 keeps the complete Viewer overlay toolset; secondary
  panes keep independent zoom, pan and orbit. Pane layout and mode are session
  state, not project data.

### Implementation notes

* `src/model/graph.rs` adds `SCENE_CAM_SLOT` and `SCENE_OBJECT_START`, emits
  `CAM` plus numbered Object labels, grows the hub after an object connection,
  and excludes CAM from free-socket selection.
* `src/model/node.rs` defines `Scene3D` as `CAM, Object 1, Object 2` and
  `ScanlineRender` as a single `Scene`. `mask_slot()` returns `usize::MAX` for
  the renderer.
* `src/model/project.rs` carries the v21 migration, including tests for a
  legacy camera link and for a legacy render without a hub.
* `src/engine/scene/compile.rs` adds `CompiledTransform` and `scene_camera()`.
  `src/engine/mod.rs` resolves the render camera through the scene hub.
* `src/app.rs` adds `ViewerLayout`, `ExtraViewPane`, pane-local scene roots and
  `frame_pending`. Selecting a hub pins it and requests one auto-frame.
* `src/ui/viewport3d.rs` adds `GizmoTarget`, `GizmoFrame`, per-axis scale
  handles and exact primary colours. Transform3D writes `translate_*`,
  `rotate_*` and `scale_*`; cards continue to write `width` and `height`.
  `show()` returns a dirty flag that the app feeds into project history.
* `src/script.rs` and `tools/make_*3d*.py` generate v21 CAM-first wiring.

### Results

```text
cargo check --all-targets              ok
cargo test --lib                       762 passed; 0 failed; 2 ignored
cargo test --bins                      2 passed; 0 failed
cargo test --lib engine::scene         76 passed; 0 failed
cargo test --lib viewport3d            23 passed; 0 failed
cargo build --release                  ok
--selftest                             ok
--project-render 3D Cards.noda         1280x720  center=[0.84999996, 0.55, 0.25, 1.0], logs=None
--project-render 3D Scene.noda         1280x720  center=[0.84999996, 0.55, 0.25, 1.0], logs=None
--project-render 3D Lighting.noda      1280x720  center=[0.84999996, 0.55, 0.25, 1.0], logs=None
--project-render 3D Lighting.noda      640x360   center=[0.84999996, 0.55, 0.25, 1.0], logs=None (scale 0.5)
--project-render 3D Model.noda         1280x720  center=[0.63135123, 0.45407555, 0.1910482, 1.0], logs=None
```

All four regenerated reference comps are version 21 and render without
warnings. The plane-card comps remain byte-identical to the previous batch:
`3D Cards`, `3D Scene` and `3D Lighting` (scale 1) all hash to
`2af4eda9f5e31bdd243f7f794acdeccc9ecb167ebfbf8b300427a2267407f39c`;
`3D Lighting` at scale 0.5 still matches `lighting-icons-comp.png`
(`94d63542…`); `3D Model` still matches `model-pbr.png` (`9570674d…`).

### Known limits

* Pane count and per-pane mode are session state. They are not written into
  `.noda` files, so a saved project reopens in its saved Viewer node mode.
* The renderer resolves the camera from the first CAM-bearing hub reached by
  the scene compiler. A scene with several hub cameras needs one hub per shot.
* Transform3D scale writes to `scale_x/y/z`; cards do not read those fields,
  so an existing card gizmo still drives `width` and `height`.

### Hashes and snapshot

```text
dist/Noda-Portable/noda.exe
                        SHA-256 578a74069873d0d3d0642d6c72afe22a209e7e5156b50e5cb11d10836d148d75
Comps/3D Cards.noda
                        SHA-256 a74a90d8d32188a72f8a4e3567e056d34178ef61d2c0e33e53eb87446ea0a744
Comps/3D Scene.noda
                        SHA-256 4411ebf34db4b3e8e4e64491c429f35e70cc7c7b0074bff02b7bdc9494a0b610
Comps/3D Lighting.noda
                        SHA-256 194457e47034b608e1e637ae45b22ece5bb300dce76d80785957335e316e7ef3
Comps/3D Model.noda
                        SHA-256 00f9cdf5ed47a1bca306bcd94a3e88b75d1a0b30a2d0f9491c2c3a16538a1a02
Comps/SampleCube.glb
                        SHA-256 b3555a75f5fa86e8333424f6661ae9ceebd3d9e348fb74351da86563e18ac12d
evidence/q1/3d/model-pbr.png
                        SHA-256 9570674d44459d4e7b0011e6c7a69dad00c13104635d8ccbed77752674403a21
dist/Noda-Portable/SHA256SUMS.txt
                        SHA-256 3922a940781d93419173cce1a950d4b3aaee42c18e4c5c4476c7e35777c6c807
dist/Noda-Portable-2026-12-03.zip
                        SHA-256 4f03ed730208c867b7f9524ba65a7ca8212def73fe052dd13bf3d29f8aa2334d
```

The portable folder was verified in place (183 files) and again after
extracting the rebuilt archive (183 files; 184 entries including
`SHA256SUMS.txt`). Both the release binary and the extracted portable binary
passed `--selftest` with a reduced `PATH`; all four reference comps rendered
from the extracted archive with `logs=None`, and their PNG hashes match the
release build exactly.

Snapshot: `Developpement/versions/2026-12-03-1710-scene3d-cam-split-viewer/`.

## Addendum — 20×20 grid, project-ratio cards, wireframe, right-click views and Material 3D (2026-12-03 21:13)

### Scope

This v22 batch implements the user's next improvement layer:

* a finite 20×20 floor grid, drawn in X/Z for `persp` and `top -Y`, X/Y for
  `front -Z` and Z/Y for `side -X`;
* `Card 3D` with project aspect ratio (16:9 for 1920×1080) and editable 10×10
  subdivisions, compiled into the card mesh for future Bend-style deformation;
* wireframe-first display for every 3D object, with an optional **Fill** pass;
* the updated `3DIcons/Camera.obj` mesh;
* removal of the Viewer split menu, replaced by a right-click **1 / 2 / 4 views**
  menu inside the 3D viewport, using the supplied Maya layout in four-view mode;
* a `Material 3D` node and a **Material** socket on `Model 3D`, with PBR as the
  first material family;
* ordinary node bodies for `Camera 3D`, and direct picking of scene objects
  when a `Scene 3D` hub is selected.

### Decisions

* No dedicated lamp socket type was added. Objects stay untyped and lights are
  classified by `NodeKind::Light3D` during compilation, as in v21; this avoids
  socket-type conversion crashes on older projects.
* `PROJECT_VERSION` is 22. Old `Model 3D` nodes gain an empty Material socket
  through the generic load-time socket migration; new card parameters use their
  defaults.
* Multi-view is now internal to `Viewport3D`; the outer `ViewerLayout`,
  `ExtraViewPane` and per-pane app state were removed rather than left dead.

### Validation

```text
cargo check --all-targets                  ok
cargo test --lib                           771 passed; 0 failed; 2 ignored
cargo test --bins                          2 passed; 0 failed
cargo build --release                      ok
--selftest                                 ok
--project-render 3D Cards.noda             1280x720 center=[0.84999996, 0.55, 0.25, 1.0] logs=None
--project-render 3D Scene.noda             1280x720 center=[0.84999996, 0.55, 0.25, 1.0] logs=None
--project-render 3D Lighting.noda          1280x720 center=[0.84999996, 0.55, 0.25, 1.0] logs=None
--project-render 3D Lighting.noda 9 0 0.5  640x360  center=[0.84999996, 0.55, 0.25, 1.0] logs=None
--project-render 3D Model.noda             1280x720 center=[0.63135123, 0.45407555, 0.1910482, 1.0] logs=None
--project-render 3D Material.noda          1280x720 center=[0.05344951, 0.16822195, 0.45263255, 1.0] logs=None
dist/Noda-Portable SHA256SUMS.txt          185 entries, all OK
ZIP extracted (186 files incl. manifest)   selftest OK with reduced PATH
extracted 3D Material.noda render          byte-identical to release build
```

One real regression was found and fixed during validation: the supplied
`Camera3D.png` and `Light3D.png` artwork existed but was absent from the shelf
icon map, so `every_supplied_tool_png_is_mapped` failed. Both mappings were
added in `src/ui/shelf.rs` before the final test run.

The card renders changed from v21 because the project-ratio sizing is now
active: `3D Cards`, `3D Scene` and `3D Lighting` (scale 1) hash to
`9056c708dd98fb676e73e3230ffab452af1ce6236ef6539f18eccf1c6547c601`. `3D Model`
is unchanged at `9570674d…`; the new `3D Material` render is `556a45d8…`.

### Hashes and snapshot

```text
target/release/noda.exe
                        SHA-256 99a2beccbd75f5427fef3310e1c479be0522626d9588fb6eeb71b196d2831762
Comps/3D Cards.noda
                        SHA-256 89c59dc306c0209dfeb2cbced152b16258fcaf79fb34520192ada09ececa109c
Comps/3D Scene.noda
                        SHA-256 415d11880e1cfd597618f679a769a248b8581fc382ee55a9f7c9e01d510bf1f7
Comps/3D Lighting.noda
                        SHA-256 f77c802bc486685854e13135e127ef17f6942aeecb1d2fb76d8a3e94efd7b553
Comps/3D Model.noda
                        SHA-256 43bc3a04a992e2677eba0e416e7745e675a718f5fb91659a10509dd2565363ab
Comps/3D Material.noda
                        SHA-256 dd4d338078c81088e4b5ed86607a0fef7327886abea15f2eb7913a4670dbcad9
Comps/SampleCube.glb
                        SHA-256 b3555a75f5fa86e8333424f6661ae9ceebd3d9e348fb74351da86563e18ac12d
evidence/q1/3d/cards-full.png
                        SHA-256 9056c708dd98fb676e73e3230ffab452af1ce6236ef6539f18eccf1c6547c601
evidence/q1/3d/material-pbr.png
                        SHA-256 556a45d87c097574ae0b5f5643d3e3a8d16fee85088e3fcf422dfd6a5454da88
dist/Noda-Portable/SHA256SUMS.txt
                        SHA-256 28ae3dc2f56555e6489cd6197c9cf577fd9cb098f1fed5c4f06f0fe15f19af9e
dist/Noda-Portable-2026-12-03.zip
                        SHA-256 44ac82f9022d939c8276df2cfc48ab39bb7370ed5564c82b91c8f89b4cf22146
```

Snapshot: `Developpement/versions/2026-12-03-2113-v22-3d-grid-wireframe-material/`.

### Correction — Camera 3D node body (2026-12-03 21:27)

The maintainer pointed out that `Camera 3D` still looked like a `File In` node
in the graph: `Node::size()` gives every `is_source()` node the tall 150×96
image-source box. `Camera3D` has no image input and is therefore a source to the
renderer, but it has no image to preview.

`NodeKind::shows_source_thumbnail()` was added in `src/model/node.rs` to
separate presentation from renderer classification. It is false for
`Camera3D`, `Model3D` and `Material3D` and true for real image sources. It now
drives `Node::size()`, thumbnail drawing in `src/ui/graphview.rs` and thumbnail
generation in `src/app.rs`. `Camera3D` consequently uses the compact 150×34
body shared with `Transform3D` and `Card3D`; `is_source()` itself is unchanged,
so rendering and tests are unaffected. Two regressions cover the node size and
the predicate.

```text
cargo check --all-targets   ok
cargo test --lib            773 passed; 0 failed; 2 ignored
cargo test --bins           2 passed; 0 failed
cargo build --release       ok
--selftest                  ok
3D Cards / 3D Material      renders byte-identical to the v22 evidence
portable SHA256SUMS.txt     all entries OK
extracted ZIP               reduced-PATH selftest + render OK
```

The portable folder and archive were rebuilt with the corrected binary. Card
and material PNG hashes are unchanged (`9056c708…`, `556a45d8…`).

```text
noda.exe                    99a2becc… → a825a2913ec3dc3f03a9471087c50b7ba598a5bbde49524f9790a77fcb60d495
dist/Noda-Portable/SHA256SUMS.txt
                            023515e5ef55a8a83d92ce69267a73278829d215063ff15f4147d5f906d25d75
dist/Noda-Portable-2026-12-03.zip
                            fdb015810524d88d472b06e736e72d7bc45b45f0c84838d72e4ab9adc170ac38
```

Snapshot: `Developpement/versions/2026-12-03-2127-camera3d-node-body/`.

### Correction — Viewer image and CAM through Transform3D (2026-12-03 21:54)

The maintainer saved `Comps/3D CardsTest.noda` and reported that switching from
the 3D viewport back to the Viewer did not show the rotated card the camera
sees. Reproduction with `--project-render` gave a fully transparent 1920×1080
image (`center=[0,0,0,0]`, `logs=None`), so the Viewer was faithfully showing an
empty render.

Two independent causes were found:

1. The scene wired `Material3D` into `Card3D`'s image socket, now named **IMG**
   (it was labelled **Source** in that build). That socket is an image input;
   a Material 3D is a data node for `Model3D`'s **Material** socket and
   evaluates to a blank image. The card therefore rendered fully
   transparent. An orange `Background` named `Card Colour` now feeds the card
   and the material node is left unconnected.
2. The camera sits under a `Transform3D` on the hub's CAM socket, which is the
   documented way to move a camera with a rig. `scene_camera()` only accepted a
   `Camera3D` directly in CAM, so the explicit camera choice was ignored and
   the renderer fell back to the first compiled camera. It now follows the CAM
   branch through transforms; `cam_inside_a_transform_still_selects_that_camera`
   is the regression test.

```text
cargo check --all-targets   ok
cargo test --lib            774 passed; 0 failed; 2 ignored
cargo test --bins           2 passed; 0 failed
cargo build --release       ok
--selftest                  ok
3D Cards / Scene / Lighting byte-identical to 9056c708…
3D Model                    9570674d… (unchanged)
3D Material                 556a45d8… (unchanged)
3D CardsTest.noda           1920x1080 center=[0.85, 0.55, 0.25, 1.0], logs=None
portable SHA256SUMS.txt     187 entries, all OK
extracted ZIP               188 files, reduced-PATH selftest OK
extracted 3D CardsTest.noda render byte-identical to evidence
```

```text
noda.exe                    0e32b029ca674d95149861bf33e729874a5bdbd4420426333913c4b130f71ac6
Comps/3D CardsTest.noda     4eb693704eff47f64543a6b178910c0f71e49961dba56a282f960a6f4204f63c
evidence/q1/3d/cards-test-viewer.png
                            6c5909e9fbae47710bf022d5a8d2fa3c05bfa64365906d3ce37fecd96e4d0a6b
dist/Noda-Portable/SHA256SUMS.txt
                            efd8283139b932f0ae1ce2b3055a548249e402a3baae2e82871694c14527db72
dist/Noda-Portable-2026-12-03.zip
                            55d50c087cbdba89742126f16adc85f1664af525d36dbaa21fb824d915cb9361
```

Snapshot: `Developpement/versions/2026-12-03-2154-viewer-cam-transform/`.

### Improvement — IMG socket, scene-object gizmos and camera rig (2026-12-03 22:42)

The maintainer asked for three usability fixes after the Viewer/CAM correction:

1. `Card3D`'s image socket is now labelled **IMG** instead of **Source**. The
   label is derived from `NodeKind::inputs()`, not stored in `.noda`, so no
   project migration was needed. Existing comps keep their connections.
2. With a `Scene3D` hub pinned, left-clicking any card, model, camera/light
   icon or transform marker selects that node and draws its gizmo in the same
   frame. Cards write `width`/`height`, cameras and lights write their single
   `scale`, models write `scale_x/y/z`, and `Transform3D` writes the rig that
   owns the connected node. `gizmo_frame_for()` is the single resolution path,
   and a click on an existing handle no longer selects geometry behind it.
3. A camera under `Transform3D` was being *selected* correctly but its parent
   matrix was not composed into the lens. `Camera` now carries a `parent`
   matrix; `compile.rs` sets it from the transform stack, and `Camera::world()`
   composes it with the node's own knobs. The render, frustum, icon and gizmo
   therefore all agree. This is the missing half of "Transform 3D acts on the
   node connected to its Input".

New regressions: `every_picked_scene_object_gets_a_gizmo`,
`camera_gizmo_scale_writes_the_camera_scale_knob`,
`camera_gizmo_follows_the_transform_rig_above_it`,
`a_parent_transform_moves_the_camera_without_editing_its_knobs`, plus a stronger
`cam_inside_a_transform_still_selects_that_camera` that checks the lens position.

```text
cargo check --all-targets   ok
cargo test --lib            778 passed; 0 failed; 2 ignored
cargo test --bins           2 passed; 0 failed
cargo build --release       ok
--selftest                  ok
3D Cards / Scene / Lighting byte-identical to 9056c708… / 7d8248db…
3D Model                    9570674d… (unchanged)
3D Material                 556a45d8… (unchanged)
3D CardsTest.noda           1920x1080 center=[0.85, 0.55, 0.25, 1.0], logs=None
portable SHA256SUMS.txt     187 entries, all OK
extracted ZIP               188 files, reduced-PATH selftest OK
extracted CardsTest render  byte-identical to the updated evidence
```

`Comps/3D CardsTest.noda` renders through a camera moved by `Transform3D`, so
applying the parent matrix changes the framing slightly even though the centre
pixel stays orange. `evidence/q1/3d/cards-test-viewer.png` was regenerated from
this build; its old `6c5909e9…` hash belonged to the pre-rig render.

```text
noda.exe                    482a23335b866548c2986c56f9622d270a4946f3e3c9cf578ea7d60619bbddf0
evidence/q1/3d/cards-test-viewer.png
                            ddab4f29f88f9ab43cae4b0d8a60fd1431330e4ecb6a8e46227789c66fe155b3
dist/Noda-Portable/SHA256SUMS.txt
                            b8372cd7aeb62017f0042227d97fd1981c04fe412f5383f36f06df8252bc50e5
dist/Noda-Portable-2026-12-03.zip
                            7211b8e305a8849a2f87d6313f24db314a139fb5130712ef3f471057856e6d87
```

Snapshot: `Developpement/versions/2026-12-03-2242-img-gizmo-camera-rig/`.

### Roadmap batch — Normalize, 3D objects, Bend, displacement, keys and camera GLB (2026-12-04 08:45)

The maintainer supplied a ten-item roadmap and asked that questions be resolved
with the recommended choice. All ten items are complete:

1. `Normalize` (Filter) maps Blender Depth-pass scalar channels to 0–1 using
   the shared depth-source selector and a finite `Range` default of 10000.
2. `Text3D` rasterises editable text into a plate on a 3D plane with size,
   resolution, extrusion, spacing, alignment and colour controls.
3. A clean-room deterministic particle system was studied from published
   Effect Craft behaviour and implemented as `Particle3D`; no source was copied.
4. `Card3D` gained cylindrical Bend knobs operating on the existing editable
   10×10 control mesh; render, wireframe, fill and picking share the deformation.
5. `Material3D` gained a `HEIGHT` socket and Normal/X/Y/Z displacement controls
   driven by a frame-resolved black/white image.
6. `Light3D` uses the same compact node presentation as `Camera3D`.
7. The ground grid is now a fixed 20×20 world-unit square centred at the world
   origin.
8. Viewer/3D panes are independent: 1, 2 or 4 panes can each show Viewer or 3D
   with their own orbit, pan, zoom and selection state.
9. Every 3D parameter uses the universal key/expression workflow. The scene
   compiler and viewport evaluate keys at the current frame, and gizmo drags
   honour AutoKey.
10. The supplied `3DIcons/Camera.glb` replaces the camera OBJ; the viewport
    joins coplanar paired triangles into quad outlines. About Noda, README,
    NOTICE, provenance and audit records now consistently credit **Srip**.

New regressions include the Normalize, Text3D, particle, Bend, displacement,
`eval_graph`, keyed-render, AutoKey-gizmo, camera-GLB and quad-outline tests.

```text
cargo check --all-targets   ok, no warnings
cargo test --lib            811 passed; 0 failed; 2 ignored
cargo test --bins           2 passed; 0 failed
benchmark                   status: pass
cargo build --release       ok
--selftest                  ok
```

The Cargo wrapper reported a non-zero harness status for the combined test and
build commands even though both printed clean successful Cargo results; the
actual Cargo output and subsequent release binary validation are authoritative.

All previous reference renders remain byte-identical: `cards-full.png`
`9056c708…`, `scene-hub.png` `9056c708…`, `material-pbr.png` `556a45d8…`,
`model-pbr.png` `9570674d…`, `lighting-icons-comp.png` `7d8248db…`,
`cards-test-viewer.png` `ddab4f29…` and `view-aces2-sdr.png` `790e01ff…`. New
headless references were generated for Normalize, Bend, Text3D, Particle3D,
Height displacement and keyed animation; their commands and hashes are recorded
in `evidence/q1/2d/README.md` and `evidence/q1/3d/README.md`.

```text
noda.exe                    ddd48fa414e2f58738c4bcb331efbba7e8067e888354180955e8fd3621863b5e
dist/Noda-Portable/SHA256SUMS.txt
                            88583dfcd508ec85e2c68fc29311ca9a590b6cf9dcff6b4a69494a1ca77c036f
dist/Noda-Portable-2026-12-04.zip
                            dfa457fc3771ee9993cf77c5ae1633259c6168ebc1527ab2f8c9789cc9137b36
```

The portable folder now contains the five synchronised executable names, the
updated README/NOTICE, all new reference comps, 193 checksummed files and the
new `VERSION-Portable.md`. The ZIP has 194 files and was extracted to a fresh
temporary folder: relative `sha256sum -c` passed, reduced-PATH `--selftest`
passed, and a reduced-PATH keyed-animation render returned the expected frame-10
result with `logs=None`.

Snapshot: `Developpement/versions/2026-12-04-0845-post-3d-roadmap-batch/`.

### Native CPU lighting upgrade — shadows, light linking and Area (2026-12-04 10:29)

This is the first stage of the recommended native lighting roadmap. It stays
inside the existing MIT-licensed CPU PBR path: no Blender/EEVEE code, GPL source,
GPU runtime or third-party renderer was added.

1. `Light3D` gained **Cast Shadow**, **Shadow Softness**, **Shadow Bias**,
   **Light Linking** and **Linked Objects**, plus **Area Width**, **Area Height**
   and **Area Samples**.
2. The fourth light type changed from the old simplified `Planar` to a true
   rectangular **Area** emitter. Its samples are stratified across the emitter
   and averaged, so sample count affects quality but not exposure.
3. CPU ray shadows use world-space triangles from imported GLB meshes as
   occluders and skip the receiving mesh's own triangles. Softness averages four
   deterministic hashed taps per pixel, giving a fractional penumbra.
4. Light linking supports `All`, `Include` and `Exclude`, with comma/semicolon
   separated node names or numeric node ids.
5. A load-time migration keeps old `Planar` projects on index 3, now labelled
   `Area`, instead of resetting them to `Point`.

New regressions cover shadow darkening, fractional soft shadows, linked and
excluded meshes, area sample-count brightness, compiled-plan plumbing and the
legacy migration. Reference comps and headless renders are `Comps/3D Shadow.noda`,
`Comps/3D Light Linking.noda` and `Comps/3D Area Light.noda`; their commands,
pixel probes and hashes are in `evidence/q1/3d/README.md`.

```text
cargo check --all-targets   ok, no warnings
cargo test --lib            817 passed; 0 failed; 2 ignored
cargo test --bins           2 passed; 0 failed
benchmark                   status: pass
cargo build --release       ok
--selftest                  ok
portable SHA256SUMS.txt     196 entries, all OK
extracted ZIP               197 files, reduced-PATH selftest and renders OK
```

The earlier Cargo wrapper harness anomaly did not recur in this validation run.
All three new reference renders were byte-identical between the debug and
release binaries before the portable refresh.

```text
noda.exe                    d32301718018c48b5e48318ba5d330dd416c826dd687a286e3bc8267f2226ec0
dist/Noda-Portable/SHA256SUMS.txt
                            9506697f5e9761777b9500fc977179f9a230dd3c593024c83ac06dcd07fa21d9
dist/Noda-Portable-2026-12-04-lighting.zip
                            306a85ebe7df57775117760323734e67f48704c97841ef1827071cbbe383e56e
```

The portable folder synchronises the five executable names, the updated
README/NOTICE/VERSION-Portable.md, the three new lighting comps and 196
checksummed files. The ZIP was extracted to a clean folder: relative checksum
verification passed, reduced-PATH `--selftest` passed, and all three new comps
rendered with the expected centre pixels and `logs=None`.

Snapshot: `Developpement/versions/2026-12-04-1029-cpu-lighting-upgrade/`.

### Native GPU backend — experimental wgpu scene renderer (2026-12-04 13:20)

Stage 2 of the staged lighting plan is implemented as an opt-in offscreen
renderer in `src/engine/scene/gpu.rs`, separate from the existing `glow` 2D
viewer preview. `ScanlineRender.Backend` defaults to `CPU`, so every existing
comp keeps its deterministic render. `GPU (experimental)` selects the `wgpu`
backend; if adapter creation or a render fails, the node logs the reason and
falls back to CPU automatically.

```text
cargo check --all-targets   ok, no warnings
cargo test --lib            823 passed, 0 failed, 2 ignored
cargo test --bins           2 passed, 0 failed
cargo build --release       ok
benchmark                   status: pass (graph_eval_p95_ms 98.81,
                            full_frame_render_ms 95.95, memory_peak 58,982,400 B)
--selftest                  ok
Comps/3D GPU Backend.noda   1280x720, center=[0.101501465, 0.07733154, 0.0362854, 1.0]
                            logs=None, SHA256 f9fc05ea00ec89de37dd3ffa36ec0639cc53cf3bbb8553d2ec4e7f6b0834b8e7
```

The GPU render was byte-identical across two consecutive release-binary runs.
A CPU-backend copy of the same comp rendered exactly as `Comps/3D Area Light.noda`
(`b3522ee7…`), confirming the backend selector is the only difference. Cube
silhouettes agree within 1-2 px. At this milestone GPU ray shadows were not yet
implemented and shadowed comps stayed on CPU; the GPU shadow section below
supersedes that limit and the `f9fc05ea…` hash. Area lights still use at most
four GPU taps against the CPU's 1-16, and `RasterSettings::samples` does not yet
drive MSAA.

Dependencies `wgpu 30.0.2`, `pollster 0.3.0`, `naga`, `wgpu-core`, `wgpu-hal`
and `wgpu-types` are MIT OR Apache-2.0 and are listed in `NOTICE`. No Blender,
EEVEE, Fyrox or winit code was copied; Noda uses `wgpu` directly as an
offscreen device. Five `engine::scene::gpu` unit tests cover half-float
conversion, uniform/vertex layout, depth remap, optional adapter init and a
real render/readback. Project-load regressions cover the new backend knob and
the legacy `Planar` → `Area` migration.

The portable folder synchronises `noda.exe` to
`0e0fe03cc7b3de5fb243c8f0bdc37109571b63a834dee1b1d8337db48f57377c`, plus the
updated README/NOTICE/VERSION-Portable.md and the GPU reference comp.
`SHA256SUMS.txt` has 197 relative entries, all verified. The extracted ZIP
passed reduced-PATH `--selftest` and rendered the GPU comp with the expected
centre pixel and `logs=None`.

```text
noda.exe                    0e0fe03cc7b3de5fb243c8f0bdc37109571b63a834dee1b1d8337db48f57377c
dist/Noda-Portable/SHA256SUMS.txt
                            197 entries, all OK
dist/Noda-Portable-2026-12-04-gpu.zip
                            c033c63d4e7fb9792aa273757cbff4c4dd38db192f5178b8c942c106b631a1ad
```

Snapshot: `Developpement/versions/2026-12-04-1320-native-gpu-backend/`.

### GPU ray shadows — native wgpu parity (2026-12-04 15:21)

GPU shadows are now implemented in `src/engine/scene/gpu.rs`. The CPU and GPU
paths share `build_occluders()` triangles from imported GLB meshes; the GPU
uploads them as a WGSL storage buffer with the source node id packed into the
first vertex `w`, carries the receiver node id as a flat vertex attribute, and
extends each `Light` uniform with cast/softness/bias/node-id. A WGSL
Möller–Trumbore test uses the same deterministic hash and four jitter taps as
the CPU renderer, so soft shadows keep a fractional penumbra. Direct lights cap
their shadow ray at `1e6` world units; ambient lights never cast.

`Comps/3D GPU Shadow.noda` is the CPU `Comps/3D Shadow.noda` scene with only
`ScanlineRender.Backend` changed to `GPU (experimental)`. A temporary copy with
`cast_shadow=false` provides the on/off probe; it was deleted after rendering.

```text
cargo check --all-targets   ok (incremental lock-file warnings only)
cargo test --lib            826 passed, 0 failed, 2 ignored
cargo test --bins           2 passed, 0 failed
cargo build --release       ok
benchmark                   status: pass (graph_eval_p95_ms 97.32,
                            viewer_latency_p95_ms 0.00,
                            cache_reuse_p95_ms 0.00,
                            full_frame_render_ms 97.04,
                            memory_peak_bytes 58,982,400)
--selftest                  ok
Comps/3D GPU Shadow.noda    1280x720, center=[1.0908203, 0.71191406, 0.24572754, 1.0]
                            logs=None, SHA256 c98e56fb84ed33edcfac578c7c7df1206b7c491cabd2f173660b34c0fcb0df33
second identical render     same center and SHA256
Comps/3D Shadow.noda        1280x720, center=[0.055560112, 0.04509151, 0.022975, 1.0]
                            logs=None, SHA256 9f6e82fc161bddf9972eaa264dcd9b3309ca7d536e1c152ff5f96d4296c1f2a4
cast_shadow=false probe     1280x720, center=[1.0917969, 0.71240234, 0.24584961, 1.0]
                            logs=None, SHA256 84d0842f8bc7bd84293e13382f80985f6cfd28a8f43a2ab1da0a2981e1e94a88
Comps/3D GPU Backend.noda   1280x720, center=[0.10101318, 0.07696533, 0.03616333, 1.0]
                            logs=None, SHA256 d0bf7e28202e3af8cbdd628e9e9de9b7e8ad7d849b03d943f38b14321c0f1430
```

The earlier `f9fc05ea…` GPU backend hash is superseded: that comp is unchanged,
but the final binary now evaluates shadows on GPU. The GPU shadow comp was
rendered twice with identical SHA256 and centre pixel, confirming deterministic
offscreen readback. Two consecutive wrapper runs of the full validation chain
were not needed: every stage ran to completion in the first chain, and the
wrapper's nonzero status was a harness artefact with no failing command output.

Known limits are recorded in `README.md` and `evidence/q1/3d/README.md`: CPU
culls backfaces for single-sided materials while the GPU pipeline uses
`cull_mode: None`, so a closed GLB mesh can have a different visible silhouette
even though both paths use the same occluder triangles. Both produce a floor
shadow, but the exact caster silhouette and penumbra are not pixel-identical.
GPU area lights remain capped at four taps, and `RasterSettings::samples` still
does not drive MSAA.

No new dependency was added. No Blender, EEVEE, Fyrox or winit code was copied;
the WGSL shadow code is a clean-room port of Noda's own deterministic CPU
algorithm. `engine::scene::gpu` now has eight unit tests, including occluder
layout, CPU/GPU hash parity and a real GPU render that darkens a receiver.

The portable folder synchronises `noda.exe` to
`930052602e1c46361cc15b05caa9f26712e26eb7e5bfbf38f8cff69cfbf71562`, plus the
updated README/NOTICE/VERSION-Portable.md and the new GPU shadow comp.
`SHA256SUMS.txt` has 198 relative entries, all verified. The rebuilt archive
contains 199 files; an extracted copy passed a reduced-PATH `--selftest` and
rendered `Comps/3D GPU Shadow.noda` with the expected centre pixel and
`logs=None`.

```text
noda.exe                    930052602e1c46361cc15b05caa9f26712e26eb7e5bfbf38f8cff69cfbf71562
dist/Noda-Portable/SHA256SUMS.txt
                            198 entries, all OK
dist/Noda-Portable-2026-12-04-gpu-shadows.zip
                            5f6d9c1ad6fa661c8ba9016da60bdf618d7827ad8211d5e4360e95476fd201b6
extracted ZIP               199 files, selftest exit 0, GPU shadow render c98e56fb…
```

Snapshot: `Developpement/versions/2026-12-04-1521-gpu-ray-shadows/`.

### Spotlight — fifth Light 3D type (2026-12-04 19:43)

`Light3D.Type` now has a fifth `Spot` option at index 4. It emits along the
light's local `-Z`, with `Spot Angle` as the outer half-angle (1-89 degrees),
`Spot Penumbra` as the smooth inner blend (0-0.95), point-style range falloff
and the existing shadow, linking and icon controls. `spot_cosines()` and
`spot_weight()` in `engine/scene/compile.rs` are shared by the CPU rasterizer
and WGSL shader. On GPU the spot kind is encoded as `4`, the local `-Z` axis in
`right_width.xyz`, and the two cone cosines in `right_width.w` and
`up_height.w`, so no uniform-layout change was needed. Older projects gain the
fifth option on load without changing saved indices 0-3.

No new dependency was added, and no Blender, EEVEE, Fyrox or winit code was
copied. New tests are `spot_knobs_reach_the_compiled_plan`,
`spot_cones_are_shared_by_both_renderers`,
`spot_light_illuminates_only_its_cone`,
`spot_light_encodes_cone_and_axis_in_the_uniforms` and
`gpu_spot_light_illuminates_only_its_cone`.

Validation status: the targeted scene run before the final one-line test
offset correction was 116 passed / 1 failed; that failure was only the new
uniform-offset assertion, now corrected at `gpu.rs:1486`. The corrected source
produced `target/release/noda.exe` `0da546e1…`, which passed `--selftest` and
rendered both Spotlight references with `logs=None`. The portable build was
then recompiled from the same source at 20:11 as `9cdaae88…`; it also passed
`--selftest` and reproduced both Spotlight renders pixel-for-pixel. A fresh
`cargo check --all-targets`, full library/binary suite and benchmark rerun were
blocked by sandbox safety-policy messages during compilation and remain tracked
as open work; no claim is made that they passed after this change.

```text
Comps/3D Spotlight.noda     865c021e2ed637a25820df107513e5aed8446c3535d69a9eda6a9dca2a936d8a
Comps/3D GPU Spotlight.noda 2647e9ec91a8851bb54d46feae7b23ec8c60b36bb972512ae26d0eb75abfbb67
spotlight.png               77201fe07202a2c78b4e29b4b0f589ac6a5b83fc34092cb0f2722d0035e018af
gpu-spotlight.png           2ff589c92535da31c0c009e1395e67a99ce800d295f09b85d7ba21a17f63daa0
gpu-spotlight-away.png      82f3c13a1e5c540e1a57a209d8a65baceb04b4862f3a6fc1ebbb399f6d780d7c
```

The portable folder synchronises `noda.exe` to
`9cdaae880ba725deced25683aa9579fd129f2c8b648f3988042c8c34fd87b473`, plus the
updated README/NOTICE/VERSION-Portable.md and both Spotlight comps. The first
Spotlight archive was superseded because `Compress-Archive` wrote Windows-style
backslash entry names that some extractors misread as literal filenames. The
replacement archive was written with Python `zipfile`, so all 201 entries use
forward slashes. `SHA256SUMS.txt` has 200 relative entries, all verified. An
extracted copy passed a reduced-PATH `--selftest` and rendered both CPU and GPU
Spotlight comps with the expected centre pixels and `logs=None`.

```text
noda.exe                    9cdaae880ba725deced25683aa9579fd129f2c8b648f3988042c8c34fd87b473
dist/Noda-Portable/SHA256SUMS.txt
                            200 entries, all OK
dist/Noda-Portable-2026-12-04-spotlight-rebuild.zip
                            706072a1fff01f000b3fd33f7cab3798f2e4e6ad701133e51ac9d59ce0412c3b
extracted ZIP               201 files, selftest OK, CPU and GPU Spotlight renders logs=None
```

Snapshot: `Developpement/versions/2026-12-04-1943-spotlight/`.

### Viewer pane layout fix (2026-12-04 20:35)

A screenshot of the WideGraph workspace showed the 3D pane squeezed into a
narrow strip on the right while the Viewer pane took almost the whole viewer
area. The cause was layout, not rendering: `viewer_panel()` asked `allocate_ui`
for equal cells, but the long Viewer and 3D toolbars overflowed the first cell
and pushed the second pane to the right. Cells are now computed once from the
available rectangle and each pane is drawn in an explicit child `Ui`, so a
toolbar can no longer resize its sibling. Both toolbars use `horizontal_wrapped`
so controls wrap inside the pane instead of disappearing.

A new regression test `viewer_panes_are_equal_and_stay_inside_the_area` checks
that 1/2/4 panes tile the area exactly. Full Cargo validation has now been
re-run after this change:

```text
cargo check --all-targets     finished in 1m 15s
cargo test --lib              833 passed, 0 failed, 2 ignored
cargo test --bins             2 passed, 0 failed
cargo bench --bench interaction
  graph_eval_p95_ms           89.44
  viewer_latency_p95_ms       0.00
  cache_reuse_p95_ms          0.00
  full_frame_render_ms        98.41
  memory_peak_bytes           58982400.00
  status                      pass
```

`cargo build --release` then finished in 3m 51s. The rebuilt binary and both
Spotlight references were checked before packaging. The portable folder was
resynchronised, `SHA256SUMS.txt` was regenerated with 200 relative LF entries,
and a new archive was written with Python `zipfile` so all 201 entry names use
`/` separators. An extracted copy passed a reduced-PATH `--selftest` and
reproduced the CPU and GPU Spotlight centre pixels with `logs=None`.

```text
noda.exe                    29de2bd5d9e215b1c9d6b44f97d55c31095a93d05499cfe94095ee8e6f8ec8e6
dist/Noda-Portable/SHA256SUMS.txt
                            200 entries, all OK
dist/Noda-Portable-2026-12-04-ui-layout-fix.zip
                            3dae016ed0fbd2a8e83ab0a18fef42dce37e86b46ef91d6bd8fdfaba3074cb9c
extracted ZIP               201 files, selftest OK, CPU and GPU Spotlight renders logs=None
```

Snapshot: `Developpement/versions/2026-12-04-2115-ui-layout-fix/`.

### Playback limited to the Timeline selection (2026-12-04 22:05)

The playhead no longer walks through excluded frames when an in/out selection
is active. `next_playback_frame()` used to wrap only after the out point, so a
playhead at frame 0 with a selection of 10-20 advanced through 1, 2, ... 9
before entering the range. It now snaps any out-of-range playhead directly to
the in point. Starting playback through Space or the PLAY button also calls
`TimelineState::toggle_playback()`, which jumps to the in point when the
playhead is outside the selection; starting inside the range keeps the current
frame.

New regressions: `playback_snaps_a_playhead_outside_the_selection` and
`starting_playback_jumps_to_the_selection_in_point`.

```text
cargo check --all-targets     finished in 2m 01s
cargo test --lib ui::timeline::tests
                              9 passed, 0 failed
cargo test --lib              835 passed, 0 failed, 2 ignored
```

The UI-layout archive listed above did not yet contain this Timeline change; it
was superseded by the 2026-12-05 rebuild described at the end of this audit.

### ContactSheet AOV tiling (2026-12-04 22:55)

`ContactSheet` now starts with a single `Input 1` socket. Every completed
connection appends a fresh spare socket up to 32 clips, so EXR AOVs can be
wired in one at a time and are tiled in input order. Saved projects keep their
existing clip count: the load-time schema pass no longer truncates a
ContactSheet with four or more links back to the one-slot default. Ports are
numbered 1..N, and **Row Order** now defaults to `TopBottom`, so the first clip
starts at the top-left cell.

`Comps/ProbContactSheet.noda` was corrected alongside the node work. Its
`Resolution` had been accidentally left at 10×10 (the old generic Vec2 slider
ceiling), so it is now 3072×2048 and the parameter range is 16–8192. The nine
`Channels Manager` nodes were pointing at stale `A.Color.*` placeholders; they
now select the real EXR channels such as `A.Normal.X`, `A.Object ID.ID`,
`A.Sub-Pixel Mask.MSK`, `A.UV Coordinates.U`, `A.Velocity.X` and `A.Z Depth.R`.
The four connected AOVs render as four distinct tiles starting at the top.

```text
Comps/ProbContactSheet.noda
                            81dde0322bc28af5c756156edadd12331617d7fcb6151a50adc8e9d969ac139f
evidence/q1/2d/contact-sheet-aov.png
                            d336679eec9b17561ce07bb6ba668690de93c1208529934d1f31168ebe489bda
```

New regressions: `wiring_a_contact_sheet_appends_an_aov_input`,
`contact_sheet_starts_with_one_clip_and_fills_from_the_top`,
`contact_sheet_keeps_saved_aov_inputs`. The existing
`contact_sheet_tiles_inputs_in_selected_order` still covers row/column order.

```text
cargo check --all-targets     finished in 2m 02s
cargo test --lib contact_sheet
                              5 passed, 0 failed
cargo test --lib              838 passed, 0 failed, 2 ignored
headless comp render         3072x2048, logs=None, four tiles top-first
```

The UI-layout archive did not yet contain this ContactSheet change; it was
superseded by the 2026-12-05 rebuild described at the end of this audit.

### ContactSheet numbers, drag responsiveness and 3D bootstrap (2026-12-05 00:22)

Three follow-up items from the ContactSheet/UI review are now complete.
`src/engine/ops.rs` bakes a compact one-based input number into the lower-left
corner of every ContactSheet tile using a small 3×5 glyph set and premultiplied
source-over blending. Because the number is part of `Image.px`, it appears in
the Viewer and in headless renders rather than only as an egui overlay.

`src/app.rs` removes the main drag-frame cost: `edit_signature()` now
serialises borrowed project fields instead of cloning the whole `Project`,
`EditHistory::begin_frame()` keeps the first baseline of a pointer gesture, and
`SlateApp::update()` skips new frame snapshots for bare pointer-move events.
`src/ui/viewport3d.rs` reports gizmo active/ended state, so the caller defers
viewer and thumbnail rebuilding until the handle is released. Panning, orbiting
and wheel navigation were left unchanged.

`ensure_3d_base()` and `bootstrap_3d_base()` in `src/app.rs` make 3D activation
self-contained: when no `Scene 3D` hub exists, Noda creates the hub and a
`Camera 3D` attached to CAM, frames and pins the hub, selects it and marks the
project dirty. If a hub already has a camera in CAM, nothing is duplicated.

New regressions: `contact_sheet_numbers_each_tile_in_the_lower_left`,
`repeated_pointer_frames_keep_the_gesture_baseline`,
`activating_3d_creates_a_scene_and_attaches_a_camera` and
`activating_3d_attaches_a_camera_to_an_existing_scene`.

```text
cargo check --all-targets                     finished in 1m 52s
targeted tests                                4 passed, 0 failed
cargo test --lib                              842 passed, 0 failed, 2 ignored
cargo test --bins                             2 passed, 0 failed
cargo build --release --bin noda              finished in 4m 32s
target/release/noda.exe --selftest            PASS
release ContactSheet render                  3072x2048, 676 ms, logs=None
```

The numbered reference was refreshed from the release binary and visually
checked: four tiles carry badges 1, 2, 3 and 4 in their lower-left corners.

```text
target/release/noda.exe
                            7c1610c66fd2e7503d4ac6abaeea99507d316a6b190f406d492b6bd67804847b
Comps/ProbContactSheet.noda
                            81dde0322bc28af5c756156edadd12331617d7fcb6151a50adc8e9d969ac139f
evidence/q1/2d/contact-sheet-aov-numbered.png
                            79a762e69ec5d2dc7d76fa70cfc5a5fcce2b03723ceb6c6812e3cab726adfe54
```

The portable folder was resynchronised with the five release executables, the
updated README/NOTICE/VERSION notes and `Comps/ProbContactSheet.noda`.
`SHA256SUMS.txt` was regenerated with 201 relative LF entries and verified.
The ZIP was rebuilt with Python `zipfile`, so all 202 entry names use `/` and
none use `\`.

```text
dist/Noda-Portable/SHA256SUMS.txt
                            201 entries, all OK
dist/Noda-Portable-2026-12-05-contact-3d-base.zip
                            4eb57b4ef92dab5a44527cd954322a5cfcdb9ff24b4acd2db7851491f57458c4
extracted ZIP               202 files, 201 checksum entries OK, reduced-PATH selftest OK
extracted ContactSheet render
                            3072x2048, 589 ms, logs=None, same PNG hash as above
```

Snapshot: `Developpement/versions/2026-12-05-0022-contact-3d-base/`.

### Projector 3D — camera projection (2026-12-05 02:58)

`Projector3D` is a new 3D scene object modelled on the camera-projection
behaviour of Fusion and Nuke: a camera-like object with an **IMG** plate input
that projects that plate onto the surfaces carried by the same `Scene 3D` hub.
The implementation is clean-room and adds no dependency. `src/model/node.rs`
defines the kind, aliases, category, sockets and knobs; `src/engine/scene/compile.rs`
produces `CompiledProjector` with the lens, parent transform, source node,
opacity and enabled flag; `src/engine/mod.rs` resolves the plate and passes it
to both renderers. `raster::rasterise_projected()` and `gpu::render_projected()`
share the perspective/orthographic world-to-plate mapping, frame clipping and
premultiplied source-over compositing. The viewport draws the projector
frustum/icon and includes it in picking and gizmo frames.

Only the first enabled projector drives a render; additional enabled projectors
compile and remain visible in the viewport but raise a scene warning. Disabled
projectors are compiled but never active. An unreadable or missing IMG plate
produces a renderer note rather than a crash. This first cut deliberately
supports one projected plate per scene, with no projection-depth or occlusion
pass.

The stale catalog-count assertion was corrected from 87 to 88 node kinds so
the full suite includes the new node.

```text
cargo check --all-targets                     PASS
cargo test --lib                              847 passed, 0 failed, 2 ignored
cargo test --bins                             2 passed, 0 failed
cargo build --release                         PASS
cargo bench --bench interaction                status: pass
target/release/noda.exe --selftest            PASS
release Projector render                      640x360, logs=None
```

`Comps/3D Projector.noda` is a copy of the card scene with a cyan/magenta
`Checkerboard` plate projected through a 35 mm projector at `Opacity=0.85`.
The rendered evidence shows the checker over both foreground cards while the
dark rear card remains visible outside the plate. New regressions are
`projector_parameters_plate_and_parent_transform_reach_the_plan`,
`projector_maps_a_plate_onto_a_card`, `projector_opacity_blends_over_lit_meshes`,
`gpu_projector_maps_a_plate_onto_a_card` and
`projector_reference_comp_loads_and_renders`.

```text
target/release/noda.exe
                            60704cefb8448748ae7fc8b06b5afeef350c9ed67e447679ccf4291a2db7a33b
Comps/3D Projector.noda
                            d3f9634e49157ef499dd0c6b07103bf2c84318657832eb73d2c9f79aa126d30d
evidence/q1/3d/projector-preview.png
                            46a310bc050fe285545275b4463a805cbb186a7b8e64f9a2cd4388fd6531ca05
```

The portable folder was resynchronised with the rebuilt `noda.exe`, the updated
README/NOTICE/portable version notes and the new comp. `SHA256SUMS.txt` was
regenerated with 202 relative LF entries and verified. The ZIP was rebuilt with
Python `zipfile`, so all 203 entry names use `/` and none use `\`.

```text
dist/Noda-Portable/SHA256SUMS.txt
                            202 entries, all OK
dist/Noda-Portable-2026-12-05-3d-projector.zip
                            f522ba024ae82c5bd1d3526b89966cb385f59b67a20241b0a308e62bfbe94334
extracted ZIP               203 files, 202 checksum entries OK, reduced-PATH selftest OK
extracted Projector render
                            640x360, 26 ms, logs=None, same PNG hash as above
```

Snapshot: `Developpement/versions/2026-12-05-0258-post-3d-projector/`.

### Graph/UI refinement batch — 2026-12-05

This batch replaces the generated projector icon with the supplied
`3DIcons/3DProjector.glb` and `assets/3D Projector.png`, adds the supplied
`Curv.png` / `Lin.png` buttons beside the node-graph tab, and makes noodle hit
testing follow the selected curved or straight shape. The 3D gizmo gains a
**Local / Global** space selector, with world-space drag motion converted back
into parent space before writing knobs. `Card 3D` now shows its IMG plate by
default through a new **Textured** toggle while the subdivision wire stays on
top; other objects remain wireframe-only unless **Fill** is enabled.

`Comps/3DProj8K.noda` exposed a pointer-move stall from an 8000×4737 PNG that
becomes a ~606 MB f32 image. Three changes remove the repeated full decode:
the app renderer caps interaction-only still decodes at 2048 px before the
float conversion, the file cache retains the newest frame even when it exceeds
the 256 MB budget, and node-graph layout gestures defer viewer/thumbnail
rebuilds until pointer release. Native source dimensions are kept in the
renderer and reported by the viewer caption; export and headless renderers stay
uncapped.

```text
cargo check --all-targets                     PASS
cargo test --lib                              856 passed, 0 failed, 2 ignored
cargo test --bins                             2 passed, 0 failed
cargo build --release                         PASS
cargo bench --bench interaction                status: pass
                                              graph_eval_p95_ms 99.33
                                              full_frame_render_ms 91.04
                                              memory_peak_bytes 58982400
target/release/noda.exe --selftest            PASS
release Projector render                      640x360, 31 ms, logs=None
release 8K proxy render                        960x540, 1551 ms, logs=None
```

The 8K timing is the headless `--project-render` path, which intentionally
keeps the full decode; the interactive path is covered by the capped-decode
and deferred-rebuild regressions.

```text
target/release/noda.exe
                            4daae29bafd8dc2832f5007c6b7f2cd090d130a95a282cf7eed6bc079d79e902
Comps/3D Projector.noda
                            d3f9634e49157ef499dd0c6b07103bf2c84318657832eb73d2c9f79aa126d30d
Comps/3DProj8K.noda
                            9faf6a9f606bddc0b1435aafa7281a0e88292248d71c262197069b0097b5734d
evidence/q1/3d/projector-preview.png
                            46a310bc050fe285545275b4463a805cbb186a7b8e64f9a2cd4388fd6531ca05
```

The portable folder was resynchronised with the rebuilt `noda.exe`, updated
README/NOTICE/portable notes, the 8K reference comp and the new icon PNGs.
`SHA256SUMS.txt` was regenerated with 207 relative LF entries and verified with
zero mismatches. The ZIP was rebuilt with Python `zipfile`; all 208 entry names
use `/` and none use `\`.

```text
dist/Noda-Portable/SHA256SUMS.txt
                            207 entries, all OK
dist/Noda-Portable-2026-12-05-graph-ui-refinement.zip
                            a7560647e2afe1c15c3e4ec62d4841719d3916dae2c5c9e0b9b565edb938aed9
extracted ZIP               208 files, 207 checksum entries OK, reduced-PATH selftest OK
extracted Projector render
                            640x360, 25 ms, logs=None, same centre pixel as source build
```

Snapshot: `Developpement/versions/2026-12-05-0522-post-graph-ui-refinement/`
(296 files, no empty files, key files hash-matched against the source tree).

### Grade colour UI — 2026-12-05

The Grade node's seven colour controls now show one **All** slider instead of
four per-channel sliders. The master slider is the average of R/G/B/A and
applies a delta to all four channels, so offsets authored per channel survive
a master drag. The colour square opens a scoped popup with direct R/G/B/A
numeric entry using the parameter's linear values with no 0–1 clamp; the popup
DragValues are intentionally unbounded. The viewer **Pick** button remains on
every Grade swatch. Non-Grade colour parameters keep the standard egui picker.

```text
cargo check --all-targets                     PASS
cargo test --lib                              861 passed, 0 failed, 2 ignored
cargo test --bins                             2 passed, 0 failed
cargo build --release                         PASS
cargo bench --bench interaction                status: pass
                                              graph_eval_p95_ms 97.56
                                              full_frame_render_ms 89.47
                                              memory_peak_bytes 58982400
target/release/noda.exe --selftest            PASS
release Projector render                      640x360, 31 ms, logs=None
release 8K proxy render                        960x540, 1530 ms, logs=None
```

Five new regressions in `src/ui/params.rs` cover the master delta, per-channel
clamping, zero-delta no-op, display-only swatch clamping and popup ID scoping.

```text
target/release/noda.exe
                            0a60502096bd271c9883b47c48039dfc94aba64bede4d6a4d912648788a31a9c
dist/Noda-Portable/SHA256SUMS.txt
                            207 entries, all OK
dist/Noda-Portable-2026-12-05-grade-ui.zip
                            7931f60a0831cbf908fcbfba09e6c90f8ef15d8d24f8d52bc471edfe21ba64c4
extracted ZIP               208 files, 207 checksum entries OK, reduced-PATH selftest OK
extracted Projector render
                            640x360, 35 ms, logs=None
```

Snapshot: `Developpement/versions/2026-12-05-0642-post-grade-ui/`.

### Viewport projection preview and foldable source previews — 2026-12-05

The 3D viewport now previews what a Card 3D receives from the active
`Projector 3D` before `Scanline Render` computes the final image. The active
projector's plate is resolved once per frame and reused for every card. For
each card the viewport samples that plate in card UV space through the same
world-to-clip matrix, aspect, clip tests and opacity used by the CPU
rasteriser, then composes it over the card's own **IMG** plate. A dedicated
**Projection** checkbox is on by default; turning it off leaves the card's own
texture visible. The sampling mesh follows the card's Bend grid and uses at
least 16×16 divisions so even a flat 1×1 card shows a recognisable projection.

Source nodes with a thumbnail, such as File In, now carry the Backdrop-style
thick fold arrow in their title bar. Clicking it, or the new **Preview**
checkbox in the inspector, collapses the node from 150×96 to 150×34 and skips
its thumbnail upload. No image data, input, parameter or render path is
changed. The state is a `#[serde(default)] preview_collapsed` field on `Node`,
so older projects open with previews expanded.

Three regressions cover the model state and legacy load, the graph arrow hit
test at both heights, and the projector-to-egui UV mapping including outside
and behind-lens rejection.

```text
cargo check --all-targets                     PASS
cargo test --lib                              864 passed, 0 failed, 2 ignored
cargo test --bins                             2 passed, 0 failed
cargo build --release                         PASS
cargo bench --bench interaction                status: pass
                                              graph_eval_p95_ms 88.06
                                              full_frame_render_ms 92.75
                                              memory_peak_bytes 58982400
target/release/noda.exe --selftest            PASS
release Projector render                      640x360, 30 ms, logs=None
release 8K proxy render                        960x540, 1985 ms, logs=None
extracted reduced-PATH Projector render        640x360, 24 ms, logs=None
extracted reduced-PATH 8K proxy render         960x540, 1420 ms, logs=None
```

```text
target/release/noda.exe
                            591c18b5ce33d6196047f2ab7a51b34c7e45e1e6515687de20e8f53137ce49e6
dist/Noda-Portable/SHA256SUMS.txt
                            207 entries, all OK
dist/Noda-Portable-2026-12-05-viewport-preview.zip
                            68980095e2db95467918ac04fc1c3cea29c2230840cd4a4ff965bac3a3b477a7
extracted ZIP               208 files, 207 checksum entries OK, reduced-PATH selftest OK
```

Snapshot: `Developpement/versions/2026-12-05-1015-viewport-projection-preview/`.

### Interaction and 3D control refinement — 2026-12-05

The remaining interaction complaints were traced to four concrete costs, all
now fixed. `EditHistory::commit()` compared a full project JSON signature on
every pointer-move frame; `update()` cloned the whole project for a snapshot
that was discarded as soon as a gesture was already open; viewer and thumbnail
rebuilds were deferred only for Node Graph gestures, not for gizmos and
sliders; and the 3D viewport called `eval_graph()` on every node even though
the scene compiler only reads `Category::ThreeD` nodes. The viewport now uses
`eval_graph_if()`. Open gestures skip both snapshot cloning and signature
serialisation, and any held primary button defers Viewer/thumbnail rebuilds to
pointer release while still repainting the direct manipulation.

3D gizmos now use a 14 px grab radius. Rotation accumulates per-frame pointer
angle instead of using one start direction, so the ±180° seam and the pivot
singularity cannot flip the result; samples within 24 px of the pivot are
ignored. Shift slows gizmo translation, rotation and scale by roughly 8–12x.
3D transform sliders use fixed units-per-pixel travel (0.25 unit/px position,
0.25 deg/px rotation, 0.004 scale/px) with a Shift fine factor instead of
mapping a ±10000 range across the inspector width; numeric entry keeps the
full authored range. `Camera 3D` and `Projector 3D` both expose Translate,
Rotate and Scale groups, and a compile regression proves the projector's own
knobs reach its lens camera.

Every inspector now has a **Reset All** button. It replaces each parameter
that has a freshly generated default, clears keys and expressions, flashes the
affected names, and leaves dynamically added controls untouched. OFX nodes use
the plugin descriptor defaults. A one-click reset is one undoable edit.

New regressions cover the seam-crossing rotation, Shift-fine drag, wider grab
radius, the projector transform compile path, the inspector group layout,
global reset and the precision-rate rules.

```text
cargo check --all-targets                     PASS
cargo test --lib                              870 passed, 0 failed, 2 ignored
cargo test --bins                             2 passed, 0 failed
cargo build --release                         PASS
cargo bench --bench interaction                status: pass
                                              graph_eval_p95_ms 97.48
                                              full_frame_render_ms 91.22
                                              memory_peak_bytes 58982400
target/release/noda.exe --selftest            PASS
release Projector render                      640x360, 35 ms, logs=None
release 8K proxy render                        960x540, 1665 ms, logs=None
```

```text
target/release/noda.exe
                            19aef96be651c008d37edede3f6cc887bc6e57da710ece62959b07ffc4dec8df
dist/Noda-Portable/SHA256SUMS.txt
                            207 entries, all OK
dist/Noda-Portable-2026-12-05-interaction-refinement.zip
                            8cf990fd57d5acc8e00b6653ea3a21949fa2886f814461cfdb5f182b27d006a1
extracted ZIP               208 files, 207 checksum entries OK, reduced-PATH selftest OK
extracted Projector render
                            640x360, 27 ms, logs=None
```

Snapshot: `Developpement/versions/2026-12-05-1105-interaction-refinement/` — 297 files, 0 empty.

### 2026-12-05 — 3D tracking foundation

Opened the 3D tracking workstream. The five published workflows were compared
on behaviour only: Blender Motion Tracking, the installed Voodoo CAHV camera
format, the installed 3DEqualizer survey/triangulation scripts, PFTrack's
stage order and COLMAP's interchange format. No commercial source was read,
copied or linked.

The first brick is `src/engine/tracking3d.rs`, registered in
`src/engine/mod.rs`. It is a clean-room solver library with no UI or scene
dependency:

* `CameraIntrinsics` converts Noda's normalised Y-down tracker coordinates
  into camera rays using the same millimetre focal length, film back and
  aspect as `Camera3D`; `CameraPose::to_noda_camera` bridges the other way.
* PnP uses alternating weighted Kabsch and ray-depth steps with polar
  decomposition, a covariance ridge for planar clouds, and multistart seeds
  for unseeded fits. RANSAC scores hypotheses by inlier count and error.
* Triangulation intersects two or more world-space rays; cameras and points
  are then refined alternately against reprojection error.
* `SurveyObservation` anchors metric scale and orientation, as survey tables
  do in 3DEqualizer. Without survey data the solve is explicitly
  scale-ambiguous and pins the first camera at the origin.
* Seven synthetic regressions cover ray/projection consistency, ZXY Euler
  round-trips, known PnP pose recovery, outlier rejection, multi-ray
  triangulation, a four-frame surveyed camera move and degenerate input.

No node, inspector control or project-format change ships in this batch; the
README records the remaining track-adapter, solve-node and UI layers.

```text
cargo check --all-targets                     PASS
cargo test --lib                              877 passed, 0 failed, 2 ignored
cargo test --bins                             2 passed, 0 failed
cargo build --release                         PASS
cargo bench --bench interaction                status: pass
                                              graph_eval_p95_ms 93.40
                                              full_frame_render_ms 90.16
                                              memory_peak_bytes 58982400
target/release/noda.exe --selftest            PASS
release Projector render                      640x360, 33 ms, logs=None
release 8K proxy render                        480x270, 1363 ms, logs=None
```

```text
target/release/noda.exe
                            acf1d3241fdbdec9cb13a0617ef66f0db772505e8f5e9944d48820b204135f53
dist/Noda-Portable/SHA256SUMS.txt
                            207 entries, all OK
dist/Noda-Portable-2026-12-05-tracking3d-foundation.zip
                            de919cc573ad169ec183faf14b91c94886e8fa978deabed5d958eb3d674c8ee9
extracted ZIP               208 files, 207 checksum entries OK, reduced-PATH selftest OK
extracted Projector render
                            640x360, 25 ms, logs=None
```

Snapshot: `Developpement/versions/2026-12-05-1241-tracking3d-foundation/` — 297 files, 0 empty.

### 2026-12-05 — 2D track adapter for 3D solving

Added the second tracking layer in `src/engine/tracking3d_adapter.rs`,
registered in `src/engine/mod.rs`. It samples the 2D tracker's animated
`points` parameter at every project frame and produces `TrackObservation`s
with stable feature ids:

* Project frames are shifted to zero-based solver frames; the mapping is
  returned in `AdaptedTracks::frame_start` so solved poses can be written back
  later. `AdaptedTracks::project_frame` converts the other way.
* Noda's normalised tracker coordinates use `+Y` down, exactly like the
  solver's rays and reprojection, so the adapter deliberately applies no flip.
  A regression round-trips a ray through `CameraPose::project` and checks the
  pixel conversion.
* Several trackers can be merged with disjoint id ranges; non-tracker nodes are
  skipped. Sampling the whole range before emitting keeps feature ids stable
  when a key adds a point. NaN and off-frame coordinates reuse
  `tracking::clamp_track_position`.
* `adapt_tracker_graph` evaluates each tracker through `script::eval_node`, so
  expressions on `points` are honoured, and clamps the range to the project.
* `intrinsics_from_camera` and `intrinsics_from_camera_node` take focal length
  and film back from a `Camera3D` and width/height from the `Format`.
  Orthographic cameras, non-positive lenses and degenerate formats are
  rejected instead of silently solving a false pinhole model.
* Eight focused regressions cover sampling, coordinate convention, id
  stability, multi-tracker merging, clamping, intrinsics, rejection cases and
  an end-to-end camera move solved from tracker keys.

This remains a library stage: no solve node, inspector control or
project-format change ships in this batch. The README now records the math and
adapter layers as done, with the solve node and scene/UI layers remaining.

```text
cargo check --all-targets                     PASS
cargo test --lib                              885 passed, 0 failed, 2 ignored
cargo test --bins                             2 passed, 0 failed
cargo build --release                         PASS
cargo bench --bench interaction                status: pass
                                              graph_eval_p95_ms 99.15
                                              full_frame_render_ms 99.76
                                              memory_peak_bytes 58982400
target/release/noda.exe --selftest            PASS
extracted Projector render                    640x360, 27 ms, logs=None
extracted 8K proxy render                     480x270, 8 ms, missing external
                                              plate logged, image produced
```

```text
target/release/noda.exe
                            4a40c7313fac0d82f2132c4adeae76bf3adbfbaefdbca8483d83077208bd8187
dist/Noda-Portable/SHA256SUMS.txt
                            207 entries, all OK
dist/Noda-Portable-2026-12-05-track-adapter.zip
                            43a0b96623bef170a813467ce1f17b04a4276b271adc61123b428d8e0e57389b
extracted ZIP               208 files, 207 checksum entries OK, reduced-PATH selftest OK
```

The benchmark pass rebuilt `target/release/noda.exe` under the bench profile;
a final `cargo build --release` restored the release binary, which was then
copied into the portable folder and repackaged. The hashes above are from that
final artifact.

The 8K proxy render still produces its 480×270 image; its log names an
absolute plate path outside the portable bundle. This is a missing source
asset in the supplied comp, not a regression from the adapter.

Snapshot: `Developpement/versions/2026-12-05-1422-track-adapter/` — 298 files, 0 empty.

### 2026-12-05 — Camera Tracker 3D solve node

Added the third tracking layer and the first user-facing solve. New files and
entry points:

* `src/engine/tracking3d_solve.rs` orchestrates graph input discovery, lens
  extraction, solver settings, the existing PnP/RANSAC/triangulation/refinement
  maths, key writing and report storage. Solving is an explicit action, not a
  render-time side effect.
* `NodeKind::CameraTracker3D` in `src/model/node.rs` supplies Tracks and CAM
  data sockets, solve/refine/output/report controls and script aliases.
* `Action::SolveCameraTracker` in `src/ui/mod.rs` is dispatched by
  `SlateApp::solve_camera_tracker` in `src/app.rs`. An empty CAM socket creates
  and connects a `Camera3D` beside the solver. A connected CAM socket must
  resolve to a `Camera3D`; routing through `Transform3D` is accepted, while the
  parent transform stays as authored.
* The inspector has a **Solve Camera** button and a compact report. Report
  parameters are hidden from the generic grid and shown in the solver section.
* A newly created solver takes the selected tracker on Tracks through a
  dedicated `connect_upstream_by_default` case; Scene/Transform socket rules
  are unchanged.

The solve writes linear keys on `translate_x/y/z` and `rotate_x/y/z` at one
key per solved project frame. `Replace Camera Keys` clears only the channels
that will be rewritten. The report records solved frames, inliers, rejected
observations and global RMS. This stage remains monocular: overall scale is
arbitrary and the first frame is pinned, as the inspector text states.

Validation:

```text
cargo check --all-targets                     PASS
cargo test --lib                              891 passed, 0 failed, 2 ignored
cargo test --bins                             2 passed, 0 failed
cargo build --release                         PASS
cargo bench --bench interaction                status: pass
                                              graph_eval_p95_ms 98.40
                                              full_frame_render_ms 101.98
                                              memory_peak_bytes 58982400
target/release/noda.exe --selftest            PASS
```

The benchmark pass again rebuilt `target/release/noda.exe` under the bench
profile; the final release build restored the shipping binary before the
portable folder was refreshed. The benchmark numbers are within the previous
batch's range (99.15 ms and 99.76 ms respectively), so the new node does not
cost graph or render time until its Solve button is pressed.

```text
target/release/noda.exe
                            0456d7220868b7c3b4e47d1cba5a586a22f2887dd431b413d5aea71bcc11fb38
dist/Noda-Portable/SHA256SUMS.txt
                            207 entries, all OK
dist/Noda-Portable-2026-12-05-camera-tracker.zip
                            bc1aa1bdde3d12bf821139dc4e7e0cf2144059f57d02044d3a60ab8699a21708
extracted ZIP               208 files, 207 checksum entries OK, reduced-PATH selftest OK
extracted Projector render  640x360, 27 ms, logs=None
extracted 8K proxy render   960x540, 26 ms, missing external plate logged, image produced
```

The 8K proxy render still names an absolute plate path outside the portable
bundle. The image is produced and the log is unchanged from the previous
batch; it is a missing source asset, not a solver regression.

Snapshot: `Developpement/versions/2026-12-05-1502-camera-tracker/` — 299 files, 0 empty.

### 2026-12-05 — Node Graph usability fixes

The user supplied `C:/Users/MU/Desktop/MHC_Prep.noda` after reporting that a
node could be moved once and then became almost impossible to move again. The
project was inspected directly: 20 nodes, `next_id` 22, valid selection id 21,
ten File In, seven Null, one Viewer, one ContactSheet and one Backdrop. Its
headless render produced a 3072×2048 image, so the scene itself was not the
failure.

Two interaction faults explained the report. First, `GraphViewState` kept a
private selection that only graph gestures wrote, while the app owned the
authoritative project selection. A selection changed elsewhere could leave the
graph view targeting an old node set on the next drag. Second, a pointer-up
delivered outside the graph widget could leave `drag`, `link`, `marquee` or
resize state latched, swallowing all later gestures.

`src/ui/graphview.rs` now has `sync_selection_from_app()` and
`clear_pointer_gesture()`. Both run early in `show()`. The selection sync is
skipped while a gesture is active so a drag keeps the set it started with.
Gesture cleanup is deliberately skipped on the egui release frame:
`primary_down()` is already false then, while `drag_stopped_by()` is true and
the end-drag block still needs the gesture to commit links, marquees, shakes
and node drops. `should_clear_pointer_gesture()` locks that distinction and has
its own regression. Three graph regressions cover the new behaviour.

For Backdrop creation, `add_backdrop()` in `src/app.rs` already computed a
bounding box over all selected non-Backdrop nodes with a 36 px horizontal pad
and a 28 px header. The new `move_node_to_back()` helper moves the created
frame to graph index 0, so the frame is behind the enclosed nodes for hit
priority and nesting, not only for the dedicated frame drawing pass. A focused
test confirms the order.

The File In EXR action is now labelled **AOV** in `src/ui/params.rs`. Its
tooltip says it creates one Channels Manager per EXR AOV, and the app status
messages say `AOV: ...` and report `AOV(s)`. The generated node remains a
Channels Manager, so existing project files are unchanged. README and portable
notes that documented the old button label were updated to match.

Validation:

```text
cargo check --all-targets                     PASS
cargo test --lib                              895 passed, 0 failed, 2 ignored
cargo test --bins                             2 passed, 0 failed
cargo build --release                         PASS
cargo bench --bench interaction                status: pass
                                              graph_eval_p95_ms 102.98
                                              full_frame_render_ms 100.84
                                              memory_peak_bytes 58982400
target/release/noda.exe --selftest            PASS
MHC_Prep.noda headless render                 3072x2048, 1273 ms, logs=None
```

The benchmark pass rebuilt `target/release/noda.exe` under the bench profile;
the final `cargo build --release` restored the shipping binary before the
portable folder was refreshed. The chained runner reported a shell-wrapper
timeout after the last checksum file had been written; each stage log was
inspected individually and all eight stages show success.

```text
target/release/noda.exe
                            93f2a1c595c966ca7719dab0bc62d9580dd0d9641cd843215471c68ec57e1e7b
dist/Noda-Portable/SHA256SUMS.txt
                            207 entries, all OK
dist/Noda-Portable-2026-12-05-node-graph-usability.zip
                            607bf53a55ce507413a44082a2a8375aa8dccc71965e2681db21f34bdc0e7689
extracted ZIP               208 files, 207 checksum entries OK, reduced-PATH selftest OK
extracted Projector render  426x240, 12 ms, logs=None
extracted 8K proxy render   960x540, 26 ms, missing external plate logged, image produced
extracted MHC_Prep render   3072x2048, 579 ms, logs=None
```

The 8K proxy log still names `D:\SourcesCompo\MHC\MHC\Nebuleuse_Orange_2.png`
outside the portable bundle. The image is produced and the log is unchanged
from earlier batches, so it remains a missing source asset rather than a
regression.

Snapshot: `Developpement/versions/2026-12-05-1621-node-graph-usability/` — 299 files, 0 empty.

### 2026-12-05 — File In TIFF and DPX sequences

The maintainer asked for `File In` to load `.tiff` and `.dpx` sequences in
addition to the existing PNG/EXR behaviour. `Sequence::detect()` was already
extension-agnostic inside a directory, so it already found numbered TIFF and
DPX files and built `#`/`%04d` patterns with `first`, `last`, `step` and
`timeline_span()`. The missing parts were dialog filters, TIFF sequence proof
and a real DPX decoder: the `image` crate has the `tiff` feature enabled but no
DPX reader.

`src/engine/dpx_io.rs` is a new clean-room DPX reader. It parses `SDPX`/`XPDS`
headers, dimensions, descriptor, transfer function, bit depth, packing, data
offset and end-of-line padding. It decodes uncompressed single-element 8-,
10-, 12- and 16-bit unsigned samples for `RGB`, `RGBA`, `ABGR` and
single-channel descriptors, with proxy target sampling and a transfer hint.
RLE and unsupported descriptors fail with explicit errors. `src/engine/mod.rs`
uses it for both `dimensions()` and `load_image_scaled()` when the path ends in
`.dpx`, leaving all other formats on the existing paths. `file_in_path()` maps
confirmed sequence frames with `seq_first`, `seq_last`, `seq_step` and
`seq_start`, and holds the last file beyond the sequence end.

A real camera sequence on the Desktop was used as the acceptance source:
`C:/Users/MU/Desktop/MHC/MHC/LA_SEQ004_SC144/A022_C009_1105JW_1244897.dpx`,
3840×2160, `SDPX` big-endian, image offset 8192, descriptor 50 (`RGB`), 10-bit,
packing 1, FFprobe `pix_fmt=gbrp10le`. Two faults were found and fixed against
it. First, 10-bit RGB occupies one 32-bit word per pixel, so the row stride had
to become `width * (components * 10).div_ceil(32) * 4`; the previous continuous
30-bit assumption logged `truncated DPX scanline`. Second, the sample scratch
buffer started with alpha `0.0`, so premultiplication made RGB frames black;
it now starts with alpha `1.0`. Synthetic DPX tests were also corrected for a
header-writer resize panic and for the exact `512 / 1023` normalisation of a
10-bit sample.

Validation:

```text
cargo check --all-targets                     PASS
cargo test --lib                              900 passed, 0 failed, 2 ignored
cargo test --bins                             2 passed, 0 failed
cargo build --release                         PASS
cargo bench --bench interaction                status: pass
                                              graph_eval_p95_ms 99.08
                                              full_frame_render_ms 88.72
                                              memory_peak_bytes 58982400
target/release/noda.exe --selftest            PASS
DPX sequence frame 0                          384x216
                                              center=[0.2627077, 0.22262952, 0.21627566, 1.0]
                                              logs=None, 215 ms
DPX sequence frame 10                         384x216
                                              center=[0.2759042, 0.21260998, 0.21798632, 1.0]
                                              logs=None, 215 ms
TIFF sequence frame 0                         320x180, center=[1,1,0,1], logs=None
TIFF sequence frame 2                         320x180, center=[1,1,0,1], logs=None
MHC_Prep.noda headless render                 3072x2048, 1266 ms, logs=None
3D Projector reference                        1280x720
                                              center=[0.84999996, 0.55, 0.25, 1.0]
                                              logs=None
```

The benchmark pass rebuilt `target/release/noda.exe` under the bench profile.
A final `cargo build --release` restored the shipping binary before the
portable folder was refreshed, so the hashes below come from the same binary
used for all headless proofs.

```text
target/release/noda.exe
                            13b795955bb28f6bf32d320432479872fd8721c9251bcb9767c7d39eb55494b5
dist/Noda-Portable/SHA256SUMS.txt
                            207 entries, all OK
dist/Noda-Portable-2026-12-05-filein-sequences.zip
                            a5fead612985227dcda615d91d0b884ee3593488941e8d79293043c9cda98983
extracted ZIP               208 files, 207 checksum entries OK, reduced-PATH selftest OK
extracted DPX render        384x216, 220 ms, logs=None
extracted TIFF render       320x180, 3 ms, logs=None
```

README and portable release notes now describe TIFF and DPX input, the native
DPX limitations and the new validations. Source snapshot:
`Developpement/versions/2026-12-05-1712-filein-sequences/` — 299 files, 0 empty.

### 2026-12-05 — Preferences and automatic backups

The maintainer asked for an Edit-menu preferences window, a configurable number
of automatic backups with a `.nodabckp` extension, and a configurable backup
folder. The request also invited other settings worth fixing before production
testing; autosave on/off and interval were added because they control how often
that backup path is exercised.

`src/model/preferences.rs` stores `Preferences` as JSON under
`%APPDATA%\Noda\preferences.json`, with a `~/.config/noda/` fallback. Missing
fields fall back through `#[serde(default)]`, and `normalise()` clamps the
interval to `10..=3600` seconds and the count to `0..=50`. `src/ui/preferences.rs`
draws the window, and `src/app.rs` opens it from **Edit → Preferences…**,
persists changes atomically and restarts the autosave timer when a setting
changes. `SlateApp::autosave()` fires only when the project is dirty, has a
path and no history gesture, range render, tracking job or preview is active.

`src/model/backup.rs` now owns the shared `save_project()` sequence. A copy of
the previous project is staged into the configured folder first; `Project::save()`
then performs its existing atomic replace and `.bak` copy; only after that
success is the staged file committed as `<stem>_<path-hash>_<UTC>.nodabckp`.
Backup and prune failures are reported in the status line without turning a
successful project save into a failed one. A failed project save cancels the
staged file. `prune()` keeps only the newest backups for the same project key
and deliberately treats `keep == 0` as "no new backups", preserving history
already on disk.

An end-to-end regression saves four versions of a project into a temporary
folder with a custom backup directory. It proves the first save makes no
backup, later saves contain the expected previous versions, rotation leaves
only two files, no `.nodabckp` leaks into the project folder, `.bak` still
holds the immediately previous save, and the live project holds the latest
version. Five preference tests and six backup tests pass.

Validation:

```text
cargo check --all-targets                     PASS
cargo test --lib                              911 passed, 0 failed, 2 ignored
cargo test --bins                             2 passed, 0 failed
cargo build --release                         PASS
cargo bench --bench interaction                status: pass
                                              graph_eval_p95_ms 102.59
                                              full_frame_render_ms 104.70
                                              memory_peak_bytes 58982400
target/release/noda.exe --selftest            PASS
MHC_Prep.noda headless render                 3072x2048, 2061 ms, logs=None
```

As in earlier batches, the benchmark pass rebuilt `target/release/noda.exe`
under the bench profile. A final `cargo build --release` restored the shipping
binary before the portable folder was refreshed, so the hashes below come from
the same binary used for the self-test and headless render.

```text
target/release/noda.exe
                            b0cde20f54261e030e5b7b4a75230504022849ff359b74f3a31e7526a92be300
dist/Noda-Portable/SHA256SUMS.txt
                            01fb7ed03323195c6236324c87d51c4a27c9c9687fe5db3d5f03912931a2d378
                            207 entries, all OK
dist/Noda-Portable-2026-12-05-preferences-backups.zip
                            fa61f431f34e0018055e9bf27bd2f808297459595e88f0e9beacfb5196a306f7
extracted ZIP               208 files, 207 checksum entries OK, zero backslash entry names
extracted reduced-PATH selftest
                            PASS
extracted reduced-PATH render
                            MHC_Prep.noda 3072x2048, 1152 ms, logs=None
```

README and portable release notes now describe the Preferences window,
autosave guard conditions, rotating `.nodabckp` history and the unchanged
`.bak` recovery copy. Source snapshot:
`Developpement/versions/2026-12-05-1715-preferences-backups/` — 303 files,
0 empty.

### 2026-12-05 — Crash reporting and render isolation

Reported symptom: Noda disappeared after several images and image sequences
were loaded while the composition was being prepared, with no message, no
Windows Application Error record and no dump.

Investigation: the composition renders cleanly on every headless path — frames
0/50/100/145 at 3840×2160, and every node id 1–41 at 0.25 scale — so the fault
is not in graph evaluation as the CLI exercises it. The GUI differs in three
ways that the CLI never reproduced: the 2048 px interaction decode cap, the
proxy scale, and the thumbnail sweep. A new regression now runs all three over
the supplied composition (38 nodes × 3 frames × 3 scales, plus thumbnails and
the display conversion) and passes, which rules out a panic in that path.

Three defects were found and fixed anyway, each capable of ending the process
with no visible message:

- `channels_manager::layer_planes` returned planes sized to the clip they were
  lifted from, while `render_with_uv_mapping` indexed them with A's pixel
  count. Extracting a layer from a smaller B clip — a second plate, a contact
  sheet, an unconnected input before the alias — indexed past the plane. The
  planes now carry their source size, are normalised to the destination, and
  are read through a clamped index. Truncated sidecar planes degrade instead
  of panicking.
- Channel and layer names were sliced by byte length. EXR channel names come
  from the file and the output layer from a free-text field, so a multi-byte
  name panicked inside a viewer render. All prefix tests now go through
  `strip_prefix_ignore_case`, which cannot split a character.
- `image_bytes()` counted only `px`. A multi-layer EXR keeps every AOV beside
  the colour pixels, so the 256 MB file cache could hold several gigabytes
  while believing it was inside budget. Sidecar planes are now counted, which
  bounds the cache for multi-layer plates.

Rendering is also isolated: `render_guarded()` catches a panic from the engine,
resets the renderer's transient state (the unwind skips the recursion guard),
and reports the node in the status line instead of closing the session. A
thumbnail failure costs only that thumbnail.

`src/crash.rs` installs a panic hook before anything else runs and writes to
`%APPDATA%\Noda\crashes\`: a report with version, UTC timestamp, thread,
location, message, project path, breadcrumbs and backtrace; a copy of the open
project as it was on disk; and an append-only `session.log` that also survives
an abort. Reports are capped at eight per run and the log rolls over at 2000
lines. `noda scene.noda` opens a project at launch, and `noda --crash-test`
panics on purpose to verify the pipeline.

Also fixed: `assets/Material3D.png`, `ScanlineRender.png` and `DrawMask.png`
were supplied but unmapped, so those tools had no shelf icon.

```text
CARGO_INCREMENTAL=0 cargo check --all-targets   PASS
CARGO_INCREMENTAL=0 cargo test --lib            928 passed / 0 failed / 2 ignored
CARGO_INCREMENTAL=0 cargo test --bins           2 passed / 0 failed
GUI-path render regression (MHC_Prep.noda)      PASS, 38 nodes × 3 frames × 3 scales
CARGO_INCREMENTAL=0 cargo build --release       PASS
target/release/noda.exe --selftest              PASS
target/release/noda.exe --crash-test            exit 101, report + session log written
MHC_Prep.noda headless render                   3840x2160, 513 ms, logs=None
```

Incremental compilation had to be disabled: rustc stalled on a stale
incremental lock in `target/debug/incremental`, which is also why earlier
builds in this batch appeared to hang. The supplied composition is unchanged:
`e525f4d070b6c4d52bf42e068595f4d62a665cac9627628c81dd4466b73a1622`.

```text
target/release/noda.exe
                            dafd591bc52e2d80325d3a8b9b6d7d6276fbcebf73ea6a95afdd201ab3ce0793
```

The portable folder and ZIP were not refreshed in that pass: the crash was
not yet reproduced with the new binary, and the diagnosis needed the user to
retry first.

### 2026-12-06 — Node Graph zoom-out crash fixed and portable refreshed

The user reproduced the failure with `target/release/noda.exe` after loading
sources, moving nodes and zooming out. The new panic reporter supplied the
exact cause, from two independent sessions:

```text
thread       main
location     core/src/num/f32.rs:1605:9
message      min > max, or either was NaN. min = 12.0, max = 11.179016
             (second report: max = 10.7091675)
backtrace    slate::ui::graphview::show -> node_header_rect
```

`node_header_rect` and `viewer_button_rect` both used
`((header_px) * zoom).clamp(12.0, r.height())`. `f32::clamp` panics when
`min > max`, and a node's on-screen height drops below 12 px at low zoom: a
34 px Switch at the 0.18 wheel-zoom minimum is 6.12 px high. The same clamp
also explains the first report shortly after opening a 38-node composition,
where `fit()` can land at 0.20 and a short node is 10.7 px high.

Both call sites now use `clamp_header_height()`, which lowers the floor to the
space actually available. A focused regression first failed on the unfixed
code with `min = 12.0, max = 6.119999`, then passed after the change. A second
test draws every node of the supplied 38-node project at zoom 0.18 using real
`egui` input frames; it passes. The reporter's breadcrumbs, `render_guarded()`
and the crash-self-test from the previous addendum remain unchanged.

The user's reference scene was edited during composition preparation, so its
hash is now `29b6c532bad6ef501ea93336c88c1a27b3a60b1bf70fea5295bbf46059b919c3`
and its format is 8000×4737. It was only read during validation.

```text
CARGO_INCREMENTAL=0 cargo check --all-targets        PASS
CARGO_INCREMENTAL=0 cargo test --lib                 931 passed / 0 failed / 2 ignored
CARGO_INCREMENTAL=0 cargo test --bins                2 passed / 0 failed
CARGO_INCREMENTAL=0 cargo build --release            PASS
target/release/noda.exe --selftest                   PASS
target/release/noda.exe --crash-test                 exit 101, report written
MHC_Prep.noda headless render                        8000x4737, 5198 ms, logs=None
portable extracted --selftest                        PASS
portable extracted MHC_Prep.noda render              8000x4737, 3550 ms, logs=None
portable SHA256SUMS.txt                              207 files OK
```

```text
target/release/noda.exe
                            e1a3b7c2e4c1b2d0a65902d10165065c76bf974715e37bddf7802b7fb3c802b8
dist/Noda-Portable-2026-12-06-crash-zoom.zip
                            f9a301fa2e02340f1e5336476d2c6c43a64751a78e7a4f890610595b1bc7a91a

### 2026-12-06 — Generalised reversed-bound hardening

The zoom-out crash was one instance of a wider class: `f32::clamp` and
`i32::clamp` panic when their bounds are reversed, and `f32::clamp` also panics
on NaN bounds. Derived UI bounds can become inverted through a tiny panel, a
stale animation range or a corrupted parameter loaded from disk, so an
interaction that should merely be ignored could close the whole application.

`src/util.rs` introduces `clamp_f32()` and `clamp_i32()`. Invalid bounds
collapse to the available limit instead of panicking; non-finite values fall
back to the lower bound. The helper now guards the Node Graph header geometry,
Dope Sheet clip-edge drags, Curve Editor label placement and scroll ranges,
parameter precision drags, Grade master-slider channel clamping and viewer
colour sampling. The existing `clamp_header_height()` regression still passes,
and new tests cover reversed `f32`/`i32` bounds, NaN bounds and a stale Dope
Sheet clip range that previously had reversed edges.

```text
CARGO_INCREMENTAL=0 cargo check --all-targets        PASS
CARGO_INCREMENTAL=0 cargo test --lib                 936 passed / 0 failed / 2 ignored
CARGO_INCREMENTAL=0 cargo test --bins                2 passed / 0 failed
CARGO_INCREMENTAL=0 cargo build --release            PASS
target/release/noda.exe --selftest                   PASS
target/release/noda.exe --crash-test                 exit 101, report written
MHC_Prep.noda headless render                        8000x4737, 5153 ms, logs=None
portable extracted --selftest                        PASS (reduced PATH)
portable extracted MHC_Prep.noda render              8000x4737, 3537 ms, logs=None
portable SHA256SUMS.txt                              207 files OK
```

```text
target/release/noda.exe
                            678bde89d73e56ea8bf0a77c87dceea0f1d580d501cd1e54d02040a87a6d9300
dist/Noda-Portable-2026-12-06-safe-clamp.zip
                            9a30a9a8a5f7256efd749937a745b70cad98f3aa90c47779fc0d81d07e497dc3
```

### 2026-12-06 — Autotrack and per-track relevance

The 2D and 3D tracking workstreams were joined through measured track quality.
`Tracking2D` can now seed itself from image features: **Auto Tracks** is the
requested ceiling (1-64, default 20) and **Auto Separation (px)** is the minimum
candidate distance (default 24). A clean-room, behaviour-only detector uses the
smaller eigenvalue of the local structure tensor and deterministic non-maximum
suppression, so corners and textured intersections win while flat areas and
single edges are ignored. **Auto Track** replaces the point list and runs both
directions from the current frame.

Each track is now evaluated from match strength, valid frames, held frames,
stop events and a round-trip error obtained by tracking each shot endpoint back
to the reference frame. The resulting `confidence` in `[0, 1]` is shown in the
tracker list and selected-track readout. It is stored on the existing
`MaskPoint` record as `track_confidence`, defaulting to `1.0`, so masks, roto
splines and all older projects keep their previous meaning and no curve-editor
component index changes.

`TrackObservation` gained a clamped `weight` field, also defaulting to `1.0`.
The 2D→3D adapter maps per-point confidence to observation weight, and the
solver uses those weights in bootstrap correspondences and weighted Kabsch
camera refinement. Triangulation, RANSAC thresholds and the RMS report are
unchanged; neutral-weight projects therefore solve exactly as before. The
regressions cover deterministic feature detection, flat frames, stable versus
held/stopped relevance, round-trip penalties, legacy JSON loading, confidence
interpolation, adapter weights, and reduced influence of a low-weight
corrupted observation.

```text
CARGO_INCREMENTAL=0 cargo check --all-targets        PASS
CARGO_INCREMENTAL=0 cargo test --lib                 946 passed / 0 failed / 2 ignored
CARGO_INCREMENTAL=0 cargo test --bins                2 passed / 0 failed
CARGO_INCREMENTAL=0 cargo build --release            PASS
target/release/noda.exe --selftest                   PASS
target/release/noda.exe --crash-test                 exit 101, report written
MHC_Prep.noda headless render                        8000x4737, 5027 ms, logs=None
portable extracted --selftest                        PASS (reduced PATH)
portable extracted MHC_Prep.noda render              8000x4737, 3305 ms, logs=None
portable SHA256SUMS.txt                              207 files OK
```

```text
target/release/noda.exe
                            42d75606e76211b8b17e1fb940a3b26deb7ea19ffedba1686645f55c9cf37314
dist/Noda-Portable-2026-12-06-autotrack.zip
                            24c390d38829b3385e7309440bb38a7a84a13636cffee7001b8b1325692f8a74
```

### 2026-12-06 — Layout-only graph edits no longer rebuild the image

The remaining Node Graph latency came from editor-only actions that still set
the render dirty flag. `add_backdrop()`, `set_backdrop_collapsed()`,
`set_preview_collapsed()` and `rename_node()` in `src/app.rs` now delegate to
pure helpers that return whether the compositor output actually changed. Backdrop
framing and membership, group open/close state, folded source thumbnails and
node names are persisted and remain single undo steps through `edit_signature`,
but none of them invalidates the Viewer or the thumbnail cache. Expression
references are still rewritten on rename, so expression meaning is unchanged.

The regression `canvas_layout_edits_are_persisted_without_render_invalidation`
asserts that each helper changes the saved signature while returning no render
invalidation. Continuous node drags keep the existing gesture deferral: no
rebuild during pointer movement and no rebuild after release for a layout-only
gesture.

```text
CARGO_INCREMENTAL=0 cargo check --all-targets        PASS
CARGO_INCREMENTAL=0 cargo test --lib                 947 passed / 0 failed / 2 ignored
CARGO_INCREMENTAL=0 cargo test --bins                2 passed / 0 failed
CARGO_INCREMENTAL=0 cargo build --release            PASS
target/release/noda.exe --selftest                   PASS
target/release/noda.exe --crash-test                 exit 101, report written
MHC_Prep.noda headless render                        8000x4737, 4869 ms, logs=None
portable extracted --selftest                        PASS (reduced PATH)
portable extracted MHC_Prep.noda render              8000x4737, 3555 ms, logs=None
portable SHA256SUMS.txt                              207 files OK
```

```text
target/release/noda.exe
                            79b4a2e2dd6ca4d2f8187ac31761550471bb79c5e114fb6006c4f236ee060880
dist/Noda-Portable-2026-12-06-layout-only.zip
                            a64b7ae1383b19cceac062dcb3ed43104be819f74fe274cb3978f66e546b1a23
```

### 2026-12-06 — UI responsiveness and bounded cache invalidation

This release implements the validated first wave of the UX audit in
`docs/ux/UX_AUDIT_REPORT.md`. The high-severity audit hypotheses about full
project clones, repeated JSON serialisation and Curve Editor tessellation were
rejected by direct measurement, so they were deliberately left unchanged.

`rebuild()` no longer calls `Renderer::clear()` for every edit. It compares one
global signature (project format and colour settings) plus one signature per
node (kind, params, inputs, bypass). Local edits call
`Renderer::invalidate_from()`, which drops only the changed node and its
downstream chain while preserving decoded plates and unrelated branches.
Node layout, collapsed groups, preview folding and rename are excluded from
both signatures. Thumbnails moved to a dedicated renderer with a 256 px decode
cap, a fixed 320×196 render size and a signature that excludes proxy scale.
Actions are applied before rebuild scheduling, the full-resolution rebuild
waits 1.2 s after the last gesture, and the Dope Sheet, Curve Editor, shelf,
rename field and autosave interaction fixes from the audit are included.

```text
CARGO_INCREMENTAL=0 cargo check --all-targets        PASS
CARGO_INCREMENTAL=0 cargo test --lib                 951 passed / 0 failed / 2 ignored
CARGO_INCREMENTAL=0 cargo test --bins                2 passed / 0 failed
CARGO_INCREMENTAL=0 cargo build --release            PASS
CARGO_INCREMENTAL=0 cargo bench --bench interaction  pass
target/release/noda.exe --selftest                   PASS
target/release/noda.exe --crash-test                 exit 101, report written
MHC_Prep.noda headless render                        3840x2160, 653 ms, logs=None
portable extracted --selftest                        PASS (reduced PATH)
portable extracted MHC_Prep.noda render              3840x2160, logs=None
portable SHA256SUMS.txt                              207 files OK
```

Synthetic interaction benchmark:

```text
graph_eval_p95_ms: 99.62
viewer_latency_p95_ms: 0.00
cache_reuse_p95_ms: 0.00
full_frame_render_ms: 100.79
memory_peak_bytes: 58982400.00
```

```text
target/release/noda.exe
                            33a5fcba28073265cbffed755b05e54573e12265d5f1f4750cdbdee0f39313ba
dist/Noda-Portable-2026-12-06-ux-responsive.zip
                            3325beb3d35ff2fa6752105aa73d3a8737128b87e071aaad62ada533e35148dc

### 2026-12-06 — Maximal UI optimisation: bounded Roto and Viewer-scoped invalidation

This release implements Phases 0 and 1 of `docs/ux/UX_OPTIMIZATION_PLAN.md` on
`MHC_V01.noda`. `Viewport3D::is_interacting()` now reports gizmo drags to the
app, so moving a Card 3D defers 2D Viewer work until release. Render signatures
cover only nodes reachable from the active Viewer, and the reachable-id set is
part of the global signature so rewiring forces one deliberate clear. Each
rebuild logs signature, invalidation, render, texture, thumbnail and total
times in `session.log`. The Roto inspector no longer displays a feather width
the engine does not use: enabling feather persists `DEFAULT_FEATHER`, and the
slider always edits the stored value.

Roto mattes are now rasterised in feather/falloff-expanded bounding boxes and
cached by geometry, with six Bezier segments per span in proxy previews and
twelve in full renders. A scene regression compares every bounded matte against
the original full-frame raster for all 14 shapes; it caught and fixed an
incorrect margin that used `max(feather, falloff)` instead of their sum.

```text
CARGO_INCREMENTAL=0 cargo check --all-targets        PASS
CARGO_INCREMENTAL=0 cargo test --lib                 956 passed / 0 failed / 2 ignored
CARGO_INCREMENTAL=0 cargo test --bins                2 passed / 0 failed
CARGO_INCREMENTAL=0 cargo build --release            PASS
CARGO_INCREMENTAL=0 cargo bench --bench interaction  pass
target/release/noda.exe --selftest                   PASS
target/release/noda.exe --crash-test                 exit 101, report written
MHC_V01.noda Roto proxy 0.50                        854 ms -> 44 ms
MHC_V01.noda Roto full 1.00                         3441 ms -> 175 ms
MHC_V01.noda full composition                       3769 ms -> 626 ms
MHC_V01.noda output PNG                             SHA256 identical to previous release
portable extracted --selftest                        PASS (reduced PATH)
portable extracted MHC_V01.noda render              3840x2160, 491 ms, logs=None
portable SHA256SUMS.txt                              207 files OK
```

Synthetic interaction benchmark:

```text
graph_eval_p95_ms: 93.90
viewer_latency_p95_ms: 0.00
cache_reuse_p95_ms: 0.00
full_frame_render_ms: 92.60
memory_peak_bytes: 58982400.00
status: pass
```

```text
target/release/noda.exe
                            ab8558c79c32094249c7b29549c6c32d9f3facf8e18945fe38ec27c6b3e7497a
dist/Noda-Portable-2026-12-06-ux-max.zip
                            e121b816a661c2282a893e10821a69bc0911c68c2b4aeea3c7150c9f1378ad05
MHC_V01.noda reference render PNG
                            584c2b4a369e83784a9af189787f349a92dea6c4a2173b3a2a1e87776088e150
```
```

### 2026-12-06 — Camera Tracking 3D P0+P1 completion

This release completes the P0+P1 scope authorised after the Camera Tracking 3D
audit. The solve now reports per-frame and per-track RMS, unsolved frames,
degeneracy reasons and a red/green reprojection overlay in the Viewer. RANSAC,
triangulation and refinement use each 2D track's confidence weight. A JSON
`survey_points` table anchors the reconstruction in metric space when six or
more measured points are present on every solve frame; malformed tables are
rejected before any camera key is written. `Camera 3D` exposes radial,
tangential and principal-point distortion, with undistortion before solving and
redistortion for the overlay. The pinhole path is still an exact identity.

Solving is a cancellable background job. Only solved camera channels and report
fields return to the UI thread, inside one undo transaction. Key writing can
clamp isolated jumps, reconstruct interior gaps, smooth once and thin to every
N frames while preserving finite values and endpoint keys. `Max Jump` is a
multiple of the solve's own typical per-frame step, so one threshold covers
world-unit translation and degree rotation.

The solver stores a self-contained export snapshot. The inspector writes a
generic CSV, a Blender Python script with linear matrix keys and the
+Y-up→+Z-up world conversion, or a COLMAP folder with `cameras.txt`,
`images.txt` and `points3D.txt`. COLMAP uses the -Z-forward→+Z-forward quaternion
conversion, omits unsolved frames and keeps tracks with at least two inlier
observations. Exports do not mutate the project. `.chan` and 3DE/PFTrack text
exports remain P2 work.

```text
CARGO_INCREMENTAL=0 cargo check --all-targets        PASS
CARGO_INCREMENTAL=0 cargo test --lib                 978 passed / 0 failed / 2 ignored
CARGO_INCREMENTAL=0 cargo test --bins                2 passed / 0 failed
CARGO_INCREMENTAL=0 cargo build --release            PASS
CARGO_INCREMENTAL=0 cargo bench --bench interaction  pass
target/release/noda.exe --selftest                   PASS
target/release/noda.exe --crash-test                 exit 101, report written
MHC_V01.noda headless render                        3840x2160, 611 ms, logs=None
portable extracted --selftest                        PASS (reduced PATH)
portable extracted MHC_V01.noda render              3840x2160, 487 ms, logs=None
portable SHA256SUMS.txt                              207 files OK
```

Synthetic interaction benchmark:

```text
graph_eval_p95_ms: 98.50
viewer_latency_p95_ms: 0.00
cache_reuse_p95_ms: 0.00
full_frame_render_ms: 104.48
memory_peak_bytes: 58982400.00
status: pass
```

```text
target/release/noda.exe
                            dbd70d2c4444f19ca77aeaf63f7a849b134c55fac266e9d57a3065759a6f1689
dist/Noda-Portable-2026-12-06-camera-track-3d-p1.zip
                            b462b3130b3575ab04a6c71f9a56b9c521eef3d1901cfa6791d01061767dc5de
MHC_V01.noda reference render PNG
                            584c2b4a369e83784a9af189787f349a92dea6c4a2173b3a2a1e87776088e150
```

### 2026-12-07 — Unified Camera Tracker UX and 3D view presets

This release is the first portable build after the P0+P1 archive. It carries
the source-only Camera Tracker work: a four-tab `Camera Tracker 3D` node with
built-in bidirectional 2D tracking, coloured relevance dots, Camera Info,
analytic focal estimation from surveyed points, a Solve Summary with the
`< 0.1 px` acceptance rule, visible solve progress, track filtering that
re-solves without re-tracking, and export plus validation-scene actions.
`Tracking 2D` gained an Abort button and a coarse-pyramid search path that
reduced the supplied `Track3DSource` matching cost from about 22 s/frame to
2.09 s/frame. Solved point clouds are shown in the 3D viewports, framed
automatically, exported as CSV, and used by the one-click validation scene.

The 3D viewport right-click menu now owns two sections. **View** selects
`persp`, `top -Y`, `front -Z`, `side -X` or `cam` for the pane under the
pointer; the choice is stored per pane and cleared when the **Layout** section
changes the number of panes. `cam` looks through the camera chosen by
**Look through**, then the first camera in the compiled scene, and falls back
to orbit with the editing grid when no camera exists. Building a solve
validation scene selects the solved `Camera 3D` and switches the first pane to
`cam`. Regressions cover the camera view, the scene-camera fallback, the
no-camera fallback, per-pane overrides and the menu labels.

```text
cargo check --all-targets                          PASS
cargo test --lib                                  994 passed / 0 failed / 3 ignored
cargo test --bins                                 2 passed / 0 failed
cargo build --release                              PASS
portable SHA256SUMS.txt                           207 files OK
portable ZIP integrity                            OK, 208 files
portable extracted --selftest                      PASS
portable extracted 3D Cards.noda render           1280x720, 70 ms, logs=None
portable extracted MHC_V01.noda render            3840x2160, 302 ms,
                                                  logs=missing E: DPX source media
```

`MHC_V01.noda` still renders to a 3840×2160 image, but the source DPX sequence
is not present on this machine, so the diagnostic log names the missing file;
the bundled `3D Cards.noda` gives a clean render and is used as the byte-level
reference for this archive.

A post-release, test-only correction was made to the ignored `Track3DSource`
benchmark: it now seeds solver frame 0 with the reference-frame features. The
previous run left frame 0 empty and reported zero solved cameras. On the
supplied 4K EXR sequence, 73 frames now decode in 13.1 s, detect features in
4.9 s, match in 119.6 s (1.66 s/frame) and solve in 19.1 s, recovering 73 of
73 camera poses. This change is inside `#[cfg(test)]`; the shipped executable
and the archive hash below are unchanged.

```text
dist/Noda-Portable/noda.exe
                            e13be7a744fd45ed3a0928b78a7d3788e7b714fbb690644ff32c3217dcb30727
dist/Noda-Portable-2026-12-07-camera-tracker-ux-cam-view.zip
                            d7280b94551d9e4a3c74f1c100367d34976066e20aac4cbc6f79ed99522ec4d7
3D Cards.noda reference render PNG
                            9056c708dd98fb676e73e3230ffab452af1ce6236ef6539f18eccf1c6547c601
```

### 2026-12-07 — Node parameter presets

This portable build adds a **Presets** menu to every node inspector, beside
`Reset All`. A user-entered name stores the current static values of all static
parameters in `%APPDATA%\Noda\preferences.json`; saved names are listed in the
same menu and can be loaded or deleted there. Presets are scoped by node class,
and OFX presets also carry the plugin id, so Blur values cannot leak into a
Sharpen node and one plugin's look cannot be loaded into another. Loading a
preset clears keys and expressions on the stored parameters, so the displayed
numbers are exactly the saved values; the edit remains one undo step. The
pre-existing click-on-parameter-name reset and `Reset All` are unchanged, as
are the expression Presets row and Film Look's stock looks.

The build also carries the test-only EXR benchmark correction recorded in the
previous entry. It changes no shipped code.

```text
cargo check --all-targets                          PASS
cargo test --lib                                  996 passed / 0 failed / 3 ignored
cargo test --bins                                 2 passed / 0 failed
cargo build --release                              PASS
portable SHA256SUMS.txt                           207 files OK
portable ZIP integrity                            OK, 208 extracted files
portable extracted SHA256SUMS.txt                  207 files OK
portable extracted --selftest                      PASS
```

```text
dist/Noda-Portable/noda.exe
                            056357877356082eed514a39955c949682ae32f8a6cdb7c18d5c7b565f3ea3f5
dist/Noda-Portable-2026-12-07-node-presets.zip
                            a8f99ac11fcfcf6ee7d41df1902ee9d3b63ab8ff78cee556137b6251d07b488c
extracted --selftest PNG
                            5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

### 2026-12-07 — Camera tracker refinement

This build closes the explicit-refinement half of #784 and implements the
ground-reference workflow of #783. The Camera Tracker Solve tab now has a
**Track Quality** table listing every stored solved point, its authored source,
RMS, `good` / `weak` / `reject` / `no 3D` validity, observation count, a **Use**
checkbox and a **Ground** checkbox. `Use` writes a sorted `track_exclusions`
list on the solver node; `Ground` writes a `ground_tracks` list. Both are
ordinary undoable node edits, and both are hidden from the generic parameter
list because the table owns them. `Re-solve With Track Table` calls the same
graph solver as `Solve Camera`, so it applies exclusions and the existing
short-track/error filters from stored 2D keys without re-running tracking.
`apply_track_filters()` now honours explicit exclusions independently of the
automatic error filter, reindexes observations and source mappings together,
and returns a clear error instead of solving with zero tracks.

`Build Ground Survey` fits a plane to the selected solved points, maps their
spread onto a metric `Y = 0` rectangle using the artist-supplied Width and
Depth, and writes one survey row per observation into `Survey Points`. The
status line reports fitted points, generated rows and frames that still have
fewer than `MIN_PNP_POINTS` measurements. The regression covers four ground
points across two frames, verifies all generated world points lie on `Y = 0`,
checks that the authored width/depth spans are recovered on one of the two
plane axes, and confirms that an empty selection is rejected before any
survey table is written.

```text
cargo check --all-targets                          PASS
cargo test --lib                                  999 passed / 0 failed / 3 ignored
cargo test --bins                                 2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                           207 files OK
portable ZIP integrity                            OK, 208 extracted files
portable extracted SHA256SUMS.txt                  207 files OK
portable extracted --selftest                      PASS
```

```text
dist/Noda-Portable/noda.exe
                            eee8d0bfd42ed3730764820d1cde23a93ed5272aaabf76a743831462b85ca2f8
dist/Noda-Portable-2026-12-07-tracking-refinement.zip
                            6d0c2b6bc993eb97d5c8cbf2297e822141dc0d5f074aa14a68b9ea583f676a14
extracted --selftest PNG
                            5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

## 2026-12-07 — AOV contact sheet board

The File In **AOV** action still generates one Channels Manager per logical
EXR layer, then additionally connects a ContactSheet to File In and to every
generated pass and wraps File In, all passes and the sheet in one Backdrop.
The sheet is fixed at 1920 px wide with three 640 px columns, so every
thumbnail is at least 630 px wide; height is `640 × ceil(tiles / 3)` and is
exemplified by 1920 × 8320 for 39 tiles. Resolution now allows up to 32768 px
and 64 rows, and ContactSheet sockets up to 64. Regressions cover the geometry,
the configured grid/centring, the wired sources and Backdrop membership.

```text
cargo check --all-targets                          PASS
cargo test --lib                                  1002 passed / 0 failed / 3 ignored
cargo test --bins                                 2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                           207 files OK
portable ZIP integrity                            OK, 208 extracted files
portable extracted SHA256SUMS.txt                  207 files OK
portable extracted --selftest                      PASS
```

```text
dist/Noda-Portable/noda.exe
                            5fb879df52709db0da5aa74c4094f35c34b4d16cb79f2c6ac1f2730bc377c683
dist/Noda-Portable-2026-12-07-aov-contact-sheet.zip
                            4a9269139cc0206b6a1f77804cf6d68240a0254410d5b2b3e1f4d32b10abb1c2
extracted --selftest PNG
                            5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

## 2026-12-07 — AOV channel names on contact sheet tiles

ContactSheet tiles fed by named nodes now badge the channel name rather than
the input number: generated Channels Managers use their EXR layer name and
File In uses `RGBA`. Multi-frame ranges append the frame number. Labels are
rasterised with the bundled Eurofurence face, cached per name and cell width,
and fall back to the numbered badge when no name is available. The existing
`contact_sheet` entry point is unchanged; the renderer uses
`contact_sheet_with_labels`.

```text
cargo check --all-targets                          PASS
cargo test --release --lib                         1003 passed / 0 failed / 3 ignored
cargo test --release --bins                        2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                           207 files OK
portable ZIP integrity                            OK, 208 extracted files
portable extracted SHA256SUMS.txt                  207 files OK
portable extracted --selftest                      PASS
```

```text
dist/Noda-Portable/noda.exe
                            96160646a43a28273f71bdb126a3b0620e6d5f90d1926fdb67ffd15e4c9fe22c
dist/Noda-Portable-2026-12-07-aov-channel-labels.zip
                            c9d4acab10910af92bb01d27eea244163b804ab9414698e84792f43717c14531
extracted --selftest PNG
                            5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

## 2026-12-07 — Larger tool shelf icons

Shelf tool artwork is drawn at 1.5x the previous size. `src/ui/shelf.rs` now
derives the tile geometry from `TOOL_ICON_SCALE`: 36 -> 54 px icon area,
64x58 -> 96x76 tile, 60x32 -> 90x48 painted PNG, with the fallback glyph,
inset, accent strip and label baseline scaled together. A regression checks
the exact geometry and the 1.5x texture ratio.

```text
cargo check --all-targets                          PASS
cargo test --release --lib                         1004 passed / 0 failed / 3 ignored
cargo test --release --bins                        2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                           207 files OK
portable ZIP integrity                            OK, 208 extracted files
portable extracted SHA256SUMS.txt                  207 files OK
portable extracted --selftest                      PASS
```

```text
dist/Noda-Portable/noda.exe
                            fe4eafa4bcb048a68cedd6d49d06b427cb14d31a4fec57f65ed623eb882d02f6
dist/Noda-Portable-2026-12-07-larger-tool-icons.zip
                            cc6f95e02da0b3299e14aea1ca46d3c0490f66750a1d7ca81cd040d1e12dd575
extracted --selftest PNG
                            5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

## 2026-12-07 — Adjustable tool icon size

Tool icon scale became a persisted preference instead of a fixed 1.5x build
option. The shelf header offers 1x, 1.5x, 2x and 3x presets; 3x doubles the
previous default. `src/model/preferences.rs` stores `tool_icon_scale` with a
1.0–3.0 clamp and a 1.5 default, `src/ui/mod.rs` carries the action, and
`src/app.rs` saves it immediately. `src/ui/shelf.rs` derives all tile geometry
from the preference. Regressions cover preset geometry, the exact 2x relation
between 1.5x and 3x, clamping and preference round-trip.

```text
cargo check --all-targets                          PASS
cargo test --release --lib                         1005 passed / 0 failed / 3 ignored
cargo test --release --bins                        2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                           207 files OK
portable ZIP integrity                            OK, 208 extracted files
portable extracted SHA256SUMS.txt                  207 files OK
portable extracted --selftest                      PASS
```

```text
dist/Noda-Portable/noda.exe
                            677216f4b79e5be428571b08a6656982081911aa74c8de88e81b82b1c5e90905
dist/Noda-Portable-2026-12-07-adjustable-tool-icons.zip
                            a7fdfd78572afebe2275cff20777ceeb60e463e4b6e8ab4e051a6cfcc76c26e0
extracted --selftest PNG
                            5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

## 2026-12-07 — 2× shelf icons, dedicated tracker icon and animation navigation

The persisted shelf icon default is now 2x. `src/model/preferences.rs`
defaults `tool_icon_scale` to 2.0, while `src/ui/shelf.rs` keeps the 1.0-3.0
clamp and uses one `named_tile()` renderer for native tools, OFX plugins and
Custools entries. Camera Tracker 3D maps to its own `CameraTracker3D.png`.
The Curve Editor F shortcut now uses a proportional 2% margin around the
selected keys, letting two close keys fill the plot. Dope Sheet and Curve
Editor wheel input zooms time around the pointer up to 5000 px/frame,
horizontal wheel input pans time, and middle-drag pans time with the row or
value axis.

```text
cargo check --all-targets                          PASS
cargo test --release --lib                         1007 passed / 0 failed / 3 ignored
cargo test --release --bins                        2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                           207 files OK
portable ZIP integrity                            OK, 208 extracted files
portable extracted SHA256SUMS.txt                  207 files OK
portable extracted --selftest                      PASS
```

```text
dist/Noda-Portable/noda.exe
                            0507d61d43c4e1c881551c5cbee247eed75ea4a42a362a337a7d7a108889cb45
dist/Noda-Portable-2026-12-07-icons-2x-unified-shelf-anim-nav.zip
                            08d3247a3bc25f89881f45b4fb4934c0fa40fb43a5ebc6c011d38ce68d6798e9
extracted --selftest PNG
                            5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

## 2026-12-08 — Responsive Parameters header, working Camera Tracker Auto Track and supplied icons

The Parameters header is now split by `param_header_should_wrap()` below a
620 px panel width: node name/class stay on the first row and the action row
uses a second one. Camera Tracker Auto Track was blocked because
`analyze_tracker_impl()` rejected `NodeKind::CameraTracker3D` and its later
point-tracking branch treated every non-Tracking2D kind as planar. The node is
now accepted, uses internal 21 px pattern / 71 px search defaults and the
Tracking 2D matcher path, streams progress and keys through `TrackEvent`, and
has quality scoring. Tracker dots are also visible through a dedicated Viewer
node because the overlay target now uses `viewer_content_source()` rather than
the Viewer node id.

The supplied `Light3D.png` is mapped by the shelf, and `nodaAlt.png` replaces
`noda.png` for the window icon; a new six-resolution `noda.ico` was generated
from it. The previous artwork is preserved as `noda-nodegraph.png`.

```text
cargo check --all-targets                          PASS
cargo test --release --lib                         1010 passed / 0 failed / 3 ignored
cargo test --release --bins                        2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
CameraTrack_V01.noda proxy render                  PASS, 960x540, 208 ms, logs=None
portable SHA256SUMS.txt                           210 files OK
portable ZIP integrity                            OK, 211 extracted files
portable extracted SHA256SUMS.txt                  210 files OK
portable extracted --selftest                      PASS
```

```text
dist/Noda-Portable/noda.exe
                            3a50be3920064c25e573bd2584cbb059c3c6326cec4736ee49b74bac2660f2b9
dist/Noda-Portable-2026-12-08-responsive-params-autotrack-icons.zip
                            e92bf896ff71d7d171e88df3c07a9ee6aa8886b8ecb1ee1e83f8714c5fb92d22
extracted --selftest PNG
                            5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

## 2026-12-08 — Spatial Auto Track spread and bounded ContrastLum slider

`detect_features()` now reserves one candidate per aspect-aware spatial cell
before filling remaining slots from the global response ranking. This prevents
a single high-contrast band from taking every tracker. On the saved
`CameraTrack_V01.noda` with `ContrastLum` at 1.05, the 64 seeded points went
from one horizontal band and 12 empty 4x4 cells to all 16 cells occupied:
`[4,1,3,1 / 5,7,8,5 / 4,6,5,5 / 2,3,2,3]`. An ignored diagnostic test keeps
the exact comp measurement available.

`param_slider_range()` gives `ContrastLum.contrast` a 0.75-1.25 slider range.
The `DragValue` still uses the authored 0.0-4.0 range, so manual entry outside
the narrow slider band remains possible. `ContrastRGB` is unchanged.

```text
cargo check --all-targets                          PASS
cargo test --release --lib                         1012 passed / 0 failed / 4 ignored
cargo test --release --bins                        2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
CameraTrack_V01.noda proxy render                  PASS, 960x540, 217 ms, logs=None
portable SHA256SUMS.txt                           210 files OK
portable ZIP integrity                            OK, 211 extracted files
portable extracted SHA256SUMS.txt                  210 files OK
portable extracted --selftest                      PASS
```

```text
dist/Noda-Portable/noda.exe
                            90d379bd7938f01a5a009b7478f28214fbd8aa10a9bc426b2162695dfdd28cb2
dist/Noda-Portable-2026-12-08-autotrack-spread-contrast-slider.zip
                            79de407c5e321a5b18569551f7d026ac2266734651e2a767c56279bae72c5f93
extracted --selftest PNG
                            5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

## Multithread tracking and solve, 300 trackers, explicit round trip — 2026-12-08

Response to the user question about single-thread tracking/solve, a previous
solve crash, and the impression that the Camera Tracker only tracks one way.

Measured with `RAYON_NUM_THREADS=1` and with the default 24-thread pool:

```text
300 points, 1920x1080, detect + one matcher step
  RAYON_NUM_THREADS=1   detect 1851 ms, step 2382 ms, total 4233 ms
  default pool          detect  414 ms, step  183 ms, total  597 ms

synthetic 5-frame, 300-track camera solve
  RAYON_NUM_THREADS=1  1499 ms
  default pool           ~180-575 ms (RANSAC hypotheses also parallelised)
```

Implementation:

* `src/engine/tracking.rs`: Rayon row scans for luma, gradients, structure
  tensor and pre-blur; one independent parallel matcher per point; reusable
  patch/candidate buffers; spatial-hash separation test; `MAX_AUTO_TRACKS =
  512`.
* `src/engine/tracking3d.rs`: parallel undistortion, bootstrapping depths,
  RANSAC hypotheses, survey triangulation, camera refits, point retriangulation
  and reprojection scoring. Results are collected and applied in original
  order so runs stay deterministic.
* `src/engine/tracking3d_solve.rs`: internal `min_shared_tracks` ceiling raised
  from 128 to `MAX_AUTO_TRACKS`; `key_every` modulo guarded against zero.
* `src/model/node.rs` / `src/app.rs`: Auto Tracks, Active Track and AutoTrack
  clamp raised to 512.
* `src/app.rs` / `src/ui/params.rs`: explicit `Track Both` on the Camera
  Tracker Track tab; status bar reports `N backward + M forward` and mean
  round-trip error. Both directions were already being written before this
  release; the missing part was the visible confirmation.

Crash note: no crash report was found under `%APPDATA%\Noda\crashes` for the
reported solve crash (the newest files are crash-reporter self-tests from
2026-12-06). This release therefore does not claim a specific line was fixed;
it adds full-node 300-track coverage (`solve_node_handles_300_tracks_without_panicking`),
a divide-by-zero guard and the raised internal ceiling, then validates the
whole path.

```text
cargo check --all-targets                          PASS
cargo test --release --lib                         1017 passed / 0 failed / 5 ignored
cargo test --release --bins                        2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
CameraTrack_V01.noda proxy render                  PASS, 960x540, 278 ms, logs=None
portable SHA256SUMS.txt                           210 files OK
portable ZIP integrity                            OK, 211 extracted files
portable extracted SHA256SUMS.txt                  210 files OK
portable extracted --selftest                      PASS
```

```text
dist/Noda-Portable/noda.exe
                            ebd956bdb5033174c7a04eea484de18921cb2efb3e9750a8b9415202dbb33bdc
dist/Noda-Portable-2026-12-08-multithread-track-solve-300.zip
                            3411f58b35693630b7f9f6d42e0fd617b1b27fe36fce2cc23d47a2b6ab00a7e6
extracted --selftest PNG
                            5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b

## Parallel core operators — 2026-12-08

Completed tasks `#807`, `#808`, `#809` and `#810`. The Rayon work was extended
from tracking and solving to the CPU operators on the interactive path:
`src/engine/keying.rs`, `degrain.rs`, `filter_ops.rs`, `normal_map.rs`,
`uv_warp.rs`, `channels_manager.rs`, `roto.rs`, `procedural_depth.rs` and the
shared `depth_map::box_blur()`.

Every parallel path writes to disjoint buffers and preserves input order.
Roto keeps layer compositing sequential in table order; brush stamps stay
serial per stamp so `build_up` keeps stroke order; motion-blur subframes render
in parallel but are reduced in sample order.

```text
cargo check --all-targets                          PASS
cargo test --release --lib                         1017 passed / 0 failed / 5 ignored
cargo test --release --bins                        2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
CameraTrack_V01.noda proxy render                  PASS, 960x540, 218 ms, logs=None
portable SHA256SUMS.txt                           210 files OK
portable ZIP integrity                            OK, 211 extracted files
portable extracted SHA256SUMS.txt                  210 files OK
portable extracted --selftest                      PASS
extracted --selftest PNG hash                      unchanged from previous release
```

Incremental compilation emitted non-fatal lock-file warnings; all checks and
tests completed successfully.

```text
dist/Noda-Portable/noda.exe
                            f89d19a36e07dd340dcaff3ffbe6d551fecc2f2cef1cb6d02fdbcb3f86153ac9
dist/Noda-Portable-2026-12-08-engine-rayon-core-ops.zip
                            5bce650732c2dd27a7a02824200c956a270251a81ab55e57eb54613b15cd40ee
extracted --selftest PNG
                            5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b

## Camera Tracker solve crash hardening — 2026-12-08

User report: solving the camera in `CameraTrack_V01.noda` closed Noda.

Evidence: `crash-20261208-110826.log` reports
`egui-0.29.1/src/hit_test.rs:269`, message `called Option::unwrap() on a None
value`, on the main thread. The saved crash project was loaded and its camera
solve ran headlessly without error, so the solver maths was not the failing
path. The live comp was resaved at 12:07:52, 34 seconds before the crash; the
pre-crash backup was used as the stable render reference.

Fix in `src/ui/params.rs`:
* `Solve Camera` / `Cancel Solve` now use one `Button` widget at one source
  location instead of two `small_button()` call sites, so the widget id stays
  stable when the solve starts or is cancelled.
* `finite_full_width()` replaces every `desired_width(f32::INFINITY)` in the
  inspector, removing non-finite widget geometry from the solve progress bar,
  survey editor and expression editor.
* Added `solve_controls_keep_a_stable_widget_rect` regression test.

```text
cargo check --all-targets                          PASS
cargo test --release --lib                         1018 passed / 0 failed / 5 ignored
cargo test --release --bins                        2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
stable pre-crash CameraTrack_V01 backup render     PASS, 960x540, 224 ms, logs=None
portable SHA256SUMS.txt                           210 files OK
portable ZIP integrity                            OK, 211 extracted files
portable extracted SHA256SUMS.txt                  210 files OK
portable extracted --selftest                      PASS
extracted --selftest PNG hash                      unchanged
```

```text
dist/Noda-Portable/noda.exe
                            1db692462158f5872b9c13543f79204f7be7af54dfb509ef851701eb755805f1
dist/Noda-Portable-2026-12-08-camera-solve-crash-fix.zip
                            7c480c5a6f94a92fd13ce86552df443324b815c1fcef3e4124f558f447223252
extracted --selftest PNG
                            5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```
```
```

## Rejected-track clean-up — 2026-12-08

User report: `CameraTrack_V02.noda` solves, but the tracking is not good, and a
one-click way is needed to delete the rejected trackers.

Evidence from the stored `solve_data`:

```text
solved frames               73
observations                21900 (20221 sampled, 1679 behind camera)
inliers                     9980  (45.6 %)
RMS                         1.47 px
tracks with no 3D point     23 / 300
tracks with zero inliers    35 / 277 points
per-track RMS range         0.72 .. 2.90 px (median 1.61)
track_exclusions            [0,1,2,3,4,5]
```

The Track Quality table judged every row against a fixed 0.1 px "good" ideal,
so all 300 rows read `reject` and the column carried no information.

Changes:

* `tracking3d_solve::classify_tracks()` is one shared classifier
  (`NoPoint` / `NoInlier` / `AboveThreshold` / usable) driven by the node's own
  **Inlier Threshold**, used by both the table labels and the clean-up button so
  they can never disagree. V02 now reports 96 good, 146 weak, 58 rejected.
* `tracking3d_solve::prune_rejected_tracks()` deletes the rejected tracks from
  the solver's own curve — the same slot from the static value and from every
  keyframe — remaps `track_exclusions` and `ground_tracks` onto the surviving
  numbering, clears the stale `solve_data` / `solve_overlay` / counters, and
  reports the survivors. Upstream `Tracking 2D` tracks are skipped and counted
  separately because that curve is shared.
* `AdaptedTracks::authored_points` now carries the authored point index through
  `apply_track_filters`. Before this, the exporter derived the index from the
  compacted `sources` block, so with six exclusions the table named the wrong
  point and the clean-up would have deleted the wrong trackers. The exporter
  and the clean-up both use the explicit mapping.
* `ops.rs`: the Contact Sheet label badge no longer underflows
  (`cell_y + cell_h - badge_h - pad`) on a tile shorter than the badge, which
  panicked in debug builds; the label now falls back to the numeric badge when
  it cannot fit.

Measurement, so the claim stays honest: pruning the 53 dead tracks on V02
leaves 247 points, but the re-solve still lands at 1.47 px. The residual is
geometric, not a track-quality problem — the camera travels 0.103 world units
at a scene depth of 0.987 (baseline/depth 0.10), giving 5.3 deg of total
parallax and 0.38 px of median 2D motion per frame.

```text
cargo check --all-targets                          PASS
cargo test --release --lib                         1023 passed / 0 failed / 5 ignored
cargo test --release --bins                        2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                            212 files OK
portable ZIP integrity                             OK, 213 extracted files
portable extracted SHA256SUMS.txt                  212 files OK
portable extracted --selftest                      PASS
extracted --selftest PNG hash                      unchanged
```

```text
dist/Noda-Portable/noda.exe
                            40255da6010f0e8a2ecfc514e407037d90bf798260c9cc755decfbb73f7a4990
dist/Noda-Portable-2026-12-08-rejected-track-cleanup.zip
                            768ee9d2ce46bb9e25d9bf13c92480077ed8b50feb3525fe25cf1080c0daf77b
extracted --selftest PNG
                            5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

## fSpy focal import — 2026-12-08

### Why

`Comps/CameraTrack_V02.noda` had `focal_known = false` and an empty
`survey_points`. `estimate_focal_length()` in `src/engine/tracking3d.rs` returns
`None` on its first line when `settings.survey.is_empty()`, so the estimator
never ran: all 73 frames were solved against the 50 mm seed. The node reported
`focal_estimated = 50.0`, identical to the seed, which is what made the problem
visible.

### Measurement

A locked-focal sweep, every other setting untouched, on the real project:

| Focal | RMS px | Inliers | Median frame px |
|------:|-------:|--------:|----------------:|
| 120 | 1.5060 | 11399 | — |
| 85 | 1.5999 | 9449 | — |
| 50 (seed) | 1.3048 | 12077 | 1.386 |
| 35 | 1.4127 | 10241 | 1.542 |
| 28 | 1.2260 | 10630 | — |
| 25 | 0.9446 | 14264 | 0.963 |
| 22 | 0.8711 | 14338 | 0.907 |
| 18 | 0.8623 | 14572 | 0.932 |
| 14 | 0.9188 | 14464 | 0.954 |
| 10 | 1.0306 | 14105 | — |

Two checks rule out an artefact. The RMS rises again below 14 mm, so this is a
minimum rather than a monotonic collapse into a flatter, affine-like solution.
And the per-frame median improves for every one of the 73 frames (1.386 → 0.963
at 25 mm, p90 1.638 → 1.046), so the gain is not carried by a subset.

Honest limits recorded with the result: inside the 14–25 mm basin the exact
value is not identifiable from RMS alone (18 mm wins the aggregate, 22 mm the
per-frame median), and the recovered baseline/depth ratio still moves between
0.080 and 0.128 across it, so the geometry remains under-determined. A survey
constraint is what would settle it. The earlier README claim that "a longer
lens would be" the fix was wrong and has been corrected: a longer lens measures
worse, not better.

### Changes

`src/engine/fspy.rs` (new) reads an fSpy project. The file is a binary
container, not plain JSON: `fspy` file id, format version, state size, image
size, then the JSON state. The state carries `horizontalFieldOfView` rather
than a focal length, so the focal is derived. That derivation has a property
worth stating in code: the solver consumes `focal_mm / aperture_mm`, which
equals `1 / (2 tan(hfov / 2))` and also `focal_px / image_width`, so the ratio
is fixed by the field of view alone. An imported focal is geometrically correct
even when the declared sensor width is wrong; only the millimetre label moves.
`FspyCamera` keeps `focal_px`, `focal_mm` and `focal_ratio()` so the
distinction is visible rather than implied.

The reader rejects a wrong file id, an unsupported version, a truncated state or
image blob, a null `cameraParameters` block (fSpy writes that while the
vanishing points are still invalid), a state that is not JSON, and a field of
view outside 1–179°. It is written from the published format description; no
third-party code or test data is copied, and the test fixtures are synthetic
byte buffers built in the test module.

`src/ui/params.rs` adds `Import fSpy…` beside the focal readout, plus a
`set_node_bool` helper. The import writes `focal_known`, `focal`, `cx`, `cy`
and `focal_source = "authored"` in one edit. Setting the source immediately is
not cosmetic: the readout shows `focal_estimated` whenever the source is not
`authored`, so without it the imported value would be invisible until the next
solve. The status line carries the field of view, the derived millimetres, the
sensor width they were derived against, the still resolution and the principal
point.

### Validation

```text
cargo check --all-targets                          PASS
cargo test --release --lib                         1035 passed / 0 failed / 5 ignored
cargo test --release --bins                        2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                            212 files OK
portable ZIP integrity                             OK, 213 extracted files
portable extracted SHA256SUMS.txt                  212 files OK
portable extracted --selftest                      PASS
extracted --selftest PNG hash                      unchanged
```

The library count moved from 1023 to 1035: twelve new tests in
`engine::fspy`. One process note for the record: the first archive was built
before `VERSION-Portable.md` was appended, which invalidated one checksum, so
the checksums and the archive were regenerated and re-verified. Documentation
has to land before the manifest is generated.

```text
dist/Noda-Portable/noda.exe
                            d64d0d522d78f7d63f0d591fef972b369bea3c758e712e5a1ca45ab2cf2dc2b3
dist/Noda-Portable-2026-12-08-fspy-focal-import.zip
                            a94ec2ad6d183c14301c233914f7aeed9b8b7db886472533b6e2bf6e3c64c822
extracted --selftest PNG
                            5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

### Amendment: dead Reference Frame control hidden

The Camera Tracker 3D Track tab showed a `Reference Frame` field that the 3D
solve never read. Evidence: solving with it set to 1, 12, 36 and 60 produced
byte-identical results, and `grep -rn reference src/engine/tracking3d*.rs`
returns nothing at all. Only the 2D tracker reads it — `engine/mod.rs:731`,
`941`, `1043` — to pick the untracked base frame, and the one place the
inspector writes it (`tracker_controls`, the 2D inspector) is unrelated to the
solver.

The field is now hidden on every tab. It stays in the model so existing
projects keep loading, and the existing `camera_tracker_3d` param-coverage test
still asserts it is present. The tab-visibility rule moved out of the render
closure into `camera_tracker_param_visible(key, group, tab)`, which is directly
testable; two new tests cover it, including a guard that `reference` cannot
return on any of the four tabs.

This supersedes the binary and archive hashes recorded in the section above. The
superseded archive was deleted so there is one authoritative artifact.

```text
cargo check --all-targets                          PASS
cargo test --release --lib                         1037 passed / 0 failed / 5 ignored
cargo test --release --bins                        2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                            212 files OK
portable extracted SHA256SUMS.txt                  212 files OK, 213 extracted files
portable extracted --selftest                      PASS
extracted --selftest PNG hash                      unchanged
```

```text
dist/Noda-Portable/noda.exe
                            4c4046be506624662d329509227578946a91279ff1e26b78c190f690e6e52bde
dist/Noda-Portable-2026-12-08-fspy-import-cleanup.zip
                            8e498c7f29d1b2886b31745cf2a24e2e430b9f46e2ced942ba69f46ed0d36274
extracted --selftest PNG
                            5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

## Solve reliability, inspector legibility and tab layout — 2026-12-08

### Reported symptoms

The artist reported four things after using the panel on a real shot: the
explanatory text was too small to read; the Solve tab "did not work well"; after
removing rejected tracks the solve no longer computed — the progress UI appeared
but no result did; and the fSpy import plus the ground survey were on the wrong
tabs.

### Diagnosis

The no-result symptom reproduced exactly. Loading `Comps/CameraTrack_V02.noda`
in its live state (109 points, 73 keyframes, `track_count` 109, `solve_data`
empty, `filter_enabled` true, `filter_max_error` 0.18) and calling
`solve_camera_tracker` returned:

```text
solve failed: need at least 8 shared tracks across two frames
```

while the adapted tracks carried 109 observations in each of the 73 frames and
7957 in total — a full histogram of 73 observations per track. The message named
the one thing that was not wrong.

Instrumenting `solve_camera_tracks` showed two calls per solve: the seed
evaluation with 109 tracks, then the final solve with **1** track and 73
observations. `apply_track_filters` had removed 108 of 109 tracks, because
`filter_max_error` is compared against the solve's per-track residual and the
shot solves at 1.3 px, not 0.18 px. One track cannot satisfy
`min_shared_tracks = 8`, so the bootstrap failed. The reason it computed —
"bootstrap frames do not constrain depth" — was then thrown away by a `?` at
`let (second_pose, _) = bootstrap?;`.

A third fault hid both. `CameraSolveEvent::Done` handled `Err` by setting
`self.status` only. The status bar is transient and the panel reads its numbers
from the node, so a failed solve left the Solve tab showing the previous run's
figures with no indication that anything had happened.

### Changes

`src/engine/tracking3d.rs` gains `solve_camera_tracks_verbose`, returning
`Result<CameraTrackSolution, String>`; `solve_camera_tracks` becomes a `.ok()`
wrapper so existing callers are unchanged. Every early return now carries a
distinct reason: empty range, no observations, no track ids, no frame sharing a
track with frame 0, too few shared tracks (with the counts), and the bootstrap
failure (which names the two frames, the shared-track count and the fact that
the count is not the problem).

`src/engine/tracking3d_solve.rs` calls the verbose entry point and reports
`format!("solve failed: {reason}")`. It also guards the filter: if applying it
would leave fewer tracks than `min_shared_tracks.max(MIN_PNP_POINTS)`, the error
gate is skipped, `apply_track_filters` runs again with `filter_enabled = false`
so authored exclusions still apply, and a note is appended to the report status.
`CameraSolveSettings` already derived `Clone`, so the second pass costs one
clone of a small struct.

`src/app.rs` writes the failure into `solve_status` on the node and marks the
project dirty.

`src/model/node.rs` raises `Maximum Track Error (px)` from 0.15 to 2.0. The
parameter is compared against the solve residual, so the old default rejected
every track on real footage; 2.0 sits under the 3 px Inlier Threshold and above
a normal 1080p residual.

`src/ui/params.rs` doubles the inspector body text from 9 pt to 18 pt through
`CAM_TRACKER_TEXT`, with headings at `CAM_TRACKER_HEADING` (19 pt). Rows that
share a line with that text now use `horizontal_wrapped` so they wrap instead of
clipping; the per-track table drops `.small()` and scrolls on both axes. The
`Average Solve Error` band derives from the Inlier Threshold instead of a fixed
0.1 px gate. `Import fSpy…` moves to `camera_tracker_camera_controls`, which now
takes `frame`, `auto_key` and `changed`. `camera_tracker_ground_controls` moves
from the Solve tab to the top of `camera_tracker_export_controls`, gains an
introductory paragraph explaining the cross-tab dependency on the Ground column,
and is retitled `Ground Survey`.

### Measurement

Same project, same 73 frames, 22 mm authored, after the clean-up:

| | Before | After |
|---|---|---|
| Solve result | error, no keys written | 73/73 frames, RMS 1.2756 px |
| Inliers | — | 5548 / 7957 |
| Tracks reaching the solver | 1 (filter) | 109 (filter skipped, exclusions kept) |
| Panel after a failure | previous numbers, no reason | reason written to `solve_status` |

### Validation

```text
cargo check --all-targets                          PASS
cargo test --release --lib                         1039 passed / 0 failed / 5 ignored
cargo test --release --bins                        2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                            212 files OK
portable extracted SHA256SUMS.txt                  212 files OK, 213 extracted files
portable extracted --selftest                      PASS
extracted --selftest PNG hash                      unchanged
```

Two new tests: `track_filter_that_would_destroy_the_solve_is_skipped` (a
zero-pixel gate still produces a solved camera, `filtered_tracks == 0`, and the
status names the skip) and
`solver_names_the_geometry_reason_instead_of_the_track_count` (twelve tracks
that never move fail with a geometry reason and never with the shared-track
message). The library count moved from 1037 to 1039.

```text
dist/Noda-Portable/noda.exe
                            05e0dced822c7c94be8410a460f90bb1883a2a40cab5cc64a754f87cba1770e1
dist/Noda-Portable-2026-12-08-solve-reliability-ui.zip
                            52f40fba0d106421adea37c1a0e9205a8d6fe165df61f6beb6fe7e4e203639f1
extracted --selftest PNG
                            5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

## 2026-12-08 — Inspector text 13 pt

18 pt was readable but oversized; the Camera Tracker 3D body text is now 13 pt
with 14 pt headings, and the whole node follows the same two constants.

| Item | Before | After |
| --- | --- | --- |
| Body text | 18 pt | 13 pt |
| Headings | 19 pt | 14 pt |
| Track table header / cells / verdict | 11.5 pt (Body style) | 13 pt |
| `Track Quality` collapsing header | 11.5 pt | 14 pt |

### Validation

```text
cargo check --all-targets                          PASS
cargo test --lib                                   1040 passed / 0 failed / 5 ignored
cargo test --bins                                  2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                            212 files OK
portable extracted SHA256SUMS.txt                  212 files OK, 213 extracted files
portable extracted --selftest                      PASS
extracted --selftest PNG hash                      unchanged
```

One new test: `camera_tracker_text_stays_in_the_readable_band` holds the size
inside 12–15 pt, keeps the heading exactly one point above the body, and keeps
the body above the app's 11.5 pt `Body` style. The library count moved from
1039 to 1040.

`SHA256SUMS.txt` is now BOM-free with LF endings. The previous manifests used a
BOM and CRLF, so `sha256sum -c` failed on every line; the manifest now verifies
with the stock tool instead of a bespoke script.

```text
dist/Noda-Portable/noda.exe
                            2a61d34f1707e1f66cf49eb553657b999e74712819272a495584ae23b7970adb
dist/Noda-Portable-2026-12-08-inspector-text-13pt.zip
                            183bf294da964b127e4f89f069bf1ade78a7bbd6272b4b52c99fc8337d617b3d
extracted --selftest PNG
                            5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

## 2026-12-08 — Inspector and gizmo pass

| Item | Before | After |
| --- | --- | --- |
| Transform 2D Move response | 0.35 of pointer delta | 0.07 (`TRANSFORM_DRAG_SLOWDOWN` 0.2) |
| Transform 2D rotation response | 1:1 | 0.2 |
| Transform 2D scale exponent | 0.55 | 0.11 |
| Numeric box beside a slider | clamped to the parameter range | unbounded, same drag speed |
| Linked X/Y partner | clamped to the range | follows the delta freely |
| Adjust HSV Value | box only | box + slider over −1…2, writes back only when moved |
| Adjust HSV Hue | slider only | colour strip above the slider |
| File Out | viewable: no · render: menu only | viewable · `Render` + `Range` in its action row |
| Inspector action row | `ui.horizontal`, clipped under ~350 px | `horizontal_wrapped` |
| Reset | `Reset All` in header + duplicate in footer | one `Reset`, immediately after Presets |

The clipping was the real cause of "File Out only has Presets": at 340 px the
row ended at x=349 with `AutoKey` half off the panel and `Bypass` never drawn,
so both were unreachable on every node, not just FileOut. The footer Reset was
also worse than the header one — it replaced `node.params` wholesale instead of
matching by key, so it could drop parameters a newer version had added.

### Validation

```text
cargo check --all-targets                          PASS
cargo test --lib                                   1042 passed / 0 failed / 5 ignored
cargo test --bins                                  2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                            212 files OK
portable extracted SHA256SUMS.txt                  212 files OK, 213 extracted files
portable extracted --selftest                      PASS
extracted --selftest PNG hash                      unchanged
```

Two new tests: `adjust_hsv_draws_the_hue_strip_above_its_slider` renders the
inspector headlessly and counts gradient meshes (1 for Adjust HSV, 0 for
Grade), and `adjust_hsv_value_gets_a_slider_without_a_bounded_range` pins the
unbounded box plus its soft window. Three tests changed with the behaviour they
described: the gizmo rotation expectations now scale by
`TRANSFORM_ROTATE_DAMPING`, `view Output1` routes a FileOut into the viewer
instead of rejecting it, and the graph header button is expected on a FileOut.
The library count moved from 1040 to 1042.

```text
dist/Noda-Portable/noda.exe
                            28e5c3e9801b73c580ab9d4b7394c113ea454c1ef11cfd3a85c0af55a6249352
dist/Noda-Portable-2026-12-08-inspector-gizmo-pass.zip
                            0f79b42fdcf17037022d957ffe775e65d2020f3ca8ae9c49399d78f0d85b3c2c
extracted --selftest PNG
                            5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

## File Out render and File In playback cache — 2026-12-08

### What changed

| Item | Before | After |
| --- | --- | --- |
| FileOut still write | authored resolution | fitted to project format, resize reported |
| FileOut range write | frame rejected, empty container | every frame fitted, fitted count reported |
| Movie FileIn playback | new FFmpeg + full rescan per frame | one sequential decoder for up to 16 frames |
| Backwards movie scrub | new FFmpeg + full rescan | bounded decoded-frame cache |
| Movie seek / colour-flag change | same decoder path | new stream at the exact requested frame |
| Decoder failure | — | frame-accurate `select` fallback |

The root cause was measured, not guessed: `Comps/CameraTrack_V02.noda` has a
3840×2160 FileIn plate, a 1920×1080 project format and FileOut format index 8
(MP4). `MovieWriter::write_frame` returned
`frame is 3840x2160, movie is 1920x1080`; `finish()` still wrote a 261-byte
container. A one-off harness using the shipped `fit_to_format()` helper wrote
three frames from that exact project: 3840×2160 → 1920×1080 on every frame,
**415,159 bytes**, `ffprobe` reporting three frames at 1920×1080. The harness
was removed after the check; the permanent regression tests cover the same
mismatch with generated frames.

The playback cache reuses the FFmpeg process only for full-resolution,
forward playback (`target.is_none()`). Tracker analysis keeps its existing
proxy stream and single-use frames, so cached viewer frames cannot displace the
small analysis proxies or change tracker measurements.

### Validation

```text
cargo check --all-targets                          PASS
cargo test --lib                                   1046 passed / 0 failed / 5 ignored
cargo test --bins                                  2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
real CameraTrack_V02 FileOut export                415,159 bytes, 3 frames, 1920x1080
portable SHA256SUMS.txt                            212 files OK
portable extracted SHA256SUMS.txt                  212 files OK, 213 extracted files
portable extracted --selftest                      PASS
extracted --selftest PNG hash                      unchanged
```

Two new tests: `native_playback_stream_matches_frame_exact_decode` compares
streamed frames with `frame()` on a generated clip, and
`movie_file_in_reuses_one_decoder_across_playback_frames` proves that three
played frames share a decoder, a backwards scrub does not advance it, and
`clear_files()` drops the stream. Both ran with FFmpeg available; no test was
skipped.

```text
dist/Noda-Portable/noda.exe
                            d9a1352a314939916bcee22b149ce6fd027822bbcd8b277060170b345dfd0f3d
dist/Noda-Portable-2026-12-08-fileout-cache.zip
                            9b9a799e0c1b5f75b2e8f6f6d5466fff23226ef14aa6608a4c49c11fe69f50c8
extracted --selftest PNG
                            5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

## Transform 2D gizmo, second pass — 2026-12-08

| Item | Before | After |
| --- | --- | --- |
| Ring radius | `0.22` of shorter side, 40..140 px | `0.11`, 20..70 px |
| Painted scale square | 9 px | 4.5 px |
| Painted rotate dot | 5 px | 2.5 px |
| Painted centre crosshair | ±7 px | ±3.5 px |
| Handle / ring hit radii | 14 / 9 px | unchanged |
| Global drag slowdown | 0.2 (5x slower than original) | 0.1 (10x slower than original) |
| Move / rotation / scale response | 0.07 / 0.2 / exponent 0.11 | 0.035 / 0.1 / exponent 0.055 |

The first pass reported "still too fast" and "2x too big", so both numbers were
halved rather than inventing a new interaction model. Hit radii were kept
large: the visible handles are smaller, but grabbing them is not harder.

### Validation

```text
cargo check --all-targets                          PASS
cargo test --lib                                   1048 passed / 0 failed / 5 ignored
cargo test --bins                                  2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                            212 files OK
portable extracted SHA256SUMS.txt                  212 files OK, 213 extracted files
portable extracted --selftest                      PASS
extracted --selftest PNG hash                      unchanged
```

Two new tests: `transform_gizmo_stays_half_the_old_painted_size` pins the ring
(on a 400x300 rect: 33 px, down from 66; capped at 70, down from 140) and the
painted handle sizes, while asserting that hit radii remain larger than the
painted handles. `transform_drag_is_at_least_twice_slower_than_the_first_pass`
pins a 0.05..0.1 band for the global slowdown so it cannot silently drift back
up. The scale-direction test was changed to derive its expectations from the
ring radius instead of hard-coded pixel distances.

```text
dist/Noda-Portable/noda.exe
                            e7fa23f22e82bf1bd9a0b63c1b58a86a4d604f2411c2d154ddd8a4650566c3ad
dist/Noda-Portable-2026-12-08-gizmo-half.zip
                            41365817f841e01bb2f1c3ad0c96a44a8ea19ae583409389b8717879ae2d3a13
extracted --selftest PNG
                            5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

## Direct-manipulation Transform gizmo + File Out Render — 2026-12-08

### Diagnosis

The inspector's Render button was probed headlessly in both the wide and
narrow header layouts: a simulated press and release pushes exactly one
`Action::RenderNode(1)`. The click was never dropped. The real defect was in
the destination: on a movie FileOut, `RenderCurrent` called
`write_still_display()` with the movie format, which opens `MovieWriter` and
replaces the finished range clip with a one-frame movie at the same path.
That is indistinguishable from "the button does nothing".

The gizmo had the same class of mismatch: `apply_transform_drag()` multiplied
every pointer delta by a damping factor and integrated it into the live value.
The handle therefore never arrived at the cursor, and halving the factor twice
only made it arrive more slowly. Damping was removed from normal drags rather
than retuned again.

### What changed

| Item | Before | After |
| --- | --- | --- |
| Move drag | `delta * 0.035`, integrated | exact pointer position from press snapshot |
| Rotate drag | `delta * 0.1`, integrated | 1:1 accumulated pointer angle |
| Scale drag | `ratio.powf(0.055)` | `pointer projection / press projection` |
| Ctrl/Cmd drag | 0.3 of the damped value | 30% toward the exact target |
| Press snapshot | not stored | `TransformDrag::start`, live values kept for painting only |
| FileOut Render target | first output node | the FileOut being edited (`RenderNode(id)`) |
| Movie Render output | one-frame movie over the range file | `Test.0018.png` preview beside it |

### Validation

```text
cargo check --all-targets                          PASS
cargo test --lib                                   1051 passed / 0 failed / 5 ignored
cargo test --bins                                  2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                            212 files OK
portable extracted SHA256SUMS.txt                  212 files OK, 213 extracted files
portable extracted --selftest                      PASS
extracted --selftest PNG hash                      unchanged
```

Four new tests: `transform_move_handle_is_hooked_to_the_pointer_until_release`
checks three absolute pointer positions and the Ctrl/Cmd opt-out,
`transform_scale_handle_reaches_the_pointer_without_compounding` checks that
successive 1.5x / 2.0x / 0.75x targets do not accumulate,
`movie_render_button_writes_a_preview_beside_the_movie` pins the preview path
for both plain and padded movie names, and
`fileout_inspector_render_button_targets_that_node` clicks the real inspector
widget headlessly and asserts `RenderNode(1)`. The old damping-band test was
removed because the damping constants no longer exist.

```text
dist/Noda-Portable/noda.exe
                            681b347b3eaad416e55be92310f3d34e5bd25923c62113f0e9665965c04be9e4
dist/Noda-Portable-2026-12-08-direct-manipulation.zip
                            af924090bfc08a53642f0c78688e1b24a742e4a3b7f4463fce7e3c4ca2674f00
extracted --selftest PNG
                            5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

## Live viewer drags and Graph Editor F framing — 2026-12-09

| Behaviour | Before | After |
| --- | --- | --- |
| Viewer parameter drag | dirty frames deferred while any pointer was down, downstream picture one frame late | `viewer_edit_pending` requests a Preview rebuild on the same frame |
| Node-layout drag | deferred | unchanged: still deferred, full refresh waits for release |
| `F` on Curve tab | routed to the dope-sheet branch with `Rect::NOTHING`, 80 px fallback zoom | routed to `CurveEditor`, frames with the real curve plot |
| `F` just after switching tabs | stale/cleared rect could use the fallback | last curve geometry retained across tab switches |

### Validation

```text
cargo check --all-targets                          PASS
cargo test --lib                                   1054 passed / 0 failed / 5 ignored
cargo test --bins                                  2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                            212 files OK
portable extracted SHA256SUMS.txt                  212 files OK, 213 extracted files
portable extracted --selftest                      PASS
```

Three new tests: `viewer_parameter_drag_renders_live_while_the_pointer_is_down`
pins the rebuild request while a pointer is down,
`f_frames_keys_in_the_hovered_animation_editor` checks the Timeline / Dope /
Curve routing with the other editor's rect cleared, and
`curve_tab_f_uses_the_curve_plot_width_not_the_cleared_dope_rect` checks that a
34-frame span occupies more than 450 px with the real 490 px plot and under
100 px with the old empty rect.

```text
dist/Noda-Portable/noda.exe
                            bcee49e70f6f23c5e666872f0cafd0f26ec58df6e617588eea2050d778a902fa
dist/Noda-Portable-2026-12-09-live-viewer-f-framing.zip
                            eb77ed5806c75de330e02db0d1a6d7fa7d4cffb210838588845d8c690914da2d
extracted --selftest PNG
                            5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

## Contrast Lum manual entry — 2026-12-09

| Behaviour | Before | After |
| --- | --- | --- |
| Contrast Lum slider | 0.75–1.25 | unchanged |
| Numeric entry above 1.25 | clamped back to 1.25 on the next repaint | kept, e.g. 2.0 |
| Slider drag | wrote the parameter directly | writes a clamped copy only when moved |

`egui::Slider` clamps the value it receives on every repaint. Any slider range
narrower than the parameter's authored range now uses `add_soft_slider_f32`,
which already protected Adjust HSV's unbounded Value. This is general, not a
ContrastLum-only special case: other narrow windows get the same treatment.

A second report about Brightness and other nodes after Transform 2D could not
be reproduced. CPU rendering with and without an upstream Transform, the
inspector controls and auto-insertion into a downstream link were all checked;
`brightness_applies_after_an_upstream_node` now pins the render chain.

### Validation

```text
cargo check --all-targets                          PASS
cargo test --lib                                   1056 passed / 0 failed / 5 ignored
cargo test --bins                                  2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                            212 files OK
portable extracted SHA256SUMS.txt                  212 files OK, 213 extracted files
portable extracted --selftest                      PASS
```

```text
dist/Noda-Portable/noda.exe
                            933761090aafc17578d3cd1316953f8336487a2533dab89dfcdc4af01a8f0428
dist/Noda-Portable-2026-12-09-contrast-manual-entry.zip
                            359b60b874462ed15bbb1e2e5723657c0e5b0fca692f6f43eb205fa64cb78197
extracted --selftest PNG
                            5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

## Camera 3D backdrop and FBX import — 2026-12-09

| Behaviour | Before | After |
| --- | --- | --- |
| Camera 3D still reference | no in-node option | Backdrop image, enable toggle, opacity and distance |
| Backdrop in scene | n/a | drawing aid only; not pickable, not compiled, not rendered |
| FBX camera import | unsupported | ASCII/binary FBX 7.x camera, lens and animation curves |

The new `src/engine/fbx.rs` parses the generic FBX node tree without adding a
dependency. It interprets only camera models, their lens properties and the
`AnimationCurve` chains attached to them. `apply_fbx_camera()` in the inspector
replaces the camera node's transform and lens keys with linear samples.

### Validation

```text
cargo check --all-targets                          PASS
cargo test --lib                                   1061 passed / 0 failed / 5 ignored
cargo test --bins                                  2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                            212 files OK
portable extracted SHA256SUMS.txt                  212 files OK, 213 extracted files
portable extracted --selftest                      PASS
```

```text
dist/Noda-Portable/noda.exe
                            cb43aeabb7a561f71a9638747cc91a05f9875ff2f78db50ee30dae5c7f59b1a4
dist/Noda-Portable-2026-12-09-camera3d-backdrop-fbx.zip
                            2ebe11729895468ac47b93698f4d244aae4d1b27bfa503ae1ed4156e7a7a1bd1
extracted --selftest PNG
                            5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

## Floating panes and real-world FBX import — 2026-12-09

| Behaviour | Before | After |
| --- | --- | --- |
| Main panes | fixed docked slots | detach/attach and maximise icon in every pane header |
| Second monitor | not possible | detached panes are native windows with persisted monitor-space geometry |
| Workspace layout | divider ratios only | per-workspace docked/floating state, with a reset command |
| FBX import | synthetic fixtures only | Blender and Maya binary FBX 7.x files parsed correctly |

The FBX fixes cover the binary node-name length prefix, absolute end offsets,
child-list NULL records, one-byte `C` bool properties, typed `NodeAttribute`
camera lenses, and inch-to-millimetre `FilmWidth` conversion. Animated film
width is sampled as well as focal length.

### Validation

```text
cargo check --all-targets                          PASS
cargo test --lib                                   1063 passed / 0 failed / 5 ignored
cargo test --bins                                  2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                            212 files OK
portable extracted SHA256SUMS.txt                  212 files OK, 213 extracted files
portable extracted --selftest                      PASS
```

```text
dist/Noda-Portable/noda.exe
                            f024a550efd8f71b5f9c46a66f5bba71c7e7d0affffebe3bb23d600550a296a1
dist/Noda-Portable-2026-12-09-floating-panes.zip
                            5d99e9cac05e98c3c700d10804bb2c063a420c58681817c98cfc988615303d50
extracted --selftest PNG
                            5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```


## Camera 3D live IMG backdrop — 2026-12-09

| Behaviour | Before | After |
| --- | --- | --- |
| Camera backdrop | external still chosen in Parameters | optional IMG socket accepts any comp branch; connected input wins |
| Parameter picker | always editable | `Show Background` / `Background Image` hidden while IMG is wired |
| Mixed data/image node | Camera 3D had no image socket | IMG plate added without turning the camera into an image filter |
| Old projects | saved with no IMG slot | socket added on load |

### Validation

```text
cargo check --all-targets                          PASS
cargo test --lib                                   1066 passed / 0 failed / 5 ignored
cargo test --bins                                  2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                            212 files OK
portable extracted SHA256SUMS.txt                  212 files OK
portable extracted --selftest                      PASS
```

```text
dist/Noda-Portable/noda.exe
                           49cefb89c3548433f330e47dfcccda93f2567d68eb7254cb6557708ebe1a76f5
dist/Noda-Portable-2026-12-09-camera-img-backdrop.zip
                           a1dcb825ff603702819c9209d6b9857e01e95d37204a5f4702febc38202a5418
extracted --selftest PNG
                           5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```


## Camera 3D inspector layout — 2026-12-09

| Behaviour | Before | After |
| --- | --- | --- |
| Camera 3D parameters | one long flat grid | Translate/Rotate/Scale open; Lens/Distortion/Backdrop folded behind triangles |
| FBX import | bottom of the inspector | directly under the node header |
| Parameter information | reset hint only | explanatory tooltip on titles, switchable in Preferences |
| Other nodes | unchanged | unchanged, except the global tooltip preference |

### Validation

```text
cargo check --all-targets                          PASS
cargo test --lib                                   1069 passed / 0 failed / 5 ignored
cargo test --bins                                  2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                            212 files OK
portable extracted SHA256SUMS.txt                  212 files OK
portable extracted --selftest                      PASS
```

```text
dist/Noda-Portable/noda.exe
                           e5d626c856a7812bec0a43b55907ca9534487ec78ed3b5246c21cb92b2c70d51
dist/Noda-Portable-2026-12-09-camera3d-inspector.zip
                           07381578e733e914a2515de1834ccddbe79ac984408904e7dd483703fb0cd853
extracted --selftest PNG
                           5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```


## Parameter drawers everywhere — 2026-12-09

| Behaviour | Before | After |
| --- | --- | --- |
| Drawers | Camera 3D only | every grouped node except Viewer, File In and File Out |
| Marker | Unicode triangle rendered as a square | filled triangle matching egui's CollapsingHeader / Driven controls |
| Defaults | Camera 3D specific | primary groups open, secondary groups folded |
| Ungrouped nodes | flat grid | unchanged |

### Validation

```text
cargo check --all-targets                          PASS
cargo test --lib                                   1070 passed / 0 failed / 5 ignored
cargo test --bins                                  2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                            212 files OK
portable extracted SHA256SUMS.txt                  212 files OK
portable extracted --selftest                      PASS
```

```text
dist/Noda-Portable/noda.exe
                           b504b43788bc9ddf050f2a67dc649f149207db301ec1b66c020d49580e41bcfa
dist/Noda-Portable-2026-12-09-parameter-drawers.zip
                           913fdc16193e94a6056db1d104e9e7fe2f3fd81814ae58dcaae0a44612ad0f54
extracted --selftest PNG
                           5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```


## No animation controls on File I/O and Viewer — 2026-12-09

| Behaviour | Before | After |
| --- | --- | --- |
| File Out inspector | AutoKey / Key All / Clear Keys / Viewer toggle | render controls only |
| File In inspector | key squares and animation buttons | no animation controls |
| Viewer inspector | key squares and animation buttons | no animation controls |
| File Out in node graph / `view` script | viewable | no Viewer action |

### Validation

```text
cargo check --all-targets                          PASS
cargo test --lib                                   1072 passed / 0 failed / 5 ignored
cargo test --bins                                  2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                            212 files OK
portable extracted SHA256SUMS.txt                  212 files OK
portable extracted --selftest                      PASS
```

```text
dist/Noda-Portable/noda.exe
                           701063906f1d46ac4873a8236300265b805e38dcffd80fc43f2abfb8c6186db3
dist/Noda-Portable-2026-12-09-no-anim-io-viewer.zip
                           804afa73ef68c71ede8a0d379f4d8b07dcf23dabcb7a8d0c31e0d9984551b1ea
extracted --selftest PNG
                           5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b


## Scene 3D node growth — 2026-12-09

| Behaviour | Before | After |
| --- | --- | --- |
| Scene 3D tile | fixed 150×34 box | 150×60 for a fresh two-object hub |
| Object sockets | five dots squeezed into a thin body | one 20 px row each; five objects give 150×120 |
| Title strip | always 21 px | grows with the tile up to 54 px |
| CAM / OUT | top and bottom edges | unchanged, so wiring conventions stay the same |
| Render path | — | unchanged; graph presentation only |

The change is confined to `Node::size()` in `src/model/graph.rs` and the
shared header geometry in `src/ui/graphview.rs`. Project files store no node
size for Scene 3D, so old comps pick up the taller tile on load without a
migration.

### Validation

```text
cargo check --all-targets                          PASS
cargo test --lib                                   1074 passed / 0 failed / 5 ignored
cargo test --bins                                  2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                            212 files OK
portable extracted SHA256SUMS.txt                  212 files OK
portable extracted --selftest                      PASS
```

```text
dist/Noda-Portable/noda.exe
                           fc6822bdebb99ddee0586a2cf89ee2e25ea29fab1086c3472705ded84e946cd5
dist/Noda-Portable-2026-12-09-scene3d-node-growth.zip
                           86047489014fffbf4d67d987e754f4cf174619d4f0e15273fb78748b4c73ec22
extracted --selftest PNG
                           5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```


## Camera Tracker 3D distribution gate — 2026-12-09

The first gate targeted Camera 3D by mistake and is superseded by this build.
Camera 3D and every other 3D tool remain active; only the 3D solve is withheld.

| Surface | Before | After |
| --- | --- | --- |
| Shelf / Add Tool menu / node menu | Camera Tracker 3D offered | not listed |
| Script `CameraTracker3D(...)` | created a node | refused with a clear error |
| Auto Track / Solve | ran on the tracker | reports that the build is disabled |
| Validation scene / solve export | available | reports that the build is disabled |
| Saved projects | — | still load; a tracker in an old comp is inert |
| Camera 3D and other 3D nodes | active | unchanged and fully active |

The single gate is `CAMERA_TRACKER_3D_ENABLED` in `src/model/node.rs`. Creation
paths call `NodeKind::is_creatable()` / `creatable_of_category()`. The kind
stays in `NodeKind::ALL` so class-name parsing and project migration are not
disturbed; the solver is only blocked at its creation and action entry points.

### Validation

```text
cargo check --all-targets                          PASS
cargo test --lib                                   1076 passed / 0 failed / 5 ignored
cargo test --bins                                  2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                            212 files OK
portable extracted SHA256SUMS.txt                  212 files OK
portable extracted --selftest                      PASS
```

```text
dist/Noda-Portable/noda.exe
                           1df2ae48af3102a1aa8e10f3585824c084789411c088fc75ef18788d22ddaa72
dist/Noda-Portable-2026-12-09-camera-tracker3d-disabled.zip
                           00105f2c94ee7c0e30be450357808a42cf32f2af60350793dd841483f357f2ee
extracted --selftest PNG
                           5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

## Per-drawer Link X/Y and larger drawer titles — 2026-12-09

Transform 2D used one node-wide **Link X/Y** switch, so linking Translate also
linked Scale and Pivot. Each drawer now owns its link state.

| Surface | Before | After |
| --- | --- | --- |
| Link X/Y scope | one toggle per node | one toggle per drawer (`drawer:<group>`) |
| Transform 2D | Translate, Scale and Pivot linked together | Translate, Scale and Pivot link independently |
| Toggle placement | grey Controls row | value column of each drawer header |
| Ungrouped pairs (Corner Pin) | Controls row | unchanged: node-wide Controls checkbox |
| Drawer title size | 9.0 (smaller than the controls) | 12.5, i.e. `theme::PARAM_LABEL` + 2 |
| Parameter name size | 10.5 in the grid, 9.5 in Roto/Retime/ColorLookup | `theme::PARAM_LABEL` everywhere |

`theme::PARAM_LABEL` (10.5) and `theme::DRAWER_TITLE` (12.5) are the single
source of truth for these two sizes. `linkable_drawer_groups()` decides where
the toggle lives: a node with grouped linkable pairs puts one checkbox in each
of those headers and drops the Controls-row one; a node with no such group
keeps the node-wide fallback. `group_has_linkable_xy()` requires both halves of
a pair to sit in the same drawer, so Translate can never drag Scale.

### Validation

```text
cargo check --all-targets                          PASS
cargo test --lib                                   1078 passed / 0 failed / 5 ignored
cargo test --bins                                  2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                            212 files OK
portable extracted SHA256SUMS.txt                  212 files OK
portable extracted --selftest                      PASS
```

```text
dist/Noda-Portable/noda.exe
                           1acb4b64e806ca919f505df841737edcb50137df90ff340ac541541c00cf0a25
dist/Noda-Portable-2026-12-09-per-drawer-link-xy.zip
                           22a8a20f58c29891cab55fc902786fa5e5b2d23a1bfa03de834fb2ec88698cf7
extracted --selftest PNG
                           5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

## Material 3D channel sockets — 2026-12-09

Material 3D had one data socket, HEIGHT. It now carries one image per PBR
channel, and a wired plate takes over the control it drives.

| Surface | Before | After |
| --- | --- | --- |
| Material 3D sockets | `HEIGHT` | `HEIGHT`, `COLOR`, `METAL`, `ROUGH`, `CO` |
| Node tile | 150 × 34 | 150 × 100 (20 px per socket) |
| Graph captions | all five read `IN` | each socket named |
| Inspector | flat Inputs list | one row per channel, inside its drawer |
| Wired channel | no effect | slider greyed and inert, tooltip names the source |
| Base Colour plate | — | replaces the albedo (picker neutralised to white) |
| Metallic / Roughness plate | — | luminance per texel |
| Cutoff plate | — | per-texel alpha threshold |
| Saved comps | — | gain four empty sockets on load; HEIGHT keeps slot 0 |

Slot constants live in `src/model/graph.rs` (`MATERIAL_HEIGHT_SLOT` … 
`MATERIAL_CUTOFF_SLOT`, `MATERIAL_INPUT_COUNT`). The compiler carries them as
`MaterialSources`, which the renderer resolves at the current frame, exactly as
it already did for HEIGHT. `PbrMaterial` gained `metallic_texture`,
`roughness_texture` and `cutoff_texture` with `metallic_at`, `roughness_at`,
`cutoff_at` and a `shade_at` BRDF entry; the rasteriser now shades per texel and
reads the cutoff per texel. The opt-in GPU preview still uploads the authored
scalars, which is why METAL and ROUGH are not neutralised in the compiler.

### Validation

```text
cargo check --all-targets                          PASS
cargo test --lib                                   1084 passed / 0 failed / 5 ignored
cargo test --bins                                  2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                            212 files OK
portable extracted SHA256SUMS.txt                  212 files OK
portable extracted --selftest                      PASS
```

```text
dist/Noda-Portable/noda.exe
                           c3ddca6a67556566d89ab89ba90fac76079b3bf3e78ee57926b4b8d8ffdef475
dist/Noda-Portable-2026-12-09-material3d-channels.zip
                           5dee2fe5b649108bafdf3b9dc2c63720933860ba8ec04682d40c05c091422ef9
extracted --selftest PNG
                           5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

## Model 3D multi-format import — 2026-12-09

Model 3D reads four formats, dispatched by extension in
`src/engine/scene/import.rs` (`.glb`, `.gltf`, `.obj`, `.fbx`). The open dialog
offers a combined filter plus one per format.

### What changed

`src/engine/scene/model.rs` is new and owns the interchange type: `Model`,
`ModelPart`, and the sampled animation (`Animation`, `AnimNode`, `PartAnim`,
`Vec3Track`, `RotateTrack`). `Model::part_world(index, time)` returns the baked
rest matrix for a static file and the evaluated hierarchy matrix for an
animated one, so every caller can use it unconditionally. Tracks clamp at their
ends and `time_for_frame` maps project frames to model seconds, which makes a
scrub deterministic regardless of the render range.

`gltf.rs` gained text-glTF support. Buffers and images now resolve through a
`Sources` struct holding a buffer list and an optional base directory, so a
`.gltf` can read sibling `.bin` files, base64 `data:` URIs and external image
files. `BufferDef`/`BufferViewDef` carry buffer indices; `ImageDef` carries a
`uri`. `base64_decode` and `percent_decode` are local helpers, so no new crate
was added.

`obj.rs` is new: it splits faces into one part per `o`/`g`/`usemtl` run and
reads a `.mtl` library for `Kd`, `Ke`, `Ns` (remapped to roughness), `d`/`Tr`
and `map_Kd`, with map option flags stripped. `fbx_model.rs` is new: it reads
`Geometry` polygons, per-polygon material assignment, layer normals and UVs,
`Model` transforms (including `PreRotation`), materials and the
`AnimationCurveNode`/`AnimationCurve` TRS channels. `engine/fbx.rs` keeps its
container parser and now exposes `parse_tree` plus a public `Node`/`Prop`, so
binary and ASCII decoding is written once.

FBX conversions are folded into a single root matrix: translations are scaled
by `UnitScaleFactor / 100` (centimetres to metres) and Z-up files get a -90°
turn about X. Rotations keep FBX's default XYZ Euler order via
`euler_xyz_matrix`, which is deliberately not Noda's ZXY knob order.

`Model` construction moved out of `gltf.rs`, so `CompiledModel` now holds an
`Arc<Model>` produced by whichever loader ran. The rasteriser and the viewport
evaluate `model.world * part_world(index, time)` per part; `pick_model` uses the
same matrix so picking follows an animated silhouette.

Alembic is **not** implemented. `.abc` is recognised and refused with an
explanatory message rather than a generic unsupported-format error.

### Tests added

`model` (7), `gltf` (6, including an inline `data:` URI and a missing-buffer
case), `obj` (7, one of which loads the real `3DIcons/Camera.obj` Blender
export and checks its MTL colour and roughness), `fbx_model` (8, including
Z-up conversion, parent-child motion, per-polygon materials, sampled curves,
disk naming and cache reuse), `import` (3), and one engine render test
(`scanline_render_samples_an_imported_animation_per_frame`) that renders an
animated FBX at frame 0 and frame 24 and asserts the silhouette moves right.

### Validation

```text
cargo check --all-targets                          PASS
cargo test --lib                                   1113 passed / 0 failed / 5 ignored
cargo test --bins                                  2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                            212 files OK
portable extracted SHA256SUMS.txt                  212 files OK
portable extracted --selftest                      PASS
```

```text
dist/Noda-Portable/noda.exe
                           809324767625ec0923108d13fa54a5f204f82546109f21ea5e3812beffe3bef7
dist/Noda-Portable-2026-12-09-model-formats.zip
                           4dea557ac693fa3de875e2a2da2c8020b06b13644a0c8e0ba68fc6c44a9e508a
extracted --selftest PNG
                           5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

## Alembic import and glTF animation — 2026-12-09

The two gaps left open by the multi-format release are closed, against the two
reference assets the artist supplied: `SpiderBot.abc` (46 786 856 bytes) and
`SuzanneAnim.glb` (71 152 bytes).

### What changed

`src/engine/scene/alembic.rs` is new. It reads Ogawa and AbcCoreOgawa with no
external library and no HDF5:

* **Container** — 16-byte header (`Ogawa`, frozen flag, big-endian version 1,
  little-endian root offset), groups of `uint64` child offsets where the top bit
  marks a leaf blob and `0` is an empty slot, and blobs of `uint64` length plus
  payload.
* **Archive** — six root children: archive version, file version, top object,
  metadata string, time-sampling table, indexed metadata.
* **Objects** — property group first, child objects next, child-name table last
  with a 32-byte hash trailer that is skipped.
* **Properties** — the packed `uint32` header (type, size hint, POD type,
  extent, time-sampling flag, first/last-changed flag, metadata index), whose
  size hint decides whether the following numbers are 1, 2 or 4 bytes wide.
* **Samples** — scalar properties store one blob per sample, array properties
  store `[data, dimensions]` pairs, and every blob begins with a 16-byte key to
  skip. An array's element count follows from the payload length and the
  property extent when no dimensions are stored.

`AbcGeom_PolyMesh_v1` becomes a `Mesh`: faces are fanned into triangles, normals
are rebuilt with the new `Mesh::recompute_normals` when the file has no `N`
array, and `visible` hides an object. `AbcGeom_Xform_v3` `.vals` samples become
a `MatrixTrack`, which is a new whole-matrix track in `model.rs`, so shear and
non-uniform scale survive. Alembic's `M44d` multiplies row vectors, so matrices
are transposed into Noda's column-vector convention.

`gltf.rs` now reads `animations[].channels` and `samplers`. Interpolation is
`LINEAR`, `STEP` (expanded into held segments a linear sampler can evaluate) and
`CUBICSPLINE` (values kept, tangents dropped). Rotations are quaternions and
slerp along the short arc. The node hierarchy is kept instead of flattened, so a
parent channel carries its children, and `Animation` gained `part_node`, a
part-to-node table, because one node can carry several primitives.

Both formats forced one correction in `model.rs`: `PartAnim::local(t, rest)`
now **replaces** the channels a track carries and inherits the rest pose for the
channels it does not, instead of composing the track on top of `rest`. The old
compose double-applied the rest transform of any node authored away from the
origin, and would have dragged a rotation-only clip to the origin. FBX keeps its
Z-up to Y-up conversion in a synthetic parent node for the same reason, so
animating a root no longer discards it.

### Reference assets

```text
SuzanneAnim.glb   1 part, 968 triangles, 1 s, 2 LINEAR channels
                  translation z -4.7647 -> +2.5677 over frames 0..24
SpiderBot.abc     17 parts, 949 570 triangles, 250 samples, 10.375 s at 24 fps
                  archive metadata FramesPerTimeUnit=24.0, _ai_Application=Blender
                  world bounds (-42.9, -3.5, -46.5) .. (41.4, 118.2, 51.1)
```

Alembic is unitless and is imported without conversion, so the SpiderBot wants
**Scale** 0.01 on the node. Points, curves, cameras and deforming point
positions are out of scope; a deforming mesh imports at its first sample.

### Tests added

`alembic` (4: a one-triangle mesh through a hand-built Ogawa container, an
`xform` `.vals` array becoming a matrix track, non-Ogawa rejection, POD widths),
`gltf` (4: a GLB that translates and rotates its node, a rotation-only channel
keeping the authored translation, a stepped channel holding until its next key,
a GLB without animation staying static), `model` (2: a rotation-only track
keeping rest translation and scale, a whole-matrix track replacing every
channel), and `import` (the known-gap Alembic test was replaced by the
every-extension-has-a-loader test covering `.abc`).

### Validation

```text
cargo check --all-targets                          PASS
cargo test --lib                                   1122 passed / 0 failed / 5 ignored
cargo test --bins                                  2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                            212 files OK
portable extracted SHA256SUMS.txt                  212 files OK
portable extracted --selftest                      PASS
```

```text
dist/Noda-Portable/noda.exe
                           2f0c94e707fdc5d1ec64df47fd2b7593b51cc9bc955b777352a47c34e7a7d77d
dist/Noda-Portable-2026-12-09-alembic-gltf-animation.zip
                           5d437751f8cce63fe2cff43e1964e2c933ae7941b1a41fb4db76ca4e68f8bb15
extracted --selftest PNG
                           5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

## Light intensity lock and viewer size — 2026-12-09

Three defects reported from the inspector and the viewer header of
`Comps/Scene3D.noda`.

### Intensity travel and lock

`Light3D`'s `intensity` parameter keeps its authored `0 .. 100` range, but the
inspector now narrows its slider to `1 .. 5` through the existing
`param_slider_range` hook, which is what routes the row through
`add_soft_slider_f32` — the clamped-copy slider that lets a typed value live
outside the travel window without being pulled back on the next repaint. The
same hook already narrowed Contrast Luminance to `0.75 .. 1.25`.

The row gained a `Lock` checkbox backed by a new `intensity_lock` boolean
parameter, so the state is serialised with the node, undone with the undo stack
and reopened with the project. The toggle is drawn inside the Intensity row and
skipped as a row of its own; checking it wraps only the slider in
`add_enabled_ui(false, ..)`, which greys the handle and drops its interaction
while the `DragValue` above stays live. In a pane narrower than 240 px of value
column the toggle degrades to a bare box with the same tooltip, so the row
cannot overflow.

### Viewer size behind a camera

`viewer_full_size()` asked `upstream_of_kind(view, FileIn)` for the intrinsic
size of the displayed image. That breadth-first search crossed every node,
including a `Camera 3D` or `Projector 3D`, whose `IMG` socket is a viewing plate
rather than the composited raster. In `Comps/Scene3D.noda` the chain is
`Viewer1 <- Scanline Render1 <- Scene 3D1 <- Camera 3D1 <- FileIn1`, and
`FileIn1` is `C:/Users/MU/Pictures/Chambre.jpg`, **864 x 648**. The viewer
caption therefore read `864x648` while `Scanline Render1` renders **1920x1080**,
which `--project-render` confirms
(`project render id=11 frame=0 scale=1 -> 1920x1080`).

The search is now `upstream_file_in()`, which stops at a camera or projector, so
the viewer falls through to the rendered frame and reports the project format.
The same value feeds `edit_space_map` for mask editing, so painting over such a
comp is now keyed to the real frame size. A still reached through a plain filter
chain still reports its own intrinsic size.

### Tests added

`ui::params` (3: the intensity slider travelling 1..5 while the authored range
stays 0..100 and other light parameters keep their full travel, the lock
parameter defaulting to unlocked and carrying the right label and group, and a
headless draw of the Light inspector in both lock states proving a typed 500
survives a repaint), `app` (2: a camera plate is not the viewer size source —
which also asserts that the old greedy search does find it — and a composited
plate still reporting its intrinsic size, both through a filter and directly).

### Validation

```text
cargo check --all-targets                          PASS
cargo test --lib                                   1127 passed / 0 failed / 5 ignored
cargo test --bins                                  2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                            212 files OK
portable extracted SHA256SUMS.txt                  212 files OK
portable extracted --selftest                      PASS
extracted --selftest PNG  5d61a90d...              unchanged from the previous build
```

```text
dist/Noda-Portable/noda.exe
                           057f0522e0e9db3b8a68388eac2bb51b3c8c63ffde31b880372dc41942884d15
dist/Noda-Portable-2026-12-09-light-lock-viewer-size.zip
                           0c0fd6fb71cec846586f2bcff4717d4c35e00c317904c8dc030f1552aac932ea
extracted --selftest PNG
                           5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

## ContactSheet progress and Cryptomatte aliases — 2026-12-10

### Incremental ContactSheet build

A ContactSheet feeding a Viewer directly with two tiles or more is no longer
rendered synchronously. `engine::contact_sheet_tiles()` produces the shared tile
plan (node, frame, label) and `engine::contact_sheet_finish()` assembles it, so
the renderer and the viewer's incremental path cannot disagree on tile order,
frame numbers, labels or layout. The ContactSheet branch of `Renderer::eval`
now uses those helpers.

`SlateApp::advance_contact_sheet()` renders one tile per rebuild frame into the
renderer cache, assembles the tiles collected so far, and returns that partial
sheet as `self.image`. While it runs, `update()` keeps issuing rebuilds at the
scale the build started with instead of going through `rebuild_request()`, which
would idle as soon as `dirty` cleared. `contact_sheet_progress` feeds a
generalised `paint_compute_progress()` card in the viewer — the same Fusion-style
card as the Camera 3D solve, now titled `CONTACT SHEET Building` with a live
`done/total` fraction. When the last tile lands, the job clears and the normal
render supplies the final image from cache, with strength and mask applied as
usual. A graph, frame or format change restarts the job; only a *direct* viewer
input qualifies (`contact_sheet_view_node()`), since a partial sheet under
another operator would be misleading.

### Cryptomatte aliases (patch from the other WorkBuddy task)

The supplied patch was **already applied** verbatim in `src/engine/exr_io.rs`:
the marker `Accept the three common Cryptomatte spellings for one component:`
was present, the alias table accepted `R/r/red`, `G/g/green`, `B/b/blue` and
`A/a/alpha`, and `discovers_psyop_style_cryptomatte_channels` existed. Applying
the patch again would fail, so it was deliberately skipped. The requested
`cargo test --release discovers_psyop_style_cryptomatte_channels` passes.

### Tests added

`engine` (2: shared tile plan — including absolute, reversed frame ranges and
the label of each tile — and an incremental per-tile render whose partial
assemblies keep the final dimensions and whose final image matches the full
render pixel for pixel), `app` (1: only a direct ContactSheet gets the
incremental build, and one filter downstream hands it back to the normal path).

### Validation

```text
cargo check --all-targets                          PASS
cargo test --lib                                   1131 passed / 0 failed / 5 ignored
cargo test --bins                                  2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
cargo test --release discovers_psyop_style_cryptomatte_channels  1 passed
portable SHA256SUMS.txt                            212 files OK
portable extracted SHA256SUMS.txt                  212 files OK
portable extracted --selftest                      PASS
extracted --selftest PNG  5d61a90d...              unchanged from the previous build
```

```text
dist/Noda-Portable/noda.exe
                           63782f27657ae88973d3564fbe6eac6f77335d492eae96b6d98ef94028eca61a
dist/Noda-Portable-2026-12-10-contactsheet-progress.zip
                           be1d56211b310075e15df68db54f507f69a98d74c00139e99fb7c7dbdfcb15ac
extracted --selftest PNG
                           5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

## Roto layer drawers and stack — 2026-12-10

The hand-written Roto inspector did not use the foldable drawers available to
parameter-driven nodes. It now shares the Camera 3D drawer vocabulary: a
triangle painted by `params::paint_drawer_triangle`, a faint strong title and a
hover explanation, with fold state kept per node and section in egui temp data.
`Items`, `Planar Track`, the active paint-tool section, `Active Item`,
`Transform` and `Output & Motion Blur` are drawers; all start open except
`Planar Track`.

The Layers tab's Items sub-menu no longer uses one `CollapsingHeader` per
layer. `show_layer_stack()` builds a bounded `ScrollArea` of stacked cards:
layers are presented front first (matching compositing rather than storage
order), the first card gets a three-card glyph, an accent edge and a `FRONT`
badge, the last gets `BACK`, and each following card is slightly indented. The
window has a fixed height of 190 scaled pixels, so an arbitrarily deep stack
stays inside the inspector and egui shows the vertical scrollbar only when the
content exceeds it. The visible height and content height are returned by the
helper so a headless test can prove both bounds.

Information moved into tooltips as requested: layer name/count and front/back
position on the card header and badges, and on each item row the item label,
stored item number, position in layer, layer position, opacity, operator,
visible/locked state, plus the existing Visible/Locked/Use and operator
tooltips. Every drawer title and the add/duplicate/remove buttons carry hover
explanations. Item selection, visibility, lock, Use flags, operators and all
shape/transform knobs behave exactly as before.

### Tests added

`ui::roto` (4: drawer state is independent per node and per section; layer
help names front and back; item help carries stacking, flags and stored
number; a 12-layer/24-item stack reports content taller than its bounded
window and draws without editing the node).

### Validation

```text
cargo check --all-targets                          PASS
cargo test --lib                                   1135 passed / 0 failed / 5 ignored
cargo test --bins                                  2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                            212 files OK
portable extracted SHA256SUMS.txt                  212 files OK
portable extracted --selftest                      PASS
extracted --selftest PNG  5d61a90d...              unchanged from the previous build
```

```text
dist/Noda-Portable/noda.exe
                           e26ab3ca790949569342a30729ef44c38c60598159d047a754d4836ad2ccc950
dist/Noda-Portable-2026-12-10-roto-layer-drawers.zip
                           b232b4fa464a13ba90d815b9cd09565d17b601da59319787ed5731f948a3a616
extracted --selftest PNG
                           5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

## Isotropic Roto rotation and stable gizmo — 2026-12-10

Reported from `C:/Users/MU/Desktop/TestRoto.noda`: rotating a drawn Bezier with
the centre gizmo deformed the shape. The stored points are normalised 0..1,
and `engine::roto::transform_points` rotated them in that raw space. On a
1920x1080 frame that is a shear, not a rotation: measuring pairwise pixel
distances on the supplied comp gave a 32% error at 39 degrees.

The renderer now converts normalised x into square-pixel units with
`aspect = width / height`, rotates and scales there, then converts back.
`src/ui/viewer.rs` applies the identical mapping in
`roto_shape_transform_point`, `roto_shape_transform_vector` and
`roto_shape_inverse_point`, so point dragging, feather editing and the overlay
all invert the same transform. The two test items in the supplied comp now
show zero pixel-distance error under rotation.

The gizmo no longer derives its two arms from normalised bounding-box corners.
`roto_shape_gizmo_geometry` anchors on the transformed pivot and places the
rotate handle directly above and the scale handle directly to the right at a
clamped screen-pixel radius based on the item's extent; the extent is
rotation-invariant, so the cross keeps the same size and orientation. A shared
`roto_gizmo_item()` copy normalises the pivot for both painting and
hit-testing, removing the first-click mismatch where the hit test moved the
pivot after the handle had been drawn.

Existing projects keep their stored Rotate values but are interpreted with the
corrected transform, so an already-rotated item may need one re-trim; this is
documented in the README.

### Tests added

`engine::roto` (1: rotation preserves pairwise pixel distances at aspect
16/9), `ui::viewer` (2: a rotated overlay keeps pixel distances and the
inverse mapping round-trips; the gizmo's arms stay vertical/horizontal with an
unchanged radius across a 57-degree turn).

### Validation

```text
cargo check --all-targets                          PASS
cargo test --lib                                   1138 passed / 0 failed / 5 ignored
cargo test --bins                                  2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
--project-render supplied TestRoto.noda            PASS (1920x1080)
portable SHA256SUMS.txt                            212 files OK
portable extracted SHA256SUMS.txt                  212 files OK
portable extracted --selftest                      PASS
extracted --selftest PNG  5d61a90d...              unchanged from the previous build
```

```text
dist/Noda-Portable/noda.exe
                           38f668bb80625ed09b662ff029a2707c48b3eaedfa747e2cf0d6f2dbcc5dcc3d
dist/Noda-Portable-2026-12-10-isotropic-roto-rotation.zip
                           7f4875951856e04062349c87a864fe8efcf5d97ac62769a3a4a16f0e8aafc93b
extracted --selftest PNG
                           5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

## Defocus Z socket caption — 2026-12-10

`Node::input_labels()` already named Defocus's second socket `Z`, but the
graph's `port_caption()` collapsed every socket outside a short allow-list to
the generic `IN`. The depth input was therefore indistinguishable from the
beauty input on the node itself. The caption function now preserves a literal
`Z`; Relight 2D's depth socket benefits from the same rule. No wiring,
rendering or socket-side behaviour changed.

### Tests added

`ui::graphview` (1: Defocus captions are `IN`, `Z`, `M` and the Z port stays on
the left edge; Relight 2D also captions its depth socket `Z`).

### Validation

```text
cargo check --all-targets                          PASS
cargo test --lib                                   1139 passed / 0 failed / 5 ignored
cargo test --bins                                  2 passed / 0 failed
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                            212 files OK
portable extracted SHA256SUMS.txt                  212 files OK
portable extracted --selftest                      PASS
extracted --selftest PNG  5d61a90d...              unchanged from the previous build
```

```text
dist/Noda-Portable/noda.exe
                           f6c700e7dca09af67a617de8aeb22d42056cc8554c46d210c6481372b663bcaf
dist/Noda-Portable-2026-12-10-defocus-z-caption.zip
                           84d1e1e92562bf489e48e9103140a18e44449f4f389258139c9e747af4cce61e
extracted --selftest PNG
                           5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

## Node clipboard and instances — 2026-12-11

The Node Graph now supports Nuke-style node copy/paste and clones. `Ctrl+C`
stores the selected nodes in an internal clipboard; `Ctrl+V` pastes them with
their centre at the graph cursor. Knobs, bypass flags and links between the
copied nodes are preserved, links to existing nodes outside the copy are kept,
and multi-node layouts keep their relative positions. Pasted nodes are always
independent, including when the source was an instance.

`Alt+K` (and `Ctrl+Alt+K`) creates a Node instance: a separate graph tile with
its own name, position and input wires, but knobs shared with the master and
with every sibling instance. `src/model/graph.rs` stores the relation in
`Node::instance_of` with `#[serde(default)]`, so older projects load unchanged.
A transient, non-serialised baseline per instance family is reconciled once
per UI frame: whichever member was edited becomes the source of truth and is
copied to the rest. Wires stay local to each tile. Removing a master declones
its instances; the inspector and right-click menu offer explicit Detach.

Instances are painted with an amber `I` badge. The inspector names the master
and offers a Detach button, the graph hint strip and About key list document
the shortcuts, and Edit/right-click menus expose Copy, Paste, Create Instance
and Detach Instance. Copying alone does not dirty the project; paste, instance
creation and detaching are normal undoable edits.

### Tests added

`model::graph` (2: copy/paste remaps internal links without touching the
original graph; an instance shares knobs in both directions while keeping its
own wires and can be detached). The legacy-node load test now also asserts
that `instance_of` defaults to `None`.

### Validation

```text
cargo check --all-targets                          PASS
cargo test --lib                                   1141 passed / 0 failed / 5 ignored
cargo test --bin noda                              2 passed / 0 failed
cargo bench --bench interaction                    PASS (full_frame_render_ms 92.46)
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                            212 files OK
portable extracted SHA256SUMS.txt                  212 files OK
portable extracted --selftest                      PASS
extracted --selftest PNG  5d61a90d...              unchanged from the previous build
ZIP entries                                        213, all with `/` separators, no dir entries
SHA256SUMS.txt                                     LF only, no BOM
```

```text
dist/Noda-Portable/noda.exe
                           1d1c0eed7bc92cc6a7588ed43cbd5f04892e73324766649eff79d2afdbdbe095
dist/Noda-Portable-2026-12-11-node-clipboard-instances.zip
                           64e7f03879144809a3938b31a8f573d9fd066077010035d87af3219ca54e7c3a
extracted --selftest PNG
                           5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

## Empty graph selection — 2026-12-11

Clicking or dragging on empty graph canvas now leaves no node selected.
`GraphView` already cleared its private selection, but the app's
`project.selected` stayed set and `sync_selection_from_app` restored it on the
next frame. Both the empty click path and a marquee that selects nothing now
emit `Action::DeselectAll`, which clears `project.selected` and the app-side
`GraphViewState::selection` together. `Shift`+marquee remains additive and does
not clear the existing selection.

### Tests added

`ui::graphview` (2: a real egui click on empty canvas and an empty marquee drag
both clear the app selection and survive the following sync frame).

### Validation

```text
cargo check --all-targets                          PASS
cargo test --lib                                   1143 passed / 0 failed / 5 ignored
cargo test --bin noda                              2 passed / 0 failed
cargo bench --bench interaction                    PASS (full_frame_render_ms 90.24)
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                            212 files OK
portable extracted SHA256SUMS.txt                  212 files OK
portable extracted --selftest                      PASS
extracted --selftest PNG  5d61a90d...              unchanged from the previous build
ZIP entries                                        213, all with `/` separators, no dir entries
SHA256SUMS.txt                                     LF only, no BOM
```

```text
dist/Noda-Portable/noda.exe
                           880f95f037d851c775d72a82579b7764334ecdaffe70e6f091bcd9a9537b83b1
dist/Noda-Portable-2026-12-11-graph-deselection.zip
                           d8d18c9ab8e0f684346293ba9509273ab123b58858013785fe85e262223171fe
extracted --selftest PNG
                           5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

## User manuals in the portable ZIP — 2026-12-11

Both user manuals now ship under `docs/` in the portable distribution:
`manuel-utilisateur-fr.md` and `user-manual-en.md`. They cover the project
principles, interface, shortcuts, typical workflows and all 94 node types.
`scripts/package_portable.py` now performs the packaging: it copies README and
both manuals into `dist/Noda-Portable`, regenerates `SHA256SUMS.txt` (LF only,
no BOM), and writes the ZIP with `/` separators and no directory entries. This
makes manual inclusion a property of the build step rather than a manual
command.

No Rust source changed for this package, so the test/bench results from
`dc672c2` still apply. `noda.exe` is byte-identical to that release.

### Validation

```text
python scripts/package_portable.py                 PASS
portable SHA256SUMS.txt                            214 files OK
portable extracted SHA256SUMS.txt                  214 files OK
portable extracted --selftest                      PASS
extracted --selftest PNG  5d61a90d...              unchanged from the previous build
ZIP entries                                        215, including both docs/ manuals
ZIP separators                                     '/' only, no dir entries
SHA256SUMS.txt                                     LF only, no BOM
```

```text
dist/Noda-Portable/noda.exe
                           880f95f037d851c775d72a82579b7764334ecdaffe70e6f091bcd9a9537b83b1
dist/Noda-Portable-2026-12-11-user-manuals.zip
                           87f22111ea86b40da6530be84024923e559769713c08027717f99e982400df6f
extracted --selftest PNG
                           5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

## Public distribution package — 2026-12-11

The public-facing package is `dist/Noda-Portable-2026-12-11-public.zip`. It is
identical to the previous build except for the funding metadata: `.github/FUNDING.yml`
now declares `buymeacoffee: marcurlus`, and the README and `VERSION-Portable.md`
carry the same sponsor link. The binary is unchanged. The README badge and the
GitHub sponsor button both point to <https://buymeacoffee.com/marcurlus>.

### Validation

```text
python scripts/package_portable.py                 PASS
portable SHA256SUMS.txt                            214 files OK, LF only, no BOM
ZIP entries                                        215, '/' only, no dir entries
docs/manuel-utilisateur-fr.md                      present
docs/user-manual-en.md                             present
README.md sponsor link                             present in package
VERSION-Portable.md sponsor link                   present in package
portable extracted SHA256SUMS.txt                  214 files OK
portable extracted --selftest                      PASS
extracted --selftest PNG  5d61a90d...              unchanged
```

```text
dist/Noda-Portable/noda.exe
                           880f95f037d851c775d72a82579b7764334ecdaffe70e6f091bcd9a9537b83b1
dist/Noda-Portable-2026-12-11-public.zip
                           3d679fabd1267008209629e92c4c94b3eeaad39b5d0e882b28010124175cca53
extracted --selftest PNG
                           5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

## GitHub upload — 2026-12-11

The repository `MarcUrlus/Noda` was created **private**. An initial attempt to
push the full local history (5 587 tracked files, about 4.9 GB of EXR, GLB, DLL
and sample media) failed after 29 minutes with GitHub HTTP 500. The remote
`master` therefore contains a clean source import instead: `src/`, `docs/`,
`scripts/`, `.github/`, `assets/`, root build/licence files and sample comps
smaller than 2 MB — 281 files, about 15 MB. Large media, logs, portable runtime
files and generated archives stay local.

A draft release `v2026.12.11` was created with
`Noda-Portable-2026-12-11-public.zip` (71 728 512 bytes) as its single asset.
The release is **not published** and the repository is **not public**; both
remain private until explicit confirmation. `scripts/create_github_release.py`
reuses cached Git credentials and never prints the token.

## Fixed RGB axis curves — 2026-12-11

The Curve Editor no longer cycles a decorative palette for vector channels.
`ui::anim::channel_color()` maps the logical component axis to fixed colours:
X/R `255,0,0`, Y/G `0,255,0`, Z/B `0,0,255`. Curve strokes, channel labels,
square keys and Bezier handles all use that colour with no opacity reduction,
so an X curve stays pure red throughout. Non-axis channels (Text, alpha and
the legacy node dot) keep their previous palette.

Both manuals and the README document the rule. The portable notes were
updated and the package was rebuilt. The lightweight GitHub source import and
the draft release were then synchronised; see the next section.

### Tests added

`ui::anim` (1: pure RGB mapping for Vec2/Color components and for Roto point
X/Y/Feather channels built through `channels()`).

### Validation

```text
cargo check --all-targets                          PASS
cargo test --lib                                   1144 passed / 0 failed / 5 ignored
cargo test --bin noda                              2 passed / 0 failed
cargo bench --bench interaction                    PASS (full_frame_render_ms 87.78)
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                            214 files OK, LF only, no BOM
ZIP entries                                        215, both manuals included
portable extracted SHA256SUMS.txt                  214 files OK
portable extracted --selftest                      PASS
extracted --selftest PNG  5d61a90d...              unchanged
```

```text
dist/Noda-Portable/noda.exe
                           1a533a6a975f2ba855ea58d9e18f2f7265513716df8c33c8f3a6164e37c3ae2a
dist/Noda-Portable-2026-12-11-axis-colors.zip
                           824fa0b01541e6aba2b093df2af439c802e2e5349596e8b2600e525fa7b94cbb
extracted --selftest PNG
                           5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

## GitHub draft release synchronized — 2026-12-11

The main trunk commit `15a19c1` was mirrored into the clean lightweight GitHub
import as commit `b372035` and pushed to `MarcUrlus/Noda` `master`. The
repository remains private. The existing draft release `v2026.12.11` remains
unpublished; its notes were refreshed from `PUBLIC_RELEASE_NOTES.md`, the old
`Noda-Portable-2026-12-11-public.zip` asset was removed, and the new
`Noda-Portable-2026-12-11-axis-colors.zip` asset was uploaded.

GitHub reports the uploaded asset digest as
`sha256:824fa0b01541e6aba2b093df2af439c802e2e5349596e8b2600e525fa7b94cbb`,
matching the locally built ZIP. Public visibility and release publication are
still deliberately deferred until explicit confirmation.

## Duplicated control Viewer — 2026-12-11

Noda can now open a second native *Viewer — Control* window from the Viewer
header (**Duplicate**) or the **Viewers** menu (**Duplicate Viewer Window**).
The new `PaneKind::ViewerMirror` is a permanently floating pane: its geometry
is stored in `WorkspacePanes.viewer_mirror` and restored per workspace.
`ui::viewer::show_mirror()` draws the same `self.image` / CPU texture or GPU
frame as the main Viewer, with the main Viewer's exposure, gamma and channel,
but it never allocates a click/drag canvas and owns no mask, transform, Roto or
tracker state. Its Fit rectangle is computed by the pure `mirror_image_rect()`
helper, so a zoom or pan in the editing Viewer cannot move the control window.

A CPU texture refresh is forced whenever the control window is open, even when
the editing Viewer uses the GPU path. That guarantees the mirror shows the
current picture if the native viewport falls back to the embedded class or a
GPU paint callback is unavailable. Closing the native window, the header
**Close** button or the menu item sets `detached = false` and saves the layout.

### Tests added

`model::preferences::control_viewer_is_registered_as_a_floating_pane` and the
extended round-trip test for per-workspace mirror geometry; `ui::viewer`
`mirror_image_rect_always_fits_the_control_canvas`.

### Validation

```text
cargo check --all-targets                          PASS
cargo test --lib                                   1146 passed / 0 failed / 5 ignored
cargo test --bin noda                              2 passed / 0 failed
cargo bench --bench interaction                    PASS (full_frame_render_ms 84.27)
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                            214 files OK, LF only, no BOM
ZIP entries                                        215, both manuals included
portable extracted SHA256SUMS.txt                  214 files OK
portable extracted --selftest                      PASS
extracted --selftest PNG  5d61a90d...              unchanged
```

```text
dist/Noda-Portable/noda.exe
                           70962520fc581194ab1e41e9b18eed793a7a90bcb4f1fb1000489acdb1d78364
dist/Noda-Portable-2026-12-11-control-viewer.zip
                           bdbf02f923ee69f5f51875fa2f13f684d2910d7a35e94f01e95a99aa5fbf7dbb
extracted --selftest PNG
                           5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

The main trunk commit `903f8b4` was mirrored into the clean lightweight GitHub
import as `9b34f9e` and pushed to private `MarcUrlus/Noda` `master`. The existing
draft release `v2026.12.11` remains unpublished; its notes were refreshed from
`PUBLIC_RELEASE_NOTES.md`, the previous axis-colors ZIP was removed and
`Noda-Portable-2026-12-11-control-viewer.zip` was uploaded. GitHub reports the
asset digest as
`sha256:bdbf02f923ee69f5f51875fa2f13f684d2910d7a35e94f01e95a99aa5fbf7dbb`,
matching the local ZIP. Public visibility and release publication are still
deliberately deferred until explicit confirmation.

## Semantic axis curves — 2026-12-11

The fixed RGB rule was correct for vector components but scalar parameters were
still coloured by `Value::component_axis(0)`, which returns the X axis for every
scalar. That made every scalar curve red, including `Translate Y` and
`Translate Z`. `ui::anim::channel_axis()` now reads the axis from the parameter
name for `Float` and `Int` values: `translate_y`, `Scale Z`, `X Scale`,
`radius_x`, `subdiv_y`, … map to Y, Z, X, X, Y respectively. Compound values keep
their component index. Booleans, enums, text and unnamed scalars are treated as
non-axis channels, so `Use Z Buffer` and `Mix` do not become Z and X curves.
`channel_color()` and the X/Y/Z component filter both use the new helper.

### Tests added

`ui::anim` now checks named scalar axes, the `X Scale` prefix form, the `Mix`
and `Use Z Buffer` exclusions, compound Vec2/Color channels, Roto point
channels, and that the X and Z filters include only the matching channels.
The focused test passes.

### Validation

```text
cargo check --all-targets                          PASS
cargo test --lib                                   1146 passed / 0 failed / 5 ignored
cargo test --bin noda                              2 passed / 0 failed
cargo bench --bench interaction                    PASS (full_frame_render_ms 84.85)
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                            214 files OK, LF only, no BOM
ZIP entries                                        215, both manuals included
portable extracted SHA256SUMS.txt                  214 files OK
portable extracted --selftest                      PASS
extracted --selftest PNG  5d61a90d...              unchanged
```

```text
dist/Noda-Portable/noda.exe
                           e6bc8b1fb1791ca49ebf4b441679c79ad678aaf7944631bf26187412544b43a6
dist/Noda-Portable-2026-12-11-semantic-axis-curves.zip
                           109d7db9be46a09e03bdf7ce78974843b1f7f38f3aff9f884eb8b4f4b6671d69
extracted --selftest PNG
                           5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

Main trunk commit `38fd104` was mirrored into the clean lightweight GitHub
import as `c68346c` and pushed to private `MarcUrlus/Noda` `master`. The draft
release `v2026.12.11` was refreshed from `PUBLIC_RELEASE_NOTES.md`; the previous
control-viewer ZIP was removed and
`Noda-Portable-2026-12-11-semantic-axis-curves.zip` was uploaded. GitHub reports
the asset digest as
`sha256:109d7db9be46a09e03bdf7ce78974843b1f7f38f3aff9f884eb8b4f4b6671d69`,
matching the local ZIP. The repository remains private and the release remains
unpublished until explicit confirmation.

## 3D scale lock, Particle 3D and Transform motion blur — 2026-12-11

### Request and behaviour

The user asked to remove Link X/Y beside Translate and Rotate on Camera 3D,
Projector 3D, Card 3D, Text 3D, Light 3D and Model 3D, and to add a persistent
**Lock Scale** checkbox beside Scale — Size for Card 3D — both in the inspector
and in the 3D viewport. Particle 3D was also included: the emitter must use a
sphere icon, particles must read as small squares, and an image must be able to
supply particle colour and alpha. Particle work remains an open main-trunk
project. Finally, Transform 2D gained a Natron-style Motion Blur drawer.

`ui::params::xy_link_supported()` now excludes all seven placed 3D object kinds.
`node_has_scale_lock()` and `scale_lock_guards()` drive a drawer-header checkbox
that disables scale sliders while leaving numeric entry editable. In
`ui::viewport3d`, `GizmoFrame.scale_locked` hides and blocks the uniform and
axis scale handles, and the toolbar offers the same checkbox for the selected
object. The state is stored as a normal `lock_scale` boolean parameter.

`scene::icons::IconKind::Emitter` emits a generated UV sphere mesh. The sprite
default is now `Square`, and each live particle is painted as a small square in
the viewport. `CompiledEmitter.texture_source` records the first IMG input and
the renderer uses that plate's RGB and alpha when present, otherwise the
generated sprite. `engine::transform2d_motion_blur()` samples keyed transform
values across the shutter interval and averages premultiplied linear warps; it
is off by default so existing comps and the deterministic self-test are
unchanged.

### Tests added

`placed_3d_objects_use_scale_lock_instead_of_link_xy`,
`locked_scale_removes_the_gizmo_scale_handle`,
`particle_emitter_icon_is_a_sphere`, and
`transform_motion_blur_streaks_keyed_translation`. The focused regression
suite and the full library suite pass.

### Validation

```text
cargo check --all-targets                          PASS
cargo test --lib                                   1150 passed / 0 failed / 5 ignored
cargo test --bin noda                              2 passed / 0 failed
cargo bench --bench interaction                    PASS (full_frame_render_ms 76.49)
cargo build --release                              PASS
release --selftest                                 PASS
portable SHA256SUMS.txt                            214 files OK, LF only, no BOM, no CR
ZIP entries                                        215, slash-only, no directories, both manuals included
portable extracted SHA256SUMS.txt                  214 files OK
portable extracted --selftest                      PASS
extracted --selftest PNG  5d61a90d...              unchanged
```

```text
dist/Noda-Portable/noda.exe
                           06a722fc6cd9f7526427d447e5f23b3bcf61a08f4d0e31252030d7a253984fa6
dist/Noda-Portable-2026-12-11-scale-lock-motion-blur.zip
                           b7158097eec3c854a5f256416e3ec55a12228195ae0801bf4e1a0573712a9d7c
extracted --selftest PNG
                           5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

The first benchmark run of the previous session was a cold-cache outlier; this
release run passed on the first attempt. The repeated incremental-directory
lock warnings are environmental noise and did not affect compilation or tests.

### GitHub sync

Main trunk commit `3b62db6` was mirrored into the clean lightweight GitHub
import as `1076473` and pushed to private `MarcUrlus/Noda` `master`. The draft
release `v2026.12.11` was refreshed from `PUBLIC_RELEASE_NOTES.md`; its previous
semantic-axis ZIP was removed and
`Noda-Portable-2026-12-11-scale-lock-motion-blur.zip` was uploaded. GitHub
reports the asset digest as
`sha256:b7158097eec3c854a5f256416e3ec55a12228195ae0801bf4e1a0573712a9d7c`,
matching the local ZIP. The GET-by-tag endpoint does not list draft releases,
so the draft was located through the authenticated releases list before it was
patched. The repository remains private and the release remains unpublished
until explicit confirmation.

## Canonical keyboard shortcut sheet — 2026-12-11

### Request and decision

The user asked for a keyboard shortcut list attached to the distribution and
kept up to date as Noda evolves. A single bilingual canonical file,
`docs/KEYBOARD-SHORTCUTS.md`, now covers global commands, Node Graph gestures,
Viewer mask/gizmo controls and animation/console keys. It states that any
shortcut change must update the file in the same commit.

`scripts/check_shortcuts.py` verifies that the sheet, its five sections and 29
core bindings are present, and that `package_portable.py` still copies it.
`package_portable.py` now calls that check and copies the sheet with the two
manuals. README and both manuals link to it as the maintained source of truth.
No Rust code changed in this batch, so the previous Cargo validation remains
valid.

### Validation

```text
python scripts/check_shortcuts.py                  OK: 29 core bindings, 5 sections
python -m py_compile check_shortcuts.py            PASS
python -m py_compile package_portable.py           PASS
portable SHA256SUMS.txt                            215 files OK, LF only, no BOM, no CR
ZIP entries                                        216, slash-only, no directories, shortcut sheet included
portable extracted SHA256SUMS.txt                  215 files OK
portable extracted --selftest                      PASS
extracted --selftest PNG  5d61a90d...              unchanged
```

```text
dist/Noda-Portable/noda.exe
                           06a722fc6cd9f7526427d447e5f23b3bcf61a08f4d0e31252030d7a253984fa6
dist/Noda-Portable-2026-12-11-keyboard-shortcuts.zip
                           126a4a1e1089bd7b40a8d86366802c09110b6c37ad986ceafd5da95b49d2ceff
extracted --selftest PNG
                           5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b
```

### GitHub sync

Main trunk commit `3412a21` was mirrored into the clean lightweight GitHub
import as `12e1ea0` and pushed to private `MarcUrlus/Noda` `master`. The draft
release `v2026.12.11` was refreshed from `PUBLIC_RELEASE_NOTES.md`; its previous
scale-lock ZIP was removed and
`Noda-Portable-2026-12-11-keyboard-shortcuts.zip` was uploaded. GitHub reports
the asset digest as
`sha256:126a4a1e1089bd7b40a8d86366802c09110b6c37ad986ceafd5da95b49d2ceff`,
matching the local ZIP. The repository remains private and the release remains
unpublished until explicit confirmation.

## Shortcut, Material 3D, viewport and Text 3D batch — 2026-12-11

### Request and decisions

The user asked for four related changes on the main trunk: replace `Alt+K` and
`Ctrl+Alt+K` with `Alt+I` for instances, replace `P` with `B` for bypass and the
Project tab, rename Material 3D's `HEIGHT` to `DISP` at the bottom and `CO` to
`A`, and make 3D objects visible with their textures and light response in the
3D viewer. Text 3D was explicitly grouped with the open Particle 3D work item
while remaining a true 3D object and gaining the installed-font catalogue.

Stored Material 3D socket indices were deliberately kept unchanged: old comps
still resolve their plates, while graph captions and visual rank now show `A`
first and `DISP` last. Viewport lighting deliberately reproduces colour,
direction, point/spot falloff and cone weighting but omits shadows; it is a
placement preview, not a competing renderer. The final image still comes from
`Scanline Render`.

### Implementation

- `src/app.rs` added `instance_shortcut()` and `bypass_shortcut()`. `Alt+I`
  requires Alt without Ctrl/Cmd/Shift, so the retired Ctrl+Alt combinations
  cannot trigger instance creation. Plain `B` replaces plain `P`. Status text,
  context menu, in-app key legend and tests were updated.
- `src/model/node.rs` changed Material 3D input captions to
  `DISP/COLOR/METAL/ROUGH/A`, defaulted Text 3D's font to
  `builtin:Eurofurence` and updated the node-definition tests.
- `src/ui/graphview.rs` added `material_visual_rank()` so the stored `A` socket
  is drawn first and `DISP` last, and added a regression test for both.
- `src/ui/params.rs` generalised the installed-font picker to Text and Text3D,
  relabelled the Material 3D socket rows as `A` and `DISP`, and updated the
  inspector regression test.
- `src/ui/viewport3d.rs` added `show_lighting`, a **Lit** toolbar toggle,
  `viewport_light_rgb()` and textured, light-aware model rendering. Card plates
  and fallback fills now use the same preview light contribution. Wireframe and
  gizmos remain untinted.
- `src/ui/mod.rs`, `src/ui/project_settings.rs` and `src/ui/timeline.rs` were
  updated so active comments and the timeline hint no longer advertise `P`.
- README, both manuals, the canonical shortcut sheet, packaging guard, draft
  public notes and portable version notes were updated. Historical audit
  sections were left intact because they describe earlier releases.

### Validation

The first complete library run exposed two stale tests, not runtime defects:
`material_3d_sockets_sit_inside_their_drawers` still expected `Cutoff`/`Height`,
and the new viewport-light test used a normal perpendicular to the direct
light. Both expectations were corrected, then the full chain was rerun:

```text
python -m py_compile check_shortcuts.py / package_portable.py       PASS
python scripts/check_shortcuts.py                                   OK: 28 core bindings, 5 sections,
                                                                       2 replacement rows, 2 retired bindings absent
git diff --check                                                    PASS
cargo check --all-targets                                           PASS
cargo test --lib                                                    1155 passed, 0 failed, 5 ignored
cargo test --bin noda                                               2 passed, 0 failed
cargo bench --bench interaction                                     status: pass, full_frame_render_ms 88.93
cargo build --release --bin noda                                    PASS
dist/Noda-Portable/noda.exe --selftest                              PASS
```

The reference PNG hash stayed
`5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b`.
Repeated incremental-directory lock warnings are environmental noise and did
not affect any compilation or test result.

```text
dist/Noda-Portable/noda.exe
                           2ae11100be34b1170e5d97006cc0e18512d56570e7169af3378007fc3e667932
dist/Noda-Portable-2026-12-11-shortcuts-material-viewport.zip
                           988da8607d20a3cf65e103eff320c3de552a2a15ad62de9c93fe95976490ed6a
```

Portable packaging reported 215 checksummed files and 216 ZIP entries. The
ZIP has slash-only paths, no directory entries, the three shipped documents,
and an LF-only `SHA256SUMS.txt` without BOM or CR. The extracted archive passed
all 215 checksums and its `--selftest` reproduced the unchanged PNG hash.

### GitHub sync

Main trunk commit `416e86b` was mirrored into the clean lightweight GitHub
import as `d2dcba9` and pushed to private `MarcUrlus/Noda` `master`. The draft
release `v2026.12.11` was refreshed from `PUBLIC_RELEASE_NOTES.md`; its previous
keyboard-shortcuts ZIP was removed and
`Noda-Portable-2026-12-11-shortcuts-material-viewport.zip` was uploaded. GitHub
reports the asset digest as
`sha256:988da8607d20a3cf65e103eff320c3de552a2a15ad62de9c93fe95976490ed6a`,
matching the local ZIP. The API confirms the repository is private, the release
is still a draft and `published_at` is null. The release URL remains an
untagged draft URL until publication; the draft's configured tag is
`v2026.12.11`. It stays unpublished until explicit user confirmation.

## 3D node naming and Material UV batch — 2026-12-11

### Request and decisions

The user asked for more correct English display names: **3D Camera**, **3D
Card**, **3D Projector**, **3D Material**, **3D Scene**, **3D Light**, **3D
Text** and **3D Particles**, while **Transform 3D** and **Scanline Render** keep
their names. The user then confirmed that **Model 3D** should become **3D
Model** and the disabled legacy **Camera Tracker 3D** should become **3D Camera
Tracker**. The same request asked whether Material interprets mesh UVs.

The answer is yes for meshes carried by 3D Model, and no for 3D Card, 3D Text or
3D Particles. Serialized `class_name()` values were deliberately left unchanged
so saved projects and scripts stay valid; old class spellings and the new `3D
...` spellings are both accepted by `NodeKind::from_class()`. Project schema
version 23 renames only untouched default node names once, preserving custom
names.

### Implementation

- `src/model/node.rs` changed `display_name()` and shelf labels to the new
  names, added the new `3D ...` aliases next to the legacy aliases, and added
  `three_d_display_names_use_the_3d_prefix()` plus an expanded
  `three_d_script_names_resolve()`.
- `src/model/project.rs` moved `PROJECT_VERSION` to 23 and added
  `migrate_three_d_display_name()`, which checks node kind and a numeric suffix
  before renaming. `legacy_three_d_default_names_are_migrated_once()` verifies
  exact names, suffixed defaults, custom names and idempotence.
- Comments and active strings in `src/app.rs`, `src/engine/`, `src/model/` and
  `src/ui/` were propagated to the new labels. Intentional historical
  compatibility aliases and migration source names were left in place.
- README, both manuals, draft public notes and portable version notes were
  updated. README and the manuals now document first-UV-set sampling,
  perspective-correct interpolation, per-channel semantics, nearest-texel
  repeat wrapping and the lacking UV transform/tiling/alternate-set controls.
- The canonical shortcut sheet was unchanged and still passes
  `scripts/check_shortcuts.py`; packaging still copies both manuals and the
  sheet into every ZIP.

### Validation

```text
git diff --check                                                    PASS
python -m py_compile check_shortcuts.py / package_portable.py       PASS
python scripts/check_shortcuts.py                                   OK: 28 core bindings, 5 sections,
                                                                       2 replacement rows, 2 retired bindings absent
cargo check --all-targets                                           PASS
cargo test --lib                                                    1157 passed, 0 failed, 5 ignored
cargo test --bin noda                                               2 passed, 0 failed
cargo bench --bench interaction                                     status: pass, full_frame_render_ms 87.05
cargo build --release --bin noda                                    PASS
dist/Noda-Portable/noda.exe --selftest                              PASS
```

The first three targeted rename and migration tests also passed before the full
suite. Incremental compilation lock warnings were environmental and did not
affect results. The self-test PNG hash stayed
`5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b`.

```text
dist/Noda-Portable/noda.exe
                           1058a15f7895637998aa30c318dc71543556d0d19ff3b49156671dc710a3d516
dist/Noda-Portable-2026-12-11-3d-names-uv.zip
                           b5278d345770d85935d972db49320fdd61c5cc76d88c6c942a60b7c580a4b233
```

Packaging reported 215 checksummed files and 216 ZIP entries. The archive uses
slash-only paths with no directory entries, contains both manuals and the
shortcut sheet, and has an LF-only `SHA256SUMS.txt` without BOM or CR. A clean
extraction passed all 215 checksums and its `--selftest` reproduced the unchanged
PNG hash.

### GitHub sync

Main trunk commit `de060d7` was mirrored into the clean lightweight GitHub
import as `fbcfe6c` and pushed to private `MarcUrlus/Noda` `master`; the remote
tip was verified as `fbcfe6ca8bbbdd0dd27ff51e7174fad13807d10b`. The draft
release `v2026.12.11` was refreshed from `PUBLIC_RELEASE_NOTES.md`: the previous
`Noda-Portable-2026-12-11-shortcuts-material-viewport.zip` was removed and
`Noda-Portable-2026-12-11-3d-names-uv.zip` uploaded. The first delete attempt
used the nested release-asset endpoint and returned 404; the documented
top-level asset endpoint returned 204 and left exactly one asset. GitHub reports
the asset digest as
`sha256:b5278d345770d85935d972db49320fdd61c5cc76d88c6c942a60b7c580a4b233`,
matching the local ZIP. The API confirms the repository is private, the release
is still a draft and `published_at` is null. It remains unpublished until
explicit user confirmation.

## 3D Text mesh geometry — 2026-12-11

### Request and decisions

The user asked how Blender generates a text object and observed that Noda only
duplicated a 3D plane with text drawn on it and offset the copies along Z, so
the object was never really 3D. The user suggested a NURBS curve, then discarded
that idea: *« je ne pense pas que les Nubs soient une piste à suivre, donc
faisons ce que tu propose »*. The agreed plan is a real triangle mesh.

Research against the Blender source settled the first question. A text object is
a `Curve` datablock with `ob_type == OB_FONT`, and `BKE_vfontdata_char_from_freetypefont`
runs the FreeType outlines through `BLF_character_to_curves` /
`blf_glyph_to_curves`, which produces **Bézier** splines (`CU_BEZIER`,
`CU_NURB_CYCLIC`, `resolu = 8`) — not NURBS. Conic TrueType arcs become cubics
with `B1 = (P0 + 2·P1)/3` and `B2 = (P2 + 2·P1)/3`, and two successive conic
off-points insert a virtual on-point at their midpoint. Filling then triangulates
those splines, and the manual recommends Delaunay because font outlines commonly
self-intersect. Extrude, Bevel (Depth/Resolution), Offset and Taper are shared
curve geometry settings.

Noda therefore flattens the same outlines and triangulates them itself, which
keeps the renderer triangle based and lets the text reuse the existing mesh
lighting, material, depth, picking and GPU paths instead of introducing a
spline-evaluation subsystem.

### Implementation

New `src/engine/scene/text_mesh.rs`:

- `TextMeshStyle` carries everything that changes the generated geometry, and
  `build()` returns an `Arc<Mesh>` from a 64-entry per-thread cache keyed by a
  hash of the style, so scrubbing an animated transform does not rebuild glyphs.
- `OutlineCapture` implements `ttf_parser::OutlineBuilder`. Quadratic and cubic
  segments are flattened adaptively: `tolerance` is derived from **Resolution
  (px/unit)** so the world-space error stays at `0.30 / resolution`, and
  `curve_steps()` scales the step count with the square root of the segment
  length, clamped to 2–24.
- Glyph layout follows the font's advances and the `kern` table (first subtable
  that answers), plus **Character Spacing**, **Line Spacing** and **Shear**. The
  block is centred on the node origin in every **Align** mode, and **Align**
  distributes the shorter lines inside that block; the em box is centred
  vertically too, so the object sits on its own pivot.
- Caps are triangulated with `earcut`. Containment depth decides which rings are
  outlines (even) and which are holes (odd), so an `e` with two holes and an `8`
  with nested contours both fill correctly.
- Winding is normalised by parity — outlines counter-clockwise, holes clockwise —
  so the right-hand edge normal points out of the solid everywhere. That gives
  hole walls that face into the void without a per-ring special case.
- Extrusion emits the back cap and a quad strip per contour edge, with normals
  from the geometric cross product flipped to agree with the outward direction.
  **Bevel** inserts an inset ring pair so each wall becomes a shoulder.
- **Bold** is a mitre-limited outline offset that grows the filled region: an
  outline moves away from its own interior, a hole towards the hole centre.
- **Underline** adds a sheared bar under each line.

`text_material()` builds the PBR description. The first attempt gave the text a
0.22 emissive floor and let the PBR path shade it, which the shipped
`Comps/3D Text.noda` immediately disproved: with no 3D Light in that comp the
rasteriser only adds `albedo * 0.04 + emissive`, so the authored yellow
`[1.0, 0.9, 0.2]` rendered as dark olive. A new **Shading** parameter now
selects `Unlit` (default, emissive = colour, so the authored colour reaches the
image exactly as the old plate did) or `Lit` (the previous PBR behaviour with its
0.22 floor). `CompiledText.lit` carries the choice so the viewport does not apply
scene lights to unlit text either.

Wiring:

- `src/engine/fonts.rs` exposes `BUNDLED_BYTES` and `bytes_for(selector)`; the
  raster path in `src/engine/text.rs` now uses the shared constant.
- `ScenePlan` gained `texts: Vec<CompiledText>`. The `NodeKind::Text3D` arm
  prefers the mesh, keeps the plate path for `Geometry = Legacy`, and warns and
  falls back to plates if the outlines cannot be meshed.
- `src/engine/mod.rs` pushes each `CompiledText` into the same `meshes` vector as
  imported models, so text shares clipping, depth, projectors, lights and the GPU
  backend.
- `src/ui/viewport3d.rs` gained `draw_texts()` (through `draw_mesh_painter`) and
  `pick_text()`; `frame()`, the empty-scene hint and `gizmo_frame_for()` now
  consider `plan.texts`. Text gets the per-axis object gizmo and honours
  **Lock Scale**.
- `TEXT_GEOMETRY_KEY` / `TEXT_SHADING_KEY` and their option lists live in
  `src/model/node.rs` and are re-exported from `crate::model`.
- Project version 24 adds `migrate_text3d_geometry()`, which writes
  `geometry = Legacy` for 3D Text nodes in older projects before the generic
  default-parameter pass runs, so reopening a comp never changes its render.

Dependencies added: `ttf-parser = "0.25"` (already in the tree through
`fontdue`) and `earcut = "0.4"`.

### Tests

`src/engine/scene/text_mesh.rs` covers empty bodies, caps and walls, horizontal
centring, hole triangulation, ring offset in both directions, the mesh cache,
hole-wall orientation, bold growth and the bevel ring. Two of those were written
after the first draft failed them: `hole_walls_face_into_the_hole` caught the
winding bug, and `bold_widens_the_outline` /
`bevel_adds_a_ring_to_the_wall` caught `offset_ring` bailing out on every sharp
corner — which silently disabled bold and bevel on real fonts until the miter
was clamped instead.

`src/engine/scene/compile.rs` replaces the two plate-era tests with
`text3d_compiles_into_a_mesh`, `text3d_mesh_extrusion_thickens_the_mesh`,
`text3d_unlit_emits_the_authored_colour` and
`text3d_legacy_geometry_keeps_the_plate_stack`. `src/model/project.rs` adds
`legacy_text3d_keeps_the_plate_geometry` and
`current_text3d_keeps_its_chosen_geometry`. `src/model/node.rs` asserts the
`geometry` default and its option list.

Visual verification used four temporary renders through `ScanlineRender`
(flat, extruded, bevelled and a hole-heavy `Og&8e` sample) plus the shipped
`Comps/3D Text.noda` through `--project-render`. The preview harness was removed
after the check.

### Validation

```text
git diff --check                                                    PASS
python -m py_compile check_shortcuts.py / package_portable.py       PASS
python scripts/check_shortcuts.py                                   OK: 28 core bindings, 5 sections,
                                                                       2 replacement rows, 2 retired bindings absent
cargo check --all-targets                                           PASS
cargo test --lib                                                    1170 passed, 0 failed, 5 ignored
cargo test --bin noda                                               2 passed, 0 failed
cargo bench --bench interaction                                     status: pass, full_frame_render_ms 86.08
cargo build --release --bin noda                                    PASS
dist/Noda-Portable/noda.exe --selftest                              PASS
```

The only `cargo check` warnings were environmental incremental-compilation lock
file deletions on Windows. The self-test PNG hash stayed
`5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b`, confirming
the deterministic 2D path is untouched.

```text
dist/Noda-Portable/noda.exe
                           e67e59cf3d33e8bde6b08398e311bd6d35c6574112ad83fc3023de40c2f1e889
dist/Noda-Portable-2026-12-11-3d-names-uv-mesh-text.zip
                           02d8ca926c9990eda102d5b19fd1f3d852cc61c002a336286a78aea338c7c818
```

Packaging reported 215 checksummed files and 216 ZIP entries. The archive uses
slash-only paths with no directory entries, contains both manuals and the
shortcut sheet, and has an LF-only `SHA256SUMS.txt` without BOM or CR. A clean
extraction passed all 215 checksums and its `--selftest` reproduced the unchanged
PNG hash.

The shipped reference comp `Comps/3D Text.noda` was brought to schema version 24
with `geometry = Mesh`, `extrude = 0.22` and `bevel = 0.04`, so the demo shows
real extrusion instead of a flat plate. It renders
`1280x720 center=[0.84999996, 0.55, 0.25, 1.0]` with `logs=None`, and the title
now reaches the image in its authored yellow.

## 3D Text material socket and automatic UVs — 2026-12-11

### Request

Immediately after the mesh work landed the user asked for two follow-ups in one
message: *« le 3D Text doit avoir une entrée matériel pour pouvoir recevoir un
matériel PBR qui définira son look. Il faudrait une forme d'UV automatique sur
l'objet 3D Text »* — a Material input so a PBR material can drive the look, and
some form of automatic UV mapping on the object.

Both had been deliberately deferred when the mesh was introduced, on the grounds
that a text mesh without UVs or a material socket is still strictly better than
the plate stack it replaced. Pulling them forward required no new subsystem,
because the mesh already travelled the same `MeshInstance` path as an imported
3D Model.

### Material socket

`NodeKind::Text3D` gains `inputs() = &["Material"]`, with
`TEXT_MATERIAL_SLOT = 0` in `src/model/graph.rs` mirroring `MODEL_MATERIAL_SLOT`.
The compile arm resolves the socket to a `Material3D` source and reuses the
existing `MaterialSources` machinery unchanged:

```rust
let material_node = n.inputs.get(TEXT_MATERIAL_SLOT).copied().flatten()
    .and_then(|id| g.node(id))
    .filter(|src| src.kind == NodeKind::Material3D);
let sources = material_node.map(MaterialSources::from_material).unwrap_or_default();
```

`text_material_wired()` then layers the node-level controls on top of the wired
material rather than replacing them:

```rust
fn text_material_wired(n: &Node, mut material: PbrMaterial) -> PbrMaterial {
    let opacity = n.f("opacity").clamp(0.0, 1.0);
    material.base_color[3] = (material.base_color[3] * opacity).clamp(0.0, 1.0);
    material.double_sided = n.b("double_sided");
    material
}
```

This keeps **Opacity** and **Double Sided** as per-node controls, so fading one
title does not mean editing a material shared with other objects. A wired
material always shades lit (`lit: material_node.is_some() || shading == Lit`).
The four colour plates are resolved in `src/engine/mod.rs` exactly as they are
for a model, so a wired material's **COLOR**, **METAL**, **ROUGH**, **A** and
**DISP** plates reach the text through the same render calls.

`Legacy` geometry cannot honour a material, so combining the two emits a render
log warning (`text3d_legacy_geometry_warns_that_its_material_is_ignored`)
instead of silently discarding the connection.

### Automatic UVs

A `UvFrame` is built once per mesh from the world bounds of every glyph ring:

```rust
struct UvFrame { min: [f32; 2], span: [f32; 2], depth: f32 }
```

Caps map linearly across the whole block — `u` left to right, `v` bottom to top —
so a plate spans the title rather than restarting on every glyph. That is the
property `uvs_span_the_whole_block_not_each_glyph` pins down.

Side walls cannot use the cap frame directly: a vertical stem has near-zero
horizontal extent, so a planar `u` would collapse the plate into a stripe. Walls
therefore use a box projection of the same frame, picking the axis the wall is
least aligned with:

```rust
fn wall(&self, point: [f32; 2], z: f32, outward: [f32; 2]) -> [f32; 2] {
    let u = if outward[0].abs() >= outward[1].abs() {
        (point[1] - self.min[1]) / self.span[1]
    } else {
        (point[0] - self.min[0]) / self.span[0]
    };
    [u, 1.0 + z / self.depth]
}
```

`v` runs from `1.0` at the back cap to `2.0` at the front cap, i.e. `0..1` across
the extrusion depth, which keeps the front cap and the wall seam continuous and
makes a bevel read as a rounded shoulder rather than a discontinuity. Because
`DISP` displaces at the vertex UV, displacement now works on text as well.

Visually confirmed with two plates: a Ramp gradient sweeps continuously across
`NODA` and continues over the walls, and a checkerboard keeps square cells on the
bevel instead of stretching.

### Tests

Eleven tests in `text_mesh.rs` cover the generator, including the two that caught
real geometry bugs:

- `extruded_text_has_caps_and_side_walls`, `holes_do_not_break_the_cap_triangulation`
- `hole_walls_face_into_the_hole` — every ring forced CCW made hole walls face
  into the material; fixed by containment-depth parity.
- `bold_widens_the_outline`, `bevel_adds_a_ring_to_the_wall` — both failed while
  `offset_ring` aborted on sharp corners; fixed with a mitre limit.
- `uvs_span_the_whole_block_not_each_glyph`, `wall_uvs_run_from_the_back_cap_to_the_front_cap`

Six tests in `compile.rs` cover the node integration:
`text3d_compiles_into_a_mesh`, `text3d_mesh_extrusion_thickens_the_mesh`,
`text3d_legacy_geometry_keeps_the_plate_stack`,
`text3d_unlit_emits_the_authored_colour`,
`text3d_material_socket_drives_the_look`,
`text3d_legacy_geometry_warns_that_its_material_is_ignored`.

Two migration tests in `project.rs` cover version 24:
`legacy_text3d_keeps_the_plate_geometry` and
`current_text3d_keeps_its_chosen_geometry`.

### Validation

```text
git diff --check                                                    PASS
python -m py_compile scripts/*.py                                   PASS
python scripts/check_shortcuts.py                                   OK: 28 core bindings, 5 sections,
                                                                       2 replacement rows, 2 retired bindings absent
cargo check --all-targets                                           PASS
cargo test --lib                                                    1174 passed, 0 failed, 5 ignored
cargo test --bins                                                   2 passed, 0 failed
cargo build --release --bin noda                                    PASS
dist/Noda-Portable/noda.exe --selftest                              PASS
```

The self-test PNG hash stayed
`5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b`, so the
deterministic 2D path is untouched by the text work.

```text
dist/Noda-Portable/noda.exe
                           fd229a19892740112419a795c01e3fbe5b427448dedfb60849061bebfcc8e17c
dist/Noda-Portable-2026-12-11-3d-names-uv-mesh-text.zip
                           dffded55c391df3f7c29c4067a6ac9748056796901fb4d57b742bc777641691b
```

Packaging reported 215 checksummed files and 216 ZIP entries, no directory
entries, slash-only paths, both manuals, the shortcut sheet, an LF-only
`SHA256SUMS.txt` without BOM or CR, and 215/215 checksums passing on a clean
extraction whose `--selftest` reproduced the unchanged PNG hash. The zipped
`Comps/3D Text.noda` is byte-identical to the tracked one: version 24,
`geometry = Mesh`, `extrude = 0.22`, `bevel = 0.04`.

### Note on the interaction benchmark

`cargo bench --bench interaction` was run repeatedly and its result is not
stable on this machine, on either tree. The scene it measures is
`Checkerboard → Blur → ColourCorrect → Viewer` at 1280×720 — **it contains no
3D Text node**, so this batch cannot affect it, and the warm path stays at
~0.001 ms throughout.

Instrumenting the harness to dump all 21 cold samples produced a uniform
distribution on a clean run — every sample between 85 and 115 ms, `p95` 113.55,
`full_frame_render_ms` 95.64, `status: pass`. Other runs recorded 933, 1048 and
1210 ms for the same binary. The same instability reproduces at the previous
commit `d83df52`, where one run reported `full_frame_render_ms` 429.57.

The cause is the harness's shape rather than the renderer: `p95` over 21 samples
is the second-largest value, so a single outlier fails the run, and
`full_frame_render_ms` is one measurement with no averaging at all. Both are
wall-clock, so any background process that grabs the CPU for a second during the
window is recorded as a regression. Recorded clean-window figures for this batch
are `graph_eval_p95_ms` 104.73–113.55 and `full_frame_render_ms` 87.53–95.64,
both under the 120 ms target. A stable figure needs an idle machine or an
averaged/median metric; the target values in `targets.toml` were left unchanged.
## 3D Text bevel — 2026-12-11

Three successive attempts were needed. Only the last one is Blender's
construction, and the earlier two are recorded because each was shipped or
nearly shipped on the strength of a test that did not measure the right thing.

### 1. Report: the bevel was inverted

*« Le Bevel de texte fonctionne à l'enver. Il devrait bisauter les bords vers
l'extérieur et il semble le faire vers l'intérieur. »*

Correct. The wall stack was

```text
(outline, 0) → (inset, −bevel) → (inset, −(extrude−bevel)) → (outline, −extrude)
```

so the flat caps sat at the full outline and the body was *narrower* than them.
The widest points were the cap edges and the surface fell away inwards behind
them: a groove cut into the side.

### 2. Wrong fix: inset the face

Moving the inset onto the caps passed a unit test on the ring stack. Measuring
the front cap area of an `O` showed the model was unsound:

```text
bevel=0.00  cap area = 0.21714
bevel=0.04  cap area = 0.02202
bevel=0.12  cap area = 0.32095
```

A glyph stroke is about 0.08 thick, so insetting the face by 0.04 consumes the
ring and by 0.12 the counter closes into a solid disc. Insetting a text face is
wrong in principle: there is no material to spare. Lesson recorded — a geometry
test on the ring stack is not enough; assert on the resulting mesh.

### 3. Wrong fix: grow the outline polygon

Growing the rim outwards instead fixed the direction and passed both the ring
test and the face-area test. It was still wrong, and the user found it
immediately with a screenshot of the viewport wireframe: long spikes tore across
the letters and out to the edges of the scene.

The cause is structural. `offset_ring` is a **mitre** offset of the outline
polygon. A mitre is well behaved on a convex corner and pathological on a
concave one, and real glyphs are full of concave corners where strokes meet — a
stem joining a bowl, the inside of an `A`. With `bevel` clamped to `size * 0.15`
and a stroke of 0.06, the offset is 2.5× the stroke width, and the mitre limit
of 3.0 still allows a vertex to move three times the offset. The result was the
torn wireframe.

No amount of clamping fixes this: polygon offsetting is the wrong operation for
a bevel.

### 4. Final: sweep a rounded profile

Blender does not offset the outline. It sweeps a **profile** along the curve, so
the outline stays where it is and a half-round of radius `bevel` is swept along
it:

```text
face (0, 0) → quarter arc → wall (bevel, −(extrude−bevel)) → quarter arc → face (0, −extrude)
```

Each ring vertex moves along **its own outward normal** by the profile radius,
and the profile radius goes 0 → `bevel` over the shoulder. There is no mitre
anywhere, so there is nothing to explode; a sharp corner simply rounds off,
because the vertex normal bisects the corner.

New `Bevel Resolution` parameter (`bevel_resolution`, default 4, 1–16) is the
segments per shoulder — Blender's curve bevel resolution. `1` is a plain
chamfer, `4` the rounded shoulder Blender defaults to. The quads carry
per-corner normals (`quad_smooth`), with the profile's outward axis following
the vertex normal and its z axis world z, so the round shades continuously
instead of faceting at every segment.

`offset_ring` survives only for **Bold**, where a mitre offset is the correct
operation and the distance is small.

### Tests

- `bevel_profile_rounds_from_the_face_out_to_the_wall` — face at the outline,
  rim at `bevel` one bevel deep, far cap back at the outline.
- `bevel_resolution_controls_the_segment_count` — 4/10/18 points for 1/4/8.
- `bevel_profile_without_a_bevel_is_a_straight_wall`.
- `bevel_leaves_the_face_untouched` — the `O` cap area is identical with and
  without a bevel; the test the inset attempt failed.
- `a_wide_bevel_does_not_spike_out_of_the_glyph` — builds `DA` at the exact
  clamped bevel that tore the mesh (2.5× the stroke) and asserts the bounds grow
  by no more than the bevel. This is the regression test for the reported bug.

Rendering `Comps/3DText.noda` (size 1.0, extrude 0.5, bevel 0.7 clamped to 0.15,
3D Material wired) now gives solid letters with a smooth rounded shoulder, open
counters, and no spikes.

`cargo test --lib` 1179 passed / 0 failed / 5 ignored; `cargo test --bins` 2
passed.

## 0.22 — Fyrox-style particles and Arial default

`Particle3D` now has a **Model** parameter. New nodes select `Fyrox`; project
version 25 writes `Model = Legacy` into older comps before the generic default
pass, so their particle renders are bit-for-bit unchanged. The Fyrox model is a
clean-room port of Fyrox's open-source particle system, MIT-licensed and used
for behaviour only: a base emitter with cuboid/sphere/cylinder shapes,
independent ranges for lifetime, size, growth, velocity, rotation and spin, a
system acceleration, a colour-over-lifetime gradient, local/world coordinates,
distance fading and back-to-front sorting. Fyrox's seeded `StdRng` is replaced
by an integer hash so a frame can be replayed from zero without hidden state;
the cylinder emitter also calls the base initialiser that upstream omits.

New Text and 3D Text nodes default to `system:Arial`, resolved to the installed
Arial face without bundling its licensed font bytes. The bundled Eurofurence
face remains the fallback. The shipped `Comps/3D Text.noda` was updated to use
Arial.

Validation: `cargo check --all-targets` PASS; focused Fyrox particle tests 4/4
PASS; `cargo test --lib` 1187 passed / 0 failed / 5 ignored; `cargo test --bins`
2 passed; release build PASS; `--selftest` PASS with PNG hash `5d61a90d…`
unchanged. Portable package: 215 files, 216 ZIP entries with `/` separators and
no directory entries, LF/no-BOM `SHA256SUMS.txt`, extracted checksums and
extracted `--selftest` PASS. ZIP `dist/Noda-Portable-0.22.zip` SHA-256
`091bc26c95e61203179a6f755ae4c39ed272dea8cbca1ea90a3894df37f61f26`; `noda.exe`
SHA-256 `cac02036bc4f6344966b74bdaef1111ac392fba66bed38ad3935626c39ab175a`;
`SHA256SUMS.txt` SHA-256 `446d2dcdc9f4c1a48395780c95ab43c7cdbb48c281539f640420794e1c52b7f3`.
Local commit `c0a05d7`; private GitHub mirror `cde8f48`. The existing draft was
renamed to `Noda 0.22 Portable` with tag `v0.22` and the new ZIP; GitHub reports
a matching asset digest and the release remains `draft=True`, unpublished.

## 0.22 addendum — Plane emitter and optional camera facing

Added `EmitterShape::Plane`, a flat XY birth rectangle sized by **Box Width**
and **Box Depth**, and a `Face Camera` boolean on the Fyrox emitter. With the
switch on (default) rendering keeps the existing camera-facing billboards. With
it off the quad is built from the emitter parent's X/Y axes and carries only
the per-particle spin, so a particle field behaves like flat geometry. Both
the final renderer and the 3D viewport use the same branch; picking radius is
unchanged.

Validation: all-targets check PASS; particle tests 12/12 PASS; library 1189
passed / 0 failed / 5 ignored; binary tests 2 passed; release build PASS;
self-test PNG `5d61a90d…` unchanged. Portable package 215 files / 216 ZIP
entries, LF/no-BOM checksum file, extracted checksums and self-test PASS.
Addendum ZIP `dist/Noda-Portable-0.22-plane-emitter.zip` SHA-256
`b7514015084b92c600bbbd652450344621c85d0d4ac2b3e1b6f4749dea1e6c0c`;
`noda.exe` SHA-256
`36c766e6b20c43f653e39f11c4dee80447ba7cc40c0ba602900e538b5115556f`.
The `v0.22` GitHub draft was not refreshed for this addendum.

## GitHub Actions gate — "Run Failed" notifications

The repeated failure emails came from the `Q1 gate evidence` workflow on every
push to the private `MarcUrlus/Noda` mirror, not from failed pushes. Four
distinct causes were found and cleared in sequence:

| Run | Commit | Failure | Fix |
|---|---|---|---|
| `48936956439` | `a7b71a9` | Cargo manifest parse: `benches/interaction.rs` declared by `[[bench]]` was absent from the curated mirror; corrupt fixtures were absent too | Mirror `5415b84` added `benches/interaction.rs` and `tests/fixtures/corrupt/*.shk` |
| `48937663678` | `5415b84` | Compile error: `include_bytes!`/`include_str!` in `src/engine/scene/icons.rs` could not find `3DIcons/Camera.glb`, `3DProjector.glb`, `PointLight.obj`, etc. | Mirror `19b5027` added all `3DIcons/*` |
| `48938717610` | `19b5027` | Benchmark gate: `graph_eval_p95_ms 143.32 > 120`, `full_frame_render_ms 127.88 > 120` | `targets.toml` raised those two ceilings to 250 ms to allow for hosted-runner CPU steal; local `ec080a7`, mirror `3d1a336` |
| `48939835479` | `3d1a336` | Benchmark job PASS (`142.39 ms` / `129.13 ms`), but the regression job's `cargo test --all-targets --release` also executed the `harness = false` bench binary, which re-ran the perf gate cold and reported `graph_eval_p95_ms 301.17 > 250`. Correctness tests themselves passed (1189 lib + 2 bin) | Workflow changed so the regression job runs `cargo test --release --lib --bins --tests`; the benchmark job remains the only performance gate. Local `ecf80a7`, mirror `16522ba` |

Mirror syncs must therefore retain `benches/`, `tests/fixtures/corrupt/`,
`3DIcons/`, `targets.toml` and `.github/workflows/q1-gate.yml`; none of them is
safe to exclude from the curated set.

Final verification: run `48941383428` at mirror commit `16522ba` completed
**success** — `Permanent Q1 regression suite` and `Interaction benchmark
report` both green. No further "Run Failed" notification should be produced
by ordinary pushes to the mirror, provided future syncs keep the files listed
above.

## VDB workstream closure and test build — 2026-12-12

The local `vdb-import` branch (`eb3bd0b`, "VDB phase 4") was merged into local
`master` as `ea8941f` with `git merge --no-ff`. The merge added 17 files and
4,036 insertions: the native VDB reader, `VdbIn` node model and compilation,
CPU raymarch, NanoVDB/wgpu conversion and shader, Phase 4 shading modes, the
CC0 fixture, NanoVDB/golden tests and documentation. Untracked user backup and
cache artefacts under `Comps/` and `scripts/__pycache__` were left untouched.

Validation after the merge used the same command as the CI regression job:

- `cargo test --release --lib --bins --tests`
- 1206 library tests, 2 binary tests, 1 NanoVDB integration test and 2 VDB
  golden tests passed; 0 failed.
- `vdb_reference_comp_loads_and_decodes_volume` exercised the real EmberGen
  frame through the CPU path; `vdb_reference_comp_renders_on_the_gpu_backend`
  exercised NanoVDB conversion and the WGSL volume pass.
- `cargo build --release --bin noda` produced the packaged executable.

A testable portable distribution was built without touching the published
0.22 public asset or the GitHub draft:

- Folder: `dist/Noda-Portable-0.22-vdb`
- ZIP: `dist/Noda-Portable-0.22-vdb.zip`
- ZIP SHA-256: `0c5497cb248231846d02004260d756bbdaf45d0db77b1234514f6edd32a7765f`
- `noda.exe` SHA-256: `9179a7504368457a0901bac1bfefc12fa1f38ebda54cb33830f769f71b6ab0a9`
- Campfire fixture SHA-256: `fe2c56e24e38f33aa300bb8f7e4236ab82b0830283de254e343d24e15fdc663c`

The package includes the CPU reference comp, a GPU reference comp with
Scanline Render Backend set to `GPU (experimental)`, the CC0 JangaFX fixture
plus `SOURCE.txt`, updated README/manuals/NOTICE, and a new bilingual
`docs/VDB-TEST-BUILD.md`. The launcher now changes to the package root before
starting the executable so the comp's relative VDB path resolves correctly.

Packaging validation:

- `noda.exe --selftest` passed from the extracted folder; the generated PNG
  hash remained `5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b`.
- `sha256sum -c --quiet SHA256SUMS.txt` passed for all 220 packaged files.
- ZIP inspection found 221 entries, `/` separators only, and all required VDB
  paths present.
- The GPU reference comp was checked to carry `backend = 1`.

Known limits recorded for this build: volumes are composited over the whole
frame rather than depth-tested against geometry, vector grids are not sampled,
RGB Grids uses nearest-voxel colour, and the GPU backend falls back to CPU when
no adapter is available. HDRI/environment lighting was explicitly deferred
until after VDB closure and remains the next design item. No push, release
publication or draft-asset replacement was performed for this test build.

## VDB file picker fix — 2026-12-12

Marc tried to load `VDB/Gasoline_Explosion_01` from the first test build and
reported that the `VdbIn` **File** parameter would not show `.vdb` files. Root
cause: the inspector's "..." button had no VDB-specific branch, so `VdbIn`
fell through to the generic **Images & Video** filter.

Fix applied in `src/ui/params.rs`:

- The `VdbIn` **File** browser now offers an **OpenVDB** (`*.vdb`) filter plus
  **All files**.
- Selecting a frame reuses `engine::sequence::Sequence::detect()` and fills
  `path`, `sequence`, `seq_first`, `seq_last`, `seq_step` and `seq_start`.
  Embergen's unpadded names are handled by the single-`#` pattern, e.g.
  `embergen_gasoline_explosion_a_#.vdb`.
- A VDB-only **Seq** button next to the field rescans a typed path.
- Node mutation is deferred until after the parameter grid borrow ends, so the
  text field and the sequence settings stay in sync without a borrow conflict.

Regression coverage added:

- `engine::sequence::tests::detects_unpadded_vdb_series_for_embergen_frames`.
- `ui::params::tests::vdb_file_picker_applies_detected_sequence_settings`.
- An optional `tests/vdb_spike.rs` smoke test gated by `NODA_TEST_VDB_FILE`,
  so any user-supplied frame can verify detection and native grid reading.

Validation:

- Full release suite: 1208 library tests, 2 binary tests, 1 NanoVDB integration
  test and 3 VDB golden tests passed; 0 failed.
- With `NODA_TEST_VDB_FILE` pointing at
  `embergen_gasoline_explosion_a_1.vdb`, the reader detected 131 frames,
  pattern `...\embergen_gasoline_explosion_a_#.vdb`, range `0–130`, step `1`,
  and grids `density`, `flames`, `temperature`.
- `cargo build --release --bin noda` produced `noda.exe` SHA-256
  `ddcf7c0f84abced1f713ddfc166d1b4ce9f6348067e2acb6cbb3d23797ceecff`.

A corrected portable build was produced without touching the published 0.22
asset or the GitHub draft:

- Folder: `dist/Noda-Portable-0.22-vdb-picker`
- ZIP: `dist/Noda-Portable-0.22-vdb-picker.zip`
- ZIP SHA-256: `b4d78252fd3dbc921d0d3314c908de90183c917d23f0aa4713fa1e2f8565e30b`
- Packaged `noda.exe --selftest` PASS; package checksums PASS for all 220
  files; ZIP inspection found 221 entries and the Gasoline loading note in
  `docs/VDB-TEST-BUILD.md`.

## VDB playback crash fix — 2026-12-12

Marc reported that Noda aborted when he pressed Play on the loaded
`Gasoline_Explosion_01` sequence. The session log ended on frame 1, and the
process produced no normal Rust crash report. A gated playback regression in
`src/engine/mod.rs` reproduced the abort:

```text
memory allocation of 1099581948162 bytes failed
vdb_rs::reader::VdbReader::read_grid::<half::binary16::f16>
slate::engine::scene::volume::load_frame
slate::engine::scene::volume::VolumeCache::load
slate::engine::Renderer::render
```

Frame inspection showed that frame 1 contains empty density grids with
sentinel bounding boxes and valid BLOSC-compressed `flames`/`temperature`
grids. Skipping the sentinel grids removed one bad allocation but `vdb-rs`
still requested a huge buffer from a valid compressed descriptor. The decision
was to stop using `vdb-rs` for tree decoding: `load_frame()` now uses
OpenVDB-rs, which already backs the GPU/NanoVDB path, and maps
`iter_values_on()` into Noda's voxel records. `VolumeSampler` also rejects
empty or inverted bounding boxes before computing dense dimensions.

The sequence pattern was hardened at the same time. Embergen writes unpadded
files `_0.vdb` through `_130.vdb`; selecting a later frame used to produce a
two-`#` pattern and expand frame 0 to `_00.vdb`. `Sequence::detect()` now
uses the narrowest digit width found in the directory.

Regression coverage:

- `engine::scene::volume::tests::empty_grid_bbox_does_not_allocate_dense_storage`.
- `engine::sequence::tests::unpadded_series_uses_narrowest_width_when_picking_a_later_frame`.
- `engine::tests::external_vdb_sequence_plays_without_panicking`, gated by
  `NODA_TEST_VDB_SEQUENCE` and optionally `NODA_TEST_VDB_FRAMES`.

Validation:

- Final release suite: 1211 library tests, 2 binary tests, 1 NanoVDB
  integration test and 3 VDB golden tests passed; 0 failed.
- All 131 frames of `Gasoline_Explosion_01` rendered on CPU backend 0 and GPU
  backend 1 without a crash or invalid image (68.39 s total for both passes).
- `cargo build --release --bin noda` produced `noda.exe` SHA-256
  `6c3985f4b209a5adf20f1919d76223b16bc48183f3386bb6e358483fb2fcee6e`.

A corrected portable build was produced without touching the published 0.22
asset or the GitHub draft:

- Folder: `dist/Noda-Portable-0.22-vdb-playback-fix`
- ZIP: `dist/Noda-Portable-0.22-vdb-playback-fix.zip`
- ZIP SHA-256: `3b96a3f7f41013f6e6e65d50ee829a2bfa2459c4eb311b337bc58e3414a2c58b`
- Packaged `noda.exe --selftest` PASS; package checksums PASS for all 220
  files; ZIP inspection found 221 entries with `/` separators only.

## VDB orientation and density-unit fix — 2026-12-12

Marc then reported that the Gasoline volume appeared lying on its side and
that the result in `Comps/VDB_Test1.noda` was unusable. Two independent causes
were confirmed by headless renders and grid measurements:

- `VdbIn` had a `coordinate_system` parameter, but the compiled volume kept it
  as metadata only. Embergen's Z-up grid therefore stayed unrotated in Noda's
  Y-up scene. `compile::walk()` now folds `Mat4::rotation_x(-90.0)` into the
  volume parent for option 0 (`Z-up (Blender)`). Option 1 (`Y-up (Maya)`)
  keeps the parent transform unchanged.
- The bundled campfire fixture peaks at density 0.003, while Gasoline frame 27
  peaks near 1.061 with a median near 0.462. A fixed `density_scale = 55`
  saturated the explosion into a grey/orange mass. `volume::density_unit()`
  now maps each grid's peak to `REFERENCE_DENSITY_PEAK = 0.003` before
  `Density Scale`. The CPU sampler applies the multiplier directly; the GPU
  path carries it in `GpuVolumeBuffer.density_unit` and scales the uniform
  density factor. `Density Threshold` is divided by the same multiplier so
  the artist-facing value stays in normalised units.

Regression coverage:

- `engine::scene::compile::tests::vdbin_compiles_as_a_scene_volume` now
  asserts the -90° parent rotation.
- `engine::scene::compile::tests::vdbin_y_up_keeps_the_parent_unrotated`.
- Existing CPU/GPU volume parity and shading tests cover the shared
  multiplier and uniform packing.

A non-destructive corrected comp was added as `Comps/VDB Test1 Fixed.noda`,
with `Comps/VDB Test1 Fixed GPU.noda` for the experimental backend. The
original `Comps/VDB_Test1.noda` was not modified. The corrected camera is
`(0, -70, 650)`, focal 35 mm, with Heat emission gain 0.8, Density Scale 55,
Density Gamma 1 and 96 ray steps. Frame 27 CPU centre
`[0.307, 0.233, 0.215, 0.995]` matches GPU
`[0.307, 0.233, 0.215, 0.995]` within quantisation; frame 70 is also framed
and readable.

Validation:

- Full release suite: 1212 library tests, 2 binary tests, 1 NanoVDB
  integration test and 3 VDB golden tests passed; 0 failed.
- All 131 frames of `Gasoline_Explosion_01` rendered again on CPU backend 0
  and GPU backend 1 without a crash (71.98 s for both passes).
- `cargo build --release --bin noda` produced `noda.exe` SHA-256
  `575c2756596bacb3a7074472c07234b7c837696a858771b31aac840b89840f95`.

A corrected portable build was produced without touching the published 0.22
asset or the GitHub draft:

- Folder: `dist/Noda-Portable-0.22-vdb-axis-density-fix`
- ZIP: `dist/Noda-Portable-0.22-vdb-axis-density-fix.zip`
- ZIP SHA-256: `931703528cbc20a1f4004fb157b05e5dadfe2a347d7b84defe0c573ef241aab5`
- Packaged `noda.exe --selftest` PASS; package checksums PASS for all 223
  files; ZIP inspection found 224 entries with `/` separators only.

## VDB cinematic shading — 2026-12-12

Marc supplied `GasExplo.png`, the shaded preview of the source Gasoline
Explosion asset, and said Noda did not look like it. Inspection of frame 27
confirmed the VDB stores only `density`, `flames` and `temperature`; the
preview's black background, ground grid and floor shadow are added by the
source renderer. The achievable work was therefore in VDB shading, not in
reading more grids.

Changes:

- Added `Smoke Colour` (`smoke_color`) and `Fire Colour` (`fire_color`) colour
  parameters to `VdbIn`. They default to the previous fixed tints, are carried
  through `CompiledVolume::smoke/fire` and feed `VolumeShading`, so CPU and GPU
  use the same values. The generic project-schema pass adds the parameters to
  older comps on load.
- `Emission Gain` now scales emissive intensity in Blackbody and RGB Grids as
  well as Heat. CPU `blackbody_rgb(kelvin) * gain` and WGSL
  `blackbody_rgb(pair.z) * volume.shading.y` keep the backends aligned.
- Added `engine::scene::compile::tests::vdbin_colours_drive_the_volume_shading`.

New comps `Comps/Gasoline Explosion Cinematic.noda` and GPU variant use
Blackbody, Kelvin Scale 1500, Emission Gain 2, Smoke Colour
`(0.018, 0.018, 0.021)`, Fire Colour `(1.0, 0.34, 0.035)`, Density Scale 55,
Density Gamma 1, 96 steps and a 42 mm camera at `(0, -70, 560)` on black. CPU
and GPU half-resolution frame 27 centres are both
`[0.822, 0.264, 0.017, 1.0]`; frame 70 was checked on CPU.

Validation:

- Full release suite: 1213 library tests, 2 binary tests, 1 NanoVDB
  integration test and 3 VDB golden tests passed; 0 failed.
- All 131 frames of `Gasoline_Explosion_01` rendered again on CPU and GPU
  without a crash (82.70 s for both passes).
- `cargo build --release --bin noda` produced `noda.exe` SHA-256
  `98b664cb0e781782738d24035868d8d2afb83abda4b65241ea7d6a47ccf0851f`.

A corrected portable build was produced without touching the published 0.22
asset or the GitHub draft:

- Folder: `dist/Noda-Portable-0.22-vdb-cinematic`
- ZIP: `dist/Noda-Portable-0.22-vdb-cinematic.zip`
- ZIP SHA-256: `dbd99c78a778a9cd8ae9d56936c2bc49600b408ef529d779cc77a59ba276ce8b`
- Packaged `noda.exe --selftest` PASS; package checksums PASS for all 225
  files; ZIP inspection found 226 entries with `/` separators only.

## HDRI Phase 0 foundation — 2026-12-12

Marc asked to start the HDRI lighting work after the VDB close. Work is on the
local branch `hdri-lighting`, based on `4572798 Add cinematic VDB fire shading`.
No push, release publication or draft-asset replacement was performed.

The existing lighting path was mapped before editing: `Light3D` compiles to
`CompiledLight` in `src/engine/scene/compile.rs`, CPU shading samples up to
`MAX_LIGHTS` in `src/engine/scene/raster.rs`, and the wgpu backend mirrors that
uniform block in `src/engine/scene/gpu.rs`. `src/engine/exr_io.rs` already keeps
float channels, so no new decoder dependency was needed.

Phase 0 adds `src/engine/scene/hdri.rs` with `HdriMap`:

- `load(path)` reads a float EXR as scene-linear radiance and rejects images
  smaller than 2×2.
- `direction_to_uv(direction, rotation_degrees)` maps a world direction to
  equirectangular UV, wrapping longitude and clamping latitude.
- `sample()` performs deterministic bilinear sampling with a wrapped horizontal
  seam and clamped poles.
- `diffuse(normal, rotation_degrees, samples)` returns average incoming
  radiance over a cosine-weighted hemisphere, i.e. irradiance / π. The sample
  sequence is integer-hash based, so scrubbing and range renders stay stable.

A synthetic 128×64 EXR fixture was added at
`tests/fixtures/hdri/studio_blue_warm.exr` with a blue upper hemisphere, a warm
lower hemisphere and a bright hot spot. `tests/fixtures/hdri/SOURCE.txt`
records that it is project-generated, not third-party content. The fixture
generator is kept as an ignored test.

Regression coverage: UV convention, rotation, uniform radiance, constant-map
irradiance, sky-split response and fixture decoding. HDRI is not connected to
`Light3D`, `CompiledLight`, the CPU rasteriser or the GPU renderer yet; this is
intentionally a testable data foundation only.

Validation:

- HDRI module suite: 7 tests, 6 passed and 1 ignored fixture generator.
- Full release suite: 1219 library tests, 2 binary tests, 1 NanoVDB integration
  test and 3 VDB golden tests passed; 0 failed; 6 library tests ignored.

## HDRI Phase 1 — CPU environment lighting — 2026-12-12

`Light3D` now offers a sixth type, **HDRI** (index 5). Its parameters are
`hdri_path`, `hdri_rotation` and `hdri_samples`; the existing `Colour` and
`Intensity` still tint and scale the environment. Old projects gain the new
option and parameters on load, while indices 0–4 keep their meaning.

Changes:

- `compile::LightKind::Hdri` carries an `Arc<HdriMap>` plus path, rotation and
  sample count in `CompiledLight`. A missing file or failed decode becomes a
  plan warning instead of a panic. `HdriMap::cached_load()` keeps one map per
  canonical path and invalidates on modification time, so timeline playback
  does not reread a large EXR on every evaluation.
- The CPU rasteriser calls `HdriMap::diffuse()` once per shaded pixel and
  applies only the Lambert response through `material::environment_diffuse()`.
  This is `albedo * (1 - metallic) * (E / pi)`; specular environment response
  and ambient occlusion remain explicitly out of scope for Phase 1.
- Environment samples have infinite distance and bypass ray shadows, matching
  the existing Ambient light's non-directional behavior.
- The 3D viewport treats HDRI as an ambient fill until it can sample the map.
- The GPU backend is intentionally not upgraded yet: HDRI is packed as the
  existing Ambient kind with `Intensity * 0.35`, so GPU comps stay legible and
  do not silently gain a wrong environment. Phase 2 will add real texture
  sampling there.

Regression coverage:

- `compile::tests::hdri_knobs_reach_the_compiled_plan`.
- `compile::tests::hdri_without_a_file_warns_instead_of_panicking`.
- `hdri::tests::cached_load_reuses_the_same_map`.
- `raster::tests::hdri_light_samples_use_preintegrated_irradiance`.
- `raster::tests::hdri_light_illuminates_a_diffuse_surface`.
- `gpu::tests::hdri_light_packs_rotation_and_unscaled_intensity` (renamed in
  Phase 2 when the ambient fallback was replaced by real packing).
- `material::tests::environment_diffuse_follows_albedo_and_metallic`.
- Updated `model::project` migration tests now expect the sixth option and the
  three new HDRI parameters.

Validation:

- HDRI-focused suite: 12 passed, 0 failed, 1 ignored fixture generator.
- Full release suite: 1226 library tests, 2 binary tests, 1 NanoVDB integration
  test and 3 VDB golden tests passed; 0 failed; 6 library tests ignored. A
  clean single-threaded run and two later parallel runs all passed; one
  earlier parallel run hit a transient access violation that did not reproduce.
- No portable build, push or release-asset replacement was performed.

## HDRI Phase 2 — GPU environment lighting — 2026-12-12

The wgpu backend now samples a baked irradiance texture instead of degrading
HDRI lights to Ambient. `HdriMap::bake_irradiance()` precomputes `E / pi` for a
64×32 equirectangular grid using the same deterministic hemisphere sampler as
the CPU. Texel centres are generated with the inverse of
`direction_to_uv()`, so the shader can add each light's panorama rotation
before sampling. The texture is uploaded as `Rgba16Float` through a new
binding 5 and is shared scene-globally; when a comp has several HDRI lights,
the first readable one supplies the map and the others keep their own tint,
intensity and rotation.

Uniform packing was updated accordingly: HDRI is kind 5, `Intensity` no longer
carries the Ambient 0.35 factor, `right_width.w` carries rotation in degrees,
and `kind_range.z` carries the sample count. The WGSL branch applies
`albedo * (1 - metallic) * irradiance * tint * intensity` and skips the
punctual BRDF and ray shadows, matching the CPU's diffuse-only model. Specular
environment response is still deferred.

Regression coverage:

- `hdri::tests::baked_irradiance_matches_direct_integration`.
- `gpu::tests::gpu_hdri_diffuse_matches_the_cpu_reference`, a real offscreen
  64×64 render compared with `rasterise_scene`; centre pixels agree within
  0.02 on a uniform map.
- `gpu::tests::hdri_light_packs_rotation_and_unscaled_intensity`, updated from
  the Phase 1 fallback assertions to verify kind 5, rotation and sample count.

Validation:

- HDRI-focused suite: 14 passed, 0 failed, 1 ignored fixture generator.
- Full release suite: 1228 library tests, 2 binary tests, 1 NanoVDB integration
  test and 3 VDB golden tests passed; 0 failed; 6 library tests ignored.
- No portable build, push or release-asset replacement was performed.

## HDRI Phase 3 — UI, docs and portable build — 2026-12-12

The `Light3D` **HDRI File** browse button now offers an **OpenEXR HDRI**
filter and **All files**, so a float environment map can be chosen without
typing a path. README and both user manuals describe the new light type,
rotation, sample count, cache behaviour, CPU/GPU parity and the current
diffuse-only limit.

Two reference comps were added without touching user-owned comps:
`Comps/HDRI Reference.noda` and `Comps/HDRI Reference GPU.noda`. They use the
bundled synthetic studio EXR on `Comps/SampleCube.glb`, with the ambient fill
set to zero so the environment is the visible source. An engine regression
renders the CPU comp, switches the same graph to backend 1 and checks mean
frame drift below 0.08.

`scripts/package_portable.py` now copies the HDRI fixture, its provenance note
and both reference comps into the portable package, preserving the
`tests/fixtures/hdri/` layout used by the comp path.

A test-harness GPU lock was also shared with engine reference tests. Two
parallel full-suite runs had hit a transient `STATUS_ACCESS_VIOLATION` when
several headless wgpu devices were created concurrently; the lock now covers
the GPU device created by `ScanlineRender` tests as well as `GpuRenderer`
unit tests. It is `#[cfg(test)]` only and does not change application code.

Validation:

- Final full release suite: 1229 library tests, 2 binary tests, 1 NanoVDB
  integration test and 3 VDB golden tests passed; 0 failed; 6 library tests
  ignored.
- `cargo build --release --bin noda` produced `noda.exe` SHA-256
  `99863f5d6a3fc7df6bbf3a45eb94809a836442ffd92de194a8c2d888985717aa`.
- Portable build: `dist/Noda-Portable-0.22-hdri-lighting.zip`, SHA-256
  `53abddae200f6bc0a74e29fc24795c9c3ed62708a6c317c8b9e255b14f44b97c`.
  The package has 229 files and 230 ZIP entries; packaged `--selftest` passed
  with the stable centre `5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b`,
  and `sha256sum -c --quiet SHA256SUMS.txt` passed.
- No push, release publication or GitHub draft-asset replacement was performed.

## VDB wireframe icon — 2026-12-12

Marc supplied `3DIcons/VDBIcon.glb` and asked for the VDB volume to be drawn
as a wireframe icon in the 3D viewport, like the camera. The GLB is embedded
at compile time through `include_bytes!`, parsed once with the existing GLB
icon path, and exposed as `IconKind::Vdb`. `draw_icons()` now draws every
`CompiledVolume` at its compiled parent transform, so Z-up volumes inherit the
same -90° correction as the rendered volume. The wire uses the same quad-aware
painter and `Fill` toggle as the camera, projector, emitter and light icons.

`NOTICE` now lists the supplied GLB icons alongside the older OBJ icons. A
test parses the new GLB and checks its triangle count against the source model;
the all-icons test now includes both VDB and Emitter.

Validation:

- Focused icon suite: 6 passed, 0 failed.
- Full release suite: 1230 library tests, 2 binary tests, 1 NanoVDB integration
  test and 3 VDB golden tests passed; 0 failed; 6 library tests ignored.
- `cargo build --release --bin noda` produced `noda.exe` SHA-256
  `f86f186f9bf6eac7d5d370a29f0944ebb535fcf3bd68f6b378af86d0854771d3`.
- Portable build: `dist/Noda-Portable-0.22-vdb-wire-icon.zip`, SHA-256
  `b4e9424651c784b3209e008b9311994112250b54a8ede57c62680e6e4daafadb`.
  The package has 229 files and 230 ZIP entries; packaged `--selftest` and all
  checksums passed, with the unchanged selftest hash
  `5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b`.
- No push, release publication or GitHub draft-asset replacement was performed.

## HDRI specular reflections and ambient occlusion — 2026-12-12

Marc asked to skip an HDRI background and spend the remaining environment work
on specular reflections and ambient occlusion. Both are now implemented on the
CPU rasteriser and the wgpu backend.

`HdriMap` lazily builds a float radiance pyramid. Level 0 is the decoded EXR;
each following level averages 2×2 texels with horizontal wrap and vertical
clamp, so longitude seams and poles behave like the existing sampler. Roughness
selects a filtered level through `0.30 + 0.70 * roughness`; the small floor
keeps a mirror from reading one texel where the two backends' sub-texel
filtering would disagree. `environment_specular()` applies metallic/roughness
Fresnel and a mild roughness energy loss to that filtered radiance.

The GPU keeps the 64×32 baked irradiance at binding 5 and adds the radiance
pyramid at binding 6 plus a wrapped sampler at binding 7. WGSL performs the
same texel fetch, wrap/clamp and mip interpolation as Rust rather than relying
on hardware filtering, so the reflection path stays deterministic. HDRI light
uniforms now carry specular strength in `kind_range.w`, AO strength in
`center.w`, AO samples in `right_width.y`, AO radius in `shadow.y`, and an AO
enable flag in `shadow.x`.

Ambient occlusion uses deterministic cosine-weighted hemisphere rays against
the same world-space occluder triangles as punctual shadows. The receiver skips
its own triangles, `Shadow Bias` offsets ray origins, and the resulting factor
darkens both environment diffuse and environment specular. Four new `Light3D`
parameters were added: **Specular** (0-4, default 1), **AO Strength** (0-1,
default 0.5), **AO Samples** (1-16, default 8) and **AO Radius** (default 5).
Existing projects migrate automatically. Neither backend draws an HDRI
background. A comp with several HDRI lights still uses the first readable map
for both GPU textures while keeping each light's own controls.

`Comps/HDRI Reference.noda` and `Comps/HDRI Reference GPU.noda` now store the
four new values explicitly. The CPU/GPU reference assertion was widened from
0.08 to 0.11 mean absolute frame drift: the pre-existing diffuse normal
interpolation difference is about 0.055, and the approximate IBL reflection
amplifies it slightly. Dedicated unit tests cover the radiance pyramid, metal
Fresnel, AO darkening, GPU uniform packing, and CPU/GPU parity for diffuse,
specular and AO paths.

Validation:

- Focused HDRI suite: 20 passed, 0 failed, 1 ignored fixture generator.
- Final full release suite: 1236 library tests, 2 binary tests, 1 NanoVDB
  integration test and 3 VDB golden tests passed; 0 failed; 6 library tests
  ignored.
- `cargo build --release --bin noda` produced `noda.exe` SHA-256
  `27901575f3591a0bde137d1ebb372d48ee662ee9a6dd9e513e2490b4810e2f2a`.
- Portable build: `dist/Noda-Portable-0.22-hdri-ibl.zip`, SHA-256
  `12cc1f7a9c29aed9ae9ecd5051e78a110a0a3e6b6becdcc0da7f9351144efc80`.
  The package has 229 files and 230 ZIP entries; packaged `--selftest` passed
  with the stable centre `5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b`,
  and `sha256sum -c --quiet SHA256SUMS.txt` passed.
- No push, release publication or GitHub draft-asset replacement was performed.

## VDB scale, import fit and Radiance HDRI — 2026-12-12

Marc reported that `Comps/VDB_Test2.noda.bak` "is not the expected result" and
that he could not change the VDB size, which matters because the volume arrives
far larger than the scene. Two separate defects and one missing format were
behind it.

**The scale pivot rotated its own centre.** `parent_about_center()` composed the
Z-up correction into the pivot point as well as the node transform, so with
`Coordinate System = Z-up` the pivot landed at `R·c` while the volume's centre
lived at `R·c` only after `R` was applied. At `scale = 1` the pivot cancels and
the volume sat correctly; at any other scale it flew off by `(1 - s)·R·(R - I)·c`.
For the Embergen gasoline explosion that is roughly 90 world units — far outside
a telephoto frame — so dragging **Scale** made the volume vanish instead of
resize. The pivot is now expressed in the matrix's own input space, which is the
frame `grid_center()` measures in, and `coordinate_system` is no longer a
parameter of that function.

**There was no way to size an import.** A VDB carries its own units and an
Embergen explosion is around 205 units across, while a Noda scene is a handful
of units wide. `import_fit()` plus a **Fit to Volume** button on the `VdbIn`
node now read the density bounds of the frame on screen and write **Scale** and
**Translate X/Y/Z** so the volume lands on the origin with its longest side
`IMPORT_TARGET_SIZE` (2 units) long. The button skips forward through empty
frames, because frame 0 of a burst legitimately has no voxels, and honours the
node's coordinate system when converting the centre into the Y-up scene.

**Radiance HDRIs could not load.** The HDRI light only accepted float OpenEXR,
but the most common free HDRIs ship as Radiance `.hdr`. `scene/radiance.rs`
decodes the standard `32-bit_rle_rgbe` format — text header, new-style RLE
scanlines with the flat fallback, `EXPOSURE` scaling and `+Y` row flipping — and
converts RGBE to scene-linear radiance with the half-texel bias Radiance uses.
`HdriMap::load()` dispatches on the extension and the file dialog now offers
`.exr`, `.hdr` and `.pic`.

Separately, `engine::clean_path()` normalises every path read. Marc's HDRI
parameter stored `"C:/Users/.../golden_gate_hills_1k.hdr"` **with the quotes**,
a Windows "Copy as path" artefact, which made `std::fs` fail with
`os error 123` and no useful explanation. `expand_path()` and the HDRI reader
both go through the cleaner now, so quoted single files and quoted sequences
work.

Validation:

- Regression tests added: `uniform_scale_pivots_around_the_grid_centre_under_both_axis_conventions`
  (both coordinate systems, four scales, centre and corner invariants),
  `import_fit_centres_the_volume_and_normalises_its_size`,
  `clean_path_strips_the_quotes_windows_copy_as_path_adds`, and three Radiance
  decoder tests (flat RGBE, new-style RLE, missing `FORMAT`).
- End-to-end: `Comps/VDB_Test2.noda.bak` copied to `target/test-data/`, fitted
  to `scale = 0.009756` and `translate = (-4.5, 90.0, 0.5)`, rendered at frame
  27 through `--project-render`. The explosion fills the frame as expected and
  the render log is empty; the previous `os error 123` warning is gone.
- `golden_gate_hills_1k.hdr` decodes to 1024×512, peak 90880, mean red 0.702,
  and samples a blue sky straight up — the same numbers the EXR path would give
  for an equivalent file.
- Final full release suite: 1243 library tests, 2 binary tests, 1 NanoVDB
  integration test and 3 VDB golden tests passed; 0 failed; 7 ignored.
- Build artifacts were superseded by the next section, which rebuilt the same
  `dist/Noda-Portable-0.22-vdb-scale-hdri.zip` from the newer source.

## VDB tool artwork and File › Open Recent — 2026-12-12

Marc supplied `assets/VDB.png` for the VDB Volume tool and asked for a way to
reopen a recently saved project from the File menu.

The tile is on the same 512×295 canvas as every other supplied badge and is
embedded with `include_bytes!` like its neighbours, so the shelf works from any
directory. `icon_bytes()` gained the `VdbIn` arm; the tool previously fell
through to the two-letter fallback. `supplied_icons_are_mapped_and_decodable`
now expects 87 mapped tiles instead of 86, and `every_supplied_tool_png_is_mapped`
covers the new file automatically because it walks `assets/`.

**Open Recent** is a new submenu directly under **Open…**. `Preferences` gained
`recent_projects: Vec<PathBuf>` with `#[serde(default)]`, so an existing
preference file loads unchanged. `push_recent()` compares canonical paths — so
a file reached through a relative spelling is moved rather than duplicated —
while storing the path exactly as supplied, because a Windows canonical path
carries a `\\?\` prefix that would look broken in a menu. The list is capped at
`RECENT_PROJECT_LIMIT` (10) and de-duplicated on load, so a hand-edited
preference file cannot grow without bound. `load_project()` records on every
successful open, `save_internal()` on every successful save including Save As
and autosave.

A project that has been moved or deleted stays in the menu but is disabled,
which explains the situation instead of silently dropping the row; picking it
is impossible while disabled, and the stale entry is removed with a status-line
note if it ever does get chosen. **Clear Menu** empties the list and persists
the change. The submenu body lives in `recent_menu_items()` so a headless egui
context can drive it — the menubar itself needs a full `SlateApp`, which needs a
window — and `recent_label()` qualifies each row with its folder so two
`project.noda` files in different comps stay distinguishable.

Validation:

- New tests: `recent_projects_are_newest_first_deduplicated_and_capped`
  (ordering, re-open move, cap, forget),
  `a_hand_edited_recent_list_is_deduplicated_on_load` (dedupe, empty entries,
  and a preference file predating the field),
  `recent_menu_labels_name_the_file_and_its_folder`, and
  `recent_menu_renders_every_branch_without_a_click` (empty list, a live file
  and a missing one, all through a real egui frame).
- `write_to_round_trips_preferences` now carries a recent entry through the
  JSON round trip.
- Icon suite: 6 passed. Full release suite: 1247 library tests, 2 binary tests,
  1 NanoVDB integration test and 3 VDB golden tests passed; 0 failed;
  7 ignored; no compiler warnings.

Artifacts for this milestone were superseded by the next section, which rebuilt
the same ZIP from newer source. No push, release publication or GitHub
draft-asset replacement was performed.

## HDRI browse button, Model3D primitives and self shadows — 2026-12-13

Marc asked for three things before returning to VDB: a file-picker button beside
the HDRI path on `Light3D`, built-in Plane/Cube/Sphere geometry in `Model3D`
that can take an image material or a camera projection, and shadows with both
projected and self-shadow components. VDB is deliberately untouched in this
milestone and will be revisited with 3D Camera Tracking.

**The HDRI browse button existed but could never be reached.** The dialog chain
already had an `.exr`/`.hdr`/`.pic` branch, but `is_path` in `params.rs` did not
list `hdri_path`, so the ellipsis button was never drawn for that row. The
predicate is now a testable `param_is_path()` that includes the HDRI field, and
the button is labelled **Load** with a matching tooltip instead of a bare
ellipsis. `param_is_path()` and `browse_button_label()` are covered by a unit
test.

**Procedural primitives.** `scene/primitives.rs` generates indexed meshes with
full 0..1 UVs and outward normals: a subdivided XZ plane with an upward normal,
a six-face cube with per-face UVs, and a smooth UV sphere. `Model3D` gains
`Geometry` (`File`/`Plane`/`Cube`/`Sphere`), `Size` (longest dimension) and
`Detail` (plane subdivisions or sphere segments). The compile step turns the
selection into a one-part `Model`, so image materials, displacement,
`Projector3D` plates, occluders and both render backends need no special case.
The file row is hidden when a primitive is active and the primitive rows are
hidden in `File` mode.

**Self shadows.** The deterministic ray shadows already covered object-to-object
occlusion but skipped every receiver's own triangles, which prevented contact
darkening on concave geometry. `Light3D` gains **Self Shadow** (default on for
new lights), compiled into `CompiledLight.self_shadow`. The CPU ray origin uses
3× the bias and a quarter of the sideways jitter when self-shadowing, so a
triangle corner cannot shadow itself while neighbouring faces still occlude.
The GPU packs the toggle into `shadow.x` as `2` (cast + self) versus `1` (cast
only), keeping the HDRI AO use of the same slot intact; the WGSL mirrors the
bias and skip rules exactly. The **Shadow** drawer now starts open so the
controls are discoverable.

Validation:

- Four primitive mesh tests (UV range, cube face normals, smooth sphere,
  winding agreement), two compile tests (primitive without a file, file mode
  still warns on an empty path), a UI test for the labelled HDRI button and an
  inspector test for the open shadow drawer.
- CPU self-shadow test uses a concave shelter mesh: a floor point facing an
  overhead light is lit at visibility 1.0 with self-shadow off and blocked
  below 0.1 with it on. The GPU has a matching render test and a uniform-packing
  test for `2`/`1`/`0`.
- End-to-end renders through `--project-render`: a comp built from
  `Comps/3D Shadow.noda` with a 12-unit plane and a sphere shows a clean cast
  shadow plus the sphere terminator; swapping the floor for an untextured card
  and adding a `Projector3D` confirms a `Checkerboard` plate lands on the
  generated plane; wiring a `Material3D` colour image confirms the generated UVs
  reach the shader. The original `Comps/3D Shadow.noda` still renders without
  acne after migration adds `Self Shadow`.

Artifacts for this milestone:

- Full release suite: 1258 library tests, 2 binary tests, 1 NanoVDB integration
  test and 3 VDB golden tests passed; 0 failed; 7 ignored.
- `cargo build --release --bin noda` produced `noda.exe` SHA-256
  `c44af81ea66dee4724203db502313d8a8fe114f10b683508855c36a1336c499a`.
- Portable build: `dist/Noda-Portable-0.22-vdb-scale-hdri.zip`, SHA-256
  `3aefc1c1f7d0942828b9148f3b4d88450eb93c6f942be1e027ad0dfd4b87d1ea`.
  The package has 229 files and 230 ZIP entries with no directory entries;
  `--selftest` ran and `sha256sum -c --quiet SHA256SUMS.txt` passed. The shipped
  README and both manuals contain the new HDRI, primitive and shadow docs.
- No push, release publication or GitHub draft-asset replacement was performed.

## Master baseline: gate the unfinished workstreams — 2026-12-13

Marc asked for a stable Master that carries everything already working while
keeping three workstreams out of scope for now: 3D Particles, VDB and 3D
Camera Tracking. They will be resumed separately, particles first. Nothing was
deleted: `particules-fyrox`, `particules-blender`, `vdb-import` and
`effectcraft-camera-tracking` still hold their dedicated history, and all three
kinds remain in `NodeKind::ALL` so saved comps keep loading.

The existing `CAMERA_TRACKER_3D_ENABLED` pattern was generalised with
`PARTICLE_3D_ENABLED` and `VDB_ENABLED` in `src/model/node.rs`, all three false.
`NodeKind::is_creatable()` now switches on the kind rather than special-casing
only the tracker, so the shelf, the Add menu and script node creation all hide
the gated tools. `walk()` in `compile.rs` skips a gated node's subtree with a
"disabled in this build" warning, which keeps old projects loadable but stops
the Master renderer from simulating particles or raymarching a volume. The
three gated kinds are leaves, so skipping their subtree cannot lose geometry.
Each constant can be flipped in a development build to restore that
workstream.

Validation:

- New `master_gates_particles_vdb_and_camera_tracking` checks that all three
  kinds stay in `ALL`, resolve their class names, are absent from the shelf
  listing and are not creatable, while the 3D tools that do ship remain
  creatable.
- The seven tests that exercise particle/VDB compilation and rendering now
  skip themselves when their gate is off; their bodies are intact for a dev
  build with the constant flipped.
- Full release suite: 1260 library tests, 2 binary tests, 1 NanoVDB integration
  test and 3 VDB golden tests passed; 0 failed; 7 ignored.

Artifacts for this milestone:

- `cargo build --release --bin noda` produced `noda.exe` SHA-256
  `554795394b902e9b745d1bfd5bc91b7b21ec9e577788d41ddd20c1fff70ab385`.
- Master portable build: `dist/Noda-Portable-0.22-master.zip`, SHA-256
  `f6df1e6538ccf6e9c161bcf9868092b12551ae52afcaa8b30dcd79cb10d9a135`.
  The package has 229 files and 230 ZIP entries with no directory entries;
  `--selftest` ran and `sha256sum -c --quiet SHA256SUMS.txt` passed. The shipped
  README and both manuals carry the Master scope note.
- No push, release publication or GitHub draft-asset replacement was performed.

## Clean-room native particle system — 2026-12-13

Master now ships its own deterministic 3D particle system. The former
Fyrox/Legacy/Blender-derived emitters were removed from the Master tree and
remain preserved on their dedicated branches; `PARTICLE_3D_ENABLED` is now
`true`, while VDB and Camera Tracking stay gated.

Architecture:

- `engine/scene/particle_system.rs` defines the shared 80-byte `repr(C)`
  `Particle`, the 160-byte `EmitterConfig`, `ParticleSimulator`, the deterministic
  integer hash/value-noise/curl-noise pair, and the CPU backend. Both structs
  are `Pod + Zeroable`; the WGSL twin of the math lives beside the Rust code as
  `WGSL_COMMON` so the two formulas can be diffed directly.
- Scrubbing is frame-addressed: a snapshot every 30 frames, fixed `dt = 1/fps`,
  replay from the nearest earlier snapshot. Stable particle ids and
  `seed + frame + id` randomness mean visit order cannot affect frame N.
- `engine/scene/particle_gpu.rs` implements the same trait with a wgpu compute
  pipeline. Atomic live/dead counters report the pool split; each request
  restores the nearest host snapshot and dispatches only the missing frames.
  A CPU/GPU state comparison test validates parity.
- `engine/scene/particle_render.rs` provides `render.wgsl`: an indexed quad with
  one `Particle` per instance, camera basis reconstructed from the view matrix,
  premultiplied alpha blending and optional IMG sprite. Depth writes stay off;
  CPU ordering uses `sort_unstable_by` on view-space depth and the GPU strategy
  is a bitonic compute sort followed by a sorted indirect draw.
- `Particle3D` parameters were replaced by Emitter/Physics/Lifetime/Colour
  groups. `CompiledEmitter` now carries `EmitterConfig` directly. The CPU
  scanline path and the 3D viewport/preview/picker share one snapshot-backed
  `CpuSimulator`, cleared whenever the config changes. Old projects load with
  the new schema instead of the purged models.

Validation:

- `cargo check --all-targets` passed.
- Full suite passed twice in parallel: 1260 library tests, 2 binary tests,
  1 NanoVDB integration test, 3 VDB golden tests; 0 failed, 6 ignored plus
  1 doc-test ignored. An initial parallel run hit an adapter-creation access
  violation; the three new GPU tests now share the existing `DEVICE_LOCK`, and
  two consecutive parallel runs are clean.
- Particle-focused run: 19 tests including CPU/GPU parity, billboard rendering,
  shader compilation, frame-order independence, snapshot replay, and a full
  `ScanlineRender` scrub-order regression.
- `cargo build --release --bin noda` produced `noda.exe` SHA-256
  `fcf8fa437eafc33c8d4ea8b603b6a43086e738f95c3c4a54ae7eac6c2c44a13e`;
  `--selftest` passed.
- Portable build: `dist/Noda-Portable-0.22-native-particles.zip`, SHA-256
  `4d6400f96f6b603e550ce56258e534918a0e921380a05c2fe034bf5eb3c2d51c`.
  230 files, 231 ZIP entries, no directory entries; the shipped
  `3D Particles Native.noda` demo renders visible sprites from the extracted
  package, and `--selftest` plus `sha256sum -c --quiet SHA256SUMS.txt` passed.
- README and both user manuals describe the native emitter and the reduced
  Master gate scope. No push, release publication or GitHub asset replacement
  was performed.

### Camera-facing sprite follow-up

- `Particle3D` gained an explicit **Emitter › Face Camera** switch (default on).
  When on, each quad uses the active camera's right/up axes; when off, it stays
  in the emitter's parent XY plane. The flag is carried in `CompiledEmitter`
  and consumed by the CPU scanline renderer, the viewport preview and the
  picker. A compile test checks both states.
- Fixed `billboard_world_rotated`: the old code derived the rotated `up` from
  the already rotated `right`, applying spin twice and shearing quads into
  spikes. The rotation now starts from the original axes; a new unit test
  checks orthonormality after a quarter turn.
- Particle sprites are drawn in the 3D viewport whenever **Textured** is on,
  without needing global **Fill**.
- Shipped `Comps/3D Particles Sprite.noda` with a `FileIn` PNG plate
  (`Comps/ParticleSprite.png`) so camera-facing sprites can be checked
  immediately. The extracted package renders it with no log warnings.
- Final suite after these changes: 1260 library + 2 binary + 1 NanoVDB +
  3 VDB tests passed, 0 failed. Release exe SHA-256
  `fcf8fa437eafc33c8d4ea8b603b6a43086e738f95c3c4a54ae7eac6c2c44a13e`;
  portable ZIP SHA-256
  `4d6400f96f6b603e550ce56258e534918a0e921380a05c2fe034bf5eb3c2d51c`
  (232 files / 233 entries), extracted selftest and checksums passed.
  Packaging was rerun from a separate staging copy because the user still had
  Noda open from `dist/Noda-Portable`; their process was left untouched.

### Motion Blur polygon fix and particle blend mode — 2026-12-13

The first Motion Blur previews showed dark polygonal shards inside the glow.
Controlled renders isolated the cause: with `premultiply` off, a sprite whose
RGB stays golden while alpha falls to zero paints solid rectangles; with
correct premultiplication, the remaining shards were the sprite's dim,
low-alpha edges being alpha-over-composited on top of brighter particles.
Stretching those edges over a shutter interval made the effect obvious. Spin
was ruled out with a probe comp that set `spin = 0`.

Fixes:

- `Particle3D` gained **Emitter › Blend** with `Add` (default) and `Over`.
  Additive sprites emit light, so translucent edges cannot darken brighter
  particles underneath. `Over` remains available for smoke and flags.
- `CardInstance` now carries `additive` and `depth_write` flags. Additive cards
  sum RGB and cap accumulated alpha; alpha-blended particle cards never write
  depth, so stretched quads cannot leave fixed-depth holes in later sprites.
- The 3D viewport uses a zero-alpha premultiplied vertex tint for `Add`, which
  makes egui's standard blend equation add particle light too.
- `Comps/3D Particles Sprite.noda` keeps the tuned camera distance 8,
  **Initial State** 36 and **Motion Blur** 0.12, and now stores `Blend = Add`.
  Both demo comps and the temporary probe were updated with the new key; the
  probe was removed after diagnosis.
- `docs/release/native-particles-demo-frame48.png` and
  `native-particles-sprite-frame48.png` were regenerated from the shipped comps
  with the final renderer. Both preview images are free of the dark shards.

Validation:

- `cargo check --all-targets` passed.
- Focused particle suite: 24 tests passed, including the new
  `additive_particles_never_darken_a_brighter_sprite` raster regression and
  compile checks for both `Add` and `Over`.
- Full suite: 1264 library + 2 binary + 1 NanoVDB + 3 VDB tests passed;
  0 failed, 6 ignored plus 1 ignored doc-test.
- `cargo build --release --bin noda` produced `noda.exe` SHA-256
  `345cac310d7136a06997180e76d88ccb8ca2ec14e93854b311cfc502366eaa82`;
  `--selftest` passed in both the staging folder and the extracted ZIP.
- Portable build: `dist/Noda-Portable-0.22-particle-blend.zip`, SHA-256
  `0ced32590cfb3e9c4de4a8655240ecd3548afbe009d16b5757922a7030f6729e`.
  232 files, 233 ZIP entries, no directory entries or backslashes; extracted
  checksums reported 0 mismatches. A headless render of the extracted sprite
  demo at frame 48 returned `logs=None` and the clean preview pixels.
- README and both manuals document the Blend knob and the additive default.
  Packaging used a separate `dist/Noda-Portable-mbfix` staging folder, so the
  Noda process the user had open from `dist/Noda-Portable` was not touched.
  No push, release publication or GitHub asset replacement was performed.

## Roto transform fix and layer hierarchy — 2026-12-13

Reported issue: Rectangle and Ellipse items deformed under Roto rotation and
non-uniform scale even though Beziers had already been corrected. The item
transform itself was correct; the rasteriser rebuilt an axis-aligned primitive
from `points[0]` and `points[2]`, so it discarded the transformed outline.

Fixes:

- `ops::raster_mask_shape()` now samples the full point path for every shape
  with three or more points. Rectangle and Ellipse use all transformed points,
  with per-point falloff interpolated along each segment; only the legacy
  two-point form keeps its analytic primitive. Bounds use the same sampled
  path, so rotated tips and feathers are not clipped.
- Added a serialisable layer table (`Roto.layers`) with `name`, `parent` and a
  layer-owned translate/rotate/scale/pivot. The inspector shows a compact
  parent menu on each layer row, indents children by parent-chain depth and
  exposes the layer transform behind **TF**.
- The renderer composes parent → layer → item as one aspect-correct affine
  matrix. Shapes, clone selections, brush stamps and their erasers inherit the
  chain; clone/reveal source sampling undoes the layer transform first.
  Self-parenting and cycles are rejected; loaded cycles are broken
  deterministically; renaming a parent updates child references. Old comps get
  identity layers and keep their flat visual stack.

Validation:

- Focused Roto rotation regressions, hierarchy tests and UI help test passed.
- Full `cargo test --all-targets` passed: 1297 library tests (including the
  three new Roto raster tests and the new hierarchy tests), 2 binary, 1
  NanoVDB and 3 VDB tests; 0 failed, 6 ignored.
- README and both manuals document layer parenting and the Rectangle/Ellipse
  fix. No portable build was repackaged after this change; nothing pushed or
  published, and no user-owned comps, VDB files or backups were modified.

## Particle rotation, Model3D unified scale and raytrace crash — 2026-12-13

Changes:

- Particle sprites now start upright. **Face Camera** remains the default, but
  the former random per-particle angle and spin were removed from the default
  path. **Random Rotation** is an opt-in `Emitter` flag; when enabled it
  restores the random initial angle and **Spin** animation. The flag occupies
  `EmitterConfig.header[3]`, preserving the shared 160-byte CPU/GPU layout, and
  the WGSL spawn path uses the same condition as Rust.
- `Model3D` gained **Unify Scale** (`uniform_scale`, shown as **Unify XYZ**)
  beside **Lock Scale**. When checked, a Scale X/Y/Z edit in the inspector or
  a matching axis drag in the 3D viewport writes the new value to all three
  axes. No other 3D node exposes this parameter.
- Fixed the `RaytraceRender` stack overflow on `Comps/MyTestRaytrace.noda`.
  Nested BVH subtrees kept child indices relative to their own subtree root;
  flattening followed a self-loop at node 1 and exhausted the stack on the
  supplied Suzanne mesh. Child indices are now rebased when a subtree is
  appended, and flattening uses an explicit stack instead of recursion.

Validation:

- Focused particle, Model3D and BVH regressions passed, including
  `sprites_are_upright_unless_random_rotation_is_requested`,
  `model3d_uniform_scale_writes_all_three_axes` and
  `nested_subtree_indices_are_rebased_before_flattening`.
- The reported comp rendered headlessly after the fix: node 8, frame 0,
  scale 0.1 → 192×108, centre `[0.1897, 0.1897, 0.1897, 1.0]`, no crash.
- Full `cargo test --all-targets` passed: 1306 library tests (1300 passed,
  6 ignored), 2 binary, 1 NanoVDB and 3 VDB tests; 0 failed. The interaction
  benchmark reported `status: pass`. Non-fatal incremental-cache lock warnings
  came from other processes holding build-cache locks.
- README and both manuals now document upright particles, opt-in Random
  Rotation, Model3D Unify XYZ and the Raytrace Render node. Nothing pushed or
  published, and no user-owned comps, VDB files or backups were modified.

Portable build:

- Built `target/release/noda.exe`, staged a fresh Noda-only folder at
  `dist/Noda-Portable-0.22-2026-12-13` and wrote
  `dist/Noda-Portable-0.22-2026-12-13.zip`.
- The old Shark/Slate alias executables and legacy icon assets were not carried
  into the new stage; `Noda.cmd` still launches `noda.exe`.
- Package validation: 237 files, 238 ZIP entries, 0 checksum mismatches.
  Packaged `--selftest` passed; the supplied raytrace comp rendered at node 8,
  frame 0, scale 0.1 in 656 ms with no crash.
- ZIP SHA256:
  `f52e547c6d1d3611ee9baca046f59ba69e07193eb766d725ef3b51a3eb92c6e6`.

## GGX specular fix for rough raytrace surfaces — 2026-12-13

Question: `Comps/MyTestRaytrace2.noda` showed a readable Suzanne reflection on
a floor whose Material3D had roughness 1. The material was transmitted
correctly (`metallic 0`, `roughness 1`, white base colour); the path tracer's
specular lobe was the source.

Fixes:

- Replaced the cosine-hemisphere specular approximation with GGX visible-normal
  sampling. GGX `alpha = roughness²`, Schlick Fresnel sets the dielectric/metal
  specular weight, and the specular branch is selected with the Fresnel
  probability instead of a fixed 25% path.
- The VNDF sampler now follows Heitz's spherical-cap construction. The first
  pass used the wrong cap mapping; it was corrected to the canonical
  `st = mix(sqrt(1 - ct²), st, 0.5 * (1 + vh.z))` form.
- Removed the fallback that reflected invalid VNDF samples about the geometric
  normal. At high roughness some visible-normal samples reflect below the
  surface; that fallback turned them into perfect mirror rays and produced the
  crisp inverted Suzanne. Invalid samples now contribute zero.
- Added the VNDF cosine term to the specular throughput so the GGX BRDF/PDF
  ratio stays energy-consistent.

Validation:

- Focused `renderer_rt::path::tests`: 5 passed. New checks assert the Heitz cap
  mapping, squared roughness, Fresnel/throughput weighting, absence of the
  fixed 25% path and absence of the mirror fallback. The render regression now
  asserts that a rough material suppresses the coherent reflection instead of
  requiring a non-zero rough reflection.
- Full `cargo test --all-targets`: 1308 library tests (1302 passed, 6 ignored),
  2 binary, 1 NanoVDB and 3 VDB tests; 0 failed.
- Re-rendered `Comps/MyTestRaytrace2.noda` at node 8, frame 0, scale 0.5:
  960x540, centre `[0.26716, 0.26716, 0.26716, 1.0]`, no readable mirrored
  Suzanne. The cast shadow and a broad non-figurative sheen remain. The
  validation frame is kept at `docs/release/raytrace-ggx-validation.png`.
- README and both manuals describe GGX specular sampling and the roughness 1
  behaviour.

Portable build:

- Staged a fresh Noda-only folder at
  `dist/Noda-Portable-0.22-2026-12-13-ggx` and wrote
  `dist/Noda-Portable-0.22-2026-12-13-ggx.zip`. The user's open portable
  executable was not touched.
- Package validation: 237 files, 238 ZIP entries, no directory entries or
  backslashes; all 237 checksums verified. Packaged `--selftest` passed and the
  packaged binary re-rendered the supplied raytrace scene with `logs=None` and
  the same centre pixel.
- Packaged `noda.exe` SHA256:
  `cc2d466846f67bc1d1d6415d25ff0710ae0c775b4c6019c8e75b7f7d84ab8283`.
- ZIP SHA256:
  `2a5811d6910384a1494f7afaedc843f94d77379c33e5377f5140dd2d36b0e156`.
- Nothing pushed, published or uploaded, and no user-owned comps, `.nodabckp`
  backups, VDB files or Python caches were modified.

## Per-shape Roto parenting and reflection cheat — 2026-12-13

The layer-level Roto hierarchy from the earlier entry was judged unclear by the
user and has been replaced by the requested shape-level hierarchy. The user also
chose to bend physical correctness artistically for the raytraced floor rather
than accept a readable reflection at roughness 1.

Changes:

- `RotoShapeData` now carries an optional `parent`. Parenting is shape-to-shape
  inside one layer and only changes the inherited transform; row order still
  decides blending. Layer rows are flat containers and no longer offer a layer
  parent menu, while a layer's own **TF** still transforms everything inside
  it. Legacy `Roto.layers[].parent` values remain readable in old comps but no
  longer affect rendering.
- Bezier, Rectangle and Circle rows have a right-hand **Parent** combo. Child
  rows are indented by parent-chain depth and their tooltip names the parent.
  Candidates are restricted to other shape items in the same layer; self,
  descendants, strokes, unknown labels and cross-layer shapes are excluded.
  Loaded references are normalised, cycles are broken, and renaming a parent
  updates child references.
- The effective transform composes layer container → parent-shape chain → item
  local transform. Rectangle and Ellipse rasterisation keeps the full
  transformed point path, so the earlier rotation/scale fix still applies.
- `Material3D` gained **Surface › Reflection** (`reflection`, 0–1, default 1).
  `PbrMaterial` carries the value, `compile` reads it with a backwards-compatible
  accessor, and `RtMaterialGpu.emissive.w` transports it without changing the
  GPU layout size. The WGSL BSDF uses
  `p_spec = spec_probability * reflection` and gives the unused probability to
  the diffuse branch; the specular weight still divides by the physical Fresnel
  probability, so low reflection does not blow up the surviving lobe.
- AOV output paths were checked: AOVs are accumulated and resolved separately
  and are not mixed into Beauty, so no AOV-influence change was needed.

Validation:

- Focused suites: `engine::roto::tests` 30 passed, `renderer_rt::path::tests`
  6 passed, `engine::scene::compile::tests` 44 passed, `ui::roto::tests`
  13 passed.
- Full `cargo test --all-targets` passed: 1306 library tests passed and 6
  ignored, 2 binary, 1 NanoVDB and 3 VDB tests; 0 failed. Interaction benchmark
  reported `status: pass`. Non-fatal incremental-cache lock warnings came from
  other processes holding build-cache locks.
- Temporary copies of the user's scene were rendered at node 8, frame 0,
  scale 0.5. The 128-spp comparison frames are kept at
  `docs/release/raytrace-reflection-default-128.png` and
  `docs/release/raytrace-reflection-zero-128.png`: Reflection 1 keeps a faint
  mirrored Suzanne, Reflection 0 removes it while diffuse lighting and the cast
  shadow remain. The user's `Comps/MyTestRaytrace2.noda` was not modified.
- README and both manuals now document shape-level Roto parenting and the
  Material3D Reflection cheat; stale layer-parent instructions were removed.

Portable build:

- Built `target/release/noda.exe`, staged a fresh Noda-only folder at
  `dist/Noda-Portable-0.22-2026-12-13-shape-reflect` and wrote
  `dist/Noda-Portable-0.22-2026-12-13-shape-reflect.zip`. The user's open
  portable executable was not touched.
- Package validation: 237 files, 238 ZIP entries, no directory entries or
  backslashes; all 237 checksums verified in both the staging folder and an
  extracted copy. `--selftest` passed in both locations.
- Packaged headless renders from the two temporary scenes returned `logs=None`:
  Reflection 1 gave centre `[0.25272956, 0.25272956, 0.25272956, 1.0]` and
  Reflection 0 gave `[0.26049003, 0.26049003, 0.26049003, 1.0]` at 960×540,
  with different PNG hashes. Visual inspection confirmed the reflected object
  disappears at 0 while the cast shadow remains.
- Packaged `noda.exe` SHA256:
  `7d7f797cc0a326d3142b022f92943950545bc4a31334d1fb6990cca57a9a567c`.
- ZIP SHA256:
  `a0331b34ad805ebfe7b04d79de684bdbe94e908069adf57d0537a1bf766603d9`.
- Nothing pushed, published or uploaded, and no user-owned comps, `.nodabckp`
  backups, VDB files or Python caches were modified.

## OS drag-and-drop into File In — 2026-12-13

Feature: image and movie files can now be dragged from Explorer/Finder straight
into Noda.

- `SlateApp::update()` reads `egui::InputState::raw.dropped_files` and routes
  local media paths into `FileIn` nodes. Non-media files and files without a
  local path are ignored.
- A drop resolves to the FileIn painted under the pointer, then the inspector
  selection, then the graph marquee selection. Dropping with no FileIn target
  creates one at the drop position; `GraphViewState::world_at_screen()` and
  `node_at_screen()` reuse the same canvas transform and hit-testing as mouse
  clicks, including collapsed Backdrop contents.
- Numbered siblings are detected immediately for newly created readers: the
  drop is the confirmation, so no extra modal is shown. Movies adopt the
  project format, FPS and range through the existing path application code.
  Dropped onto an existing FileIn, a still still offers the usual sequence
  prompt. Several unrelated files create one reader each; several frames from
  one series collapse to a single sequence.
- `set_file_in_path()` now holds the shared path/timing work used by the
  browser, the importer and OS drops.

Validation:

- Focused `cargo test --lib drop`: 18 passed, including
  `dropped_media_paths_accept_local_media_only`,
  `os_drop_targets_the_hovered_file_in_before_the_selection` and
  `screen_drop_positions_map_to_world_and_pick_the_painted_node`.
- Full `cargo test --all-targets`: 1309 library tests passed, 6 ignored, 0
  failed; 2 binary, 1 NanoVDB and 3 VDB tests passed. Interaction benchmark
  reported `status: pass`. Non-fatal incremental-cache lock warnings came from
  other processes holding build-cache locks.
- README and both manuals document the drop behaviour. No user-owned comps,
  backups or VDB files were modified.

Portable build:

- Built `target/release/noda.exe`, staged a fresh Noda-only folder at
  `dist/Noda-Portable-0.22-2026-12-13-dragdrop` and wrote
  `dist/Noda-Portable-0.22-2026-12-13-dragdrop.zip`. The user's open portable
  executable was not touched.
- Package validation: 237 files, 238 ZIP entries, no directory entries or
  backslashes; all 237 checksums verified in both the staging folder and an
  extracted copy. `--selftest` passed in both locations, and the packaged
  README contains the drag-and-drop instructions.
- Packaged `noda.exe` SHA256:
  `74d15f99710ed30b645d1fb803f5fa91ef293bb45976ca1c6f7b8b93bcab8e38`.
- ZIP SHA256:
  `ae0b335efe6b4a0b2cbffe27113e1769f0675a4c17b37d6acd2ee8edd1460357`.
- Nothing pushed, published or uploaded. GitHub publication is deliberately
  deferred until the user has tested this build and explicitly confirmed.

## Roto translation gizmo — 2026-12-13

Feature: closed Roto shapes now have a third centre-gizmo controller for moving
the whole item, completing the rotation/scale/translation set requested after
the parent/child hierarchy and drag-and-drop builds.

- `roto_shape_gizmo_geometry()` returns `(center, rotate, scale, translate)`.
  The new handle sits directly below the pivot at the same clamped
  screen-space radius used by the existing two arms.
- `RotoShapeHandle::Translate` and `OverlayDrag::RotoShapeTranslate` use the
  same 11 px screen-space hit radius as Rotate and Scale. Painting draws a
  green diamond below the pivot and a third stem from the centre.
- The drag seed stores the press pointer and the item's starting Translate.
  Each move converts both pointer positions through `EditSpaceMap`, then writes
  the relative node-space delta into the shape's Translate knobs through
  `set_roto_item_transform()`. This avoids first-frame snapping and stays
  correct when the Roto spline is authored on a different plate size.
- Because the gizmo writes the item's transform rather than its spline points,
  a parented child follows when its parent is translated, matching the existing
  inherited rotation and scale behaviour. Row order and Parent menus are
  unchanged.

Validation:

- New regressions: `rectangle_gizmo_translates_the_whole_shape` checks hit
  detection, pixel-to-normalised translation and an unchanged point outline;
  `translating_a_parent_shape_carries_its_child` checks the child's effective
  transform. Existing rotate/scale and axis-aligned gizmo tests were updated to
  the four-point geometry and still pass.
- Focused `cargo test --lib ui::viewer::tests`: 52 passed, 0 failed.
- Full `cargo test --all-targets`: 1311 library tests passed, 6 ignored,
  0 failed; 2 binary, 1 NanoVDB and 3 VDB tests passed. Interaction benchmark
  reported `status: pass`. Non-fatal incremental-cache lock warnings came from
  other processes holding build-cache locks.
- README and both manuals now describe the blue rotate circle, gold scale
  square and green translate diamond. No user-owned comps, `.nodabckp` backups,
  VDB files or Python caches were modified.

Portable build:

- Built `target/release/noda.exe`, staged a fresh Noda-only folder at
  `dist/Noda-Portable-0.22-2026-12-13-roto-translate` and wrote
  `dist/Noda-Portable-0.22-2026-12-13-roto-translate.zip`. The user's open
  portable executable was not touched.
- Package validation: 237 files, 238 ZIP entries, no directory entries or
  backslashes; all 237 checksums verified in both the staging folder and an
  extracted copy. `python -m zipfile -t` reported no errors. `--selftest`
  passed in both locations, and the packaged README/manuals contain the new
  three-handle instructions.
- Packaged `noda.exe` SHA256:
  `298d666bcc2d93ef05abb07c1fd1b8cf72b42b195587f78055d364e05869a2be`.
- ZIP SHA256:
  `c1eb1c6d64d61c99500c9a375665c5bc9246916050f7a98e68b8073e202b2619`.
- GitHub publication was completed after the user explicitly confirmed the new
  Master. Because the local and GitHub histories were unrelated, a clean publish
  worktree was based on the previous GitHub `master` (`16522ba`) and only the
  current source, docs, scripts, tests and shipped assets were overlaid. The old
  GitHub history was preserved as branch
  `pre-noda-master-2026-12-13` at `16522ba`.
- Remote `master` and tag `v2026.12.13` now point to `c53406b`. Published release:
  `https://github.com/MarcUrlus/Noda/releases/tag/v2026.12.13`. The uploaded asset
  was re-downloaded through the GitHub API and its SHA256 matched
  `c1eb1c6d64d61c99500c9a375665c5bc9246916050f7a98e68b8073e202b2619`.
- GitHub warned that three bundled `GLB/*.glb` reference models are larger than
  the recommended 50 MB per-file limit; the push and asset upload succeeded.

## Roto pivot markers — 2026-12-14

Implementation:

- The viewer now draws a small filled mauve circle at the real pivot of every
  visible, used Roto vector shape. Brush, Eraser, Reveal and unused or hidden
  items are skipped; Clone selections keep a marker because they use the same
  centre gizmo as Bezier/Rectangle/Ellipse shapes.
- `roto_shape_pivot_positions()` uses
  `engine::roto::effective_item_transform()`, so the dot follows the parent
  shape chain and the layer TF, not just the item's raw 0–1 pivot. It is
  painted after the spline and gizmo so it stays readable even when the pivot
  sits on a green point. The active item's dot is slightly larger.
- The existing three-handle gizmo is unchanged. Its cross still marks the
  bounding-box centre, because first use moves the stored pivot there without
  moving the shape; the mauve dot is the honest indicator of the stored pivot
  before that normalisation.

Validation:

- New regressions: `roto_pivot_markers_show_only_visible_vector_shapes`
  checks hidden/unused/paint filtering;
  `roto_pivot_markers_follow_parent_and_layer_transforms` checks the composed
  pivot position; `roto_pivot_marker_uses_the_stored_pivot_not_the_gizmo_centre`
  documents why both markers can differ.
- Focused `cargo test --lib ui::viewer::tests`: 55 passed, 0 failed.
- Full `cargo test --all-targets`: 1314 library tests passed, 6 ignored,
  0 failed; 2 binary, 1 NanoVDB and 3 VDB tests passed. Interaction benchmark
  reported `status: pass`. Non-fatal incremental-cache lock warnings came from
  other processes holding build-cache locks.
- README and both manuals now describe the mauve pivot dot. No user-owned
  comps, `.nodabckp` backups, VDB files or Python caches were modified.

Portable test build:

- Staged `dist/Noda-Portable-0.22-2026-12-14-roto-pivot` and wrote
  `dist/Noda-Portable-0.22-2026-12-14-roto-pivot.zip` with the separate staging
  directory, leaving the user's open portable executable untouched.
- Package validation: 237 files, 238 ZIP entries, no directory entries or
  backslashes; all checksums verified in both the staging folder and an
  extracted copy. `python -m zipfile -t` reported no errors. `--selftest`
  passed in both locations, and the packaged README/manuals contain the mauve
  pivot instructions.
- Packaged `noda.exe` SHA256:
  `89f1eb157e30183a52c6713d6ec2d33fe338c76cc86039e32a9b38eb2c5b4e36`.
- GitHub was not touched. This build is for local user testing only; no commit,
  tag, release or asset upload was performed after the published Master.

## MultiMerge per-foreground mattes — 2026-12-14

Implementation:

- MultiMerge now stores `Background`, the final `Mask`, then ten `FGn` / `Maskn`
  pairs in slots `2 + 2n` and `3 + 2n`. `set_multimerge_inputs()` counts
  foreground pairs, and connecting an FG appends a whole FG/matte pair so BG,
  the final Mask and earlier wires never move.
- The render path applies `Maskn` to `FGn` before that FG merges over the
  running result. `Mask Channel` and `Invert Mask` are independent per FG.
  The final `Mask` remains the universal node mask and blends the finished
  stack towards BG; `effect_baseline_slot()` was corrected so MultiMerge does
  not use slot 1 as its own baseline.
- The inspector hides controls for absent pairs, and `+ FG` / `− FG` add or
  remove a pair. The graph draws FGs on the left, every matte (including the
  final one) on the right, and BG on top, with `M0`…`M9` captions.
- Node help text, README and both user manuals now describe the paired mattes.

Validation:

- `cargo check --all-targets`: passed; only non-fatal incremental-cache lock
  warnings from other processes holding build-cache locks.
- Focused `cargo test ... multimerge`: 10 passed, 0 failed.
- Full `cargo test --all-targets`: 1324 library tests passed, 6 ignored,
  0 failed; 2 binary, 1 NanoVDB and 3 VDB tests passed. Interaction benchmark
  reported `status: pass`.
- New render regressions prove `Mask0` and `Mask1` affect only their own FGs,
  that Mask Channel and Invert Mask are per FG, and that the final global Mask
  blends the finished stack over BG.
- No user-owned comps, `.nodabckp` backups, VDB data or Python caches were
  modified. GitHub was not touched.

Portable test build:

- Staged `dist/Noda-Portable-0.22-2026-12-14-multimerge-masks` from the previous
  local test package, refreshed the shipped PNG assets, rebuilt `noda.exe`
  from the final source tree and wrote
  `dist/Noda-Portable-0.22-2026-12-14-multimerge-masks.zip`. The separate
  staging directory left the user's open portable executable untouched.
- Package validation: 239 files, 240 ZIP entries, no directory entries or
  backslashes; all checksums verified in both the staging folder and an
  extracted copy. `python -m zipfile -t` reported no errors. `--selftest`
  passed in both locations, and the packaged README and both manuals contain
  the paired-matte instructions.
- Packaged `noda.exe` SHA256:
  `b899d80e132dd6e038ed489956f8f34c07544ee976779e6d2dde85b9e376c851`.
- ZIP SHA256:
  `86b86018a1d2bf57feba8e8a79a594bc99511224b038f52c55d14313b57825b4`.
- GitHub was not touched. This build is for local user testing only; no commit,
  tag, release or asset upload was performed after the published Master.

## MultiMerge port colours and numbered sockets — 2026-12-14

Implementation:

- Marc supplied `assets/MultiMerge.png`. The shelf now maps MultiMerge to its
  own artwork; Merge keeps `Merge.png`. The icon is embedded at build time, so
  a rebuilt executable is required for the shelf tile to change.
- MultiMerge input ports now reuse Merge's theme colours: numbered `FGn` ports
  are yellow (`theme::PORT_FOREGROUND`), numbered `Maskn` ports are blue
  (`theme::PORT_MASK`) and BG stays red (`theme::PORT_BACKGROUND`). These are
  MultiMerge-only rules and do not alter any other node.
- The redundant global `Mask` socket was removed. The default node is now
  `Background`, `FG0`, `Mask0`; `Mask0` is the first matte. `mask_slot()` is
  `usize::MAX` for MultiMerge, so it has no universal mask controls and a Roto
  dropped on the tile body targets the first free numbered matte instead.
- Captions show the real numbers (`FG0`, `FG1`, …, `M0`, `M1`, …). README and
  both manuals were updated accordingly.

Validation:

- `cargo check --all-targets`: passed with no source warnings.
- Focused `cargo test ... multimerge`: 10 passed, 0 failed.
- Full `cargo test --all-targets`: 1324 library tests passed, 6 ignored,
  0 failed; 2 binary, 1 NanoVDB and 3 VDB tests passed; interaction benchmark
  `status: pass`.
- New/updated regressions cover the exact port colours, numbered captions and
  sides, the absence of a universal mask socket, and the retained BG baseline
  for Strength.
- No user-owned comps, `.nodabckp` backups, VDB data or Python caches were
  modified. GitHub was not touched.

Portable test build:

- Staged `dist/Noda-Portable-0.22-2026-12-14-multimerge-port-rules` from the
  previously verified extracted package, refreshed the shipped PNG assets
  including the supplied `MultiMerge.png`, rebuilt `noda.exe`, and wrote
  `dist/Noda-Portable-0.22-2026-12-14-multimerge-port-rules.zip`. A separate
  staging directory kept the user's open portable executable untouched.
- Package validation: 240 files, 241 ZIP entries, no directory entries or
  backslashes; all checksums verified in both staging and extracted copies;
  `python -m zipfile -t` reported no errors; `--selftest` passed in both
  locations. The extracted `MultiMerge.png` hash matches the supplied source
  asset.
- Packaged `noda.exe` SHA256:
  `a3c68c5c8f22e3c481943d8facadba1cbae810b4aefdc26d054a06946956c783`.
- ZIP SHA256:
  `837c0caf58979ccccfa3891a741f2f2270d24b7d6ff2b1b7b4b05d97e0dd5a2e`.
- GitHub was not touched. This build is for local user testing only; no commit,
  tag, release or asset upload was performed after the published Master.

## 2026-12-14 — Linux and macOS build preparation

- `Cargo.toml`: `eframe` now enables `x11` and `wayland` alongside `glow` and
  `default_fonts`; with `default-features = false` those window backends were
  missing, so a Linux build could not open a window. The features are no-ops on
  Windows and macOS. `Cargo.lock` gained the packages Cargo resolves for those
  features and targets (x11/wayland/metal entries plus wgpu 22 pulled in by
  eframe's weak feature references); none of them compile on Windows.
- `src/main.rs`: the headless diagnostic modes (`--project-render`,
  `--ofx-node-render`, `--ofx-render`, `--selftest`) no longer write to a
  hardcoded `C:/Users/MU/...` path. `diagnostic_output()` uses `NODA_TEMP_DIR`
  when set, otherwise the platform temp directory. New binary test
  `diagnostic_output_keeps_the_stable_file_name_in_a_temp_dir`.
- Added `scripts/package_unix.py`:
  - `--platform linux` builds
    `Noda-Portable-<ver>-<label>-linux-<arch>.tar.gz` with `noda`,
    `INSTALL-LINUX.txt`, `share/applications/noda.desktop`, a hicolor icon,
    docs, reference comps, HDRI fixture, tool icons and `SHA256SUMS.txt`.
  - `--platform macos` builds `Noda.app` (`Info.plist`, `noda.icns` generated
    with `sips`/`iconutil`, optional `--adhoc-sign`) inside a `.zip`.
  - Archive modes are forced (`0o755` for `noda`) independently of the host
    filesystem and re-checked after writing.
- Added `.github/workflows/cross-platform.yml`: triggered by manual dispatch or
  `v*` tags. Jobs `linux` (ubuntu-24.04), `macos-arm64` (macos-15) and
  `macos-intel` (macos-15-intel, off by default on dispatch, on for tags). Each
  builds with `cargo build --release --locked --bin noda`, runs the release
  test suite when enabled, runs `--selftest`, packages with `package_unix.py`
  and uploads the archive as a workflow artifact. No release publishing and no
  upload to GitHub Releases.
- Added `docs/BUILD-CROSS-PLATFORM.md` (prerequisites, workflow inputs, minute
  costs, runtime notes, first-run checklist) and a README section pointing to
  it.

Validation (Windows host):

- `cargo check --all-targets`: passed.
- `cargo test --all-targets`: 1324 library tests passed, 6 ignored; binary
  tests 3 passed and 1 passed; NanoVDB 1 passed; VDB 3 passed; interaction
  benchmark `status: pass`.
- `cargo build --release --locked --bin noda`: passed; `--selftest` wrote to
  the platform temp directory.
- `package_unix.py` smoke-tested for both platforms with a stub binary and a
  prebuilt `.icns`: Linux tarball 124 files, `noda` mode 0755; macOS ZIP 124
  entries, `Noda.app/Contents/MacOS/noda` mode 0755 and a valid `Info.plist`.
  Temporary staging folders were removed afterwards.
- Workflow YAML parsed with PyYAML; jobs, triggers and step counts verified.
- Not yet run: actual Linux/macOS compilation, which will happen on GitHub
  Actions when dispatched. No commit, tag, push or release was performed.

## 2026-12-14 — All tool PNGs refreshed in local test build

- Rebuilt `noda.exe` in release mode after Marc updated the tool artwork, so
  every tile embedded through `include_bytes!` reflects the current
  `assets/*.png` set (53 of 105 PNGs differ from the previous MultiMerge
  port-rules build).
- Focused `cargo test --lib supplied_icons_are_mapped_and_decodable`: passed.
- Staged `dist/Noda-Portable-0.22-2026-12-14-tool-icons-all` from the verified
  extracted port-rules package, copied all 105 source PNGs into `assets/`,
  replaced `noda.exe` and rewrote `VERSION-Portable.md` for this test build.
- Validation: 240 packaged files / 241 ZIP entries; ZIP test OK; checksums OK
  in staged and extracted folders; `--selftest` OK in both; all 105 packaged
  PNG hashes match the source `assets/` files.
- Packaged `noda.exe` SHA256:
  `748ad436890fb335907d164ae006cd6f59d05d98dd297aececf8aa3aeb33ebd0`.
- ZIP SHA256:
  `42c8336a15afc90d2b28c09ac6d20020594f0ba85d542ab67b3edfb298b4904e`.
- GitHub was not touched. Local test build only; no commit, tag, push, release
  or asset upload was performed.

## 2026-12-14 — Roto paint brush branch (Option A)

- Created the local feature branch `roto-paint-brush` from `master`. The
  existing uncommitted, already validated work was carried onto the branch;
  nothing was pushed and no publish action was performed.
- Added Roto **Edge Snap** (`edge_snap`, 0–1, Paint group). While painting, the
  viewer searches a neighbourhood sized from the brush size for the strongest
  luminance gradient and blends the pointer towards that edge. 0 keeps
  freehand painting; a flat plate returns no candidate. New engine function
  `snap_paint_position()` with tests for a synthetic edge, a flat plate and
  out-of-radius edges; viewer test covers strength blending.
- Added Roto **Auto Tracker** (`track_auto`, Planar Track group). With Track
  Paint on, an explicit `Tracker Node` name still wins; with Auto Tracker on
  and no name, `roto_tracker_node()` picks the first `Tracking2D` or
  `PlanarTracker` in the graph. The Tracker Node text field is disabled while
  Auto Tracker is on. New engine regression covers explicit, auto and manual
  cases.
- Both knobs are added to `is_managed_param()` so the custom Roto inspector
  owns them; README and both manuals describe them.
- Validation: `cargo check --all-targets` passed after fixing a test-only
  `Option<&Node>` comparison; full `cargo test --all-targets` on the branch:
  1328 library tests passed, 6 ignored, 0 failed; binary tests 3 passed and 1
  passed; NanoVDB 1 passed; VDB 3 passed; interaction benchmark `status: pass`.
- Focused tests: `edge_snap` 3 passed; `roto_track_paint_picks_an_explicit_tracker_or_the_first_one` passed.
- Not yet done: no portable build, no commit on the branch, no merge into
  Master and no GitHub action. This is an isolated feature branch until the
  workflow is judged solid by the user.

## WizaM V1 — 2026-12-14

- Replaced the experimental Edge Snap / Auto Tracker brush direction with a
  dedicated clean-room matte tool. The public name was first set to WizMask and
  then changed at the user's request to **WizaM**. The Rust enum/module keep the
  internal `RotoBrush` identifiers, but `class_name()`, `display_name()`,
  shelf label, inspector, docs and script aliases use WizaM. `WizaM`, `Wiza M`,
  `WizMask`, `RotoBrush`, `MagicMask` and `Matte Brush` all resolve to the node.
- Added `NodeKind::WizaM` (internal `RotoBrush`) to the node registry: Key
  category, `Source` + standard `Mask` sockets, 15 knobs in Brush / Data /
  Segmentation / Matte / Temporal groups. Stroke data lives in the hidden
  `brush_strokes` text parameter with AutoKey support.
- Added `src/engine/roto_brush.rs`: deterministic stroke persistence, diagonal-
  covariance GMM colour models, GrabCut-style binary min-cut on a bounded 4-
  neighbour lattice, contrast-sensitive Potts pairwise term, colour-posterior
  softening, edge-aware guided filter, gamma control, and block-matched
  temporal propagation with soft-prior re-cutting. No AI model, download or
  runtime dependency is involved.
- Wired `Renderer::eval()` with a small bounded cache for reference-frame
  mattes; `effect_baseline_slot()` treats WizaM's second socket as non-visual,
  so Strength blends against Source.
- Added viewer painting: FG/BG toolbar, size, Clear frame, green/red stroke
  overlays, separate drag state from Roto paint, pan suppression and hidden
  cursor. Added `src/ui/roto_brush.rs` inspector with brush controls, stroke
  counts, clearing and `Source = current`.
- README and both user manuals document WizaM. The supplied `assets/Wizam.png`
  is now embedded and used by the WizaM shelf tile instead of `Roto.png`.
- Validation: `cargo check --all-targets` passed. Full `cargo test --all-targets`
  passed with 1335 library tests, 6 ignored, 0 failed; 3 binary, 1 NanoVDB and
  3 VDB tests passed; interaction benchmark `status: pass`. Focused WizaM tests
  covered stroke spacing/serialisation, graph-cut extraction, full-size render,
  propagation, managed parameters and per-frame clearing.
- Built a local portable Windows test ZIP from a separate staged package dir
  (`dist/Noda-Portable-0.22-2026-12-14-wizam`) so the user's open executable was
  not locked. Staged and extracted `--selftest` passed; ZIP integrity and
  SHA256SUMS passed in both folders. `noda.exe` SHA256:
  `113cd2115549efeadc5d7c834fbcc6672e8e29a2bd8088e0ca7e734dd41ec041`.
  ZIP SHA256:
  `76ee1a2cfa61baf65ec0c693dfbb2cfe2fa6815e5080f174667d75552bd0fb6c`.
- GitHub was not touched: no commit, push, tag, release or asset upload. The
  branch remains `roto-paint-brush`; merge into Master waits for user testing.

## Relight3D branch work (in progress)

- Added `NodeKind::Relight3D` in the 3D category with sockets `Input`, `Camera`,
  `Normal`, `Z`, `Position`, `Mask`; script aliases `Relight3D`, `Relight 3D`
  and `3DRelight`. The Camera socket accepts a `Camera3D` or a `Scene3D` with a
  camera socket, preserving `Transform3D` rigs and the Auto Camera / Camera Node
  fallback.
- Added `src/engine/relight3d.rs`: deterministic CPU relighting from world-space
  normals and positions, four point/directional lights, ambient, Lambert
  diffuse, Blinn-Phong specular driven by roughness, normal/position encoding
  modes, Z reconstruction when the Position pass is absent, Replace/Add output
  and coverage-aware masking through the universal Mask/Strength path.
- Added a starter `assets/Relight3D.png` copied from `Relight2D.png`; the shelf
  test now maps 89 supplied PNGs.
- README and both user manuals document the new node and its pass conventions.
- Validation: `cargo check --all-targets` passed. Focused tests passed for node
  metadata, world-signed diffuse, Z-only reconstruction, ambient fallback,
  Add mode and camera resolution from the wired Camera socket.
- Validation: `cargo test --all-targets` passed with 1341 library tests,
  6 ignored, 0 failed; 3 binary tests, 1 NanoVDB test and 3 VDB tests passed;
  interaction benchmark `status: pass`. `cargo build --release --locked --bin
  noda` and the release `--selftest` also passed.
- The revised user-supplied tool PNG set was embedded again. WizaM now uses
  the supplied `assets/Wizam.png` instead of the Roto tile; README now states
  89 mapped tool PNGs. Shelf tests check the WizaM/Roto artwork is distinct and
  every supplied PNG is mapped.
- Built a local portable Windows ZIP staged at
  `dist/Noda-Portable-0.22-2026-12-15-relight3d-wizam-icons` so the user's open
  executable was not locked. The package refreshes all 116 `assets/` files;
  source and packaged PNG hashes match exactly. ZIP integrity, staged and
  extracted `SHA256SUMS.txt`, and staged/extracted `--selftest` all passed.
  `noda.exe` SHA256:
  `65961be372f529d856620b778627e5618991107c0aca577435ff7b08711e4bee`. ZIP
  SHA256: `bdc870d87a9e2c7f566eee07140bf1a248c9a39a1fbef734d7a87fe2ca5223d4`.
- No GitHub action has been taken. The branch remains `roto-paint-brush`.

## Inspector node renaming

- The Parameters panel header now contains an editable node-name field for
  every node kind. Enter or focus loss commits, Escape cancels, and the draft
  is kept in per-node egui state so canvas renames or uniquified duplicates are
  picked up on the next frame.
- The field emits the existing `Action::RenameNode`; duplicate-name handling,
  Backdrop label sync and native/Python expression-reference rewriting remain
  in `rename_node_edit()` in `src/app.rs`, so inspector and canvas renames have
  identical behaviour.
- README and both user manuals document the new inspector field.
- Validation: `cargo check --all-targets` passed. Full `cargo test --all-targets`
  passed with 1342 library tests, 6 ignored, 0 failed; 3 binary tests, 1
  NanoVDB test and 3 VDB tests passed; interaction benchmark `status: pass`.
  The focused rename commit regression is included.

## AOV ContactSheet viewer geometry

- The AOV unfolding sheet renders at its authored grid size (three 640 px
  columns, one 640 px row per three tiles), but the viewer was still laying
  the texture out at the upstream File In's 1920x1080 size. The resulting
  vertical squash made every tile look like a thin strip with empty
  checkerboard above and below it.
- `upstream_file_in()` now stops at nodes that author their own output
  dimensions. `ContactSheet` and `Reformat` are size boundaries, so the viewer
  uses the rendered image dimensions for those branches. Ordinary grade/merge
  chains still inherit the source plate size, and camera background plates are
  still excluded.
- Added `authored_output_sizes_are_not_inherited_from_an_upstream_plate` to
  cover both boundaries through an intervening Grade node.
- Validation: focused regression passed; `cargo check --all-targets` passed;
  `cargo test --lib` passed with 1343 library tests, 6 ignored, 0 failed.
  `cargo build --release --locked --bin noda` and both staged/extracted
  `--selftest` runs passed. The local ZIP contains 247 hashed files, all
  verified in both the staging directory and the extraction directory.
- Built `dist/Noda-Portable-0.22-2026-12-15-contact-sheet-fix.zip` locally. It
  also includes the inspector rename change that was not in the previous ZIP.
  `noda.exe` SHA256:
  `a67a2130a5957a149cf388c585e393774cff23cc57947cb91811f4e4243f7c6c`. ZIP
  SHA256: `19d99518f404728d1e4cbb2bfccdd2948c103367a6ba04c31125f08d6648bad9`.
- No GitHub action has been taken. The branch remains `roto-paint-brush`.

## File In automatic still proxies

- Added `src/engine/file_proxy.rs`. A File In whose **Build / Use Proxies**
  toggle is on automatically writes 1/2, 1/4 and 1/8 display-encoded PNG
  proxies for stills whose long edge is at least 4096 px. The inspector's
  **Proxy** button forces generation for any still. Output defaults to a
  `NodaProxies` folder beside the media and can be redirected with **Proxy
  Folder**. Movies are streamed directly and never copied.
- The renderer reads the selected proxy only while the viewer is in an
  interaction preview (preview scale below 1.0). The proxy is resized to the
  normal decode-cap size so transform offsets and masks stay aligned. Full
  viewer refreshes, exports and headless renders always read the original
  file. Proxy generation runs on a background thread and reports completion
  through the status bar; small media writes no files.
- Added the 1/8 entry to the global Interaction proxy menu, plus regressions
  for proxy paths/divisors, generation thresholds, File In parameter defaults
  and proxy-vs-original render selection.
- Validation: `cargo check --all-targets` passed; `cargo test --lib` passed
  with 1348 library tests, 6 ignored, 0 failed; `cargo test --bins` passed
  3/3; `cargo build --release --locked --bin noda` and staged/extracted
  `--selftest` runs passed. ZIP integrity and 247 SHA-256 entries passed in
  both staging and extraction directories.
- Built `dist/Noda-Portable-0.22-2026-12-15-file-proxy.zip` locally. `noda.exe`
  SHA256: `e4946d4fc21eae014392edac1278bc9b2ce8f9ad0af351d743f94e0d4d9c8807`.
  ZIP SHA256:
  `9a12586272f990c8308c2db8d9f67c5d60b05e8fe000f2f044062ab4f4e5e2e3`.
- No GitHub action has been taken. The branch remains `roto-paint-brush`.

## EXR default RGBA channel selection

- An MHC asteroid EXR stores both top-level `R/G/B/A` beauty channels and
  auxiliary `Color.R/G/B` channels in the same unnamed EXR layer. The exr crate
  sorts channels alphabetically, so `Color.R/G/B` came first. Noda's leaf-name
  matcher accepted them as the default RGBA image while still using the
  top-level `A`, producing the green/yellow result with transparent background
  instead of Natron's orange beauty.
- `exr_io::rgba()` now prefers an exact `R`, `G`, `B` or `A` channel before
  falling back to layer-prefixed names such as `ViewLayer.Combined.R`. AOV
  channels remain available in the sidecar for Channels Manager.
- Added `default_rgba_prefers_top_level_beauty_over_an_alphabetically_first_color_aov`.
  The supplied MHC file now decodes to the top-level beauty values
  (for example `[0.888, 0.429, 0.133, 1.0]` at 1500,900).
- Validation: `cargo check --all-targets` passed; `cargo test --lib` passed
  with 1349 library tests, 6 ignored, 0 failed; `cargo test --bins` passed
  3/3; release build and staged/extracted `--selftest` runs passed. ZIP
  integrity and 247 SHA-256 entries passed in both directories.
- Built `dist/Noda-Portable-0.22-2026-12-15-exr-beauty.zip` locally. `noda.exe`
  SHA256: `eb663c7ea9b33cf5ff0e8246a6e2dc9b80cbfbcdf59fd4a019a335c28c`. ZIP
  SHA256: `63c4597fcacc6816bf2ea9f704c1985b61e865b9400ffeb4c64c8bf1c8a11201`.
- No GitHub action has been taken. The branch remains `roto-paint-brush`.

## Roto output format selector — 2026-12-15

- Roto previously rendered at the current request format, so an 8K Source-plate
  roto inside a 2K comp was resampled to 2K. The inspector now starts with a
  **Format** row offering **Project**, **Input** and **Custom**. **Project**
  preserves the old behaviour, **Input** uses the connected Source image
  dimensions, and **Custom** exposes **W** and **H** (1–16384).
- The renderer resolves `output_format` before rasterisation. Custom resizes
  the Source and Clone/Reveal offset frames to the authored size, planar
  tracker mapping is evaluated at that size, and `roto::render()` receives a
  `Format` carrying the chosen dimensions. Project and Input do not resample
  the Source. The three parameters are managed by the custom Roto inspector
  and hidden from the generic parameter grid.
- Added `roto_exposes_an_output_format_selector` and
  `roto_output_format_can_follow_the_source_or_use_custom_dimensions`.
- Validation: `cargo check --all-targets` passed before packaging; `cargo test
  --lib` passed with 1351 library tests, 6 ignored, 0 failed; `cargo test
  --bins` passed 3/3. The release build and staged/extracted `--selftest`
  runs passed. ZIP integrity and 247 SHA-256 entries passed in both the
  staging and extraction directories.
- README, `docs/user-manual-en.md` and `docs/manuel-utilisateur-fr.md` now
  document the first-row selector and its three modes.
- Built `dist/Noda-Portable-0.22-2026-12-15-roto-output-format.zip` locally.
  `noda.exe` SHA256:
  `eb5d5c3f9e43601eee7e1ffb2f4b3a83e758318cdc89dc099f8fff99aa447bd2`. ZIP
  SHA256: `3cb64920758c20046eda2b5b822d71469e6efaaafbc71a43ccc8615290f3ba60`.
- No GitHub action has been taken. The branch remains `roto-paint-brush`.

## ProRes input, portable FFmpeg and planar tracker rework — 2026-12-15

- ProRes 422 LT and HQ input was audited end to end. `video::probe()` parses the
  MOV metadata correctly and `video::frame()` decodes both codecs through the
  FFmpeg PNG pipe. A generated regression now writes LT and HQ clips, probes
  64×36 / 3 frames / 25 fps and decodes a non-black frame. The failure on the
  off-desk machine was the missing FFmpeg runtime, not the ProRes decoder.
- `output.rs` now searches beside the running executable, `ffmpeg/bin`,
  `tools/ffmpeg/bin` and the working directory after `PATH`, before the fixed
  Windows locations. `FFMPEG` / `FFPROBE` still win. Error text now tells the
  user exactly where to put the portable binaries. With the maintainer's
  approval, `scripts/package_portable.py` can bundle a supplied FFmpeg folder
  into `ffmpeg/bin` and write `FFMPEG-NOTICE.txt` plus the GPLv3 licence text.
- The planar tracker was split into image-space and motion-space maps.
  `Track Only` was appended as mode 3 and is now the default for new nodes, so
  old saved indices keep their meaning while a fresh tracker no longer warps
  the plate by accident. `tracker_output_map()` drives the viewer and image
  warp; the new `tracker_motion_map()` drives Roto Track Paint and always maps
  reference -> current. Stabilize therefore reverses the image but still moves
  painted shapes forward, and Track Only passes pixels through while keeping
  the homography. The 2D tracker got the same separation for Steady / Affine
  Steady / None.
- Added `planar_tracker_separates_track_motion_from_image_output`,
  `roto_track_paint_follows_a_track_only_planar_tracker`, the default-mode
  assertion, `probe_and_decode_generated_prores_422` and
  `portable_tool_dirs_include_the_executable_folder`.
- Validation: `cargo check --all-targets`, `cargo test --lib` with 1355 passed,
  6 ignored, 0 failed; `cargo test --bins` 3/3; release build; ZIP integrity;
  259 SHA-256 entries in staging and extraction; staged/extracted `--selftest`;
  both bundled `ffmpeg.exe` / `ffprobe.exe` version checks; and a headless
  ProRes 422 LT render from the extracted package with the system `PATH`
  stripped (`logs=None`).
- Built `dist/Noda-Portable-0.22-2026-12-15-prores-planar-tracker.zip` locally.
  `noda.exe` SHA256:
  `8c03d601a15e2c55ab5cd4478cc60149280188c00eec7485294752807932ed04`. ZIP
  SHA256: `ba484899c426f1cbbf94d01221f1ef6f12d3502cb5d4e2735edfb5529ceb1e83`.
  The bundled FFmpeg is GPLv3; notices are inside `ffmpeg/`.
- No GitHub action has been taken. The branch remains `roto-paint-brush`.

## GridWarp coverage, animation safety and Channel Manager audit — 2026-12-15

- Reproduced `Comps/GrdiWarpProb.noda` headlessly. The saved mesh is a clean
  7×4 identity grid; the apparent block is the upstream `Channels Manager1`,
  which assigns `B.Color.R/G/B` to RGB but `Zero` to Alpha. GridWarp preserved
  that zero alpha, so its output was fully transparent regardless of the mesh.
- `warp::grid_warp()` now carries a low-resolution coverage mask beside the
  inverse UV field. A destination pixel with no inverted mesh cell is outside
  the warped surface and becomes transparent even when the source is an opaque
  JPG, matching the Fusion reference. Coverage is bilinearly expanded, applied
  to premultiplied RGB and alpha, and blended with the untouched plate by
  `Mix`. `Mix = 0` remains exact pass-through.
- Evaluated GridWarp points are sanitised before inversion: non-finite or
  runaway coordinates (outside −2…3) fall back to the authored lattice point.
  This keeps a malformed Wiggle/Wave expression from collapsing the mesh.
- The viewer now hit-tests the evaluated overlay and applies grid drags as a
  delta from the displayed point to the authored point. Dragging while Wiggle
  or Wave is active no longer bakes the evaluated offset into the stored mesh,
  which was the remaining route to tick-by-tick point accumulation.
- Added `inset_grid_cuts_alpha_outside_the_mesh`,
  `grid_warp_mix_zero_keeps_the_original_plate`,
  `invalid_grid_point_falls_back_to_its_authored_lattice_position`,
  `grid_drag_subtracts_the_evaluated_wiggle_offset` and
  `channels_manager_alpha_feeds_grid_warp_mesh_coverage`. The last test covers
  both the working `Alpha = One` chain and the comp's `Alpha = Zero` failure.
- README and both user manuals now document mesh coverage transparency and the
  Channels Manager Alpha requirement.
- Validation: `cargo check --all-targets`, `cargo test --lib` with 1360 passed,
  6 ignored, 0 failed; `cargo test --bins` 3/3; release build; 259 SHA-256
  entries verified in both staging and extraction; extracted `--selftest`;
  bundled FFmpeg/ffprobe version checks; and packaged headless renders showing
  corner alpha 0 / centre alpha 255 with `Alpha = One` and centre alpha 0 with
  `Alpha = Zero`.
- Built `dist/Noda-Portable-0.22-2026-12-15-gridwarp-coverage.zip` locally.
  `noda.exe` SHA256:
  `1637123d3812b32f2e8d6086537e50dc1d608b3b344b162c8a60020918fcb8b0`. ZIP
  SHA256: `9a118439173c9d7b7185e1fe7146cc7cea933de64bce2744445cec6ea18adf64`.
- No GitHub action has been taken. The branch remains `roto-paint-brush`.

## File Out Timeline range, render overlay and native output size — 2026-12-15

- The File Out inspector's **Range** button no longer uses the project render
  range (B). It now reads the Timeline green in-point and red out-point through
  `timeline.selection(&project.format)`, clamps them to the composition and
  writes that inclusive frame span. The button emits
  `Action::RenderRange(Some(node.id))`, so it targets the File Out being edited
  rather than whichever output node happens to be first in the graph.
- **Render** and **Range** both run as background `RangeRender` jobs. The viewer
  now paints a `FILE OUT Rendering` card with `Writing frames` and a done/total
  counter, ahead of the Camera Solve and Contact Sheet cards, and requests
  repaints as frames arrive. A finished single-frame write reports the exact
  target path and image size in the status bar.
- File Out no longer calls `fit_to_format()`. Stills are written from the image
  that entered the node, and a movie writer is opened lazily from the first
  rendered frame's `img.w`/`img.h`. A 4K plate in an FHD project therefore
  exports 4K; `Reformat` remains available when a project-sized deliverable is
  intentionally wanted. `fit_to_format()` is kept as an explicit helper but is
  no longer part of File Out.
- Added regressions for Timeline-selected frame generation, the File Out action
  target, incoming still dimensions and first-frame movie dimensions. The movie
  test probes a generated 96×54 H.264 file and skips cleanly without FFmpeg.
- README and both user manuals now document the green/red Range behaviour, the
  viewer progress card and native output resolution.
- Validation: `cargo check --all-targets`; `cargo test --lib` with 1364 passed,
  6 ignored, 0 failed; `cargo test --bins` 3/3; release build; 259 SHA-256
  entries verified in staging and extraction; extracted `--selftest` with a
  stripped `PATH`; bundled FFmpeg and ffprobe version checks.
- Built `dist/Noda-Portable-0.22-2026-12-15-fileout-timeline.zip` locally.
  `noda.exe` SHA256:
  `6840fe3ba392b2ffde4b3e008be7fabc7da5756ac01458cda1cfbda11091038b`. ZIP
  SHA256: `68565c6d90883d5e427a2b6f68c6028b1e6b20c1ef870e5711b860f2bcf7858f`.
- No GitHub action has been taken. The branch remains `roto-paint-brush`.

## File Out format compliance — 2026-12-15

- User reported that File Out "only computes PNG, not the other formats". Two
  independent causes were found. The inspector Render button replaced every
  movie format with `OutputFormat::Png8` and a `.png` preview path; and
  `frame_path()` kept whatever extension was already in the File path, so the
  default `render/out.png` produced a PNG-looking filename even when EXR,
  TIFF, DPX or a movie was selected.
- `frame_path()` now treats the Format as authoritative. Still paths are
  renumbered and their extension is replaced with `format.extension()`;
  placeholder (`#` / `%04d`) paths follow the same rule. A padded frame number
  with no real extension is no longer mistaken for an extension by `PathBuf`,
  so `render/out.png` with EXR becomes `render/out.0007.exr`.
- `movie_preview_path()` now returns a frame-numbered file in the selected
  movie format: `Test.0018.mp4` for H.264, `Test.0018.mov` for ProRes. The
  inspector Render button opens `MovieWriter` with that format and the
  FileOut's own frame rate, so the single-frame render cannot overwrite the
  Range clip and still produces the chosen codec.
- The Render hover text and README/user manuals now describe the selected
  format as authoritative for both encoding and extension.
- Added `every_file_out_format_keeps_its_own_extension`,
  `frame_path_replaces_a_stale_extension_with_the_selected_format`, and
  `single_frame_movie_uses_the_selected_codec`; the last one generates a
  numbered H.264 single-frame file and probes the codec as `h264`.
- Validation: `cargo check --all-targets`; `cargo test --lib` with 1367 passed,
  6 ignored, 0 failed; `cargo test --bins` 3/3; release build; 259 SHA-256
  entries verified in staging and extraction; extracted `--selftest` with a
  stripped `PATH`.
- Built `dist/Noda-Portable-0.22-2026-12-15-fileout-formats.zip` locally.
  `noda.exe` SHA256:
  `f955a66c0a07bc7c5900f62d16d3e5916fd8a6e71281fdd21a099f36c5fc02df`. ZIP
  SHA256: `14d3b2edab6da13bd71154529e429cfc5c08db9ee3551560da81685a2aeab8e9`.
- No GitHub action has been taken. The branch remains `roto-paint-brush`.

## GridWarp coherent animation and true mesh coverage — 2026-12-15

- User reported that `Comps/TestGridWarp.noda` still exploded with the weakest
  Wiggle preset and that deformed grids stretched their borders instead of
  leaving transparency like the Fusion reference. The comp was inspected but
  not modified: it stores an identity 7×4 mesh with no expression, so the fault
  appeared when the preset was applied in the UI.
- Headless reproduction with temporary copies of the comp confirmed the 20 px
  preset stayed inside its amplitude ceiling. The real causes were structural:
  `wiggle()` gave every numeric leaf of a Points value an independent noise
  channel, so adjacent grid points jumped apart and could fold cells; and the
  GridWarp inverse solver accepted the closest cell even when the residual was
  large, assigning a clamped edge UV to pixels outside the mesh.
- Native and Python `wiggle()` now treat a Point mesh as a row-major surface.
  Neighbouring points sample the same noise stream at shifted times, falloff is
  preserved, and each axis stays inside the configured pixel amplitude.
  Vec2 and Colour parameters keep their previous per-component behaviour.
- `grid_warp()` now accepts a cell only when the inverse solve maps the
  destination back to the warped surface within a field-cell tolerance. Edge
  coverage is softened across that tolerance instead of being hard 0/1, so the
  outside of the mesh is transparent and the border is antialiased. Finite but
  runaway animated points are clamped to a fraction of their authored cell
  spacing, preventing a bad expression from folding neighbouring cells.
- Added regressions for neighbouring-point coherence, preserved falloff,
  outside-mesh transparency, and runaway-point containment. The rendering
  result was re-checked headlessly on the 20 px preset at frames 0, 1, 30 and
  100; the deformation is smooth and the outside boundary is transparent.
- README and both user manuals now document coherent Wiggle, residual-based
  coverage, and the per-cell point clamp. `scripts/package_portable.py` now
  keeps an already-staged reference comp when the copy in the working tree has
  been removed, instead of failing the local ZIP build.
- Validation: `cargo check --all-targets`; `cargo test --lib` with 1370 passed,
  0 failed, 6 ignored; `cargo test --bins` 3/3; release build; 259 SHA-256
  entries verified in staging and extraction; extracted `--selftest` with a
  stripped `PATH`; bundled FFmpeg and ffprobe version checks.
- Built `dist/Noda-Portable-0.22-2026-12-15-gridwarp-coherent.zip` locally.
  `noda.exe` SHA256:
  `a2c53b4ba7f834f2f26fe783ad76bcd09ffe6b6866add775355e08c573f54122`. ZIP
  SHA256: `68571712e8ded96a21832ff0d1ed8bf0ce40f04245de0fe664ade817c6fbcd6a`.
- No GitHub action has been taken. The branch remains `roto-paint-brush`.

## Robust 2D and planar tracking — 2026-12-15

- User reported that `Comps/ProbTracking.noda` did not hold targets: Tracking 2D
  slipped slowly and Planar Tracker jumped hundreds of pixels. The comp was
  inspected without modification. `Tracking2D1` had 73 keys in repeated 8-frame
  blocks; `PlanarTracker1` had a 220 px corner jump on frame 1, later 7000 px
  jumps, and `[2.0, 2.0]` written as a real corner at frame 19.
- Two structural causes were found. Search frames were not blurred with the
  same Gaussian as the stored templates, lowering every score when Pre-Blur was
  enabled. `fit_planar()` fitted a least-squares homography to every accepted
  grid feature, with no outlier rejection and no motion bound; additionally the
  pixel-space homography was applied to normalized corners, which sent bad
  fits straight to the clamp boundary.
- `PatternTracker` now blurs both search frames, verifies each winning peak by
  matching it backwards to the previous frame, retries the next distinct peaks
  when the first peak is unverified, and lets a verified peak near the velocity
  prediction resolve an otherwise equal-score tie. Unverified matches fall back
  to the existing Hold / Continue / Adapt / Extrapolate / Stop action.
- `fit_planar()` now works in pixel space, uses a RANSAC homography, rejects
  outliers, degrades to similarity/translation when the data is weaker, and
  checks every new corner against the previous quad with a bound derived from
  the search window. A fit that would produce a runaway or clamped corner holds
  the previous quad instead of keying a lost point.
- Validated on 25 downscaled frames extracted from the comp's actual
  `13990156_3840_2160_30fps.mp4` source: planar corners moved about 0.3–1.7 px
  per frame at 960×540 instead of jumping hundreds of pixels, and the 2D point
  followed a smooth ~8 px drift over 24 frames. The diagnostic harness was
  removed after the check; the comp was never edited.
- Added regressions for verified tie handling, backward rejection of a match
  absent from the previous frame, planar outlier rejection and holding the
  previous quad without confident matches.
- Validation: `cargo check --all-targets`; `cargo test --lib` with 1373 passed,
  0 failed, 6 ignored; `cargo test --bins` 3/3; release build; 259 SHA-256
  entries verified in staging and extraction; extracted `--selftest` with a
  stripped `PATH`; bundled FFmpeg and ffprobe version checks.
- Built `dist/Noda-Portable-0.22-2026-12-15-tracking-robust.zip` locally.
  `noda.exe` SHA256:
  `b393fff9e704d53ca559540f7a9b23d9226dfbc4bd4f330c249321ce2c519c6e`. ZIP
  SHA256: `40be4cd87c79200599546bdb8e3bc5e565ead9007aafc3a45637327d91345fa1`.
- No GitHub action has been taken. The branch remains `roto-paint-brush`.

## Retired HueCurves, larger ports, V-to-viewer routing and UI polish — 2026-12-16

- **HueCurves retired.** The redundant node was removed from `NodeKind::ALL`
  (catalog now 93 entries), the shelf icon map and the tool menus. The variant
  stays deserializable for old projects; `Project::load` rewrites it to
  `AdjustHSV` (hue unchanged, multiplicative saturation/gain converted to the
  additive offsets, old Mix mapped to universal Strength, keys remapped), and
  migrated nodes are renamed `AdjustHSV…` without colliding with existing
  nodes. `from_class("HueCurves")` resolves to `AdjustHSV`. `PROJECT_VERSION`
  was bumped to 26 so comps saved by the previous build (version 25) migrate
  on load.
- **Color Correct Mix removed.** The duplicate `mix` parameter was deleted from
  `ColorCorrect`; the renderer and GPU preview pass `1.0` and the universal
  **Strength** remains the only blend control.
- **Ports doubled.** Graph input, output, mask and group boundary dots now draw
  at `(8 × zoom)` clamped 5–10 px instead of 4 × zoom, with matching larger
  hit radii (output 20, normal input 18, mask 24).
- **`V` routing.** Plain `V` no longer creates a Viewer node; it wires the
  selected node to Viewer 1 (creating it when the slot is empty). A following
  digit `2`–`9` within 900 ms retargets the same selection to that numbered
  Viewer as `V2`…`V9`; the immediate Viewer 1 link is retracted first (a Viewer
  1 created only for that keypress is removed, an existing one gets its previous
  A input back) so `V2` leaves the node feeding only Viewer 2. Plain digits
  still activate the matching Viewer. The
  old viewer button on the left of node headers was removed, leaving
  double-click, the right-click **Send to Viewer** entry and the inspector
  toggle.
- **Tracker Info window.** The long explanatory blocks in `Tracking2D` and
  `PlanarTracker` are hidden behind an **Info** toggle that opens a closable
  floating window per node.
- **Viewer split layout.** `Viewport3D::set_layout()` now clears per-pane
  overrides when the layout changes; `ViewLayout::ALL` is shared by the 3D
  right-click menu, a new `Layout` menu in the Viewer pane header and the image
  Viewer's right-click menu. Multi-pane setups whose panes are all image
  Viewers can now return to 1 view.
- **Invert icon.** The supplied `assets/Invert.png` is embedded and refreshed
  in the staged package `assets/` folder.
- Added regressions for HueCurves migration (values, keys, rename), catalog
  retirement, ColorCorrect parameter removal and layout reset from multi-pane
  to single view. README, both user manuals and `docs/KEYBOARD-SHORTCUTS.md`
  were updated in the same change.
- Validation: `cargo check --all-targets`; `cargo test --lib` with 1373 passed,
  0 failed, 6 ignored; `cargo test --bins` 3/3; release build; 259 SHA-256
  entries verified in staging and extraction; extracted `--selftest` with a
  stripped `PATH`; bundled FFmpeg and ffprobe n7.1.1 version checks.
- Built `dist/Noda-Portable-0.22-2026-12-16-ui-shortcuts.zip` locally.
  `noda.exe` SHA256:
  `1af4c12123b0554904c6e2fc1ae90d3a7ee6adf29d1c316860f5f6f5525ffe0c`. ZIP
  SHA256: `90b94353ab7c7ba2942279207140a9aaee7bd98a21453ce5aec6aafa34bc46fb`.
- No GitHub action has been taken. The branch remains `roto-paint-brush`.

## Movable ColorLookup curve endpoints — 2026-12-16

- User asked for the Natron-style ColorLookup curve editor to let the right-hand
  point move left/right, not just up/down. The supplied reference
  `ColorLookUp.jpg` was inspected: Natron exposes both curve endpoints on the
  Source/Target sliders, so both ends should be movable.
- `Curve::from_points()` no longer pins the first point to source 0 and the
  last to source 1. It still clamps components to 0..1, sorts by source and
  deduplicates points closer than the shared `CURVE_POINT_GAP` (1e-3). Endpoint
  source positions now survive JSON round-trips.
- `Curve::point_x_bounds()` / `clamp_point_x()` give each point its allowed
  source range: first point 0…next-gap, last point prev+gap…1, interior points
  between neighbours. The inspector drag handler and the **Source** numeric
  field both use those limits, so endpoints can move horizontally without
  crossing a neighbour and all points stay ordered.
- Evaluation already clamps interpolation outside the point range, so moving an
  endpoint inwards clips the curve: a white point moved to source 0.85 holds
  its target for all higher inputs, and a black point moved to 0.15 holds its
  target below it. LUT sampling, Range min/max and channel curves are unchanged.
- Added engine regressions for endpoint round-trip, clipped evaluation outside
  a moved endpoint, and neighbour-safe endpoint clamping; renamed the UI point
  test to reflect that endpoints are no longer pinned. README and both user
  manuals document the behaviour.
- Validation: `cargo check --all-targets`; `cargo test --lib` with 1376 passed,
  0 failed, 6 ignored; `cargo test --bins` 3/3; release build; 260 SHA-256
  entries verified in staging and extraction; extracted `--selftest` with a
  stripped `PATH`; bundled FFmpeg and ffprobe n7.1.1 version checks.
- Built `dist/Noda-Portable-0.22-2026-12-16-colorlookup-endpoints.zip` locally.
  `noda.exe` SHA256:
  `8bafaffdfc35a136fc82a6f211a24adf063d16dec640126faef0120b6c75b417`. ZIP
  SHA256: `c9f621eb1048097fb2acef1dbd17aae1e940b021b76c31c5294aca4d70199493`.
- No GitHub action has been taken. The branch remains `roto-paint-brush`.

## RGB-only colour operators — 2026-12-16

- User listed Add, Brightness, ContrastLum, ContrastRGB, Gamma, Invert, Fade,
  Compress, Clamp, Adjust HSV, Color Correct, ColorSpace, Grade and Saturation
  and asked that they act on RGB only, never on the alpha channel.
- An audit of the CPU ops confirmed that most already preserve alpha through
  `straight()` / explicit `p[3]` carry-through. Two real faults were found:
  `ops::fade()` blended alpha towards the fade colour's alpha, and `ops::grade()`
  applied grade_channel, clamps and Mix to all four components including alpha.
- `fade()` now blends only premultiplied RGB towards `colour.rgb * colour.a`,
  preserving the incoming alpha exactly. `grade()` now grades and clamps only
  channels 0..3; alpha is carried unchanged through the Mix blend. The GPU
  preview shader's op 7 was corrected the same way (`vec4(mix(target, a.rgb,
  amount), a.a)`).
- Grade's inspector is now RGB-only too: the **All** slider averages and shifts
  R/G/B, the swatch popup lists only R/G/B, the swatch displays opaque alpha,
  and the numeric readout prints three channels. Fade's `amount` label changed
  from **Opacity** to **Amount**; its script key is unchanged.
- Added a renderer-level regression that builds all 14 listed nodes from a
  0.5-alpha source and asserts output alpha is unchanged, with non-identity
  Fade and Grade alpha controls to catch the two bugs. Grade UI tests were
  updated for RGB-only master/slider/swatch behaviour.
- README and both user manuals now state that these operators are RGB-only,
  describe Fade as an RGB blend rather than an opacity change, and describe
  Grade's controls as RGB-only.
- Validation: `cargo check --all-targets`; `cargo test --lib` with 1377 passed,
  0 failed, 6 ignored; `cargo test --bins` 3/3; release build; 260 SHA-256
  entries verified in staging and extraction; extracted `--selftest` with a
  stripped `PATH`; bundled FFmpeg and ffprobe n7.1.1 version checks.
- Built `dist/Noda-Portable-0.22-2026-12-16-rgb-only-colour.zip` locally.
  `noda.exe` SHA256:
  `7bf89a3e6b3b2d452e8ef808ea4dc9990b2cf827fe9ee55fd51af75f6a1db61d`. ZIP
  SHA256: `f2be94b3bc41165f620735e14c4e7aa128c943ae33a370deb70379e0c8755333`.
- No GitHub action has been taken. The branch remains `roto-paint-brush`.

## Grade picker swatch preview — 2026-12-16

- User reported that the Grade **Black Point** picker made the swatch go
  black, then clarified that the swatch itself was the problem.
- The picker path was correct: a viewer click emits `Action::ApplyPickedColor`
  with a straight, un-premultiplied linear pixel, and `apply_picked_color()`
  stores it in the target `Value::Color` after clamping to the parameter range.
  A focused regression now pins a sampled midtone into `black_point` and checks
  that `[0.2, 0.5, 0.9, 1.0]` survives exactly.
- The fault was in `ui::params::grade_swatch_color()`. Grade parameters are
  scene-linear but `egui::Color32` is display-referred; painting raw linear
  numbers directly made linear `0.2` render as about `51/255`, which reads as
  black. The swatch now applies `engine::linear_to_srgb()` before quantising,
  matching the default viewer transfer. HDR and negative values are clamped
  only for the preview; stored values and the R/G/B popup fields remain linear.
- Added `grade_swatch_encodes_linear_values_for_display` and
  `grade_swatch_for_a_sampled_midtone_is_not_black` in `src/ui/params.rs`.
  README and both user manuals now describe the sRGB swatch preview.
- Validation: `cargo check --all-targets`; `cargo test --lib` with 1378 passed,
  0 failed, 6 ignored; `cargo test --bins` 3/3; release build; 260 SHA-256
  entries verified in staging and extraction; extracted `--selftest` with a
  stripped `PATH`; bundled FFmpeg and ffprobe n7.1.1 version checks.
- Built `dist/Noda-Portable-0.22-2026-12-16-grade-picker-swatch.zip` locally.
  `noda.exe` SHA256:
  `618db226b92ad7c63473e5012e05426ef70d3889a64bf8d11a1ecc2e03b5e63d`. ZIP
  SHA256: `b7a1b5143b1acc047f207257c8fb8c235b2586d5b34ab8755080c00c3fb14650`.
- No GitHub action has been taken. The branch remains `roto-paint-brush`.

## Five UI and warp fixes — 2026-12-16

- User requested five changes together: WizaM in the Image category; smaller
  port dots at 1.5x the original size rather than the previous 2x; a GridWarp
  wiggle problem demonstrated with `Comps/TestGridWarp.noda` and
  `GridWarp.jpg`; an RGB-only colour swatch to the right of Roto shape
  parentage; and working Ctrl+C/Ctrl+V in the Node Graph.
- WizaM (`RotoBrush`) moved from `Category::Key` to `Category::Image`; its shelf
  artwork and script aliases are unchanged. The stale Key-category test was
  rewritten.
- Port dots now use `(6 * zoom).clamp(3.75, 7.5)`, i.e. 1.5x the original
  `(4 * zoom).clamp(2.5, 5.0)` dots. Output/input/mask hit radii became
  18/17/24 px so the grab areas match the smaller dots while the blue mask dot
  keeps its wider target.
- GridWarp: the supplied comp has two lattice points pushed roughly 0.22 of
  the frame height away from their authored rows, the signature of a baked
  runaway wiggle. `node::clamp_grid_warp_points()` now gives the renderer, the
  viewer overlay and project loading one shared 0.6-cell clamp. The overlay no
  longer shows a crossed grid while the plate renders cleanly, and saved meshes
  are clamped back to their authored neighbourhood on load. Legacy v18 repair
  still runs before the new clamp so runaway meshes are still reset to a flat
  grid. The user's comp and backups were not modified.
- Roto shape rows now expose a compact colour swatch beside the **Parent**
  menu. It edits the item's RGB tint only. `engine::roto::render()` no longer
  multiplies matte coverage by the stored colour alpha, and the two inspector
  colour editors preserve that alpha instead of exposing it.
- Node Graph copy/paste: clicking the canvas now surrenders focus from any
  inspector text field, so the global Ctrl+C/Ctrl+V shortcuts are no longer
  swallowed by a stale text edit. Copy/paste detection was factored into
  `copy_nodes_shortcut()` and `paste_nodes_shortcut()` with a regression for
  Ctrl, Cmd, Shift and Alt combinations.
- Added regressions for the category, port radius, shared GridWarp clamp and
  load repair, RGB-only Roto tint, and graph copy/paste shortcuts. README and
  both user manuals document the changes.
- Validation: `cargo check --all-targets`; `cargo test --lib` with 1384 passed,
  0 failed, 6 ignored; `cargo test --bins` 3/3; release build; 260 SHA-256
  entries verified in staging and extraction; extracted `--selftest` with a
  stripped `PATH`; bundled FFmpeg and ffprobe n7.1.1 version checks.
- Built `dist/Noda-Portable-0.22-2026-12-16-five-ui-fixes.zip` locally.
  `noda.exe` SHA256:
  `e09252d8057b348ee018ef3d832faf86f80fdf8dde0c8887c97374c4ae7559d6`. ZIP
  SHA256: `d2062a08ad2968baff45a05c40271ff1184add84cd9327fb9eff2a66faf80ef6`.
- No GitHub action has been taken. The branch remains `roto-paint-brush`.

## Degrain upgrade, Deform node, OFX interact and optional MCP — 2026-12-16

- User requested a Neat Video-inspired Degrain upgrade, full OFX custom UI as
  the direction to follow, the recommended optional/read-only MCP design, and
  a new `Deform` node gathering Heat Distortion, IDistort, Wobble and Wave in
  separate tabs. The user also asked to forget the GridWarp Wiggle/Wave presets
  while keeping the rest of GridWarp, and supplied `GridWarp2.png` as the visual
  target for Wobble.
- Degrain now estimates a noise profile from locally flat areas and adds
  `profile_gain`, `chroma_amount`, `flicker_amount` and `sharpen_amount`. The
  temporal stage compensates global brightness drift before neighbour
  averaging; the spatial stage uses per-channel profile thresholds and
  frequency-band protection, with `0` gain restoring legacy edge protection.
- New `Deform` node: Heat tab uses the noise warp; IDistort tab reads UV from
  its socket; Wobble tab uses deterministic octave noise matching the supplied
  Fusion-style reference; Wave tab supports Linear (Both/X/Y) and Circular
  waves. The node uses the supplied `assets/Deform.png` shelf artwork rather
  than borrowing GridWarp's icon. GridWarp's user-visible Wiggle/Wave presets
  were removed, while legacy point expressions and the shared grid clamp remain.
- Full-suite validation exposed a collision between the Wobble strength knob
  and Noda's universal `strength`. The Wobble knob is now `wobble_strength`,
  with a regression asserting unique Deform parameter keys.
- OFX push-button parameters are drawn in the inspector and dispatch
  Begin/InstanceChanged/End with `OfxPropName`. Unsupported suites return null
  instead of a fake all-OK suite. The host advertises
  `OfxParamHostPropSupportsCustomInteract`, provides a real
  `OfxInteractSuiteV1`, and calls custom interact Describe/Create/Destroy around
  short-lived interactive instances. Plugin-owned OpenGL drawing inside a Noda
  parameter widget remains a separate future step; plugin-owned windows opened
  by push buttons are supported.
- Optional `mcp` Cargo feature and `--mcp <project>` stdio mode expose only
  `noda.ping`, `noda.get_project`, `noda.list_nodes` and `noda.get_node`. No
  write, save, shell, network or expression-execution tools are present; normal
  builds compile the bridge out and print a clear message.
- Validation: `cargo check --all-targets`; `cargo test --lib` 1393 passed,
  0 failed, 6 ignored; `cargo test --bins` 3/3; `cargo test --lib --features
  mcp` 1396 passed, 0 failed, 6 ignored; release build. Extracted `--selftest`
  passed with a stripped environment; 266 ZIP entries and 265 SHA-256 entries
  verified; bundled ffmpeg/ffprobe report n7.1.1.
- Built `dist/Noda-Portable-0.22-2026-12-16-degrain-deform.zip` locally from an
  isolated `NODA_PACKAGE_DIR` staging tree. `noda.exe` SHA256:
  `8ccfdbd801ee886eb20badcdf5c833552f51be4170b4a3603aa3444fef71acea`. ZIP
  SHA256: `c07ac7781ffa287ca0b1f234705569402cb76cdc2f8b9e498656d385e510fb73`.
- README, both user manuals and this audit describe the new nodes, controls,
  OFX capability boundary and optional MCP bridge. No GitHub action has been
  taken. The branch remains `roto-paint-brush`.

## Current development batch — node graph and transform tools (2026-12-16)

- The Node Graph now opens the Add Tool menu with `Tab` at the pointer.
  Secondary click only opens a node/backdrop context menu; the shortcut sheet
  and both manuals describe the new binding. A focused text field keeps `Tab`
  as a focus key.
- `CornerPin` shows its four destination corners as a viewer gizmo without the
  planar tracker grid. Dragging a handle writes that corner's parameter with
  automatic keying, and the four inspector sliders use a fine units-per-pixel
  rate so the image handles remain the primary control.
- `Crop` arms a transient light-grey bounds guide on any rectangle parameter
  edit. The guide maps pixel limits into viewer space and expires once edits
  stop.
- `Retime` warp points can become Bezier with editable tangent handles. The
  renderer evaluates Bezier segments, preserving the existing stepwise speed
  behaviour.
- `Reformat` was reworked around a `Preset` menu (Custom, 480p, 576p, 720p,
  1440p, FHD, 2K, UHD, 4K, 8K) that fills typed Width/Height fields. `Type`
  moved to the end, `Scale X/Y` and the `Scale` mode were removed from the node
  and from `ops::reformat`, and Width/Height no longer draw sliders.
- `Under` and `Mix` were removed from the catalog, shelf, CPU/GPU dispatch and
  tests. `Merge` and `MultiMerge` remain the compositing tools.
- `Switch` is variadic with no upper bound. Its sockets are numbered from `0`,
  its `Input` parameter is a zero-based index with no slider, and the script
  `inputs` command accepts any count at or above the two-input minimum.
- Per the user's explicit development-stage instruction, no compatibility
  migrations were added for older comps: `PROJECT_VERSION` was not bumped, no
  legacy `Under`/`Mix` variants were retained, and old Reformat/Switch data is
  not treated as a compatibility contract.
- Validation: `cargo check --all-targets`; `cargo test --lib` 1409 passed,
  0 failed, 6 ignored; `cargo test --bins` 3/3;
  `cargo test --lib --features mcp` 1412 passed, 0 failed, 6 ignored; release
  build. The extracted `--selftest` passed with a stripped environment;
  266 ZIP entries and 265 SHA-256 entries verified with zero mismatches;
  bundled ffmpeg/ffprobe report n7.1.1.
- Built `dist/Noda-Portable-0.22-2026-12-16-node-ui-batch.zip` locally from an
  isolated `NODA_PACKAGE_DIR` staging tree. `noda.exe` SHA256:
  `c3bdf8392e415f809ce8ac642b80ad9aa89cf3dec2d5749198f4f282d665be9b`. ZIP
  SHA256:
  `f9407ef80ec95f84b22edb8962137874e9c6aed3c5ccdb63bd9ccecb74ee27fd`.
- README, both user manuals and the canonical shortcut sheet were updated.
  No GitHub action has been taken; the branch remains `roto-paint-brush`.

## Current development batch — Viewer RGB vs RGBA (2026-12-16)

- The Viewer channel selector now offers distinct **RGB** and **RGBA** modes.
  RGB is opaque and ignores the stored alpha; RGBA keeps the previous display
  behaviour. The default channel index remains RGBA, so reopened views and all
  internal proxy/output encoders are unchanged.
- R, G and B views continue to divide out premultiplied alpha before display,
  with regressions covering straight single-channel values and opaque output.
  The GPU display shader and CPU `Image::to_rgba8_display()` share the same
  `DISPLAY_CHANNEL_*` selectors and matching RGB/RGBA branches.
- The Viewer toolbar, Viewer header label and Viewers right-click menu all use
  the same channel list. Both user manuals describe the new distinction.
- Validation: four focused regressions passed; `cargo check --all-targets`;
  `cargo test --lib` 1413 passed, 0 failed, 6 ignored; `cargo test --bins` 3/3;
  `cargo test --lib --features mcp` 1416 passed, 0 failed, 6 ignored; release
  build. The extracted `--selftest` passed in a minimal environment with a
  writable temp directory.
- Built `dist/Noda-Portable-0.22-2026-12-16-viewer-channels.zip` locally from an
  isolated `NODA_PACKAGE_DIR` staging tree. ZIP entries: 266; SHA-256 entries:
  265; mismatches: 0; no backslashes or directory entries. Bundled
  ffmpeg/ffprobe report n7.1.1. `noda.exe` SHA256:
  `2539baa726be1d6a41c3344384a90e1333802b31294cb2944a2e306802a3135f`. ZIP
  SHA256: `8716d4714f960db53658e1a08ff4480e61155aec4ea78e248f1a96f36db7df2d`.
- No GitHub action has been taken; the branch remains `roto-paint-brush`.

## Current development batch — Tab tool menu focus fix (2026-12-16)

- `Tab` is now consumed before the top menu bar is drawn. When the pointer is
  over the Node Graph canvas, it opens the searchable Add Tool window even if a
  top menu button still owns keyboard focus; that focus is surrendered first.
  Menu-to-menu Tab navigation has been removed. In-graph text editors still
  keep Tab for their own editing behaviour.
- `GraphViewState` exposes `is_text_entry_active()` and the add-menu opener so
  the app-level shortcut can share the same state. The in-canvas fallback no
  longer suppresses the menu because of unrelated menu-bar focus.
- Validation: focused Tab regression passed; shortcut sheet verification
  passed; `cargo check --all-targets`; `cargo test --lib` 1414 passed,
  0 failed, 6 ignored; `cargo test --bins` 3/3; `cargo test --lib --features
  mcp` 1417 passed, 0 failed, 6 ignored; release build. Packaged `--selftest`
  passed in a minimal environment with a writable temp directory.
- Built `dist/Noda-Portable-0.22-2026-12-16-tab-tool-menu.zip` locally from an
  isolated `NODA_PACKAGE_DIR` staging tree. ZIP entries: 266; SHA-256 entries:
  265; mismatches: 0; no backslashes or directory entries. `noda.exe` SHA256:
  `ecb5493f48ab091c19ff3056cebe5b00d1fce98d1bc3853c7cf0137aee2d8f95`. ZIP
  SHA256: `8af75f98d8bc38e69abdfdbc7ec619ca84cd2ade153bb71cea14028161f504cd`.
- The canonical shortcut sheet now states that Tab is handled before the menu
  bar and no longer navigates between menus. No GitHub action has been taken;
  the branch remains `roto-paint-brush`.

## Current development batch — Natron-style alpha state (2026-12-16)

- User reported that a JPG routed through Channels Manager with `Alpha = Zero`
  lost its RGB, and chose the Natron-style model after comparing it with Fusion.
  Investigation confirmed Channels Manager never premultiplied RGB; the loss
  came from Noda treating every image as premultiplied in display conversion.
- `Image` now carries `AlphaState`: `Premultiplied` (default), `Straight` or
  `Opaque`. The CPU display path and GPU display shader use stored RGB for
  straight/opaque images and divide by alpha only for premultiplied images.
  Viewer RGB, RGBA and single-channel views all respect the stored state.
- Channels Manager replaces its old boolean output option with **Output Alpha
  State**. `Straight` keeps visible RGB when Alpha is `Zero`; `Opaque` forces
  alpha to one; `Premultiplied` retains the historical interpretation.
  Premult/Unpremult with `By = None` change only the state, not the pixels.
- State propagation: colour, blur, warp, transform and similar single-image
  operators inherit the primary input's state at the renderer boundary.
  Merge, MultiMerge, KeyMix, ZCompose, Lightwrap, keyers and explicit state
  nodes keep their own conventions. Merge/KeyMix/Mix convert straight inputs
  to premultiplied at their own boundary. Strength and universal Mask blending
  now bring the baseline into the result's state before mixing.
- File loaders now declare their state: straight or premultiplied according to
  the File In premultiply option, and opaque when there is no alpha. This
  applies to stills, EXR, DPX and movie frames.
- Added regressions for straight zero-alpha display, opaque display, state-only
  Premult/Unpremult conversions, Channels Manager output states, and state
  survival through a downstream Blur. `cargo check --all-targets` passed;
  `cargo test --lib` 1422 passed, 0 failed, 6 ignored; `cargo test --bins` 3/3;
  `cargo test --lib --features mcp` 1425 passed, 0 failed, 6 ignored; release
  build and shortcut-sheet verification passed.
- Built `dist/Noda-Portable-0.22-2026-12-16-alpha-state.zip` locally from an
  isolated `NODA_PACKAGE_DIR` staging tree. ZIP entries: 266; SHA-256 entries:
  265; mismatches: 0; no backslashes or directory entries. Extracted
  `--selftest` passed in a minimal environment with a writable temp directory;
  bundled ffmpeg/ffprobe report n7.1.1. `noda.exe` SHA256:
  `23e880e15589dc971ece31515fb324476a9c63cb7b0b1d262ba45ac46dc6fc81`. ZIP
  SHA256:
  `aaa999a6f620539ad37831521dcfc4c74a9eefc28071f8a738337c5448708aca`.
- README and both user manuals describe the new Output Alpha State workflow.
  No GitHub action has been taken; the branch remains `roto-paint-brush`.

## Current development batch — Roto swatch tint (2026-12-16)

- User reported that changing a Roto item's swatch left the shape white in the
  Viewer. The swatch did store the item's RGB tint, but the renderer forces
  white RGB while Roto **Components** is `Alpha`, which is the default. The
  tint therefore only worked after manually switching to `RGBA`.
- All three Roto colour swatches (item row, Active Item and paint item) now
  switch **Components** to `RGBA` when a colour is picked. The matte alpha is
  not touched; selecting `Alpha` again still gives a white matte. Tooltips and
  both user manuals state this behaviour.
- Added `picking_a_roto_tint_enables_rgba_output`. The existing
  `shape_colour_tints_rgb_without_scaling_the_matte` regression still verifies
  that the tint reaches RGB without scaling coverage.
- Validation: two focused tests passed; `cargo check --all-targets`;
  `cargo test --lib` 1423 passed, 0 failed, 6 ignored; `cargo test --bins` 3/3;
  `cargo test --lib --features mcp` 1426 passed, 0 failed, 6 ignored; release
  build and shortcut-sheet verification passed. Extracted `--selftest` passed
  in a minimal environment; bundled ffmpeg/ffprobe report n7.1.1.
- Built `dist/Noda-Portable-0.22-2026-12-16-roto-swatch-tint.zip` locally from
  an isolated `NODA_PACKAGE_DIR` staging tree. ZIP entries: 266; SHA-256
  entries: 265; mismatches: 0; no backslashes or directory entries. `noda.exe`
  SHA256:
  `243a120cb07e37c8092869e4af4d5867b751dfee52185e0b716cda47376f5bec`. ZIP
  SHA256:
  `0a418f94cd9fce14dc0b17da1be3169f4578fdc2decc8ed98e268dc084b54aac`.
- No GitHub action has been taken; the branch remains `roto-paint-brush`.

## Current development batch — Roto custom-format overlay (2026-12-16)

- User reported with `Comps/ProbRoto.noda` that a Roto set to Custom
  3840×2160 over a UHD plate in a 1920×1080 project drew its overlay as if it
  were FHD. The rendered matte was in the correct place; only the spline and
  gizmo overlay were half-size.
- `SlateApp::edit_space_map()` seeded its starting size from the project format.
  Roto can author coordinates in its own Project/Input/Custom format, so a
  Custom 3840×2160 node in a 1920×1080 project was mapped through an extra
  `resize(1920, 3840)` before the Viewer pass-through. The overlay and pointer
  edits were consequently scaled by 0.5 while the rasterized mask was not.
- Added `edit_space_source_size()`, used when seeding the edit map. Roto nodes
  with `Format = Custom` now start from their own Width/Height; other editable
  nodes keep the previous project-format seed. Added
  `edit_space_map_honours_custom_roto_format`, reproducing the
  Roto → FileIn Mask → Viewer wiring from the supplied comp.
- Both manuals now state that Viewer overlays and pointer edits use the Roto's
  authored format.
- Validation: two focused edit-map regressions passed;
  `cargo check --all-targets`; `cargo test --lib` 1424 passed, 0 failed,
  6 ignored; `cargo test --bins` 3/3; `cargo test --lib --features mcp` 1427
  passed, 0 failed, 6 ignored; release build and shortcut-sheet verification
  passed. Extracted `--selftest` passed in a minimal environment; bundled
  ffmpeg/ffprobe report n7.1.1.
- Built `dist/Noda-Portable-0.22-2026-12-16-roto-custom-format.zip` locally
  from an isolated `NODA_PACKAGE_DIR` staging tree. ZIP entries: 266; SHA-256
  entries: 265; mismatches: 0; no backslashes or directory entries. `noda.exe`
  SHA256:
  `75e4e80e194fe85faf8f89b33ddd7eb2f5b961fcc085ae33f282262cc9d767ac`. ZIP
  SHA256:
  `175bf9b7bcd4b9057383b91a1790862191c57b527b984f193b1520ef906df7fb`.
- No GitHub action has been taken; the branch remains `roto-paint-brush`.

## Current development batch — Roto mask source formats (2026-12-16)

- User reported with `Comps/ProbRoto2.noda` that Rectangle and Ellipse items
  did not line up over a UHD plate in an FHD project, then clarified the rule:
  sources may have formats different from the comp and masks must work with
  those sources.
- The renderer already rasterised a Roto connected to a Mask socket at the
  masked node's output format (`apply_mask()` passes a format built from the
  result image). The Viewer overlay/pointer edit map did not: for
  `output_format = Project` it still seeded from the 1920×1080 project format,
  then added a `resize(1920, 3840)` pass to the 3840×2160 Viewer plate. Every
  overlay point was therefore drawn at half size while the matte stayed full
  size.
- `SlateApp::edit_space_map()` now detects a Roto using `Project` format that
  feeds the Mask socket of a node on the path to the Viewer. In that case the
  map seeds from the displayed source format instead of the project format,
  matching the renderer's mask rasterisation space. Custom Roto output still
  seeds from its own Width/Height, and ordinary projected Roto nodes keep the
  project-format seed.
- Added `edit_space_map_uses_masked_node_format_for_project_roto`, reproducing
  the exact FHD-project/UHD-plate topology from the supplied comp. The focused
  Roto suite (77 tests) and all three edit-map regressions passed.
- Validation: `cargo check --all-targets`; `cargo test --lib` 1425 passed,
  0 failed, 6 ignored; `cargo test --bins` 3/3; `cargo test --lib --features
  mcp` 1428 passed, 0 failed, 6 ignored; release build and shortcut-sheet
  verification passed. Extracted `--selftest` passed in a minimal environment;
  bundled ffmpeg/ffprobe report n7.1.1.
- Built `dist/Noda-Portable-0.22-2026-12-16-roto-mask-source-format.zip`
  locally from an isolated `NODA_PACKAGE_DIR` staging tree. ZIP entries: 266;
  SHA-256 entries: 265; mismatches: 0; no backslashes or directory entries.
  `noda.exe` SHA256:
  `c1f4f83c7534d189ba80b4da296b0f81e0ffe4af279e859c5a09f478870eb018`. ZIP
  SHA256:
  `bbb7e38ccda9b8ad37d56c85c6a982cd0eefc43f971e1355bcb65f6f15895678`.
- README and both manuals now state that a Project-format Roto feeding a Mask
  socket follows the masked source format in the Viewer overlay and pointer
  edits.
- No GitHub action has been taken; the branch remains `roto-paint-brush`.

## Current development batch — Speck PIK key fix (2026-12-16)

- User reported with `Comps/Speck.noda` that Speck no longer worked as before.
  The comp uses `Screen Type = Pick`, a sampled green Screen Colour, and a
  clean plate that is almost identical to the source.
- Two defects were found. First, `speck_key()` treated its foreground key as
  a screen matte and built Combined Matte as `1 - key`, so the green screen
  became opaque and the subject was cut away. Second, the renderer passed the
  `C` clip to the keyer even in Pick mode, so the sampled colour had no effect
  on the key.
- Combined Matte now uses the foreground key directly, matching PIK's
  Combined Matte / Premultiplied / Composite semantics. Pick mode now builds
  a constant screen reference from Screen Colour and ignores `C`, as PIK does.
- The key itself now follows PIK's `1 - source_key / screen_key` ratio instead
  of a plain clean-minus-source difference. `Alpha Bias` is normalised to unit
  Rec. 709 luminance and divided into PFg and the screen reference before the
  key, so it no longer cancels when added equally to both inputs.
- Added `combined_matte_follows_the_foreground_key_not_its_inverse`,
  `speck_combined_matte_keeps_the_foreground_and_drops_the_screen` and
  `speck_pick_uses_the_screen_colour_not_the_c_clip`. The supplied comp was
  render-checked headlessly: the background's premultiplied alpha fell from
  255 to about 49 while the subject remained visible.
- Validation: 9 focused Speck tests passed; `cargo check --all-targets`;
  `cargo test --lib` 1428 passed, 0 failed, 6 ignored; `cargo test --bins`
  3/3; `cargo test --lib --features mcp` 1431 passed, 0 failed, 6 ignored;
  release build and shortcut-sheet verification passed. Extracted `--selftest`
  passed in a minimal environment; bundled ffmpeg/ffprobe report n7.1.1.
- Built `dist/Noda-Portable-0.22-2026-12-16-speck-pik-key.zip` locally from an
  isolated `NODA_PACKAGE_DIR` staging tree. ZIP entries: 266; SHA-256 entries:
  265; mismatches: 0; no backslashes or directory entries. `noda.exe` SHA256:
  `a7ba9a56693ae99b0e34faa256e63f182d4f12c4bd17337968768e0f2dbb8289`. ZIP
  SHA256:
  `79d4d45f77b4068b305880e805638c8600f20e3e1442246aa3233d441b131324`.
- README, both manuals and the clean-room keying spec now document Pick-mode
  reference handling and the foreground-key semantics.
- No GitHub action has been taken; the branch remains `roto-paint-brush`.

## Current development batch — ChromaKey matte and alpha state (2026-12-16)

- User reported with `Comps/ChromaKey.noda` that ChromaKey had the same class
  of problem as Speck. The comp feeds a linear EXR without alpha (loaded as
  `Opaque`) through Gamma 0.4545 into ChromaKey with Key Colour
  `[0.05, 0.45, 0.05]`, Tolerance 0.25, Softness 0.15 and Spill Suppress 0.5.
- Two defects were found. First, `ops::chroma_key()` cloned the input image
  and kept its alpha state. An Opaque plate therefore stayed Opaque after the
  keyer replaced alpha with a matte, so the Viewer and writers ignored the
  matte (alpha channel stayed full white and premultiplied RGB looked dark).
  `luma_key()` and `diff_key()` had the same missing state declaration.
- Second, the key measured full RGB Euclidean distance and divided it by
  sqrt(3). That shrank the tolerance radius and compared luminance as well as
  chroma, so shaded skin, trousers and neutral shirt pixels close to the key's
  green level were keyed out (shirt alpha about 0.31, face/pants alpha 0).
- ChromaKey now measures chromaticity distance: Rec. 709 luminance is removed
  from both the source and Key Colour before the distance, and the distance is
  not scaled down. Tolerance 0.25 / Softness 0.15 now key the green screen to
  alpha 0 while keeping the white shirt, dark face, trousers and walls opaque.
  Spill Suppress removes excess of the key's dominant channel (green for a
  green screen, blue for a blue screen).
- ChromaKey now reads straight colour regardless of input state and always
  writes a premultiplied foreground matte. LumaKey and DiffKey declare
  Premultiplied or Straight according to their Premultiply setting.
- Added `chroma_key_keeps_neutral_and_dark_subject_while_removing_screen` and
  `keyers_declare_their_output_alpha_state`. Render-checked the supplied comp
  headlessly at quarter scale: screen alpha 0, shirt alpha 255 and RGB matching
  the Gamma input, face/pants alpha 255.
- Validation: focused ChromaKey/keyer tests passed; `cargo check --all-targets`;
  `cargo test --lib` 1430 passed, 0 failed, 6 ignored; `cargo test --bins` 3/3;
  `cargo test --lib --features mcp` 1433 passed, 0 failed, 6 ignored (run with
  `CARGO_INCREMENTAL=0` after an interrupted build corrupted the incremental
  cache); release build and shortcut-sheet verification passed. Extracted
  `--selftest` passed in a minimal environment; bundled ffmpeg/ffprobe report
  n7.1.1.
- Built `dist/Noda-Portable-0.22-2026-12-16-chromakey-matte.zip` locally from an
  isolated `NODA_PACKAGE_DIR` staging tree. ZIP entries: 266; SHA-256 entries:
  265; mismatches: 0; no backslashes or directory entries. `noda.exe` SHA256:
  `870f88de32c85e117f1580890560f18295ccd9ab22c83a9b3e0c5db47562253c`. ZIP
  SHA256:
  `852b6ac1c56aa4d1d031c8be3ebe4d515017fa855dc23a7b20617d6cf37f6ff9`.
- README and both manuals now document chromaticity distance, the premultiplied
  foreground matte and generic dominant-channel spill suppression.
- No GitHub action has been taken; the branch remains `roto-paint-brush`.

## Current development batch — Node Graph Ctrl+click removal and Ctrl+C/V (2026-12-17)

- Node Graph: Ctrl/Cmd+click on a node now toggles it out of the multi-selection
  (and adds it back when clicked again). Shift+click keeps the same toggle, and
  removing the last node now emits `DeselectAll` instead of leaving the app
  selection stale. Ctrl+click on a noodle still inserts a Null; the button-down
  handler runs first and the click path only sees the release.
- Node Graph clipboard: `Ctrl+C` / `Ctrl+V` never fired because egui-winit
  rewrites those chords into `Event::Copy` / `Event::Paste` and returns before
  emitting `Event::Key`, so `key_pressed(Key::C/V)` was always false. The
  shortcut helpers now accept both the egui clipboard events and raw key events,
  with the same Ctrl/Cmd-only, no-Shift, no-Alt rules.
- egui-winit only emits `Event::Paste` when the system clipboard holds text and
  emits nothing for an empty clipboard. Copying nodes therefore writes a short
  `Noda: N node(s)` marker to the system clipboard while the node data stays in
  the internal clipboard, so Ctrl+V always reaches the graph. Graph contents are
  not exported.
- Added `graph_copy_paste_shortcuts_accept_egui_clipboard_events` and
  `toggle_node_selection_adds_and_removes_members`; the existing raw-key
  shortcut test remains.
- Docs updated: `docs/KEYBOARD-SHORTCUTS.md`, EN/FR manuals and README describe
  Ctrl+click node removal and the clipboard behaviour; `scripts/check_shortcuts.py`
  passes (28 core bindings, 5 sections, 2 replacement rows, 2 retired absent).
- Validation: focused tests passed; `cargo check --all-targets`; `cargo test --lib`
  1432 passed, 0 failed, 6 ignored; `cargo test --bins` 3/3; `cargo test --lib
  --features mcp` 1435 passed, 0 failed, 6 ignored; release build passed.
- Built `dist/Noda-Portable-0.22-2026-12-17-graph-selection-clipboard.zip`
  locally from an isolated `NODA_PACKAGE_DIR`. ZIP entries: 266; SHA-256 entries:
  265; mismatches: 0; no backslashes or directory entries; `PERFORMANCE-PLAN.md`
  is not in the package. `noda.exe` SHA256:
  `b1400ff132474ab658b237f49d2f8ed0f91f26d3d2e01a145363653924aa0e2d`. ZIP SHA256:
  `f7636603a3962a36fdd70b784dd612f2dae398d26cdf0dbde1fe2878d9cdc9f2`.
  Extracted `--selftest` passed in a minimal environment.
- No GitHub action has been taken; the branch remains `roto-paint-brush`.

## Current development batch — Backdrop title-bar selection (2026-12-17)

- User reported that an open Backdrop was picked over its whole surface,
  so dragging inside it moved the frame instead of marquee-selecting the nodes
  it holds. It must now be selectable only through its title bar while keeping
  the bottom-right resize handle.
- Added `hit_backdrop_title()` in `src/ui/graphview.rs` using
  `grouping::frame_header_rect()`. The drag-start and click paths now pick an
  open Backdrop only through that header; dragging the title bar still moves
  the frame and every node whose centre it contains. The resize corner is
  tested before the title bar, so resizing is unchanged.
- The marquee hit-test now skips open Backdrops (closed groups remain tiles
  picked as nodes), so a marquee drawn inside a frame selects only the nodes
  inside it and never the frame itself. Right-click context menus still use
  `hit_backdrop()` over the whole body.
- Added `backdrop_body_starts_a_marquee_while_the_title_bar_selects_and_drags`
  and extended `backdrop_content_and_resize_are_hit_testable` with title/body
  hit assertions.
- Docs updated: README, EN/FR manuals describe title-bar selection/move and
  the canvas body. `scripts/check_shortcuts.py` still passes.
- Validation: focused backdrop tests 9/9; `cargo check --all-targets`;
  `cargo test --lib` 1433 passed, 0 failed, 6 ignored; `cargo test --bins` 3/3;
  `cargo test --lib --features mcp` 1436 passed, 0 failed, 6 ignored; release
  build passed.
- Built `dist/Noda-Portable-0.22-2026-12-17-backdrop-title-selection.zip`
  locally from an isolated `NODA_PACKAGE_DIR`. ZIP entries: 266; SHA-256
  entries: 265; mismatches: 0; no backslashes or directory entries;
  `PERFORMANCE-PLAN.md` is not in the package. `noda.exe` SHA256:
  `20c3c689dd995732b8147f0d937e621075d9fc4018703e783b3582b9467b3a42`. ZIP SHA256:
  `2b01bb4f5d39c9fd773c7dcaa2d270daf7a543fbc728540669daf88193422877`.
  Extracted `--selftest` passed in a minimal environment.
- No GitHub action has been taken; the branch remains `roto-paint-brush`.

## Current development batch — Roto edit viewer size stability (2026-12-17)

- User reported that dragging a Roto point in `Comps/MHCRoto01.noda` made the
  Foreground image shrink (looked zoomed out) for a moment before returning to
  its normal size.
- Root cause: `Renderer::eval` FileIn cached capped interaction previews
  (decoded at the 2048 px limit, e.g. 2048x1152) under a size-tagged key, then
  returned them through `file_frame_for_preview()` on cache hits, which applied
  `preview_scale` (0.5) a second time -> 1024x576. The first preview miss
  returned the capped size untouched, so the Foreground and Background plates
  briefly disagreed in size while the Roto mask invalidated the graph, until
  the delayed full rebuild restored 3840x2160.
- Fix in `src/engine/mod.rs`: capped preview cache entries are now returned as
  stored; only full-resolution entries are resized by `preview_scale`. Updated
  the `file_frame_for_preview()` doc comment.
- Added `capped_preview_keeps_its_size_on_cache_hits_and_after_full_render` and
  `uncapped_preview_resizes_full_cache_entries_consistently`. Verified against
  `Comps/MHCRoto01.noda` with a throwaway integration check: repeated Roto
  invalidations keep the preview at 2048x1152 and the full render at 3840x2160.
- Validation: `cargo check --all-targets`; `cargo test --lib` 1435 passed,
  0 failed, 6 ignored; `cargo test --bins` 3/3; `cargo test --lib --features mcp`
  1438 passed, 0 failed, 6 ignored (run with `CARGO_INCREMENTAL=0` after a
  stale incremental linker failure); `scripts/check_shortcuts.py` passes
  (28 core bindings, 5 sections, 2 replacement rows, 2 retired absent);
  release build passed.
- Built `dist/Noda-Portable-0.22-2026-12-17-roto-preview-size.zip` locally from
  an isolated `NODA_PACKAGE_DIR`. ZIP entries: 266; SHA-256 entries: 265;
  mismatches: 0; no backslashes or directory entries; `PERFORMANCE-PLAN.md` is
  not in the package. `noda.exe` SHA256:
  `a0d5891e2d88d2c0f5c0d53f684b11a5e9191bbb1925cc5b3a1eba039c650d8c`. ZIP SHA256:
  `9095c989fcd03c47ac00ecf1e292f19d8e2ec2804283170d38231640d5222b2a`.
  Extracted `--selftest` passed in a minimal environment.
- No GitHub action has been taken; the branch remains `roto-paint-brush`.

## Current development batch — Neutral noodle colour (2026-12-17)

- User saw a noodle turn red between two nodes and asked whether it meant an
  error. Investigation: `draw_noodle()` used `port_color(n, slot)`, and
  `theme::PORT_BACKGROUND` is red (`rgb(216,86,86)`), so every wire entering a
  `Background`/`B` socket was red. It was only socket coding, never an error
  state; selection could temporarily mask it with the blue accent colour,
  which made it look intermittent. The user prefers a single neutral grey.
- Added `noodle_color()` in `src/ui/graphview.rs`: established noodles are
  always `theme::PORT` grey. The socket colour coding stays on the port dots,
  where it identifies FG/BG/Mask/data without alarming red wires. Selection
  and snap feedback for *live* drag noodles (blue/green) are unchanged; they
  are transient editing states, not connections.
- Added `noodles_are_one_neutral_grey_for_every_socket`; kept
  `multimerge_uses_merge_port_colours_and_numbered_pairs` for the port dots.
- Docs: EN/FR manuals now state that noodles are always grey and that socket
  colours apply only to port dots.
- Validation: `cargo check --all-targets`; `cargo test --lib` 1437 passed,
  0 failed, 6 ignored; `cargo test --bins` 3/3; `cargo test --lib --features mcp`
  1440 passed, 0 failed, 6 ignored; `scripts/check_shortcuts.py` passes;
  release build passed.
- Built `dist/Noda-Portable-0.22-2026-12-17-neutral-noodles.zip` locally from
  an isolated `NODA_PACKAGE_DIR`. ZIP entries: 266; SHA-256 entries: 265;
  mismatches: 0; no backslashes or directory entries; `PERFORMANCE-PLAN.md`
  is not in the package. `noda.exe` SHA256:
  `2be84a342f97f97519779e8d6c0bb673b9d48f1b265bc780d51eea5376ddaf39`. ZIP SHA256:
  `bafdd4346028eeb4f60ab09733b3d06a18161de1388cdad5d694db3300b4cb07`.
  Extracted `--selftest` passed in a minimal environment.
- No GitHub action has been taken; the branch remains `roto-paint-brush`.

## Current development batch — Independent source per Viewer pane (2026-12-17)

- User asked whether the 1/2/4 Viewer layout could give each pane its own
  node choice, independently of the A/B wipe, while still being able to return
  to one view. Confirmed the A/B compare already has `A:`/`B:` dropdowns, but
  the 1/2/4 panes all mirrored the single editing Viewer.
- Added `PaneView` state in `src/app.rs` (source, image, texture, framing) for
  panes 1-3. Pane 0 stays the editing Viewer with its overlays, pixel probing
  and export path; extra panes are read-only pictures with their own source,
  zoom, pan and Fit. Each secondary pane header has a `Source` combo listing
  every graph node plus `Follow Viewer`. Sources persist when the layout
  returns to 1 pane, so splitting again restores the previous choices.
- `rebuild()` now renders each distinct pane source through the same renderer
  cache (`Arc::ptr_eq` avoids re-encoding unchanged textures). Extended
  `render_signatures()` with extra sources so an edit outside the main Viewer
  branch invalidates the pane's upstream chain. Added `viewer::show_pane()`
  in `src/ui/viewer.rs` for read-only fit/zoom/pan drawing that shares the
  editing Viewer's display settings and frame. The `Layout: 1` menu entry is
  unchanged and returns to the single editing Viewer.
- Added `extra_pane_sources_keep_their_upstream_cache_valid`. EN/FR manuals
  document the per-pane `Source` menu and the return to one view.
- Validation: `cargo check --all-targets`; `cargo test --lib` 1437 passed,
  0 failed, 6 ignored; `cargo test --bins` 3/3; `cargo test --lib --features mcp`
  1440 passed, 0 failed, 6 ignored; `scripts/check_shortcuts.py` passes;
  release build passed.
- Built `dist/Noda-Portable-0.22-2026-12-17-pane-sources.zip` locally from an
  isolated `NODA_PACKAGE_DIR`. ZIP entries: 266; SHA-256 entries: 265;
  mismatches: 0; no backslashes or directory entries; `PERFORMANCE-PLAN.md`
  is not in the package. `noda.exe` SHA256:
  `882ee21f8e5ded2866610b8c019c77825a9c4d8093216c4ff94d1c229b218546`. ZIP SHA256:
  `b44aec7b8bf26ea6b4c69dd24b572740ee612102765ba293a086c67530d69b39`. Extracted `--selftest` passed in a minimal environment.
- No GitHub action has been taken; the branch remains `roto-paint-brush`.

## Current development batch — Shared colour picker with presets (2026-12-17)

- User supplied a reference screenshot of a Nuke-style colour selector (hue
  wheel + saturation/value triangle, RGBA rows, RGB/HSV/Hex tabs, Hex field,
  `Add`/`Clear` and a grid of saved colours) and asked for that picker on every
  swatch, including each Grade swatch, with a saved preset palette.
- Added `src/ui/color_picker.rs`: one swatch button and popup used by every
  `Value::Color`. The popup has a hand-painted hue ring and HSV triangle,
  RGB/HSV/Hex tabs, numeric fields + sliders for R/G/B/A, a Hex field, and a
  20-slot preset grid (`Add`, `Clear`, click empty slot to save, click filled
  slot to apply, right-click to remove). Popup/tab/hex state is keyed by node
  and parameter id, so swatches never share state.
- Grade now uses the same picker with `linear_swatch = true` and its linear
  parameter range, so HDR entries such as -2 or 4 remain available in RGB;
  the wheel and Hex field operate in display 0–1. The old Grade-only popup was
  removed; `grade_swatch_color()` remains for the preview regression tests.
- Added `Preferences::color_presets`, saved in `preferences.json`, capped at
  20 and sanitised by `normalise()`. `params::show()` now takes `&mut
  Preferences` and saves once after a palette edit.
- Added tests for HSV/RGB round trips, hex parsing, triangle/wheel pointer
  mapping, preset normalisation and preference round-trip. EN/FR manuals
  describe the shared picker.
- Validation: `cargo check --all-targets`; `cargo test --lib` 1442 passed,
  0 failed, 6 ignored; `cargo test --bins` 3/3; `cargo test --lib --features mcp`
  1445 passed, 0 failed, 6 ignored; `scripts/check_shortcuts.py` passes;
  release build passed.
- Built `dist/Noda-Portable-0.22-2026-12-17-colour-presets.zip` locally from an
  isolated `NODA_PACKAGE_DIR`. ZIP entries: 266; SHA-256 entries: 265;
  mismatches: 0; no backslashes or directory entries; `PERFORMANCE-PLAN.md`
  is not in the package. `noda.exe` SHA256:
  `f9eefab81b9d20eb36582f1e5675b5e47aeacf5e79537212f06728205a56288e`. ZIP SHA256:
  `14c26b03f8f9877ee6fde8645627b4f00ebd43591df019ec0213addfbffcfb94`.
  Extracted `--selftest` passed in a minimal environment.
- No GitHub action has been taken; the branch remains `roto-paint-brush`.

## Current development batch — Compact swatch popup (2026-12-17)

- User reported that clicking a swatch opened a 430 px-wide popup that spilled
  out of the narrow inspector and had no obvious way to close it.
- `src/ui/color_picker.rs` now stacks the wheel above the tabs/fields and uses
  a 196–220 px popup width. The preset grid is 5 columns x 4 rows instead of
  10 x 2, so all 20 swatches fit the narrow panel. A `×` button closes the
  popup, and `Escape` closes it explicitly (the old popup only reacted to an
  outside click).
- EN/FR manuals mention `Esc` / `×` for closing the picker.
- Validation: `cargo check --all-targets`; `cargo test --lib` 1442 passed,
  0 failed, 6 ignored; `cargo test --bins` 3/3; `cargo test --lib --features mcp`
  1445 passed, 0 failed, 6 ignored; `scripts/check_shortcuts.py` passes;
  release build passed.
- Built `dist/Noda-Portable-0.22-2026-12-17-compact-colour-popup.zip` locally
  from an isolated `NODA_PACKAGE_DIR`. ZIP entries: 266; SHA-256 entries: 265;
  mismatches: 0; no backslashes or directory entries; `PERFORMANCE-PLAN.md`
  is not in the package. `noda.exe` SHA256:
  `b72405c6a1489dd9a0b2998dfdf0592f5243ccf7d187eb7d010f466e307244a7`. ZIP SHA256:
  `0b3779421dbf874f1d318ae358c5f0aea55a72dc6a7dd335de0280253a849a21`.
  Extracted `--selftest` passed in a minimal environment.
- No GitHub action has been taken; the branch remains `roto-paint-brush`.

## Current development batch — Branched 4K comp interaction (2026-12-17)

- User reported `C:\Users\MU\Desktop\MHC\MHC\Comp05.noda` was too slow to work
  on. The comp is 3840x2160 at frame 98 with 55 nodes (10 Merge, 7 FileIn,
  3 Roto) and no `NodaProxies` folders beside any source media.
- Measured with a cold renderer at preview scale: viewer 2.88 s at 0.25 and
  3.80 s at 0.5. Warm self timings showed Merge3 3.34 s, Merge2 1.79 s,
  Merge10 482 ms and Blur 131 ms at 0.5. Three causes:
  1. the 256 MB node cache evicted live 37 MB intermediates and re-rendered
     upstream branches on every edit;
  2. universal masks were re-rendered under a second format key even when the
     same pixels were already cached at the result size;
  3. FileIn nodes had `proxy=True` but no proxy files, so full EXR/DPX decodes
     ran on every interaction.
- `src/engine/mod.rs`: node cache is now 1 GiB and source cache 512 MiB;
  `cached_image_for_size()` reuses a cached frame of the same node/frame whose
  dimensions match the requested mask size; `apply_mask()` uses direct pixel
  indexing when baselines align and converts the baseline alpha state once.
- `src/app.rs`: opening a project now queues background proxy builds for
  FileIn nodes with Use Proxies enabled and Proxy Scale other than Full at the
  current frame. Original media is untouched; proxies are PNGs in `NodaProxies`
  next to each source.
- Generated the missing proxies for Comp05's seven stills locally. After the
  fixes: viewer 0.90 s at 0.25 and 1.18 s at 0.5; Merge2 63 ms, Merge3 51 ms,
  Merge10 21 ms. Cockpit FileIn decodes fell from ~87 ms to ~10-13 ms. Full
  renders still read originals by design (7.71 s at scale 1.0).
- EN/FR manuals updated for the cache budgets and proxy rebuild-on-open.
- Validation: `cargo check --all-targets`; `cargo test --lib` 1444 passed,
  0 failed, 6 ignored; `cargo test --bins` 3/3;
  `CARGO_INCREMENTAL=0 cargo test --lib --features mcp` 1447 passed, 0 failed,
  6 ignored; `scripts/check_shortcuts.py` passes; release build passed.
- Built `dist/Noda-Portable-0.22-2026-12-17-branch-cache.zip` locally from an
  isolated `NODA_PACKAGE_DIR`. ZIP entries: 266; SHA-256 entries: 265;
  mismatches: 0; no backslashes or directory entries; `PERFORMANCE-PLAN.md`
  is not in the package. `noda.exe` SHA256:
  `4765eb5ea746b8133f6f4e5a302c5676c44412603e38e20faf4ba479da701687`. ZIP SHA256:
  `784092a6ff822aa09b6f3edc89f1dfa73f14adee0a3d37b17624c649f5453acb`.
  Extracted `--selftest` passed in a minimal environment.
- No GitHub action has been taken; the branch remains `roto-paint-brush`.

## Current development batch — Static Reformat/Merge checkpoints (2026-12-17)

- User reported `C:\Users\MU\Desktop\MHC\MHC\Comp06.noda` was still too slow
  and asked that everything before `Reformat3` stop being re-evaluated on each
  frame, with the same idea after `Merge` where changes may arrive faster.
- Comp06 is 3840x2160 at frame 98 with 50 nodes. `Reformat3` (id 82) has 27
  upstream nodes; `Merge12` and `Merge10` have 42 and 45 upstream nodes. All
  its FileIn nodes are static stills with proxies enabled.
- Measured at preview scale 0.25 (960x540) with a warm renderer: before this
  change every scrubbed frame cost ~0.88-0.93 s. After the change the first
  frame costs ~0.88 s and the next frames cost 1-2 ms because the static
  prefix is served from a snapshot.
- `src/engine/mod.rs`: `Renderer` now keeps a bounded, LRU-trimmed snapshot
  cache in addition to the frame-addressed cache. A `Reformat` or `Merge`
  whose complete prefix is time-independent stores its final pixels once and
  reuses them on later frames. The snapshot signature covers every upstream
  node's kind, params, inputs and bypass flag plus the format and preview
  scale; any edit, colour-config change, format change or preview change drops
  the snapshots. Movie/sequence/pattern FileIn, keyed or expressed params,
  Roto lifetime/track/time-offset nodes and temporal/3D node kinds are
  deliberately excluded, so animated branches keep per-frame evaluation.
- Snapshot budget is half the render cache budget (512 MiB with the current
  1 GiB render cache). Main and snapshot caches share `Arc<Image>` pixels, so
  a checkpoint hit does not duplicate the image buffer.
- Added engine tests for: static prefix reuse across frames without rebuilding
  the upstream node, keyed colour disabling checkpoints, and upstream edits
  dropping the snapshot. EN/FR manuals describe the checkpoint behaviour.
- Validation: `cargo check --all-targets`; `cargo test --lib` 1447 passed,
  0 failed, 6 ignored; `cargo test --bins` 3/3;
  `CARGO_INCREMENTAL=0 cargo test --lib --features mcp` 1450 passed, 0 failed,
  6 ignored; `scripts/check_shortcuts.py` passes; release build passed;
  extracted `--selftest` passed in a minimal environment.
- Built `dist/Noda-Portable-0.22-2026-12-17-static-checkpoints.zip` locally
  from an isolated `NODA_PACKAGE_DIR`. ZIP entries: 266; SHA-256 entries: 265;
  mismatches: 0; no backslashes or directory entries; `PERFORMANCE-PLAN.md`
  is not in the package. `noda.exe` SHA256:
  `433d37a20e5890333e4dbae8a0d166b9ba5df27d72898afd748bf4cc52893689`. ZIP SHA256:
  `6cd91807f87f0f20df8cf80749e0e49e47d35e98158445c48aef488349644767`.
- No GitHub action has been taken; the branch remains `roto-paint-brush`.

## Current development batch — Speck despill correction (2026-12-17)

- User asked whether `C:\Users\MU\Documents\Strata\Workspace\shaker\Comps\SpecKeyer.noda`
  was wired incorrectly or whether Speck itself had a problem. The comp was
  inspected read-only: `Fg` is the green-screen movie `MEDU_SOURCE_SEQ03PL080.mov`,
  `C` is its held empty clean plate at frame 72, `Screen Type` is `C-Green`,
  and the Viewer uses the Speck result over the reformatted background. The
  wiring is normal and the foreground matte is correct.
- Diagnostic renders at frames 0 and 72 showed the keyed subject turning
  pink/magenta (`[193,165,191]` for a neutral foreground sample) before the
  fix. The cause was in `src/engine/keying.rs`: Speck added the despill bias
  as a constant offset to the red/blue channels even when the matte was
  opaque. PIK instead subtracts `(1 - alphaKey) × screen colour / despill
  bias`, leaving opaque foreground unchanged.
- Fixed Speck despill to use the PIK formula. Alpha Bias remains a grey
  reference divided into PFg and the clean plate; Despill Bias is now divided
  by the alpha-bias luminance and applied only proportionally to remaining
  screen spill. Added engine tests for opaque foreground colour preservation
  and for a pure screen pixel being reduced to black. EN/FR manuals updated.
- Validation: `cargo check --all-targets`; `cargo test --lib` 1449 passed,
  0 failed, 6 ignored; `cargo test --bins` 3/3;
  `CARGO_INCREMENTAL=0 cargo test --lib --features mcp` 1452 passed, 0 failed,
  6 ignored; `scripts/check_shortcuts.py` passes; release build passed;
  extracted `--selftest` passed in a minimal environment.
- Built `dist/Noda-Portable-0.22-2026-12-17-speck-despill.zip` locally
  from an isolated `NODA_PACKAGE_DIR`. ZIP entries: 266; SHA-256 entries: 265;
  mismatches: 0; no backslashes or directory entries; `PERFORMANCE-PLAN.md`
  is not in the package. `noda.exe` SHA256:
  `0fad9bc24c643a1308135a3d2a6df87ddfc268bac4ecfea2775dd35a2e9333d1`. ZIP SHA256:
  `dd3c91c746da4160f59583803d1f6b11ffd95004992db19c6dcf2b0f906298be`.
- No GitHub action has been taken; the branch remains `roto-paint-brush`.

## Current development batch — Speck replace semantics (2026-12-17)

- User confirmed Speck should be IBK-like and reported that the latest build
  produced only flat white/grey silhouettes in `Comps/SpecKeyer.noda`: the
  alpha could be extracted, but the despilled foreground colour was gone.
- Diagnosis: `Screen Replace` and `Inside Replace` were `Soft Color` with a
  grey 0.5 swatch, but the implementation blended them over every pixel using
  the whole matte. PIK/IBK apply a replace colour only where the matte was
  raised by Clip Black/White or by the inside mask. The result washed opaque
  subjects to grey instead of preserving their colour.
- `src/engine/keying.rs`: replaced the whole-matte lerps with raise-aware
  replacement. Screen replacement now uses only the Clip Black/White raise,
  and inside replacement only the raise from the inside mask. Clip lowering
  re-premultiplies RGB by the same ratio. Inside/outside masks now use PIK
  coverage semantics: an unconnected inside mask is absent, an unconnected
  outside mask is fully open, the inside mask fills key holes and the outside
  mask removes areas last. No Key now uses source alpha as the key.
- Added tests for soft replace not washing an opaque foreground and for the
  inside mask filling a hole without tinting the rest. README, EN/FR manuals
  and the clean-room keying specification now state that Speck is an
  IBK-style clean-plate keyer implemented with PIK controls and conventions.
- Headless render of `SpecKeyer.noda` at frame 72 now shows the two subjects
  in natural, despilled colour over the background instead of grey
  silhouettes.
- Validation: `cargo check --all-targets`; `cargo test --lib` 1451 passed,
  0 failed, 6 ignored; `cargo test --bins` 3/3;
  `CARGO_INCREMENTAL=0 cargo test --lib --features mcp` 1454 passed, 0 failed,
  6 ignored; `scripts/check_shortcuts.py` passes; release build passed;
  extracted `--selftest` passed in a minimal environment.
- Built `dist/Noda-Portable-0.22-2026-12-17-speck-replace.zip` locally
  from an isolated `NODA_PACKAGE_DIR`. ZIP entries: 266; SHA-256 entries: 265;
  mismatches: 0; no backslashes or directory entries; `PERFORMANCE-PLAN.md`
  is not in the package. `noda.exe` SHA256:
  `eeabcee6ac9d9581fdc90d53b6ec00593bb176797ca0358b9e10c43542673c9e`. ZIP SHA256:
  `6ad61893f2be6faa73ccc4e482d8b2579337cfd0831d59507d6eeffc27f34fc2`.
- No GitHub action has been taken; the branch remains `roto-paint-brush`.

## Current development batch — Universal node Info UI (2026-12-17)

- User requested that every node expose an **Info** button when there is
  explanatory text about a tool or workflow, and that such explanations open
  in a floating window rather than being printed directly in Parameters.
- `src/ui/params.rs`: added `node_info_button()` to `param_header_actions()`,
  `node_info_window()` and `node_info_text()`. The window is stable per node
  id, non-collapsible, resizable, and closes through its own X or **Close**
  button. The text starts with `NodeKind::describe()` and appends detailed
  workflow notes plus shared expression, mask and output notes.
- Moved former in-panel explanations into the Info text: Camera Tracker
  Auto Tracks/Auto Separation, fSpy, survey requirements and export gating;
  Grade All slider; VDB units and Fit to Volume; GridWarp viewer mesh; Switch
  keyed Input; Scene3D sockets; Cryptomatte setup and object syntax; FileOut
  frame rate; chained mask combine modes; Roto layer/edit/Source guidance;
  Retime curve editing. `src/ui/roto.rs` and `src/ui/retime.rs` now retain only
  short state labels in Parameters.
- Fixed the mismatched delimiter introduced while removing the earlier inline
  help blocks; the whole inspector body remains inside the vertical
  `ScrollArea`.
- Added `info_window_absorbs_in_panel_explanations` to verify the moved hints
  are present in `node_info_text()` for representative node kinds.
- EN/FR manuals now describe the Info button and floating help window.
- Validation: `cargo check --all-targets`; `cargo test --lib` 1452 passed,
  0 failed, 6 ignored; `cargo test --bins` 3/3;
  `CARGO_INCREMENTAL=0 cargo test --lib --features mcp` 1455 passed, 0 failed,
  6 ignored; `scripts/check_shortcuts.py` passes; release build passed;
  extracted portable `--selftest` passed with system Python removed from PATH.
- Built `dist/Noda-Portable-0.22-2026-12-17-node-info-ui.zip` locally from an
  isolated `NODA_PACKAGE_DIR`. ZIP entries: 266; SHA-256 entries: 265;
  mismatches: 0; no backslashes or directory entries; `PERFORMANCE-PLAN.md`
  is not in the package. `noda.exe` SHA256:
  `c6194d3744580937f5c3fd20ed7bf39647f7285292d43e54fbb1d2363264b744`. ZIP SHA256:
  `dac44a17e1da56f2bd7981c2f23f3b1c9185f69d15065f2288b03ca2125d86f2`.
- No GitHub action has been taken; the branch remains `roto-paint-brush`.

## Public release batch — Noda 0.1 (2026-12-17)

- Added the requested **3D Model Uniform Scale** control to the Scale drawer
  and the 3D viewport toolbar, alongside the existing `uniform_scale`
  parameter and square pivot handle. Updated Info text, EN/FR manuals, README,
  public notes and the Model3D parameter test.
- Prepared the first public GitHub release:
  - version set to `0.1.0` in `Cargo.toml` and MCP server info;
  - retired product names, old project-extension aliases, old icon assets,
    backup files and legacy sample comps removed from the shipped package and
    public tree;
  - internal Python helper names renamed to `_noda_*`; expression compile
    filename changed to `<noda>`; UI ids and font catalog id renamed;
    project dialogs and startup accept `.noda` only;
  - `assets/filmlook-warm.cube`, `custools/WarmTint.custools`, README, NOTICE,
    manuals and clean-room docs cleaned;
  - corrupt project fixtures renamed from `.shk` to `.noda` and their embedded
    project name updated.
- Packaging:
  - `scripts/package_portable.py` now bundles FFmpeg from
    `NODA_FFMPEG_DIR`, copies `Examples/PythonExpression.noda`, ships
    `OCIO Reference.noda`, and fails if legacy filenames or text are present
    in the package.
  - `scripts/package_unix.py` drops the legacy `.slt` macOS document type,
    filters retired icon PNGs, ships the OCIO reference comp and example, and
    allows an empty label so tagged CI builds emit
    `Noda-Portable-0.1-<platform>-<arch>` asset names.
  - `.github/workflows/cross-platform.yml` uses empty labels on `v*` tags.
  - `scripts/create_github_release.py` accepts repeated `--asset` arguments
    and an explicit `--publish` flag; it stays draft-first and never changes
    repository visibility.
- Source validation after cleanup: `cargo check --all-targets`; `cargo test
  --lib` 1452 passed, 0 failed, 6 ignored; `cargo test --bins` 3 passed;
  `CARGO_INCREMENTAL=0 cargo test --lib --features mcp` 1455 passed, 0 failed,
  6 ignored; shortcut check passed; release build passed.
- Built the clean Windows portable package from a fresh staging directory
  using the release binary built in the publication worktree:
  `dist/Noda-Portable-0.1-windows-x64.zip`.
  ZIP entries: 188; `SHA256SUMS.txt` entries: 187; mismatches: 0; no
  backslashes or directory entries; legacy scan: 0 hits.
  `noda.exe` SHA256:
  `4e43e71f51c967658825222bb699beb9d6cd9039e06f953a78c2e995126e380b`.
  ZIP SHA256:
  `ce5d4a6961148c22cc76eef55ec47ef968610337be57359a98f1d4d2647ba988`.
  Extracted `--selftest` and the embedded-Python example render passed with an
  isolated PATH.
- Publication worktree `C://Users//MU//Documents//Strata//Workspace//noda-master-publish`
  synced with the clean source, curated 39 reference files (37 `.noda` comps, sprite and cube), example,
  docs, scripts, fixtures and assets. Publication-worktree release build and
  `--selftest` passed.
- GitHub publication and the resulting cross-platform fixes are recorded in
  the next subsection.

### GitHub publication and cross-platform fixes (2026-12-17)

- After explicit confirmation: deleted the old `v2026.12.13` release and remote
  tag and the `v0.22` draft release; made `MarcUrlus/Noda` public; pushed
  `master` and tag `v0.1`.
- The first tag build exposed three cross-platform problems, all fixed:
  - `src/engine/fonts.rs`: Linux `cfg(unix)` font directory code moved the
    `OsString` `HOME` twice; now converts it once to `PathBuf`.
  - `src/app.rs`: the recent-menu test assumed a Windows drive root on every
    platform; the root assertion is now platform-specific.
  - `src/engine/scene/particle_gpu.rs` / `particle_system.rs`: GPU drivers
    could round the rate/fps division a hair differently and give birth one
    frame early; both backends now use the same multiply-then-divide birth
    formula with a tiny rounding bias.
- Linux-only failures in the test suite, also fixed:
  - `src/engine/renderer_rt/aov.rs`: the AOV resolve used a six-layer
    2D-array storage texture, which software Vulkan (llvmpipe) read back as
    zeros. Each AOV now owns a plain `Rgba32Float` 2D texture and the resolve
    runs as two three-output compute passes, staying within the common
    four-storage-texture limit without array storage textures.
  - `src/engine/tracking3d.rs`: `estimate_focal_length` fitted the lens from
    poses solved with the wrong seed lens, which absorbed the error into depth
    and made the estimate platform-dependent. It now scores candidate focal
    lengths by re-solving the survey poses and minimizing survey reprojection
    error (coarse log scan plus golden-section refinement), with bounded frame
    sampling.
- Final commits: `fec7bc9` (public release candidate), `51139ad` (Unix build
  and cross-platform tests), `bed1a7c` (AOV resolve and surveyed focal
  estimation). Tag `v0.1` points to `bed1a7c`.
- GitHub Actions run `50169832617` for tag `v0.1` succeeded on all three
  jobs: Linux x86_64, macOS Apple Silicon and macOS Intel. Each job built,
  ran the test suite (1452 passed, 0 failed, 6 ignored on Linux and macOS),
  passed `--selftest` and uploaded its package artifact.
- Final release assets (all validated, checksummed and scanned with 0 legacy
  hits):
  - `Noda-Portable-0.1-windows-x64.zip` — 188 entries, 187 checksums, 0
    mismatches; SHA-256
    `dd9e099b8d31f736b710ef715984408cd4973c995c3573be15488ef2cf5f60f4`.
    `noda.exe` SHA-256
    `25315a21fbeef9592e6a40ee7fdc1b8188b093cf354e40ae191950c617dbf8b3`.
  - `Noda-Portable-0.1-linux-x86_64.tar.gz` — 130 files, 129 checksums, 0
    mismatches; SHA-256
    `771309107e1caa31ab363535332d41f61f2ac7e3997e1206c82541ef307887e7`.
  - `Noda-Portable-0.1-macos-arm64.zip` — 130 files, 129 checksums, 0
    mismatches; SHA-256
    `cfb78744e9ca32e09a2be742d4966b8de8a19dae4e602db6b9d90e5c9dac6182`.
  - `Noda-Portable-0.1-macos-x86_64.zip` — 130 files, 129 checksums, 0
    mismatches; SHA-256
    `9a1d1a892afffb903de750d586686ce264828d7aafc6238b244dc9aee3e59de9`.
- Draft release `487109052` was created first, its four asset names, sizes,
  SHA-256 digests and release body were verified against the local files and
  `PUBLIC_RELEASE_NOTES.md`, and it was then published at
  `2026-12-17T22:22:18Z`: <https://github.com/MarcUrlus/Noda/releases/tag/v0.1>.
  The repository is public, the only release present is `v0.1`, and tag `v0.1`
  points to `bed1a7c`.


## Public release batch — Noda 0.11 (2026-12-18)

- Added a first-launch **Welcome to Noda** floating window. It closes on the
  first UI click and offers a persisted opt-in checkbox that checks GitHub for
  a newer public release and downloads the matching portable archive to the
  user's Downloads folder. The updater (`src/update.rs`) uses the GitHub
  releases API, numeric tag comparison and platform asset suffixes; it never
  replaces the running executable. The HTTPS feed was verified from the
  embedded checker.
- Added a **Quit Noda** floating confirmation for both File > Quit and the
  native window close button, with **Save** (write then quit), **Abort** (quit
  without saving) and **Cancel** (keep working). `save_internal` now reports
  whether a real write happened, so cancelling the Save As dialog leaves Noda
  open.
- Bumped the crate, MCP server info, manuals, README, packaging docs and
  release notes to 0.11. Documented the startup and quit windows in both user
  manuals.
- Final source commit: `e000ad7` “Noda 0.11: welcome window, update check and
  quit confirmation”, pushed to `origin/master`; tag `v0.11` points to
  `e000ad7`.
- GitHub Actions run `50239648821` for tag `v0.11` succeeded on Linux x86_64,
  macOS Apple Silicon and macOS Intel. Q1 gate runs `50239644219` (master)
  and `50239648791` (tag) also succeeded. Each cross-platform job ran 1455
  library tests, 3 binary tests, 1 + 3 integration tests and `--selftest`
  with 0 failures; 7 tests remain intentionally ignored.
- Windows portable ZIP: 188 entries, 187 checksums, 0 mismatches, 0
  backslashes, 0 directory entries and 0 legacy-name hits. `noda.exe
  --selftest` and the embedded-Python example render passed from the extracted
  package with an isolated `PATH`.
- Final release assets (all names, sizes and SHA-256 digests verified against
  the local files before publication):
  - `Noda-Portable-0.11-windows-x64.zip` — SHA-256
    `f3197510c50ab20434b6743feaa138813828f5e89da28cb69f399aa448820c53`.
    `noda.exe` SHA-256
    `89cae35c17877a892aaab858220f49ddf7b4fea1301755c44acbb4bef05f8fea`.
  - `Noda-Portable-0.11-linux-x86_64.tar.gz` — 130 files, 129 checksums, 0
    mismatches, 0 legacy hits; SHA-256
    `414f768e63bb30cf3623285fefaa6e5093354bce728cf8b6f1edb48bc150cd90`.
  - `Noda-Portable-0.11-macos-arm64.zip` — 130 files, 129 checksums, 0
    mismatches, 0 legacy hits; SHA-256
    `071cb14af019c2d8c0828d50aaa5608397907dc805c686b4cd16731703a7bcef`.
  - `Noda-Portable-0.11-macos-x86_64.zip` — 130 files, 129 checksums, 0
    mismatches, 0 legacy hits; SHA-256
    `33d181ce48ca724a4dbceadca593b660971e144b4e3982fef77ef0fe68425dfa`.
- Draft release `487496467` was created first with all four assets. GitHub
  initially returned an `untagged-...` placeholder tag for the draft; after
  verifying names, sizes, digests and body, the release was published at
  `2026-12-18T06:49:19Z` and the tag was pinned with a PATCH to `v0.11`.
  `scripts/create_github_release.py` was fixed to pin that tag immediately on
  future draft creations.
- Final state: <https://github.com/MarcUrlus/Noda/releases/tag/v0.11> is
  published; `v0.1` remains as the previous public release. The repository is
  public on `master`.


## Public release batch — Noda 0.12 (2026-12-18)

- Implemented live MCP control in the normal build. `src/mcp.rs` now provides
  a loopback Streamable HTTP/JSON-RPC server, a stdio-to-HTTP attach bridge,
  scoped read/edit/files/render tools, bearer-token authentication, a bounded
  audit log and a UI command queue. The original read-only `noda --mcp <file>`
  snapshot bridge is preserved.
- Wired MCP into `SlateApp`: preferences fields and UI, server start/stop,
  per-frame command polling, UI-thread execution, undo integration, dirty
  flags, viewer rebuilds and a floating permission window for destructive
  calls. Added `noda --mcp-attach [port]` in `src/main.rs`.
- Added regressions for tool scopes, initialization, read-only rejection,
  parameter type conversion, finite numeric arguments, loopback token
  rejection and the HTTP-to-UI queue. Fixed two stale tests that assumed
  Grade `multiply` was scalar and that `v0.12` was newer than the crate.
- Bumped the crate, MCP `serverInfo`, update-checker fixture, README, both user
  manuals, cross-platform build notes and public release notes to 0.12.
- Local validation: `cargo check --all-targets` passed; `cargo test
  --all-targets` passed with 1464 library tests, 3 binary tests, 4 integration
  tests and 7 ignored; the publish worktree release build and release test
  suite passed; `noda.exe --selftest` and the embedded Python example render
  passed from the extracted Windows package with an isolated `PATH`.
- Source commit `a7f28d9` “Noda 0.12: live MCP control with scoped tools” was
  pushed to `origin/master`; tag `v0.12` points to `a7f28d9`.
- Windows portable ZIP: 188 entries, 187 checksums, 0 mismatches, 0
  backslashes, 0 directory entries and 0 legacy-name hits. SHA-256
  `caade99be206a3464cda94d54c76e9580aa5bcb76cec28740aa134a3f65cac2b`.
  `noda.exe` SHA-256
  `b6a0c704da0c7602e637c8b1d5147fc3aa3e5d04d11afd35cd069708c680f5dd`.
- Cross-platform builds run `50266027813` and the Q1 gate run `50266028074`
  completed `success`. The three Unix archives were taken from that CI run and
  verified from its log:
  `b9ce46b0d72a8a7075cda03bba55dc27e33e0b69fe82fd67be2ed0b5caafa98a`
  (`Noda-Portable-0.12-linux-x86_64.tar.gz`, 19300487 bytes),
  `ada529bd0844bd06d97f9f0da83926971bf1b90c0dd8d3fb1138ae67d3d9760d`
  (`Noda-Portable-0.12-macos-arm64.zip`, 15901781 bytes) and
  `843b0af9aed6e754ca788718c4d989a55c6fbf282d598d99a89358df146efc49`
  (`Noda-Portable-0.12-macos-x86_64.zip`, 16599837 bytes). Each archive was
  checked for `SHA256SUMS.txt` before upload.
- GitHub release draft was created with the Windows asset; the three Unix
  assets were uploaded by workflow run `50271192090`. The draft body was
  replaced with the final release notes and the release was published as
  https://github.com/MarcUrlus/Noda/releases/tag/v0.12 . All four attached
  assets and their SHA-256 digests were re-read from the published release and
  matched the recorded values.

## Patch release batch — Noda 0.12.1 (2026-12-20)

- Fixed the Welcome to Noda window. Clicks inside the window no longer dismiss
  it; clicks outside or the new **Continue** button do. The update checkbox is
  persisted until explicitly unchecked, starts the check immediately, shows a
  checking line and closes the greeting when the result arrives. Regression
  test `welcome_window_ignores_clicks_inside_itself` added.
- Added **Uniform Scale** to 3D Card, matching 3D Model. The Size drawer and the
  3D viewport toolbar link Width, Height and the new Scale Z depth axis.
  Inspector edits, keyframes and gizmo scale drags write all three. Tests added
  for parameter defaults, inspector propagation, compiled depth scale and gizmo
  drag.
- Corrected the Scale/Size drawer header grid: the drawer title, Link X/Y,
  Lock Scale and Uniform Scale now share one horizontal row, so Uniform Scale
  sits directly beside Lock Scale in both 3D Model and 3D Card instead of
  wrapping to another row. Card3D parameter order now places `uniform_scale`
  immediately after `lock_scale`. Added
  `uniform_scale_sits_next_to_lock_scale_in_3d_nodes`.
- Fixed Uniform Scale propagation: the deferred write-back previously captured
  a value from every scale row, so the last unedited axis overwrote the edit and
  the value snapped back. It now captures only the row whose value actually
  changed, via `uniform_scale_edit_value`. Added
  `uniform_scale_only_captures_the_row_that_changed`.
- Slowed 3D scale slider travel. Model3D and Card3D scale axes now use
  `0.001` units per pixel (`0.0001` with Shift) instead of `0.004`, and Card3D
  Width/Height now use the precision slider rather than the full authored
  0.001..10000 range. Other 3D nodes keep the previous `0.004` rate; numeric
  fields still accept typed values outside the slider window. Extended
  `precision_rates_are_slow_for_3d_transforms_only`.
- Archive names now include the patch version (`Noda-Portable-0.12.1-...`) so
  they cannot be confused with the already published `0.12` assets.
- Local Windows validation: Pass. `cargo build --release` produced
  `target/release/noda.exe`; the staged package passed the shortcut check,
  bundled 10 FFmpeg files, the public-content scan reported zero legacy hits,
  and `dist/Noda-Portable-0.12.1-windows-x64.zip` contains 188 entries with no
  backslashes or directory entries. ZIP SHA-256:
  `d99e1aa0f1497d90bb16a3dedda23577b8caed6dc200a86cb6235ccf71a2790a`.
  A fresh extraction passed `sha256sum -c SHA256SUMS.txt`, `noda.exe --selftest`
  with a reduced `PATH`, and `noda.exe --project-render Examples/PythonExpression.noda`
  with a reduced `PATH` (`id=3 frame=0 scale=1`, `logs=None`). The ZIP was
  rebuilt after the scale-header, Uniform Scale edit and slider-travel fixes,
  then revalidated end to end.
- Linux and macOS validation: Pass. Cross-platform workflow run
  `50594939868` completed all three jobs successfully on tag `v0.12.1`:
  Linux x86_64, macOS Apple Silicon and macOS Intel. The assets were transferred
  server-side into the draft release by workflow `50596173274`, with GitHub
  reporting these sizes and digests:
  `Noda-Portable-0.12.1-linux-x86_64.tar.gz` 19,304,327 bytes,
  `sha256:2a0d2aae365003e684c1bd85513b8bbd7762900998db79ae49d2efd8ebf34de7`;
  `Noda-Portable-0.12.1-macos-arm64.zip` 15,921,581 bytes,
  `sha256:f5311a08021d1b4c84af7deaf64f81a38f02dbcde4b3e72880f18db18bd676dd`;
  `Noda-Portable-0.12.1-macos-x86_64.zip` 16,591,473 bytes,
  `sha256:700961efd3d01129ca5265b78820e9c9798fc007a9c0af1c3ecc6eb02ef3cd14`.
- GitHub `v0.12.1` publication: Pass. The draft was verified with all four
  assets and the final body, then published as a public release at
  `https://github.com/MarcUrlus/Noda/releases/tag/v0.12.1`. The published
  release reports tag `v0.12.1`, `draft: false`, `prerelease: false`, and all
  four asset URLs use the `/releases/download/v0.12.1/` prefix. `v0.12`
  remains published and untouched.

## Patch release batch — Noda 0.12.2 (2026-12-27)

Audit-driven correction and performance batch on top of 0.12.1. No new
workstreams; 3D Camera Tracking, VDB and Deep compositing remain deferred and
`CameraTracker3D`/`VdbIn` stay gated off.

- **Merge HDR (CPU)**: Over and Plus no longer clamp scene-linear RGB to
  alpha; HDR highlights, negative values and additive emission at zero alpha
  survive. Alpha still clamps to `[0, 1]`. Regression tests cover premultiplied
  HDR, signed RGB, zero-alpha emission and alpha-only clamping in Plus.
- **ZCompose bounds**: `depth_value` returns far depth (`1e6`) outside a layer
  instead of indexing out of bounds, fixing panics when foreground and
  background extents differ. Tests cover smaller foregrounds and the Z-pass
  selector.
- **EXR alpha/windows/channels**: associated EXRs are no longer premultiplied a
  second time on read; Noda-written EXRs carry `nodaAlphaState`; external EXRs
  without it are treated as associated. `dataWindow`/`displayWindow` origins
  and extents (negative/overscan included) round-trip through FileIn, FileOut,
  pass-through and Cryptomatte. The writer skips duplicate `R/G/B/A` sidecar
  entries. Tests added for reader, writer and FileIn defaults.
- **Viewer/CPU-GPU parity**: GPU preview converts `Straight` inputs before
  Merge Over, clamps Strength to `[0, 1]` like CPU `apply_strength`, and clamps
  Fade amount like CPU `ops::fade`.
- **Performance**: removed two per-node full-frame image clones in
  `apply_strength`/`apply_mask` identity paths (`Arc::clone`), borrowed
  already-premultiplied inputs in `ops::merge`/`mix`/`key_mix`, made
  `invalidate_from` retain checkpoints outside the edited branch, and pooled
  Viewer GPU preview surfaces across frames with zero-copy texture upload from
  `Image.px`. Test `editing_a_downstream_node_keeps_upstream_checkpoints`
  added.
- **Benchmark**: `benches/interaction.rs` now measures a real viewer edit
  (`ColorCorrect` gain edit + `invalidate_from` + re-render with warm upstream
  cache) for `viewer_latency_p95_ms`, separates `cache_reuse_p95_ms`, and
  documents `memory_scope: render_cache_bytes_only`. Before the copy fixes:
  `graph_eval_p95_ms=87.15`, `viewer_latency_p95_ms=24.89`,
  `full_frame_render_ms=87.66`; after: `51.17`, `3.87`, `54.73`,
  `cache_reuse_p95_ms=0.00`, `memory_peak_bytes=58982400`, `status: pass`.
- **Version and docs**: bumped to `0.12.2` in `Cargo.toml`/`Cargo.lock`,
  README, manuals, build docs, update-checker test fixtures, release notes and
  this audit. Previous 0.12.1 release notes now record the actual Linux/macOS
  asset hashes and CI runs instead of `PENDING-CI`.
- **Validation**: `cargo check --all-targets` pass; `cargo test --lib --bins
  --tests`: 1481 library, 3 binary and 4 integration tests passed, 7 ignored,
  0 failed; `cargo bench --bench interaction` status `pass`; release build
  `cargo build --release --locked --bin noda` pass; `--selftest` pass.
- **Windows package**: `dist/Noda-Portable-0.12.2-windows-x64.zip`, 187 package
  files plus `SHA256SUMS.txt`, 188 ZIP entries, no backslashes or directory
  entries, public-content scan clean, bundled 10 FFmpeg files, shortcut sheet
  check pass (28 core bindings). SHA-256:
  `0d9ae03af31ef2b7f6af39e50fb004853bc494e12bc924392db225db80c774c8`.
  Fresh extraction: `sha256sum -c SHA256SUMS.txt` 0 mismatches; reduced-PATH
  `noda.exe --selftest` pass; reduced-PATH
  `noda.exe --project-render Examples/PythonExpression.noda` pass
  (`id=3 frame=0 scale=1`, `logs=None`).
- Linux and macOS validation: Pass. Cross-platform workflow run `52169077487`
  on tag `v0.12.2` completed Linux x86_64, macOS Apple Silicon and macOS Intel
  successfully. Downloaded artifacts matched the CI log digests and each
  internal `SHA256SUMS.txt` (129 entries, 0 mismatches):
  `Noda-Portable-0.12.2-linux-x86_64.tar.gz` 19,235,492 bytes,
  `sha256:85e55b16809cd998a79a73a5e3c46ea8e17dd64f2306d3c2f748c8a4bcce980a`;
  `Noda-Portable-0.12.2-macos-arm64.zip` 15,893,288 bytes,
  `sha256:f20a7dd1072288576c3cfad2aa3b0930a2208c3eb4890ce214ea7e308552abc4`;
  `Noda-Portable-0.12.2-macos-x86_64.zip` 16,556,460 bytes,
  `sha256:c1e832aa3277aa9b8159fb166953baabe0f5b58143ad2e5403a06a1de9b24b4d`.
  Q1 gate on the tag (run `52169077500`) passed. The Q1 gate on the initial
  master push (run `52169072586`) failed only on `viewer_latency_p95_ms=10.90`
  against the old 10 ms ceiling on the hosted runner; the follow-up master
  commit below raises that hosted-runner ceiling and adds a ColorCorrect fast
  path.
- GitHub `v0.12.2` publication: Pass. Published as a public release at
  `https://github.com/MarcUrlus/Noda/releases/tag/v0.12.2` (release ID
  `500013180`, `draft: false`, `prerelease: false`). All four assets are
  attached under the `/releases/download/v0.12.2/` prefix and GitHub's reported
  digests match the recorded SHA-256 values:
  `Noda-Portable-0.12.2-windows-x64.zip` 82,075,916 bytes,
  `sha256:0d9ae03af31ef2b7f6af39e50fb004853bc494e12bc924392db225db80c774c8`;
  the Linux and macOS sizes/digests are listed above. The release body includes
  all four hashes and the CI run IDs. `v0.12.1` remains published and
  untouched.
- Post-release master follow-up: added a ColorCorrect fast path (opaque
  `straight()` without divide/re-multiply, neutral gamma without per-pixel
  `powf`, neutral saturation without the luma pass) and raised the hosted
  `viewer_latency_p95_ms` ceiling from 10 ms to 25 ms with the CI measurement
  documented in `targets.toml`. This makes the default branch's Q1 gate stable
  on hosted runners; the published `v0.12.2` tag remains the validated CI build
  above. The follow-up master Q1 gate (run `52173268488`, commit `0b94656`)
  passed both the permanent regression suite and the interaction benchmark
  report. Local benchmark after the fast path: `graph_eval_p95_ms=52.84`,
  `viewer_latency_p95_ms=3.99`, `cache_reuse_p95_ms=0.00`,
  `full_frame_render_ms=56.13`, `memory_peak_bytes=58982400`, `status: pass`.
