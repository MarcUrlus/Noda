# Noda

[![Buy me a coffee](https://img.shields.io/badge/Buy%20me%20a%20coffee-marcurlus-FFDD00?style=flat-square)](https://buymeacoffee.com/marcurlus)

> Noda icon designed for this project. The current window/taskbar artwork is
> the supplied `nodaAlt.png` monogram; the earlier node-graph icon is kept as
> `assets/noda-nodegraph.png` for rollback.

A node-based float compositor written in Rust, with a classic 1990s
node-compositor interface: a large viewer, a tool shelf, a noodle graph, a
parameter inspector, a timebar and a small command console.

Current release line: **Noda 0.12.1** (portable Windows, Linux and macOS builds).

**Master scope.** This build carries the finished workstreams — 2D compositing,
3D cameras and projectors, lights with projected and self shadows, HDRI
image-based lighting, 3D Model primitives, extruded 3D Text, materials,
Open Recent, the supplied tool artwork and a clean-room deterministic particle
system. Two workstreams are still in progress and are gated off in Master:
**VDB Volume** and **3D Camera Tracker**. Their code and dedicated branches are preserved, and
saved projects containing them still load, but Master does not offer them in
the shelf or simulate/draw them; the render log names any gated node it skips.
A development build can restore one by flipping its constant in
`src/model/node.rs` (`VDB_ENABLED`, `CAMERA_TRACKER_3D_ENABLED`).

User manuals are available in French
([`docs/manuel-utilisateur-fr.md`](docs/manuel-utilisateur-fr.md)) and English
([`docs/user-manual-en.md`](docs/user-manual-en.md)). Both are included in the
portable packages.

**Startup and quitting.** A *Welcome to Noda* window appears on launch and
closes when you click elsewhere in Noda or press **Continue**. Clicks inside
the window, including the checkbox, do not dismiss it. Ticking the update box
starts the GitHub check immediately and keeps the window open until the result
arrives; the choice is saved for later launches until you uncheck it. Noda
compares the running version with the latest public release and downloads the
matching portable archive to the user's Downloads folder. It never replaces
the running executable. Quitting through File > Quit or the window close
button opens a *Quit Noda* window with **Save**, **Abort** and **Cancel**:
Save writes the current `.noda` project before exiting, Abort exits without
saving, and Cancel returns to the session.

The application opens with a demo comp:

```
Ramp1 ──────────────┐
                    Merge1 ── ColorCorrect1 ──┬─ FileOut1
ColorWheel1 ─ Blur1 ┘                         └─ Viewer1
```

New projects also start with an empty `Viewer1`; only Viewer nodes drive the
Viewer window.

## Build and run

```sh
cargo run
```

The compiled executable is `noda` (`noda.exe` on Windows), written under
`target/debug` or `target/release`. The portable distribution ships Noda only.
Python scripting uses PyO3 with the Python 3.12+ stable ABI. Building needs a
Python 3.12+ interpreter discoverable by PyO3 (set `PYO3_PYTHON` if `python`
points elsewhere); running needs a Python 3.12+ shared library on the system
path.

### Windows portable distribution

The generated `dist/Noda-Portable-*` folder and ZIP are no-install builds for
locked-down Windows machines. They carry the official
CPython 3.13.14 Windows embeddable runtime, the required Visual C++ DLLs, the
sample comps and the optional DepthMap installer beside `noda.exe`. Launch it
with `Noda.cmd`; no administrator rights, Python installation or PATH edit is
needed, and the launcher deliberately leaves PATH untouched. Adding the folder
to PATH can change which `python3.dll` PyO3 resolves and is not supported.
`LISEZ-MOI-Portable.txt` and `VERSION-Portable.md` are inside the distribution.
Rebuild the archive after changing the package with:

```sh
python scripts/package_portable.py dist/Noda-Portable-YYYY-MM-DD-label.zip
```

The script always copies `README.md`, both user manuals and the shortcut
sheet into the package before regenerating `SHA256SUMS.txt` and writing the
ZIP. It also scans the package and rejects legacy product names, retired
project extensions and old icon files before the archive is written. The 0.1
public ZIP ships `Comps/HDRI Reference.noda`, `HDRI Reference GPU.noda`,
`3D Particles Native.noda`, `3D Particles Sprite.noda`, `OCIO Reference.noda`,
`ParticleSprite.png`, `Examples/PythonExpression.noda`, the HDRI studio fixture,
FFmpeg, the embedded CPython runtime and the docs listed above.

On Windows, `build.rs` embeds `assets/noda.ico` and a DPI-aware application
manifest into the executable's PE resources, so Explorer, the taskbar and
pinned shortcuts show the Noda icon. The process also sets a stable
`Noda.Nodal.Compositor` AppUserModelID so taskbar buttons group together.

### macOS and Linux builds

The same source tree builds natively on Linux and macOS. `eframe` lists the
`x11` and `wayland` features explicitly because `default-features = false`
would otherwise drop the Linux window backends. A GitHub Actions workflow,
`.github/workflows/cross-platform.yml`, builds Linux (`ubuntu-24.04`) and
macOS (`macos-15` Apple Silicon, optional `macos-15-intel`) on manual dispatch
or `v*` tags, runs the release test suite and `--selftest`, and uploads the
archives as workflow artifacts only — it never publishes a release. On a `v*`
tag the archive names omit the run label (`Noda-Portable-0.12.1-linux-x86_64.tar.gz`,
`Noda-Portable-0.12.1-macos-arm64.zip`); manual runs keep a `ci-<run>` label.
Packaging uses `scripts/package_unix.py`:

```sh
python3 scripts/package_unix.py --platform linux --binary target/release/noda --label local
python3 scripts/package_unix.py --platform macos --binary target/release/noda --label local --adhoc-sign
```

Linux produces a `.tar.gz` with `noda`, a `.desktop` entry, a hicolor icon and
the docs; macOS produces a `.zip` containing an ad-hoc-signed `Noda.app`
(`Info.plist` and `noda.icns` generated from `assets/noda.png`). Prerequisites,
minute costs and the first-run checklist are in
`docs/BUILD-CROSS-PLATFORM.md`.

The tool shelf embeds user-supplied PNG tiles from `assets/` through
`include_bytes!`, so it does not depend on the working directory. The latest
supplied batches add tiles for **Degrain**, **Relight2D**, **DepthMap**,
**Normal Map Generator**, **Normalize**, **FilmLook**, **Custools** and
**Precomp**, and
replace the existing **ZCompose** and **Reformat** tiles. Shelf tests check that every supplied
node PNG is mapped and decodable; tools without a supplied PNG keep their
two-letter fallback tile. Tool icon size is an **adjustable persisted
preference**: the shelf header offers `1×`, `1.5×`, `2×` and `3×` presets, with
`2×` as the default. The multiplier scales the icon area, tile, PNG, fallback
glyph and accent strip together; the label band stays below the artwork. OFX
plugins and Custools entries use the same tiles with fallback initials, so
every branch of the shelf grows together. The choice is
saved in `%APPDATA%\Noda\preferences.json`, so sizes can be compared without a
new build. These tiles are project artwork and introduce no new third-party
licence. The 3D Camera Tracker tool uses its own `CameraTracker3D.png` tile
instead of reusing the plain 3D Camera artwork, the 3D Light tile uses the
latest supplied `Light3D.png`, and the VDB Volume tile uses the supplied
`VDB.png` on the same 512×295 canvas as every other tool badge.

The Parameters header is responsive: below 620 px the node name/class and the
`Presets` / `Reset` / `Clear Keys` / `Key All` / `AutoKey` / `Viewer` action row
are drawn on two lines instead of overlapping. The action row itself wraps as
well, so a narrow inspector never clips `AutoKey`, `Viewer` or `Bypass` off the
right edge — they simply move to a second line. A FileOut adds `Render` and
`Range` at the front of that row.

The unified Camera Tracker's **Auto Track** now really analyses its built-in
points. `CameraTracker3D` is accepted by the same bidirectional matcher as
Tracking 2D, using conservative internal pattern/search settings because the
simplified UI does not expose those controls. Progress appears in the Track tab
and the viewer toolbar, per-frame keys are streamed into the Timeline, and
coloured tracker dots remain visible when the plate is displayed through a
dedicated Viewer node. Point seeding is spatially stratified: one candidate is
reserved per aspect-aware grid cell before the remaining slots are filled by
global response, so a single high-contrast band cannot take every tracker. On
`CameraTrack_V01.noda` with `ContrastLum` at 1.05, 64 points now occupy all 16
cells of a 4×4 grid instead of 12 empty cells.

`ContrastLum`'s **Contrast** slider uses a practical 0.75–1.25 range. The
numeric field keeps the authored 0–4 range, so other values can still be typed
directly.

Headless engine check (renders the demo comp to a PNG and prints per-node
pixel probes):

```sh
cargo run -- --selftest
```

A saved scene can also be rendered without opening a window. This is the
fastest way to reproduce a viewer problem with the exact graph, frame and
proxy scale:

```sh
cargo run -- --project-render path/to/scene.noda [node_id] [frame] [scale]
```

Omitting `node_id` uses the scene's Viewer node; `frame` defaults to the saved
current frame and `scale` defaults to full resolution. The command prints the
rendered size, a centre pixel, elapsed milliseconds and the last engine log
entry, then writes `project-render.png` to the temporary directory.

Projects use the `.noda` extension. **Save As** defaults to `.noda`.

### Q1 reliability checks

Projects are saved through a sibling temporary file and an atomic rename; the
previous good version is retained as `<name>.bak`. A project written by a newer
Noda build is rejected rather than silently downgraded. If a file is damaged,
opening it reports the strict error, skips broken nodes and recovers what can
be read; the source file is never rewritten, and the recovered session clears
its save target so only **Save As** can write it.

```sh
cargo test --all-targets          # includes corruption fixtures and round-trip checks
cargo bench --bench interaction  # writes target/bench/interaction_report.json
```

The benchmark scene and method are fixed for reproducibility. Numeric interaction
targets are recorded in `targets.toml`; the current reference run meets all five
and the report status is `pass`. `Developpement/Config/targets.example.toml`
remains an illustrative example only. Evidence is collected in `evidence/q1/`
and the workflow in `.github/workflows/q1-gate.yml`.

Version snapshots, third-party LUTs, scratch renders, regression comps and old
planning documents live under `Developpement/` and are excluded from
publication. `targets.toml` stays at the root because the benchmark and CI read
it directly; see `Developpement/README.md` for the full inventory.

OFX diagnostics (discover/describe plugins, render one directly, or render an
OFX graph node):

```sh
cargo run -- --ofx-scan
cargo run -- --ofx-render
cargo run -- --ofx-node-render
cargo run -- --ofx-node-render ai.baskl.ofx.CorridorKey quality=2 mode=0
```

The graph-node smoke test accepts optional `name=value` overrides after the
plugin identifier, so inspector parameter changes can be exercised from the
command line. Set `OFX_PLUGIN_PATH` to add bundle roots. The default search uses standard
system-wide OFX locations: `C:\Program Files\Common Files\OFX` on Windows,
`/Library/Application Support/OFX` on macOS, and `/usr/share/ofx/plugins` on
Linux. Duplicate roots/bundles are collapsed so each plugin loads once. Set
`NODA_OFX_TRACE=1` for suite/action tracing (the scan then also lists
each effect's parameters with their type, default and choices, plus its
parameter-type breakdown and descriptor properties).

Noda hosts CPU image effects through the core OFX suites. Plugins that
cannot render are suppressed from discovery and are never offered as nodes:
the spektrafilm family (including `org.spektrafilm.diffuse`, `.flow` and
`.lens`) crashes inside its Vulkan `CreateInstance`, Gaussian Splatting is a
CUDA/immersive generator, and DaVinci Resolve's
`com.blackmagicdesign.DaVinciResolveOpenFXRenderer` returns an unsupported
status from Render. Saved projects referencing one of them stay safe: the
graph shows Noda's missing-image frame with a `not supported in Noda`
renderer note, and the inspector explains the exact reason in red. Headless
smoke modes report the refusal and exit cleanly. CPU effects such as Baskl
CorridorKey render through the full graph. The host advertises a CPU-only
renderer and passes each bundle's path via `OfxPluginPropFilePath` so plugins
can find shipped resources.

### Live MCP control

Noda 0.12.1 can be driven live by an MCP client while the GUI is open. Open
**Edit > Preferences > Live Control (MCP)**, tick **Enabled**, and optionally
set a bearer token. The server only binds `127.0.0.1`; it never listens on all
interfaces. Clients connect to `http://127.0.0.1:7654/mcp` with Streamable
HTTP/JSON-RPC, or launch the stdio attach bridge:

```sh
noda --mcp-attach          # uses port 7654
noda --mcp-attach 7777     # custom port
NODA_MCP_TOKEN=secret noda --mcp-attach 7777
```

The attach bridge forwards newline-delimited JSON-RPC to the running GUI. It
is model-independent: any MCP host that supports stdio or HTTP can use it,
including Claude Desktop, Cursor, VS Code and ChatGPT via a secure MCP tunnel.
Noda itself remains an MCP server, not an MCP client.

Tool calls are queued to the UI thread, which is the only thread allowed to
mutate a live project. Read tools (`noda.ping`, `noda.get_project`,
`noda.list_nodes`, `noda.get_node`, `noda.get_selection`, `noda.get_status`)
are always available. Edit tools (`noda.set_param`, `noda.set_frame`,
`noda.add_node`, `noda.remove_node`, `noda.connect`, `noda.disconnect`,
`noda.set_bypass`, `noda.rename_node`, `noda.set_viewer`, `noda.undo`,
`noda.redo`) require the **Allow edits** scope. `noda.save_project` requires
**Allow files**, and `noda.render_node` requires **Allow render**. Each scope
can be switched off independently. Destructive calls such as node removal,
saving and rendering to a path ask for confirmation in a floating Noda window.
MCP edits create normal undo steps and trigger the same viewer rebuild as a UI
edit. A bounded audit log is written to `mcp-audit.jsonl` beside the Noda
preferences file.

The original read-only snapshot bridge still works without opening a window:

```sh
noda --mcp Comps/Example.noda
```

It advertises only `noda.ping`, `noda.get_project`, `noda.list_nodes` and
`noda.get_node`, and never mutates the project.

Requirements: stable Rust and a GPU/GL driver for the `glow` backend. Images are
read with the `image` crate (PNG, JPEG, TIFF, BMP, TGA, WebP), the `exr` crate
(OpenEXR, including multilayer channel sets), or Noda's native DPX reader for
uncompressed `.dpx` sequences. FFmpeg is required for movie input (MP4/H.264,
MOV/ProRes, AVI, MKV and friends) and for DPX, MP4 and ProRes output. The
Windows portable ZIP bundles FFmpeg in `ffmpeg/bin`, so movie playback needs no
system install or administrator rights. Noda also finds FFmpeg beside
`noda.exe`, in `ffmpeg/bin`, on `PATH`, or through the `FFMPEG` / `FFPROBE`
environment variables. OpenFX plugins are loaded from system-installed `.ofx`
bundles; no third-party plugins ship with Noda.

## Interface

| Area | Purpose |
| --- | --- |
| Menus (top, full width) | File / Edit / Tools / Viewers / Render / Workspace / Help. |
| Node View (left column) | Noodles, thumbnails for sources, drag nodes, drag on empty space to marquee-select several nodes (`Shift` adds; `Ctrl`+click toggles a node out of the selection; a click or an empty marquee clears the selection), `F` frames the selection (or all nodes), drag an output port toward a node to connect — the noodle magnetically snaps to the nearest compatible input within 28 px and turns green, `Ctrl`+click a noodle to insert a Null, drag an existing node onto a noodle to insert it between the two linked nodes, `Alt`+click an input port or a noodle to unlink, right-click a node for its menu, right-click empty canvas for the **Add Tool** menu — a narrow single scrollable column with a search field that always reopens at its full size, dim category headers and every tool listed beneath its panel, each row spanning the full popup width so the scroll bar stays at the right edge (captions capped at 17 letters, then `...`), placing the chosen tool where you pointed, wheel to zoom, middle-drag (or Space+drag) to pan. The two small icons beside **Graph** switch noodles between curved and straight; hit-testing follows the chosen shape. Click the **▸** button on a node's title bar to send it to the active Viewer; double-click the node body does the same, while double-clicking the node title opens an in-place name editor (Enter or focus loss commits, Escape cancels, duplicates gain a numeric suffix, and expression references are rewritten). Keys `1`-`9` show that numbered Viewer node, creating it from the current selection when the slot is empty. `Fit` frames the whole tree. Ports are colour-coded and rearranged for vertical flow: Foreground/A/Source on the left, Background/B on top, Mask/Matte on the right, Output at the bottom. |
| Viewers (top right) | The Viewer shows the camera image; right-click inside the 3D view to choose **1 view**, **2 views** or **4 views**, with the four panes arranged like the Maya reference (`top -Y`, `persp`, `front -Z`, `side -X`). Selecting a `3D Scene` node opens the 3D view and uses that hub as the scene root; activating the 3D tab when the project has no hub creates one automatically with a `3D Camera` already attached to its CAM socket, and repeated activation reuses the existing pair. In Viewer mode a pane renders the viewed node. `A` shows alpha, `LUT` toggles the display transform, `Fit` / `1:1`, exposure (stops), gamma and the **View:** menu that picks the OpenColorIO display and view transform. Click the `Exp` or `Y` label to reset exposure to 0 EV or gamma to 1.0. While colour management is on, the `LUT` and gamma controls are disabled because the view transform owns the encoding. The Viewers menu selects the interaction proxy and the **GPU Preview (shader chain)** switch; the status bar appends `GPU` while a GPU frame is on screen. Wheel zooms, drag pans, and inspector parameter edits keep the current zoom/pan instead of refitting the image. The logical full frame format (for example `1920 × 1080`) is captioned just above the image's upper-right corner, outside the frame, even while a proxy is displayed. The status bar probes the pixel under the cursor and shows render progress. With a `Roto` node selected, the viewer shows shape controls and an editable mask overlay; with a `Ramp` selected it shows draggable start/end handles; with a tracker selected it shows a track-specific toolbar (add/remove, pixel pattern/search width × height, track backward/forward, clear, AutoKey) and numbered track points or planar corners that can be dragged in the image. |
| Tools (bottom middle) | Nine categories (Image, Color, Filter, Key, Layer, Transform, 3D, Other, OFX) with the native operator set, now including 3D Material, plus installed OFX effects. Click a tile to add a node at the centre of the node view, or right-click empty canvas there to open the same set as one narrow, searchable, category-grouped column with full-width rows and captions capped at 17 letters and drop a tool where you point. All 89 mapped tool PNGs in `assets/` are wired to their native tools, including the supplied `Wizam.png`, `MultiMerge.png`, `RaytraceRender.png`, `Relight3D.png` and `VDB.png` tiles; the remaining Natron-style tools and OFX entries use the two-letter fallback until artwork is added. The OFX category has a name/identifier filter and collapsible Vendor / Type / Flat folders. |
| Parameters (bottom right) | Inspector generated from the selected node's typed parameters. Its header shows an editable **node name** field for every node: press Enter or click away to rename, Escape cancels. Renaming from the inspector uses the same uniqueness rules and expression-reference rewriting as the Graph Editor. **Controls** come first, followed by node-specific sections, then **Mask**, with **Inputs** last. Thin, long sliders sit beside each numeric field with a five-stop graduation strip underneath, alongside four-decimal drag values, colour pickers and combo boxes. Every image node also has a **Strength** control; shader-backed color/layer nodes add **Accelerate Preview** under **Performance**. Tracker nodes add Track Backward / Forward / Both buttons. The `Script`, `Project` and `Info` tabs live here too. |
| Timeline + status bar (bottom, full width) | From the window edge upward: a slim empty margin, the status line ("Noda — a nodal float compositor in Rust…", pixel probe and render info), then the playback transport, current frame, frame ruler and render progress. The `F` / `TC` toggle swaps the current-frame field and ruler between absolute frames and SMPTE timecode; in `TC` mode the field is editable (`00:01:02:12`). The timeline shows a read-only summary of resolution/FPS/range; press `B` with no node selected to edit them in Project Settings. A green start marker and a red end marker on the ruler can be dragged to set an in/out sub-range inside the project range: playback loops in that range, `|<` and `>|` jump to its ends, `F` while over the timeline zooms the ruler to it, and **Reset** restores the full range. Thin orange vertical bars on the ruler summarise every key frame of the selected node(s); keys shared by several parameters collapse into one bar, distinct from the Dope Sheet's key tiles. |
| Node View tabs | **Graph**, **Dope Sheet** and **Curve Editor** share the node panel; animation editors are no longer always visible. Both animation editors have a scrollable **NODES** column on the left listing every node, including FileIn/FileOut — click one to select it and show its channels; animated nodes carry a blue dot. The Dope Sheet adds a draggable blue in/out bar per node; the Curve Editor uses a Fusion-style channel tree and gridded plot. Filter channels by X/Y/Z or R/G/B/A, double-click a track or press `K` to add keys, drag keys, right-click for interpolation, drag Bezier handles, and use the **Time scale** tool to retime keys around the current frame. `A` toggles between Graph and the last animation editor. |
| Project tab (`B` with no selection) | A tab in the right-hand inspector for composition-level parameters: project name, save file path, resolution preset/size, frame rate, timeline In/Out or frame count, and colour management (OpenColorIO on/off, config file, working space, display and view). `Ctrl+S` writes to the path shown here. Projects use `*.noda`. |
| Script tab | Command console (see below). |
| Info tab | Project and node summary. |

The node view and the right-hand side share one splitter: dragging the gutter
between them widens one side and shrinks the other. The bottom row has its own
horizontal splitter between Tools and Parameters, and its height is draggable.
Every panel keeps a 10 px horizontal / 8 px vertical inner margin, and the whole
interface uses the embedded Eurofurence typeface.

Interactive drags keep one undo baseline for the whole gesture: node and 3D
gizmo moves no longer clone and serialise the entire project on every pointer
frame. Both a 3D gizmo drag and a node-graph layout gesture defer
viewer/thumbnail rebuilding until the pointer is released, because node
positions and live noodles cannot change the rendered image. Oversized stills
are also decoded at a bounded size during interaction previews, and the file
cache keeps the newest frame even when it is larger than the byte budget, so an
8K plate no longer forces a full re-decode on every rebuild. Panning, orbiting
and wheel movement remain unchanged.

When a node lies outside the visible node view, a compact **graph finder**
appears in its lower-right corner. It draws every node as a small mark and the
current view as a yellow rectangle; click or drag inside the finder to move the
graph. Press **J** to open the bookmark menu and **Ctrl+J** to save the current
graph position. Clicking a bookmark returns to its saved centre and zoom, and
the small cross removes a bookmark. Bookmarks are session UI state and are not
stored in `.noda` files.

The **Workspace** menu switches between four panel arrangements. **Workspace 1**
gives the node graph a full-height left column, then a wide central viewer with
parameters to its right, and timeline plus bottom tabs across the remaining
width. **Workspace 2** is the original layout above, with its wider draggable
splitters; it opens with the node view about one third of the width and the
viewer about two thirds. **Workspace 3** puts the viewer on the left and the
node graph on the right, with the timeline above a Tools/DopeSheet/GraphEditor
tab strip under the viewer and the inspector under the graph. **Workspace 4**
mirrors that: node graph and parameters on the left, viewer on the right,
timeline and bottom tabs below it. In workspaces 1, 3 and 4 the bottom tab strip
replaces the Tools-only shelf: **Tools** shows the operator shelf, while
**DopeSheet** and **GraphEditor** open the matching animation editor. Every
layout has draggable dividers; the three alternative layouts use thin grab
lines instead of empty gutter strips, so panels meet without a dead space. The
idle line blends into the background and only the hovered, draggable divider
lights up, so no second immovable border is drawn between panels. In Workspaces
3 and 4 the upper and lower columns have separate dividers and can be resized
independently. The menu bar and status/footer strip stay fixed. Workspace choice
and pane sizes are session UI state and are not written into `.noda` projects.

Every main pane — **Node Graph**, **Viewer**, **Parameters**, **Tools** and the
**DopeSheet/GraphEditor** bottom pane — has two small icons at the top right of
its header. The first detaches the pane into a native window: drag that window
to a second monitor, resize it, or maximise it with the second icon. The first
icon then docks the pane back into its workspace. Pane windows are real OS
windows, not overlays inside Noda, so they can sit anywhere on the Windows
desktop; their position, size and docked/floating state are saved per workspace
in `preferences.json` and restored on the next launch. **Workspace → Reset panes
in this workspace** puts all five panes back into their default docked slots.
A docked pane can also fill the Noda window with its maximise icon; `Esc`
restores the previous arrangement. `Ctrl+Space` still opens the dedicated
fullscreen viewer.

The **Viewer** header also has a **Duplicate** button, mirrored in the
**Viewers** menu as **Duplicate Viewer Window**. It opens a second, always
floating *Viewer — Control* window that follows the active Viewer result, frame,
channel and display settings. That window is read-only: it has no tools,
gizmos or selection and its own Fit framing cannot disturb the Viewer you are
editing. Put it on a control monitor, keep manipulating masks or 3D objects in
the main Viewer, and both windows show the same rebuilt picture. Its position,
size and maximized state are saved per workspace; close it with its **Close**
button, the menu item or the native window close button.

The **File** menu keeps the ten most recent projects under **Open Recent**.
Opening or saving a project moves it to the top of the list; the same file
reached through a different spelling is recognised and moved rather than
duplicated. Each row shows the file name qualified by its folder, so two
`project.noda` files in different comps stay distinguishable, and the full path
is in the tooltip. A project that has been moved or deleted stays in the list
but is greyed out until **Clear Menu** removes it, or until it is picked once
and dropped with a status-line note. The list lives in the shared preference
file, so it survives restarts and is not per-project.

Keyboard: `Delete`/`Backspace` removes the selected node, `Ctrl+C` / `Ctrl+V`
copies / pastes graph nodes, `Alt+I` creates an instance of
the selected node, `Space` toggles
playback, `Ctrl+Space` toggles a fullscreen viewer with only the timeline below
it and restores the workspace you were using, `B` toggles bypass on the selected node (or switches the inspector to
the Project tab when nothing is selected), `Shift+X` swaps the Foreground and
Background inputs of a Merge/ZCompose/Lightwrap node, and `M` / `O`
/ `G` / `T` add a Merge / Roto / Grade / Transform node. `V` wires the selected
node to **Viewer 1**; pressing `V` followed by `2`–`9` (or `V2`…`V9`) retargets
the same selection to that numbered Viewer, creating it when the slot is empty.
`1`–`9` shows the matching Viewer node. `F` frames the selected nodes in the node
view (or all nodes when nothing is selected), and frames the timeline in/out range when the pointer is over the timeline.
`J` opens the graph bookmark menu and `Ctrl+J` saves the current graph position.
`Tab` opens the Add Tool menu at the pointer; right-click on the canvas now opens
only the node or backdrop context menu. `A` switches the node view between
Graph and the animation editors, `K` keys every parameter of the
selected node(s) at the current frame, `Ctrl+N` / `Ctrl+O` / `Ctrl+S` new / open /
save. `Ctrl+Z` undoes the last edit and `Ctrl+Shift+Z` (or `Ctrl+Y`) redoes it;
the **Edit** menu exposes the same commands. Up to 32 edits are kept. Dragging a
slider, node, handle or grid point is one undo step, and a whole tracker analysis
is one step. Playhead, selection and viewer-choice changes are navigation and do
not consume history; opening a project starts a fresh history. The complete,
maintained shortcut sheet is `docs/KEYBOARD-SHORTCUTS.md`; it ships in every
portable ZIP and must be updated in the same commit as any shortcut change.

## Architecture

```
src/
  main.rs          entry point, native window, --selftest and OFX smoke modes
  app.rs           panels, menus, actions, undo/redo history, playback, render queue, save/open
  script.rs        native expression parser, Python/PyO3 bridge, console UI
  model/
    node.rs        NodeKind (88 node kinds including OFX, 3D Scene, 3D Light, 3D Projector, 3D Model, 3D Material, 3D Text, 3D Particles, Normalize and Backdrop), categories, typed inputs/defaults
    param.rs       Value/Param/Control model, key storage and edits
    anim.rs        Interp/Keyframe data model and frame evaluation
    time.rs        frame ↔ SMPTE formatting, parsing and Text template tokens
    graph.rs       nodes, connections, cycle checks, naming, serialisation
    project.rs     Project, format, demo scene
  engine/
    mod.rs         Image (f32 RGBA), Renderer, caching, file IO, OFX dispatch
    exr_io.rs      OpenEXR reader, channel discovery, Cryptomatte metadata/ID decoding
    fonts.rs       system font discovery and stable Text font selectors
    channels_manager.rs  named channel pickers, GBA linking, EXR layers
    output.rs      output formats, frame padding, PNG/TIFF/TGA/EXR writers, FFmpeg movie encoders
    video.rs       FFmpeg/ffprobe movie input, metadata and frame decoding
    sequence.rs    numbered image-series detection from the first selected file
    text.rs        fontdue text rasteriser, multiline layout, font/alignment/styling, spacing/shear/scale
    ops.rs         image operators (blur, colour suppress/saturation, IDistort/directional blur/godray/soften, keys, crop/reformat, morphology, depth composite, grade, lightwrap, transforms, generators, ramp, mask rasteriser)
    scene/
      math.rs      Vec3/Vec4/Mat4, ZXY Euler, look-at, general inverse
      camera.rs    focal length + film back, perspective/orthographic projection, frustum
      compile.rs   scene-as-reading-of-the-graph compiler (cards, cameras, parent transforms)
      raster.rs    CPU scanline rasteriser: near clip, z-test, perspective-correct UVs, supersampling
      volume.rs    OpenVDB frame reader, bounded cache, trilinear sampler and CPU raymarch
      volume_gpu.rs  NanoVDB conversion and bounded GPU sample-buffer baking
      radiance.rs  Radiance .hdr (RGBE) decoder for equirectangular environment maps
      gpu.rs       offscreen wgpu scene renderer with ray shadows, projector and volume raymarch
      primitives.rs procedural Plane/Cube/Sphere meshes with UVs for 3D Model
  ofx/
    host.rs        minimal CPU OFX host, plugin registry, discovery, render lifecycle
    properties.rs  OFX property sets and property suite ABI
  gpu/
    mod.rs         preview-only float texture chain, shaders, display callback, CPU fallback
  ui/
    theme.rs       palette, egui style and embedded UI font
    viewer.rs      viewer, checkerboard, zoom/pan, pixel probe, mask and ramp overlay editing
    viewport3d.rs  dedicated 3D viewport: orbit camera, look-through, grid, card picking, textured cards with wire overlay, 3D Projector plate preview, translate/rotate/scale gizmos in Local or Global space
    graphview.rs   node canvas, curved/straight noodles, coloured ports, magnetic input/output snapping, reverse mask-dot dragging, multi-node drag, Backdrop frames, foldable source thumbnails, Ctrl-click Null insertion, drop-on-noodle node insertion, shake-to-disconnect gesture, Alt-click unlink, context menu
    grouping.rs    closed Backdrop groups: G_ tiles, open/close arrow, frozen membership, boundary ports
    params.rs      auto-generated inspector with 8-decimal fields and graduated inline sliders
    anim.rs        dope sheet with clip bars, Fusion-style curve editor and Bezier handles
    shelf.rs       category tabs, tool tiles and embedded PNG tool icons
    timeline.rs         transport, in/out range markers, frame ruler, frame/TC display toggle
    project_settings.rs project name, save path, format, FPS and range (P)
```

### Image pipeline

* Linear-light `f32` RGBA, 1920x1080 working format. Every image carries a
  Natron-style alpha state — `Premultiplied`, `Straight` or `Opaque` — so
  straight colour with `A = 0` keeps its RGB instead of being divided away.
* Colour controls operate on RGB only. Premultiplied images are unpremultiplied
  at the display/viewer boundary; compositing nodes convert straight inputs to
  premultiplied at their own boundary.
* Exposure is in stops (`×2^ev`); display encoding comes from OpenColorIO, or
  from the built-in sRGB curve when colour management is off. See
  [Colour management](#colour-management).
* The renderer is a pull-based DAG evaluator with a bounded, LRU cache keyed by
  `(node, frame, width, height)`; loaded images have their own bounded cache.
  For interaction previews only, a still larger than 2048 px on its long side
  is resized before the f32 conversion. Full viewer refreshes and exports keep
  native resolution; the viewer still reports the native source dimensions.
* The viewer renders at an interaction proxy (full / ½ / ¼ / ⅛) while controls
  move, then refreshes at full resolution after a short idle. Every node,
  including `FileIn`, produces proxy pixels during interaction, so pixel-sized
  parameters (text size/spacing, blur radius, checker cells, crop edges, mask
  softness, Transform translation and similar) are scaled consistently. The
  viewer divides the proxy scale back out to report the logical frame size,
  keeping both zoom and subject placement stable. Exposure, gamma and channel
  changes only re-encode the cached image.
* `File In` can build persistent **½ / ¼ / ⅛ proxies** for stills. **Build / Use
  Proxies** is on by default and automatically writes a `NodaProxies` folder
  beside any still whose long edge is at least 4096 px; the **Proxy** button in
  the File inspector forces all three sizes for any still. Interaction reads
  the size chosen by **Proxy Scale** and resizes it to the normal interaction
  dimensions, while full renders and exports always read the original media.
  Set **Proxy Folder** to place the PNGs somewhere else, or **Proxy Scale: Full**
  to stop reading them without deleting the files. Movies are streamed directly
  and never copied into still proxies.
* Range renders run on a background thread with progress and cancel; source
  thumbnails are regenerated only when the graph is dirty.
* Per-pixel loops use Rayon.
* Numeric parameters are 32-bit floats (`f32`) and drag fields display eight
  decimal places. Every Float, Integer and Vec2 component with a valid min/max
  range gets a thin, long slider immediately beside the field, with a five-stop
  graduation strip underneath.
  Blur's **Amount** covers 0–200 and Noise **Scale** accepts values up to 512.
  Project loading upgrades older saved ranges while preserving parameter values.
* Every node with a Mask input has a **Mask** section in the inspector. Its
  **Channel** selector chooses which component drives the matte — **Alpha**
  (default), **Red**, **Green**, **Blue** or **Luminance** — and **Invert**
  flips that value before it is applied. **Combine** controls chained masks:
  **Multiply** intersects (the default), **Add** unions them, and **Subtract**
  removes the second matte from the first. The selected channel mixes between
  the node's unmodified input (transparent for generators) and the processed
  result, so a mask restricts an effect to part of the frame. For Merge/Under
  and other multi-input nodes the unmodified input is the background. OFX
  plugins with their own Mask clip receive the selected/inverted matte as a
  real clip; other nodes use the universal mask compositor. Generated mattes
  such as Roto are rasterised in the masked node's own output format, so a
  shape drawn over a Merge result stays aligned even when the project format,
  the foreground plate and the Merge background have different sizes. Source
  masks with their own resolution are fitted to that output before sampling.
  The Viewer overlay and pointer edits now use that same mask format, so a
  Project-format Roto can mask a UHD plate inside an FHD comp without being
  drawn at half size.
* Every operator also has a final **Strength** slider. It blends between the
  image that would exist without the node and the node's result: 1 is the full
  operation, 0 leaves the composition unchanged. Sources use a transparent
  baseline; multi-input nodes use their background. Strength is applied before
  the Mask input, so the two controls compose predictably. In the inspector,
  Strength has its own section at the bottom, below Inputs, while remaining
  animatable and expression-driven like any other parameter. FileOut is a sink
  and Viewer is a comparison display, so neither has a Strength control.
* Node ports are arranged for vertical compositions: the primary In input
  (**Input**, OFX **Source**, Switch inputs, and Background/B) sits on top for
  every node — including `FileOut`, `Null` and `Viewer`. Foreground/A stays on the left
  and Mask/Matte on the right, so multi-input compositing nodes keep their
  distinct entry sides; the output is at the bottom. Noodles leave from the
  bottom and approach the target side, so a graph can be read downwards.
  Dragging a matte generator (Roto, Cryptomatte or a Key node) onto another
  node's body connects straight to that node's Mask input. The reverse works
  too: drag from a node's Mask/Matte dot and release on a source node (its
  green output dot or its body) to wire the matte from the input side. The blue
  dot has a wider grab area and a faint halo so it is easy to pick. The demo
  scene uses this layout.
* Dragging one node in a multi-selection (for example after a marquee drag)
  moves every selected node together, keeping their spacing. A **Backdrop**
  (Other category) is a graph-only frame like Natron's: right-click a selected
  node and choose **Backdrop Selection** to wrap the selection, then edit its
  multiline **Label** and **Colour** in the inspector. It has no image sockets
  or Strength control. Drag the title bar to select and move the frame and
  every node whose centre is inside; the frame body stays canvas, so a marquee
  drawn inside it selects the nodes it holds without selecting the frame.
  Drag its bottom-right corner to resize it. Backdrops draw
  behind noodles and nodes, so grouped nodes stay readable.
* A Backdrop can also close into a **Group**, like a Nuke Group over a Backdrop.
  Its title bar carries a thick arrow: ▲ while the frame is open, ▼ once it is
  closed. Click the arrow to toggle. A closed frame becomes one node tile named
  `G_` followed by the label you gave it — `G_Backdrop1` by default — while the
  frame, its label and its colour are kept unchanged. Closing freezes the nodes
  currently inside as the group's contents: they disappear from the canvas, the
  tile carries them when dragged, and reopening puts the frame back exactly
  where it was. Noodles crossing the boundary are shortened to ports on the
  tile's top (incoming) and bottom (outgoing) edges; links wholly inside are
  simply hidden. The inspector offers the same **Group** checkbox next to
  Bypass, and double-clicking a tile's title renames both the node and its
  label. Deleting a tile removes only the frame — the nodes inside become
  visible again rather than being lost. Opening or closing a group is recorded
  in Undo like any other edit.
* Source nodes with a thumbnail, such as **File In**, carry the same thick
  fold arrow in their title bar. Click it, or use the **Preview** checkbox in
  the inspector, to collapse the 150×96 preview into a compact 150×34 node.
  This only hides the graph thumbnail and skips its upload; the clip, its
  parameters and its render output are unchanged. Folding source previews is
  useful when a graph contains many large plates and dragging nodes feels
  heavy.
* `FileOut` is a pure sink: it has one image input, no Mask port and no
  output port. It is the only node type treated as an output.
* `Null` is a graph-routing helper drawn as a filled yellow circle with one
  input and one output. `Ctrl`+click a noodle to insert one at that point; the
  original connection is rerouted through the Null. It passes its input
  through unchanged and has no operator-specific parameters, so it is not
  listed in the tool shelf.
* Clicking or dragging on empty graph canvas clears the selection completely:
  no node stays selected until another one is picked. `Shift`+drag keeps the
  existing selection and adds whatever the marquee touches.
* `Ctrl+C` / `Ctrl+V` copy and paste graph nodes, following the Nuke model.
  The clipboard is internal to Noda and holds the selected nodes' knobs and
  the links between them; links to nodes outside the copied set are kept when
  those nodes still exist. Multi-node copies keep their relative layout and
  are centred on the graph cursor when pasted. Clicking the graph canvas also
  releases focus from any inspector text field, so these shortcuts keep working
  after a knob edit. `Alt+I`
  creates an **instance** of the selection: a separate tile with its own
  position, name and input wires, but with knobs shared with the source.
  Instances carry an amber **I** badge; the inspector names the master and
  offers **Detach** (Nuke's Declone). Editing the master or any instance
  updates the whole family in the same frame. Pasting always creates
  independent nodes, even when the source was an instance.
* Dragging any existing node onto a noodle while it is highlighted inserts it
  into that connection: `A -> B` becomes `A -> dropped -> B`. The dropped
  node's **Background** input receives `A` (its first image input on nodes
  without a Background socket), its output feeds `B`, and drops that would
  create a cycle are rejected. Nodes with no image input cannot be inserted,
  nor can a node whose Background socket is already occupied — Foreground is
  never used as the automatic entry.
* Shaking a single node rapidly left and right while dragging it pulls that
  node out of the chain but keeps it on the canvas: `A -> shaken -> B` becomes
  `A -> B`, and the shaken node is left unconnected with its inputs cleared.
  The source that survives is the node's pass-through input: **Background** on
  Merge/ZCompose/Lightwrap, and the first image input everywhere else.
  On a Merge, shaking therefore erases the Foreground and Mask noodles and
  splices Background straight through to the downstream node. A short
  **release to disconnect** hint appears once the gesture is recognised. The
  disconnection is refused — and the graph left untouched — when that
  pass-through input is empty, when there is no downstream link, when the node
  is a Viewer or Backdrop, or when the new connection would be invalid. The
  node stays selected, and multi-node drags and noodle-insertion drags are
  unaffected. This is a normal undoable project edit.
* Adding a tool while a node is selected wires the new node to that selection
  using the same rule: **Background** on Merge/ZCompose/Lightwrap, the
  first image input everywhere else. Foreground stays available for the
  element being comped, and source nodes such as FileIn remain unwired. If the
  selected node already feeds another node, the new node is inserted into that
  image connection — `A -> B` becomes `A -> new -> B` — instead of forming a
  parallel branch. When several image outputs exist, the first one in the
  graph is used; mask links are never repurposed. This applies to the shelf,
  the Add Tool menu and the `M` / `O` / `G` / `T` shortcuts.
* A newly created node is centred on the graph cursor. Shelf, Tools menu and
  shortcut creation use the last point where the pointer was over the node
  graph; the Add Tool menu uses the point that opened it. Before the pointer
  has entered the graph, nodes fall back to the canvas centre. When a node is
  selected and the new tool can be inserted, this placement rule is overridden:
  the new node is stacked under that selection, left edges aligned and
  **50 pixels** below its bottom edge, so it lands directly beneath the node it
  was spliced after. Source-only tools such as FileIn stay cursor-based.
* `Viewer` lives in the **Image** panel and passes its A input through unless
  comparison is enabled. Only Viewer nodes drive the Viewer window: new and
  re-opened projects always contain `Viewer1`, and selecting, adding or importing
  other nodes never changes what is displayed. Press `V` (or `V2`…`V9` for a
  numbered slot) to wire the selected node into that Viewer's A input, or
  double-click the node, use its right-click **Send to Viewer** entry, or press
  the **Viewer** toggle in the inspector. The node header has no Viewer button;
  the shortcut replaces it. **File Out** is a render sink and has no Viewer
  action: choose its upstream node if you want to inspect the frame before
  writing it. Adding a Viewer copies the pixels the
  current Viewer is showing into its A input and assigns the next free slot from
  1 to 9. Pressing `1`–`9` shows that numbered Viewer node; if the slot is empty,
  a Viewer is created from the current selection. Both buffers enter the top of
  the node as **A** and **B**; B and its source menu stay hidden until **Compare
  A/B** is enabled. The Viewer panel then shows A on the left and B on the right
  with a vertical split, like Natron's viewer — drag the dot on that line
  directly in the image, or use the wipe position field.
* Node input, output and mask ports are drawn at 1.5x their original size
  (clamped when zoomed far out), with grab areas sized to match.
* Selecting a **Transform** shows an on-screen gizmo even when the Viewer is
  displaying a different node; the selected node's name is drawn beside the
  handles so it is clear which transform is being edited. The centre crosshair
  is **Move**, the encircling ring is **Rotate**, the right and bottom squares
  are **Scale X/Y**, and the left
  square is uniform scale; each handle is labelled on the canvas. The painted
  overlay is deliberately small — half the earlier ring, handle and crosshair
  size — while the invisible grab areas stay generous. A left press **hooks
  the handle to the cursor**: until the button is released, the handle lands
  exactly where the pointer goes, with no damping, lag or catch-up. Move
  follows the pointer pixel for pixel, rotation follows its angle 1:1, and
  Scale puts the dragged square at the pointer's projection on its axis.
  Holding **Ctrl/Cmd** is the one opt-out: it eases 30% toward the pointer
  for fine placement. `Shift` makes an axis handle scale both axes. Dragging a handle
  writes the matching Transform parameters at the current frame, respecting
  animation and AutoKey, and releases an expression on that parameter.
  Translation is authored in project pixels and scaled with the
  renderer's preview resolution, so the picture does not jump when a proxy
  preview is replaced by the full render. The gizmo is redrawn from the live
  drag values and follows the same logical pixel scale. Once the gizmo appears
  the Viewer keeps the zoom it reached on that first frame, so edits no longer
  snap the image back to Fit; the wheel, pan, **Fit** and **1:1** controls still
  work normally.
* Animated parameters are evaluated per frame before a node renders. The
  renderer calls `Node::at_frame(frame)`, which bakes every keyed parameter
  into the clone used by the existing typed accessors, so all native and OFX
  operators see the same value for a given frame. The image cache key already
  includes the frame, so playback and range renders stay coherent.
* **Roto** is the only native mask node. It lives in the **Image** tool panel
  and generates a white matte for a downstream Mask input, but adds layered
  shapes, paint and planar tracking on top of the classic spline editor. A new
  Roto is **empty**: use **+ Bezier** in the inspector to add an empty open
  spline, **+ Rect** or **+ Ellipse** to seed geometry, or click in the viewer
  to start a spline. New spline and rectangle
  points are **linear corners** by default; press `Z` to smooth them. Ellipse
  points stay smooth so the shape remains round. Rectangles and ellipses also
  show a centre-based gizmo: the **blue circle** above the centre rotates the
  item, the **gold square** to its right scales it uniformly, and the **green
  diamond** below it moves the whole shape without editing its points. Closed
  Bezier outlines get the same centre-based circle/square/diamond gizmo as
  Rectangles and Ellipses; on first use the item's pivot is moved to that
  centre without moving the shape. Every visible vector shape also carries a
  small filled **mauve pivot dot** at its real pivot, including inherited
  parent and layer transforms; the active shape's dot is slightly larger. The
  gizmo cross stays on the bounding-box centre until its first use, so the
  mauve dot is the reliable indicator when the two differ. The
  viewer overlay applies the active item's Translate/Rotate/Scale, so parameter
  edits move the on-screen spline as well as the rendered mask. The spline has
  **green on-curve points**, **yellow tangent handles** and a **red opaque
  boundary**.
  Feathering is **off by default**, so there is no dotted burgundy outer edge
  and no red normal handle until it is enabled with the **Enable Feather**
  switch in the active-shape controls. Clicking an empty Roto in the viewer
  seeds an **open** shape item: each click extends the chain and the first
  point is ringed once there are enough points to close. An open spline is
  only a guide and cuts no mask; click the first point again to close the loop
  and make it mask downstream.   Once closed, further clicks insert into the
  nearest segment, and **right-clicking a green point removes it** — the
  outline and handles are rebuilt from the remaining points just like insertion
  in reverse. Drag a green point to move it, drag a yellow handle to
  bend the curve (`Alt` breaks symmetry), or, with feathering enabled, drag
  the red tip to adjust that point's feather. Click a
  green point to select it, drag on empty viewer space with the **Layers**
  tool to box-select every point inside the rubber band (`Shift`-drag also
  works), and `Shift`-click further points to add or remove them one by one.
  Dragging one of the selected points moves the whole selection by the same
  delta; dragging a tangent or feather tip still edits only that point. In the
  **Layers** tab, items and layer groups are listed newest first, so the top
  row is the foreground over the rows below it. The first checkbox is
  **Visible** and the second is **Locked**;
  neither commits geometry. The adjacent combine menu (`Over`, `Add`,
  `Subtract`, `Multiply`, `Screen`, `Max`, `Min`) controls how that item merges
  with items below it, so a second shape can carve the first one out by choosing
  **Subtract**. Pan
  by dragging outside the image. `C` collapses
  selected handles into linear corners and `Z` restores smooth positions;
  both follow **AutoKey**. The
  overlay also appears when a downstream node is selected: if its Mask input
  comes from a Roto node, the mask stays editable over the viewer result.
  Every vertex exposes **X**, **Y** and **Feather** as animation channels,
  **K** keys every point, and the inspector's **Animate Points** button turns
  AutoKey on. Keys with different vertex counts interpolate shared points and
  carry extra ones through. **Feather Width** is the item's global softness in
  output pixels; a point's own **Feather** adds local width. Both values are
  kept but ignored while **Enable Feather** is off. Old projects with an
  existing softness or point falloff enable the switch automatically on load.
  Rectangle and Ellipse use the first and third points as opposite corners.
  The rasteriser
  samples the Bezier path into a signed-distance field and feathers outward,
  so the spline interior stays solid white. Old polygon masks load as smooth
  splines with Catmull-Rom tangents.

  The inspector is a layered **Items** tree rather than a flat parameter list.
  Shapes can be grouped by **Layer**, added as **Bezier**, **Rectangle** or
  **Ellipse**, selected, duplicated, hidden, locked and removed; render order
  follows the tree. The active shape exposes **Enable Feather** and a **Width**
  slider; when the switch is off the stored width stays dormant. Each item has
  **Opacity**, **Colour**, **Feather**, five
  **Fall-off** ramps (Linear, PLinear, Ease-in, Ease-out, Smooth), **Invert**,
  compositing **Operator** (Over/Add/Subtract/Multiply/Screen/Max/Min),
  **Lifetime** (All/Single/From Start/To End/Custom) and a normalised
  **Translate/Rotate/Scale/Pivot** transform. Node output can be **Alpha**
  (Natron Roto's default white matte) or **RGBA**, with **Mix** and an
  **Overlay Color** for the viewer. **Motion Blur** re-evaluates keyed points
  at subframe times using **Samples**, **Shutter** and **Shutter Offset**.

  Roto also has a **Source** input and a Natron-style paint toolbar with
  **Layers/Brush/Clone/Reveal** tool tabs. The **Brush** tab has an **Eraser**
  checkbox that switches that same tool between painting circular soft stamps
  and erasing brush strokes. Every viewer drag creates its own stroke item,
  so strokes stack like layers with the newest one on top and a numbered
  label (`Brush 1`, `Brush 2`, …). Strokes are sampled in full-resolution
  normalised coordinates; **Size**, **Hardness**, **Spacing**, **Stroke
  Opacity**, **Build Up** and pressure toggles are per-stroke knobs, and item
  colour/operator/lifetime remain editable after painting. Each stroke row has
  **Visible**, **Locked** and a third **Use** checkbox: unticking it hides and
  disables that stroke, and disabled strokes cannot be erased. Several strokes
  may stay ticked at once; erasing affects only enabled brush strokes. Eraser
  stamps never punch a hole in the source plate, vector shapes, disabled
  brush strokes, Clone or Reveal passes. Brush stamps use a true radial
  falloff: full opacity inside the hardness radius, then a smooth fade to the
  outer edge. Drag on the viewer to lay down stamps; the toolbar's size knob
  and AutoKey use the same keying path as shapes.
  **Reveal** samples the Source clip at the stroke's **Time Offset** with its
  own Translate/Rotate/Scale/Center/Filter/Black Outside settings, so a clean
  plate can be pulled from another frame. Reveal has its own **Eraser**
  checkbox: it paints a separate modifier pass that removes only Reveal
  strokes, leaving Brush strokes and the plate untouched. Unticking a Reveal
  stroke's **Use** box hides and protects it from erasing. Clone and Reveal both
  need a clip on Roto's **Source** input; the inspector warns when that input is
  empty, because an unconnected Source has no pixels to sample. **Clone** now follows the Nuke-style
  workflow: click points around the zone to replace and click the first point
  to close the selection, then use **Translate** and **Center** in source-image
  pixels (both unbounded — the useful range depends on the plate), plus Rotate,
  Scale and Time Offset, to choose which   source pixels fill that zone. Values
  are stored as fractions of the plate so older comps keep their look. The
  node-level Clone panel drives the active
  clone item directly and item edits mirror back to the node, so both panels
  stay in sync. The inspector groups these knobs under **Layers**, **Brush**,
  **Clone** and **Reveal** tabs; only the active tab is shown, and the Eraser
  checkbox lives inside both Brush and Reveal. In Brush and Reveal paint/erase
  modes the native cursor is replaced by a drawn brush or eraser over the viewer.
  Viewer points are mapped through the downstream Transform/Merge chain, so a
  selection drawn over the comp still lands on the matching pixels of a Roto
  plate with a different format; old projects are converted once on load.
  Brush-stamp Clone layers from older projects still render. Enabling
  **Track Paint** with a **Tracker Node** name — or with **Auto Tracker**, which
  picks the first 2D/Planar Tracker in the graph — applies that tracker's map at
  the current frame to vector points and paint stamps, letting a stroke follow
  a planar-tracked surface. **Edge Snap** (0–1) pulls each new stamp onto the
  nearest strong luminance edge within a radius derived from brush size; 0
  keeps the original freehand behaviour, and a flat plate has no edge to snap
  to. Comp-node layers and true tablet-pressure input are still outside the
  native implementation.

  The Roto inspector now uses the same foldable **drawers** as 3D Camera:
  **Items**, **Planar Track**, the paint-tool section, **Active Item**,
  **Transform** and **Output & Motion Blur** each have a triangle and a faint
  title, keep their open/closed state per node, and explain themselves in a
  tooltip. The **Layers** tab's **Items** drawer shows the stack as shallow
  cards inside a bounded window: the frontmost layer comes first, carries a
  three-card stack glyph and an accent edge, and later layers are indented
  until a vertical scrollbar appears when they no longer fit. Each layer card
  names its item count and its FRONT/BACK position; each item row keeps its
  Visible, Locked and Use boxes and its operator menu, while its tooltip
  carries the stored item number, layer position, opacity, operator and flags.
  The add/duplicate/remove buttons and the drawer titles have tooltips too.
  Layer rows are flat containers: there is no longer a layer-to-layer parent
  menu. Instead, every Bezier, Rectangle or Circle row has a **Parent** menu on
  its right. Choosing another shape in the same layer indents the child and
  makes it inherit the ancestor shape chain's transform; the row order still
  decides blend order, so parenting never changes which item composites over
  which. Brush, Clone and Reveal strokes are not parent candidates. Self-parenting,
  unknown references, cross-layer links and cycles are rejected or repaired on
  load, and renaming a parent updates its children. The layer's **TF** transform
  still moves everything inside that layer. Each shape row also has a compact
  colour swatch to the right of its **Parent** menu. It sets the shape's RGB
  tint in the item table; the matte alpha is never scaled by that colour, so
  opacity and keying remain authoritative.

  A Roto item's **Rotate** now turns in square pixels instead of raw 0–1 image
  coordinates. On a non-square frame the old convention sheared the shape as
  it rotated (a 39° turn on a 16:9 plate changed point-to-point distances by
  about a third); rotation now preserves the matte's proportions and the
  viewer overlay matches the renderer. The centre gizmo follows the same
  rule: its blue rotate handle sits directly above the pivot, its gold scale
  handle directly to its right, and its green translate handle directly below,
  all at a fixed screen-space radius, so the cross does not stretch or skew as
  the item turns. Hit-testing uses the same computed geometry as painting, so
  the first click lands on the handle that was drawn. The mauve pivot dots are
  painted after the spline and handles so the stored pivot stays readable even
  when it sits on a point. Dragging the translate handle writes the shape's
  Translate knobs and therefore moves parented children with the parent shape.
  Existing projects with rotated items are read with the new
  convention and may need their Rotate value re-trimmed once.

  Rectangle and Ellipse items now rasterise the full transformed point path
  instead of reconstructing an axis-aligned box from two corners. Rotation and
  non-uniform scale therefore keep their shape exactly like Beziers; only the
  legacy two-point rectangle/ellipse form remains analytic.

  The first line of the Roto inspector is now a **Format** selector.
  **Project** keeps the historical project-size output, **Input** makes the
  node render at the connected Source clip's exact size (so an 8K roto stays
  8K inside a 2K comp), and **Custom** exposes **W** and **H** fields and fits
  the Source, including Clone/Reveal offset frames, into that authored size.
  Planar tracker mapping follows the same output format. Width and Height
  accept 1–16384 px and scale with the interaction proxy like other authored
  sizes.

  Older projects containing **DrawMask** nodes are migrated on load: each one
  becomes a Roto with the same shape, softness, inversion, animated points and
  Mask link. DrawMask is no longer offered in the tool shelf or Add Tool menu.
* **WizaM** is an Image-category brush matte tool. Paint **Foreground** and
  **Background** strokes directly on the viewer; each frame keeps its own
  stroke table. The renderer fits deterministic Gaussian colour models to the
  strokes, runs a bounded-resolution graph cut, then softens the matte with
  colour posteriors and an edge-aware guided filter. Nothing is downloaded and
  no AI model is bundled. **Iterations**, **Working Size**, **Foreground
  Balance** and **Edge Detail** tune the segmentation; **Feather** and **Matte
  Gamma** tune the output. **Propagate** warps a matte painted on **Source
  Frame** into frames with no strokes using block matching, then re-cuts it
  against the new plate. The inspector offers per-frame and global stroke
  clearing; script class names `WizaM`, `Wiza M`, `WizMask`, `RotoBrush` and
  `MagicMask` all resolve to it. This is V1 on `roto-paint-brush`: it is
  intentionally local and model-free, so fast occlusion changes may still need
  extra strokes or a closer reference frame.
* **Text** is an Image generator with a multiline **Text** editor in the
  inspector — press Enter for a new line. Its **Font** list is built from every
  face installed on the machine (Windows, macOS and Linux font directories are
  scanned, including `.ttc` collections), with bundled Eurofurence first as the
  guaranteed fallback; **…** also loads a font file directly. Indexing runs in
  the background at startup, so opening a Text node never freezes the UI: the
  bundled face is usable immediately and the dropdown shows *Scanning installed
  fonts…* until system faces are ready. The chosen face
  is saved as a path-based selector, so an OS font update cannot silently
  change the typeface. Glyphs are placed from fontdue's true baseline metrics
  with kerning, so lowercase letters, descenders and punctuation share one
  baseline. **Align** (Left / Center / Right, anchored to **Position**),
  **Bold** and **Underline**
  toggles, pixel **Size**, letter **Spacing**, **Line Spacing**, **Shear** in
  degrees, a global **Scale** multiplier, straight **Color** and a normalised
  **Position**. The rasteriser uses fontdue and feeds the same premultiplied
  float image pipeline as every other generator. **Content** can
  be *Custom*, *Timecode* or *Frames*: the latter two append the generated value
  to whatever you typed in **Text**, so prefixes such as `TC ` or `Frame ` are
  composed into the result. A custom template can mix static copy and live
  time with `{tc}` (SMPTE `HH:MM:SS:FF`), `{frame}` and `{frame:04}` (zero-padded).
  **Frame Offset** shifts the evaluated frame and **TC Start** sets which frame
  reads `00:00:00:00`. Timecode is non-drop and uses the project FPS.
* **Switch** (Layer) recreates Natron's selector: it starts with inputs `0` and
  `1`, and **+ Input** / **− Input** add or remove slots without an upper limit.
  Its **Input** parameter is the zero-based source index and can be keyed —
  keys are evaluated *stepwise*, so the picture changes exactly on the keyed
  frame without interpolation. Numbered ports are spread across the top of the
  node. The console command `inputs Switch1 99` sets the slot count too.
* **Ramp** now interpolates between normalised **Start** and **End** points
  instead of a single angle. Select a Ramp node to drag those handles directly
  in the viewer; old projects with an Angle parameter are converted on load.
* **Merge** replaces the old Over node (old project files still load) and
  offers 18 modes: Porter-Duff Over, In, Out, Atop, Xor, plus Plus, Minus,
  Multiply, Screen, Overlay, Darken, Lighten, Difference, Exclusion, Hard Light,
  Soft Light, Color Dodge and Color Burn. Blend modes use premultiplied W3C
  compositing maths.
* **MultiMerge** is the same compositor with up to ten foreground/matte pairs.
  BG enters from the top, `FG0`…`FG9` stack down the left side like a 3D Scene's
  objects, and each numbered `Mask0`…`Mask9` sits on the right. FGs use Merge's
  yellow port colour and mattes use its blue one. Every FG has its own
  **Blend**, **Opacity**, **Mask Channel** and **Invert Mask** controls. Its
  paired matte is applied to that FG before FG0 merges over BG, FG1 over that
  result, and so on. There is no extra global Mask socket: `Mask0` is already
  the first matte. Wiring an FG leaves a fresh spare pair, and the inspector's
  `+ FG` / `− FG` buttons control how many FG drawers are shown.
* Eleven Natron-style native tools are in the shelf and the Add Tool menu,
  simplified to Noda's float, premultiplied `Value`/`Param` model:
  * **Transform** (Transform) is the single move/rotate/scale operator.
    **Translate X/Y**, **Scale X/Y**, **Rotate** and the **Centre X/Y** pivot
    are combined in one resample, with an optional **Wrap Edges** mode. Old
    Move2D, Rotate and Scale nodes migrate to Transform on load, keeping their
    links, values and keys; Scale's X/Y become Scale X/Y. Script commands and
    class names from those operators now create a Transform. While the node is
    selected, the labelled Move/Rotate/Scale gizmo can be dragged directly on
    the Viewer image even if another node is being displayed.
  * **CornerPin** (Transform) warps the image through four corner positions.
    Selecting the node shows those four points on the Viewer as a gizmo without
    the planar tracker's grid; dragging a point writes its Top/Right/Bottom/Left
    parameter. The inspector sliders use a fine units-per-pixel rate, so the
    image handles remain the primary control.
  * **Crop** (Transform) insets Left/Top/Right/Bottom with Softness, optional
    Reformat Output and Black Outside. While those values are being edited the
    viewer shows a light grey guide of the new crop limits; it fades once the
    controls are quiet.
  * **Reformat** (Transform) uses a **Preset** menu — Custom, 480p, 576p, 720p,
    1440p, FHD, 2K, UHD, 4K and 8K — to fill **Width** and **Height**, or those
    two numeric fields stay custom. There are no format sliders and no Scale
    mode. **Type** is last: Project, Box, Width, Height, Fit, Fill or Distort
    chooses how the source aspect is fitted into the declared format. Force
    This Shape pads/crops to the exact declared format for aspect-preserving
    modes.
  * **Erode** (Filter) applies a rectangular Erode/Dilate kernel to the alpha
    channel only, leaving RGB untouched. Size X/Y, Iterations, Clamp/Black
    boundary, Unpremultiply and Mix are available; Unpremultiply preserves the
    straight colour while the matte changes.
  * **ZCompose** (Layer) sorts Foreground against Background by Alpha, Red,
    Green, Blue, Luminance or a generated **Z Pass** sidecar, with Far Is
    Front, Softness and Mix.
  * **Defocus** (Filter) now takes a dedicated **Z** input. With **Use Z Buffer**
    enabled it reads depth from Alpha/Red/Green/Blue/Luminance or a named **Z
    Pass** sidecar channel; **Focus Depth**, **Focus Range**, **Near Blur**,
    **Far Blur** and **Far Is Front** set a per-pixel blur radius, so the focal
    plane stays sharp while nearer/farther areas soften independently. With no
    Z input connected it falls back to the original uniform soft blur. The
    depth socket is captioned **Z** on the node in the graph, not a generic IN.
  * **ColorLookup** (Color) now has a Natron-style parameter-panel curve editor.
    Pick **master**, **red**, **green**, **blue** or **alpha** in the left list,
    then click the graph to add a point, drag any point — including both
    endpoints — to reshape its Source and Target, or right-click an interior
    point to remove it. Endpoint source positions are saved with the curve: a
    right endpoint moved towards the middle clips the curve to its target above
    that source, and a left endpoint moved inwards clips below it. Points can
    never cross their neighbours. The plot is inset from the
    panel border so the ramp does not touch the edge. New points are **Bezier**
    by default; the **Point** selector switches the selected point between
    Bezier and Linear. The plot shows the colour ramp (or RGB/Luminance
    background), a green grid, and every enabled curve at once;
    **Source**/**Target** numerically edit the selected point. Range min/max,
    per-channel M/R/G/B/A enable buttons, **Reset**, **Set Master/RGB/RGBA/A**,
    Master Curve Mode, Luminance Math, black/white clamps, (Un)premultiply and
    Mix are all live. Bezier segments use monotone tangents so lifted midtones
    never overshoot, and old black/mid/white or two-number curve JSON loads as
    Bezier automatically.
  * **FrameHold** (Layer) follows Natron's time hold: **First Frame** (script
    alias `firstFrame`) and **Increment**. With Increment `0` one frame is held
    forever; positive or negative values hold every n-th frame before or after
    the reference. The control keeps its existing `frame` key on disk.
  * **ContactSheet** (Image) recreates Natron's tiled contact sheet. It starts
    with one clip socket; each completed connection appends a fresh spare
    socket, so EXR AOVs can be wired in one at a time and are tiled in input
    order. Each clip supplies either the current frame or a relative/absolute
    **Frame Range**. **Resolution**, **Columns / Rows**, **Gap**,
    **Center in Cell**, per-axis row/column order and the selectable
    **Selection Input/Frame** parameters are exposed. **Row Order** defaults to
    **TopBottom**, so the first clip starts at the top of the sheet. **Resolution**
    accepts up to 32768 px and the grid up to 64 rows, so a tall AOV review
    sheet is not clipped by the usual 4K limit. Each tile
    carries a small translucent badge in the lower-left corner. When the
    inputs are named nodes, the badge shows the **channel name** — generated
    AOV managers use their EXR layer name and File In shows `RGBA` — instead
    of the one-based input number used by unnamed/manual sheets. Multi-frame
    sheets append the frame number. Labels are rasterised with the bundled
    font, shrink to fit the cell and are cached per name. The badge is baked
    into the rendered image, so it appears
    in the Viewer and in headless renders. Tiles are
    scaled without changing aspect ratio. Click selection in the viewer is not
    implemented; the selection parameters are scriptable and animatable.

    A sheet with two tiles or more is **built incrementally when it feeds the
    Viewer directly**: one tile is rendered per frame, so the sheet fills in
    cell by cell while the viewer shows a `CONTACT SHEET Building` card with a
    `done/total` bar, the same card used for the 3D Camera solve. Sources land
    in the renderer cache as they arrive, so the final cached render is cheap.
    Any graph edit, frame change or format change restarts the build; a sheet
    sitting under another operator uses the normal synchronous render.
  * **Retime** (Transform) follows Natron's time remap: **Reverse Input**, an
    animatable **Speed** integrated from the source range start, and an
    editable normalized **Warp Curve** whose default is the identity line.
    **Filter** offers None/Nearest/Linear; Noda's None behaves like Nearest
    because its renderer requests integer frames. Drag curve points in the
    inspector, click empty space to add one, and use Remove point for values
    beyond the two endpoints. Warp points can be switched to Bezier and given
    Roto-style tangent handles.
  * **EdgeDetect** (Filter) computes gradient magnitude like Natron's CImg
    node. **Filter** selects Simple, Sobel, Rotation Invariant or one of the
    pre-blurred Gaussian/Box/Triangle/Quadratic variants; Quasi-Gaussian uses
    Noda's Gaussian pre-blur as an approximation. **Multi-Channel** combines
    RGBA gradients as Separate, RMS, Max or the Di Zenzo tensor norm.
    **Blur Size**, **Erode Size**, Non-Maxima Suppression, Unpremultiply and
    Mix extend the result; the universal Mask input/invert remains available.
  * **Depth Map Generator** (`DepthMap`, Filter) generates a relative Z depth
    plate from its input image or movie frame. The default in-house procedural
    provider needs no model or runtime; the optional ONNX provider is
    recommended for photographic depth, with Depth Anything V2 Small as the
    preferred learned model. See [Depth Map Generator](#depth-map-generator)
    for controls and the Z-channel convention.
  * **Normal Map Generator** (`NormalMap`, Filter) generates a tangent-space
    normal plate from a height source using Sobel or Scharr slopes. It is fully
    native and needs no model. See [Normal Map Generator](#normal-map-generator)
    and `Comps/NormalMapDemo.noda`.
  * **Relight2D** (`Relight2D`, Color) adds a subtle exposure-like relight to
    a beauty plate using a normal map, a depth pass and a cyan border lamp
    dragged in the viewer. See [Relight2D](#relight2d) and
    `Comps/Relight2DDemo.noda`.
  * **Relight3D** (`Relight3D`, 3D) is a Nuke-style relight driven by a real
    3D camera and Normal, Z and Position passes. Connect a `3D Camera` or a
    `3D Scene` carrying a camera to its **Camera** socket, then wire the AOVs
    from `RaytraceRender` nodes. Up to four world-space point or directional
    lights are edited directly in the inspector.
  * **Precomp** (Image) references an external `.noda` project, like Natron's
    Precomp references a `.ntp`. With **Pre-Render** off (or no **Rendered
    Sequence** path), it loads **Project File** and renders **Output Node**, or
    the subproject's Viewer when the id is `0`. Circular references are
    rejected. With a sequence path, `####` / `%04d` frame placeholders select
    a pre-rendered image; **First/Last** and **On Error** choose previous, next,
    nearest, black or a hard error. No imagery is written by this node.
  * **Channels Manager** (Color) routes named channels from one or two inputs.
    R/G/B/A each have a dropdown listing `A.Color.*`, `B.Color.*`, constants
    `0`/`1`, and every named EXR layer channel found on either input. **Set
    GBA From R** links G/B/A to the layer chosen for R. With **Output Layer**
    at `Color.RGBA`, those four selectors produce the result. Choosing any
    named EXR layer instead extracts that layer to the visible RGBA plane —
    Noda has one viewer plane, so the layer is also kept in the sidecar map for
    downstream uses of Channels Manager. The `A.`/`B.` prefix on the R selector
    chooses the source clip, so no separate layer-input control is needed;
    single-channel layers such as Depth.Z become grey. Named UV layers default
    to the 3DS Max/Maya convention `U=R, V=G, W=B, A=A` (blue is zero when no
    W plane exists). **UV Mapping** can instead select `UVA`, which displays
    the three-plane pass as `R=A, G=U, B=V, A=A`; this is how the supplied
    reference UV pass is viewed. **Output Components** selects RGBA/RGB/Alpha.
    **Output Alpha State** is `Premultiplied`, `Straight` or `Opaque`: set it to
    `Straight` when constructing RGBA with `A = Zero` from the colour of a JPG,
    otherwise the Viewer and compositing nodes divide RGB by alpha and the
    colour disappears. The state travels with the image through colour, blur,
    warp and transform nodes; compositing nodes convert straight inputs at
    their own boundary. `Premult` / `Unpremult` with `By = None` change only
    this state. Older projects with index-based channels or a grouped
    EXR Layer picker migrate to these named selectors automatically. The former
    tool name `Shuffle` remains accepted in scripts and old project files as a
    compatibility alias.
  * **Grade** (Color) applies Natron-style black/white points, lift/gain,
    multiply, offset and gamma, with Reverse, clamps and Mix. Each colour
    control has a single **All** slider that shifts R, G and B together
    without flattening their differences, plus a colour square that opens a
    popup with direct R/G/B numeric entry. Grade is RGB-only: the image's alpha
    passes through unchanged, including through Mix and Strength. The popup has
    no 0–1 clamp: values
    can be typed beyond the slider range for linear 32-bit work. The master
    slider spans 0..4 (or -2..4 for lift/offset).
    Every Grade swatch also has a **Pick** button: it arms the viewer eyedropper,
    switches the cursor to a crosshair, and the next left-click samples that
    pixel into the chosen parameter. A left-drag instead draws a region and
    samples its average colour. Sampled RGB is un-premultiplied and clamped
    to the parameter's range; **Esc** or a right-click in the viewer cancels.
    Grade swatches preview stored scene-linear values through the sRGB display
    transfer, so a sampled midtone stays a visible grey instead of appearing
    black; HDR values are clamped only for that preview.
  * **RGB-only colour operators.** Add, Brightness, ContrastLum, ContrastRGB,
    Gamma, Invert, Fade, Compress, Clamp, Adjust HSV, Color Correct, ColorSpace,
    Grade and Saturation leave the incoming alpha untouched. Fade blends only
    its RGB towards the fade colour, and Grade's controls are RGB-only.
  * **FilmLook** (Filter) is a native film-emulation node with **Clean**, **Warm**,
    **Cool**, **Noir** and **Bleach** stock buttons in the inspector. The
    controls cover **Grain** (RMS granularity, correlation radius, colour,
    seed, tone response), **Halation**
    (amount, size, threshold, colour), **Bleach Bypass**, **Gate Weave** in
    pixels with speed and seed, **Vignette** with start/softness/aspect,
    **Dust & Hairs** with size and seed, and a **Tint** colour with strength.
    The **LUT** section can enable a `.cube` file with a browse button and a
    live **LUT Mix**. Noda parses the published Adobe `.cube` format itself —
    1D and 3D tables, `DOMAIN_MIN`, `DOMAIN_MAX` and `LUT_1D_INPUT_RANGE`, with
    trilinear sampling for 3D — so no third-party LUT library or licence is
    involved. `assets/filmlook-warm.cube` is a supplied 9³ warm sample. Script
    names are `FilmLook` and `Film Look`; every control is animatable and keeps
    the usual Strength, Mask and Mix behaviour. Grain is now a deterministic
    zero-mean field with unit-RMS normalisation: radius 0 is white noise,
    larger radii correlate neighbouring samples, and Tone Response reduces
    grain in highlights while leaving shadows and midtones intact.
  * **Premult** / **Unpremult** (Layer) multiply/divide RGB by Alpha, Red,
    Green or Blue with optional Clamp.
  * **Lightwrap** (Key) adds a blurred background halo outside the foreground
    matte with Wrap Size, Edge Spread, Softness, Background Gain, Mix and
    Add/Screen blend.
  All twelve keep the usual Strength and Mask behaviour where applicable and
  are created by script with their class names, including "Color Lookup",
  "Frame Hold" and "Z compose".
* Six further Natron-style tools are also native:
  * **ColorSuppress** (Color) removes Red/Green/Blue or Cyan/Magenta/Yellow
    tints, with Output Image/Alpha/Image and Alpha, Preserve Luminance, a
    selectable luminance formula and Mix. Alpha mode extracts the amount of
    colour removed as a matte.
  * **Saturation** (Color) scales colour around Rec. 709, Rec. 2020, ACES AP0,
    ACES AP1, CCIR 601, Average or Max luminance, with black/white clamps and
    Mix.
  * **Adjust HSV** (Color) offsets Hue in degrees and scales Saturation and
    Value by `1 + control`. Value is unbounded, so the user decides how far to
    push RGB above display white for HDR/float compositing. Values below `-1`
    still give black. Older projects adopt the unbounded range on load without
    changing their saved knob values. It now carries a slider over −1…2 that
    only writes back when it is moved, so a typed HDR value is not pulled into
    the window. Hue is drawn with a colour strip directly above its slider:
    left to right is the rotation the control applies, −180° puts red on cyan,
    the middle is no shift, and +180° lands on cyan again — both ends share a
    colour because a half turn either way is the same hue. The redundant
    **HueCurves** node was retired: old projects load its nodes as **Adjust HSV**,
    carrying over hue, converting saturation and gain to the additive offsets
    and mapping the old Mix to the universal Strength.
  * **IDistort** (Filter) takes **Input** and **UV** clips and samples the
    source at pixel offsets from selectable U/V/Alpha channels, with UV
    Offset/Scale, optional UV unpremultiply, Nearest/Bilinear sampling, Clamp,
    Black Outside and Mix.
  * **DirectionalBlur** (Filter) motion-blurs along a translate/rotate/scale/
    skew path with Amount, Center, Invert, Box/Triangle weighting, Samples,
    Centered and Fading.
  * **Godray** (Filter) averages up to 2^Steps scaled copies around Center with
    From/To colours, per-channel Gamma and an optional Max instead of the
    average. A scale above 1 creates crepuscular rays from bright pixels.
  * **Soften** (Filter) blends towards a size-based blurred copy to reduce
    local Laplacian contrast, with Quasi-Gaussian/Gaussian/Box/Triangle/
    Quadratic kernel choices and optional unpremultiply.
  * **Normalize** (Filter) is the Blender-style depth normalizer. It finds the
    minimum and maximum of a scalar channel, maps them to 0 and 1, and clamps
    the result. **Value From** defaults to **Z Pass**, so a Blender `Depth`
    sidecar is read directly; it also accepts Alpha/Red/Green/Blue/Luminance.
    **Range** defaults to 10000 like Blender, so near-infinite depth samples
    outside the range are ignored by the reduction and clamp to 0 or 1.
  Script aliases include "Color Suppress", "Directional Blur", "GodRays" and
  "DirBlur"; all six keep the universal Strength and Mask behaviour.
* The warp batch adds these native tools:
  * **GridWarp** (Filter) uses a Fusion-style red Catmull-Rom mesh over the
    viewer. Select the node to edit the grid: drag any point, including points
    outside the image, to reshape the deformation. Grid points animate like
    mask points: enable **AutoKey** before dragging, or use **Key Grid** / `K`
    to insert a key for the whole mesh at the current frame. Right-click the
    viewer grid and use **Animation** to open the expression editor, set a key,
    or clear the expression. The former Wiggle and Wave preset buttons are no
    longer exposed here: procedural wobble and wave deformation now live in the
    new **Deform** node, while GridWarp stays a hand-editable mesh. Legacy point
    expressions still evaluate, but they are clamped with the same per-cell
    excursion limit so an old Wiggle expression cannot fold neighbouring cells
    into each other. The viewer overlay shows the
    evaluated result after the same per-cell clamp the renderer uses, so a
    light wiggle can no longer display a crossed-over grid while the plate
    renders cleanly. **Columns** and **Rows** (2–16) bilinearly resample the
    existing mesh, so enlarging a coarse or flat grid no longer collapses its
    interior points, and **Reset Grid** restores a flat lattice. Collapsed or
    mismatched meshes found in saved projects are repaired to a flat lattice
    on load; saved points that sit further than 0.6 of a cell from their
    authored lattice position are clamped back on load as well.
    Rendering inverts the same smooth grid the viewer draws, using a
    capped-resolution inverse field so full-size plates stay responsive.
    **Clamp Source** and **Mix** are available as usual. Pixels outside the
    deformed mesh are transparent, even for an opaque JPG source; mesh coverage
    is carried through the inverse field and multiplied into premultiplied
    alpha. The inverse solve now verifies that each destination pixel maps back
    onto the warped cell before assigning coverage; a pixel outside the mesh no
    longer inherits a clamped edge UV and appears as a stretched border.
    `Mix = 0` still returns the untouched input plate. Upstream alpha is
    respected: a **Channels Manager** set to `Alpha = Zero` erases coverage
    before GridWarp sees the image. Use `A.Color.A` or `One` for that channel
    when the goal is a warped plate with transparent borders. Animated point
    values are also sanitised: non-finite or runaway points fall back to their
    authored lattice position, with an added per-cell excursion limit that
    keeps a bad expression from folding neighbouring cells into each other.
  * **HeatDistortion** (Filter) displaces pixels with two evolving 3D value
    noise fields. **Amplitude** is in source pixels; **Scale**, **Octaves** and
    **Seed** shape the turbulence. **Evolution** is applied per frame, and the
    **Direction** menu offers Omni/Up/Down/Left/Right. Clamp Source and Mix
    complete the control set, and all parameters can be keyed normally.
  * **Deform** (Filter) gathers four procedural deformers in one node with one
    tab per method. **Heat Distortion** reuses the noise warp with its own
    Amplitude/Scale/Octaves/Seed/Evolution/Direction controls. **IDistort** takes
    **Input** and **UV** clips and reads U/V/Alpha from the UV image with offset,
    scale, unpremultiply, Nearest/Bilinear filtering, Clamp and Black Outside.
    **Wobble** produces the smooth irregular Fusion-style warp with Jaggedness,
    Phase, X/Y Scale, Random Seed, Strength, Wobble and Speed; the internal
    wobble strength is separate from the node's universal Strength. **Wave**
    offers **Linear** (Both/X/Y axis) and **Circular** radial waves with
    Amplitude, Cycles, Speed, Phase, Centre and Wavelength. Clamp Source and Mix
    are shared by every tab, and every control is animatable.
  * **LensDistorsion** (Filter) is a native Natron/Nuke-style lens warp.
    **Direction** selects **Distort** (apply the lens) or **Undistort** (remove
    it). **K1** and **K2** are the radial denominator coefficients; with
    `x = source_x − centre_x` and `r² = x² + y²`, the closed-form map is
    `xu = x / (1 + (k1 + k2·r²)·r² + ay·x²)` and
    `yu = y / (1 + (k1 + k2·r²)·r² + ax·y²)`, in units of half the largest
    image dimension — the same convention as Natron's LensDistortion.
    **Distortion Center**, **Asymmetric** and **Squeeze** add decentred and
    anamorphic lenses; the transform center is solved numerically for
    Undistort. **Output Mode** produces either the warped **Image** or an
    **STMap** whose R/G channels hold the normalised source UVs, ready for a
    downstream **STMap**. The generated map uses Natron's bottom-left V
    convention, so it drops straight into the new node. Nearest/Bilinear
    sampling, Black Outside and Mix follow the other warps, every control is
    animatable, and scripts accept both `LensDistorsion` and Natron's
    `LensDistortion` spelling.
  * **STMap** (Transform) is a native Natron-style UV remap with **UV**, **Source**
    and **Mask** inputs. U and V are read from the UV clip's **Red/Green** by
    default (other RGBA channels and constants `0`/`1` are available) and are
    transformed as `(uv − UV Offset) × UV Scale`. **V Origin** selects
    **Bottom (Natron)** — the default, where `(0,0)` is the lower-left of
    Source — or **Top (Noda)** for maps generated with an image-space origin.
    **Wrap U/V** offer Clamp, Repeat and Mirror; **Unpremultiply UV** divides
    by the selected **Alpha Channel** (zero-alpha UVs produce transparent
    black). Nearest/Bilinear sampling, Black Outside, Clamp Output, Unpremultiply
    and Mix match the other warps. The output takes the UV clip's resolution,
    and Source supplies both the sampled pixels and the baseline used by Mix,
    Strength and Mask. For fast animated lens work, set LensDistorsion's
    **Output Mode** to **STMap**, connect it to **UV**, connect the footage to
    **Source**, and enable **FrameHold** on the map branch if the lens controls
    are static. The supplied `assets/STMap.png` is wired to the shelf; scripts
    accept `STMap` and `ST Map`.
  * **Noise** (Image) is static: it has no built-in time axis or Animate toggle.
    Its **Scale**, **Octaves**, **Seed** and **Monochrome** parameters are
    keyable like every other control, so a moving pattern is made by keying
    those parameters rather than by advancing a hidden third noise dimension.
* **Custools** are Noda's native reusable custom tools, saved as `.custools`
  files. Use **Edit > Save selection as Custool...** or the node right-click
  menu to turn the selected nodes into a tool definition: an internal graph,
  one injected **Input** socket and a set of exposed controls. The selection
  is replaced by a single **Custools** instance while external image, mask and
  downstream links are preserved. The **Custools** shelf tab and the Add Tool
  menu scan `<project>/custools`, `custools` in the current folder and
  `%APPDATA%\Noda\custools`; definitions are validated and versioned before
  they appear. Exposed controls live under **Custool · <node>** groups and keep
  their values, keys and expressions when a tool definition is edited or
  reloaded. At render time only the artist-editable state crosses into the
  internal native knobs, and circular tool references are rejected. Script
  aliases are `Custools`, `Custool`, `Custom Tool` and `CustomTools`. The name
  deliberately avoids other vendors' terminology.
* 32-bit float inputs stay `f32`: no extra transfer conversion is applied to
  float TIFF/EXR samples. OpenEXR is read natively, including multilayer files;
  channel names are layer-qualified (for example `depth.Z`). `FileIn` loads the
  first RGB layer for display and keeps every qualified float channel in the
  image's sidecar map. Blender-style EXRs whose packed names already repeat
  the layer prefix (`ViewLayer.Combined.R`) are normalised instead of being
  double-qualified, so their Combined/AOV layers import and appear correctly
  in Channels Manager's per-channel dropdowns. In a downstream **Channels
  Manager**, either
  choose the layer from **Output Layer** to extract it directly (the `A.`/`B.`
  prefix on R selects the clip), or select `A.<layer>.R` / `B.<layer>.R` with
  **Set GBA From R** enabled while Output Layer stays `Color.RGBA`. Layer names
  with spaces and lowercase Blender/Cryptomatte leaves such as
  `View Layer.CryptoObject00.r` are accepted; single-plane AOVs become grey
  with opaque alpha. UV layers extract as `U=R, V=G, W=B, A=A` by default
  (blue is zero without W); the Channels Manager **UV Mapping** control can
  switch to `UVA`, which displays `A=R, U=G, V=B, A=A`. Channels Managers
  generated from a UV layer by the File In **AOV** button start in `UVA`.
  Individual AOV channels can be mapped separately too.
  When a **File In** points at an EXR still or sequence, its inspector shows an
  **AOV** button: it creates one Channels Manager per logical EXR layer,
  connects each to that File In, places them 80 px to its right in a vertical
  stack, and names them from the layer in the file. A generated node whose
  layer contains named `U` and `V` planes is set to the `UVA` display so the
  UV pass reads correctly straight away; every other pass uses the `UVWA`
  default. The setting stays editable on the node. The legacy FileIn
  **Channel** parameter is ignored on load, so old projects
  keep working without doing extraction in the reader.
  The same button now also builds an AOV review board: a **ContactSheet** is
  connected to the File In (the beauty/RGBA tile) and to every generated
  Channels Manager, then File In, all passes and the sheet are wrapped in one
  Backdrop labelled from the source node. The sheet is always **1920 px wide
  with three 640 px columns**, so each thumbnail is at least 630 px wide; its
  height is `640 × ceil(tiles / 3)`, so a 39-tile EXR produces a
  `1920 × 8320` image. The grid has no gap and tiles are centred in their
  cells, and each tile is badged with its channel name (`RGBA` for the source
  tile, the EXR layer name for every generated pass). This is deliberately a
  tall inspection image, not a delivery format:
  it makes the content of every EXR channel comparable at a glance. The viewer
  lays out the sheet at this authored resolution, not at the upstream plate's
  format, so the tiles keep their proportions. The first
  63 AOVs are linked (the ContactSheet socket limit); the status bar reports
  any extra layers left unlinked.
* **Cryptomatte** (Key) turns EXR Cryptomatte passes into a compositable matte.
  Connect the `FileIn` holding the EXR to its **Input**, or set **EXR Override**
  if the AOVs live in a different file. The inspector reads the header's
  `cryptomatte/<key>/name`, `hash`, `conversion` and `manifest` attributes (or a
  `manif_file` sidecar), lists every set and its manifest names with buttons for
  **All** / **Clear**, and stores the chosen names in **Objects**. Raw eight-digit
  hex IDs are accepted too, separated by `;` or `,`. **View Mode** defaults to
  **Combined**, which colours every ID with a stable hash so the pass is
  visible as soon as the node is connected, even with no selection. Channel
  discovery accepts the three common component spellings — uppercase `.R`,
  lowercase `.r`, and the Psyop/Fusion/Aether words `.red`, `.green`, `.blue`,
  `.alpha` — so an EXR written by another application needs no conversion.
  **Pick**
  turns the viewer cursor into a crosshair: clicking an object resolves its ID
  against the manifest, adds its name to **Objects** and switches to **Matte**
  so the picked matte is visible immediately; **Esc** or a right-click cancels.
  Switching to **Matte** sums coverage for the selected
  IDs across `00/01/…` rank pairs and applies **Threshold**, **Gain** and
  **Invert** before the usual **Strength** and **Mask**. Its output is a
  premultiplied white matte, so it can feed KeyMix, Merge masks or any other
  Mask slot. `crypto NodeName` in the script console lists the available sets,
  ranks and manifest IDs.
* **ChromaKey** (Key) keys a screen by colour distance, with **Key Colour**,
  **Tolerance**, **Softness** and **Spill Suppress**. Distance is measured in
  chromaticity (RGB with Rec. 709 luminance removed), so lighting changes and
  neutral or dark subject colours are not mistaken for the screen. The output
  is a premultiplied foreground matte (0 on the key colour, 1 on the subject);
  **Spill Suppress** removes excess of the key's dominant channel (green for a
  green screen, blue for a blue screen). **Key Colour** has a
  **Pick** button: the viewer cursor becomes a crosshair, a left-click samples
  one source pixel, and a left-drag draws a rectangle and sets the swatch to
  the average straight colour of every pixel inside it. Sampled values are
  clamped to the parameter range, respect AutoKey, and **Esc** or a right-click
  in the viewer cancels the picker. Proxy images are sampled at their own
  resolution but mapped through the displayed full-resolution frame, so the
  result matches the region the user drew.
* **Speck** (Key) is a native IBK-style clean-plate keyer for green or blue
  screens, implemented with PIK controls and conventions.
  Connect the screen plate to **Fg**; the optional denoised plate on **PFg**
  drives the key independently of the output colour. **C** takes a clean plate
  (or the output of a colour-based clean-plate generator), **Bg** feeds fine
  edge matching, and **InM** / **OutM** are the holdout and garbage mattes.
  The universal **Mask** slot remains last.
  **Screen Type** selects C-Green, C-Blue or a picked colour; choosing
  C-Green or C-Blue also sets **Screen Colour** to green or blue, while Pick
  keeps the sampled colour and ignores **C**, as PIK does. **Screen Colour**
  has the same viewer **Pick** button as ChromaKey. **Red Weight** and
  **Blue/Green Weight** tune the screen-difference matte, **Alpha Bias**
  normalises a colour cast, and **Clip Black** / **Clip White** trim it.
  **Screen Subtraction** despills using either **Alpha Bias** or a separate
  **Despill Bias**. **Screen Replace** and **Inside Replace** can restore None,
  Source, Hard Color or Soft Color only where **Clip Black/White** or the
  inside mask raised the matte, so an opaque subject keeps its own colour.
  **No Key** applies the
  despill and masks to an existing source alpha without pulling a new key,
  and **Source Alpha** can add that alpha to the inside mask for multipass
  work. **Use Bg Luminance** / **Use Bg Chroma** bias edge colour using the
  chosen **Colorspace**, and **Output Mode** selects Source, Source Alpha,
  Clean Plate, Screen Matte, Inside Mask, Outside Mask, Combined Matte, Status,
  Intermediate, Premultiplied, Unpremultiplied or Composite. The script names
  `Speck`, `Special Keyer` and `PIK` all create this node. In the node graph,
  Speck is drawn taller and its sockets are named `Fg`, `PFg`, `C`, `Bg`,
  `InM`, `OutM` and `Mask` so each entry stays readable.
* **SpeckColor** (Key) is the companion PIKColor-style clean-plate generator.
  Connect the same screen plate used for Speck's **PFg** to its **Source** and
  feed its output into Speck's **C**. The optional **InM** input takes the same
  holdout/core matte as Speck; the universal **Mask** slot stays last.
  **Screen Type** selects Green or Blue. **Darks** and **Lights** grade the
  source so only the screen's shades remain and the foreground is blacked out;
  **Size** controls the colour spread used to fill the cleared area. **Erode**
  shrinks the screen coverage before that fill to remove foreground edge tint,
  **Patch Black** widens the fill to replace black holes with screen colour,
  **Filter** switches between the spread and the unblurred graded plate, and
  **Level** scales the final RGB. The intended workflow is top-to-bottom: set
  Screen Type, Darks/Lights, then Erode, Patch Black and Level. The script
  names `SpeckColor` and `PIKColor` both create this node.
* **Tracking2D** (Transform) is a native point tracker following the Natron
  Tracker's viewer workflow. Connect footage to **Input** and drag points onto
  features; click empty image area to add another. Selecting the node shows its
  input branch so the handles sit on the footage being tracked. The viewer
  toolbar has `+` / `−` for tracks, **Pattern** and **Search** sizes as width ×
  height in source pixels (defaults **21×21** and **71×71**, like the
  reference), `◀` / `▶` for backward/forward analysis, **Clear** for the track
  keys, **Cancel** while an analysis is running, and AutoKey. The tracker's
  Parameter panel adds **Matchmover** and **Stabilizer**: each creates a
  **Transform** node on the graph with linear keys for X, Y, angle and X/Y scale
  over the track's frame range, pivoted on the reference marker centroid.
  A single Tracking 2D point can only solve translation, so rotation and scale
  stay at zero; add **two or more points on the same tracker** to export those
  channels. Two separate tracker nodes are not needed. The Planar Tracker
  always supplies four corners and can export rotation and scale directly.
  Matchmover follows the subject, so connect Text or another element to it and
  comp that over the plate; Stabilizer applies the inverse and is connected to
  the tracked footage automatically, with the viewer switched to it. The node
  name keeps the tracker on the first line and puts `Matchmover` or
  `Stabilizer` on the second. Transform applies scale and rotation around a
  centre before translation in one resample, so a shot that drifts *and*
  changes size is held in a single node.
  The overlay draws
  a small pattern box, a larger search-area box, the active `trackN` label, a
  `Frame N` marker, and a smooth spline through the keyed positions with a dot
  at every keyed frame. Each box has eight handles: drag a **corner** square to
  scale both dimensions together, or a **side** square to change just that
  width or height — a tall, narrow search can follow a vertical pan without
  scanning a needless horizontal band. The search box is always kept at least
  2 px larger than the pattern on both axes. The upper-left corner of the
  canvas shows a magnified view of the active search window, with the pattern
  box and crosshair over the current frame in the same style as Fusion's
  Tracker; it follows the active track and cannot be clicked through to edit
  the point underneath. Matching is genuinely pattern-based, not single-pixel:
  an RGB
  template sampled from the track's starting frame is searched again on every
  analysed frame. The search mirrors Natron's two paths: an exhaustive
  coarse-to-fine scan on an image pyramid, seeded like libmv's brute-force
  translation search, keeping the best few distinct peaks and refining each at
  full resolution before interpolating a subpixel parabola. It is centred on a
  constant-velocity prediction, the role of Natron's Kalman predictor, so a pan
  keeps the feature inside the window at any speed; and a match that fails its
  checks is retried with a window four times wider before the track is held, so
  a pan that stops dead or reverses recovers on the same frame instead of
  dying. Only the search box follows the last result, so the tracker does not
  drift into a new feature the way a previous-frame reference can.
  Two lock checks stop a near-duplicate from winning: a candidate must beat the
  best distinct alternative by **Match Margin**, and the winning patch must
  match the preceding frame when searched backwards. Search frames are blurred
  with the same **Pre-Blur** as the templates, so the score is no longer lower
  than the stored patch simply because pre-blur was enabled. A verified peak
  close to the velocity prediction can win an equal-score tie; an unverified
  peak triggers a search of the next distinct candidates before the hold action.
  **If Match Is Low**
  chooses what happens when a match falls below **Min Match** or fails a lock
  check: **Hold** keeps the last position, **Continue** accepts it, **Adapt**
  accepts it and re-samples the template, **Extrapolate** continues the last
  velocity, and **Stop** ends the analysis. **Hold** is the default: the old
  default of **Adapt** let a wrong patch replace the reference and destroyed
  the track for the rest of the shot, so it now only re-samples from a
  plausible match and old projects are migrated to **Hold** on load.
  **Min Match** defaults to 0.75 (old 0.35 projects are raised on load), close
  to EffectCraft's 80 % confidence threshold, so weak decoys cannot silently
  capture the track. Held frames are counted and reported in the status line,
  so a track that lost the feature is not mistaken for a wrong output mode.
  **Auto Track** seeds the tracker from the source image instead of requiring
  hand-placed points. **Auto Tracks** sets the maximum number of generated
  tracks (1-64, default 20) and **Auto Separation (px)** sets the minimum gap
  between candidates (default 24). Seeding uses the smaller eigenvalue of the
  local structure tensor, which favours corners and textured intersections and
  ignores flat or single-edge regions; candidates are suppressed deterministically
  by response and pixel distance, so the same frame always yields the same set.
  A flat or empty frame legitimately yields fewer tracks than requested.
  Pressing **Auto Track** replaces the current point list with those candidates
  and analyses **Both** directions from the current frame. After the two spans
  finish, each endpoint is tracked back to the reference frame and the round-trip
  error, match strength, held frames and stop events produce a per-track
  **confidence** in `[0, 1]`. The score appears in each `trackN` hover label and
  in the selected-track readout, and is written into the existing point keys
  without adding a curve-editor channel. A downstream **3D Camera Tracker**
  uses that confidence as the weight of the corresponding 2D observation, so
  weak tracks can still contribute but cannot dominate a camera solve; hand-made
  tracks keep neutral weight `1.0`. The behaviour is specified clean-room in
  `docs/cleanroom/spec-autotrack.md`.
  **Match Metric** offers the same four scores as Natron's TrackerPM:
  **SSD**, **SAD**, **NCC** and **ZNCC**. **ZNCC** is the default because real
  footage changes brightness; **SAD** is the reference tracker's own default and
  tolerates partial occlusion, **SSD** punishes a few badly matched pixels, and
  **NCC** is plain non-mean-removed correlation. Each metric has its own score
  scale, so **Min Match** may need adjusting after switching; SAD in particular
  saturates near a perfect match, which made the **Match Margin** test reject
  good matches on real footage, so older projects are moved to ZNCC on load. **Pre-Blur** is a
  real separable Gaussian in pixels (default **0.9**, range 0-10, matching
  Natron's `preBlurSigma`) rather than a box blur, so noise and codec blocking
  are suppressed without the axis-aligned ringing that can bias the peak.
  **Match Against** chooses the template source: **Reference Frame** keeps the
  fixed reference template and cannot drift, while **Previous Frame** re-samples
  it from the frame just analysed, which follows gradual lighting and
  deformation changes at the cost of the drift the reference tracker documents.
  **Prediction** defaults to 1: the search is centred on the last position plus
  the measured velocity, so the tracker keeps up with a pan instead of
  expecting the feature to stay within the search box. Lower it to 0 only for
  footage that jitters around a fixed position, where a velocity term can
  overshoot. Analysis runs on a
  background thread, reports progress in the viewer
  toolbar and status line, and can be cancelled. Each analysed frame is keyed
  into the live graph as soon as it arrives and the playhead follows the
  analysis, so the viewer and animation editors update while tracking rather
  than only at the end. Analysis runs at full project resolution, as Natron
  does, so a 21 px pattern keeps all 441 pixels instead of shrinking to 11x11
  at half resolution; the pyramid search makes the extra pixels cost far less
  than the pattern size suggests, and the pre-blur and pyramid are built across
  all cores. Movies stream through one FFmpeg process for the whole range
  instead of a fresh decode for every frame, while pixel pattern/search sizes
  are still interpreted against the intrinsic source resolution. Frame numbers
  are the clip's own: analysis seeks and decodes at the clip's rate rather than
  the project's, so the frames it measures are exactly the frames the viewer
  shows even when the two rates differ. **Output** starts on **None**, so
  adding and running a tracker never moves the plate by itself; the viewer also
  draws the boxes and motion path through the node's output transform, so they
  stay on the feature in every mode instead of sliding away from it. In **Path**
  mode the active track's offset
  drives image translation, which matchmoves an input element onto the
  subject; **Steady** applies the inverse to stabilise the shot.
  **Affine** and **Affine Steady** fit the chosen **Transform Model** over every
  marker with RANSAC outlier rejection and a refit on the inliers, mirroring the
  reference tracker's robust solve, then warp the image once instead of running
  scale, rotate and translate as three separate resamples. A marker that drifts
  or is occluded is rejected instead of bending the whole transform, and a fit
  that most markers disagree with degrades to translation rather than moving
  the frame on a bad model. **Transform Model** offers **Translation**,
  **Trans + Rot**, **Trans + Scale**, **Trans + Rot + Scale**, **Affine** and
  **Perspective**, the same list as Natron's motion models; a model that the
  available markers cannot support degrades automatically, so two markers still
  produce a similarity and collinear markers still produce something usable.
  Solving happens in pixels, so non-square formats do not distort rotation or
  scale.   **Remove Jitter** maps the live path onto a smoothed copy of itself,
  and **Add Jitter** pushes the feature further along its own high-frequency
  deviation; **Jitter Period** sets the averaging window, exactly as the
  reference's jitter period does. **None** keeps the tracks and their keys but
  passes the image through untouched, so a tracker can sit on the plate purely
  to drive other nodes. For
  matchmove, feed the element into the tracker and merge its output over the
  plate; for stabilisation, feed the plate into the tracker and use its output
  directly. **Set Ref** chooses the frame whose point positions represent the
  untracked image.
* **PlanarTracker** (Transform) tracks a surface rather than isolated points.
  Drag the four numbered corners in the viewer around a plane, then use the
  same track buttons. A grid of features inside the plane runs through the same
  matcher as the point tracker — same prediction, wide retry, lock checks and
  metrics — and the grid is fitted in pixel space with a robust RANSAC
  homography: low-confidence and outlying grid matches are rejected, the model
  degrades to similarity or translation when the data cannot support a
  projective fit, and each fitted corner is checked against the previous
  frame's corner before it is keyed. A corner that would jump farther than the
  search window allows holds the previous quad instead of being clamped to the
  file-format boundary. **Corner Pin** warps the image by that homography,
  **Stabilize** applies its inverse, and **Translate** uses only the plane's
  centroid motion. Corner keys can extend one frame beyond each image edge:
  grid features that leave the frame are extrapolated along their trajectory
  and excluded from the fit until they reappear, so a plane that is partly
  off-screen still gets its motion from the features that remain visible.
  With fewer than four visible features the fit degrades from homography to
  affine, similarity or single-point translation instead of freezing.
  New planar trackers default to **Track Only**: the plate passes through
  untouched while the corner homography still drives Roto's **Track Paint** and
  Transform exports. Choose **Corner Pin**, **Stabilize** or **Translate** only
  when the tracker itself should warp its image; saved projects keep their
  stored Output mode. **Patch Size (px)**, **Search Area (px)**, **Feature Grid**
  and **Min Match** control the analysis. Both trackers analyse the upstream
  branch at full project resolution on a background thread, stream each key
  back to the live graph so the viewer follows the playhead, and decode movies
  straight to that size. The status line shows progress and the viewer toolbar
  can cancel a long analysis. The resulting normalised keys render at full
  project resolution.

  Feature detection, pre-blur and each tracker's correlation search run on
  Rayon's shared thread pool inside that worker, so a dense analysis uses all
  CPU cores instead of one. A 300-tracker, 1080p seed + one analysed step
  measured about 0.6 s on a 24-core machine, versus about 4.2 s with one
  thread; the same point list stayed deterministic between runs and kept
  point order. Candidate patches reuse one buffer per tracker rather than
  allocating for every search position.

**Movie input:** use *File → Import Media…* to load MP4/H.264, MOV/ProRes,
AVI, MKV, WebM, MXF, MPEG-TS and related clips. It creates a `FileIn` node and
sets the project format, FPS and frame range from ffprobe. Adding a `FileIn`
from the tool menu or the node graph menu opens the same media browser for that
new node; cancelling keeps the empty node so the inspector's `…` button can be
used later. An existing `FileIn` node's `…` browse button also accepts movie
paths without changing project settings. Frames are converted through the same
sRGB-to-linear and premultiplication path as stills and cached with the other
file inputs. A frame index of zero is the clip's first frame at the project's
start frame; scrubbing and rendering both use the same decoder. If FFmpeg is
missing, the status line names the exact portable folders to use rather than
silently refusing the clip.

**OS drag & drop:** image and movie files can also be dragged straight from
Explorer/Finder into Noda. Dropping on a `FileIn` under the pointer, or on the
selected `FileIn`, fills that reader. Dropping elsewhere creates a `FileIn` at
the drop position. Numbered siblings are detected immediately and loaded as a
sequence with the project range; movies adopt the clip's format, FPS and range.
Several unrelated files create one reader each, while several frames from the
same numbered series collapse into one sequence. Non-media files are ignored.

Movie **playback** no longer restarts FFmpeg for every frame. The renderer
keeps one sequential decoder per clip and colour-flag combination, seeks once
to the requested frame, then streams up to 16 consecutive frames from that
process; the decoded frames land in the same bounded file cache. Playing
forward therefore reuses the decoder, and scrubbing backwards is answered from
the cache without restarting it. A random seek or a different premultiply /
linear setting opens a stream at the new frame. If ffprobe or the stream is
unavailable, playback falls back to the frame-accurate `select` decode, so no
installation requirement changes. Any playhead change rebuilds the viewer, so
movies, image sequences, animated parameters and tracker keys all update while
scrubbing or playing without reselecting a node. The viewer keeps its logical
size when a low-resolution proxy is swapped for a full-resolution render.

**Image sequences:** select the first numbered still with *File → Import
Media…*, or use the `…` browse button on a `FileIn` node. Noda inspects the
last digit run in that filename and its sibling files, then offers to load the
whole series. Confirming stores a **directory-qualified** `#` padding pattern
in **File** (for example `F:/plates/BG_########.exr`), enables **Image
Sequence**, records **First File**, **Last File**, **Frame Step** and
**Timeline Start**, and sets the project range to the detected span. A newly
imported sequence always starts at **frame 0** regardless of where the playhead
happened to be when the file was chosen; 609 files therefore occupy `0–608`.
New projects and the demo project also open on frame 0, with a frame range
starting at 0. The playhead advances through the real files; frames before or
after the range hold the first or last image. The Dope Sheet draws the FileIn
clip bar across **every loaded frame**, not just its keyframe extents, and
dragging that bar actually retimes the footage: the body moves **Timeline
Start**, the in point drops leading files and the out point drops trailing
files. The inspector's **Seq** button re-scans the path currently in **File** —
useful for a manually typed path, an older project, or after choosing **Single
image** and changing your mind; it reports in the status bar when there is no
numbered series to find. The normal browse and **Import Media…** workflows
already run this detection automatically, which is why the prompt usually
appears before you ever touch **Seq**. **Single image** declines the prompt
without changing the chosen still.

**Older projects:** an earlier build saved the detected sequence as a bare
filename (`BG_########.exr`) with no folder, so the sequence was found during
import but rendered nothing. On open, Noda looks for the first numbered file
beside the project and in nearby folders and relinks the pattern. If the
footage lives somewhere else, the status bar says so and you can reselect the
first frame with the `…` button; the corrected pattern then starts at frame 0.
Relinks are reported as load notes and are never written back until you save.

**FileIn format:** a `FileIn` renders at the source's own resolution instead of
being resampled into the project format. The viewer reports and frames that
intrinsic size — including when the source is larger than the default FHD
project — whether you view the node directly or through downstream `Viewer`,
`Null`, `Transform` or `Merge` nodes. Only nodes that actually generate
project-format pixels (such as Background or Reformat) follow the project
format. A still wired into the `IMG` socket of a `3D Camera` or `3D Projector`
is a viewing plate, not the composited image: the search for the intrinsic size
stops at the camera, so a `3D Scene` behind a camera reports the project format
even when the camera carries an 864 × 648 background. During a proxy preview the
decoded frame is downscaled for display like
every other node — on cache hits as well as first decode — and the cached
full-resolution pixels are reused for the final render. This keeps Translate
X/Y edits over footage stable from the first drag frame through the final
render, including when the full frame was cached before interaction started.

### Colour management

Noda has its own OpenColorIO-compatible engine. It reads `.ocio` files
directly and evaluates the transforms on the CPU; nothing links against the
OpenColorIO library, and no external tool is needed to view an ACES comp.

* **Bundled config.** `assets/ocio/cg-config-v4.0.0_aces-v2.0_ocio-v2.5.ocio`
  is the official CG config from OpenColorIO-Config-ACES v4.0.0 (BSD-3-Clause),
  compiled into the binary. Noda works out of the box with no config on disk.
  Point a comp at another config in **Project → Colour management**; the path
  is stored in the `.noda` file.
* **Viewer.** The **View:** menu in the viewer toolbar switches display device
  and view transform. `ACES 2.0 - SDR 100 nits (Rec.709)`, `Un-tone-mapped`,
  `Video (colorimetric)` and the P3/HDR variants are all driven by the config,
  not by compiled-in curves. While OCIO is on, the LUT and gamma controls are
  disabled because the view transform owns the encoding.
* **Defaults are a no-op.** A new comp uses `Linear Rec.709 (sRGB)` →
  `sRGB - Display` / `Un-tone-mapped`, which is exactly the sRGB encode Noda
  used before OCIO existed. Turning colour management on never shifts an
  existing comp; you only see a difference once you pick a tone-mapping view or
  a wider working space such as `ACEScg`.
* **Per-comp, not per-machine.** The working space, display, view and config
  path live in the composition, so a comp opened on another machine shows the
  same picture.
* **`ColorSpace` node.** Mode **OCIO** converts between two named colour spaces
  from the config (`ACEScg` → `ACEScct`, `sRGB Encoded Rec.709 (sRGB)` →
  `ACEScg`, and so on). The four legacy transfer-function modes stay available
  for existing comps. Spaces are stored by name, so a config that gains or
  loses entries cannot silently reinterpret a saved conversion.
* **Output.** Display-referred formats — PNG, TIFF, TGA, DPX and movies — go
  through the same transform the viewer uses, including Render Range. **EXR
  stays scene-linear**: baking a display transform into an EXR would destroy
  the render.
* **Headless.** `noda --project-render comp.noda <node> <frame> <scale> [view]`
  renders with the comp's colour management and writes the PNG through its
  display transform. The optional sixth argument overrides the view, so one comp
  can produce every comparison frame.
* **Fallback.** If the config cannot be read, the viewer keeps working on the
  built-in sRGB curve and Project Settings shows the reason. A comp never fails
  to open because of colour management.

The ACES 2.0 output transform is a numerical re-implementation of the published
specification: tone scale, the CAM16-derived JMh appearance model, chroma
compression and hue-dependent gamut compression. It is validated against
PyOpenColorIO 2.6 running the same config with optimisations disabled, and
matches to the byte across the full range; see
`evidence/q1/ocio/README.md`.

The GPU preview shader only knows the four transfer functions, so a
colour-managed comp uses the CPU display path. The float node chain is still
cached; only the display encode moves to the CPU. A full-HD ACES 2.0 encode
costs about 100 ms against 9 ms for the plain sRGB curve, which is why a baked
3D LUT is the natural follow-up.

### GPU preview

Noda has a **preview-only** GPU path for smoother interaction. The CPU
`Image { w, h, px: Vec<[f32; 4]> }` remains canonical: file/EXR/movie input,
tracking, export, OFX and the image cache are unchanged. The GPU path builds a
transient chain of float RGBA textures on eframe's existing `glow` context and
draws the final texture through an egui paint callback, avoiding a full-frame
`to_rgba8()` conversion and a fresh egui texture upload on every scrub.

* Enable it from **Viewers → GPU Preview (shader chain)**. The item is disabled
  with the reason on hover when there is no GL context or no float framebuffer
  support. The status bar shows `· GPU` while a GPU frame is displayed.
* Shader-backed nodes expose **Accelerate Preview** under **Performance** in
  the inspector, on by default. This is the per-node equivalent of Natron's
  "accelerated by GPU" style control: turning it off sends that node and its
  subtree through the CPU renderer. Supported nodes are Add, Brightness,
  ContrastLum, ContrastRGB, Gamma, Invert, Fade, Expand, Compress, Clamp,
  ColorCorrect, ColorSpace, Merge (Over), plus Null/Viewer pass-through
  and the Viewer A/B wipe.
* Any unsupported node, active Mask input, non-Over Merge mode, mismatched
  A/B sizes, oversized frame or GL error falls back to the canonical CPU image.
  The Natron-style tools above also use the CPU fallback until they get
  shaders. No readback is required for the GPU display path; the CPU image
  is still evaluated for the pixel probe, viewer overlays and export.
* Exposure, gamma/LUT and channel display are applied in the display shader
  with the same EV stops, linear-to-sRGB transform and gamma floor as
  `Image::to_rgba8()`. An OpenColorIO display transform cannot be evaluated in
  that shader, so colour-managed comps keep the CPU display path (see
  [Colour management](#colour-management)).
* GPU textures are intentionally transient and are deleted at the start of the
  next rebuild; they never enter the CPU LRU cache.

The `src/gpu` module is deliberately separate from `engine` and `ui`. It owns
only the `glow` 2D preview chain. The 3D scene renderer lives in `engine/scene`
and now has both the deterministic CPU scanline path and an opt-in offscreen
`wgpu` backend in `engine/scene/gpu.rs`; see [3D space](#3d-space). Neither GPU
path changes how 2D comps render or export today.

### OpenFX plugins

Noda includes a **minimal CPU OFX host**. It loads `.ofx` bundles,
calls `OfxSetHost` when present, implements the core property, image-effect,
parameter, memory, message, multi-thread, timeline, progress, parametric,
Interact and OpenGL stub suites, and drives the standard Describe →
DescribeInContext → CreateInstance → IsIdentity → Render → DestroyInstance
lifecycle. Unsupported suites now report as missing instead of returning a
fake all-OK suite that silently swallowed plugin calls.

Installed plugins appear under the **OFX** tool category and in the Tools menu.
The Tools → OFX submenu is a fixed-height scroll area, so all installed plugins
remain reachable even with several hundred bundles.
The OFX shelf has a filter and a **Group** selector: **Vendor** (default),
**Type** or **Flat**. Vendor folders are derived from the reverse-DNS plugin
identifier, so `fr.inria.openfx.*` appears under **Inria**, `net.sf.cimg.*` and
`eu.cimg.*` under **CImg**, and `net.fxarena.openfx.*` under **FXarena**. Type
folders use a coarse label/identifier heuristic (Input, Filter, Color, Key,
Text, Transform, Output, Other). Folders are collapsible and sorted by name.
Add a plugin to create an `Ofx` node:

* **Source** is mapped to the plugin's first non-output, non-mask clip.
* **Mask** is forwarded as the OFX `Mask` clip when the plugin defines one. In
  that case the universal post-node mask is skipped so soft edges are not
  applied twice. Plugins without a Mask clip use the normal universal mask.
* The plugin's typed parameters are discovered at node creation and exposed as
  ordinary Noda controls. Changing the plugin rebuilds that control
  list. Project files store the plugin identifier and each `ofx.<name>`
  parameter, so saved comps load even when a plugin is temporarily unavailable
  (the node renders as a missing image and logs the reason).
* OFX **Choice** parameters are sent as integer option indices, as the spec
  requires, even when the option labels look numeric (CorridorKey's Quality
  offers `512`, `1024` and `2048`). Sending the label string instead made such
  plugins read a pointer fragment as the index and abort. Numeric-looking
  labels are matched as labels before being parsed as indices, stale out-of-range
  values are clamped, and text values are resolved to a valid option index.
* OFX **push-button** parameters are drawn as buttons in the inspector. Noda
  creates a short-lived interactive instance and sends the standard
  Begin/InstanceChanged/End bracket with `OfxPropName`, which is how plugins
  such as Mocha Pro expose **Launch UI** actions. The host also advertises
  `OfxParamHostPropSupportsCustomInteract` and provides a real InteractSuite
  with property-set, redraw and buffer-swap callbacks; custom parameter
  interacts receive Describe/Create/Destroy lifecycle calls. Plugin-owned
  OpenGL drawing inside a Noda parameter widget is not implemented yet.
* Plugins are loaded once and stay loaded for the session; Describe is cached
  and reused across frames. Repeated Load/Unload cycles crash plugins with
  process-wide state such as CorridorKey's Python/CUDA runtime. All calls into
  a plugin are serialized because plugin globals are not thread-safe, so a
  UI-thread inspector read cannot interleave with a background render.
* OFX bottom-left image origins are converted to Noda's top-left rows.

The host is deliberately small: GPU/OpenGL effects, plugin-owned drawing inside
custom OFX parameter widgets, deep data and clip previews beyond
Source/Output/Mask are not implemented. The InteractSuite and custom-interact
lifecycle exist so plugins can initialise their UI state and push-button
actions can open plugin-owned windows, but the pixels of a custom parameter
interact are not rendered by Noda yet. The
OFX keyframe/animation suites are not exposed either, but Noda's own
parameter animation works on OFX controls: keyed values are baked before the
plugin's Render action is called. Effects requiring other missing features may
describe successfully but render a no-op or fail with an OFX status error in
the render log.

### Output formats

A `FileOut` node exposes **Format**, **Frame Rate** and a **File** path. It is
a terminal sink with only one image input: it has no Mask input and no Output
port. Its inspector carries the write trigger itself: **Render** writes the
current frame and **Range** writes the green in-point → red out-point selection
on the Timeline, both at the front of the action row, so the node does not
depend on remembering the Render menu. The separate project render range (B)
is no longer used by this button. Because the node forwards its input, it can
also be sent to the Viewer — that is the image it is about to write.

The inspector's **Render** and **Range** buttons target the FileOut being
edited, not just the first one in the graph. **Render** always writes the format
selected on the node. For a movie format it writes a numbered one-frame movie
(`Test.0018.mp4` next to `Test.mp4`) at the node's frame rate, so it cannot
overwrite the range clip while still producing the chosen codec. The status bar
names the file and codec it wrote and reminds you to use **Range** for the full
movie.

The File Out Format also controls the file extension. A newly created node
starts with `render/out.png`, but selecting EXR, TIFF, DPX or a movie format
now produces `out.0001.exr`, `out.0001.tif`, `out.0001.dpx`, etc. Numbered and
`%04d` paths take the same rule. The old behaviour kept `.png` in the filename
whatever the Format said, which made EXR and movie outputs look like PNGs.

Both buttons now run in the background and paint a `FILE OUT Rendering` card on
the viewer with the number of frames written, so a slow write is never mistaken
for a dead UI. Render progress takes priority over Camera Solve and Contact
Sheet cards while it is active.

File Out writes the resolution of the image entering the node, whatever the
project format says. A 4K `FileIn` plate in a 1080p project therefore exports
3840×2160, not FHD. For a movie, FFmpeg is opened lazily on the first rendered
frame and uses that frame's dimensions, so all later frames match the writer.
Use `Reformat` explicitly when a project-sized deliverable is wanted.

| Format | Extension | Encoding |
| --- | --- | --- |
| PNG · 8 bit | `.png` | Display-referred 8-bit; the comp's display transform, or sRGB when OCIO is off. |
| PNG · 16 bit | `.png` | Display-referred 16-bit RGBA, same transform. |
| TIFF · 8 bit | `.tif` | Display-referred 8-bit RGBA, same transform. |
| TIFF · 16 bit | `.tif` | Display-referred 16-bit RGBA, same transform. |
| TGA · 8 bit | `.tga` | Display-referred 8-bit RGBA, same transform. |
| EXR · 16 bit half | `.exr` | Linear **premultiplied** RGBA, four `f16` channels, lossless. |
| EXR · 32 bit float | `.exr` | Linear **premultiplied** RGBA, four `f32` channels, lossless. |
| DPX · 10 bit | `.dpx` | 10-bit RGB (`gbrp10le`) via FFmpeg. |
| MP4 · H.264 | `.mp4` | `libx264`, yuv420p, CRF 18 via FFmpeg. |
| MP4 · H.265 | `.mp4` | `libx265`, yuv420p, CRF 20, `hvc1` tag via FFmpeg. |
| MOV · ProRes 422 LT | `.mov` | `prores_ks` profile 1 via FFmpeg. |
| MOV · ProRes 422 HQ | `.mov` | `prores_ks` profile 3 via FFmpeg. |
| MOV · ProRes 4444 | `.mov` | `prores_ks` profile 4, 4:4:4 10-bit via FFmpeg. |
| MOV · Avid DNxHD | `.mov` | `dnxhd` at 185 Mbit/s, 4:2:2 10-bit via FFmpeg. |
| MOV · Qt RLE | `.mov` | `qtrle`, ARGB via FFmpeg. |

DNxHD only supports the frame sizes/rates defined by the Avid family; FFmpeg
reports an error for incompatible project formats.

Every display-referred format — PNG, TIFF, TGA, DPX and the movie codecs — is
written through the composition's colour management, so a render matches the
picture the viewer showed. **EXR is the exception on purpose:** it stays
scene-linear premultiplied float, because baking a display transform into an
EXR would destroy the render.

**Frame padding:** a run of `#` in the path is replaced by the frame number,
zero-padded to the number of hashes: `shot.####.png` → `shot.0012.png`,
`plate.##.exr` → `plate.07.exr`. `%04d` is accepted as an alias. With no padding
token, a four-digit frame number is inserted before the extension
(`out.png` → `out.0007.png`).

**Movies** are a single file: padding tokens are stripped and the extension is
set from the codec. Render Current writes a one-frame movie; Render Range starts
one encoder process and streams every frame into it, so ProRes/MP4 exports do
not create a sequence of clips.

FFmpeg is auto-detected from `PATH`, the `FFMPEG` environment variable, or the
usual Windows install directories. Set `FFMPEG=C:\path\to\ffmpeg.exe` if it is
installed somewhere unusual.

### Animation

Every parameter — Float, Integer, Bool, Enum, Colour, Vec2, Text, points,
file paths, selectors and Color Lookup curve JSON — can carry keyframes.
Keys store an exact frame, a typed value, an interpolation mode and optional
Bezier handles. Interpolation modes are **Constant** (step), **Linear**,
**Smooth** (ease in/out) and **Bezier** (cubic with editable outgoing/incoming
handles). New continuous keys are **Bezier** with horizontal, symmetric handles
(equal left/right length), so a freshly added key is already easy to reshape.
Discrete values (Text, Bool, Enum) hold on the keyed frame, so they step cleanly
even if an older key uses a blended mode. Values outside the key range hold the
first or last key by default; the right-click repeat presets can switch either
side to **Loop/Cycle** or **Ping-Pong**.

Bezier handles may travel past the key values. Dragging an outgoing handle
above the next key, or an incoming handle beyond the arriving segment, lets the
curve **overshoot** or **undershoot** instead of flattening at the key. The
incoming handle shapes the segment from the previous key, so dragging it also
switches that previous segment to Bezier. Automatic value scaling and `F`
framing include handle extremes, so the overshoot stays visible rather than
being clipped at the plot edge. Discrete values still step on their key frame.

The **Dope Sheet** and **Curve Editor** are tabs in the node view, beside
**Graph**. Their toolbar has a channel filter (`All`, `X/R`, `Y/G`, `Z/B`, `A`) so a single
scalar component can be isolated — useful for Vec2 positions, colours and
mask points. It has two views:

* **Dope Sheet** — one row per scalar channel of the selected node (for
  example `Colour · R`, or `Points P2 Y`), with tall rectangular keys on a
  frame ruler. A blue **clip bar** above each node shows its in/out span:
  drag the bar body to slip all of that node's keys, or drag either end to
  trim keys outside the new in/out point. When no node is selected, rows are
  collected from every parameter that already has keys.
* **Curve Editor** — a Fusion-style editor: a hierarchical channel tree and
  text filter on the left, and a single dark green gridded plot on the right
  with value labels, coloured curves, square keys, an orange playhead and
  orange guides on the selected key. Curve colours are fixed by axis: X/R is
  pure red, Y/G is pure green and Z/B is pure blue, including keys and Bezier
  handles. Scalar parameters named for an axis — `Translate X`, `Rotate Z`,
  `X Scale`, `radius_y`, … — use the same colours; parameters with no axis keep
  the neutral palette. Hover a key for an `x: frame, y: value`
  readout. Selecting a Bezier key reveals its two handles, which can be
  dragged to reshape the segment and therefore change the timing/rhythm
  between keys. Double-clicking the plot adds a key to the selected channel.
  Click a key to select it, or drag on empty plot space to marquee-select keys
  across channels. Press `A` with the pointer anywhere in the Curve Editor or
  Dope Sheet panel to select every visible key in that panel at once. Press `F`
  with the pointer in the Curve Editor panel to frame
  those keys in both time and value: the selected curve fills the plot across its width
  and height while the node and channel columns on the left stay fixed. The
  toolbar **Fit** button restores the normal frame range and per-channel value
  scaling.
  Both editors navigate like the Viewer and Node Graph: the **wheel zooms time
  about the pointer** (up to 5000 px/frame), **middle-drag pans** time and the
  row/value axis, and horizontal trackpad scrolling pans time. Framing now uses
  a 2% margin instead of three fixed frames, so even two adjacent keys expand
  across the plot.

Double-click a track to add a key at that frame/value. Click a key to select
it, drag to retime it (and change its value in the curve view), and right-click
to edit its exact value, change interpolation, apply a repeat preset, remove
that key, or clear that channel only. **Hold**, **Loop/Cycle** and **Ping-Pong**
apply before and after the key range together, so a looping animation repeats
in both directions. **Time scale**
multiplies the frame distance of every key in the selected channel around the
current frame: below `1x` compresses the timing, above `1x` stretches it,
without changing key values. The animation toolbar's `◀` and `▶` buttons step
to the previous/next key of the selected channel. **Key Selected** and the `K`
shortcut key the current frame on that selected channel only; `Shift+K` goes to
the previous key. The inspector header additionally has **Key All** and
**Clear Keys** for the whole node. The inspector shows a small
square next to each control in the parameter grid: filled with the animation
blue means a key exists at the current frame, a bright grey outline means the
parameter has keys elsewhere on the timeline, and a light grey outline marks a
control that is keyable but has no keys yet. Controls drawn by custom inspectors or
hidden from the grid — including GridWarp points, mask modes, output fps and
OFX selectors — get the same square in the **Expressions → Driven controls**
list when **Show all parameters** is enabled, so every stored parameter can be
keyed from the Inspector. Editing an animated control writes a key at that
frame; the displayed value is always the evaluated value for the current
frame. The parameter header and viewer overlay share an **AutoKey**
switch: with it on, editing any control — including hidden/special ones such
as output fps, mask modes, tracker buttons, cryptomatte selections, Color
Lookup curves and the OFX plugin selector — creates its first key too.
Turning AutoKey off does not stop auto-keying parameters that already have
keys. Text and other discrete values show in the Dope Sheet but have no
meaningful curve to draw in the Curve Editor.

Clicking a parameter's **name** in the inspector resets that single parameter
to its default. The name highlights in orange on hover and flashes orange after
the click. This is the per-parameter equivalent of the **Reset** button at the
bottom of the panel: it clears that parameter's keys and expression as well as
restoring its default value, so an animated or expression-driven control does
not immediately override the reset.

Inspector sliders release their drag on pointer-up. A late pointer-move frame
can no longer make the little handle keep changing the value after release.
Nodes with X/Y controls have a **Link X/Y** checkbox styled like the **Bypass**
checkbox in the node header. It sits in the value column of the drawer that
owns the pair — **Translate**, **Scale** and **Pivot** on Transform each get
their own — so linking a move never drags the scale with it. It covers vector
parameters such as **Translate**, **Scale** and **Center**, plus separate axis
pairs whose keys share a prefix, including `x`/`y`, `size_x`/`size_y` on Erode,
and `scale_x`/`scale_y` / `center_x`/`center_y` on Transform. A pair whose
halves are not inside a drawer, such as Corner Pin's corners, keeps one
node-wide checkbox in the grey **Controls** row instead. Both float and
integer axes are supported. When enabled, dragging either axis moves both axes
by the same amount, clamped to the parameter range; keyed and expression-driven
axes are re-keyed accordingly. Unchecking it restores independent axis editing.
The placed 3D objects — 3D Camera, 3D Projector, 3D Card, 3D Text, 3D Light,
3D Model and 3D Particles — are the exception: their Translate and Rotate drawers
have no Link X/Y. Their Scale/Size drawer carries a **Lock Scale** checkbox
instead, also available in the 3D viewport toolbar. The lock makes the scale
slider and gizmo inert while leaving typed values editable.
**3D Model** alone adds **Uniform Scale** beside **Lock Scale**, in both the
Scale drawer and the 3D toolbar: when it is checked, editing any Scale X/Y/Z
field or dragging an axis handle in the 3D gizmo writes the same value to all
three axes. The square pivot handle always scales uniformly. Other 3D nodes keep
independent axes.
The link is a per-node, per-drawer UI preference for the current session and is
not written into the project file.

Every animated parameter also has `<` and `>` buttons to the right of its
name. They move the playhead to that parameter's previous or next key and
select the key in both animation editors; when the playhead is already on a
key, the arrows go to the strict neighbours rather than staying put. To type
an exact key value, right-click a key in the Dope Sheet or Curve Editor and
use the **Value** field in its context menu. It edits the selected scalar
channel (X/Y, R/G/B/A, or an individual mask-point component) without touching
interpolation or Bezier handles. The regular parameter row continues to edit
the evaluated value at the playhead.

Playback, scrubbing, single-frame renders and range renders all use the same
evaluator. Native operators and OFX plugins both receive baked parameter
values for the frame being rendered; the OFX keyframe/animation suites
themselves are not exposed.

### Project format

Projects are JSON, deliberately close to the Fusion convention that was
studied in the shipped text resources:

```json
{
  "name": "demo",
  "format": { "width": 1920, "height": 1080, "fps": 24.0, "start": 1, "end": 100 },
  "graph": {
    "nodes": [
      {
        "id": 1, "kind": "Blur", "name": "Blur1", "pos": [100.0, 100.0],
        "inputs": [null, null], "bypass": false,
        "params": [
          {
            "key": "radius", "label": "Radius",
            "value": { "t": "Float", "v": 12.0 },
            "min": 0.0, "max": 100.0, "step": 0.1,
            "options": [], "group": "", "keys": []
          }
        ]
      }
    ],
    "next_id": 2
  },
  "current_frame": 18, "viewer": 1, "selected": 1
}
```

Each node is `name = Class { Inputs = { … }, Params = { … } }` in spirit: typed
values, enum indices and upstream links by node id. A parameter's `keys` array
is optional; older projects without it load as static values. A key stores
`frame`, `value`, `interp`, and optional `out_handle` / `in_handle` offsets.
A parameter may also carry an optional `expression` string; older projects
without that field load unchanged.

Reusable tools are a separate format: a `.custools` file holds a versioned
`CustoolDefinition` with the private `graph`, its `output` node, declared
`inputs`, exposed control bindings, a name, description and category. A
`Custools` node in a `.noda` project stores only the tool path plus ordinary Noda
parameter values for the exposed controls; the definition stays external, so
editing the library updates every instance on reload. Saves are atomic and
keep a `.custools.bak` backup. Invalid or future-version files are refused
instead of silently altering the composition.

Project-level settings live in the inspector's **Project** tab (`B`), not in
the timeline toolbar. It edits the project name and save path, plus `format`:
the resolution preset offers HD 720p, FHD 1080p, DCI 2K, UHD 4K, DCI 4K and
UHD 8K; **Custom** keeps the current width/height, which can also be typed
directly. FPS is a menu of 24, 23.97, 25, 29.97, 30 and 60 fps, with **Custom**
for a typed rate; FileOut's movie frame rate uses the same menu. The In/Out
frame range (or a frame count) is editable there, and the current frame is
clamped to the range. A separate **Render range**
limit can write only part of the timeline without changing the project range;
it defaults to the whole timeline and is clamped to it. The timeline itself
only carries transport, the playhead and a read-only summary.

### Script console

```
help
ls
node Blur1
view Merge1
set Blur1.radius 24
set Merge1.opacity 0.5
connect Blur1 Merge1 0
disconnect Merge1 0
crypto Crypto1
print Merge1
frame 42
key Blur1.radius
key Blur1.radius 60
nokey Blur1.radius
nokey Blur1.radius all
expr Blur1.radius clamp(frame * 2, 1, 12)
expr Merge1.opacity Blur1.radius / 24
pexpr Blur1.radius min(frame * 2, 12)
noexpr Blur1.radius
language Python
nodes["Blur1"]["radius"] = frame * 0.5
print(node("Blur1")["radius"])
language Native
new
```

`view Name` wires that node into the active Viewer's A input instead of
displaying an arbitrary selected node. Float, colour and vector values are
printed with four decimal places. Stored samples stay full `f32`. `key`
captures the current (or supplied-frame) value into a keyframe; `nokey`
removes the key at the current frame, a given frame, or all of them. On an
animated parameter, `set` writes a key at the current frame, and `print
Node.param` shows the evaluated value with an `(animated)` suffix. `expr`
creates an expression in the currently selected language; `pexpr` always creates
a Python one. Both validate before storing and report the language and text in
`print`; `noexpr` removes either kind. The **Native / Python** selector in the
Script panel switches console mode. In Python mode every line runs against a
read-only parameter snapshot and changed dictionary entries are copied back:
`nodes["Blur1"]["radius"]` or `node("Blur1")["radius"]`. `:native <command>`
runs a single native command without switching modes.

### Parameter expressions

Noda offers two expression languages:

* **Native** — the compact language originally built into `src/script.rs`.
  It is not Python, Lua or JavaScript, and remains the default so existing
  projects and scripts keep working.
* **Python** — an embedded Python 3 expression, evaluated in-process through
  PyO3. This is the option most VFX pipelines expect. The expression is stored
  with its language, so a saved project reopens with the correct interpreter.

Right-click any value control in the inspector and choose **Edit Expression…**
to open the floating editor. Use the **Native / Python** selector at the top of
that window to switch languages. It evaluates while you type, shows the
resulting value at the current frame, and reports syntax or reference errors
before **Apply** is allowed. **Ctrl/⌘ + Enter** applies, **Clear** returns the
control to its stored literal value. A purple **ƒ** marks driven controls.
Custom inspectors and hidden controls are reachable through the **Expressions**
section at the bottom of the parameter panel; enable **Show all parameters**
there to drive any stored parameter, including Roto items, ColorLookup curves
and OFX knobs.

Both languages can read `frame`, `time` (seconds), `fps`, `width`, `height`,
`start`, `end`, and `value` / `base` (the parameter's stored, un-driven value).

**Native examples**

```text
clamp(frame * 0.5, 0, 10)
sin(time * 6.28318) * 0.5 + 0.5
if(Merge1.opacity > 0.5, 1, 0)
rgb(1, 0.5, 0, value)
vec(frame / 10, 0.5)
```

Native functions are `sin`, `cos`, `tan`, `abs`, `sqrt`, `floor`, `ceil`,
`round`, `min`, `max`, `pow`, `clamp`, `lerp`, `if`, `vec`, `rgb`, `point`,
`time`, `wiggle`, `loopOut`, `loopIn`, `loopOutDuration` and
`loopInDuration`; cross-node values use `Name.param`.

**Python examples**

```python
min(frame * 0.5, 10)
math.sin(time * 6.28318) * 0.5 + 0.5
node("Merge1")["opacity"] if frame > 20 else 0.0
(1.0, 0.5, 0.0, value)
(frame / 10, 0.5)
```

Python expressions have `nodes`, `node(name)` / `n(name)`, `thisnode` and the
standard `math` module. Lists and tuples coerce to Vec2, Colour or Points.
Python is case-sensitive, so use exact node and parameter names.
The same `wiggle`, `loopOut`, `loopIn`, `loopOutDuration` and
`loopInDuration` helpers are installed in Python scopes.

Runtime failures are structured rather than silent. A failing expression
reports `Python expression error: Node.Parameter at frame N: <cause> |
expression: ...` in the Script console, the expression editor and the render
status bar; rendering continues with the parameter's stored value for that
frame. Python is trusted in-process code: it has full process access, no
sandbox or allow-list is applied, and only projects whose expressions you trust
should be opened. Deterministic expressions — the built-in helpers, arithmetic,
`frame` and `time` — produce identical renders when the same frame is rendered
twice. Python code that reads clocks, randomness or external state is outside
that batch-repeatability guarantee.

### Animation presets

The expression editor has a **Presets** row with `Time`, `Cycle`, `Ping-pong`,
`Offset` and `Continue`. Clicking one replaces the editor text with a valid
snippet in the selected language, which can then be edited. The `wiggle()`
helper remains available to hand-written expressions. The
loop modes follow the familiar motion-graphics conventions also used by
Effect Craft's open-source JavaScript expression model, but Noda implements
them natively:

```text
wiggle(3, 10, 1, 0.5)       # deterministic noise on numeric controls
loopOut("cycle")            # repeat all keyframes after the last key
loopOut("pingpong")         # forwards, backwards, forwards ...
loopOut("offset")           # repeat and accumulate the end-to-start delta
loopOut("continue")         # continue the outgoing velocity linearly
loopIn("cycle")             # repeat before the first key
loopOutDuration("cycle", 0.5)
```

`loopOut(type, numKeyframes)` and `loopIn(type, numKeyframes)` accept `0` for
all keys or a positive count of keys to replay. The `Duration` variants take
seconds instead. Mode names are case-insensitive and accept `pingpong`,
`ping-pong` or `ping_pong`.

`wiggle(freq, amount, octaves, ampMult, t, seed)` adds deterministic,
property-seeded smooth noise to the stored value. Omitting `t` uses `time`
(seconds); omitting `seed` derives one from the node and parameter, so the same
control always wiggles the same way at a given frame. Vec2 and Colour values
wiggle their components independently; a Points mesh shares one smooth,
grid-index-shifted noise field across neighbouring points so the surface
deforms coherently and its falloff values are preserved. The former GridWarp
Wiggle and Wave preset buttons were removed: procedural deformation now belongs
to the **Deform** node. Older projects may still contain hand-written Wiggle or
Wave expressions on GridWarp points; they continue to evaluate, and the
evaluator still clamps runaway point meshes so an old expression cannot fold
neighbouring cells into each other. `time` / `time()` returns seconds on the
timeline.

Loop helpers read the **stored keyframes of the same parameter**; they do not
evaluate rendered image data or another layer's motion. The expression keeps
those keyframes and becomes inactive again when cleared.

Expressions override keys while active; keyframes are kept and become visible
again once the expression is cleared. Editing a control normally, sampling a
Grade colour with the viewer picker, or using `set` in the console releases the
expression. Self-reference or circular references between expression-driven
parameters are rejected as cycles — use `value` / `base` for the stored value.

### Depth Map Generator

**Depth Map Generator** (script name `DepthMap`) generates a monocular
relative-depth plate from a still or a movie frame, similar to the depth tools
found in Fusion and web compositors. It is meant to be used as a compositing
source: wire its grey output into **ZCompose** as the depth channel, connect it
to **Defocus**'s Z input to modulate blur, or pass its `Z` sidecar into the
**Normal Map Generator**.

New nodes deliberately use the in-house **Procedural** provider, so the
generator works immediately with no model, runtime, download or external
service. The optional **ONNX** provider provides the photographic result. Its
inference code is compiled into Noda, but the ONNX model and ONNX Runtime
shared library are **not** bundled or downloaded.

For photographic relative depth, choose **ONNX** with **Depth Anything V2
Small**. In a clean-room comparison against the supplied Fusion matte, DA2
Small reached Pearson correlation `0.9885` and mean absolute error `10.08`,
against `0.8310` / `86.32` for the procedural landscape matte. Procedural
remains the dependency-free artistic fallback, not the primary depth estimator
for plates that contain real photographic depth cues.

Provider controls:

* **Provider** — `Procedural` (default) or `ONNX`. The inspector hides the
  model/runtime controls on Procedural and the procedural cue controls on ONNX.
* **Method** — procedural cue: `Landscape` (default, separates sky, haze,
  ridges and foreground), `Shading` (works on stills), `Focus` (sharp regions
  read nearer) or `Motion` (block parallax against the previous frame; falls
  back to Shading on stills).
* **Detail** — 0–1 spatial scale for the procedural cue. Low values use broader
  smoothing; high values preserve finer variation.

Matte refinement controls are available to both providers. They are grouped so
the inspector only shows the active controls:

* **Adjust Map Levels** — enables **Near Limit** and **Gamma**. Near Limit is a
  black-point control (0–0.95, default 0.20); lower values brighten mid-grey
  areas. Gamma is a power curve (0.10–2.00, default 1.00); values below 1
  brighten the matte.
* **Postprocessing** — enables **Edge Blur** and **Contract / Expand**. Edge
  Blur is 0–16 px (default 0.75) and softens matte boundaries. Contract /
  Expand is −1…1 (default 0); negative values shrink bright regions and reduce
  halos, positive values grow them.
* All six controls are ordinary animatable parameters. The inspector hides
  Near Limit/Gamma and Edge Blur/Contract / Expand while their parent toggle is
  off, but the stored values and keys are preserved.

For a bright outdoor landscape, `Landscape` with **Adjust Map Levels** on,
**Near Limit** 0.10 and **Gamma** 0.90 gives a dark sky, mid-grey ridges and a
bright foreground close to a conventional depth matte. Keep **Postprocessing**
off unless edge contraction is needed; strong contraction can remove ridge
detail. Normalization uses robust 2%–98% percentiles so a sun or a few bright
pixels cannot flatten the whole plane.

The frame cache key includes provider, method, detail, model key and every
matte refinement control, so switching modes or levels never reuses a stale
plane. `Comps/ProceduralDepthDemo.noda` is a self-contained
`Ramp → Depth Map Generator → Viewer` example.

When **Provider** is `ONNX`, the recommended model is **Depth Anything V2
Small** ONNX, Apache-2.0. The Base, Large and Giant weights are non-commercial
and are deliberately not used. Any
ONNX export with a `[1,3,H,W]` float input and a single depth output with the
last two dimensions as height/width should work; a `predicted_depth` output is
preferred but not required.

For the ONNX provider, set the two paths in the inspector, or use environment
variables:

* **Model (.onnx)** — `NODA_DEPTH_MODEL`. Auto-discovery prefers the canonical
  DA2 Small export names, starting with `depth_anything_v2_vits.onnx`,
  followed by `depth_anything_v2_small.onnx`, `depth-anything-v2-small.onnx`,
  `Depth-Anything-V2-Small.onnx` and `da2_small.onnx`. It also accepts another
  filename containing `depth` or `da2`. The search covers the executable
  folder, `models/` next to it, nested `Depth-Anything-V2-Small/` folders, and
  the same locations under the working directory.
* **ONNX Runtime** — `NODA_ONNX_RUNTIME` or `ORT_DYLIB_PATH`. Auto-discovery
  looks for `onnxruntime.dll` (`libonnxruntime.so` / `.dylib` on other
  platforms) next to the executable, in `lib/` and `runtime/` next to it, and
  in the working directory and its `lib/` folder. The runtime is loaded
  dynamically; ONNX Runtime binds one library per process, so the first one
  found wins.

On Windows, `tools/Install-DepthMap.cmd` installs both files on demand without
administrator rights. It downloads the Apache-2.0 DA2 Small ONNX pair and the
MIT-licensed ONNX Runtime DLL into a writable folder next to `noda.exe`, or
into `%LOCALAPPDATA%\Noda\DepthMap` when the application folder is read-only,
then writes a `Noda-Depth.cmd` launcher that exports the two paths. Run
`Install-DepthMap.cmd /check` to preview the paths without downloading,
`/user` to force the per-user folder, or `/force` to refresh the files. Neither
the model nor the runtime is bundled with Noda.

Controls:

* **Working Size (px)** — ONNX only. Longest model edge, rounded up to multiples
  of 14. `518` matches the reference model; smaller values are faster and softer.
* **Cache Frames** — keep completed depth planes for scrubbing. The cache is
  bounded to 48 frames per node and is cleared when a project is opened.
* **Invert Depth** — on by default. Depth Anything predicts larger values for
  nearer pixels; Noda's ZCompose treats smaller values as nearer. Turn it off
  to keep the model's native polarity.
* **Normalize Range** — scale the relative estimate to 0..1 per frame. With it
  off, the unbounded estimate is compressed with `v / (1 + v)`.
* **Smooth (px)** — separable box blur, 0–16 px, before the final clamp.
* **Output** — `Depth` (greyscale), `Depth Colour` (false-colour ramp) or
  `Pass Through` (original RGB with depth only in the sidecar channel).
* **Write Z Channel** — store the result as a `Z` sidecar channel. Set
  ZCompose's **Depth From** to `Z Pass`, or Defocus's **Depth From** to
  `Z Pass`, to read it directly; the Normal Map Generator's **Height From: Z
  Pass** uses the same channel. EXR output writes `Z` alongside RGBA so another
  application can reuse it without another inference pass.
* **Mix** — universal strength inside the node; the inspector's own **Strength**
  still blends the whole node against its input and also blends the Z channel.

Procedural estimation is deterministic and CPU-only; Landscape, Shading and
Focus work on single frames, while Motion fetches the previous frame only for
that cue. ONNX
inference also runs on CPU and takes roughly one to three seconds per frame at
the default size. The frame cache is what makes playback and scrubbing usable;
turn it off only when memory is tight. For ONNX, a missing model or runtime is
reported in the status log and renders a black depth plane rather than
crashing.

### Normal Map Generator

**Normal Map Generator** (script name `NormalMap`) is the native counterpart:
it turns a height source into a tangent-space normal plate entirely inside
Noda, with no model, download or external application. It is a real compositing
node, so its RGB output can be merged, keyed, written to disk or fed into any
other tool. **Relight2D** consumes this plate directly as its normal source.
`Comps/NormalMapDemo.noda` is a self-contained example:
`Ramp → Normal Map Generator → Viewer`.

**Height From** selects the source: Luminance (brightness, the browser-tool
default), Red, Green, Blue, Alpha, or **Z Pass** to use a depth sidecar. For a
portrait-like normal from a photograph, generate the depth first and choose
`Z Pass`:

`FileIn → Depth Map Generator → Normal Map Generator (Height From: Z Pass) → FileOut`

Feeding an already-finished normal map back into the generator produces an
almost flat result, because a normal plate's luminance is already nearly
uniform. RGB channels are decoded to display space before measurement, matching
how the source image looks in the viewer.

Controls follow the familiar browser generator:

* **Method** — Sobel (classic, predictable) or Scharr (smoother on noisy
  photos). Both kernels are normalised so a linear ramp returns the same slope.
* **Normal Strength** — 0.1–3, default 1.5. It is named separately from the
  node's universal **Strength**, which blends the whole result against the
  input.
* **Detail Scale** — 0.5–2, default 1. Multiplies the measured slope.
* **Blur / Sharpen** — smooth the height field before taking slopes, then
  optionally restore fine detail with an unsharp mask.
* **Black Level / White Level / Gamma** — remap the source before slope
  measurement.
* **Invert Height** — useful when the source is a depth pass where near is
  dark.
* **Edge Wrap** — Clamp, Repeat or Mirror. Repeat/Mirror keep normals seamless
  at texture borders.
* **Invert Y (DirectX)** — off for OpenGL/Blender tangent space, on for
  DirectX/Unreal. This flips only the green channel.
* **Write Height to Z** — stores the processed height plane as a `Height`
  sidecar channel, distinct from the Depth Map Generator's near-is-low `Z`, so it can be
  reused downstream or exported to EXR.

Flat areas encode to `[0.5, 0.5, 1]`; the node always writes opaque alpha.

### Relight2D

**Relight2D** (script name `Relight2D`, aliases `Relight` and `Relight 2D`) is
a deliberately lightweight 2D relight, not a 3D shading pass. It takes three
image inputs — **Input** (beauty), **Normal** and **Z** — plus the universal
**Mask**. Select the node and a cyan lamp appears on the image border; drag it
around the frame to move the light. The lamp is always snapped to the nearest
edge, so it cannot be left floating in the middle of the picture.

The node decodes a tangent-space normal plate, builds a point-light direction
from the lamp position to each pixel, and compares it with a flat surface under
the same light. That signed difference drives **Diffuse** and **Exposure (EV)**,
so neutral normals stay untouched and the effect reads as a controlled lift or
falloff rather than a full re-light. **Light Colour** tints the positive side,
**Specular**/**Shininess** add a small highlight, and **Depth Influence** uses
the depth pass to give near pixels more of the light. Lower depth is nearer,
matching the Depth Map Generator's `Z` convention.

* **Light X / Light Y** — normalised border position of the lamp. They are
  ordinary parameters, so they can be keyed or driven by expressions.
* **Light Height** — how far the lamp sits in front of the image plane. Lower
  values make the light more grazing and the effect more directional.
* **Light Colour** — warm by default; set it to white for a neutral exposure
  change.
* **Diffuse** — strength of the signed normal/light response.
* **Exposure (EV)** — stops applied to the same signed response. Negative
  values darken the side facing away from the lamp.
* **Specular / Shininess** — optional tight highlight. It is compared with a
  flat surface too, so a flat normal plate produces no global brightening.
* **Normal is DirectX** — enable for DirectX/Unreal green convention. Default
  is OpenGL/Blender, matching the Normal Map Generator.
* **Normal Strength** — scales the decoded normal slopes before lighting.
* **Depth From** — Alpha, Red, Green, Blue, Luminance or a named `Z Pass`
  sidecar. Missing sidecars fall back to the same luminance/alpha path used by
  ZCompose and Defocus.
* **Depth Influence** — how strongly depth attenuates the light. Zero disables
  depth; one gives near pixels the full effect and far pixels none.
* **Mix** — blend between the original beauty and the relit result; the
  universal **Strength** section still blends the whole node afterwards.

If no normal input is connected, the node treats the image as flat and becomes
a light-positioned exposure control. Without a depth input it reads depth from
the beauty plate, so a Depth Map Generator `Z` sidecar can travel with RGB.
`Comps/Relight2DDemo.noda` is a self-contained example:
`Ramp → Normal Map Generator → Relight2D → Viewer`, with the ramp also feeding
the Z input so Depth From can be set to Luminance.

### Relight3D

**Relight3D** (script names `Relight3D`, `Relight 3D`, `3DRelight`) is the
3D-AOV relight. It takes **Input**, **Camera**, **Normal**, **Z**, **Position**
and the universal **Mask**. The Camera socket accepts a `3D Camera`, or a
`3D Scene` whose CAM socket selects one. With **Auto Camera** on, the first
camera in the graph is used; switch it off and type a node name to choose one
explicitly.

The passes match the raytracer AOVs:

- **Normal**: `World Signed` is the native `RaytraceRender` Normal AOV.
  `World 0-1` and `Tangent 0-1` accept conventional encoded normals; use
  **Normal is DirectX** for tangent-space green-up plates.
- **Z**: the `Depth` AOV. World units are the default; `Normalised 0-1` is
  multiplied by **Depth Far**.
- **Position**: the `Position` AOV. When it is missing, the surface position
  is reconstructed from the camera ray and Z, so a camera-only setup still
  works.

Four light rows provide point and directional lights with colour, intensity,
position, travel direction and falloff radius. Shading is deterministic and
CPU-only: Lambert diffuse, Blinn-Phong specular driven by **Roughness**, plus
**Ambient**. **Use Image as Albedo** treats the Input RGB as the material
colour; turn it off for neutral white shading. **Output** can replace the plate
or add the relight on top, and the universal **Mask** and **Strength** still
apply.

### Degrain

**Degrain** (script names `Degrain` and `DeGrain`) is a native Filter node that
reduces noise without a tracker or motion vectors. It takes **Input** plus the
universal **Mask** and compares the current frame with neighbouring frames at
the same pixel. Fast changes are rejected using **Motion Threshold**, so a
moving edge is not smeared into the current frame. The remaining frames are
averaged with nearer frames weighted more heavily; **Neighbour Frames** sets
how many frames to read on each side and **Temporal Amount** controls the blend.

A second, edge-aware spatial pass smooths the result. **Radius (px)** sets the
box-blur radius, **Spatial Amount** sets its strength, and **Edge Threshold**
protects sustained edges and fine detail while still letting isolated specks
be reduced. **Method** selects `Temporal + Spatial`, `Temporal` or `Spatial`.

The denoiser now estimates a per-frame noise profile from locally flat areas,
inspired by Neat Video's public profiling model. **Noise Profile Gain** scales
that estimate: `0` restores the older edge-only protection, while higher values
make the filter more conservative around fine detail. **Chroma Amount** adds a
separate, softer reduction on colour detail without changing the luma amount.
**Flicker Reduction** removes part of the measured whole-frame brightness drift
before temporal comparison, so exposure flicker is not averaged into moving
detail; `0` keeps the original neighbour-averaging behaviour. **Smart Sharpen**
applies a small profile-aware unsharp correction after denoising and defaults
to off. All four controls are animatable.

Alpha and named sidecar channels are preserved unchanged, so depth or height
planes can pass through a Degrain node. **Mix** blends against the original
frame and the universal **Strength** section still applies afterwards. A
single-frame project or a frame at the timeline boundary simply has fewer
neighbours; temporal filtering then becomes an identity and spatial filtering
can still run. A typical noisy-plate setup is `FileIn → Degrain → Viewer`.

### Normalize

**Normalize** (script name `Normalize`) follows Blender's compositor Normalize
node. Blender finds the minimum and maximum of a scalar **Value** socket and
remaps them to 0..1, which is the usual way to make a Depth/Z pass visible.
Noda's image sockets carry RGBA, so **Value From** selects which component is
normalized: **Z Pass** reads a named `Z`/`Depth` sidecar channel and falls back
to luminance, while **Alpha**, **Red**, **Green**, **Blue** and **Luminance**
read the corresponding pixel component.

Only samples inside `[-Range, Range]` contribute to the min/max reduction.
**Range** is 10000 by default, matching Blender's internal bound for
near-infinite Z values. Samples outside it clamp to 0 or 1 instead of stretching
the whole normalization. The result is written to RGB as greyscale and keeps
the input alpha, so it can be composited like any other plate. A constant input
normalizes to black because its minimum and maximum are equal. The universal
**Mask** and **Strength** sections still apply afterwards.

A typical Blender depth setup is
`FileIn (Depth pass) → Normalize (Value From: Z Pass) → Viewer`.

### 3D space

Noda has a native 3D workspace: image-carrying cards placed in space, seen
through one or more cameras, rasterised back into an ordinary image stream. The
workspace now covers **cards, cameras, lights, projected image plates and
imported models** (GLB, glTF, OBJ, FBX, Alembic); the result is a normal Noda
image that any 2D node can consume, so a 3D scene is just another branch of the
composition.

The design decision behind it is that **a scene is a reading of the graph**,
not a second document. There is no separate world, no second undo stack and no
extra save format. `ScanlineRender` has exactly one input, **Scene**, which
always points at a `3D Scene` hub. That hub owns the camera on its **CAM** slot
and gathers the objects; the compiler walks upstream from the hub, carrying a
transform stack the way Nuke's `Axis` does, collects the cards and cameras it
finds, and rasterises them. A camera can be placed under a `Transform 3D` on
the CAM socket so the rig moves it; camera resolution follows that branch and
the rig's matrix is composed into the lens itself, so the rendered view moves
with it.
Cards therefore sit in the same noodle
graph as everything else, and moving a card is an ordinary parameter edit that
lands on the normal undo stack and saves into the same `.noda` file.

#### Nodes

All of these live in the **3D** shelf category.

| Node | Inputs | Purpose |
| --- | --- | --- |
| **3D Camera** (`Camera3D`, aliases `camera`, `cam`) | **IMG** (optional backdrop) | Placed camera with a lens and clipping range. |
| **3D Projector** (`Projector3D`, aliases `projector3d`, `projector`, `project`) | **IMG** | Camera-like projector that lays a 2D plate onto every object in the scene. |
| **3D Light** (`Light3D`, aliases `light`, `pointlight`, `directlight`) | none | Point, direct, ambient, rectangular area, spot or HDRI environment light with CPU/GPU shadows and light linking. |
| **3D Card** (`Card3D`, aliases `card`, `plane3d`) | **IMG** | Textured, subdivided plane object with Blender-style Bend. |
| **3D Scene** (`Scene3D`, aliases `scene`, `merge3d`) | **CAM**, **Object 1…N** | Gathers planes, transforms, cameras and lights into one scene. |
| **Transform 3D** (`Transform3D`, aliases `axis`, `transform3`) | **Input** | Parent transform applied to the geometry inside it. |
| **3D Model** (`Model3D`, aliases `model`, `glb`, `gltf`, `fbx`, `abc`, `alembic`) | **Material** | Imported `.glb`/`.gltf`/`.obj`/`.fbx`/`.abc` mesh, or a built-in **Plane**, **Cube** or **Sphere** primitive with UVs; FBX, glTF and Alembic keep their transform animation. |
| **3D Material** (`Material3D`, aliases `material`, `pbr`) | **A**, **COLOR**, **METAL**, **ROUGH**, **DISP** | Reusable PBR material; one optional image per channel plus displacement. **Reflection** scales the raytraced specular lobe from 1 to 0. Sockets are drawn with `A` on top and `DISP` at the bottom. |
| **3D Text** (`Text3D`, aliases `text3d`, `text 3d`) | **Material** | Real extruded text mesh built from the glyph outlines, with automatic UVs; **Geometry** switches between `Mesh` and the legacy plate stack. Fonts come from every installed face. |
| **3D Particles** (`Particle3D`, aliases `particle3d`, `particle`) | **IMG** (optional sprite) | Deterministic native emitter: Point/Sphere/Box volumes, gravity and curl-noise turbulence, lifetime size/opacity/colour curves, shared CPU/GPU simulation and instanced billboards. |
| **VDB Volume** (`VdbIn`, aliases `vdb`, `vdbin`) | none | Imports an OpenVDB frame or numbered `.vdb` sequence as a scene volume. |
| **Scanline Render** (`ScanlineRender`, aliases `scanline`, `render`, `renderer`) | **Scene** | Rasterises a 3D Scene through the hub's CAM camera. |
| **Raytrace Render** (`RaytraceRender`, aliases `raytrace`, `raytracerender3d`, `pathtrace`) | **Scene** | Progressive WGSL path tracer over compiled Model3D meshes, with Beauty, Albedo, Normal, Depth, Position and ObjectID outputs. Specular lobes use GGX visible-normal sampling and Schlick Fresnel; `Material3D › Reflection` can scale the lobe down to 0 for an artistic, reflection-free floor while diffuse light and shadows remain. |

**VDB Volume** reads sparse OpenVDB frames written by Embergen, Houdini or
Blender, including the half-float density and flame grids Embergen exports. Add
it under a `3D Scene` next to the camera and connect the hub to **Scanline
Render**. **File** accepts either a single `.vdb` path or a numbered pattern
such as `smoke_%04d.vdb`; **VDB Sequence**, **First/Last File**, **Frame Step**
and **Timeline Start** map frames the way **File In** maps image sequences.
Only the frames actually visited are decoded, through a bounded LRU cache
(**Cached Frames**). The File browse button filters for `.vdb` files and
detects the numbered series next to the selected frame, including unpadded
Embergen names such as `explosion_12.vdb`; the **Seq** button rescans a typed
path. **Grids** filters the grid names; **Density Grid** and
**Emission Grid** choose the fields, **Density Scale** controls opacity after
per-frame density normalisation and **Ray Steps** controls integration
quality. **Coordinate System** selects Z-up or Y-up source data. Z-up grids —
the usual EmberGen and Blender export — are rotated -90° about X into Noda's
Y-up scene, so the volume stands upright without a compensating camera tilt;
Y-up grids keep the node's transform unchanged.

**Scale** and **Translate X/Y/Z** move the volume in scene units. Scale pivots
around the grid's own bounds centre rather than the world origin, so a large
imported explosion shrinks in place instead of sliding out of frame, and the
value reads as a plain size multiplier at any coordinate system. Because a VDB
carries its own units — an Embergen explosion is routinely a couple of hundred
units across while a Noda scene is a handful of units wide — a freshly imported
volume usually dwarfs the camera. **Fit to Volume** reads the density bounds of
the frame on screen and writes both controls: the volume lands on the origin
with its longest side 2 units long, which a default 50 mm lens frames from a few
units away. It skips forward through empty frames, so importing a burst whose
frame 0 has no voxels yet still fits against real data. The volume is placed at
the origin afterwards, so aim the scene camera at the origin to see it.

Shading has three modes. **Heat** blends **Smoke Colour** and **Fire Colour**,
with **Emission Gain** mapping the emission grid to 0–1. **Blackbody** reads a
temperature grid and derives a Planckian colour from it; **Kelvin Scale**
converts grid units to kelvin and **Emission Gain** scales the emissive
intensity. **RGB Grids** takes colour from three named scalar grids and uses
the gained emission as intensity. **Density Threshold** cuts
low-density noise in normalised units and **Density Gamma** reshapes the
opacity ramp. Each frame's density peak is mapped to a fixed reference peak
before **Density Scale**, so a high-density explosion does not saturate while
a low-density campfire stays visible; CPU and GPU apply the same multiplier.
Missing grids fall back to the fixed Heat tint, so older comps keep their
look. `Comps/VDB Reference.noda` uses the bundled CC0 JangaFX campfire frame;
`Comps/VDB Test1 Fixed.noda` shows the corrected upright framing for
`Gasoline_Explosion_01`; `Comps/Gasoline Explosion Cinematic.noda` and its GPU
variant add dark smoke, blackbody fire and a tighter lens for a look closer to
the source asset's shaded preview.

Volume rendering is deterministic in both backends. Both paths decode sparse
grids with OpenVDB-rs, so Embergen's BLOSC-compressed sequences play without
the large-allocation abort seen with the earlier CPU-only reader. The CPU path
raymarches the sparse grid with trilinear sampling and front-to-back alpha
compositing. The opt-in `wgpu` backend converts each grid to NanoVDB, bakes a
bounded `vec4<f32>` density/emission/colour buffer and raymarches it in WGSL;
both paths use the same scene-linear premultiplied compositing. Very large grids
are downsampled by an integer stride before GPU upload. Volumes are currently
composited over the whole rasterised frame rather than depth-tested against
geometry, and vector grids such as velocity are listed but not sampled yet.

**3D Camera** carries **Translate X/Y/Z**, **Rotate X/Y/Z**, a uniform **Scale**,
**Focal Length (mm)**, **Film Back (mm)**, **Projection**
(`Perspective` / `Orthographic`), **Ortho Height**, **Near Clip** and **Far
Clip**. The lens is modelled the way a real camera is: the horizontal field of
view follows from the focal length and the film-back aperture
(`tan(fov/2) = aperture / (2·focal)`), and the vertical angle follows from the
output aspect ratio. A 50 mm lens on a 36 mm back therefore gives 39.60°
horizontally, and changing the project format from 16:9 to 2.39:1 widens the
vertical framing without touching the lens. **Scale** is uniform because a
non-uniform camera scale is not a lens.

**Orthographic** projection ignores the lens, because a focal length describes
an angle and an orthographic camera has none. Its frame is **Ortho Height**
world units tall and widens with the output aspect; the default is 10, which
frames a card layout laid out in units of one to ten. Cards keep their size at
any distance, which is what makes an orthographic view useful for lining up a
2D-style card stack. Switching the projection therefore does not leave the view
at an arbitrary zoom.

**3D Projector** is the Fusion/Nuke-style camera projector. It carries the same
translate, rotate, scale, lens, clipping and projection knobs as a camera, plus
**Enabled** and **Opacity**, and takes its plate through an **IMG** socket. Add
it to a `3D Scene` hub like any other object; the compiler resolves the plate
from the graph and the renderer projects each receiver's world position through
the projector lens into plate UVs. The plate is composited over the surface with
premultiplied source-over blending, so **Opacity** controls how much of the
object's own shading remains. Perspective and orthographic projectors are both
supported, a parent `Transform 3D` moves the projector like a camera, and the
viewport draws its frustum, icon and gizmo. Only the first enabled projector in
a scene drives the render; additional projectors still compile and are visible
in the viewport, and a warning is logged when more than one is enabled. A
projector without a readable IMG plate contributes nothing and reports a
renderer note. `Comps/3D Projector.noda` is the reference comp.

A **3D Card** is the scene's **plane object**: a textured quad carrying a
picture into 3D space, like an image plane in Fusion. It carries **Translate
X/Y/Z**, **Rotate X/Y/Z**, **Width** and **Height** in world units, **Project
Ratio**, **Subdivisions X/Y**, **Opacity** and **Double Sided**. With **Project
Ratio** on, the height is the controlling dimension and the width becomes
`height × project aspect`, so a 1920×1080 project gives a 16:9 card. The card
is a unit quad scaled to those dimensions and subdivided 10×10 by default.
Those editable counts are the card's real control mesh: **Bend Angle** rotates
the mesh around a cylinder the way Blender's Simple Deform does, **Bend Axis**
chooses `X` or `Y` as the in-plane rotation axis, and **Bend Origin**
(`-1…1`, centre at `0`) moves the cylinder's line of contact. The radius is
derived from the card's size along the bent axis, so a wider card bends over a
wider arc. Zero angle keeps the flat, single-quad path; a non-zero angle makes
the renderer, viewport wireframe and picking all use the deformed mesh. The
**IMG** input is an **image**: connect a
`Background`, `File In` or any 2D image node there. A `3D Material` belongs to
`3D Model`'s **Material** socket and evaluates to a blank image if wired into
a card's IMG socket. The texture is sampled with the origin at the bottom-left, so
an image's top row lands at the top of the card. Cards are single-sided by default and are culled when seen from behind;
**Double Sided** renders both faces with the texture mirrored on the back, the
same way a Nuke card behaves.

**3D Text** is the Blender-inspired text object, and it is real geometry.
**Text** holds the editable body (newlines make multiple lines), and **Font**
accepts the same installed-face selector string as the 2D Text node; an empty
selector uses the bundled Eurofurence face. **Size** is in world units.
**Geometry** selects the build:

- `Mesh` (default) reads the glyph outlines through `ttf-parser`, flattens the
  quadratic and cubic segments to a tolerance derived from **Resolution
  (px/unit)**, triangulates the front and back caps with their holes, and
  bridges the contours into extruded side walls. The result is an ordinary
  triangle mesh, so it goes through the same lighting, material, depth and
  picking paths as an imported model — it is not a plate stack any more.
- `Legacy` keeps the historical build: a rasterised text plate duplicated along
  Z, with the rear copies darkened. Projects written before the mesh path are
  migrated to `Legacy` on load so their renders do not change. A 3D Material on
  a `Legacy` text is ignored, and the renderer says so in its log.

**Character Spacing**, **Line Spacing**, **Align** (`Left`/`Center`/`Right`) and
**Shear** follow Blender's Paragraph controls. The block is centred on the node
origin in every alignment mode, and **Align** distributes the shorter lines
inside that block, so the object always sits on its own pivot. **Bold** widens
the outline with a mitre-limited offset, and **Underline** adds a bar under each
line. **Extrude** gives the mesh depth, and **Bevel** rounds the rim the way a
Blender curve does: a half-round of radius **Bevel** is swept along the outline,
so the flat face keeps its full size, the rim swells outwards by the bevel one
bevel deep, and the far cap returns to the outline. **Bevel Resolution** sets the
segments per shoulder — 1 is a plain chamfer, 4 the default rounded shoulder.
Because the bevel is a swept profile rather than an offset of the outline
polygon, a bevel much wider than the stroke cannot shoot spikes out of the
glyph. A glyph's holes stay open at any extrusion
depth: the caps are triangulated with their inner contours and the hole walls
face into the void.

It carries the same **Translate/Rotate/Scale** knobs as `3D Model`, and its
gizmo writes those knobs rather than Width/Height. Selection, wireframe display
and the universal Mask/Strength rule do not apply to it: it is a scene object,
not an image operator. Glyph meshes are cached per thread and keyed by the
style, so scrubbing an animated transform does not rebuild them.

**Material** is the node's single socket, and it takes a `3D Material` exactly
like `3D Model` does. Wire one and the text drops its flat colour for that
material's full PBR description, including its `COLOR`, `METAL`, `ROUGH`, `A`
and `DISP` plates; `Opacity` and `Double Sided` stay node controls, so fading a
title does not require editing a shared material. A wired material is always
shaded lit, because shading it unlit would ignore the very channels it brings.

Without a material, the look is a flat colour from **Colour** and **Opacity**,
and **Shading** decides how it reaches the image: `Unlit` (default) emits the
authored colour directly, so a title renders exactly as typed even in a scene
with no light; `Lit` hands the text to the PBR path, where 3D Lights colour it
and a small emissive floor keeps it readable when nothing lights it.

**UVs are automatic.** The whole text block is mapped into one planar frame, so
a plate spans the title instead of restarting on every glyph: `u` runs left to
right and `v` bottom to top across the block's bounding box. Side walls use a
box projection of the same frame — the two axes a wall is least aligned with
carry `u` and the extrusion depth carries `v`, from the back cap (`0`) to the
front cap (`1`) — so a vertical stem does not smear the plate into a single
stripe and a bevel reads as a rounded shoulder. Because `DISP` displaces at the
vertex UV, displacement works on text too.

**3D Particles** is Noda's own deterministic 3D emitter. The earlier
Fyrox/Legacy models were removed from Master and kept on their branches; the
shipped system shares one memory layout and one set of formulas between CPU
and GPU. Every particle is an 80-byte `repr(C)` record that can be uploaded
straight into a wgpu storage or instance buffer, and the compute shader uses
the same integer hash, value noise and fixed-step integrator as Rust.

The state at frame `N` never depends on which frames were visited first. A
snapshot is kept every 30 frames; jumping to frame 145 restores frame 120 and
replays 25 steps at `dt = 1/fps`, so forward play, reverse scrubbing and
headless range renders agree bit for bit. Birth randomness is seeded by
`emitter seed + frame index + particle id`, and particles keep stable ids for
the whole simulation.

**Emitter** selects a **Point**, **Sphere** or **Box** volume and sets the
seed, pool size, birth rate, volume extents and **Initial State**, the simulation
frame evaluated at comp frame 0 — set it to 150 to open a shot with an already
established spray. **Face Camera** is on by default
so every quad turns towards the active camera and an image wired into **IMG**
is readable from any angle; turn it off to keep the sprites in the emitter's
own XY plane. Sprites are vertically aligned when created: **Random Rotation**
is off by default, so a sprite sheet reads upright and **Spin** has no effect.
Enable **Random Rotation** when each particle should start at a random angle
and follow the **Spin** rate. **Blend** is `Add` by default: particles emit
light, so the translucent edges of a stretched sprite cannot darken a brighter
particle underneath. Choose `Over` for smoke or flags that should occlude what is behind
them; alpha-blended particle cards never write depth in either mode. **Physics**
adds base velocity with variance, gravity, drag and deterministic curl-noise
turbulence with tunable scale and speed. **Lifetime** drives size and opacity
from start to end through a power curve, plus a billboard spin rate. **Motion
Blur** stretches each sprite along its world velocity, so a fast particle reads
as a streak while the sprite still faces the camera. **Colour** blends the start
and end RGBA over the same lifetime. The sprite is camera-facing by default;
wire an image into **IMG** to replace the built-in soft/disc/square coverage.
Sprites are sorted back-to-front before compositing; `Over` relies on that
order while `Add` is order-independent. The GPU path uses the same ordering
with a bitonic depth sort strategy. The emitter inherits
parent transforms from `Transform 3D` nodes above it and has the same
Translate/Scale knobs and gizmo as other scene objects.

Two backends share the `ParticleSimulator` trait. `CpuSimulator` keeps the
snapshot cache on the host and is the reference for exports.
`GpuParticleSimulator` runs a wgpu compute dispatch over the pool, uses atomic
live/dead counters, and renders through instanced camera-facing billboards
drawn with `draw_indexed`. Both backends have parity tests, including a
CPU/GPU state comparison.

**3D Scene** is the explicit gather node, modelled on Fusion's 3D merge. Its
**CAM** socket is slot 0 and holds the camera used by the render; the
**Object 1…N** sockets collect plane objects, `Transform 3D` branches, lights
and other `3D Scene` hubs, so one node says what belongs to the shot. Objects
are deliberately untyped: the compiler classifies each one by its node kind,
which is safer than a special lamp socket type — no socket-type conversion can
break an existing comp, and a light can still sit under a `Transform 3D`. The
hub starts with CAM and two objects, and **wiring any object adds a fresh empty
socket immediately**, up to 15 objects. **+ Object** / **− Object** in the
inspector trim the list manually. The compiler reads every socket; **Inherit
Transform** is on by default, so a transform above the hub moves everything in
it, and turning it off lets the same scene be instanced under a rig without
adopting the rig's placement. The hub has no geometry of its own and never needs
a 2D `Merge` to combine 3D branches. Deleting a hub leaves its objects on the
canvas, exactly like any other node deletion.

**Transform 3D** carries the same translate and rotate triplets plus separate
**Scale X/Y/Z**. It only affects geometry upstream of its **Input**, which is
how a group of cards, lights or cameras is moved as a unit: a camera wired into
that Input is moved, rotated and scaled by the rig, and the rendered lens uses
the composed matrix. Selecting it in the 3D viewport shows move, rotate and
scale gizmos: three arrows, three rings, a centre box for uniform scale and
three per-axis scale boxes on the arrows. The X axis is pure red, Y pure green
and Z pure blue, both on the gizmo and on the grid.

**3D Light** is a scene element rather than an image operator. Its **Type**
selects `Point`, `Direct`, `Ambient`, `Area`, `Spot` or `HDRI`; each type has a
matching icon in `3DIcons/` that the viewport draws at the light's position. It carries
**Colour**, **Intensity** and **Range**, plus the usual translate, rotate and
**Icon Size** knobs. Point lights fall off to zero at their range, directional
lights shine along local `-Z`, and ambient lights contribute uniformly.

The **Intensity** slider travels 1 to 5 — the band an artist actually rides by
eye — while the number field beside it keeps the full 0 to 100 authored range,
so a sun or a bounce can be typed at 500 and the slider never snaps it back on
the next repaint. A **Lock** checkbox at the end of that row greys the slider
out and ignores drags once the value is dialled in; the number field stays
editable, so the lock only guards against a stray gesture over the slider. The
flag is saved with the node, so a locked light reopens locked.

**Area** is a true rectangular emitter in the light's local XY plane. **Area
Width**, **Area Height** and **Area Samples** (1-16) set its size and quality;
samples are stratified across the rectangle and averaged, so raising the sample
count refines the shading without increasing brightness. Older projects that
saved the fourth type as `Planar` are migrated to `Area` on load, keeping index
3 and therefore the same saved light.

**Spot** is a fifth type aimed along the light's local `-Z`. **Spot Angle** is
the outer cone half-angle (1-89 degrees) and **Spot Penumbra** (0-0.95) blends
that outer edge into a fully lit inner cone with a smoothstep falloff. It uses
point-style range attenuation and contributes nothing outside the cone; the
existing rotation, shadow, linking and icon controls work unchanged. Both
renderers use the same cone helpers, and an older project simply gains the fifth
option without changing the saved indices 0-3.

**HDRI** is a sixth type that lights PBR geometry from a float equirectangular
environment map. Both float OpenEXR and Radiance `.hdr`/`.pic` are read: the
Radiance decoder handles the standard `32-bit_rle_rgbe` format with new-style
RLE scanlines and the uncompressed fallback, and converts RGBE to scene-linear
radiance. **HDRI File** has a **Load** button beside the path field, opening a dialog
filtered to `.exr`, `.hdr` and `.pic`; the path can still be typed or pasted.
**HDRI Rotation**
shifts the panorama longitude in degrees and **HDRI Samples** (1-256, default
32) controls the deterministic cosine-weighted hemisphere integration. The
light's **Colour** tints the environment and **Intensity** scales it. The map
is cached by canonical path and modification time, so playback does not reread
a large HDRI on every frame. Both backends use the same preintegrated
`E / pi` irradiance: the GPU path bakes a 64×32 float texture and applies each
light's rotation and tint in WGSL. **Specular** (0-4, default 1) adds a
roughness-filtered reflection: the float map is converted to a mip pyramid, the
mirror direction selects a filtered level, and metallic/roughness Fresnel tints
the result. **AO Strength** (0-1, default 0.5), **AO Samples** (1-16, default 8)
and **AO Radius** (default 5 world units) add deterministic hemisphere occlusion
against scene geometry; the same factor darkens both the diffuse and specular
terms. **Shadow Bias** offsets the occlusion rays. HDRI background display is
still intentionally absent. If several HDRI lights are present, the first one
with a readable map supplies both GPU textures; the others keep their own
intensity, tint, rotation and reflection/AO controls.
`Comps/HDRI Reference.noda` and its GPU variant use the bundled synthetic studio
map on the sample cubes.

Every non-ambient light has **Cast Shadow**, **Self Shadow**, **Shadow Softness**
(degrees) and **Shadow Bias**, all in an open **Shadow** drawer so they are
visible without hunting through collapsed panels. Both backends cast
deterministic rays against the world-space triangles of every lit mesh —
imported files, generated primitives and 3D Text alike. **Self Shadow** lets a
mesh block rays cast from its own surface, so a roof shades its own floor and a
sphere gets a proper contact terminator; the origin uses a larger bias and a
smaller sideways jitter than inter-object rays to avoid acne. Turn it off when
a scene only needs object-to-object shadows, since it tests more triangles per
ray. Softness averages the same four hashed taps per pixel, producing a
fractional penumbra rather than a dithered edge. Ambient lights and HDRI lights
never cast punctual shadows; HDRI uses its own ambient-occlusion rays against
the same occluder list instead.

**Light Linking** restricts which lit meshes receive a light. **All** keeps the
old behaviour, **Include** lights only listed objects, and **Exclude** lights
everything except them. **Linked Objects** accepts comma- or semicolon-separated
node names or numeric node ids, for example `Hero Cube, 21`.

Lights are compiled alongside cards and cameras and are only consumed by the
PBR mesh path in the final image; plane cards, `Legacy` 3D Text plates, 3D Text
on `Shading = Unlit` and 3D Particles remain unlit there so existing comps
render exactly as before. 3D Text on `Shading = Lit` is a PBR surface and is lit
like an imported model. The editing viewport separately uses their colour and
falloff as a `Lit` preview for textured and filled objects; it does not change
`Scanline Render` output.

**3D Model** loads a model from the path in its inspector (the `…` button opens
a file dialog). Its translate, rotate and non-uniform scale knobs place the
model, and **Visible** removes it from the scene without disconnecting it.

Five formats are read, chosen by extension by `scene/import.rs`:

| Format | Geometry | Materials | Animated transforms |
| --- | --- | --- | --- |
| `.glb` | triangle primitives, `POSITION`/`NORMAL`/`TEXCOORD_0`, indexed or not, node transforms (matrix or TRS/quaternion) | metallic/roughness, embedded PNG/JPEG/WebP base colour | yes |
| `.gltf` | same, plus external `.bin` buffers and sibling image files | same | yes |
| `.obj` | `v`/`vt`/`vn`/`f`, one part per `o`/`g`/`usemtl` run | `.mtl`: `Kd`, `Ke`, `Ns`, `d`/`Tr`, `map_Kd` | no |
| `.fbx` | `Geometry` polygons, per-polygon material split, layer normals and UVs | `DiffuseColor`, `EmissiveColor`, `ShininessExponent`, `TransparencyFactor` | yes |
| `.abc` | `AbcGeom_PolyMesh_v1` faces fanned to triangles, normals rebuilt when the file has none | none (the file has no material schema); use a 3D Material override | yes |

Everything outside that table is out of scope on purpose: skinning, morphing,
Draco, KTX2, sparse accessors, NURBS geometry, Alembic points/curves/cameras and
deforming Alembic point positions (a deforming mesh imports at its first sample).

Parsed models are cached by path and modification time, so editing a model on
disk invalidates it without restarting. A `.gltf` whose external `.bin` changes
while the JSON does not keeps the cached parse until the `.gltf` is touched;
that is the same rule the app applies to image sequences.

**Animation** is sampled per frame and the whole hierarchy is re-evaluated, so a
parent's motion carries its children. Model time zero is project frame zero, so
scrubbing to frame 48 at 24 fps always shows the same pose whatever range is
being rendered. Past the last key the final pose is held rather than looping. A
track replaces the channels it carries and leaves the rest pose alone for the
channels it does not, which is what every one of these formats means by a node
animation — a rotation-only clip spins the model where it stands instead of
dragging it to the origin.

* **FBX** reads `Lcl Translation`/`Lcl Rotation`/`Lcl Scaling` curves. Rotations
  keep the file's own Euler order (FBX's default XYZ) instead of Noda's ZXY knob
  order, and translations are converted from the file's unit
  (`UnitScaleFactor`, normally centimetres) to metres, with Z-up files rotated
  into Y-up above the hierarchy rather than folded into the root node.
* **glTF** reads `animations[].channels` and their samplers, including
  `LINEAR`, `STEP` and `CUBICSPLINE` interpolation (cubic keeps its values and
  drops its tangents). Rotations are quaternions and are slerped along the short
  arc. Times are already in seconds. A file with several clips has them merged
  onto one timeline, because the node has no clip selector. Morph-target
  `weights` channels are ignored.
* **Alembic** reads `AbcGeom_Xform_v3` `.vals` samples as whole 4×4 matrices, so
  shear and non-uniform scale survive. Sample times are uniform at the archive's
  `FramesPerTimeUnit` (24 in practice); a non-uniform or cyclic time sampling is
  read as uniform.

Alembic is unitless, so its numbers are used as Noda units with no conversion: a
centimetre-authored cache imports 100× larger than a metre-authored one. The
reference `SpiderBot.abc` is about 84 units across, so **Scale** 0.01 on the
node frames it in a default camera.

`Comps/SampleCube.glb` is a hand-generated cube with a brass material,
regenerated by `tools/make_3d_samples.py`; it has no third-party asset or
licence attached. The icon meshes in `3DIcons/` are Blender OBJ exports and
double as the OBJ loader's reference file.

Its **Material** socket accepts a `3D Material`: when wired, that node overrides
the material embedded in the imported file, so one mesh can be re-shaded
without editing the asset.

**3D Material** is a reusable data node with a **Material Type** control
(`PBR`, `Unlit`, `Emission`) so other material families can be added later. Its
PBR controls are **Base Colour**, **Metallic**, **Roughness**, **Reflection**,
**Alpha Cutoff**, **Emissive** and **Double Sided**. **Reflection** defaults to
1 (physically correct GGX). Lower values scale the specular selection
probability in Raytrace Render and give the unused probability to the diffuse
branch: 0 removes the reflected image without darkening the surface, and
diffuse illumination, shadows and AOVs remain. It does not alter scanline
renders. `Comps/3D Material.noda` wires a blue PBR material into
`Comps/SampleCube.glb` and is the reference for that path.

Each PBR channel has its own image socket, drawn in the drawer of the control it
drives:

| Socket | Drives | Panel row |
| --- | --- | --- |
| **COLOR** | Base Colour | under **Base Colour**, in **Surface** |
| **METAL** | Metallic | under **Metallic**, in **Surface** |
| **ROUGH** | Roughness | under **Roughness**, in **Surface** |
| **A** | Alpha Cutoff | under **Alpha Cutoff**, in **Surface** |
| **DISP** | Displacement | inside **Displacement**, after Direction |

A wired socket owns its channel: the matching control is drawn greyed and stops
responding, and its title tooltip names the node driving it. **COLOR** supplies
the albedo (the picker is neutralised to white so the plate is not tinted),
**METAL** and **ROUGH** are read as luminance per texel, and **A** supplies a
per-texel alpha threshold, so wiring one can add a cut-out to a material that
had no cutoff. Disconnecting the socket gives the control back, with its value
untouched. The 3D viewport preloads the same plates and tints the model with the
average of the COLOR plate, so its preview does not turn white.

3D Material is evaluated on the mesh carried by **3D Model**, and on 3D Text
through its **Material** socket. It does not reach 3D Cards or 3D Particles: a
card takes an image on **IMG**, and particles take a sprite plate. The renderer
samples each connected plate with the
mesh's interpolated UV: the importers read the first UV set — glTF
`TEXCOORD_0`, OBJ `vt`, FBX `LayerElementUV` or Alembic `uv` — 3D Text uses its
automatic block-wide UVs, and the raster
interpolates those UVs perspective-correctly before sampling. COLOR supplies
the texel RGBA, METAL and ROUGH use its luma, A uses its luma as the per-texel
alpha cutoff, and DISP is sampled at each vertex UV to move the mesh before
projection. Sampling is nearest-texel with repeat wrapping; there is no UV
transform, tiling control or alternate UV-set selector yet. A mesh without UVs
falls back to `(0, 0)`, so a plate reads as one constant texel.

**3D Model** can also generate its geometry instead of loading a file. Set
**Geometry** to `Plane`, `Cube` or `Sphere` and the node builds a real indexed
triangle mesh at render time: **Size** is the longest dimension in world units
and **Detail** is subdivisions per side for the plane or equator segments for
the sphere. Generated meshes carry full 0..1 UVs and outward normals, so they
accept a wired 3D Material image, displacement and a 3D Projector plate exactly
like an imported GLB, and they participate in shadows on both backends. Leaving
**Geometry** on `File` keeps the saved `Model` path and its material unchanged.

The **DISP** socket starts the displacement prototype. Connect a black
or white image — a `Background`, `File In`, `Noise`, or any other 2D image source
— then set **Displacement Scale** (world units, zero by default) and
**Displacement Midlevel** (the grey level that means "no movement", 0.5 by
default). **Displacement Direction** moves vertices along their own **Normal**
or along the object's local **X**, **Y** or **Z** axis. The renderer resolves the
Height image at the current frame, recovers its luma, and moves every imported
mesh vertex before projection; the 3D viewport draws and picks those same
displaced vertices, so the wireframe agrees with the Viewer. This is the clean
architecture for a later GPU/tessellation version too: the material carries the
Height reference and its knobs, while the renderer decides how finely to sample
the mesh. For now the surface is displaced at the GLB's existing vertex density
and shading keeps the original normals, which is the next step if a Density or
normal-from-gradient control is added.

**PBR materials** follow glTF's metal/roughness workflow, the same model Fyrox
uses. `engine/scene/material.rs` evaluates a Cook-Torrance BRDF: Lambert diffuse
weighted by `1 - metallic`, a Trowbridge-Reitz (GGX) normal distribution, Smith
geometry with Schlick-GGX masking and Schlick Fresnel. Base colour textures are
decoded from the GLB and converted from sRGB to linear before sampling. Emissive
is added once per pixel after all lights. Geometry is shaded per pixel with
perspective-correct world position, normal and UV interpolation, and shares the
same depth buffer as plane cards.

**Scanline Render** carries **Anti-aliasing** (1–8 samples per axis, default 2),
a **Backend** selector and a **Background** colour, transparent by default. Its
only socket is **Scene**: the camera comes from that hub's **CAM** input, so one
scene can be rendered from several cameras by giving each render its own hub, or
by changing the CAM wiring. Geometry nodes have no **Strength** control because
they do not process an image; the render node does. Projects written before this
change are migrated on load: a render's old Camera link moves to the upstream
hub's CAM socket, and a render without a hub gets one.

#### Native GPU backend (experimental)

**Backend = CPU** is the default and keeps the deterministic software scanline
rasteriser, including ray shadows and light linking. **Backend = GPU
(experimental)** selects a separate offscreen `wgpu` renderer implemented in
`engine/scene/gpu.rs`. It does not replace the existing `glow` 2D preview: that
path still accelerates viewer compositing, while this backend renders the 3D
scene into a texture and reads it back as the same scene-linear float image the
rest of the graph consumes.

The GPU backend runs transforms, depth testing, premultiplied blending, card
texturing (including Bend), imported GLB triangles, the same Cook-Torrance BRDF,
point/direct/ambient/area/spot lights, light-linking masks and the first enabled
3D Projector plate. It also reproduces
the CPU ray shadows: world-space GLB triangles are uploaded as a WGSL storage
buffer, each light carries cast/softness/bias/node-id in its uniform block, and
the shader uses the same four deterministic hashed taps so soft shadows keep a
fractional penumbra. A receiver skips its own triangles, matching the CPU
self-shadow rule. Area lights still use at most four stratified GPU samples,
while the CPU path keeps its full 1-16 range and remains the reference for exact
comparisons. `RasterSettings::samples` does not drive MSAA on either backend.
The CPU culls backfaces for single-sided materials while the GPU pipeline draws
both sides, so a closed GLB mesh can have a different visible silhouette even
though both paths use the same occluder triangles for shadows. Noda's row-major
matrices and `[-1, 1]` clip depth are kept; the vertex shader
receives a column-major matrix with a remap to WebGPU's `[0, 1]` depth. If no
adapter or device is available, or a GPU render fails, the node logs the reason
and falls back to CPU automatically.

`Comps/3D GPU Backend.noda` is the area-light reference composition.
`Comps/3D GPU Shadow.noda` is the shadow reference: it is the CPU shadow scene
with only the render backend switched to `GPU (experimental)`.
`Comps/3D Spotlight.noda` and `Comps/3D GPU Spotlight.noda` are the CPU and GPU
spot references with the same 28-degree cone, 0.35 penumbra and shadow settings.
`Comps/3D Projector.noda` is the CPU projection reference, with a cyan/magenta
checker plate projected across the two card objects.

#### The scene compiler

`engine/scene/compile.rs` walks upstream from **Scene** with a transform stack
and a visited set, so a shared card is counted once and a cycle terminates
instead of recursing forever (depth is also capped at 512). A `3D Scene` hub is
transparent to that walk except that it fans out to all of its Object sockets
and can reset the inherited transform. It finds plane objects, lights and
models through ordinary 2D nodes — a card behind a `Grade`, `Null`, `Merge` or a
Custools wrapper is still collected — and it records each object's world matrix
as `parent · placement`, so an object's own knobs always act in its parent's
space. Cameras and projectors keep that parent matrix on their compiled models
as well, which is why a `Transform 3D` above either object changes the render
and the viewport frustum without changing its own inspector values. Disabled
projectors still compile so the viewport can show their icon, but only an
enabled projector can become the scene's active plate. Failed model reads become
renderer warnings naming the node rather than a crash.

#### The rasteriser

`engine/scene/raster.rs` is a CPU scanline rasteriser written for this project:

* the card quad is transformed to world space and backface-culled there;
* cards are sorted back-to-front, which resolves overlaps without a depth
  buffer and keeps transparency order stable;
* the near plane clips with Sutherland–Hodgman at `z = -near`, interpolating UVs
  across the new edge;
* vertices are projected carrying `1/w`, and the scanline fill interpolates
  `u/w` and `v/w`, so textures stay perspective-correct under rotation;
* per-pixel edge functions, a `z/w` depth test and a premultiplied `over` blend
  write linear `f32` RGBA;
* imported meshes go through the same near-plane clipping and depth test, with
  world position, normal and UV interpolated perspective-correctly and the PBR
  BRDF evaluated per pixel against every light in the plan;
* the frame is rendered at `samples ×` resolution and box-filtered down, which
  gives real anti-aliased card edges instead of a binary coverage mask.

The whole renderer is deterministic and headless. `cargo run -- --project-render`
renders a comp containing a `ScanlineRender` without opening a window, which is
what the tests and the evidence renders use.

#### The 3D viewport

The Viewer-level **Views** menu has been removed. **Right-click inside a 3D
pane**: the **View** section chooses that pane's view — `persp`, `top -Y`,
`front -Z`, `side -X` or **`cam`** — and the **Layout** section still chooses
**1 view**, **2 views** or **4 views** for the whole Viewer area. The image
Viewer offers the same split: use the **Layout** menu in the Viewer header or
right-click the image for the Layout section, so a multi-pane setup whose
panes are all set to **Viewer** can always return to a single view. The per-pane
choice overrides the layout default; changing the layout clears those overrides
and restores the defaults. Each pane has its own **Viewer / 3D** toggle in its
header, so any pane can show the rendered image or a 3D scene without changing
the others. Each 3D pane keeps its own orbit, pan, zoom and look-through
camera. `cam` looks through the camera selected by **Look through**, or the
first camera in the scene when none is selected; with no camera at all it falls
back to orbit and keeps the editing grid. Two panes default to `top -Y` and
`persp`; four follow the supplied Maya reference — `top -Y` top-left, `persp`
top-right, `front -Z` bottom-left and `side -X` bottom-right. Building a solve
validation scene selects the solved `3D Camera` and sets the first pane to
`cam`, so the result can be checked from the solved camera immediately. Image panes share
the active Viewer's display settings and overlay tools. **Selecting a `3D Scene`
node switches the first pane to 3D and uses that hub as the scene root**; the
`Scanline Render` node remains the image producer shown in the Viewer.

The 3D viewport is an orbit camera: **right-drag** rotates, **middle-drag** pans,
the wheel dollies, and **left-click** selects an element. `Frame` frames the
whole scene. The left button is reserved for picking and gizmos, so navigation
never steals a selection.
The ground grid is a fixed **20×20 world-unit square centred on the origin**,
with one division per unit and 21 boundary lines on each axis: `persp` and
`top -Y` draw it in X/Z, `front -Z` in X/Y and `side -X` in Z/Y. Zooming reveals
the same floor instead of resizing it, and the world origin is always one of
the grid lines. All 3D objects
are drawn in **wireframe** by default. The **Textured** checkbox is on by
default: `3D Card` and `3D Model` show their colour plates underneath
the same wireframe, so the grid and selection handles stay editable on top of
the picture. 3D Text on the `Mesh` path has no plate, so it is drawn as a shaded
solid once the general **Fill** checkbox is enabled, and as its triangle
wireframe before that. Other objects remain wireframe-only unless **Fill** is
enabled. The neighbouring **Lit** checkbox applies the scene's
`3D Light` colour, direction and falloff to those textured and filled previews;
shadows are omitted because this is a placement preview, not the final render.
Card textures are capped at 512 px in the viewport so a 4K plate does not stall
interaction; the render still samples the full-resolution image.

The **Projection** checkbox is on by default. When the scene has an enabled
`3D Projector` with a readable **IMG** plate, the viewport samples that plate
onto every card in card UV space and draws it over the card's own plate, using
the same lens, aspect, clip range and opacity as `Scanline Render`. This is a
placement preview of what the card receives, not a second renderer: the final
image is still produced by Scanline Render, and areas outside the projector
frustum fade out instead of wrapping. Turn it off to compare the card's own
texture alone.

The viewport can either orbit freely or **look through** a `Camera3D`, in which
case it shows exactly the frustum the render will produce. Frustum wireframes
for every camera in the scene can be shown at once, which is how cameras are
aimed. The **Icons** toggle draws the embedded camera and light OBJ meshes:
cameras in blue-grey, lights in their own colour. They are flat-shaded layout
markers normalised to a readable size, not shaded previews; imported GLB parts
are drawn in their true model units with their material base colour. The camera
icon now uses the supplied `3DIcons/Camera.glb` instead of the older OBJ. Its
quads are exported as paired triangles; the viewport joins coplanar adjacent
pairs back into a single four-edge outline, so the exported diagonal is not
drawn as if it were model geometry. Imported GLB models use the same quad-aware
wireframe, while non-planar triangle pairs keep their original edges.
`3D Camera` itself uses the compact 150×34 node body shared with `Transform 3D`
and `3D Card`, not the tall 150×96 File In thumbnail box. It remains classified
as a source for rendering, but `NodeKind::shows_source_thumbnail()` keeps the
graph presentation and thumbnail generation on the scene-node path.

When a `3D Scene` is selected, clicking a card, model, camera/light icon or
transform marker inside that scene selects the corresponding node without
losing the pinned scene root, and its gizmo appears in that same frame. Cards,
cameras, lights and models each show three translation arrows, three rotation
rings and a centre scale box; cameras and lights write their single **Scale**
knob, models write **Scale X/Y/Z**, and cards write **Width**/**Height**.
Selecting a `Transform 3D` shows the same three modes plus per-axis scale
boxes, and its gizmo edits the rig that moves every card, camera and light
connected to its Input. The **Space** selector chooses **Local** or **Global**
axes: **Local** uses the object's own world orientation, so an object under a
rotated `Transform 3D` moves along its own local X; **Global** uses the scene
X/Y/Z axes. In either mode the world-space handle motion is converted back
into the parent space before it is written, so the dragged arrow still changes
exactly the number shown by the corresponding knob.
Drags are absolute against the values captured when the drag started, so
dragging back to the starting point restores the original number exactly
instead of accumulating floating-point drift. Rotation accumulates the
per-frame pointer angle instead of measuring from a single start direction, so
crossing the ±180° seam or passing near the pivot cannot flip the result; the
ring is ignored within 24 px of its centre. The handle grab radius is 14 px.

**The 2D Transform gizmo drags five times slower than it used to.** Move used
to travel 0.35 of the pointer delta and rotation was a full 1:1, which made a
placed element shoot past its target — the handle could not be parked on a
feature. Every handle now goes through `TRANSFORM_DRAG_SLOWDOWN = 0.2`, one
constant, so the whole gizmo can be retuned in either direction from a single
line.

**The numeric box beside a slider is no longer bounded.** The slider still
expresses the useful travel, but typing 5000 into a field whose slider stops at
4 now sticks instead of snapping back; the drag speed is untouched. A linked
X/Y pair follows the same rule, so the partner is no longer clamped to the
parameter's range. Adjust HSV's **Value** is the first parameter to take
advantage of the other half of that change: it stays unbounded — the V channel
is a multiplier and HDR values above 1 must survive — but it now draws a slider
over −1…2, with the numeric box still accepting anything outside that window.

**Hold Shift while dragging a gizmo** to move at roughly one tenth of the
normal speed, for final alignment. The same modifier slows the 3D transform
sliders. Position, rotation and scale sliders now use a fixed units-per-pixel
travel instead of stretching a ±10000 range across the inspector width, so a
pixel is a predictable small change; type in the numeric field for a large
jump. `3D Camera` and `3D Projector` both expose **Translate**, **Rotate** and
**Scale** groups, and the projector writes the same compiled lens transform a
camera does.

**Every node inspector has a Reset button** immediately after Presets. It
restores every parameter to a freshly generated default, removes its keys and
expressions, flashes the changed names in orange, and leaves dynamically added
controls (ContactSheet inputs, Scene sockets, Custools controls) intact. The old
click-on-parameter-name reset still works for one parameter. The duplicate Reset
that used to sit in the footer is gone: it replaced the whole parameter list
instead of matching by key, so it could drop parameters a newer version had
added.

**Every node inspector also has a Presets menu.** Type a name and press Save
to store the current static values of all that node's parameters; the library
lives in the user preferences (`%APPDATA%\Noda\preferences.json`), so it
survives restarts and is shared by projects. Presets are scoped by node class:
a saved Blur look appears only in Blur nodes. Click a saved name to load it,
or the `×` beside it to delete it. Loading restores the stored values and
removes keys and expressions from those parameters so the restored numbers are
exactly what is displayed; the edit is a normal undo step. The existing named
animation Presets menu on expressions and Film Look's stock looks are
unchanged.

**Interaction is deliberately cheap while the pointer is held.** Viewer and
thumbnail rebuilds are deferred until release, undo snapshots and project
signatures are not cloned or serialised on every pointer-move frame, and the
3D viewport bakes only `Category::ThreeD` nodes with keys and expressions
instead of the whole graph. Node drags, gizmo edits, timeline scrubbing and
slider drags therefore stay responsive even with 8K plates in the comp.

**Every 3D parameter uses the normal animation workflow.** The inspector gives
`3D Camera`, `3D Light`, `3D Card`, `3D Text`, `3D Particles`, `3D Model`,
`3D Material`, `Transform 3D` and `3D Scene` the same key square, **Key All**,
**Clear Keys**, **AutoKey**, expression menu and dope-sheet/curve-editor
channels as a 2D node. The scene compiler and the viewport both read a snapshot
with keys and expressions evaluated at the current frame, so an animated camera
or rig is visible in the 3D pane and produces the same moving picture in
`Scanline Render`. Gizmo drags also honour **AutoKey**: moving a handle writes a
key at the playhead on the knob it edits, just as a 2D viewer handle does. The
toolbar shows the current AutoKey state so this is never a hidden behaviour.
A `3D Particles` emitter is marked by a generated wireframe **sphere** icon; its
live particles are drawn as small squares, filled with the IMG plate when one is
connected.

The 2D `Transform` node now has its own **Motion Blur** drawer. Natron-style,
**Enable**, **Shutter** (frames), **Offset** and **Samples** sample the keyed
translate/scale/rotate values across the shutter interval and average the warped
images in premultiplied linear light. It is off by default, so existing comps
and the deterministic self-test are unchanged.

`Comps/3D Cards.noda` is the reference comp: two Background-fed cards under a
`Transform 3D`, one of them rotated in Y, gathered by a **3D Scene** hub whose
CAM socket holds a 42 mm camera, then rendered through a `Scanline Render` with
3×3 anti-aliasing. `Comps/3D Scene.noda` is the same shot without the 2D Merge:
both plane branches go straight into the hub.
`Comps/3D Lighting.noda` adds a point and a direct light to that hub to check
the icon meshes in the viewport, `Comps/3D Model.noda` renders the generated
brass cube with a point and an ambient light through the PBR path, and
`Comps/3D Material.noda` overrides that GLB material with a blue `3D Material`.
`Comps/3D Projector.noda` adds a checkerboard plate and a `3D Projector` to the
card scene, so the viewer shows the projected pattern over the cards while the
unlit back card remains visible outside the projector frustum.

#### Why the CPU remains the reference

The CPU scanline path is deterministic, runs headless in the tests and needs no
GPU context, so it remains the reference the `wgpu` backend is measured against.
It is fast enough for the intended work: the reference comp renders 1280×720 in
about 94 ms including the two upstream Background nodes, and a full-HD frame
with 2×2 sampling lands in the same order of magnitude. The GPU path is opt-in
and falls back to this renderer when a device is unavailable or a render fails.

#### Fyrox as a technique reference

[Fyrox](https://fyrox.rs/) is an MIT-licensed Rust game engine and was studied
as a **technique reference** for camera projection, transform conventions and
render ordering, and the metallic/roughness material model used by the PBR
shading path. It is **not** a dependency and no Fyrox source was copied. The
reason is structural: Fyrox links `wgpu` and `winit`, while Noda's window comes
from `eframe`/`egui` on the `glow` backend, and its renderer is headless. Adding
a second windowing and graphics stack would duplicate both. The same precedent
was applied to Blender for OpenColorIO — read for behaviour, not linked. The
conventions Noda adopted (right-handed world with `+Y` up and `+Z` toward the
viewer, camera looking down local `-Z`, ZXY Euler order, `[-1,1]` NDC with `+Y`
up) are the common ones, chosen so future interchange with other tools is
predictable rather than to mirror any one engine.

#### 3D tracking: reference workflows and Noda's route

The 3D tracking workstream was scoped by comparing five published workflows.
Only behaviour, file formats and public documentation were consulted; no
commercial source was read, copied or linked into Noda.

| Reference | Pipeline it publishes | What Noda takes from it |
| --- | --- | --- |
| Blender Motion Tracking | Detect/place tracks → lens calibration → solve camera or object motion → error reduction → scene orientation (origin, floor, wall, axes, scale) → constraints → export | The solve-then-orient split, per-track weighting, and the distinction between a camera solve and an object solve. Scene orientation stays a separate, explicit step rather than being hidden inside the solver. |
| Voodoo (local install, CAHV camera model) | Detect features → establish correspondences → reject outliers → incrementally estimate camera and structure → final nonlinear refinement | The five-stage pipeline and the insistence on outlier rejection *before* refinement. Its `calibrate.cam` confirms that a camera file is just intrinsics plus an orientation and a centre, which maps cleanly onto Noda's focal/aperture camera. |
| 3DEqualizer (local Python script corpus) | Multi-camera point groups, survey data, distance constraints, triangulation, lens import/export, scripted export | Survey points and distance constraints as the way to fix absolute scale and orientation. Its triangulation scripts confirm that a 3D point is solved from rays of *multiple* cameras, not from one frame. |
| PFTrack | Auto Track / User Track → Camera Solver → iterative error reduction → survey constraints → object and geometry solving → export | The user-facing stage order: tracking, solve, refine, constrain, export. Noda keeps the same order so that a later UI can expose one stage at a time. |
| COLMAP | SfM/MVS with `cameras.txt`, `images.txt`, `points3D.txt`; quaternion poses, pixel coordinates, X-right/Y-down/Z-forward camera convention | A clear, documented interchange format for a future importer/exporter. Noda's internal camera stays Y-up/-Z-forward, so conversion happens at the boundary only. |

All five converge on the same core: import 2D tracks, know the lens, reject
bad observations, estimate pose, triangulate points, refine reprojection
error, then orient and scale. The first Noda brick is deliberately the math
layer: a clean-room `engine::tracking3d` module that converts Noda's normalised
tracker coordinates into camera rays, solves PnP pose with RANSAC, triangulates
points from multiple camera rays, and alternately refines cameras and points.
It is testable without a UI, without a scene and without external reference
data. The same module accepts measured survey points per frame: they fix
absolute scale and orientation before triangulation, the way a survey table
does in 3DEqualizer. A purely monocular solve is scale-ambiguous by
construction, so Noda does not pretend that path has metric scale. The layers
below now carry those tracks all the way to an ordinary keyed `Camera3D`.

##### Native architecture

The work is split into four layers so each one can be validated before the
next is built:

1. **Math layer (done).** `engine::tracking3d` owns `CameraIntrinsics`,
   `CameraPose`, `TrackObservation`, `SurveyObservation`, the PnP/RANSAC pose
   fit, multi-ray triangulation and the alternating camera/point refinement.
   `solve_camera_tracks` runs either a survey-anchored or a scale-ambiguous
   monocular solve. It has no UI or scene dependency and is covered by
   synthetic regression tests, including a four-frame camera move recovered
   from eight measured points per frame. Poses use the same Euler ZXY
   convention as `Camera3D` and convert through `CameraPose::to_noda_camera`.
2. **Track adapter (done).** `engine::tracking3d_adapter` reads the 2D
   tracker's animated `points` parameter and samples it at every project
   frame, producing `TrackObservation`s with one stable id per feature. Noda's
   tracker coordinates are normalised with `+Y` down, which is also what the
   solver's rays and reprojection use, so no flip is applied; a regression
   test round-trips a ray through `CameraPose::project` to prove it.
   Project frames are shifted to the solver's zero-based frames and reported
   back through `AdaptedTracks::frame_start`. Several trackers can be merged
   into one solve with disjoint id ranges, off-curve features keep their id
   when a key adds a point, and NaN/off-frame coordinates reuse the 2D
   tracker's own clamp. `adapt_tracker_graph` evaluates each tracker through
   the normal script path, so expressions on `points` are honoured. The lens
   comes from a `Camera3D` node's focal length and aperture, the image size
   from the project format; orthographic cameras and degenerate formats are
   rejected instead of silently solving a false pinhole model. Eight focused
   regressions cover these cases, including an end-to-end solve of a
   synthetic camera move from tracker keys.
3. **Solve node (done).** `engine::tracking3d_solve` implements the
   `3D Camera Tracker` node. Its Tracks socket accepts one or more upstream
   `Tracking2D` nodes, even through routing nodes, and its CAM socket accepts
   the target `Camera3D`. The node's controls choose the project range or a
   custom range, the RANSAC inlier threshold, sample count, refinement passes
   and minimum shared tracks. Solving is an explicit inspector action rather
   than graph evaluation, because it writes animation onto another node.
   Four solver regressions cover upstream resolution, exact key writing,
   missing-track errors and a synthetic solve stored back on the solver.
4. **Scene and UI layer (done for the first solve).** Pressing **Solve Camera**
   runs the solve, writes ordinary linear translation and rotation keys onto
   the target camera, and stores a compact report (solved frames, inliers,
   rejected observations and global RMS) on the solver node. If CAM is empty,
   Noda creates a `Camera3D` next to the solver and connects it. The solved
   camera feeds a `Scene3D` CAM input and a `Scanline Render` like any
   hand-animated camera. The later P0/P1 pass below adds the diagnostics,
   constraints, lens and interchange formats that were deferred here.

### Camera Tracking 3D P0+P1 completion

The solver now treats quality as data rather than a binary success. Every solve
stores per-frame and per-track RMS, the unsolved frames, a degeneracy reason
when the triangulated cloud has no parallax, and a reprojection overlay on the
Viewer: green inlier segments and red rejected ones. RANSAC votes, triangulated
rays and refinement all use each track's 2D confidence weight. `Survey Points`
is a JSON table of project-frame measurements; six or more points per frame
anchor the reconstruction in metric space and switch the inspector badge from
`ARBITRARY SCALE` to `METRIC · survey anchored`. Malformed or out-of-range
survey tables are rejected before any camera key is written. `3D Camera`
exposes `k1/k2/k3`, `p1/p2` and principal point: observations and surveys are
undistorted before solving, and the overlay is redistorted for display. A
zero-coefficient lens remains an exact pinhole identity.

Solving is now a cancellable background job. The worker owns a cloned graph;
only solved channels and report fields are copied back on the UI thread, inside
one undo transaction, so artist edits made during the solve are not clobbered.
The solver also uses the shared Rayon pool: bootstrap depth candidates, RANSAC
hypotheses, per-frame camera refits, per-track triangulation, surveyed poses and
reprojection scoring are computed in parallel, then applied in their original
order so results stay deterministic. A synthetic five-frame, 300-track solve
measured about 0.2 s on a 24-core machine versus about 1.5 s with one thread.
The full node path is covered by a regression test that solves 300 tracks,
writes camera keys and stores the report, so a solve can no longer regress into
an untested crash path.
Before keys are written, the pose stream can be guarded against isolated jumps,
interior gaps can be linearly reconstructed, the result can be smoothed once,
and keys can be thinned to every N frames while keeping endpoints and gap
boundaries. `Max Jump` is expressed as a multiple of the solve's own typical
per-frame step, so it works for translation and rotation without unrelated
unit thresholds.

The solver stores a self-contained export snapshot. The inspector can write a
generic per-frame CSV, a Blender Python script that rebuilds the camera with
linear matrix keys, or a COLMAP folder containing `cameras.txt`, `images.txt`
and `points3D.txt`. Blender receives the +Y-up to +Z-up world conversion;
COLMAP receives the -Z-forward to +Z-forward quaternion conversion, skips
unsolved frames and writes only tracks with at least two inlier observations.
Exports do not mutate the project or consume an undo step.

Gauge is explicit. In the survey path, measured world points set both scale
and orientation. In the monocular path the first camera is pinned at the
origin and its forward axis defines the world; without a measurement the
reconstruction has arbitrary scale, so translations are meaningful only
relative to each other.

### Unified Camera Tracker UX

`3D Camera Tracker` is now the single node for the whole matchmove workflow;
a separate `Tracking 2D` still loads and solves in existing projects, but it
is no longer required for a new camera solve. The inspector keeps four
remembered tabs, one per node, in this order:

* **Track** — `Auto Track`, `Track Both`, `Abort`, `Reset` and the tracker
  count. Auto Track detects features on the reference frame and tracks
  forwards *and* backwards in one pass; `Track Both` repeats the round trip
  on the existing points without re-seeding them. Pattern Size and Search
  Area are deliberately absent because the engine chooses the correlation
  windows. Manual work stays available: click the plate to add a tracker and
  drag a dot to move it. Auto Tracks and Auto Separation remain in Controls
  for artists who want to tune the detector, and now accept up to 512 points
  so a dense 200–300 tracker solve is possible. Tracking keys are written to
  the Timeline as before; the status bar reports the backward and forward
  frame counts plus the mean round-trip error in pixels, and dots are
  coloured green, yellow or red by per-track relevance so weak tracks are
  visible before the solve.
* **Camera** — known-lens entry: `Focal Length Known`, `Focal Length (mm)`,
  `Sensor Width (mm)` and the `k1/k2/k3`, `p1/p2`, `cx/cy` distortion model.
  When focal length is authored, the solve uses that value. When it is left
  off, the solver runs a seed solve and fits focal analytically from surveyed
  world points and the solved poses; without a survey it keeps the target
  camera's lens as a seed and reports the scale ambiguity instead of faking
  a calibration.
* **Solve** — `Solve Camera` / `Cancel Solve`, a progress bar in the inspector
  and a `CAMERA Solving` card on the Viewer with the current stage and
  `done/total` counter, followed by **Solve Summary**. The summary shows
  `Average Solve Error` with the acceptance rule (< 0.1 px, lower is better),
  focal length with its source (`authored`, `estimated` or `seed (monocular)`),
  solved frames, tracks, inliers, rejected observations, the status line and
  the `METRIC · survey anchored` / `ARBITRARY SCALE` badge. The per-track
  quality table, ground reference builder, Survey Points and the key-shaping
  controls stay on this tab.
* **Export** — `Build Validation Scene`, `Export CSV`, `Export Points`,
  `Export Blender` and `Export COLMAP`, enabled once a solve has been stored.

Refinement happens on the Solve tab without repeating the 2D tracking.
`Filter Tracks`, `Minimum Track Length`, `Maximum Track Error (px)` and
`Maximum Solve Error (px)` drive a quick evaluation solve; short tracks and
tracks whose per-track RMS exceeds either error limit are dropped (the
stricter limit wins), the observation table and its source-tracker mapping are
reindexed together, and the final solve runs on the survivors. A fresh node's
single unkeyed centre placeholder is ignored, so it cannot become a false
measurement.

The **Track Quality** table lists every solved point with its source, RMS,
`good` / `weak` / `reject` / `no 3D` validity, observation count and two
checkboxes. **Use** excludes a track from the next solve without needing the
error filters; **Ground** marks it as a floor tracker. `Re-solve With Track Table`
applies both explicit exclusions and the automatic filters from the stored 2D
keys — the 2D tracking is never repeated — and the summary reports how many
tracks were removed.

**Ground Reference** turns marked floor trackers into survey constraints.
After a solve, the selected point cloud is fitted to a plane; the artist
supplies the real `Width` and `Depth` of the rectangle those trackers span,
and `Build Ground Survey` writes one metric `Y = 0` survey row per observation
into `Survey Points`. This anchors scale and orientation for the next solve,
the same way a measured floor rectangle would in a surveying workflow. The
status line reports the fitted point count, generated rows and any frame that
has fewer than six measured points. A malformed selection never overwrites a
usable survey table.

The tabbed UI, coloured dots, progress card and solver behaviour are covered
by regressions for stable per-node tab state, editable-viewer routing,
built-in track adaptation, authored/estimated focal sources, progress stages,
filter reindexing, explicit exclusions, ground-plane survey generation and the
missing-track error path.

### Tracking 2D cancellation and analysis cost

The Tracking 2D and Planar Tracker inspectors now show an **Abort** button next
to `Auto Track`. It is enabled only while the selected tracker owns the running
analysis and uses the same `Action::CancelTrack` as the Viewer's tracking
Cancel button, so it cancels `Auto Track`, `Both` and single-direction passes.
A regression drives the real egui button and checks that releasing it emits the
cancel action.

The supplied `Track3DSource` sequence is 3840×2160, three uncompressed
half-float channels, 49.8 MB per frame. An ignored benchmark in
`src/engine/tracking.rs` measures the real decode, detector, matcher and solve
paths:

```bash
NODA_TRACK3D_COUNT=73 cargo test --release --lib track3d_source_cost_breakdown \
  -- --ignored --nocapture
```

Before optimisation, a six-frame release run spent 244 ms/frame decoding,
4.6 s detecting features, 22.0 s/frame matching and 39 µs solving. Most
matches were rejected by the distinct-peak check, and each rejection launched
a ±4× full-resolution retry — tens of millions of patch samples per track.
The wide retry now runs on the coarse pyramid level and the full-resolution
pass covers only the coarse centre's quantisation error. The same six frames
then cost 2.09 s/frame to match, about 10.5× faster, with the same acceptance
rate. A corrected run on all 73 frames measured 13.1 s decoding, 4.9 s
detection, 119.6 s matching (1.66 s/frame) and 19.1 s solving, with 73 of 73
camera poses recovered in about 2.6 minutes end to end. The earlier benchmark
omitted the reference-frame observations, leaving solver frame 0 empty, so it
reported zero solved cameras; it now seeds frame 0 before the tracking loop.

A completed solve now exposes its triangulated point cloud. `AdaptedTracks`
records which authored `Tracking 2D` node contributed each contiguous block of
track ids, so every point knows its source tracker and point index. After the
solve, 3D viewports show the cloud as cyan markers, frame it automatically, and
offer `Track Points` / `Point IDs` toggles in the toolbar. The inspector also
has **Export Points**, which writes a CSV with world position, RMS, inlier
count and the source tracker/point for each cloud point. Points are cleared
when another project is opened.

**Build Validation Scene** turns a finished solve into a checkable 3D branch in
one click: a new `3D Scene` takes the solved `3D Camera` in CAM, a bundled
reference cube sits at the centroid of the solved cloud (scaled to its spread),
and a `Scanline Render` is ready to send to a Viewer. The builder is idempotent
from the artist's point of view — it reports a clear error until the tracker has
a stored solve and a CAM camera.

## Node Graph interaction repairs

The supplied `MHC_Prep.noda` exposed two separate causes behind the “node moves
once” report. `GraphViewState` kept a private selection that was only written
by graph gestures, so a selection changed elsewhere could leave the next drag
targeting an old node set. A pointer-up delivered outside the graph could also
leave a drag, link, marquee or resize gesture latched. `src/ui/graphview.rs`
now syncs its selection from the app whenever no gesture is active and clears
orphaned gestures only on frames with no primary release. The release frame is
left to the existing end-drag handler so noodle drops, marquees, shakes and
node drops still commit; a regression covers that egui 0.29 ordering detail.

`add_backdrop()` in `src/app.rs` keeps the bounding-box calculation that
encloses all selected non-Backdrop nodes and now moves the new frame to graph
index 0. It is therefore behind the framed nodes for hit testing and nesting
as well as for drawing. The File In EXR action is now labelled **AOV** in
`src/ui/params.rs`; the node class stays **Channels Manager** for project
compatibility, while the tooltip and status messages use AOV terminology.

Four regressions cover selection sync, gesture lifetime, the release-frame
exception and Backdrop ordering. Full validation passed: `cargo check
--all-targets`, 895 library tests, 2 binary tests, release build, interaction
benchmark and self-test. The final release rendered `MHC_Prep.noda` at
3072×2048 in 1273 ms with `logs=None`.

## File In TIFF and DPX sequences

`File In` now recognises `.tif`/`.tiff` and `.dpx` numbered series with the
same sequence detector used for PNG and EXR. Choosing one numbered frame stores
a `#`/`%04d`-compatible pattern plus `First File`, `Last File`, `Frame Step`
and `Timeline Start`; `file_in_path()` maps the timeline onto the detected
range and holds the last frame after the end. TIFF and DPX are both offered in
the media dialog.

TIFF decoding uses the already enabled `image` crate `tiff` feature, so 8-bit
and 16-bit TIFF stills and sequences keep their previous colour behaviour.

DPX input uses a new clean-room reader in `src/engine/dpx_io.rs`. It accepts
uncompressed single-element DPX with 8-, 10-, 12- or 16-bit unsigned samples,
big- or little-endian headers, `RGB`, `RGBA`, `ABGR` and single-channel
descriptors, and proxy target sizes. RLE and unsupported descriptors are
rejected with a clear error instead of being misread. 10-bit RGB consumes one
32-bit word per pixel, matching camera files such as the supplied 3840×2160
`gbrp10le` sequence. RGB files get an opaque alpha before premultiplication,
so they no longer decode black.

Regressions cover TIFF/DPX detection, frame expansion, DPX header parsing,
10-bit word alignment, proxy sampling and RLE refusal. The release binary
rendered two frames of the real 10-bit DPX sequence and two frames of a
generated TIFF sequence with `logs=None`.

## Preferences and automatic backups

**Edit → Preferences…** opens an application-wide settings window. Settings are
stored outside `.noda` files in `%APPDATA%\Noda\preferences.json` on Windows,
or under `~/.config/noda/` when `APPDATA` is unavailable. Missing fields fall
back to safe defaults, so an older or hand-edited file cannot break startup.

The window currently exposes:

- autosave on/off and an interval from 10 seconds to 1 hour;
- parameter tooltips on parameter titles in the inspector (on by default);
- rotating backup count from 0 to 50;
- whether a manual save also creates a rotating backup;
- a backup folder, or the project folder when left empty.

Autosave only fires for a dirty project that already has a path, and never
during a held gesture, range render, tracking job or preview activation.
Changing the interval restarts the timer. Preferences are written atomically
when a control changes.

Rotating backups are timestamped `.nodabckp` copies of the previous saved
version. They are staged before the atomic project save and committed only
after the save succeeds, so a failed save cannot leave a false backup. The
backup name combines a sanitized project stem with a short hash of the full
project path, which keeps two same-named projects separate when they share a
backup folder. Only the newest files for each project are kept. Setting the
count to `0` stops new backups and leaves existing history untouched. The
older sibling `.bak` recovery copy made by `Project::save()` is unchanged.

The shared save-and-backup sequence lives in `src/model/backup.rs` as
`save_project()`, so the app and the regression test exercise the same path.
The end-to-end test saves four versions of a project, checks that a custom
backup folder is honoured, that only the newest two history files survive,
that their contents are the expected earlier versions, and that `.bak` still
contains the immediately previous save.

Full validation passed: `cargo check --all-targets`, 911 library tests, 2
binary tests, release build, interaction benchmark and self-test. The final
release rendered `MHC_Prep.noda` at 3072×2048 in 2061 ms with `logs=None`.

## Crash reports and the session log

A windowed release build has no console, so a panic used to look like the
application simply vanishing. `src/crash.rs` installs a panic hook before
anything else runs and writes a report to `%APPDATA%\Noda\crashes\`, beside the
preferences file:

- `crash-YYYYMMDD-HHMMSS.log` — version, UTC timestamp, thread, source
  location, panic message, the open project path, the last breadcrumbs and a
  full backtrace;
- `project-YYYYMMDD-HHMMSS.noda` — a copy of the project as it was on disk at
  the moment of the panic, so the work survives a crash during a save;
- `session.log` — a short append-only breadcrumb trail (project opened, media
  loaded, sequence applied, viewer render started with its node, frame and
  proxy scale). It is truncated at each start, so the interesting run is the
  last one. This also covers an abort, which never reaches the panic hook.

Reports are capped at eight per run; a node that fails on every frame then only
adds a line to the session log instead of filling the disk.

Rendering a node is also guarded. A panic inside the engine — a channel layer
extracted from a clip of a different size, a truncated plate — becomes a status
message naming the node instead of closing the session, and the image cache is
cleared so the next frame starts clean. A thumbnail failure only loses that
thumbnail.

A project can be opened from the command line, which is also the reproducible
entry point for a loading crash:

```text
noda scene.noda
```

`noda --crash-test` panics on purpose and exits with code 101, so the report
pipeline can be checked without waiting for a real failure.

The zoom-out fix was generalised in `src/util.rs`: `clamp_f32()` and
`clamp_i32()` collapse reversed or non-finite bounds to the available limit
instead of letting the Rust clamp panic close the window. They guard the Node
Graph header, Dope Sheet clip drags, Curve Editor channel labels and scroll
ranges, parameter precision drags, the Grade master slider and sampled colours.
Regression tests cover reversed bounds and a stale clip range.

## Provenance

Noda is an independent Rust implementation. No source code, binaries or
assets from commercial compositors are included or decompiled. A few
open-source compositing projects — Natron, openfx-misc and EffectCraft —
were consulted for public behaviour and parameter conventions. Their source
is not vendored in this repository. Early code that was written too closely
to those references has been replaced through a documented clean-room
programme; see `docs/cleanroom/PROVENANCE.md` for the final audit status.

For the 3D workspace, [Fyrox](https://fyrox.rs/) — an MIT-licensed Rust game
engine — was read as a technique reference for projection, transform
conventions and render ordering. It is not linked, vendored or required at
build or run time, and no Fyrox source was copied; the same applies to
Blender for colour management. The 3D node set, scene compiler and scanline
rasteriser are original code.

Fusion 21 Studio was surveyed only through its **shipped, human-readable
resources** (`.setting` files, Fuse examples, macros and plug-in manifests) in
order to understand the node/parameter conventions (tool classes, typed inputs,
`DFID` enums, `SourceOp` links, `OperatorInfo` positions). The Rust code, the
image operators, the UI and the file format implementation were written from
scratch for this project.

Operator names such as *Merge*, *AdjustHSV* and *Transform* are part of the
established compositing vocabulary and are used descriptively. *Fusion* remains
a trademark of Blackmagic Design; this project is not affiliated with or
endorsed by Blackmagic Design.

### Interface font

The UI uses **Eurofurence** by Tobias Benjamin Köhler — a geometric rounded
sans serif originally designed for EuroFurence, with Roman, Greek and Cyrillic
coverage. The medium upright face is embedded from
`assets/Eurofurence-Medium.ttf`, and the designer's freeware notice ships as
`assets/Eurofurence-License.txt`. The font is freeware and may be redistributed
as long as it stays together with that text file. Source:
<https://www.dafont.com/eurofurence.font>. egui's built-in fonts remain as
fallbacks for glyphs the face does not cover.

## Licensing and sponsorship

Noda's own code is distributed under the MIT licence (`LICENSE-MIT`). The Rust
package metadata and `NOTICE` carry the same MIT statement. The Apache License
2.0 text (`LICENSE-APACHE`) is retained for third-party Apache-2.0 components
and user-supplied models such as Depth Anything V2 Small; it does not change
the licence of Noda itself. Third-party credits and retained notices are
listed in `NOTICE`; the bundled Eurofurence font keeps its freeware notice in
`assets/Eurofurence-License.txt`. The optional Depth Anything V2 Small depth
model remains user-supplied. The full pre-release audit and its post-audit
addenda are recorded in `docs/release/RELEASE_AUDIT.md`.

Voluntary donations through [Buy me a coffee](https://buymeacoffee.com/marcurlus)
are welcome, but they are not a purchase of additional rights. Sponsorship does
not change the licence granted to any user, and it does not remove the
obligation to keep copyright and licence notices intact. The same link is
published in `.github/FUNDING.yml`, so GitHub displays it as the repository's
sponsor button.

All UI text is scaled through `theme::TEXT_SCALE` in `src/ui/theme.rs`
(currently `1.6`, i.e. 80% of the previous doubled size). Change that single
constant to resize every label, button and node caption consistently.

## Layout-only graph edits stay off the render path

Node positions, Backdrop framing, group open/close state, folded source
thumbnails and node renames are editor metadata. They are saved and undoable,
but they do not change the composited image. These actions now go through
layout-only helpers in `src/app.rs` instead of marking the project's render
state dirty, so clicking a group arrow or folding a File In preview no longer
triggers a full Viewer and thumbnail rebuild on a footage-heavy comp. Ordinary
content edits still invalidate and rebuild exactly as before.

A regression verifies that framing, closing, folding and renaming a node change
the persisted edit signature while returning no render invalidation. Full
validation passed with 947 library tests, 2 binary tests, a clean release
build, self-test, crash-test and an 8000×4737 headless render of
`MHC_Prep.noda` with `logs=None`.

## UI responsiveness: no more full-cache rebuilds for local edits

The UX audit showed that the perceived freeze was not caused by JSON cloning
or Curve Editor tessellation. It came from `rebuild()` clearing the entire
renderer: one parameter change re-decoded every plate in the comp, and source
thumbnails were re-rendered at full resolution into a 150×92 preview on every
rebuild. A four-zone audit with measured probes is in `docs/ux/`.

`rebuild()` now compares a global signature (format and colour management) and
a per-node signature (kind, parameters, inputs and bypass). A local edit only
drops that node and everything downstream of it through
`Renderer::invalidate_from`; unrelated branches and decoded footage stay in
cache. Thumbnails use a dedicated renderer with a 256 px decode cap, a fixed
320×196 render size and a signature that ignores proxy changes and layout-only
edits. Actions are applied before rebuild scheduling, so a new node appears in
the same frame. The full-resolution rebuild waits at least 1.2 s after the
last gesture instead of firing 200 ms after it.

The contextual shortcuts and feedback found by the audit were also corrected:
Delete removes selected keys over the Dope Sheet/Curve Editor instead of the
node, `F` frames the editor under the pointer, shelf categories no longer
advertise unbound shortcut badges, the rename field no longer holds a
continuous repaint loop, and autosave has a hard deadline so long editing
sessions cannot leave the project unsaved indefinitely.

Regressions cover layout-free signatures, downstream-only invalidation, the
autosave deadline and the rename interaction state. Validation passed with
951 library tests, 2 binary tests, the synthetic interaction benchmark, a
clean release build, self-test, crash-test and a headless render of
`MHC_Prep.noda`.

## Maximal UI optimisation: bounded Roto and Viewer-scoped invalidation

The second UX wave targeted `MHC_V01.noda`, a 4K comp with 14 Bezier Roto
shapes and an unconnected 3D branch. Moving a 3D Card still rebuilt the 2D
Viewer, and every Roto edit rasterised all 14 shapes over the entire frame.

`Viewport3D::is_interacting()` now joins the 2D graph in the continuous
interaction state, so gizmo drags defer pixel work until release. Render
signatures only cover nodes reachable from the active Viewer; a 3D branch
edit no longer serialises the Roto shape table or invalidates 2D pixels.
Each rebuild also logs per-stage timings in `session.log` so the next
bottleneck is visible without guesswork.

Roto rasterisation is bounded to each shape's feather-expanded rectangle and
cached by geometry. Proxy previews sample six Bezier segments per span, full
renders keep twelve, and the scene regression compares every bounded matte
against the original full-frame raster.

Measured on `MHC_V01.noda`:

* Roto proxy 0.50: **854 ms → 44 ms** (~19× faster).
* Roto full 1.00: **3441 ms → 175 ms** (~20× faster).
* Whole comp: **3769 ms → 626 ms** (~6× faster).
* Output PNG is byte-identical to the previous release.

Validation passed with 956 library tests, 2 binary tests, the interaction
benchmark, a clean release build, self-test, crash-test and a headless render
of `MHC_V01.noda`.

## CPU engine parallelism across the core operators

The Rayon work now covers the operators on the interactive path, not only
tracking and solving. `keying`, `degrain`, `filter_ops`, `normal_map`,
`uv_warp`, `channels_manager`, `roto`, `procedural_depth` and the shared
`depth_map::box_blur()` now use row-, column- or pixel-parallel loops. Every
parallel path writes into disjoint output buffers and collects results in
input order, so a given comp still produces the same pixels.

Roto remains deliberately layered: layers are still composited one at a time
in table order, but bounded rasters, eraser mattes, coverage application, paint
passes and the final mix are parallel inside each layer. Brush stamps stay
serial per stamp so `build_up` keeps stroke order. Motion-blur subframes render
in parallel and are collected before the serial reduction, preserving the
exact accumulation order.

Validation passed with 1017 library tests, 2 binary tests, a clean release
build, self-test and a headless `CameraTrack_V01.noda` proxy render. The
self-test PNG is byte-identical to the previous release.

## Camera Tracker solve crash hardening

The 2026-12-08 crash report pointed at `egui::hit_test` rather than the solver:
`hit_test.rs:269` unwrapped a missing widget hit on the main thread. Loading the
saved crash project and running its camera solve headlessly succeeds, so the
solver maths was not the failing path.

The Solve tab had two widget hazards that could produce that hit-test state:
`Solve Camera` and `Cancel Solve` were two separate `small_button()` call sites,
so the widget id changed while the pointer could still be over it, and the
solve progress bar requested `f32::INFINITY` width, creating non-finite widget
geometry. The toggle is now one button widget with a stable source location,
and every full-width inspector widget uses a finite measured width.

Validation passed with 1018 library tests, 2 binary tests, a clean release
build, self-test and a headless proxy render of the saved pre-crash comp.

## Rejected-track clean-up and honest quality bands

`Comps/CameraTrack_V02.noda` solves, but only 9980 of 21900 observations were
inliers at an RMS of 1.47 px. Decoding its stored `solve_data` explains why the
Track Quality table looked useless: 23 of 300 tracks never triangulated a 3D
point at all, 35 more produced a point that no observation supported, and the
remaining 242 sat between 0.72 and 2.90 px. Because the table judged every row
against a fixed 0.1 px "good" ideal, **all 300 rows read `reject`**, so the
column carried no information.

Three things changed.

*Quality bands follow the solve.* `good`/`weak`/`reject` are now decided by the
node's own **Inlier Threshold** and by whether the track has a point and an
inlier at all, using one shared `classify_tracks` classifier. The same
classifier drives the new button, so the label and the action can never
disagree. On V02 this reports 96 good, 146 weak and 58 rejected instead of 300
uniform red rows.

*One-click removal.* `Remove N Rejected Track(s)` deletes exactly those tracks
from the solver's own point curve: it drops the same slot from the static value
**and from every keyframe**, then remaps `track_exclusions` and `ground_tracks`
onto the surviving numbering and clears the now-stale solve snapshot so the
table cannot point at the wrong tracks. It is one undo step. Tracks owned by an
upstream `Tracking 2D` node are deliberately skipped and counted separately,
because that curve may feed other branches.

*The authored-point mapping was wrong.* Solver track ids are compacted whenever
the solver excludes or filters tracks, but the exporter derived each point's
authored index from the compacted block. With six exclusions on V02 the table
therefore named the wrong point, and deleting by that index would have removed
the wrong trackers. `AdaptedTracks` now carries an explicit `authored_points`
mapping that survives filtering, and the exporter and the clean-up both use it.

A measurement on the real project keeps the claim honest: removing the 53 dead
tracks leaves 247 points, but the re-solve lands at 1.47 px rather than
improving. The residual is not caused by bad tracks. The shot has almost no
parallax — the camera travels 0.103 world units at a scene depth of 0.987, a
baseline/depth ratio of 0.10, for 5.3° of total parallax and 0.38 px of median
motion per frame. Depth is barely constrained, so the solve cannot do better
with the measurements it has. Removing dead tracks is a clean-up, not a fix for
a low-parallax shot; more translation or a survey constraint would be. The lens
itself turned out to be the larger error — see the fSpy section below.

A pre-existing underflow in the Contact Sheet label badge (`cell_y + cell_h -
badge_h - pad` on a tile shorter than the badge) was also fixed; it panicked in
debug builds whenever a labelled sheet used tiles smaller than the glyph.

Validation passed with 1023 library tests, 2 binary tests, a clean release
build, and a self-test PNG byte-identical to the established baseline
(`5d61a90d…`).

## Measuring the lens instead of guessing it

The solve above was reached with `focal_known` off, and
`estimate_focal_length()` bails out immediately when `survey.is_empty()`. On a
shot with no survey the estimator therefore never ran: all 73 frames were solved
against the 50 mm seed. Sweeping the focal with the lens locked, everything else
untouched, shows what that seed was costing:

| Focal | RMS | Inliers | Median frame |
|------:|----:|--------:|-------------:|
| 120 mm | 1.5060 | 11399 / 21462 | — |
| 85 mm | 1.5999 | 9449 / 21462 | — |
| 50 mm (seed) | 1.3048 | 12077 / 21462 | 1.386 px |
| 35 mm | 1.4127 | 10241 / 21462 | 1.542 px |
| 28 mm | 1.2260 | 10630 / 21462 | — |
| 25 mm | 0.9446 | 14264 / 21462 | 0.963 px |
| 22 mm | 0.8711 | 14338 / 21462 | 0.907 px |
| 18 mm | 0.8623 | 14572 / 21462 | 0.932 px |
| 14 mm | 0.9188 | 14464 / 21462 | 0.954 px |
| 10 mm | 1.0306 | 14105 / 21462 | — |

The minimum is a broad basin from roughly 14 to 25 mm, and it is not an
artefact: the RMS rises again below 14 mm, and the improvement is uniform across
all 73 frames rather than carried by a few, so it is not an overfit to a subset.
Inside the basin the exact value is not identifiable from RMS alone — 18 mm wins
the aggregate, 22 mm the per-frame median, and the recovered baseline/depth
ratio still moves between 0.080 and 0.128. Only a survey pins that down. What
the sweep does settle is that 50 mm sits outside the basin, and that a *longer*
lens is worse, not better.

### Importing an fSpy project

fSpy measures a camera from vanishing points traced on a single still, so its
answer is independent of the solve and immune to the parallax limits above.
`Import fSpy…` in the Camera Info section reads a `.fspy` project and writes
`focal_known`, `focal`, `cx` and `cy`.

The project file is a small binary container, not plain JSON: a `fspy` file id,
a format version, the state and image sizes, then the JSON state. The state
carries `horizontalFieldOfView` rather than a focal length, so the focal is
derived — and that derivation has a useful property. The solver consumes
`focal_mm / aperture_mm`, and

```text
focal_mm / aperture_mm = 1 / (2 tan(hfov / 2)) = focal_px / image_width
```

so the ratio is fixed by the field of view alone. An imported focal is therefore
geometrically correct even when the declared sensor width is wrong; only the
millimetre label moves. `engine::fspy` keeps both readings and exposes
`focal_ratio()` so the distinction is visible rather than implied.

The reader is written from the published format description; no third-party code
is copied. It rejects a wrong file id, an unsupported version, a truncated state
or image blob, a `cameraParameters` block that is null (fSpy writes that while
the vanishing points are still invalid), a state that is not JSON, and a field
of view outside 1–179°. The status line reports the field of view, the derived
millimetres, the sensor width they were derived against, the still resolution
and the principal point, so a mismatch with the comp is visible without guessing.

Because fSpy calibrates a still, it gives the intrinsics and not the camera
path: it assumes a static camera and cannot recover a 73-frame move. Use it for
the lens, and the solve for the motion. Its model is a pinhole with no
distortion, so on a wide lens the vanishing points are biased by barrel
distortion — prefer the most central straight lines and model `k1` afterwards.

### A dead control removed

The Camera Tracker's Track tab exposed a `Reference Frame` field that the 3D
solve never read. Re-solving with it set to 1, 12, 36 and 60 produced
byte-identical results, and `reference` appears nowhere in `tracking3d.rs`,
`tracking3d_adapter.rs`, `tracking3d_export.rs` or `tracking3d_solve.rs` — only
the 2D tracker reads it, to pick the untracked base frame. The field is now
hidden on every tab. It stays in the model so existing projects keep loading,
and `camera_tracker_param_visible` carries the rule with tests behind it so the
control cannot quietly return.

## Why a cleaned-up project stopped solving

Removing rejected tracks and then pressing Solve produced no result at all. The
progress bar ran, and the panel came back with its previous numbers. Two
separate faults were behind that, and both are fixed.

The first is a reporting fault. `solve_camera_tracks` answers `None` for six
different causes, and the caller turned every one of them into "solve failed:
need at least 8 shared tracks across two frames". On the project in question
109 tracks were shared by every one of the 73 frames, so the message named the
one thing that was not wrong. The failure was diagnosed inside the solver — the
bootstrap could not constrain depth — and then dropped by a `?` on the line
that read the result. The solver now has `solve_camera_tracks_verbose`, which
returns the reason; the `Option` entry point stays as a wrapper for callers
that only need "did it work".

The second is the actual cause: the track filter. With `Filter Tracks` on and
`Maximum Track Error` at 0.18 px, `apply_track_filters` kept **1 of 109**
tracks, because that gate is compared against the solve's per-track residual
and the shot solves at about 1.3 px. One track cannot bootstrap a camera. The
filter is a heuristic layered on top of the measurements, so it must not be able
to turn a solvable project into an unsolvable one: when honouring it would leave
fewer tracks than the bootstrap needs, the error gate is skipped, the authored
exclusions are still applied, and the status line says so —

> track filter skipped: a 0.18 px maximum track error would keep 1 of 109
> track(s), below the 8 needed to bootstrap

The default for that parameter was 0.15 px, which no real footage meets; it is
now 2.0 px, which sits below the 3 px inlier threshold and above the residual a
1080p solve actually produces.

A third fault made both of the above invisible. A failed solve wrote its reason
only to the transient status bar, never to the node, so the Solve panel kept
showing the numbers from the previous run. It now writes `solve_status`, so the
reason survives and sits next to the numbers it explains.

The `Average Solve Error` band had the same defect the per-track table had
before it: a fixed `acceptable (< 0.1 px)` gate. A 1080p shot solves at about
1 px, so every genuine solve read "too high, refine the tracks". The band now
derives from the Inlier Threshold — under half of it is good, under it is
acceptable, above it is poor.

## Camera Tracker inspector: layout and legibility

The explanatory text in the 3D Camera Tracker panel was set at 9 pt, which was
unreadable at the inspector's default scale. It went to 18 pt, which then read
as oversized and pushed the paragraphs over the whole panel, so it settled at
**13 pt** (`CAM_TRACKER_TEXT`) with headings at 14 pt — above the app's 11.5 pt
`Body` style, so the prose still stands apart from the labels it describes. The
rows that share a line with that text wrap instead of clipping.

The whole node follows those two constants, not just the paragraphs. The
per-track table was still drawing its header row, its cells and its `validity`
verdict at the default `Body` size, which left the table visibly smaller than
the text around it; it now uses the node's body size throughout. A regression
test (`camera_tracker_text_stays_in_the_readable_band`) holds the size inside
12–15 pt and the heading exactly one point above the body, because drifting to
either extreme has already been reported once.

Two controls also moved to where the information they consume lives:

* `Import fSpy…` moved from Solve to **Camera**. It writes the focal length and
  principal point, so it belongs beside the fields it fills, not beside the
  button that consumes them. Solve keeps a one-line pointer to it.
* `Ground Reference` and `Build Ground Survey` moved from Solve to the **top of
  Export**, as a `Ground Survey` section. The survey is what turns an
  arbitrary-scale solve into a metric one, so it comes before the exports that
  consume the scale.

## Live viewer drags and Graph Editor `F` framing

The Transform 2D gizmo now follows the pointer exactly, but a downstream Color
Wheel or mask still arrived a beat late. The reason was rebuild scheduling:
while any pointer was down, every dirty frame was deferred as if it were a node
layout gesture. Viewer parameter edits now set `viewer_edit_pending`, so a drag
requests an immediate **Preview** rebuild; node-layout drags keep the old
deferred behaviour and the full-resolution refresh still waits for release.

Plain `F` over an animation editor had a separate routing bug. Every hover
inside either editor went to the dope-sheet branch, whose plot rect is
`Rect::NOTHING` while the Curve Editor is visible. `framed_time_view()` then
fell back to 80 px, so a 34-frame selection occupied about 77 px and stayed
glued to the left of a 490 px plot. The shortcut now resolves a distinct
`Timeline`, `DopeSheet` or `CurveEditor` target and frames the keys with that
editor's own plot. Curve geometry is also retained across tab switches, so the
first `F` after returning to the Curve Editor is correct.

## Contrast Lum: narrow slider, free numeric entry

`ContrastLum.contrast` deliberately draws a slider over 0.75–1.25, around the
neutral value of 1.0, while the parameter itself keeps its authored 0–4 range.
That separation broke on repaint: `egui::Slider` clamps the value it is handed
to its own range, so typing `2.0` in the numeric field was silently reduced to
`1.25` on the next frame.

Narrow slider windows now drive a clamped **copy** of the value, the same
mechanism already used for Adjust HSV's unbounded Value. The slider stays
limited to its useful band; the numeric field accepts and keeps any authored
value. A headless inspector test types `2.0`, repaints three times and checks
that the parameter is still `2.0`.

## 3D Camera backdrop and FBX import

3D Camera can now carry two authoring aids that stay inside the node instead
of becoming scene objects.

**Backdrop.** `Show Background`, `Background Image`, `Background Opacity` and
`Plate Distance` live in the **Backdrop** parameter group. The still is loaded
from disk, downsampled to the viewport's 512 px texture cap and drawn as a flat
plate in front of the lens, sized from that camera's own focal length and film
back so it fills the frame exactly when the pane looks through it. It is drawn
before the grid and every scene object, and it is never added to the compiled
scene: it cannot be picked, moved with a gizmo, or rendered by Scanline Render.
A failed decode is cached so a missing file does not retry on every repaint.

3D Camera also has an **IMG** socket. Wire any comp branch into it to use that
node's current frame as a live backdrop instead of the still from Parameters;
the plate is rendered at the same proxy scale as the Viewer and animated nodes
follow the playhead. While IMG is connected, `Show Background` and
`Background Image` disappear from Parameters and the file picker cannot be
used — disconnect the socket to go back to the disk still. `Background Opacity`
and `Plate Distance` still apply in both modes. The connected plate is as much
a viewing aid as the still: it is not part of the compiled scene and cannot be
rendered by Scanline Render.

**FBX import.** `Import FBX…` sits just under the 3D Camera header. It reads
both ASCII and binary FBX 7.x files with a dependency-free
reader, selects the first animated camera (or the first camera if none is
animated), and replaces the camera node's transform, focal-length and film-back
curves with linear keys at the exported sample frames. `FBX Unit Scale`
defaults to `0.01` because FBX stores centimetres; change it for files authored
in another unit. Imported animation is mapped from FBX ticks using the project
FPS and rendered onto the node's existing channels, so it can be edited like
any other Noda keys.

The reader intentionally covers camera data only: mesh materials, lights,
constraints, cameras with zlib-compressed curve arrays and non-camera
animation are ignored. Z-up files are converted with `(x, y, z) → (x, z, -y)`,
and Euler rotation components are mapped directly rather than rebuilt from a
DCC's full rotation stack.

## 3D Scene node graph tile

The `3D Scene` hub now grows with its socket list in the node graph. It uses
one 20 px row per object socket plus the CAM row, so a fresh two-object hub is
150×60 and a five-object hub is 150×120 — the tall tile from the supplied
reference, with the left-edge object dots evenly spaced and a title strip that
grows with the box. CAM stays centred on the top edge and OUT on the bottom
edge, so existing wiring conventions and `F` framing follow the larger node.
This is graph presentation only: scene compilation and rendering are unchanged.

## Parameter drawers

The 3D Camera Parameters panel follows the target artist layout: **Import
FBX…** sits directly below the header, **Translate**, **Rotate** and **Scale**
stay open, and **Lens**, **Distortion** and **Backdrop** start folded. Click a
group title or its triangle to expand or collapse it; the state is remembered
per node for the session. Clip planes live inside **Lens** and FBX unit scale
inside **Backdrop**.

The same drawers now apply to every node that declares parameter groups,
except **Viewer**, **File In** and **File Out**. Those three also hide their
animation controls entirely — no AutoKey, Key All, Clear Keys or per-parameter
key squares — because they read, write or display a frame rather than author
one. File Out additionally has no Viewer action anywhere in the UI. Primary
groups on other nodes such as Translate/Rotate/Scale stay open; secondary
groups such as Options, Performance, Sampling, Output and solver/report groups
start folded. Nodes whose parameters have no group keep their existing flat
grid.

The marker is a filled triangle, matching the one beside **Driven controls**,
so it cannot be mistaken for the outlined key squares on the right of each
row. Hovering a parameter title explains what it does when parameter tooltips
are enabled in **Edit → Preferences…**; the reset hint stays available even
with tooltips off.

Drawer titles are drawn two points larger than the parameter names
(`theme::DRAWER_TITLE` = 12.5 against `theme::PARAM_LABEL` = 10.5), and both
sizes are shared constants, so every node — including the hand-written Roto,
Retime and ColorLookup panels — reads at the same scale.

**Link X/Y** is per drawer rather than per node: **Translate**, **Scale** and
**Pivot** on Transform each carry their own checkbox in the value column of
their header row, so linking a move never drags the scale with it. Nodes whose
linkable pair sits outside any group, such as Corner Pin's four corners, keep a
single node-wide toggle in the **Controls** row.

## Temporary 3D Camera Tracker distribution gate

This build intentionally disables **3D Camera Tracker** while that solver is
being fixed. It is no longer offered in the shelf, the Add Tool menu or the
node creation menu, and the script console refuses `CameraTracker3D(...)`.
Auto Track, Solve, validation-scene and solve-export actions also refuse to run
on a tracker left in an older project, with a clear status message.

Every other tool stays active, including **3D Camera**, FBX import, backdrop
plates, 3D Scene, cards, lights, models, projectors and Scanline Render. The
tracker definition stays in the model so saved projects still load. A
development build can restore the solver by flipping
`CAMERA_TRACKER_3D_ENABLED` in `src/model/node.rs` back to `true`.

## Current limits

* The 3D workspace covers cards, cameras, lights, imported GLB meshes, 3D
  text, particle emitters, PBR materials and deterministic CPU/GPU shadows, but
  not general raytracing or an OpenGL-style Z render into the 2D stream —
  `Scanline Render` returns a normal RGBA image, and depth for 2D defocus still
  comes from a depth pass rather than the 3D scene. The CPU renderer is the
  deterministic reference; the `wgpu` renderer is opt-in. Cards are subdivided
  control meshes (10×10 by default, editable) with cylindrical Bend; more
  deformation operators remain open. Camera projection is a single-plate,
  first-enabled-projector pass: projectors are not layered and there is no
  separate projection depth or occlusion pass.
* Animation covers every typed parameter with Constant/Linear/Smooth/Bezier
  interpolation, a dope sheet and a curve editor. Discrete values step on the
  keyed frame and appear in the dope sheet rather than as meaningful curves.
  There is no dedicated shape-key editor; mask points animate through the
  shared parameter system.
* CPU rendering remains canonical. The `glow` GPU path is preview-only and
  covers a small set of shader-friendly native 2D nodes, while the separate
  `wgpu` path renders the opt-in 3D scene backend. Export, tracking, masking,
  unsupported native nodes and the OFX host stay on the CPU. GPU-dependent
  OFX plugins are still out of scope. The GPU display shader only implements
  the four legacy transfer functions, so colour-managed comps use the CPU
  display path until a baked 3D LUT lands.
* Colour management covers the transform types the ACES CG config uses:
  matrices, exponents, exponent-with-linear, log, range, CDL, groups, named
  transforms, builtin styles and the ACES 2.0 output transforms. A config built
  on `FileTransform`, `FixedFunctionTransform` or `GradingPrimaryTransform`
  loads, but those transforms are reported as warnings rather than silently
  approximated. The bundled config's one look (`ACES 1.3 Reference Gamut
  Compression`) is an unimplemented builtin style and is not selectable; it is a
  creative LMT rather than part of the viewing chain.
* The Natron-style tools are simplified native equivalents: ColorLookup has
  editable per-channel curves but does not import external .cube LUT files,
  ZCompose reads depth from a selected channel instead of a dedicated Z input,
  Defocus uses a variable-radius box blur rather than a physically calibrated
  lens model,
  Lightwrap uses a single blurred halo rather than a separate wrap matte,
  IDistort supports Nearest/Bilinear rather than the full filter list,
  DirectionalBlur and Godray approximate transform-based sampling with a fixed
  CPU sampler, Soften uses Noda's separable blur instead of CImg's
  recursive Gaussian/deriche filters, GridWarp uses one Catmull-Rom mesh
  with a capped inverse field rather than Fusion's multi-mesh solver, and
  Roto provides layered vector shapes plus brush/eraser/clone/reveal paint
  strokes with planar-track follow, but not Natron's comp-node layers,
  multi-stroke pressure curves or GPU paint engine.
* OpenFX support covers image effects with Source/Output/Mask clips and basic
  typed parameters. Custom parameter UIs, OFX animation suites, deep data and
  arbitrary extra clips are not exposed yet.
* EXR is supported for both input and output: multilayer files, 32-bit float
  samples and any named channel can be read. Deep EXR data is not supported.
  Cryptomatte decoding covers flat `uint32_to_float32` sets with a header or
  sidecar manifest; deep Cryptomatte data is not supported. Output is float
  EXR, 10-bit DPX, H.264 MP4 or ProRes MOV in addition to PNG.
* Rotoscoping and painting are available through Roto's shape and paint items;
  LumaKey, ChromaKey, DiffKey, Speck, SpeckColor and Cryptomatte still generate
  keys or clean plates from image content. Speck implements the PIK/IBK
  clean-plate difference, despill, masks and output modes on the CPU, and
  SpeckColor implements a native PIKColor-style pseudo clean plate, but the
  pair does not expose the reference PyPlug's internal group graph, Python
  callbacks or exact CImg filter kernels. The two native tracker
  nodes do not yet expose Fusion-style multi-pass motion estimation, RANSAC
  refinement over arbitrary user features, or direct linking of tracking data
  to a separate Transform node — they render their own transform output.
* The native expression language is intentionally small: it has functions and
  `if(...)`, not statements, loops, arrays or user-defined functions. Wiggle
  uses deterministic value noise rather than any vendor's exact random stream,
  and loop helpers replay the current parameter's stored keyframes only.
* Python expressions use the system Python 3 shared runtime (Python 3.12 or
  newer via the stable ABI) and run on the UI thread, so a long-running script
  can stall the interface. The console exposes stored parameter values, not
  rendered image data, and each line is independent rather than a persistent
  interpreter session. Arbitrary Python has full process access; only run code
  you trust.
