# Noda — User Manual

*User manual — 0.22. Node and parameter names keep their exact English
interface spelling; this is the companion to the French manual in
`docs/manuel-utilisateur-fr.md`.*

## 1. About Noda

Noda is a node-based float compositor written in Rust. It imports stills,
sequences and movies, applies 2D and 3D operators, then sends the result to
the viewer or writes it to disk. A project is a JSON `.noda` file containing
the graph, parameters, animation keys, expressions and colour settings.
Older `.slt`, `.slate`, `.shk`, `.cfp` and `.json` projects can still be opened.

Master intentionally leaves two workstreams out: **VDB Volume** and **3D
Camera Tracker**. Their nodes still load from saved
projects but are absent from the shelf and skipped by the renderer, with a
message in the render log. Their code lives on dedicated branches and can be
restored in a development build by flipping the matching constant in
`src/model/node.rs`.

The portable Windows build needs no installation and no administrator rights.
`noda.exe --selftest` renders a reference image and is the quickest way to
check an installation. The engine reads multichannel EXRs, DPX/TIFF sequences
and, with FFmpeg, movie inputs and a wide range of output codecs.

## 2. Core principles

### 2.1 The graph is the composition

A node is an operator; a connection (a “noodle”) carries an image or data.
Evaluation is **pull-based**: the viewer or a FileOut asks its input for a
frame, each node computes only what is needed, and a bounded LRU cache avoids
recomputing unchanged branches. The cache is keyed by
`(node, frame, width, height)`.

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
and magnetically snap to the nearest compatible input within 28 px. Socket
colours distinguish image, matte and data links (tracks, scene, material,
camera).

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
render range. Before writing, the frame is fitted to the project format; a 4K
plate in a 1080p project is resized and the operation is reported in the
status bar.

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
| Viewer | Image, alpha, LUT, exposure, gamma, OCIO view, zoom/pan and pixel probe. The 3D tabs offer 1, 2 or 4 views and gizmos. |
| Tools | Nine-category shelf: Image, Color, Filter, Key, Layer, Transform, 3D, Other, OFX. Right-click the graph for the same searchable, category-grouped menu. |
| Parameters | Inspector for the selected node: Controls, node sections, Mask, Inputs and Strength. Also Script, Project and Info tabs. |
| Timeline | Transport, current frame, ruler, In/Out markers and render progress. `B` with no selection opens Project Settings. |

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
| `M` / `V` / `O` / `G` / `T` | Add Merge / Viewer / Roto / Grade / Transform |
| `1`–`9` | Show the matching Viewer node |
| `Shift+X` | Swap Foreground and Background on Merge/Under/ZCompose/Lightwrap |
| `Ctrl+click` noodle | Insert a Null |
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
gizmo inert, while typed values remain editable. **3D Model** also has **Unify
XYZ** beside Lock Scale: checking it writes any Scale X/Y/Z edit, including the
matching 3D gizmo drag, to all three axes. Other 3D nodes keep independent axes.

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
- **Settings:** `File`, `Premultiply`, `Input Space`, `Sequence › Image Sequence`, `Sequence › First File`, `Sequence › Last File`, `Sequence › Frame Step`, `Sequence › Timeline Start`.
- **Drag & drop:** drag image or movie files in from Explorer/Finder. Drop on a `FileIn` under the pointer, or on the selected `FileIn`, to fill that node; drop elsewhere to create a new `FileIn` at that spot. Numbered siblings load immediately as a sequence with the project range, and movies adopt their format, FPS and range. Multiple unrelated files create one node each; frames from the same series collapse into one sequence. Non-media files are ignored.

#### `FileOut`

- **Role:** Write the result of the tree to disk.
- **Sockets:** `Input`
- **Settings:** `File`, `Format`, `Frame Rate`.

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
- **Settings:** `Items › Shapes`, `Items › Layers`, `Items › Active Shape`, `Active Shape › Shape`, `Active Shape › Enable Feather`, `Active Shape › Feather`, `Active Shape › Invert`, `Active Shape › Points`, `Output › Components`, `Output › Mix`, `Motion Blur › Motion Blur`, `Motion Blur › Shutter`, `Motion Blur › Shutter Offset`, `Viewer › Overlay Color`, `Paint › Paint Tool`, `Paint › Size`, `Paint › Hardness`, `Paint › Spacing`, `Paint › Opacity`, `Paint › Build Up`, `Paint › Pressure Opacity`, `Paint › Pressure Size`, `Paint › Pressure Hardness`, `Clone › Time Offset`, `Clone › Translate`, `Clone › Rotate`, `Clone › Scale`, `Clone › Center`, `Clone › Filter`, `Clone › Black Outside`, `Planar Track › Track Paint`, `Planar Track › Tracker Node`.

  Layer rows are flat containers; parenting is set on shape rows instead. Each
  Bezier, Rectangle or Circle row has a right-hand **Parent** menu: choose
  another shape from the same layer to indent the child and inherit the parent
  shape chain's transform. Row order still controls blending, so a child does
  not move in the stack. Brush, Clone and Reveal strokes cannot be parents.
  Cycles, cross-layer links and invalid references are rejected, and renaming a
  parent updates its children. A layer's **TF** still transforms every item in
  that layer. Rectangle, Ellipse and closed Bezier items show a three-handle
  centre gizmo: the blue circle rotates, the gold square scales uniformly and
  the green diamond below the centre moves the whole shape by its Translate
  knobs. Moving a parent with that handle carries its children. Rectangle and
  Ellipse items use every transformed point, so they no longer deform under
  rotation or non-uniform scale.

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

