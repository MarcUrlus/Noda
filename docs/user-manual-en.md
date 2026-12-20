# Noda — User Manual

*User manual — 0.12.1. Node and parameter names keep their exact English
interface spelling; this is the companion to the French manual in
`docs/manuel-utilisateur-fr.md`.*

## 1. About Noda

Noda is a node-based float compositor written in Rust. It imports stills,
sequences and movies, applies 2D and 3D operators, then sends the result to
the viewer or writes it to disk. A project is a JSON `.noda` file containing
the graph, parameters, animation keys, expressions and colour settings.

Master intentionally leaves two workstreams out: **VDB Volume** and **3D
Camera Tracker**. Their nodes still load from saved
projects but are absent from the shelf and skipped by the renderer, with a
message in the render log. Their code lives on dedicated branches and can be
restored in a development build by flipping the matching constant in
`src/model/node.rs`.

The portable Windows build needs no installation and no administrator rights.
`noda.exe --selftest` renders a reference image and is the quickest way to
check an installation. The engine reads multichannel EXRs, DPX/TIFF sequences
and, with FFmpeg, movie inputs and a wide range of output codecs. The Windows
portable ZIP carries FFmpeg in `ffmpeg/bin`; Noda also finds it beside
`noda.exe`, on `PATH`, or through `FFMPEG` / `FFPROBE`.

## 2. Core principles

### 2.1 The graph is the composition

A node is an operator; a connection (a “noodle”) carries an image or data.
Evaluation is **pull-based**: the viewer or a FileOut asks its input for a
frame, each node computes only what is needed, and an LRU cache avoids
recomputing unchanged branches. It keeps up to 1 GiB of rendered images and
512 MiB of decoded sources — enough to hold the intermediates of a branched
4K comp during interaction. The cache is keyed by
`(node, frame, width, height)`.

A `Reformat` or `Merge` also acts as a **checkpoint**: when everything feeding
it is time-independent, its last result is kept as a snapshot and reused on
later frames, so the upstream comp is not rebuilt for every frame. The snapshot
is dropped as soon as an upstream node changes (parameter, connection, bypass),
the format or colour configuration changes, or an animated source (movie,
sequence, keyframe) enters the branch. The snapshot cache uses at most half the
render cache budget.

There is no separate 3D document: a scene is a **reading of the graph**.
`Scanline Render` consults a `3D Scene` hub that gathers the camera, planes,
lights and transforms. The result becomes an ordinary RGBA image again and can
feed any 2D node.

### 2.2 Linear, floating-point, premultiplied images

The engine works in linear **premultiplied** `f32` RGBA, with a default format
of 1920 × 1080. Colour controls operate on straight values and then
re-premultiply. Exposure is expressed in stops (`×2^ev`).

During interaction the viewer uses a full / ½ / ¼ proxy and returns to full
resolution after a short idle. Pixel-sized parameters are scaled with the
proxy, then the logical frame size is restored, so framing stays stable while
dragging controls.

### 2.3 Universal Mask and Strength

Almost every node has a **Mask / Matte** socket. The channel driving the matte
is chosen in the **Mask** section of the inspector: Alpha, Red, Green, Blue or
Luminance, with **Invert** and a combine mode (**Multiply**, **Add**,
**Subtract**). The matte blends the unmodified input with the processed
result; for a generator the unmodified state is transparent.

The final **Strength** control interpolates between the input image and the
node’s result: 1 applies the operation, 0 leaves the composition unchanged.
Strength is applied before the mask. `FileOut` and `Viewer` have no Strength.

### 2.4 Sockets and reading the graph

Ports are arranged for vertical reading: the primary input (**Input**,
**Source**, **Background/B**) is on top, foreground (**Foreground/A**) on the
left, mask on the right and output at the bottom. Noodles leave from the bottom
and magnetically snap to the nearest compatible input within 28 px. Noodles
are always grey: their colour never signals an error. Socket colours are
shown only on the port dots, to distinguish image, matte and data links
(tracks, scene, material, camera).

`Ctrl`+click a noodle to insert a `Null`. Drag an existing node onto a noodle
to splice it between the two ends. `Alt`+click a port or noodle to disconnect.
Dragging a matte generator (Roto, Cryptomatte or a Key node) onto a node body
connects it straight to that node’s Mask input.

### 2.5 Parameters, keys and expressions

Every parameter — numbers, colours, Vec2 values, text, enums, points, curves
and file paths — can be animated. A key stores an exact frame, a typed value,
an interpolation mode and optional Bezier handles. Modes are **Constant**,
**Linear**, **Smooth** and **Bezier**. Curves may overshoot key values when
handles are pulled past neighbouring keys.

The **Dope Sheet** shows one row per channel and a clip bar per node; the
**Curve Editor** shows a channel tree and a gridded curve plot. Curves, keys
and Bezier handles use fixed axis colours: X/R is pure red, Y/G is pure green
and Z/B is pure blue. Scalar parameters named for an axis — `Translate X`,
`Rotate Z`, `X Scale`, `radius_y`, … — follow the same colours; parameters with
no axis keep the neutral palette. The wheel zooms around the pointer,
middle-drag pans, `F` frames the selection and `A` selects every visible channel.

A parameter can also carry a native or Python expression. The **Script** tab
calls nodes and parameters by their class names, for example `Blur1.radius`.
Expressions are evaluated alongside keys and share the render cache.

Every node can now be renamed from the **Parameters** panel as well as from the
Graph Editor. The node name at the top of the inspector is an editable field:
press Enter or click away to commit, Escape to cancel. It uses the same duplicate
name handling and rewrites native/Python expression references exactly like a
canvas rename, so animation links and `node("Name")` calls keep working.

Every node header also has an **Info** button. It opens a floating window with
the tool description, workflow notes and long explanations; those notes are no
longer written directly into the Parameters panel. Close the window with its
**Close** button or the window's own × control.

### 2.6 Colour and display

Noda includes its own OpenColorIO-compatible engine. The official ACES config
is embedded, so no external install is needed. Working space, display device,
view and config path are stored **in the project**, so two machines show the
same picture.

The viewer’s **View:** menu selects the OCIO view. Display-referred formats
(PNG, TIFF, TGA, DPX, movies) go through that transform. EXR deliberately
stays scene-linear and premultiplied: baking a display transform into an EXR
would destroy the render. `ColorSpace` converts between named spaces in the
config.

### 2.7 Output and rendering

`FileOut` is a terminal sink: one image input, no Mask and no output socket.
Its inspector offers **Render** for the current frame and **Range** for the
Timeline's green in-point to red out-point selection, not the separate project
render range (B). Both buttons render in the background and show a
`FILE OUT Rendering` progress card on the viewer. Output keeps the resolution
of the image entering FileOut; a 4K plate in a 1080p project exports 4K. Insert
`Reformat` before FileOut when a project-sized deliverable is required. The
selected Format is authoritative for both encoding and extension: Render writes
that format too, using a numbered one-frame movie for movie choices so the
Range output is not overwritten.

Available formats include PNG 8/16-bit, TIFF 8/16-bit, TGA, EXR half/float,
DPX, MP4 H.264/H.265, MOV ProRes 422 LT/HQ, ProRes 4444, DNxHD and Qt RLE.
A run of `####` in a path is replaced by the zero-padded frame number;
`%04d` is accepted as an alias. Movies are streamed through a single FFmpeg
process.

### 2.8 Performance and undo

Pixel loops use Rayon. Preview bytes are scaled before f32 conversion, and the
image cache keeps the most recent frame even when it exceeds its byte budget.
A whole drag — node, gizmo, slider or grid point — is one undo step, as is a
complete tracker analysis. History keeps 32 edits. Playhead, selection and
viewer choice do not consume history.

## 3. Interface

| Area | Purpose |
| --- | --- |
| Top menu | File, Edit, Tools, Viewers, Render, Workspace, Help. |
| Node View | Graph, Dope Sheet and Curve Editor. Click or drag on empty canvas clears the selection; `F` frames; `J` opens bookmarks and `Ctrl+J` adds one. |
| Viewer | RGB/RGBA and single R/G/B/A channels, alpha, LUT, exposure, gamma, OCIO view, zoom/pan and pixel probe. The Layout menu in the header — also in the right-click menu of the image and of each 3D pane — offers 1, 2 or 4 views for both image and 3D panes, plus gizmos. In a 2- or 4-pane image layout each secondary pane has a `Source` menu: pick any graph node or `Follow Viewer`. Each pane keeps its own picture, zoom and fit. Choosing `1` returns to the single editing Viewer. |
| Tools | Nine-category shelf: Image, Color, Filter, Key, Layer, Transform, 3D, Other, OFX. Press `Tab` over the graph for the same searchable, category-grouped menu; right-click only opens node/backdrop context menus. |
| Parameters | Inspector for the selected node: editable node name in the header, Controls, node sections, Mask, Inputs and Strength. Also Script, Project and Info tabs. |
| Timeline | Transport, current frame, ruler, In/Out markers and render progress. `B` with no selection opens Project Settings. |

