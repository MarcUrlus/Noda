# Clean-room protocol

This directory documents how Noda is being moved to a position where its
native code can honestly be distributed under `MIT OR Apache-2.0`.

This is an engineering process, not legal advice.

## Why this exists

Early development consulted public behaviour, documentation and, in some
cases, the source of GPL-licensed open-source compositors. Reading a C++
implementation and then writing a Rust equivalent can still produce a
derivative work. To keep Noda under permissive licences, the affected modules
are being rebuilt from behaviour-only specifications.

## Roles

1. **Spec author.** Writes a specification that describes observable behaviour,
   file-format compatibility and mathematical goals. The spec author may know
   the history of the project.
2. **Implementer.** Starts with a fresh context. The implementer receives only
   the specification, the required public API and general project conventions.
   They do **not** read the old module, the conversation transcript, version
   snapshots, or any external source. They do not fetch web pages.
3. **Verifier.** The main agent compiles the new module, runs the existing test
   suite, swaps the module into the build only after parity is demonstrated,
   and updates the provenance register.

## Rules for specifications

A specification must contain:

- user-visible behaviour and edge cases;
- public parameter keys, option order and default values required for existing
  `.noda` / `.slt` files to load unchanged;
- mathematical definitions where a correction is standard public knowledge;
- test scenarios described in terms of inputs and expected outcomes.

A specification must not contain:

- source code in any language;
- identifiers, file names or internal class names from reference projects;
- descriptions of internal control flow copied from a reference implementation;
- material copied from a reference licence or documentation verbatim.

## Current behaviour-only specs

- `spec-tracker.md` — 2D point and planar tracking.
- `spec-channel-tools.md` — channel routing, checkerboard and colour suppress.
- `spec-warp-keying.md` — lens, UV remapping, filters and keying.
- `spec-film-grain-degrain.md` — FilmLook correlated grain and native Degrain.
- `spec-procedural-depth.md` — model-free Depth Map Generator provider.
- `spec-depth-matte-refinement.md` — Landscape cue and optional matte levels /
  finesse controls for the Depth Map Generator.

The optional learned ONNX provider did not need a new behaviour-only spec: it
uses the published tensor contract already recorded in `PROVENANCE.md`, and the
Depth Anything V2 Small recommendation came from a clean-room comparison of
public models against user-supplied images. No model source, checkpoint or
runtime was read or bundled.

## Workflow per module

1. Spec author writes or updates the behaviour-only spec in this directory.
2. Implementer writes a new module at a distinct path, for example
   `src/engine/<name>_rebuilt.rs`, implementing only that spec and API contract.
3. Verifier checks compilation and unit tests before any swap.
4. Verifier replaces the old module, reconciles call sites, and runs the full
   `cargo test --all-targets` suite plus the interaction benchmark.
5. `PROVENANCE.md` is updated with the module status, spec hash and evidence.

Until a module is marked `CLEAN` in `PROVENANCE.md`, treat it as unresolved.