#### `Precomp`

- **Role:** Render a referenced .slt project or its pre-rendered frames.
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

- **Role:** Scale opacity.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Opacity`, `Fade To`.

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

- **Role:** Offset hue, saturation, value.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Hue`, `Saturation`, `Value`.

#### `HueCurves`

- **Role:** Hue rotate / saturate / gain.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Hue Rotate`, `Saturation`, `Gain`, `Mix`.

#### `ColorCorrect`

- **Role:** Lift, gamma and gain.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Lift / Gamma / Gain › Lift`, `Lift / Gamma / Gain › Gamma`, `Lift / Gamma / Gain › Gain`, `Global › Saturation`, `Global › Mix`.

#### `ColorSpace`

- **Role:** Convert between transfer functions.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Convert`, `OpenColorIO › From`, `OpenColorIO › To`.

#### `ColorLookup`

- **Role:** Parametric black/mid/white lookup curve per channel.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Curves › Master Curve`, `Curves › Red Curve`, `Curves › Green Curve`, `Curves › Blue Curve`, `Curves › Alpha Curve`, `Channels › Master`, `Channels › R`, `Channels › G`, `Channels › B`, `Channels › A`, `Curve › Range min`, `Curve › Range max`, `Curve › Display`, `Options › Master Curve Mode`, `Options › Luminance Math`, `Options › Clamp Black`, `Options › Clamp White`, `Options › (Un)premultiply`, `Options › Mix`.

#### `Grade`

- **Role:** Black point, white point and gamma colour grade.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Range › Black Point`, `Range › White Point`, `Grade › Lift`, `Grade › Gain`, `Grade › Multiply`, `Grade › Offset`, `Grade › Gamma`, `Options › Reverse`, `Options › Clamp Black`, `Options › Clamp White`, `Options › Mix`.

#### `ChannelsManager`

- **Role:** Rearrange RGBA channels or select a whole EXR layer.
- **Sockets:** `A` · `B` · `Mask`
- **Settings:** `Output › Output Layer`, `Output › UV Mapping`, `Channels › R`, `Channels › G`, `Channels › B`, `Channels › A`, `Channels › Set GBA From R`, `Output › Output Components`, `Options › Unpremultiply Output`.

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

#### `HeatDistortion`

- **Role:** Displace pixels with animated procedural noise.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Amplitude`, `Scale`, `Octaves`, `Seed`, `Animation › Evolution`, `Animation › Direction`, `Options › Clamp Source`, `Options › Mix`.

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
- **Settings:** `Method › Method`, `Temporal › Neighbour Frames`, `Temporal › Temporal Amount`, `Temporal › Motion Threshold`, `Spatial › Spatial Amount`, `Spatial › Radius (px)`, `Spatial › Edge Threshold`, `Options › Mix`.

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