The Viewer channel menu distinguishes **RGB** (opaque, alpha ignored) from
**RGBA** (alpha preserved). Both views use the image's stored alpha state:
premultiplied RGB is divided by alpha, while straight or opaque RGB is shown
as stored. **R**, **G** and **B** always show straight channel values.

Four workspaces are available from the **Workspace** menu. Each pane can be
detached into a real Windows window, resized, maximised and docked again; their
layout is saved in `preferences.json`, not in the project. `Ctrl+Space` opens a
fullscreen viewer with only the timeline below it.

The Viewer header also has a **Duplicate** button, mirrored in the **Viewers**
menu as **Duplicate Viewer Window**. It opens a second, always-floating
*Viewer — Control* window that follows the active Viewer result, frame, channel
and display settings. That window is read-only: it has no tools, gizmos or
selection, and its own Fit framing cannot disturb the Viewer you are editing.
Put it on a control monitor, keep manipulating masks or 3D objects in the main
Viewer, and both windows show the same rebuilt picture. Its position, size and
maximized state are saved per workspace; close it with **Close**, the menu item
or the native window close button.

### Welcome window, updates and quitting

At startup a **Welcome to Noda** window appears. Click elsewhere in Noda or
press **Continue** to close it; clicks inside the window, including the
checkbox, do not dismiss it. Its checkbox opts in to a GitHub update check:
ticking it starts the check immediately and the window closes when the result
arrives. Noda reads the latest public release, compares it with the running
version and, when a newer release exists, downloads the portable archive for
this platform into the user's Downloads folder. The choice is remembered in
`preferences.json` until you uncheck it. Noda never installs the download or
replaces the running executable.

**File > Quit** and the native window close button both open **Quit Noda**.
**Save** writes the current project and exits, **Abort** exits without saving,
and **Cancel** keeps the session open. If no file has been saved yet, **Save**
opens the Save As dialog; cancelling that dialog leaves Noda running.

### File menu and recent projects

**File** carries New, **Open…** (`Ctrl+O`), **Open Recent**, Import Media…,
Project Settings…, Save (`Ctrl+S`), Save As…, Render Current Frame, Render Range
and Quit. **Open Recent** keeps the ten most recent projects, newest first:
opening or saving a project moves it to the top, and the same file reached
through a different spelling is moved rather than duplicated. Each row shows the
file name qualified by its folder, with the full path in the tooltip. A project
that has been moved or deleted stays listed but greyed out until it is picked
once — which drops it with a status-line note — or until **Clear Menu** empties
the list. The list is stored in `preferences.json`, so it survives restarts and
is shared by every project.

### Main shortcuts

| Key | Action |
| --- | --- |
| `Ctrl+N` / `Ctrl+O` / `Ctrl+S` | New / open / save |
| `Ctrl+Z` / `Ctrl+Shift+Z` / `Ctrl+Y` | Undo / redo |
| `Ctrl+C` / `Ctrl+V` | Copy / paste nodes in Noda’s internal clipboard |
| `Alt+I` | Create an instance (shared knobs) of the selected node |
| `Delete` / `Backspace` | Delete the selection |
| `Space` | Play / stop |
| `B` | Bypass the selected node, or open the Project tab when nothing is selected |
| `F` | Frame the selection, all nodes, or the timeline range |
| `A` | Toggle Graph ↔ animation editor |
| `K` | Key every parameter of the selected node |
| `M` / `O` / `G` / `T` | Add Merge / Roto / Grade / Transform |
| `V` | Connect the selected node to Viewer 1, creating it if needed |
| `V` then `2`–`9` (`V2`…`V9`) | Retarget that selection to the matching numbered Viewer |
| `1`–`9` | Show the matching Viewer node |
| `Shift+X` | Swap Foreground and Background on Merge/ZCompose/Lightwrap |
| `Ctrl+click` noodle | Insert a Null |
| `Ctrl+click` node | Remove a node from the selection (or add it back) |
| `Alt+click` port | Disconnect |

The complete, maintained shortcut sheet is `docs/KEYBOARD-SHORTCUTS.md`. It ships
in every portable ZIP and must be updated in the same commit as any shortcut
change.

## 4. Typical workflows

### 4.1 Composite a shot

1. Add `FileIn` and choose a file or sequence. Enable **Image Sequence** for a
   numbered run, then set First/Last/Step and Timeline Start.
2. Add a keyer — `LumaKey`, `ChromaKey`, `DiffKey`, `Speck` or `Cryptomatte` —
   and connect its matte to the target node’s Mask input.
3. Feed the background plate into the `Merge` Background socket and the keyed
   element into Foreground.
4. Correct with `Grade`, `ColorCorrect` and `Transform`, then send to a
   `Viewer` and finish with a `FileOut`.
5. Set **Render Range** in the Project tab, then click **Range** on the
   FileOut.

### 4.2 Track and stabilise

1. Select `Tracking2D`, place points in the viewer and run Track Backward /
   Forward / Both. Adjust pattern and search sizes.
2. Connect its Tracks output to a `Transform`, or export it to a
   `CameraTracker3D` in builds where the solver is enabled.
3. `PlanarTracker` works the same way with four corners and offers corner pin,
   stabilisation or centroid translation.

### 4.3 Build a 3D scene

1. Create `3D Scene` and attach a `3D Camera` to its CAM socket.
2. Add `3D Card`, `3D Light`, `3D Model`, `3D Text`, `3D Particles` and/or
   `3D Projector` to the Object sockets.
3. Use `Transform 3D` as a parent pivot and `3D Material` as a PBR override
   for a model.
4. Feed the hub into the Scene input of `Scanline Render`. Its image can then
   pass through any 2D node.

On `3D Camera`, `3D Projector`, `3D Card`, `3D Text`, `3D Light`, `3D Model`
and `3D Particles`, the Translate and Rotate drawers have no **Link X/Y**.
The Scale drawer — Size for 3D Card — carries a **Lock Scale** checkbox instead,
also available in the 3D viewport toolbar. Locking it makes the scale slider and
gizmo inert, while typed values remain editable. **3D Model** and **3D Card**
also have **Uniform Scale** beside Lock Scale, in both the Scale/Size drawer
and the 3D toolbar. On 3D Model it links Scale X/Y/Z; on 3D Card it links Width,
Height and Scale Z. Any edit to one of those three, including a gizmo scale
drag, writes the same value to all three. The square pivot handle always scales
uniformly. Other 3D nodes keep independent axes.

The 3D view offers **Textured** and **Lit** toggles. Cards and models show
their colour plate, while scene lights tint and attenuate surfaces; the
wireframe is still drawn over the preview so editing handles stay readable.
3D Text has no plate: on the `Mesh` path it appears as a shaded solid once
**Fill** is enabled. Final output is still rendered by `Scanline Render`.

### 4.4 Work with instances

`Alt+I` creates a separate tile whose knobs stay linked to the master node and
to every sibling instance. Input wires remain local to each tile. The amber
**I** badge identifies an instance; the inspector offers **Detach** (Nuke’s
Declone). Deleting the master makes its instances independent. `Ctrl+C` /
`Ctrl+V` always create independent nodes.

## 5. Node catalogue

The following sections describe the 94 types defined in the model, including a
few legacy nodes no longer shown in the shelf. “Sockets” gives the exact socket
order in the graph. `Mask` denotes the universal matte socket; other names are
the labels shown on the node. The listed settings are the exact inspector
labels, excluding the universal **Mask Channel**, **Invert Mask**,
**Mask Combine**, **Strength** and **Accelerate Preview** controls documented
above.

### 5.1 Image

#### `FileIn`

- **Role:** Read a still, movie or full EXR channel set from disk.
- **Sockets:** `Mask`
- **Settings:** `File`, `Premultiply`, `Input Space`, `Sequence › Image Sequence`, `Sequence › First File`, `Sequence › Last File`, `Sequence › Frame Step`, `Sequence › Timeline Start`, `Proxy › Build / Use Proxies`, `Proxy › Proxy Scale`, `Proxy › Proxy Folder`.
- **Proxies:** a still whose long edge is at least 4096 px automatically writes 1/2, 1/4 and 1/8 PNG proxies to a `NodaProxies` folder beside the media. Interaction reads **Proxy Scale** (¼ by default) and resizes it to the normal interaction size; full renders and exports still use the original file. The **Proxy** button next to **File** forces generation for any still. **Proxy Folder** overrides the output directory; **Full** stops proxy reads without deleting the files. Opening a project rebuilds missing proxies in the background for `FileIn` nodes with **Use Proxies** enabled and **Proxy Scale** other than **Full**, at the current frame. Movies are never copied into still proxies.
- **Drag & drop:** drag image or movie files in from Explorer/Finder. Drop on a `FileIn` under the pointer, or on the selected `FileIn`, to fill that node; drop elsewhere to create a new `FileIn` at that spot. Numbered siblings load immediately as a sequence with the project range, and movies adopt their format, FPS and range. Multiple unrelated files create one node each; frames from the same series collapse into one sequence. Non-media files are ignored.
- **If FFmpeg is missing:** the status line reports that `ffmpeg.exe` / `ffprobe.exe` must be placed beside `noda.exe` or in `ffmpeg/bin`, or that `FFMPEG` / `FFPROBE` must point to them. No administrator rights are needed for the portable folder.

#### `FileOut`

- **Role:** Write the result of the tree to disk.
- **Sockets:** `Input`
- **Settings:** `File`, `Format`, `Frame Rate`.
- **Render / Range:** both act on this FileOut. Render writes the current frame;
  Range writes the Timeline green/red in/out selection. A `FILE OUT Rendering`
  card shows progress on the viewer while either job runs.
- **Format:** both buttons write the selected format. A movie format gives Render
  a numbered one-frame clip at the FileOut's frame rate (`Test.0018.mp4`) rather
  than overwriting the Range clip. The selected format also replaces the path's
  extension: `out.png` becomes `out.0001.exr` when EXR is chosen.
- **Resolution:** stills and movies inherit the incoming image size, independent
  of the project format.

#### `Background`

- **Role:** Solid colour field at project resolution.
- **Sockets:** `Mask`
- **Settings:** `Colour`, `Use Project Format`.

#### `ColorWheel`

- **Role:** Generated hue wheel.
- **Sockets:** `Mask`
- **Settings:** `Radius`, `Saturation`, `Rotate`, `Value`.

#### `Ramp`

- **Role:** Two-colour linear gradient.
- **Sockets:** `Mask`
- **Settings:** `Colour A`, `Colour B`, `Start`, `End`.

#### `Noise`

- **Role:** Fractal value noise.
- **Sockets:** `Mask`
- **Settings:** `Scale`, `Octaves`, `Seed`, `Monochrome`.

#### `Checkerboard`

- **Role:** Checker pattern for transforms.
- **Sockets:** `Mask`
- **Settings:** `Colour A`, `Colour B`, `Cell Size`.

#### `Roto`

- **Role:** Layered Natron-style rotoscoping shapes with feather and transform.
- **Sockets:** `Source` · `Mask`
- **Settings:** `Format`, `Format › Width`, `Format › Height`, `Items › Shapes`, `Items › Layers`, `Items › Active Shape`, `Active Shape › Shape`, `Active Shape › Enable Feather`, `Active Shape › Feather`, `Active Shape › Invert`, `Active Shape › Points`, `Output › Components`, `Output › Mix`, `Motion Blur › Motion Blur`, `Motion Blur › Shutter`, `Motion Blur › Shutter Offset`, `Viewer › Overlay Color`, `Paint › Paint Tool`, `Paint › Size`, `Paint › Hardness`, `Paint › Spacing`, `Paint › Opacity`, `Paint › Edge Snap`, `Paint › Build Up`, `Paint › Pressure Opacity`, `Paint › Pressure Size`, `Paint › Pressure Hardness`, `Clone › Time Offset`, `Clone › Translate`, `Clone › Rotate`, `Clone › Scale`, `Clone › Center`, `Clone › Filter`, `Clone › Black Outside`, `Planar Track › Track Paint`, `Planar Track › Auto Tracker`, `Planar Track › Tracker Node`.

  Layer rows are flat containers; parenting is set on shape rows instead. Each
  Bezier, Rectangle or Circle row has a right-hand **Parent** menu: choose
  another shape from the same layer to indent the child and inherit the parent
  shape chain's transform. Row order still controls blending, so a child does
  not move in the stack. Brush, Clone and Reveal strokes cannot be parents.
  A compact colour swatch sits to the right of the **Parent** menu on shape
  rows; it edits only the item's RGB tint and never scales its matte alpha.
  Picking a colour switches **Components** to `RGBA` so the tint is visible;
  selecting `Alpha` again returns to a white matte.
  Cycles, cross-layer links and invalid references are rejected, and renaming a
  parent updates its children. A layer's **TF** still transforms every item in
  that layer. Rectangle, Ellipse and closed Bezier items show a three-handle
  centre gizmo: the blue circle rotates, the gold square scales uniformly and
  the green diamond below the centre moves the whole shape by its Translate
  knobs. Moving a parent with that handle carries its children. Every visible
  shape also shows a small filled **mauve dot** at its real pivot, including
  parent and layer transforms; the active item's dot is larger. The gizmo cross
  marks the bounding-box centre, so use the mauve dot when you need to see the
  stored pivot. Rectangle and Ellipse items use every transformed point, so
  they no longer deform under rotation or non-uniform scale.

  The inspector starts with **Format**. **Project** keeps the historical
  project-format matte. **Input** uses the exact size of the connected Source
  plate, so an 8K roto can live inside a 2K comp without resampling its matte.
  **Custom** shows **W** and **H** (1–16384) and fits the Source, including
  Clone/Reveal offset frames, into that authored format; planar tracker mapping
  is evaluated at the same output size. The setting belongs to the node and
  survives reload. The Viewer overlay and pointer edits use this same authored
  format, so a Custom UHD roto stays registered over a UHD plate even when the
  project format is FHD. When a **Project**-format Roto feeds a node's Mask
  socket, the matte is rasterised at the masked node's output size; the Viewer
  overlay and pointer edits follow that source format instead of the project
  format. A FHD project can therefore mask a UHD plate without moving the
  shape out of registration.

#### `WizaM`

- **Role:** Image-category brush-guided matte extraction with classical graph-cut segmentation.
- **Sockets:** `Source` · `Mask`
- **Settings:** `Brush › Paint`, `Brush › Size`, `Brush › Hardness`, `Brush › Spacing`, `Segmentation › Iterations`, `Segmentation › Working Size`, `Segmentation › Foreground Balance`, `Segmentation › Edge Detail`, `Matte › Feather`, `Matte › Matte Gamma`, `Temporal › Propagate`, `Temporal › Source Frame`, `Temporal › Search Radius`, `Temporal › Block Size`, `Temporal › Block Step`.

  Select the node and paint on the viewer. Green strokes are definite foreground,
  red strokes are definite background; each frame stores its own constraints.
  `Clear frame` removes this frame's strokes, `Clear all` removes every frame.
  The matte is computed locally: Gaussian colour models and a min-cut graph cut
  separate the plate, then colour posteriors and an edge-aware filter smooth the
  edge. V1 downloads nothing and uses no AI model. For shots where a matte is
  painted once, enable **Propagate** and set **Source Frame** with
  `Source = current`; frames without strokes borrow a block-matched matte and
  re-cut it against their own pixels.

#### `Text`

- **Role:** Editable multiline text with font, alignment and styling.
- **Sockets:** `Mask`
- **Settings:** `Text`, `Content`, `Frame Offset`, `TC Start`, `Font`, `Align`, `Bold`, `Underline`, `Size`, `Spacing`, `Line Spacing`, `Shear`, `Scale`, `Color`, `Position`.

#### `Viewer`

- **Role:** Lock the viewer to this input while editing other nodes.
- **Sockets:** `A` · `B`
- **Settings:** `Viewer Slot`, `Compare A/B`, `Wipe Position`.

#### `ContactSheet`

- **Role:** Tile clips or frame ranges into a contact sheet.
- **Sockets:** `Input 1`
- **Settings:** `Grid › Resolution`, `Grid › Columns / Rows`, `Grid › Gap`, `Grid › Center in Cell`, `Grid › Row Order`, `Grid › Column Order`, `Frames › Frame Range`, `Frames › Absolute Frame Range`, `Selection › Enable Selection`, `Selection › Selection Input`, `Selection › Selection Frame`.
- The viewer uses the sheet's own `Resolution`; an upstream `File In` no longer squashes the tiles into the source plate's frame.

#### `Precomp`

- **Role:** Render a referenced .noda project or its pre-rendered frames.
- **Sockets:** none
- **Settings:** `Project › Project File`, `Project › Output Node`, `Pre-render › Write Node`, `Pre-render › Pre-Render`, `Pre-render › Rendered Sequence`, `Pre-render › First Frame`, `Pre-render › Last Frame`, `Pre-render › On Error`.

#### `DrawMask`

- **Role:** Draw a spline, rectangle or ellipse mask in the viewer.
- **Sockets:** `Mask`
- **Settings:** `Shape`, `Softness`, `Invert`, `Points`.

#### `Null`

- **Role:** Pass an image through and bend the connection.
- **Sockets:** `Input`
- **Settings:** no node-specific settings.

### 5.2 Color

#### `Add`

- **Role:** Add a constant colour.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Colour`.

#### `Brightness`

- **Role:** Gain and offset.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Gain`, `Offset`.

#### `ContrastLum`

- **Role:** Contrast around a luminance pivot.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Contrast`, `Pivot`.

#### `ContrastRGB`

- **Role:** Per-channel contrast.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Contrast`.

#### `Gamma`

- **Role:** Power function.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Gamma`.

#### `Invert`

- **Role:** Negative image.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Amount`.

#### `Fade`

- **Role:** Blend RGB toward a colour; incoming alpha is preserved.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Amount`, `Fade To`.

#### `Expand`

- **Role:** Raise the black point.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Amount`.

#### `Compress`