- **Role:** Matte from colour distance.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Key Colour`, `Tolerance`, `Softness`, `Spill Suppress`.

#### `DiffKey`

- **Role:** Matte from the difference of two inputs.
- **Sockets:** `A` · `B` · `Mask`
- **Settings:** `Gain`, `Invert`, `Premultiply`.

#### `Speck`

- **Role:** PIK / IBK style clean-plate keyer with despill and masks.
- **Sockets:** `Fg` · `PFg` · `C` · `Bg` · `InM` · `OutM` · `Mask`
- **Settings:** `Key › Screen Type`, `Key › Screen Colour`, `Key › No Key`, `Key › Red Weight`, `Key › Blue/Green Weight`, `Key › Alpha Bias`, `Despill › Despill Bias`, `Despill › Use Alpha Bias for Despill`, `Despill › Screen Subtraction`, `Screen Matte › Clamp`, `Screen Matte › Clip Black`, `Screen Matte › Clip White`, `Replace › Screen Replace`, `Replace › Screen Replace Colour`, `Replace › Source Alpha`, `Replace › Inside Replace`, `Replace › Inside Replace Colour`, `Background › Use Bg Luminance`, `Background › Use Bg Chroma`, `Background › Colorspace`, `Output › Output Mode`.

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

#### `Under`

- **Role:** Composite under a background.
- **Sockets:** `Foreground` · `Background` · `Mask`
- **Settings:** `Opacity`.

#### `Mix`

- **Role:** Linear blend of two inputs.
- **Sockets:** `A` · `B` · `Mask`
- **Settings:** `Mix`.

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

- **Role:** Select one of up to ten inputs at each frame.
- **Sockets:** `Input 1` · `Input 2`
- **Settings:** `Input`.

### 5.6 Transform

#### `STMap`

- **Role:** Remap an image with a normalized UV map.
- **Sockets:** `UV` · `Source` · `Mask`
- **Settings:** `Channels › U Channel`, `Channels › V Channel`, `Channels › Alpha Channel`, `Channels › Unpremultiply UV`, `Mapping › UV Offset`, `Mapping › UV Scale`, `Mapping › V Origin`, `Mapping › Wrap U`, `Mapping › Wrap V`, `Sampling › Filter`, `Sampling › Clamp Output`, `Sampling › Black Outside`, `Options › Unpremultiply`, `Options › Mix`.

#### `Retime`

- **Role:** Change clip timing with speed and a warp curve.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Timing › Reverse Input`, `Timing › Speed`, `Warp › Warp Curve`, `Sampling › Filter`.

#### `Transform`

- **Role:** Translate, rotate and scale around a centre, with Natron-style motion blur.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Translate › Translate X`, `Translate › Translate Y`, `Scale › Scale X`, `Scale › Scale Y`, `Rotate › Rotate`, `Pivot › Centre X`, `Pivot › Centre Y`, `Options › Wrap Edges`, `Motion Blur › Enable`, `Motion Blur › Shutter`, `Motion Blur › Offset`, `Motion Blur › Samples`.

#### `CornerPin`

- **Role:** Four-corner perspective warp.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Top Left`, `Top Right`, `Bottom Right`, `Bottom Left`.

#### `Crop`

- **Role:** Cut the image to a rectangle and optionally reframe.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Rectangle › Left`, `Rectangle › Top`, `Rectangle › Right`, `Rectangle › Bottom`, `Rectangle › Softness`, `Output › Reformat Output`, `Output › Black Outside`.

#### `Reformat`

- **Role:** Resize the image to another format or scale.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Format › Type`, `Format › Width`, `Format › Height`, `Scale › Scale X`, `Scale › Scale Y`, `Options › Force This Shape`, `Options › Center`, `Options › Black Outside`.

#### `Tracking2D`

- **Role:** Track 2D features and drive path, steady or affine motion.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Tracks`, `Active Track`, `Auto Track › Auto Tracks`, `Auto Track › Auto Separation (px)`, `Reference Frame`, `Output`, `Pattern Size (px)`, `Search Area (px)`, `Match Metric`, `Pre-Blur`, `Match Against`, `Prediction`, `Min Match`, `Match Margin`, `If Match Is Low`, `Transform Model`, `Jitter Period`.

#### `PlanarTracker`

- **Role:** Track a plane and output corner pin, steady or translation.
- **Sockets:** `Input` · `Mask`
- **Settings:** `Corners`, `Reference Frame`, `Output`, `Patch Size (px)`, `Search Area (px)`, `Feature Grid`, `Min Match`.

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
- **Settings:** `Translate › Translate X`, `Translate › Translate Y`, `Translate › Translate Z`, `Rotate › Rotate X`, `Rotate › Rotate Y`, `Rotate › Rotate Z`, `Size › Width`, `Size › Height`, `Size › Project Ratio`, `Size › Lock Scale`, `Mesh › Subdivisions X`, `Mesh › Subdivisions Y`, `Bend › Bend Angle`, `Bend › Bend Axis`, `Bend › Bend Origin`, `Options › Opacity`, `Options › Double Sided`.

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
- **Settings:** `Model › Geometry`, `Model › Model (glb/gltf/obj/fbx/abc)`, `Model › Size`, `Model › Detail`, `Translate › Translate X`, `Translate › Translate Y`, `Translate › Translate Z`, `Rotate › Rotate X`, `Rotate › Rotate Y`, `Rotate › Rotate Z`, `Scale › Scale X`, `Scale › Scale Y`, `Scale › Scale Z`, `Scale › Lock Scale`, `Scale › Unify XYZ`, `Model › Visible`.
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

### 5.9 OFX

#### `Ofx`

- **Role:** Run an installed OpenFX image-effect plugin.
- **Sockets:** `Source` · `Mask`
- **Settings:** `OFX Plugin`.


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