- **Role:** Lower the white point.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Amount`.

#### `Clamp`

- **Role:** Clamp the signal range.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Low`, `High`.

#### `AdjustHSV`

- **Role:** Offset hue, saturation, value. Legacy `HueCurves` nodes migrate here on load.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Hue`, `Saturation`, `Value`.

#### `ColorCorrect`

- **Role:** Lift, gamma and gain.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Lift / Gamma / Gain › Lift`, `Lift / Gamma / Gain › Gamma`, `Lift / Gamma / Gain › Gain`, `Global › Saturation`, plus the universal `Strength`.

#### `ColorSpace`

- **Role:** Convert between transfer functions.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Convert`, `OpenColorIO › From`, `OpenColorIO › To`.

#### `ColorLookup`

- **Role:** Parametric black/mid/white lookup curve per channel. Both endpoints
  move in Source and Target; a moved endpoint clips the curve outside its new
  source range.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Curves › Master Curve`, `Curves › Red Curve`, `Curves › Green Curve`, `Curves › Blue Curve`, `Curves › Alpha Curve`, `Channels › Master`, `Channels › R`, `Channels › G`, `Channels › B`, `Channels › A`, `Curve › Range min`, `Curve › Range max`, `Curve › Display`, `Options › Master Curve Mode`, `Options › Luminance Math`, `Options › Clamp Black`, `Options › Clamp White`, `Options › (Un)premultiply`, `Options › Mix`.

#### `Grade`

- **Role:** Black point, white point and gamma colour grade on RGB only; alpha passes through.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Range › Black Point`, `Range › White Point`, `Grade › Lift`, `Grade › Gain`, `Grade › Multiply`, `Grade › Offset`, `Grade › Gamma`, `Options › Reverse`, `Options › Clamp Black`, `Options › Clamp White`, `Options › Mix`.
- **Picker:** stores straight scene-linear RGB from the viewer. The swatch previews that value through the sRGB display transfer, so sampled midtones remain visible greys; HDR numbers are clamped only for the preview.
- **Colour picker:** every swatch, including each Grade swatch, opens the same popup: hue wheel and saturation/value triangle, RGB/HSV/Hex tabs, R/G/B/A fields and sliders, `Add`/`Clear` buttons and a 20-colour preset grid. Grade keeps its scene-linear HDR values in the RGB fields; the wheel and Hex work in display 0–1. Presets are shared by all nodes and saved in preferences. The popup is compact; `Esc` or the `×` button closes it.

#### `ChannelsManager`

- **Role:** Rearrange RGBA channels or select a whole EXR layer.
- **Sockets:** `A` · `B` · `Mask`
- **Settings:** `Output › Output Layer`, `Output › UV Mapping`, `Channels › R`, `Channels › G`, `Channels › B`, `Channels › A`, `Channels › Set GBA From R`, `Output › Output Components`, `Output › Output Alpha State`.
- **Output Alpha State:** `Premultiplied` (default), `Straight` or `Opaque`. Noda follows Natron's convention: state travels with the image, and the Viewer divides RGB by alpha only for premultiplied images. Choose `Straight` to keep visible RGB when `A = Zero`; choose `Opaque` to force alpha to one.
- Downstream colour, blur, warp and transform tools preserve that state automatically. Merge, KeyMix and other compositing operators convert straight inputs to premultiplied at their own boundary. **Premult** / **Unpremult** with `By = None` change only the stored state, not the pixels.

#### `ColorSuppress`

- **Role:** Suppress primary or secondary tints, or extract a matte.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Suppress › Red Suppress`, `Suppress › Green Suppress`, `Suppress › Blue Suppress`, `Secondary › Cyan Suppress`, `Secondary › Magenta Suppress`, `Secondary › Yellow Suppress`, `Output › Output`, `Output › Preserve Luminance`, `Output › Luminance Math`, `Options › Unpremultiply`, `Options › Mix`.

#### `Saturation`

- **Role:** Scale saturation around a selectable luminance.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Colour › Saturation`, `Colour › Luminance Math`, `Range › Clamp Black`, `Range › Clamp White`, `Options › Unpremultiply`, `Options › Mix`.

#### `Relight2D`

- **Role:** Relight a beauty plate with a movable border light, normal map and depth pass.
- **Sockets:** `Input` · `Normal` · `Z` · `Mask`
- **Settings:** `Light › Light X`, `Light › Light Y`, `Light › Light Height`, `Light › Light Colour`, `Light › Diffuse`, `Light › Exposure (EV)`, `Light › Specular`, `Light › Shininess`, `Normal › Normal is DirectX`, `Normal › Normal Strength`, `Depth › Depth From`, `Depth › Depth Influence`, `Output › Mix`.

#### `Relight3D`

- **Role:** Nuke-style relight from a 3D camera and Normal / Z / Position AOVs.
- **Sockets:** `Input` · `Camera` · `Normal` · `Z` · `Position` · `Mask`
- **Camera:** Wire a `3D Camera` or a `3D Scene` carrying a camera. `Auto Camera` uses the first camera in the graph; otherwise set `Camera Node`.
- **Passes:** `Normal › Normal Pass`, `Normal › Normal is DirectX`, `Normal › Normal Strength`, `Position Pass`, `Depth From`, `Depth Units`, `Depth Far`. `World Signed` is the native raytrace Normal AOV; missing Position is rebuilt from the camera ray and Z.
- **Lights:** Four `Light 1`–`Light 4` groups with Enable, Type (Point / Directional), position, direction, colour, intensity and falloff radius.
- **Shading / Output:** `Ambient`, `Use Image as Albedo`, `Diffuse`, `Specular`, `Roughness`, `Output` (Replace / Add), `Mix`, plus the universal `Mask` and `Strength`.

### 5.3 Filter

#### `FilmLook`

- **Role:** Film grain, halation, bleach bypass, gate weave and .cube LUT.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Grain › RMS Granularity`, `Grain › Radius (px)`, `Grain › Colour`, `Grain › Seed`, `Grain › Tone Response`, `Halation › Amount`, `Halation › Size (px)`, `Halation › Threshold`, `Halation › Colour`, `Stock › Bleach Bypass`, `Stock › Gate Weave (px)`, `Stock › Weave Speed`, `Stock › Weave Seed`, `Vignette › Amount`, `Vignette › Start`, `Vignette › Softness`, `Vignette › Aspect`, `Dust & Hairs › Amount`, `Dust & Hairs › Size (px)`, `Dust & Hairs › Seed`, `Colour › Tint`, `Colour › Tint Strength`, `LUT › Enable LUT`, `LUT › Cube File`, `LUT › LUT Mix`, `Options › Mix`.

#### `Blur`

- **Role:** Separable gaussian blur.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Amount`, `Passes`, `Mix`.

#### `Sharpen`

- **Role:** Unsharp mask.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Amount`, `Radius`.

#### `Glow`

- **Role:** Blur the highlights and add them back.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Threshold`, `Radius`, `Gain`, `Mix`.

#### `Defocus`

- **Role:** Soft blur focused by a Z buffer.
- **Sockets:** `Input` · `Z` · `Mask`
- **Settings:** `Z › Use Z Buffer`, `Z › Depth From`, `Z › Focus Depth`, `Z › Focus Range`, `Z › Far Is Front`, `Blur › Near Blur`, `Blur › Far Blur`, `Blur › Max Radius`, `Blur › Mix`.

#### `Erode`

- **Role:** Shrink or grow bright mattes with a rectangular kernel.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Size X`, `Size Y`, `Operation`, `Iterations`, `Boundary`, `Unpremultiply`, `Mix`.

#### `IDistort`

- **Role:** Warp an image with UV displacement values.
- **Sockets:** `Input` · `UV` · `Mask`
- **Settings:** `Channels › U Channel`, `Channels › V Channel`, `Channels › Alpha Channel`, `Channels › Unpremultiply UV`, `Mapping › UV Offset`, `Mapping › UV Scale`, `Sampling › Filter`, `Sampling › Clamp`, `Sampling › Black Outside`, `Options › Unpremultiply`, `Options › Mix`.

#### `DirectionalBlur`

- **Role:** Smear an image along a transform path.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Transform › Translate`, `Transform › Rotate`, `Transform › Scale`, `Transform › Uniform Scale`, `Transform › Skew X`, `Transform › Skew Y`, `Transform › Skew Order`, `Blur › Amount`, `Blur › Center`, `Blur › Invert`, `Blur › Filter`, `Blur › Samples`, `Blur › Centered`, `Blur › Fading`, `Sampling › Clamp`, `Sampling › Black Outside`, `Options › Mix`.

#### `Godray`

- **Role:** Average scaled copies around a light centre.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Transform › Rotate`, `Transform › Scale`, `Transform › Uniform Scale`, `Transform › Skew X`, `Transform › Skew Y`, `Transform › Skew Order`, `Rays › Amount`, `Rays › Center`, `Rays › Invert`, `Sampling › Filter`, `Sampling › Clamp`, `Sampling › Black Outside`, `Colour › From Color`, `Colour › To Color`, `Colour › Gamma`, `Rays › Steps`, `Rays › Max`, `Options › Mix`.

#### `Soften`

- **Role:** Soften detail by reducing local Laplacian contrast.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Amount`, `Size`, `Uniform Size`, `Filter`, `Options › Unpremultiply`, `Options › Mix`.

#### `GridWarp`

- **Role:** Warp an image with an editable viewer grid.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Grid › Columns`, `Grid › Rows`, `Grid › Grid Points`, `Options › Clamp Source`, `Options › Mix`.
- Pixels outside the deformed mesh become transparent, even when the source is
  an opaque JPG. Mesh coverage multiplies the source alpha, so an upstream
  **Channels Manager** with `Alpha = Zero` will still give a fully transparent
  result; use `A.Color.A` or `One` for that channel instead. `Mix = 0` keeps the
  original plate.
- **Animation:** grid points can be keyed or driven by legacy expressions. The
  former Wiggle and Wave preset buttons were removed because procedural wobble
  and wave deformation now belong to `Deform`; GridWarp itself remains a
  hand-editable mesh. The evaluator still clamps runaway points to their
  lattice neighbourhood, and the viewer overlay, renderer and project loader
  use the same 0.6-cell clamp so a saved or animated point cannot display a
  folded grid while the plate renders cleanly.
  Rendering only assigns coverage when the inverse solve maps a pixel back onto
  the deformed cell, so the border outside the mesh stays clear instead of
  being stretched from a clamped edge sample.

#### `HeatDistortion`

- **Role:** Displace pixels with animated procedural noise.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Amplitude`, `Scale`, `Octaves`, `Seed`, `Animation › Evolution`, `Animation › Direction`, `Options › Clamp Source`, `Options › Mix`.

#### `Deform`

- **Role:** Apply one of four procedural deformers selected by tabs.
- **Sockets:** `Input` · `UV` · `Mask`
- **Settings:** `Options › Deformer`, `Options › Clamp Source`, `Options › Black Outside`, `Options › Mix`.
- **Heat tab:** `Heat › Amplitude`, `Heat › Scale`, `Heat › Octaves`, `Heat › Seed`, `Heat › Evolution`, `Heat › Direction`.
- **IDistort tab:** `IDistort › U Channel`, `IDistort › V Channel`, `IDistort › Alpha Channel`, `IDistort › Unpremultiply UV`, `IDistort › UV Offset`, `IDistort › UV Scale`, `IDistort › Filter`, `IDistort › Unpremultiply`. The UV image is read from the `UV` socket.
- **Wobble tab:** `Wobble › Jaggedness`, `Wobble › Phase`, `Wobble › X Scale`, `Wobble › Y Scale`, `Wobble › Random Seed`, `Wobble › Strength`, `Wobble › Wobble`, `Wobble › Speed`. This is the smooth irregular Fusion-style deformation; its Strength is separate from universal Strength.
- **Wave tab:** `Wave › Amplitude`, `Wave › Cycles`, `Wave › Speed`, `Wave › Phase`, `Wave › Shape`, `Wave › Axis`, `Wave › Centre`, `Wave › Wavelength`. Shape is `Linear` or `Circular`; linear waves can affect Both, X or Y.

#### `LensDistorsion`

- **Role:** Add or remove Nuke-style radial and anamorphic lens distortion.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Lens › K1`, `Lens › K2`, `Lens › Distortion Center`, `Lens › Squeeze`, `Lens › Asymmetric`, `Lens › Direction`, `Lens › Output Mode`, `Sampling › Filter`, `Sampling › Black Outside`, `Options › Mix`.

#### `EdgeDetect`

- **Role:** Build a matte from image gradient magnitude.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Edge › Filter`, `Edge › Multi-Channel`, `Edge › Blur Size`, `Edge › Erode Size`, `Edge › Non-Maxima Suppression`, `Options › Unpremultiply`, `Options › Mix`.

#### `DepthMap`

- **Role:** Generate a relative Z depth plate for ZCompose and Defocus from a still or movie frame.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Depth › Provider`, `Depth › Method`, `Depth › Detail`, `Matte › Adjust Map Levels`, `Matte › Near Limit`, `Matte › Gamma`, `Finesse › Postprocessing`, `Finesse › Edge Blur`, `Finesse › Contract / Expand`, `Model › Model (.onnx)`, `Model › ONNX Runtime`, `Model › Working Size (px)`, `Model › Cache Frames`, `Depth › Invert Depth`, `Depth › Normalize Range`, `Depth › Smooth (px)`, `Output › Output`, `Output › Write Z Channel`, `Output › Mix`.

#### `NormalMap`

- **Role:** Generate a tangent-space normal plate for relighting from a height source or depth pass.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Normal › Method`, `Normal › Height From`, `Normal › Normal Strength`, `Normal › Detail Scale`, `Height › Blur`, `Height › Sharpen`, `Levels › Black Level`, `Levels › White Level`, `Levels › Gamma`, `Height › Invert Height`, `Height › Edge Wrap`, `Output › Invert Y (DirectX)`, `Output › Write Height to Z`, `Output › Mix`.

#### `Degrain`

- **Role:** Reduce noise with neighbouring-frame rejection and edge-aware spatial filtering.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Method › Method`, `Temporal › Neighbour Frames`, `Temporal › Temporal Amount`, `Temporal › Motion Threshold`, `Temporal › Flicker Reduction`, `Spatial › Spatial Amount`, `Spatial › Radius (px)`, `Spatial › Edge Threshold`, `Spatial › Chroma Amount`, `Profile › Noise Profile Gain`, `Options › Smart Sharpen`, `Options › Mix`.
- `Noise Profile Gain` scales an automatic flat-area noise estimate; `0` restores the older edge-only protection. `Flicker Reduction` removes part of the whole-frame brightness drift before temporal averaging. `Smart Sharpen` is a small profile-aware unsharp correction and starts at `0`.

#### `Normalize`

- **Role:** Remap a Depth or scalar channel to 0 to 1 from its min and max.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Depth › Value From`, `Depth › Range`.

### 5.4 Key

#### `LumaKey`

- **Role:** Matte from luminance.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Low`, `High`, `Invert`, `Premultiply`.

#### `ChromaKey`

- **Role:** Matte from chromaticity distance.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Key Colour`, `Tolerance`, `Softness`, `Spill Suppress`.
- **Behaviour:** RGB luminance is removed before measuring distance, so shaded
  screen areas and neutral or dark subject colours are not keyed out. The
  result is a premultiplied foreground matte: the key colour becomes
  transparent and the subject stays opaque. `Spill Suppress` removes excess of
  the key colour's dominant channel.

#### `DiffKey`

- **Role:** Matte from the difference of two inputs.
- **Sockets:** `A` · `B` · `Mask`
- **Settings:** `Gain`, `Invert`, `Premultiply`.

#### `Speck`

- **Role:** Nuke IBK-style clean-plate keyer implemented with PIK controls and conventions, with despill and masks.
- **Sockets:** `Fg` · `PFg` · `C` · `Bg` · `InM` · `OutM` · `Mask`
- **Settings:** `Key › Screen Type`, `Key › Screen Colour`, `Key › No Key`, `Key › Red Weight`, `Key › Blue/Green Weight`, `Key › Alpha Bias`, `Despill › Despill Bias`, `Despill › Use Alpha Bias for Despill`, `Despill › Screen Subtraction`, `Screen Matte › Clamp`, `Screen Matte › Clip Black`, `Screen Matte › Clip White`, `Replace › Screen Replace`, `Replace › Screen Replace Colour`, `Replace › Source Alpha`, `Replace › Inside Replace`, `Replace › Inside Replace Colour`, `Background › Use Bg Luminance`, `Background › Use Bg Chroma`, `Background › Colorspace`, `Output › Output Mode`.
- **Screen Type `Pick`** uses **Screen Colour** as the reference and ignores the `C` clip, matching PIK. The key is a foreground matte (0 on a pure screen, 1 on the subject), so Combined Matte, Premultiplied and Composite now keep the subject instead of the screen. **Alpha Bias** is a grey reference divided into PFg and the screen colour before keying; it no longer cancels out when the bias is added equally to both inputs.
- **Screen Subtraction** subtracts `(1 - matte) × screen colour / despill bias`. Opaque foreground pixels keep their original colours; the despill bias is no longer added as a constant magenta offset.
- **Screen Replace** and **Inside Replace** affect only the part of the matte actually raised by **Clip Black/White** or by the inside mask. An already opaque subject keeps its own colour even when these settings are `Soft Color`.

#### `SpeckColor`

- **Role:** Build a PIKColor-style pseudo clean plate for Speck.
- **Sockets:** `Source` · `InM` · `Mask`
- **Settings:** `Plate › Screen Type`, `Plate › Size`, `Plate › Darks`, `Plate › Lights`, `Refine › Erode`, `Refine › Patch Black`, `Refine › Filter`, `Output › Level`.

#### `Cryptomatte`

- **Role:** Generate a matte from EXR Cryptomatte object IDs.
- **Sockets:** `Input` · `Mask`
- **Settings:** `EXR Override`, `View Mode`, `Set`, `Objects`, `Gain`, `Threshold`, `Invert`.

#### `Lightwrap`

- **Role:** Wrap blurred background light around an alpha edge.
- **Sockets:** `Foreground` · `Background` · `Mask`
- **Settings:** `Wrap Size`, `Edge Spread`, `Softness`, `Background Gain`, `Mix`, `Blend`.

### 5.5 Layer

#### `Merge`

- **Role:** Merge foreground over background.
- **Sockets:** `Foreground` · `Background` · `Mask`
- **Settings:** `Opacity`, `Blend`.

#### `MultiMerge`

- **Role:** Composite up to ten matted foregrounds over one background, in order.
- **Sockets:** `Background` (top) · `FG0`…`FG9` (left) · `Mask0`…`Mask9` (right)
- **Settings:** `FG0`…`FG9` drawers, each with `Blend`, `Opacity`,
  `Mask Channel` and `Invert Mask`.

  BG enters from the top and each numbered FG from the left, like a 3D Scene's
  object sockets. FGs use Merge's yellow port colour; numbered mattes use its
  blue port colour. Each FG has its own matte on the right: `Mask0` belongs to
  `FG0`, `Mask1` to `FG1`, and so on. There is no separate global `Mask`: the
  first numbered matte is already `Mask0`. Wiring an FG leaves a fresh spare
  FG/Mask pair behind, up to FG9. Each matte is applied to its own FG before
  FG0 merges over BG, FG1 over that result, and so on. The `+ FG` / `− FG`
  buttons in the inspector add or remove a whole pair and control how many FG
  drawers show.

#### `KeyMix`

- **Role:** Blend by a matte input.
- **Sockets:** `A` · `B` · `Matte` · `Mask`
- **Settings:** `Mix`.

#### `ZCompose`

- **Role:** Composite two layers by depth.
- **Sockets:** `Foreground` · `Background` · `Mask`
- **Settings:** `Depth From`, `Far Is Front`, `Softness`, `Mix`.

#### `FrameHold`

- **Role:** Hold one frame or a subsampled run of frames.
- **Sockets:** `Input` · `Mask`
- **Settings:** `First Frame`, `Increment`.

#### `Premult`

- **Role:** Multiply colour by alpha.
- **Sockets:** `Input` · `Mask`
- **Settings:** `By`, `Clamp`.

#### `Unpremult`

- **Role:** Divide colour by alpha.
- **Sockets:** `Input` · `Mask`
- **Settings:** `By`, `Clamp`.

#### `Switch`

- **Role:** Select one of any number of inputs at each frame.
- **Sockets:** `Input 0` · `Input 1`, with `+ Input` / `− Input` adding more without an upper limit.
- **Settings:** `Input` (zero-based source index, keyed stepwise).

### 5.6 Transform

#### `STMap`

- **Role:** Remap an image with a normalized UV map.
- **Sockets:** `UV` · `Source` · `Mask`
- **Settings:** `Channels › U Channel`, `Channels › V Channel`, `Channels › Alpha Channel`, `Channels › Unpremultiply UV`, `Mapping › UV Offset`, `Mapping › UV Scale`, `Mapping › V Origin`, `Mapping › Wrap U`, `Mapping › Wrap V`, `Sampling › Filter`, `Sampling › Clamp Output`, `Sampling › Black Outside`, `Options › Unpremultiply`, `Options › Mix`.

#### `Retime`

- **Role:** Change clip timing with speed and a warp curve.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Timing › Reverse Input`, `Timing › Speed`, `Warp › Warp Curve`, `Sampling › Filter`.
- Warp points can become Bezier with Roto-style tangent handles.

#### `Transform`

- **Role:** Translate, rotate and scale around a centre, with Natron-style motion blur.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Translate › Translate X`, `Translate › Translate Y`, `Scale › Scale X`, `Scale › Scale Y`, `Rotate › Rotate`, `Pivot › Centre X`, `Pivot › Centre Y`, `Options › Wrap Edges`, `Motion Blur › Enable`, `Motion Blur › Shutter`, `Motion Blur › Offset`, `Motion Blur › Samples`.

#### `CornerPin`

- **Role:** Four-corner perspective warp.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Top Left`, `Top Right`, `Bottom Right`, `Bottom Left`.
- Selecting the node shows four draggable image handles (no grid). Sliders nudge only; the viewer points are the primary control.

#### `Crop`

- **Role:** Cut the image to a rectangle and optionally reframe.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Rectangle › Left`, `Rectangle › Top`, `Rectangle › Right`, `Rectangle › Bottom`, `Rectangle › Softness`, `Output › Reformat Output`, `Output › Black Outside`.
- While values change, a light grey guide shows the new limits in the viewer and disappears once editing stops.

#### `Reformat`

- **Role:** Resize the image to a preset or custom format.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Format › Preset`, `Format › Width`, `Format › Height`, `Options › Force This Shape`, `Options › Center`, `Options › Black Outside`, `Type › Type`.
- Presets are Custom, 480p, 576p, 720p, 1440p, FHD, 2K, UHD, 4K and 8K. Width/Height are typed values with no sliders; Scale and Scale X/Y were removed. Type is last and offers Project, Box, Width, Height, Fit, Fill and Distort.

#### `Tracking2D`

- **Role:** Track 2D features and drive path, steady or affine motion.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Tracks`, `Active Track`, `Auto Track › Auto Tracks`, `Auto Track › Auto Separation (px)`, `Reference Frame`, `Output`, `Pattern Size (px)`, `Search Area (px)`, `Match Metric`, `Pre-Blur`, `Match Against`, `Prediction`, `Min Match`, `Match Margin`, `If Match Is Low`, `Transform Model`, `Jitter Period`.

  Search frames use the same pre-blur as the stored templates. A candidate must
  survive a backwards match to the previous frame; a verified peak close to the
  velocity prediction can win an equal-score tie, while an unverified peak is
  retried against the next distinct candidates before a hold is written. The
  explanatory notes live behind the **Info** button in the node inspector and
  open in a closable floating window.

#### `PlanarTracker`

- **Role:** Track a plane and output corner pin, steady or translation.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Corners`, `Reference Frame`, `Output`, `Patch Size (px)`, `Search Area (px)`, `Feature Grid`, `Min Match`.

  New nodes default to **Track Only**: the input image is left alone, while the
  corner homography still drives Roto Track Paint and Transform exports. Use
  **Corner Pin**, **Stabilize** or **Translate** only when the tracker should
  warp its own image. Saved projects keep their stored Output mode. In
  Stabilize the image runs backwards, but Roto paint always follows the
  reference-to-current surface motion.

  The feature grid is fitted in pixel space with a robust RANSAC homography.
  Outliers are rejected, the fit degrades to similarity or translation when
  needed, and a corner that would jump farther than the search window allows
  holds the previous quad instead of producing a clamped runaway key. The
  explanatory notes live behind the **Info** button in the node inspector and
  open in a closable floating window.

#### `Move2D`

- **Role:** Legacy Move2D, migrated to Transform on load.
- **Sockets:** `Input` · `Mask`
- **Settings:** `X`, `Y`, `X Scale`, `Y Scale`, `Angle`, `Centre X`, `Centre Y`, `Wrap Edges`. Script/class name: `Transform`.

#### `Rotate`

- **Role:** Legacy Rotate, migrated to Transform on load.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Angle`, `Centre X`, `Centre Y`. Script/class name: `Transform`.

#### `Scale`

- **Role:** Legacy Scale, migrated to Transform on load.
- **Sockets:** `Input` · `Mask`
- **Settings:** `X Scale`, `Y Scale`, `Centre X`, `Centre Y`. Script/class name: `Transform`.

### 5.7 3D

#### `Camera3D`

- **Role:** Placed camera with a focal length and film back.
- **Sockets:** `IMG`
- **Settings:** `Translate › Translate X`, `Translate › Translate Y`, `Translate › Translate Z`, `Rotate › Rotate X`, `Rotate › Rotate Y`, `Rotate › Rotate Z`, `Scale › Scale`, `Scale › Lock Scale`, `Lens › Focal Length (mm)`, `Lens › Film Back (mm)`, `Lens › Projection`, `Lens › Ortho Height`, `Distortion › Radial K1`, `Distortion › Radial K2`, `Distortion › Radial K3`, `Distortion › Tangential P1`, `Distortion › Tangential P2`, `Distortion › Principal X`, `Distortion › Principal Y`, `Clipping › Near Clip`, `Clipping › Far Clip`, `Backdrop › Show Background`, `Backdrop › Background Image`, `Backdrop › Background Opacity`, `Backdrop › Plate Distance`, `FBX Import › FBX Unit Scale`, `FBX Import › FBX Status`.

#### `CameraTracker3D`

- **Role:** Solve a keyed 3D camera move from 2D tracker curves. This solver is disabled in the current distribution.
- **Sockets:** `Tracks` · `CAM`
- **Settings:** `Track › Tracks`, `Track › Auto Tracks`, `Track › Auto Separation (px)`, `Track › Reference Frame`, `Camera Info › Focal Length Known`, `Camera Info › Focal Length (mm)`, `Camera Info › Sensor Width (mm)`, `Camera Info › Radial K1`, `Camera Info › Radial K2`, `Camera Info › Radial K3`, `Camera Info › Tangential P1`, `Camera Info › Tangential P2`, `Camera Info › Principal X`, `Camera Info › Principal Y`, `Track Filter › Filter Tracks`, `Track Filter › Minimum Track Length`, `Track Filter › Maximum Track Error (px)`, `Track Filter › Maximum Solve Error (px)`, `Track Filter › Excluded Tracks`, `Solve › Use Project Range`, `Solve › Start Frame`, `Solve › End Frame`, `Solve › Inlier Threshold (px)`, `Solve › RANSAC Samples`, `Solve › Refinement Passes`, `Solve › Minimum Shared Tracks`, `Output › Replace Camera Keys`, `Output › Write Translation`, `Output › Write Rotation`, `Output › Smooth Keys`, `Output › Key Every N Frames`, `Output › Fill Gaps`, `Output › Max Jump (× median step)`, `Survey › Survey Points`, `Survey › Ground Tracks`, `Survey › Ground Width`, `Survey › Ground Depth`, `Survey › Ground Status`, `Report › Status`, `Report › Solved Frames`, `Report › Inliers`, `Report › Rejected`, `Report › RMS Error (px)`, `Report › Estimated Focal (mm)`, `Report › Focal Source`, `Report › Track Count`, `Report › Filtered Tracks`, `Report › Survey Anchored`, `Report › Reprojection Overlay`, `Report › Solve Export Data`.

#### `Projector3D`

- **Role:** Projects an image through a 3D camera onto every object in the scene.
- **Sockets:** `IMG`
- **Settings:** `Projection › Enabled`, `Translate › Translate X`, `Translate › Translate Y`, `Translate › Translate Z`, `Rotate › Rotate X`, `Rotate › Rotate Y`, `Rotate › Rotate Z`, `Scale › Scale`, `Scale › Lock Scale`, `Lens › Focal Length (mm)`, `Lens › Film Back (mm)`, `Lens › Projection`, `Lens › Ortho Height`, `Clipping › Near Clip`, `Clipping › Far Clip`, `Projection › Opacity`.

#### `Light3D`

- **Role:** Point, direct, ambient, area, spot or HDRI environment light in the 3D scene. Punctual lights cast projected and optional self shadows on every lit mesh.
- **Sockets:** none
- **Settings:** `Light › Type`, `Light › Colour`, `Light › Intensity`, `Light › Lock Intensity`, `Light › Range`, `Area › Area Width`, `Area › Area Height`, `Area › Area Samples`, `Spot › Spot Angle`, `Spot › Spot Penumbra`, `HDRI › HDRI File`, `HDRI › HDRI Rotation`, `HDRI › HDRI Samples`, `HDRI › Specular`, `HDRI › AO Strength`, `HDRI › AO Samples`, `HDRI › AO Radius`, `Shadow › Cast Shadow`, `Shadow › Self Shadow`, `Shadow › Shadow Softness`, `Shadow › Shadow Bias`, `Light Linking › Light Linking`, `Light Linking › Linked Objects`, `Translate › Translate X`, `Translate › Translate Y`, `Translate › Translate Z`, `Rotate › Rotate X`, `Rotate › Rotate Y`, `Rotate › Rotate Z`, `Scale › Scale`, `Scale › Lock Scale`.
- **HDRI:** choose `Type = HDRI`, then use the **Load** button beside **HDRI File** — it opens a picker for float OpenEXR and Radiance `.hdr`/`.pic` maps, so the path no longer has to be typed. **Colour** tints it and **Intensity** scales it. **HDRI Rotation** shifts the panorama longitude; **HDRI Samples** (1-256) sets the diffuse hemisphere integration quality. **Specular** (0-4) controls roughness-filtered reflections from a radiance mip pyramid; metallic surfaces take their reflection colour from the base colour. **AO Strength**, **AO Samples** and **AO Radius** add deterministic hemisphere occlusion from scene geometry to both diffuse and specular environment light, using **Shadow Bias** as the ray offset. No HDRI background is drawn. For punctual lights, **Cast Shadow** enables projected shadows and **Self Shadow** lets each mesh block rays from its own surface; the **Shadow** drawer is open by default. `Comps/HDRI Reference.noda` is the HDRI reference and `Comps/3D Shadow.noda` the shadow reference.

#### `Card3D`

- **Role:** Textured plane object placed in 3D space.
- **Sockets:** `IMG`
- **Settings:** `Translate › Translate X`, `Translate › Translate Y`, `Translate › Translate Z`, `Rotate › Rotate X`, `Rotate › Rotate Y`, `Rotate › Rotate Z`, `Size › Width`, `Size › Height`, `Size › Project Ratio`, `Size › Lock Scale`, `Size › Scale Z`, `Size › Uniform Scale`, `Mesh › Subdivisions X`, `Mesh › Subdivisions Y`, `Bend › Bend Angle`, `Bend › Bend Axis`, `Bend › Bend Origin`, `Options › Opacity`, `Options › Double Sided`.

#### `Scene3D`

- **Role:** Gathers 3D planes, transforms and cameras into one scene.
- **Sockets:** `CAM` · `Object 1` · `Object 2`
- **Settings:** `Scene › Inherit Transform`.

#### `Transform3D`

- **Role:** Parent transform for the 3D geometry inside it.
- **Sockets:** `Input`
- **Settings:** `Translate › Translate X`, `Translate › Translate Y`, `Translate › Translate Z`, `Rotate › Rotate X`, `Rotate › Rotate Y`, `Rotate › Rotate Z`, `Scale › Scale X`, `Scale › Scale Y`, `Scale › Scale Z`.

#### `Model3D`

- **Role:** Import a GLB, glTF, OBJ, FBX or Alembic model, or generate a Plane, Cube or Sphere, with a 3D Material override.
- **Sockets:** `Material`
- **Settings:** `Model › Geometry`, `Model › Model (glb/gltf/obj/fbx/abc)`, `Model › Size`, `Model › Detail`, `Translate › Translate X`, `Translate › Translate Y`, `Translate › Translate Z`, `Rotate › Rotate X`, `Rotate › Rotate Y`, `Rotate › Rotate Z`, `Scale › Scale X`, `Scale › Scale Y`, `Scale › Scale Z`, `Scale › Lock Scale`, `Scale › Uniform Scale`, `Model › Visible`.
- **Primitives:** set `Geometry` to `Plane`, `Cube` or `Sphere` to build a UV-mapped mesh instead of reading a file. `Size` is the longest dimension and `Detail` controls plane subdivisions or sphere segments. Primitives accept a wired 3D Material image, displacement, projector plates and shadows just like imported meshes; `File` keeps the saved model path.

#### `Material3D`

- **Role:** Reusable PBR material for 3D objects. It applies to the mesh imported by `Model3D` and to the `Text3D` mesh through its **Material** socket; it does not apply to `Card3D` or `Particle3D`.
- **Sockets:** `A` · `COLOR` · `METAL` · `ROUGH` · `DISP` (top to bottom; `DISP` is the bottom socket)
- **Settings:** `Material › Material Type`, `Surface › Base Colour`, `Surface › Metallic`, `Surface › Roughness`, `Surface › Reflection`, `Surface › Alpha Cutoff`, `Emission › Emissive`, `Displacement › Displacement Scale`, `Displacement › Displacement Midlevel`, `Displacement › Displacement Direction`, `Options › Double Sided`.
- **Reflection:** defaults to `1`, the physically correct GGX lobe. Lower values scale the raytraced specular lobe; `0` removes the reflected image while keeping diffuse illumination and shadows. The unused specular probability returns to the diffuse branch, so the surface does not darken. This cheat affects Raytrace Render only.
- **UV:** images are sampled with the mesh's interpolated UVs (`TEXCOORD_0` for glTF, `vt` for OBJ, `LayerElementUV` for FBX or `uv` for Alembic). `COLOR` supplies the albedo RGBA, `METAL` and `ROUGH` use its luma, `A` uses its luma as a per-texel alpha cutoff and `DISP` is sampled at each vertex UV to move the mesh before projection. Filtering is nearest-texel with repeat wrapping; a mesh without UVs reads `(0, 0)` and returns one constant texel.

#### `Text3D`

- **Role:** Real extruded text mesh built from the glyph outlines, with size, spacing and bevel; the font can be chosen from every face installed on the computer. **Geometry** switches to `Legacy` to keep the historical plate stack, and **Shading** switches between `Unlit` (authored colour straight to the image) and `Lit` (coloured by 3D Lights).
- **Sockets:** `Material` (a `Material3D`; it replaces the flat colour and is always shaded lit)
- **UVs:** automatic. The whole block is mapped into one planar frame, `u` left to right and `v` bottom to top; side walls use a box projection of the same frame with `v` running from the back cap to the front cap.
- **Settings:** `Translate › Translate X`, `Translate › Translate Y`, `Translate › Translate Z`, `Rotate › Rotate X`, `Rotate › Rotate Y`, `Rotate › Rotate Z`, `Scale › Scale X`, `Scale › Scale Y`, `Scale › Scale Z`, `Scale › Lock Scale`, `Text › Text`, `Text › Font`, `Text › Size`, `Text › Resolution (px/unit)`, `Geometry › Geometry`, `Geometry › Extrude`, `Geometry › Bevel`, `Geometry › Bevel Resolution`, `Paragraph › Character Spacing`, `Paragraph › Line Spacing`, `Paragraph › Align`, `Paragraph › Shear`, `Style › Bold`, `Style › Underline`, `Options › Colour`, `Options › Shading`, `Options › Opacity`, `Options › Double Sided`.

#### `Particle3D`

- **Role:** Noda's own deterministic 3D emitter. Earlier Fyrox/Legacy models were removed from Master; the shipped system shares one memory layout and one set of formulas between CPU and GPU. Emitted positions come from a **Point**, **Sphere** or **Box** volume, are driven by gravity, drag and deterministic curl-noise turbulence, and are shaded with lifetime size/opacity/colour curves. A sphere icon marks the node, and an optional IMG plate supplies sprite colour and alpha. State at any frame is reproduced from a 30-frame snapshot cache, so scrubbing order never changes the result. Sprites face the camera and start upright by default: **Random Rotation** is off, so a sprite sheet reads vertically and **Spin** is ignored. Enable **Random Rotation** to give each particle a random starting angle animated by **Spin**. Sprites are sorted back-to-front; **Blend** is `Add` by default so emissive particles cannot darken brighter sprites under their translucent edges, with `Over` available for smoke and flags. Particle cards never write depth.
- **Sockets:** `IMG` (optional sprite)
- **Settings:** `Translate › Translate X/Y/Z`, `Scale › Scale`, `Scale › Lock Scale`; `Emitter › Initial State`, `Emitter › Face Camera`, `Emitter › Random Rotation`, `Emitter › Blend` (`Add`/`Over`), `Emitter Shape`, `Random Seed`, `Max Particles`, `Birth Rate / s`, `Sphere Radius`, `Box Width`, `Box Height`, `Box Depth`; `Physics › Velocity X/Y/Z`, `Velocity Variance`, `Gravity X/Y/Z`, `Drag`, `Turbulence`, `Noise Scale`, `Noise Speed`; `Lifetime › Life Min/Max`, `Size Start/End`, `Opacity Start/End`, `Curve Exponent`, `Spin`; `Motion › Motion Blur`; `Colour › Start Colour`, `End Colour`.

#### `VdbIn`

- **Role:** Import a sparse OpenVDB frame or numbered `.vdb` sequence as a scene volume. Scalar grids such as Embergen's `density` and `flames` are decoded and raymarched; vector grids such as velocity keep their metadata but are not sampled.
- **Sockets:** none
- **Settings:** `File › File`, `Sequence › VDB Sequence`, `First File`, `Last File`, `Frame Step`, `Timeline Start`, `Volume › Grids`, `Coordinate System`, `Shading › Density Grid`, `Emission Grid`, `Emission Mode` (`Heat`, `Blackbody`, `RGB Grids`), `Emission Gain`, `Smoke Colour`, `Fire Colour`, `Temperature Grid`, `Kelvin Scale`, `Red/Green/Blue Grid`, `Density Threshold`, `Density Gamma`, `Density Scale`, `Ray Steps`, `Memory › Cached Frames`, plus `Translate` and `Scale`. Blackbody reads a temperature grid in kelvin, and **Emission Gain** scales its emissive intensity; RGB Grids takes colour from three scalar grids and uses the gained emission as intensity. Smoke Colour and Fire Colour set the Heat tint and the fallback where a grid is missing. Only visited frames are decoded and cached. The **File** browse button now filters for `.vdb` files and detects the numbered series next to the chosen frame, including unpadded Embergen names such as `explosion_12.vdb`; the nearby **Seq** button rescans a typed path. **Coordinate System** `Z-up (Blender)` rotates the grid -90° about X into Noda's Y-up scene, which keeps EmberGen and Blender exports upright; `Y-up (Maya)` leaves the transform unchanged. **Scale** pivots around the grid's own bounds centre, so a large import shrinks in place instead of sliding out of frame. Because a VDB carries its own units, an imported explosion is usually far larger than the scene; **Fit to Volume** reads the density bounds of the frame on screen and sets **Scale** and **Translate** so the volume sits on the origin with its longest side 2 units long, skipping empty frames such as a burst's frame 0. Aim the scene camera at the origin afterwards to see it. Each frame's density peak is normalised to a fixed reference before **Density Scale**, so different exports do not saturate or disappear; **Density Threshold** is applied in those normalised units on both CPU and GPU. Add the node under a `3D Scene` and connect that hub to `Scanline Render`; `Comps/VDB Reference.noda` is a working example using the bundled CC0 campfire frame, and `Comps/VDB Test1 Fixed.noda` shows the corrected `Gasoline_Explosion_01` framing.

#### `ScanlineRender`

- **Role:** Rasterise the 3D scene through a camera.
- **Sockets:** `Scene`
- **Settings:** `Sampling › Anti-aliasing`, `Options › Backend`, `Options › Background`.

#### `RaytraceRender`

- **Role:** Progressive WGSL path tracer for the same 3D subgraph. Only compiled `Model3D` meshes take part: cards, particles and volumes stay on the scanline path. The camera is taken from the Scene hub's CAM socket. A bounded BVH is built per mesh and over the instances, so dense imported models render without exhausting the stack. Specular reflections use GGX visible-normal sampling with Schlick Fresnel: roughness 1 produces a broad sheen, not a readable mirror copy of the scene. For an artistic cheat, set the material's **Reflection** to 0 to remove the reflection entirely while diffuse lighting and shadows remain.
- **Sockets:** `Scene`
- **Settings:** `Sampling › Samples`, `Sampling › Sampler` (`PCG`, `Halton`, `Sobol`), `Sampling › Tile Size`, `Output › Output` (`Beauty`, `Albedo`, `Normal`, `Depth`, `Position`, `ObjectID`).

### 5.8 Other

#### `Custools`

- **Role:** Reusable custom tool loaded from a .custools file.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Custom Tool › Custom Tool`, `Custom Tool › Tool Name`, `Custom Tool › Description`.

#### `Backdrop`

- **Role:** Frame that groups nodes with a label and colour.
- **Sockets:** none
- **Settings:** `Label`, `Colour`, `Width`, `Height`.
- **Graph interaction:** An open Backdrop is selected and moved only through its title bar; its body stays canvas so a marquee drawn inside selects the nodes it holds. Drag the bottom-right corner to resize it.

### 5.9 OFX

#### `Ofx`

- **Role:** Run an installed OpenFX image-effect plugin.
- **Sockets:** `Source` · `Mask`
- **Settings:** `OFX Plugin` plus discovered plugin parameters. Parameters of type OFX push button are drawn as buttons and send the plugin's user-edited action; plugins can use them to open their own window.
- The host provides the OFX InteractSuite and creates/destroys custom parameter interacts, but it does not draw plugin-owned OpenGL widgets inside Noda's parameter panel.


## 6. Known limits

* `CameraTracker3D` remains in the model so older projects still load, but the
  solver is disabled in this distribution: it is absent from the shelf and
  creation menus, and the script console refuses to create it.
* `DrawMask`, `Move2D`, `Rotate` and `Scale` are legacy types. Use `Roto`
  instead of `DrawMask`, and `Transform` instead of the three old transform
  nodes.
* The 3D renderer is a deterministic CPU scanline renderer with an optional
  GPU path. It performs neither general raytracing nor a standalone Z pass.
  2D defocus still expects a depth file rather than the 3D scene.
* Projectors use a single plate and only the first enabled projector
  contributes to the render; there are no projection layers or dedicated
  occlusion pass.
* No OFX plugins ship with Noda: effects must be installed separately as
  `.ofx` bundles.

## 7. Live MCP control

Noda 0.12.1 includes an MCP server in every normal build. It is off until you
enable it in **Edit > Preferences > Live Control (MCP)**. The server binds only
`127.0.0.1` and uses Streamable HTTP/JSON-RPC at `http://127.0.0.1:7654/mcp`.
Set a bearer token before exposing that endpoint through a tunnel. For desktop
MCP clients, launch the stdio attach bridge instead:

```sh
noda --mcp-attach
noda --mcp-attach 7777
NODA_MCP_TOKEN=secret noda --mcp-attach 7777
```

Read tools inspect the live project, selection and status. Edit tools change
parameters, nodes, wires, the playhead and the Viewer, and create ordinary undo
steps. File and render tools are separate scopes. Node removal, project saving
and rendering to a path ask for confirmation in a floating window. Calls are
queued to the UI thread, so they follow the same rebuild rules as local edits
and never mutate the project from a background thread. A bounded audit log is
written to `mcp-audit.jsonl` beside the preferences file.

The older `noda --mcp <project>` mode remains a read-only snapshot bridge over
stdio. It never opens a window and cannot modify the project.
