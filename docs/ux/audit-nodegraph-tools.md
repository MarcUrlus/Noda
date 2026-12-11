# Audit UX — Zone « Node Graph / Tools »

Date : 2026-12-06
Périmètre : `src/ui/graphview.rs` (3902 l.), `src/ui/shelf.rs` (728 l.)
Contexte lu : `src/ui/mod.rs`, `src/app.rs`, `src/ui/viewport3d.rs`, `src/ui/grouping.rs`,
`src/model/graph.rs`, `src/model/node.rs`, `src/model/custools.rs`, `src/ofx/host.rs`,
`src/script.rs`.
Statut : **audit lecture seule**. Aucune modification de code produit.
Cadre : `docs/ux/UX_AUDIT_FRAMEWORK.md` (tâche #749).

---

## 1. Chaîne de création Card 3D

Le parcours réel, avec un point de contrôle à chaque frontière. Toutes les étapes
ci-dessous s'exécutent **sur le thread UI, à l'intérieur de
`eframe::App::update()`** (`src/app.rs:5911`). Aucune n'est déportée sur un worker.

### 1.0 — Prérequis : ouvrir l'onglet « 3D » du shelf

| Frontière | Preuve | Nature du travail |
|---|---|---|
| Onglets de catégorie | `src/ui/shelf.rs:63-87` | 9 boutons, `format!` de tooltip **par frame** (`shelf.rs:82`) |
| Liste des outils de la catégorie | `src/ui/shelf.rs:234` — `for kind in NodeKind::of_category(st.category)` | `of_category` (`src/model/node.rs:1501-1507`) alloue un `Vec<NodeKind>` **à chaque frame** |
| Tuile d'un outil | `src/ui/shelf.rs:420-498` — `fn tile` | dessin + `String` de libellé (`shelf.rs:482-488`) + `format!` de tooltip (`shelf.rs:497`) **par frame et par tuile** |
| **Texture d'icône** | `src/ui/shelf.rs:462` → `icon_texture` (`shelf.rs:601-621`) | voir ci-dessous |

`shelf.rs:601-621` :

```rust
fn icon_texture<'a>(
    ctx: &egui::Context,
    icons: &'a mut HashMap<NodeKind, egui::TextureHandle>,
    kind: NodeKind,
) -> Option<&'a egui::TextureHandle> {
    if !icons.contains_key(&kind) {
        let bytes = icon_bytes(kind)?;
        let decoded = image::load_from_memory(bytes).ok()?.to_rgba8();
        let color = egui::ColorImage::from_rgba_unmultiplied(
            [decoded.width() as usize, decoded.height() as usize],
            decoded.as_raw(),
        );
        let texture = ctx.load_texture(
            format!("tool-icon-{}", kind.class_name()),
            color,
            egui::TextureOptions::LINEAR,
        );
        icons.insert(kind, texture);
    }
    icons.get(&kind)
}
```

Le cache `icons` est correct (une seule entrée par `NodeKind`), mais il est
**vide au premier affichage d'une catégorie**. Les 12 outils de `Category::ThreeD`
sont donc décodés **dans la même frame** : `image::load_from_memory` +
`to_rgba8()` + `ColorImage::from_rgba_unmultiplied` + `ctx.load_texture`
(qui fait `tex_mngr.write().alloc(...)`, egui 0.29.1 `src/context.rs:2052`).
Les PNG concernés (`shelf.rs:511-520`) pèsent au total **≈ 563 Ko** :
`Card3D.png` 57 Ko, `Material3D.png` 91 Ko, `Modele3D.png` 78 Ko,
`Scene3D.png` 79 Ko, `ScanlineRender.png` 64 Ko, `3D Projector.png` 58 Ko,
`Text3D.png` 33 Ko, `Particle3D.png` 30 Ko, `Camera3D.png` 26 Ko,
`Light3D.png` 18 Ko.

→ **12 décodages PNG + 12 uploads de texture sur le thread UI, en une seule
frame, sans aucun feedback.** C'est le premier « temps d'arrêt » du parcours,
avant même le clic sur Card 3D. Il est ensuite mis en cache pour toute la
session, donc il ne se reproduit pas.

`shelf.rs:520` — l'icône de Card 3D est bien embarquée :

```rust
NodeKind::Card3D => Some(include_bytes!("../../assets/Card3D.png")),
```

### 1.1 — Clic sur la tuile : Action émise

| Frontière | Preuve | Nature du travail |
|---|---|---|
| Zone cliquable | `src/ui/shelf.rs:426` — `ui.allocate_exact_size(size, Sense::click())` | O(1) |
| Feedback d'appui | `src/ui/shelf.rs:432-438` | `resp.is_pointer_button_down_on()` → `accent.gamma_multiply(0.9)` |
| Émission de l'Action | `src/ui/shelf.rs:235-237` | `actions.push(Action::AddNodeAuto(kind))` |
| Variante | `src/ui/mod.rs:65` — `AddNodeAuto(NodeKind)` | — |

```rust
// src/ui/shelf.rs:233-239
ui.horizontal_wrapped(|ui| {
    for kind in NodeKind::of_category(st.category) {
        if tile(ui, &mut st.icons, kind).clicked() {
            actions.push(Action::AddNodeAuto(kind));
        }
    }
});
```

Deux points :

- egui émet `clicked()` **au relâchement**, donc l'Action n'existe qu'à la frame
  de release, pas à la frame de press.
- Le feedback d'appui existe (`shelf.rs:432-438`) mais **disparaît au
  relâchement**, exactement au moment où le travail commence. Il n'y a aucun
  feedback entre cet instant et l'apparition du node.

### 1.2 — Transport de l'Action : une frame de latence structurelle

```rust
// src/app.rs:5993-6024 (extrait, dans l'ordre d'exécution)
let mut actions: Vec<Action> = Vec::new();
self.shortcuts(ctx, &mut actions);
…
self.menu(ctx, &mut actions);
self.bottom_margin(ctx);
self.status_bar(ctx);                     // 6005 — lit self.status
if self.workspace == Workspace::Classic {
    self.timeline_panel(ctx);
    self.splitter_input(ctx);
    self.node_panel(ctx, &mut actions);   // 6009 — dessine le graphe
    self.main_area(ctx, &mut actions);    // 6010 — dessine viewer + shelf
} …
self.apply(actions, ctx);                 // 6024 — applique les actions
```

`graphview::show` est appelé depuis `node_panel` → `graph_contents`
(`src/app.rs:3918`), donc **avant** `apply`. Conséquence directe :

- à la frame où le clic est pris en compte, **le graphe a déjà été dessiné sans
  le nouveau node** ;
- `self.status` est lu à `app.rs:6005`, donc le message « added Card 3D »
  n'apparaît lui aussi qu'à la frame suivante ;
- le node et le message ne deviennent visibles qu'à la frame N+1, **après** le
  rebuild décrit en 1.6.

### 1.3 — Création du node (couche modèle, défauts, allocation des paramètres)

```rust
// src/app.rs:3164-3186
Action::AddNodeAuto(kind) => {
    let source = self.active_viewer();
    let upstream = self.selected_source();
    let centre = self.graph.creation_world();
    let id = self.project.graph.add_node(kind, [0.0, 0.0]);
    self.place_created_node(id, upstream, centre);
    self.project.selected = Some(id);
    self.finish_added_node(id, kind, source);
    let linked = connect_created_node(&mut self.project.graph, upstream, id);
    self.status = if linked { format!("added {} from {}", …) }
                  else { format!("added {}", …) };
    self.dirty = true;
    if kind == NodeKind::FileIn { self.choose_file_in_media(id); }
}
```

| Sous-étape | Preuve | Coût |
|---|---|---|
| `active_viewer()` | `app.rs:1527-1544` | scan O(n) de `graph.nodes` |
| `selected_source()` | `app.rs:1519-1523` → `graph.node(id)` (`graph.rs:342-344`) | scan O(n) |
| `creation_world()` | `graphview.rs:396-400` | O(1), lecture de `last_pointer_world` |
| `graph.add_node` | `graph.rs:369-372` | `unique_name` (`graph.rs:354-367`) : boucle `while` avec un `format!` + un scan O(n) **par candidat** → O(n·k) ; puis `add_node_named` (`graph.rs:374-389`) : `by_name` O(n) + `Node::new` |
| `default_params` de Card3D | `node.rs:2864-2896` | **17 `Param`** alloués, chacun avec ses `String` de clé, libellé et groupe |
| `place_created_node` | `app.rs:2338-2343` → `created_node_position` (`app.rs:6219-6237`) | 2 × `graph.node()` O(n) |
| `finish_added_node` | `app.rs:1415-1421` | **no-op pour Card3D** (seul `Viewer` est traité) |
| `connect_created_node` | `app.rs:736-754` | `graph.nodes.iter().find_map(...)` O(n·slots) + `insert_node_into_connection` ou `connect_upstream_by_default` |
| `self.status = format!(...)` | `app.rs:3173-3181` | 1 `format!` |

**Verdict de cette étape : bon marché.** Quelques scans O(n), ~17 allocations de
`Param`, un `format!`. Rien qui justifie un sentiment de lenteur. En revanche :

- **aucun `ctx.request_repaint()` n'est émis ici** ;
- `self.project.selected = Some(id)` (`app.rs:3170`) **contourne**
  `select_node_without_render` (`app.rs:2984-2997`), donc `reveal_selected_scene`
  (`app.rs:2951-2979`) n'est **pas** appelé ;
- `self.graph.selection` (`graphview.rs:286`) n'est **pas** mis à jour ; il sera
  resynchronisé à la frame suivante par `sync_selection_from_app`
  (`graphview.rs:24-45`), qui alloue un `Vec` à chaque frame.

### 1.4 — Insertion dans le graphe (position, auto-connexion)

- Position : `created_node_position` (`app.rs:6219-6237`). Si un node amont est
  sélectionné et que le nouveau node a un `default_input_slot()`, il est empilé
  sous l'amont avec un gap fixe de 50 px (`INSERTED_NODE_GAP`, `app.rs:1122`) ;
  sinon il est centré sur `creation_world()`.
- Auto-connexion : `connect_created_node` (`app.rs:736-754`). Si l'amont alimente
  déjà une entrée image en aval, le nouveau node est **épissé** dans le lien
  (`insert_node_into_connection`) ; sinon il prend l'amont sur son entrée par
  défaut. Pour Card3D, `default_input_slot()` vaut `Some(0)` (son unique entrée
  `IMG`, `node.rs:1129` + `node.rs:1247`).
- **Aucune création de Scene 3D, aucune connexion à un hub.** Voir 1.5.

### 1.5 — Activation de la vue 3D : **elle n'a pas lieu**

C'est le point le plus important de la chaîne, et il contredit l'hypothèse de
départ du cadre d'audit.

`ViewMode::Scene` n'est écrit qu'à un seul endroit :

```rust
// src/app.rs:2951-2961 — reveal_selected_scene
fn reveal_selected_scene(&mut self, id: NodeId) {
    let Some(kind) = self.project.graph.node(id).map(|n| n.kind) else { return; };
    if kind == NodeKind::Scene3D {
        self.pinned_scene = Some(id);
        self.pane_modes[0] = ViewMode::Scene;
        self.frame_pending = true;
    }
    …
}
```

et `reveal_selected_scene` n'est appelé que depuis `select_node_without_render`
(`app.rs:2988`). Or `AddNodeAuto` écrit `self.project.selected` **directement**
(`app.rs:3170`) sans passer par `select_node_without_render`.

→ **Créer un Card 3D n'ouvre aucun viewport 3D, ne crée aucun Scene 3D, ne
compile aucune scène, ne pose aucun `frame_pending`.**

La vue 3D ne s'ouvre que si l'utilisateur clique « 3D » dans l'en-tête du pane :

```rust
// src/app.rs:4569-4574
let activate_3d = ui
    .selectable_value(&mut self.pane_modes[pane], ViewMode::Scene, "3D")
    .clicked();
if activate_3d {
    self.bootstrap_3d_base();
}
```

`bootstrap_3d_base` (`app.rs:2928-2946`) appelle `ensure_3d_base`
(`app.rs:929-976`) qui, si aucun hub n'existe, **crée un Scene 3D et un
Camera 3D**, les connecte, puis pose `frame_pending = true`. Il ne connecte
**pas** le Card 3D déjà présent : l'utilisateur doit le câbler à la main sur une
entrée `Object` du hub (`Scene3D` expose `CAM`, `Object 1`, `Object 2` par
défaut — `node.rs:1132`, `SCENE_MIN_INPUTS = 2` / `SCENE_OBJECT_START = 1`,
`graph.rs:27-30`).

### 1.6 — Reconstruction viewer + vignettes : **le blocage**

Le `dirty = true` posé à `app.rs:3182` n'est pas consommé dans la même frame :

```rust
// src/app.rs:5964-5991 — en TÊTE de update(), avant apply()
let pointer_down = ctx.input(|i| i.pointer.primary_down());
let continuous_interaction = self.graph.is_interacting() || pointer_down;
match rebuild_request(
    self.dirty,
    self.deferred_rebuild,
    self.full_pending,
    continuous_interaction,
    self.last_change.elapsed(),
) {
    RebuildRequest::Deferred => { … }
    RebuildRequest::Preview => {
        self.deferred_rebuild = false;
        self.last_change = Instant::now();
        self.full_pending = self.proxy < 1.0;   // 5982
        self.rebuild(ctx, self.proxy);          // 5983  ← le blocage
        self.dirty = false;
    }
    RebuildRequest::Full => {
        self.full_pending = false;
        self.rebuild(ctx, 1.0);                 // 5988  ← second blocage
    }
    RebuildRequest::None => {}
}
```

À la frame du clic, `dirty` vaut encore `false` → `RebuildRequest::None`. Le
rebuild n'a lieu qu'à la **frame suivante**, avec `proxy = 0.5` (`app.rs:1360`).

`rebuild` (`app.rs:1713-1852`) est **entièrement synchrone** :

| Ligne | Travail |
|---|---|
| `1717` | `self.renderer.clear()` — vide le cache de rendu |
| `1721-1722` | `set_colour_config(self.project.colour.config().ok())` |
| `1741-1770` | `render_guarded(...)` — rendu complet du Viewer (toute la chaîne amont), à demi-résolution |
| `1816` | **`self.thumbs.clear()`** |
| `1818-1843` | boucle sur **tous** les nodes : pour chaque `shows_source_thumbnail()`, `render_guarded` (rendu complet de sa chaîne amont), `img.resized(150, 92)`, `to_rgba8`, `ColorImage::from_rgba_unmultiplied`, `ctx.load_texture(format!("thumb{}", n.id), …)` |
| `1847` | `self.last_render_ms = t0.elapsed()…` — **la métrique existe déjà** |

Le point critique est `1816-1843` :

```rust
self.thumbs.clear();
let mut failed_preview = None;
for n in &self.project.graph.nodes {
    if !n.kind.shows_source_thumbnail() || n.preview_collapsed {
        continue;
    }
    let rendered =
        render_guarded(&mut self.renderer, &self.project.graph, n.id, frame, &fmt);
    let img = match rendered { Ok(Some(img)) => img, Ok(None) => continue, Err(e) => { … } };
    let small = img.resized(150, 92);
    let data = small.to_rgba8(0.0, 1.0, 0);
    let ci = egui::ColorImage::from_rgba_unmultiplied([small.w, small.h], &data);
    let t = ctx.load_texture(
        format!("thumb{}", n.id),
        ci,
        egui::TextureOptions::LINEAR,
    );
    self.thumbs.insert(n.id, t);
}
```

`self.thumbs.clear()` détruit les `TextureHandle` existants, donc chaque
`ctx.load_texture` recrée une texture GPU (`tex_mngr.write().alloc(...)`,
egui 0.29.1 `src/context.rs:2052`). **Chaque rebuild = un rendu complet + un
upload GPU par node source**, et ce pour un node qui vient d'être ajouté sans
aucun effet sur l'image.

Card3D lui-même n'est pas concerné (`is_source()` est faux car
`image_input_count() == 1`, `node.rs:1298-1302`), mais tous les FileIn,
Background, Ramp, Noise, Checkerboard, ColorWheel… le sont.

### 1.7 — Second rebuild + boucle de repaint

`app.rs:5982` : `self.full_pending = self.proxy < 1.0` → `true` (proxy = 0.5).

```rust
// src/app.rs:6032-6040 — fin de update()
if self.dirty
    || self.deferred_rebuild
    || continuous_interaction
    || self.full_pending
    || self.range.is_some()
    || self.tracking.is_some()
{
    ctx.request_repaint();
}
```

`full_pending` étant vrai, `request_repaint()` est émis **à chaque frame**,
c'est-à-dire que l'application repaint à cadence maximale pendant
`FULL_REBUILD_DELAY = 200 ms` (`app.rs:1089`), puis :

```rust
// src/app.rs:1112-1113
} else if full_pending && elapsed >= FULL_REBUILD_DELAY {
    RebuildRequest::Full
}
```

→ `self.rebuild(ctx, 1.0)` : **deuxième rebuild complet, pleine résolution, avec
re-rendu et re-upload de toutes les vignettes.**

### 1.8 — Coût de l'historique d'annulation, sur le même clic

```rust
// src/app.rs:5921-5933
let interactive = ctx.input(|i| {
    i.pointer.primary_down()
        || i.events.iter().any(|e| !matches!(e, egui::Event::PointerMoved(_)))
});
if interactive && self.history.open.is_none() {
    self.history.begin_frame(self.snapshot());
}
```

`snapshot()` (`app.rs:1854-1860`) fait `project: self.project.clone()` : **clone
profond de tout le projet** (tous les nodes, tous les params, toutes les clés
d'animation) sur la frame de press.

Puis, sur la frame de release, `finish_history` (`app.rs:1902-1929`) :

```rust
let current = edit_signature(&self.project, self.path.as_deref());  // 1927
self.history.commit(&current, pointer_down);
```

`edit_signature` (`app.rs:1134-1159`) fait `serde_json::to_string` de **tout le
graphe**, et `commit` (`app.rs:1246-1248`) appelle `baseline.signature()` qui en
fait **une seconde**. Soit **deux sérialisations JSON complètes du graphe par
geste**, plus un clone profond.

### 1.9 — Repaint et verdict

`ctx.request_repaint()` est bien émis (`app.rs:6039`), mais **uniquement en fin
d'`update()`**, après que `apply()` a posé `dirty`. Le graphe est dessiné à
`app.rs:3918`, c'est-à-dire **après** `rebuild` dans la même frame.

**Verdict sur le temps passé :**

| Étape | Coût | Bloquant ? |
|---|---|---|
| 1.0 Premier affichage de la catégorie 3D | 12 décodages PNG (~563 Ko) + 12 uploads de texture, **une seule fois par session** | oui, une fois |
| 1.1 Clic | O(1) | non |
| 1.3 Création du node | quelques scans O(n) + 17 `Param` + 1 `format!` | non |
| 1.4 Insertion | O(n·slots) | non |
| 1.5 Activation 3D | **n'a pas lieu** | — |
| 1.6 `rebuild(ctx, 0.5)` | rendu complet du Viewer + **rendu complet et upload de chaque node source** | **oui** |
| 1.7 `rebuild(ctx, 1.0)` 200 ms plus tard | idem, pleine résolution | **oui** |
| 1.8 Historique | 1 clone profond du projet + 2 sérialisations JSON du graphe | oui |

Le temps ne passe **pas** dans la création du node. Il passe dans `rebuild()`
(`app.rs:1713-1852`), exécuté **deux fois**, dont la première bloque l'affichage
même du node. Le sentiment de « non-réaction » vient de trois facteurs
cumulés :

1. le node n'est visible qu'**après** un rebuild complet du viewer et de toutes
   les vignettes (1.2 + 1.6) ;
2. aucun feedback n'est émis entre le relâchement et l'apparition (1.1) ;
3. un **second** rebuild pleine résolution arrive 200 ms plus tard, ce qui donne
   l'impression d'un deuxième temps d'arrêt (1.7).

---

## 2. Findings

### UX-NG-1 — Le node créé n'apparaît qu'après un rebuild complet du viewer et des vignettes

- `parcours` : J-CARD3D (et tout `AddNodeAuto` / `AddNodeAt` / `AddOfx` / `AddCustools`)
- `symptôme` : après le clic sur Card 3D, rien ne se passe à l'écran pendant un
  temps perceptible, puis le node apparaît d'un coup.
- `preuve` : `src/app.rs:6003-6024` (les panneaux sont dessinés avant `apply`) et
  `src/app.rs:5964-5991` (`rebuild_request` est évalué en tête d'`update()`, avant
  `apply`) :

  ```rust
  self.node_panel(ctx, &mut actions);   // 6009 — dessine le graphe SANS le node
  self.main_area(ctx, &mut actions);    // 6010
  …
  self.apply(actions, ctx);             // 6024 — crée le node, pose dirty = true
  ```

- `travail bloquant` : `SlateApp::rebuild` (`app.rs:1713-1852`) : `renderer.clear()`,
  rendu complet du Viewer via `render_guarded`, puis re-rendu + `resized` +
  `to_rgba8` + `ctx.load_texture` pour **chaque** node `shows_source_thumbnail()`
  (`app.rs:1816-1843`). Tout sur le thread UI, dans `update()`.
- `coût par frame` : O(S) rendus de chaîne amont + O(S) uploads de texture, où S
  est le nombre de nodes source non repliés. Indépendant de la nature du node
  créé : ajouter un Card 3D sans effet sur l'image déclenche quand même tout le
  travail.
- `hypothèse` : `dirty` est posé dans `apply()`, qui s'exécute après le dessin des
  panneaux et après `rebuild_request`. Le rebuild est donc forcément décalé d'une
  frame, et le graphe n'est redessiné qu'une fois ce rebuild terminé. Hypothèse
  vérifiable : poser un `Instant` dans `rebuild` et mesurer `last_render_ms`
  (`app.rs:1847`, déjà instrumenté) au moment d'un ajout de node.
- `mesure` : projet de référence avec 1 Viewer, 3 FileIn 1920×1080 et un node
  Merge. Cliquer sur Card 3D dans le shelf. Mesurer (a) le délai entre
  `primary_released` et la première frame où le node est dans `project.graph`,
  (b) `last_render_ms` à cette frame, (c) le frame time de la frame N+1.
  Attendu : `last_render_ms` de la frame N+1 ≈ `last_render_ms` d'un rendu
  normal, et le node absent de la frame N.
- `feedback` : absent. Le seul feedback est l'assombrissement de la tuile pendant
  l'appui (`shelf.rs:432-438`), qui disparaît au relâchement. La barre de statut
  (`app.rs:3719`, lue à `app.rs:6005`) n'affiche « added Card 3D » qu'à la frame
  suivante, après le rebuild.
- `friction cognitive` : l'utilisateur ne peut pas distinguer « le logiciel a
  pris en compte mon clic » de « le logiciel est gelé ». Aucun curseur d'attente,
  aucun texte transitoire.
- `sévérité` : 5
- `fréquence` : 4
- `confiance` : haute
- `correctif proposé` : séparer l'insertion dans le graphe (purement structurelle,
  sans effet sur l'image) du rebuild de l'image. Un node nouvellement créé dont la
  sortie n'alimente pas le Viewer ne doit invalider ni le rendu du Viewer ni les
  vignettes. Alternative : dessiner le graphe après `apply()`, ou émettre un
  repaint intermédiaire avec le node déjà inséré.
- `test de non-régression` : test d'intégration qui crée un Card 3D sur un graphe
  contenant un Viewer et 2 FileIn, et vérifie que le nombre d'appels à
  `render_guarded` / le nombre de textures recréées est inchangé par rapport à
  l'état initial.

### UX-NG-2 — `rebuild()` efface et recrée toutes les vignettes à chaque reconstruction

- `parcours` : J-CARD3D, J-PARAM, J-TL, J-PLAY — tout ce qui passe par `dirty`
- `symptôme` : chaque modification du graphe provoque un gel proportionnel au
  nombre de nodes source, même quand l'image affichée ne change pas.
- `preuve` : `src/app.rs:1816-1843` :

  ```rust
  self.thumbs.clear();
  let mut failed_preview = None;
  for n in &self.project.graph.nodes {
      if !n.kind.shows_source_thumbnail() || n.preview_collapsed { continue; }
      let rendered =
          render_guarded(&mut self.renderer, &self.project.graph, n.id, frame, &fmt);
      …
      let small = img.resized(150, 92);
      let data = small.to_rgba8(0.0, 1.0, 0);
      let ci = egui::ColorImage::from_rgba_unmultiplied([small.w, small.h], &data);
      let t = ctx.load_texture(format!("thumb{}", n.id), ci, egui::TextureOptions::LINEAR);
      self.thumbs.insert(n.id, t);
  }
  ```

- `travail bloquant` : pour chaque node source, un rendu complet de sa chaîne
  amont via `render_guarded` (qui appelle `renderer.render`, donc re-décode la
  séquence si le cache est froid), un redimensionnement, une conversion RGBA8 et
  un `ctx.load_texture`.
- `coût par frame` : O(S × coût de rendu d'une chaîne) + O(S) allocations de
  texture GPU. `self.thumbs.clear()` invalide les `TextureHandle`, donc
  `ctx.load_texture` fait un `tex_mngr.write().alloc(...)` (egui 0.29.1
  `src/context.rs:2052`) au lieu d'un `TextureHandle::set` qui réutiliserait
  l'allocation existante.
- `hypothèse` : aucune clé d'invalidation par node n'est utilisée. La vignette est
  recalculée même si le node source, son amont, la frame courante et l'échelle de
  proxy sont inchangés. Hypothèse vérifiable : instrumenter le nombre de
  `render_guarded` par rebuild et le comparer au nombre de nodes source.
- `mesure` : projet avec 6 FileIn 4K et 1 Viewer. Modifier un paramètre sans effet
  sur les sources (par exemple l'exposition d'un Grade en aval). Mesurer
  `last_render_ms` avant et après. Attendu : le coût devrait être ~1 rendu, pas 7.
- `feedback` : absent pendant le rebuild ; le node modifié n'apparaît qu'après.
- `friction cognitive` : le coût d'un geste est imprévisible pour l'utilisateur —
  il dépend du nombre de sources du projet, pas de la complexité de son geste.
- `sévérité` : 5
- `fréquence` : 4
- `confiance` : haute (code lu ligne à ligne ; le coût GPU exact de la
  réallocation de texture reste à mesurer)
- `correctif proposé` : introduire une clé de cache par vignette
  (`(node id, frame, proxy, hash de l'amont)`) et ne re-rendre que les vignettes
  dont la clé change ; réutiliser le `TextureHandle` existant via `set` au lieu de
  `clear` + `load_texture`.
- `test de non-régression` : test qui modifie un paramètre d'un node en aval de
  toutes les sources et vérifie que le nombre de vignettes recalculées est 0.

### UX-NG-3 — Deux rebuilds par geste, plus une boucle de repaint de 200 ms

- `parcours` : J-CARD3D, J-PARAM, J-CONNECT
- `symptôme` : après un clic, l'interface semble répondre, puis se fige une
  seconde fois une fraction de seconde plus tard.
- `preuve` : `src/app.rs:5979-5989` et `src/app.rs:6032-6040` :

  ```rust
  RebuildRequest::Preview => {
      self.deferred_rebuild = false;
      self.last_change = Instant::now();
      self.full_pending = self.proxy < 1.0;   // 5982 → true (proxy = 0.5)
      self.rebuild(ctx, self.proxy);          // 5983
      self.dirty = false;
  }
  RebuildRequest::Full => {
      self.full_pending = false;
      self.rebuild(ctx, 1.0);                 // 5988
  }
  ```

  ```rust
  if self.dirty || self.deferred_rebuild || continuous_interaction
      || self.full_pending || … { ctx.request_repaint(); }
  ```

  et `src/app.rs:1112-1113` :

  ```rust
  } else if full_pending && elapsed >= FULL_REBUILD_DELAY {
      RebuildRequest::Full
  }
  ```

- `travail bloquant` : `rebuild(0.5)` puis `rebuild(1.0)`, chacun avec le
  re-rendu et le re-upload de toutes les vignettes (UX-NG-2). Entre les deux,
  `request_repaint()` est émis à chaque frame, donc l'application tourne à
  cadence maximale pendant `FULL_REBUILD_DELAY = 200 ms` (`app.rs:1089`) sans
  rien produire.
- `coût par frame` : 2 × O(S × rendu de chaîne) + 200 ms de frames de dessin du
  graphe et du shelf à cadence maximale (qui paient eux-mêmes les coûts
  UX-NG-8 à UX-NG-12).
- `hypothèse` : le proxy d'interaction (0.5, `app.rs:1360`) est conçu pour les
  gestes continus, mais il s'applique aussi aux gestes ponctuels, où le rebuild
  pleine résolution est déclenché 200 ms plus tard même si l'image n'a pas
  changé. Hypothèse vérifiable : compter les appels à `rebuild` par clic sur un
  node sans effet sur l'image.
- `mesure` : même projet que UX-NG-1. Cliquer sur Card 3D. Compter les appels à
  `rebuild` et la somme de `last_render_ms` sur 1 seconde. Attendu : 2 appels,
  et un frame time moyen sur les 200 ms intermédiaires.
- `feedback` : le premier rebuild produit un changement visible (le node
  apparaît), le second non — d'où l'impression d'un « deuxième temps d'arrêt »
  sans cause apparente.
- `friction cognitive` : l'utilisateur ne peut pas anticiper le coût d'un clic.
  Deux gels successifs pour un seul geste détruisent la confiance.
- `sévérité` : 4
- `fréquence` : 4
- `confiance` : haute
- `correctif proposé` : ne pas programmer de `Full` quand l'image n'a pas changé ;
  n'émettre `request_repaint()` pour `full_pending` qu'une fois, avec
  `request_repaint_after(FULL_REBUILD_DELAY)`, au lieu d'un repaint inconditionnel
  par frame.
- `test de non-régression` : test unitaire de `rebuild_request` couvrant le cas
  « un seul rebuild quand le rendu est identique », et test d'intégration
  comptant les `rebuild` pour un ajout de node sans effet sur l'image.

### UX-NG-4 — Premier affichage d'une catégorie du shelf : tous les PNG décodés et uploadés dans une frame

- `parcours` : J-CARD3D (étape 1.0), et tout changement d'onglet du shelf
- `symptôme` : le premier clic sur l'onglet « 3D » (ou toute autre catégorie)
  produit un à-coup net avant que les tuiles n'apparaissent.
- `preuve` : `src/ui/shelf.rs:462` → `icon_texture` (`src/ui/shelf.rs:601-621`) :

  ```rust
  if !icons.contains_key(&kind) {
      let bytes = icon_bytes(kind)?;
      let decoded = image::load_from_memory(bytes).ok()?.to_rgba8();
      let color = egui::ColorImage::from_rgba_unmultiplied(
          [decoded.width() as usize, decoded.height() as usize],
          decoded.as_raw(),
      );
      let texture = ctx.load_texture(
          format!("tool-icon-{}", kind.class_name()),
          color,
          egui::TextureOptions::LINEAR,
      );
      icons.insert(kind, texture);
  }
  ```

  avec `src/ui/shelf.rs:511-520` pour les 12 outils 3D, dont
  `NodeKind::Card3D => Some(include_bytes!("../../assets/Card3D.png"))`.
- `travail bloquant` : 12 × (`image::load_from_memory` + `to_rgba8()` +
  `ColorImage::from_rgba_unmultiplied` + `ctx.load_texture`). Les PNG 3D
  totalisent ≈ 563 Ko (`Material3D.png` 91 Ko, `Modele3D.png` 78 Ko,
  `Scene3D.png` 79 Ko, `ScanlineRender.png` 64 Ko, `3D Projector.png` 58 Ko,
  `Card3D.png` 57 Ko, `Text3D.png` 33 Ko, `Particle3D.png` 30 Ko,
  `Camera3D.png` 26 Ko, `Light3D.png` 18 Ko).
- `coût par frame` : one-shot par catégorie et par session, mais O(K) dans la
  frame, avec K = nombre d'outils de la catégorie.
- `hypothèse` : le cache `ShelfState::icons` (`shelf.rs:36`) n'est rempli que
  lorsque la tuile est dessinée, donc la première frame d'une catégorie paie
  tous ses décodages d'un coup. Hypothèse vérifiable : mesurer le frame time de
  la première frame après un changement de `st.category`.
- `mesure` : lancer l'application, cliquer sur l'onglet « 3D », relever le frame
  time de la frame de transition. Attendu : un pic isolé. Répéter le clic :
  attendu, pas de pic.
- `feedback` : absent. Les tuiles apparaissent déjà chargées, sans état de
  chargement.
- `friction cognitive` : l'utilisateur attribue ce à-coup à l'action qu'il vient
  de faire (changer d'onglet), pas au chargement d'icônes.
- `sévérité` : 4
- `fréquence` : 3 (une fois par catégorie et par session)
- `confiance` : haute pour le caractère bloquant et synchrone ; moyenne pour la
  magnitude exacte (dépend du décodeur PNG et du backend GL)
- `correctif proposé` : précharger les icônes par étapes (une ou deux par frame,
  via `ctx.request_repaint_after`) ou au démarrage dans un thread de fond, et
  dessiner la tuile avec le glyphe de repli (`glyph_for`, `shelf.rs:626-633`)
  tant que la texture n'est pas prête.
- `test de non-régression` : test qui vérifie que `icon_texture` n'est appelé
  qu'une fois par `NodeKind` sur 10 frames successives, et que le nombre de
  décodages par frame est borné.

### UX-NG-5 — `apply()` s'exécute après le dessin des panneaux : une frame de latence sur toute Action

- `parcours` : tous les parcours passant par `Vec<Action>`
- `symptôme` : chaque action a un temps de réponse minimal d'une frame, même
  quand elle est instantanée.
- `preuve` : `src/app.rs:5993-6024` (voir extrait en UX-NG-1). `self.apply(actions, ctx)`
  est à la ligne 6024, après `menu` (6003), `status_bar` (6005), `node_panel` (6009)
  et `main_area` (6010).
- `travail bloquant` : aucun travail supplémentaire, mais le résultat de
  l'action n'est jamais visible dans la frame qui l'a produite.
- `coût par frame` : 1 frame de latence, soit ~16 ms à 60 Hz, plus le coût du
  rebuild quand l'action invalide l'image (UX-NG-1).
- `hypothèse` : l'ordre dessin → `apply` est un choix d'architecture (les widgets
  egui produisent des actions, l'état est muté après). Hypothèse vérifiable :
  comparer l'état de `project.graph` à la fin de `update()` et le contenu de la
  frame produite.
- `mesure` : émettre un `Action::Select(id)` sur un node, mesurer le nombre de
  frames entre l'événement et le changement de couleur de l'anneau de sélection.
  Attendu : 1 frame au minimum.
- `feedback` : retardé d'une frame pour toute action, y compris la barre de
  statut (`app.rs:6005` lit `self.status` avant `apply`).
- `friction cognitive` : faible isolément, mais se compose avec UX-NG-1 pour
  transformer un délai d'une frame en gel de plusieurs centaines de millisecondes.
- `sévérité` : 4
- `fréquence` : 5
- `confiance` : haute
- `correctif proposé` : appliquer les actions avant le dessin des panneaux, ou
  dessiner le graphe deux fois (une fois avant, une fois après) — la première
  option est plus simple.
- `test de non-régression` : test d'intégration vérifiant que le node créé par
  `AddNodeAuto` est présent dans le graphe **avant** le dessin de la frame qui
  contient le clic.

### UX-NG-6 — Clone profond du projet et deux sérialisations JSON du graphe par geste

- `parcours` : J-CARD3D, J-DRAG, J-PARAM — tout geste interactif
- `symptôme` : le premier frame d'un geste est plus lent que les suivants, sans
  raison visible ; le coût croît avec la taille du projet.
- `preuve` : `src/app.rs:5931-5933` :

  ```rust
  if interactive && self.history.open.is_none() {
      self.history.begin_frame(self.snapshot());
  }
  ```

  `snapshot()` (`src/app.rs:1854-1860`) :

  ```rust
  fn snapshot(&self) -> EditSnapshot {
      EditSnapshot {
          project: self.project.clone(),
          path: self.path.clone(),
          graph_selection: self.graph.selection.clone(),
      }
  }
  ```

  et `src/app.rs:1927` + `src/app.rs:1246-1248` :

  ```rust
  let current = edit_signature(&self.project, self.path.as_deref());
  self.history.commit(&current, pointer_down);
  ```

  ```rust
  let changed = baseline
      .map(|s| s.signature() != current_signature)
      .unwrap_or(false);
  ```

  `edit_signature` (`src/app.rs:1134-1159`) fait
  `serde_json::to_string(&Signature { graph: &project.graph, … })`.
- `travail bloquant` : 1 × `project.clone()` (tous les nodes, tous les params,
  toutes les clés d'animation) + 2 × sérialisation JSON complète du graphe, sur
  le thread UI.
- `coût par frame` : une fois par geste (press), puis une fois par release. O(taille
  du projet) en temps et en mémoire. Le code contient déjà des commentaires
  indiquant que ce coût a été réduit mais pas éliminé (`app.rs:5928-5930`,
  `app.rs:1919-1922`).
- `hypothèse` : `edit_signature` est un proxy de « le projet a-t-il changé ? »
  qui sérialise tout le graphe ; un hash incrémental ou une comparaison
  structurelle serait bien moins cher. Hypothèse vérifiable : mesurer le temps de
  `edit_signature` sur un projet de 200 nodes.
- `mesure` : projet de 200 nodes avec 50 clés d'animation. Mesurer le temps de
  `snapshot()` et de `edit_signature()` (à instrumenter). Cliquer une tuile du
  shelf et relever le frame time de la frame de press et de la frame de release.
- `feedback` : aucun. Le coût est invisible.
- `friction cognitive` : aucune directement, mais contribue au sentiment de
  lenteur sur les gros projets.
- `sévérité` : 4
- `fréquence` : 4
- `confiance` : haute
- `correctif proposé` : remplacer `edit_signature` par un hash structurel
  incrémental (ou un compteur de révision par node), et ne prendre le snapshot
  complet que lorsqu'un changement est détecté.
- `test de non-régression` : test qui vérifie que `edit_signature` n'est pas
  appelé plus d'une fois par release, et un benchmark `benches/interaction`
  (déjà présent) sur un projet de 200 nodes.

### UX-NG-7 — Le viewport 3D clone tout le graphe et recompile la scène à chaque frame

- `parcours` : J-CARD3D (étape suivante obligatoire : ouvrir le pane 3D), J-3D
- `symptôme` : dès que le pane « 3D » est affiché, l'interface est nettement plus
  lente, et le simple survol de la fenêtre paraît hésitant.
- `preuve` : `src/app.rs:4413-4424` :

  ```rust
  let scene_graph = crate::script::eval_graph_if(
      &self.project.graph,
      &self.project.format,
      frame as f32,
      |n| n.kind.category() == Category::ThreeD,
  );
  let plan = engine::scene::compile_with_aspect(
      &scene_graph,
      scene_slot,
      None,
      Some(scene_aspect),
  );
  ```

  et `src/script.rs:1756-1773` :

  ```rust
  pub fn eval_graph_if(graph: &Graph, fmt: &Format, frame: f32, include: impl Fn(&Node) -> bool) -> Graph {
      let mut baked = graph.clone();
      for node in &graph.nodes {
          if !include(node) { continue; }
          let evaluated = eval_node(node, graph, fmt, frame);
          if let Some(slot) = baked.node_mut(node.id) {
              slot.params = evaluated.params;
          }
      }
      baked
  }
  ```

  `scene_viewport` est appelé depuis `viewer_pane` (`app.rs:4583`) à chaque
  frame où `pane_modes[pane] == ViewMode::Scene`.
- `travail bloquant` : `graph.clone()` (clone profond de **tous** les nodes, y
  compris les nodes 2D, les paramètres et les clés d'animation) + `eval_node` par
  node 3D + `scene::compile_with_aspect` (parcours du sous-graphe, construction
  des maillages, des caméras, des lumières) + `self.renderer.render` pour chaque
  texture de carte (`app.rs:4436-4477`). Aucun cache.
- `coût par frame` : O(n) clone profond + O(n₃D × params) évaluation + O(n₃D)
  compilation, **à chaque frame**, que la scène ait changé ou non.
- `hypothèse` : le plan de scène n'est pas mis en cache. Une clé
  `(frame, hash du sous-graphe 3D, format)` permettrait de ne recompiler que
  lorsque la scène change réellement. Hypothèse vérifiable : compter les appels
  à `compile_with_aspect` sur 60 frames sans interaction.
- `mesure` : projet avec 1 Scene 3D, 1 Camera 3D, 3 Card 3D, 1 Scanline Render.
  Ouvrir le pane « 3D », ne rien toucher, mesurer le frame time moyen sur 60
  frames, puis comparer avec le pane « Viewer ». Attendu : écart significatif.
- `feedback` : le viewport s'affiche, mais son coût est permanent.
- `friction cognitive` : l'utilisateur ne peut pas savoir que l'onglet 3D est
  « cher ». Il a l'impression que le logiciel est lent en général.
- `sévérité` : 5
- `fréquence` : 4
- `confiance` : haute
- `correctif proposé` : mettre en cache le `plan` et le `scene_graph` avec une
  clé d'invalidation explicite ; à défaut, ne recompiler que sur changement de
  frame ou de topologie 3D.
- `test de non-régression` : test qui dessine 60 frames de viewport 3D sans
  changement et vérifie que `compile_with_aspect` n'est appelé qu'une fois.

### UX-NG-8 — La boucle de dessin des connexions est quadratique

- `parcours` : J-ZOOM, J-PAN, J-DRAG, J-CARD3D — toute frame dessinant le graphe
- `symptôme` : le graphe ralentit de façon disproportionnée quand on ajoute des
  nodes, même peu connectés.
- `preuve` : `src/ui/graphview.rs:1753-1787` :

  ```rust
  for n in &graph.nodes {
      if hidden.contains(&n.id) { continue; }
      for (i, slot) in n.inputs.iter().enumerate() {
          if !viewer_port_visible(n, i) { continue; }
          let Some(from) = slot else { continue };
          let p1 = ts(port_in_world(n, i), rect, zoom, pan);
          let (p0, hot) = if hidden.contains(from) {
              …
          } else {
              let Some(f) = graph.node(*from) else { continue };   // 1771 — scan O(n)
              let hot = selected == Some(n.id)
                  || selected == Some(f.id)
                  || selection.contains(&n.id)
                  || selection.contains(&f.id);
              (ts(port_out_world(f), rect, zoom, pan), hot)
          };
          draw_noodle(&painter, p0, p1, …);
      }
  }
  ```

  `graph.node(*from)` est `self.nodes.iter().find(|n| n.id == id)`
  (`src/model/graph.rs:342-344`).
- `travail bloquant` : pour chaque lien, un scan linéaire de `graph.nodes` +
  `port_in_world` (qui alloue, voir UX-NG-9) + `port_color` (qui alloue) +
  `draw_noodle` (un `CubicBezierShape` par lien).
- `coût par frame` : **O(E × n)** où E est le nombre de liens et n le nombre de
  nodes. Sur 200 nodes et 250 liens, ~50 000 comparaisons d'ids par frame, plus
  ~1 000 allocations (UX-NG-9).
- `hypothèse` : `Graph::node` est un scan linéaire sans index. Un `HashMap<NodeId, usize>`
  ou une table d'index Maintenue à jour rendrait la boucle O(E).
  Hypothèse vérifiable : instrumenter le nombre d'itérations de `Graph::node`
  par frame.
- `mesure` : générer un graphe de 200 nodes / 250 liens. Mesurer le frame time du
  pane graphe seul, zoom 1.0, sans interaction. Comparer avec un graphe de 50
  nodes / 60 liens. Attendu : croissance plus que linéaire.
- `feedback` : aucun ; le coût est invisible.
- `friction cognitive` : l'utilisateur perçoit « le logiciel devient lent avec
  les gros projets » sans cause identifiable.
- `sévérité` : 4
- `fréquence` : 5
- `confiance` : haute
- `correctif proposé` : ajouter un index `NodeId → position` à `Graph`, ou
  construire une table de correspondance une fois par frame et la passer aux
  boucles de dessin.
- `test de non-régression` : benchmark `benches/interaction` (déjà présent) avec
  un graphe de 200 nodes, et test asserting que le nombre d'appels à
  `Graph::node` par frame est borné par O(E).

### UX-NG-9 — `input_labels()` alloue un `Vec<String>` par port, appelé 2 à 3 fois par port et par frame

- `parcours` : toute frame dessinant ou testant le graphe
- `symptôme` : le graphe « traîne » sur les projets moyens, même sans interaction,
  et le coût ne dépend pas de ce que l'utilisateur fait.
- `preuve` : `src/model/graph.rs:226-244` :

  ```rust
  pub fn input_labels(&self) -> Vec<String> {
      match self.kind {
          NodeKind::Switch | NodeKind::ContactSheet => (0..self.inputs.len())
              .map(|i| format!("Input {}", i + 1))
              .collect(),
          NodeKind::Scene3D => std::iter::once("CAM".to_string())
              .chain((SCENE_OBJECT_START..self.inputs.len())
                  .map(|i| format!("Object {}", i - SCENE_OBJECT_START + 1)))
              .collect(),
          _ => self.kind.inputs().iter().map(|s| (*s).to_string()).collect(),
      }
  }
  ```

  Appelants dans la boucle de dessin d'un node (`src/ui/graphview.rs:2003-2025`) :

  ```rust
  for i in 0..n.inputs.len() {
      if !viewer_port_visible(n, i) { continue; }
      let (side, world) = input_port(n, i);       // 2007 → input_labels()
      let p = ts(world, rect, zoom, pan);
      painter.circle_filled(p, pr, port_color(n, i));   // 2009 → input_labels()
      …
      if zoom > 0.55 {
          …
          painter.text(p + offset, Align2::CENTER_CENTER, port_caption(n, i), …);  // 2020 → input_labels()
      }
  }
  ```

  `input_port` (`graphview.rs:732-769`) appelle `n.input_labels()` **et** alloue
  un second `Vec<usize>` (`same_side`, ligne 746) ; `port_color`
  (`graphview.rs:1173-1183`), `port_caption` (`graphview.rs:780-805`),
  `input_hit_radius` (`graphview.rs:931-939`) et `is_mask_input`
  (`graphview.rs:941-946`) en font autant.
- `travail bloquant` : pour chaque node et chaque port, 2 à 3 `Vec<String>`
  contenant une `String` par entrée, plus un `Vec<usize>`. Les libellés sont
  des `&'static str` connus à la compilation pour la quasi-totalité des kinds.
- `coût par frame` : O(P × 3) allocations de `Vec` + O(P × 3 × k) allocations de
  `String`, où P est le nombre total de ports du graphe. Sur 200 nodes à
  2 ports : ~1 200 `Vec` + ~2 400 `String` **par frame**.
- `hypothèse` : `input_labels()` renvoie un type propriétaire par commodité, sans
  considérer le chemin chaud. Renvoyer un `Cow<'static, str>` ou un itérateur
  éviterait la quasi-totalité des allocations. Hypothèse vérifiable : compter les
  allocations par frame avec un compteur global.
- `mesure` : graphe de 200 nodes. Mesurer le nombre d'allocations par frame
  (compteur d'allocation global) et le frame time du pane graphe, zoom 1.0.
  Attendu : un ordre de grandeur au-dessus du strict nécessaire.
- `feedback` : aucun.
- `friction cognitive` : aucune directement ; coût purement interne.
- `sévérité` : 4
- `fréquence` : 5
- `confiance` : haute
- `correctif proposé` : introduire une variante non allouante
  (`input_label(i) -> Cow<'static, str>`) et l'utiliser dans `input_port`,
  `port_color`, `port_caption`, `input_hit_radius` et `is_mask_input` ;
  précalculer `same_side` par node plutôt que par port.
- `test de non-régression` : test qui vérifie que `input_labels()` et
  `input_label(i)` produisent les mêmes libellés pour tous les `NodeKind::ALL`,
  plus un benchmark d'allocations par frame.

### UX-NG-10 — Trois hit tests O(n × ports) sont exécutés à chaque frame, même sans geste

- `parcours` : tout survol du canvas du graphe
- `symptôme` : le simple survol du graphe coûte du temps machine, ce qui réduit la
  fréquence de repaint disponible pour les gestes.
- `preuve` : `src/ui/graphview.rs:1220` puis `1356-1361` :

  ```rust
  let drag_origin = press_origin.or(pointer);   // 1220
  …
  let over_port = drag_origin.map_or(false, |p| {
      hit_port(graph, &hidden, p, rect, zoom, pan).is_some()
          || hit_mask_port(graph, &hidden, p, rect, zoom, pan).is_some()
          || hit_input_port(graph, &hidden, p, rect, zoom, pan).is_some()
  });
  ```

  `press_origin()` renvoie `None` quand le bouton n'est pas enfoncé
  (egui 0.29.1 `src/input_state/mod.rs:997` : `self.press_origin = None;` au
  relâchement). Donc, hors appui, `drag_origin == pointer` et les trois hit tests
  s'exécutent **à chaque frame de survol**.
  `over_port` n'est utilisé que dans `can_start_node_drag`, lui-même conditionné
  par `resp.drag_started_by(Primary)` (`graphview.rs:1365-1367`).
- `travail bloquant` : `hit_port` (`graphview.rs:907-926`), `hit_mask_port`
  (`974-996`) et `hit_input_port` (`948-970`) sont des scans linéaires. Les deux
  derniers appellent `input_hit_radius` et `is_mask_input`, qui allouent
  (UX-NG-9).
- `coût par frame` : 3 × O(n × ports) + 2 × O(n × ports) allocations de
  `Vec<String>`, à chaque frame où le pointeur est sur le canvas.
- `hypothèse` : le calcul de `over_port` n'est nécessaire que pendant un drag
  naissant. Le déplacer sous `if resp.drag_started_by(...)` le rendrait gratuit
  hors geste. Hypothèse vérifiable : compter les appels à `hit_input_port` par
  frame en survol simple.
- `mesure` : graphe de 200 nodes, survoler le canvas sans cliquer pendant 60
  frames. Compter les appels à `hit_input_port` (à instrumenter). Attendu : 60,
  alors que 0 serait optimal.
- `feedback` : aucun.
- `friction cognitive` : aucune directement.
- `sévérité` : 3
- `fréquence` : 5
- `confiance` : haute (sémantique de `press_origin` vérifiée dans egui 0.29.1)
- `correctif proposé` : calculer `over_port` uniquement dans la branche
  `drag_started_by(Primary)` ; à plus long terme, un index spatial (grille) pour
  les hit tests.
- `test de non-régression` : test qui survole le canvas 10 frames sans appuyer et
  vérifie qu'aucun hit test n'est exécuté.

### UX-NG-11 — Aucun culling sur les noodles ni sur les Backdrops

- `parcours` : J-ZOOM, J-PAN
- `symptôme` : le zoom arrière sur un gros graphe ne devient pas plus rapide, alors
  que la plupart des nodes sont hors écran.
- `preuve` : les nodes sont cullés (`src/ui/graphview.rs:1824-1827`) :

  ```rust
  let r = sr(world_rect(n), rect, zoom, pan);
  if !rect.intersects(r) {
      continue;
  }
  ```

  mais pas les Backdrops (`graphview.rs:1706-1747`, aucune vérification de
  visibilité) ni les liens (`graphview.rs:1753-1787`, aucune vérification de
  visibilité).
- `travail bloquant` : un `CubicBezierShape` construit et ajouté au painter par
  lien, visible ou non ; un `rect_filled` + `rect_stroke` + `text` par Backdrop.
- `coût par frame` : O(E) formes de Bézier + O(B) rectangles, sans borne liée à la
  surface visible.
- `hypothèse` : le culling n'a été appliqué qu'à la boucle des nodes. Hypothèse
  vérifiable : compter les `Shape::CubicBezier` ajoutés par frame à un zoom où
  90 % du graphe est hors écran.
- `mesure` : graphe de 300 nodes / 400 liens étalé sur 10 000 × 6 000 px. Zoomer
  à 0.18 pour que ~5 % du graphe soit visible. Mesurer le frame time et le nombre
  de formes ajoutées. Attendu : le nombre de formes ne baisse pas.
- `feedback` : aucun.
- `friction cognitive` : l'utilisateur attend d'un zoom arrière qu'il accélère.
- `sévérité` : 3
- `fréquence` : 5
- `confiance` : haute
- `correctif proposé` : tester `rect.intersects()` sur la boîte englobante du
  noodle (`p0`/`p1` dilatés) et sur le rectangle du Backdrop avant de construire
  la forme.
- `test de non-régression` : test qui place tous les nodes hors du canvas et
  vérifie qu'aucune forme de noodle n'est ajoutée.

### UX-NG-12 — `hidden_ids()` est recalculé à chaque frame, en O(B × n)

- `parcours` : toute frame dessinant le graphe
- `symptôme` : les projets contenant des Backdrops sont plus lents, même quand
  aucun groupe n'est fermé.
- `preuve` : `src/ui/graphview.rs:1232` :

  ```rust
  let hidden = graph.hidden_ids();
  ```

  et `src/model/graph.rs:436-463` :

  ```rust
  pub fn hidden_ids(&self) -> HashSet<NodeId> {
      let mut hidden: HashSet<NodeId> = HashSet::new();
      loop {
          let mut added = false;
          for n in &self.nodes {
              if n.kind != NodeKind::Backdrop { continue; }
              let contents: Vec<NodeId> = if n.collapsed {
                  n.members.clone()
              } else if hidden.contains(&n.id) {
                  self.frame_members(n.id)      // O(n) par Backdrop
              } else {
                  Vec::new()
              };
              for m in contents {
                  if m != n.id && self.node(m).is_some() && hidden.insert(m) {
                      added = true;
                  }
              }
          }
          if !added { return hidden; }
      }
  }
  ```

  `frame_members` (`graph.rs:409-430`) est un scan O(n) de tous les nodes.
- `travail bloquant` : construction d'un `HashSet` + `n.members.clone()` +
  `self.node(m)` (scan O(n)) par membre + `frame_members` (O(n)) par Backdrop
  imbriqué, le tout dans une boucle qui répète jusqu'à stabilisation.
- `coût par frame` : O(n) dans le cas courant (aucun groupe fermé), mais
  O(B × n) avec B Backdrops, et O(B² × n) si des Backdrops sont imbriqués. Le
  coût est payé même quand `hidden` est vide.
- `hypothèse` : le résultat ne dépend que de la topologie des Backdrops
  (`collapsed`, `members`, `pos`, `frame_size`), qui ne change que lors d'un
  edit. Un cache invalidé par un compteur de révision du graphe le rendrait
  gratuit. Hypothèse vérifiable : compter les itérations de `frame_members` par
  frame.
- `mesure` : graphe de 200 nodes avec 10 Backdrops, 5 fermés. Mesurer le frame
  time du pane graphe avec et sans Backdrops, à topologie identique par ailleurs.
- `feedback` : aucun.
- `friction cognitive` : aucune directement.
- `sévérité` : 3
- `fréquence` : 5
- `confiance` : haute pour le caractère O(n) permanent ; moyenne pour l'impact
  réel (dépend du nombre de Backdrops)
- `correctif proposé` : cacher le `HashSet` dans `GraphViewState` avec une clé
  d'invalidation (compteur de révision du graphe ou signature des Backdrops) ;
  au minimum, court-circuiter quand aucun Backdrop n'est présent.
- `test de non-régression` : test qui dessine 60 frames sans changement et
  vérifie que `hidden_ids` n'est calculé qu'une fois.

### UX-NG-13 — Le menu « Add Tool » (clic droit) relit le disque et repars tous les `.custools` à chaque frame

- `parcours` : J-CARD3D (alternative au shelf : clic droit sur le canvas → Add Tool)
- `symptôme` : dès que le menu contextuel d'ajout d'outil est ouvert, l'interface
  devient lente, et chaque frappe dans le champ de recherche est coûteuse.
- `preuve` : `src/ui/graphview.rs:2462` :

  ```rust
  let custools_rows: Vec<_> = custools::scan(project_dir)
      .into_iter()
      .filter(|entry| {
          menu_matches(search.as_str(), &[&entry.name, &entry.description, &entry.category])
      })
      .map(|entry| {
          let caption = menu_label(&entry.name);
          (entry.path, entry.name, caption)
      })
      .collect();
  ```

  et `src/model/custools.rs:468-494` :

  ```rust
  pub fn scan(project_dir: Option<&Path>) -> Vec<LibraryEntry> {
      let mut seen = HashSet::new();
      let mut out = Vec::new();
      for dir in library_paths(project_dir) {
          let Ok(entries) = fs::read_dir(&dir) else { continue };
          for entry in entries.flatten() {
              …
              if let Ok(def) = CustoolDefinition::load(&path) {   // lecture + parse
                  out.push(LibraryEntry { path, name: def.name, … });
              }
          }
      }
      out.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
      out
  }
  ```

  `add_tool_menu` est appelé depuis `show` (`graphview.rs:2215`) à chaque frame où
  `st.add_menu` est `Some`. Le shelf, lui, met le résultat en cache
  (`shelf.rs:163-166`, `custools_scanned`) — le menu contextuel ne le fait pas.
- `travail bloquant` : `fs::read_dir` sur chaque dossier de bibliothèque +
  `CustoolDefinition::load` (lecture et désérialisation de chaque fichier
  `.custools`) + `to_ascii_lowercase` pour le tri, **à chaque frame** tant que le
  menu est ouvert.
- `coût par frame` : O(F) entrées de répertoire + O(F) lectures et parses de
  fichiers, avec F = nombre de `.custools`. Sur un antivirus Windows, chaque
  `read_dir` peut coûter plusieurs millisecondes.
- `hypothèse` : le cache `ShelfState::custools` / `custools_scanned`
  (`shelf.rs:33-35`) n'est pas partagé avec le menu contextuel. Hypothèse
  vérifiable : compter les appels à `custools::scan` sur 60 frames avec le menu
  ouvert.
- `mesure` : placer 20 fichiers `.custools` dans `%APPDATA%\Noda\custools`.
  Ouvrir le menu par clic droit sur le canvas, ne rien taper, mesurer le frame
  time moyen sur 60 frames. Attendu : nettement supérieur au frame time sans
  menu.
- `feedback` : le menu s'affiche, mais toute interaction dedans est lente.
- `friction cognitive` : l'utilisateur ne peut pas deviner qu'un menu contextuel
  fait des entrées-sorties. Le champ de recherche, qui devrait être instantané,
  paraît « hésitant ».
- `sévérité` : 4
- `fréquence` : 3
- `confiance` : haute
- `correctif proposé` : mettre le résultat de `custools::scan` en cache dans
  `GraphViewState` (ou le partager avec `ShelfState`), avec le même mécanisme
  d'invalidation que le shelf (`Reload` + changement de dossier de projet).
- `test de non-régression` : test qui ouvre le menu et dessine 60 frames sans
  changement, et vérifie que `custools::scan` n'est appelé qu'une fois.

### UX-NG-14 — Catégorie OFX du shelf : `plugin_list()` + filtrage + regroupement + tri à chaque frame

- `parcours` : J-SHELF (onglet OFX)
- `symptôme` : l'onglet OFX du shelf est plus lent que les autres, et le champ
  « Filter » semble répondre avec un temps de retard.
- `preuve` : `src/ui/shelf.rs:199-231` :

  ```rust
  let filter = st.ofx_filter.to_ascii_lowercase();
  let plugins: Vec<(String, String)> = crate::ofx::plugin_list()
      .into_iter()
      .filter(|(id, label)| {
          filter.is_empty()
              || id.to_ascii_lowercase().contains(&filter)
              || label.to_ascii_lowercase().contains(&filter)
      })
      .collect();
  …
  let groups = group_plugins(plugins, st.ofx_group);
  ```

  `plugin_list()` (`src/ofx/host.rs:275-290`) clone chaque identifiant et chaque
  libellé ; `group_plugins` (`shelf.rs:274-296`) construit un `BTreeMap`, alloue
  une `String` de groupe par plugin (`ofx_vendor` / `ofx_type`, `shelf.rs:300-418`,
  qui font `split`, `to_ascii_lowercase`, `format!`) puis trie chaque groupe.
- `travail bloquant` : O(P) clones de `String` + O(P) `to_ascii_lowercase` (2 par
  plugin dans le filtre, 1 à 2 dans le regroupement) + construction de `BTreeMap`
  + tri, à chaque frame.
- `coût par frame` : O(P log P) comparaisons + O(P × 6) allocations, où P est le
  nombre de plugins OFX installés.
- `hypothèse` : le filtrage et le regroupement ne dépendent que de
  `(ofx_filter, ofx_group, liste des plugins)`. Un cache sur cette clé rendrait
  la frame O(1) hors frappe. Hypothèse vérifiable : compter les appels à
  `plugin_list` sur 60 frames sans changement de filtre.
- `mesure` : avec 50 plugins OFX installés, sélectionner l'onglet OFX, ne rien
  taper, mesurer le frame time moyen sur 60 frames. Comparer avec l'onglet
  « Color ».
- `feedback` : aucun pendant le recalcul.
- `friction cognitive` : le champ « Filter » est censé être instantané.
- `sévérité` : 3
- `fréquence` : 4
- `confiance` : haute
- `correctif proposé` : mettre en cache la liste filtrée et regroupée dans
  `ShelfState`, invalidée par `(ofx_filter, ofx_group, découverte OFX)`.
- `test de non-régression` : test qui dessine 60 frames de l'onglet OFX sans
  changer le filtre et vérifie que `plugin_list` n'est appelé qu'une fois.

### UX-NG-15 — `format!` et allocations par tuile et par frame dans le shelf

- `parcours` : J-SHELF
- `symptôme` : le shelf coûte du temps machine en permanence, même immobile.
- `preuve` : `src/ui/shelf.rs:497` (dans `tile`, donc pour chaque outil visible à
  chaque frame) :

  ```rust
  resp.on_hover_text(format!("{}\n{}", full_name, kind.describe()));
  ```

  `src/ui/shelf.rs:482-488` :

  ```rust
  let short: String = if name.chars().count() > 16 {
      let mut clipped: String = name.chars().take(15).collect();
      clipped.push('…');
      clipped
  } else {
      name.to_string()
  };
  ```

  `src/ui/shelf.rs:82` (pour chaque onglet de catégorie, à chaque frame) :

  ```rust
  .on_hover_text(format!("{} tools  [{}]", cat.name(), cat.hotkey()));
  ```

  `on_hover_text` prend `impl Into<WidgetText>` : le `format!` est évalué
  **inconditionnellement**, pas seulement au survol.
- `travail bloquant` : 1 `format!` (2 `String`) + 1 `String` de libellé par tuile
  et par frame, plus 1 `format!` par onglet. `icon_texture` ajoute 2 recherches
  de hachage par tuile (`shelf.rs:606` et `620`).
- `coût par frame` : O(K) allocations, K = nombre d'outils de la catégorie
  affichée (jusqu'à ~25 pour « Transform » / « Color »).
- `hypothèse` : les tooltips egui sont construits eagerly. Un tooltip paresseux
  (construit seulement si `resp.hovered()`) supprimerait la quasi-totalité du
  coût. Hypothèse vérifiable : compteur d'allocations par frame dans le shelf.
- `mesure` : shelf ouvert sur la catégorie « Transform », sans survol. Compter les
  allocations par frame (compteur global) et mesurer le frame time du pane Tools.
- `feedback` : aucun.
- `friction cognitive` : aucune directement.
- `sévérité` : 2
- `fréquence` : 5
- `confiance` : haute
- `correctif proposé` : construire le texte de survol seulement si
  `resp.hovered()` ; précalculer le libellé tronqué une fois par `NodeKind`.
- `test de non-régression` : test d'allocations sur 60 frames de shelf sans
  survol, avec un seuil.

### UX-NG-16 — Les badges de raccourci du shelf ne sont reliés à aucun handler

- `parcours` : J-SHELF, J-CARD3D
- `symptôme` : l'utilisateur voit `[D]` sur chaque tuile 3D et `[I]`, `[C]`,
  `[F]`, `[K]`, `[L]`, `[T]`, `[O]`, `[X]` sur les autres, mais aucune de ces
  touches ne fait quoi que ce soit.
- `preuve` : `Category::hotkey()` (`src/model/node.rs:631-644`) n'est utilisé
  qu'à deux endroits dans tout le dépôt, tous deux purement décoratifs :
  `src/ui/shelf.rs:82` (tooltip) et `src/ui/shelf.rs:455` (badge dessiné sur la
  tuile) :

  ```rust
  // src/ui/shelf.rs:452-458
  p.text(
      icon.left_top() + Vec2::new(5.0, 3.0),
      egui::Align2::LEFT_TOP,
      cat.hotkey(),
      FontId::proportional(theme::scaled(7.5)),
      Color32::from_rgb(190, 190, 190),
  );
  ```

  Le seul handler de création par clavier est `plain_create_node_kind`
  (`src/app.rs:866-880`), qui ne connaît que `M` (Merge), `V` (Viewer),
  `O` (Roto), `G` (Grade), `T` (Transform). Aucune touche ne crée un node 3D.
- `travail bloquant` : aucun. Finding purement ergonomique.
- `coût par frame` : nul.
- `hypothèse` : les badges ont été dessinés en supposant un handler de
  changement de catégorie qui n'a jamais été écrit, ou qui a été retiré.
  Hypothèse vérifiable : rechercher tous les appels à `hotkey()` — fait, il n'y
  en a que deux, tous deux dans `shelf.rs`.
- `mesure` : non applicable (constat de code). Vérification : appuyer sur `D`
  avec le shelf visible ne change pas `st.category`.
- `feedback` : le badge est un affordance mensonger. L'utilisateur appuie sur la
  touche, rien ne se passe, il en conclut que le logiciel est cassé.
- `friction cognitive` : élevé. Un affordance affiché qui ne fonctionne pas est
  plus coûteux que pas d'affordance du tout. De plus, `T` crée un node
  `Transform` (2D) alors que le badge `[T]` est celui de la catégorie
  `Transform` : la coïncidence est source de confusion.
- `sévérité` : 3
- `fréquence` : 3
- `confiance` : haute (recherche exhaustive de `hotkey()` dans tout `src/`)
- `correctif proposé` : soit implémenter les raccourcis de catégorie, soit
  remplacer le badge par l'initiale de la catégorie (information réelle), soit
  supprimer le badge. Ne pas laisser un affordance non fonctionnel.
- `test de non-régression` : test qui, pour chaque `Category::ALL`, simule la
  touche annoncée et vérifie que `st.category` change — ou, si le badge est
  supprimé, test vérifiant qu'aucun badge de raccourci n'est dessiné.

### UX-NG-17 — Créer un Card 3D ne crée ni Scene 3D, ni Camera 3D, et n'active pas la vue 3D

- `parcours` : J-CARD3D
- `symptôme` : après avoir créé un Card 3D, l'utilisateur ne voit rien en 3D et
  doit encore créer un Scene 3D, un Camera 3D, les câbler, puis basculer le pane
  en mode « 3D » — sans aucune indication que ces étapes sont nécessaires.
- `preuve` : `src/app.rs:3164-3186` (`AddNodeAuto`) :

  ```rust
  let id = self.project.graph.add_node(kind, [0.0, 0.0]);
  self.place_created_node(id, upstream, centre);
  self.project.selected = Some(id);          // 3170 — n'appelle PAS select_node_without_render
  self.finish_added_node(id, kind, source);  // 3171 — no-op pour Card3D (app.rs:1415-1421)
  ```

  `reveal_selected_scene` (`src/app.rs:2951-2979`), qui est le seul code posant
  `pane_modes[0] = ViewMode::Scene`, n'est appelé que depuis
  `select_node_without_render` (`app.rs:2988`), jamais depuis `AddNodeAuto`.
  `finish_added_node` (`app.rs:1415-1421`) ne traite que `NodeKind::Viewer` :

  ```rust
  fn finish_added_node(&mut self, id: NodeId, kind: NodeKind, _source: Option<NodeId>) {
      if kind == NodeKind::Viewer {
          let slot = next_free_viewer_slot(&self.project.graph, Some(id));
          let source = self.viewer_content_source();
          self.configure_viewer_node(id, slot, source);
      }
  }
  ```

  `ensure_3d_base` (`app.rs:929-976`), qui crée le Scene 3D et le Camera 3D, n'est
  appelé que depuis `bootstrap_3d_base` (`app.rs:2928-2946`), lui-même appelé
  uniquement au clic sur « 3D » dans l'en-tête du pane (`app.rs:4572-4574`).
- `travail bloquant` : aucun. Finding de parcours et de feedback.
- `coût par frame` : nul.
- `hypothèse` : `finish_added_node` est le point d'extension prévu pour les
  particularités de création par kind, mais il n'a été rempli que pour `Viewer`.
  Hypothèse vérifiable : lire `finish_added_node` — fait, un seul `if`.
- `mesure` : créer un Card 3D depuis le shelf sur un projet vide. Constater
  qu'aucun Scene 3D n'est créé, que le pane reste en mode « Viewer », et que le
  viewport 3D affiche « No Scene 3D in this project. » (`app.rs:4387`).
- `feedback` : la barre de statut affiche « added Card 3D » (`app.rs:3180`) sans
  mentionner qu'il manque un Scene 3D et un Camera 3D. Le message d'aide du
  viewport 3D (`app.rs:4389-4392`) existe mais n'est visible qu'après avoir
  basculé le pane en mode « 3D ».
- `friction cognitive` : élevé. Le parcours complet d'un « Card 3D » est :
  1. shelf → onglet 3D → Card 3D ; 2. clic sur « 3D » dans le pane (qui crée
  Scene 3D + Camera 3D à `creation_world()`, `app.rs:2929`, donc potentiellement
  superposés au Card) ; 3. câbler le Card sur une entrée `Object` du hub
  (`Scene3D` expose `CAM`, `Object 1`, `Object 2` par défaut, `node.rs:1132`) ;
  4. ajouter un Scanline Render pour voir l'image. Aucune de ces étapes n'est
  guidée.
- `sévérité` : 4
- `fréquence` : 4
- `confiance` : haute
- `correctif proposé` : dans `finish_added_node`, traiter les kinds de
  `Category::ThreeD` : créer le hub via `ensure_3d_base` s'il est absent, y
  connecter le nouveau node sur la première entrée `Object` libre, et poser
  `frame_pending`. Au minimum, enrichir le message de statut (« added Card 3D —
  wire it into a Scene 3D »).
- `test de non-régression` : test qui crée un Card 3D sur un projet vide et
  vérifie qu'un Scene 3D et un Camera 3D existent et que le Card est connecté à
  une entrée `Object`.

### UX-NG-18 — Aucun feedback d'occupation pendant un rebuild

- `parcours` : J-CARD3D, J-PARAM, J-TL, J-PLAY
- `symptôme` : pendant que le logiciel calcule, l'interface est figée et rien
  n'indique qu'un travail est en cours.
- `preuve` : `src/app.rs:5964-5991` — `self.rebuild(ctx, …)` est un appel
  synchrone, sans `ctx.set_cursor_icon`, sans texte de statut transitoire, sans
  `request_repaint` intermédiaire. La barre de statut (`app.rs:3719-3756`) n'a
  qu'un seul champ `self.status`, qui n'est écrit qu'après coup. Le champ
  `self.last_render_ms` (`app.rs:1847`) existe mais n'est affiché nulle part dans
  la barre de statut.
- `travail bloquant` : `rebuild` (UX-NG-2), exécuté deux fois (UX-NG-3).
- `coût par frame` : couvert par UX-NG-2 et UX-NG-3.
- `hypothèse` : il n'existe aucun état « occupé » dans `SlateApp` ; le seul
  indicateur de progression est `self.range` (rendu de plage) et
  `self.tracking` (analyse), tous deux asynchrones. Hypothèse vérifiable :
  rechercher `set_cursor_icon` dans `app.rs` — présent uniquement pour les
  curseurs de redimensionnement (`app.rs:6070`).
- `mesure` : pendant un rebuild de 400 ms, capturer une image de la fenêtre et
  vérifier qu'aucun élément ne change. Mesurer le délai entre le relâchement et
  le premier changement de pixel.
- `feedback` : absent. Aucun curseur, aucun texte, aucune progression.
- `friction cognitive` : l'utilisateur ne peut pas distinguer « calcul en cours »
  de « logiciel bloqué ». C'est la cause principale du sentiment « le logiciel
  ne réagit pas ».
- `sévérité` : 4
- `fréquence` : 4
- `confiance` : haute
- `correctif proposé` : afficher `last_render_ms` en permanence dans la barre de
  statut (la métrique existe déjà) ; poser un curseur d'attente avant
  `rebuild` ; à terme, déporter le rebuild sur un worker et afficher une
  progression.
- `test de non-régression` : test qui vérifie que `last_render_ms` est non nul et
  cohérent après un rebuild, et qu'il est rendu dans la barre de statut.

### UX-NG-19 — Le graph finder dessine tous les nodes sans culling, à chaque frame

- `parcours` : J-ZOOM, J-PAN, J-FINDER
- `symptôme` : le coin inférieur droit du graphe coûte du temps machine en
  permanence, proportionnellement à la taille du projet.
- `preuve` : `src/ui/graphview.rs:460-477` :

  ```rust
  for n in &graph.nodes {
      if hidden.contains(&n.id) { continue; }
      let nr = finder.rect(world_rect(n));
      let (color, min) = if n.kind == NodeKind::Backdrop && !n.collapsed {
          (Color32::from_white_alpha(42), Vec2::new(2.0, 1.0))
      } else if selected == Some(n.id) || selection.contains(&n.id) {
          (gold, Vec2::new(3.0, 2.0))
      } else {
          (Color32::from_rgb(218, 218, 226), Vec2::new(2.0, 1.5))
      };
      let mark = Rect::from_center_size(nr.center(), Vec2::new(nr.width().max(min.x), nr.height().max(min.y)));
      p.rect_filled(mark, 0.0, color);
  }
  ```

  Aucune vérification de visibilité, et `selection.contains(&n.id)` est un scan
  linéaire de la sélection par node.
- `travail bloquant` : un `rect_filled` par node + `world_rect` (qui appelle
  `Node::size()`) + `selection.contains`.
- `coût par frame` : O(n) rectangles + O(n × |selection|) comparaisons, à chaque
  frame où le finder est visible.
- `hypothèse` : le finder est un aperçu de l'ensemble du graphe, donc dessiner
  tous les nodes est intentionnel, mais le coût par frame n'est pas mis en cache
  alors que le contenu ne change que lorsque le graphe change. Hypothèse
  vérifiable : mesurer le frame time avec et sans finder visible.
- `mesure` : graphe de 300 nodes. Masquer le finder (en cadrant tout le graphe)
  et mesurer le frame time ; le rendre visible et mesurer à nouveau.
- `feedback` : aucun.
- `friction cognitive` : aucune directement.
- `sévérité` : 2
- `fréquence` : 4
- `confiance` : haute
- `correctif proposé` : mettre en cache le contenu du finder dans une texture ou
  une `Shape` réutilisable, invalidé par un compteur de révision du graphe.
- `test de non-régression` : test qui dessine 60 frames sans changement et
  vérifie que le nombre de `rect_filled` du finder est constant ou décroissant.

### UX-NG-20 — `grouping::boundary` reconstruit des `HashMap` à chaque frame dès qu'un groupe est fermé

- `parcours` : toute frame dessinant le graphe avec au moins un groupe fermé
- `symptôme` : les projets contenant des groupes fermés sont sensiblement plus
  lents que les autres.
- `preuve` : `src/ui/graphview.rs:1752` :

  ```rust
  let boundary = grouping::boundary(graph, &hidden);
  ```

  et `src/ui/grouping.rs:213-268` :

  ```rust
  pub fn boundary(graph: &Graph, hidden: &HashSet<NodeId>) -> Boundary {
      let closed: Vec<&Node> = graph.nodes.iter()
          .filter(|n| n.is_collapsed_group())
          .collect();
      if closed.is_empty() { return Boundary::default(); }
      …
      let owner = |id: NodeId| -> Option<NodeId> {
          let centre = graph.node(id).map(|n| rect_of(n).center())?;   // O(n)
          closed.iter()
              .filter(|g| g.members.contains(&id) || frame_rect(g).contains(centre))
              .max_by(|a, b| area(frame_rect(a)).partial_cmp(&area(frame_rect(b)))…)
              .map(|g| g.id)
      };
      let mut incoming: HashMap<NodeId, Vec<NodeId>> = HashMap::new();
      let mut outgoing: HashMap<NodeId, Vec<NodeId>> = HashMap::new();
      …
  }
  ```

  Le court-circuit `closed.is_empty()` est correct, mais dès qu'un groupe est
  fermé, la closure `owner` appelle `graph.node(id)` (O(n)) et `frame_rect(g)`
  (qui appelle `frame_size()`, donc 2 scans de params via `f()`, `graph.rs:119-121`)
  pour chaque node caché et chaque groupe.
- `travail bloquant` : construction de 2 `HashMap`, `Vec<&Node>`, et O(H × G × n)
  travail, où H est le nombre de nodes cachés et G le nombre de groupes fermés.
- `coût par frame` : O(n) dans le cas sans groupe ; O(H × G × n) avec des groupes
  fermés.
- `hypothèse` : `Boundary` ne dépend que de la topologie des groupes. Un cache
  invalidé par la même clé que UX-NG-12 le rendrait gratuit. Hypothèse
  vérifiable : compter les appels à `owner` par frame.
- `mesure` : graphe de 200 nodes avec 5 groupes fermés contenant 20 nodes
  chacun. Mesurer le frame time avec les groupes ouverts puis fermés.
- `feedback` : aucun.
- `friction cognitive` : aucune directement.
- `sévérité` : 3
- `fréquence` : 3
- `confiance` : haute pour le code ; moyenne pour l'impact réel
- `correctif proposé` : mutualiser le cache de `hidden_ids` et de `boundary`
  (même clé d'invalidation), et remplacer `owner` par un calcul unique sur la
  liste des groupes.
- `test de non-régression` : test qui dessine 60 frames sans changement avec un
  groupe fermé et vérifie que `boundary` n'est calculé qu'une fois.

### UX-NG-21 — `sync_selection_from_app` alloue un `Vec` et compare à chaque frame

- `parcours` : toute frame dessinant le graphe
- `symptôme` : aucun directement ; coût interne permanent.
- `preuve` : `src/ui/graphview.rs:24-45` :

  ```rust
  fn sync_selection_from_app(st: &mut GraphViewState, selected: Option<NodeId>, selection: &[NodeId]) {
      if st.drag.is_some() || st.marquee.is_some() || st.resize.is_some()
          || st.link.is_some() || st.rev_link.is_some() { return; }
      let authoritative: Vec<NodeId> = if selection.is_empty() {
          selected.into_iter().collect()
      } else {
          selection.to_vec()
      };
      if st.selection != authoritative {
          st.selection = authoritative;
      }
  }
  ```

  appelé inconditionnellement à `src/ui/graphview.rs:1228`, et
  `graph_contents` (`src/app.rs:3916`) fait en plus
  `let selection = self.graph.selection.clone();` avant l'appel.
- `travail bloquant` : 2 allocations de `Vec` + 1 comparaison de vecteurs par
  frame.
- `coût par frame` : O(|selection|), 2 allocations. Négligeable en absolu, mais
  présent à chaque frame.
- `hypothèse` : la comparaison est faite sur un vecteur fraîchement alloué au
  lieu de comparer en place. Hypothèse vérifiable : compteur d'allocations.
- `mesure` : compteur d'allocations global sur 60 frames de graphe au repos.
- `feedback` : aucun.
- `friction cognitive` : aucune.
- `sévérité` : 1
- `fréquence` : 5
- `confiance` : haute
- `correctif proposé` : comparer `st.selection` à `selection` directement, et ne
  cloner que si elles diffèrent ; passer `&self.graph.selection` à
  `graphview::show` au lieu d'un clone.
- `test de non-régression` : test d'allocations avec un seuil, sur 60 frames au
  repos.

### UX-NG-22 — Aucun raccourci clavier ne crée un node 3D

- `parcours` : J-CARD3D, J-SHELF
- `symptôme` : l'utilisateur habitué aux raccourcis de création (`M`, `V`, `O`,
  `G`, `T`) constate qu'il n'existe aucun équivalent pour les nodes 3D, et doit
  passer par le shelf ou le menu contextuel.
- `preuve` : `src/app.rs:866-880` :

  ```rust
  fn plain_create_node_kind(i: &egui::InputState) -> Option<NodeKind> {
      if i.modifiers.command || i.modifiers.ctrl || i.modifiers.alt || i.modifiers.shift {
          return None;
      }
      [
          (egui::Key::M, NodeKind::Merge),
          (egui::Key::V, NodeKind::Viewer),
          (egui::Key::O, NodeKind::Roto),
          (egui::Key::G, NodeKind::Grade),
          (egui::Key::T, NodeKind::Transform),
      ]
      .into_iter()
      .find(|(key, _)| i.key_pressed(*key))
      .map(|(_, kind)| kind)
  }
  ```

  De plus, `shortcuts` s'exécute **seulement** si aucun widget n'a le focus
  (`src/app.rs:1932-1934`) :

  ```rust
  fn shortcuts(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
      if ctx.memory(|m| m.focused().is_some()) {
          return;
      }
  ```

  Un clic sur une tuile du shelf ne prend pas le focus (`Sense::click()`,
  `shelf.rs:426`), mais le champ « Filter » de l'onglet OFX
  (`shelf.rs:131-135`) et le champ de recherche du menu « Add Tool »
  (`graphview.rs:2487-2492`) le font : tous les raccourcis sont alors morts.
- `travail bloquant` : aucun.
- `coût par frame` : nul.
- `hypothèse` : la liste de `plain_create_node_kind` est une liste fermée,
  écrite pour les nodes 2D les plus courants. Hypothèse vérifiable : lire la
  liste — fait, 5 entrées, aucune de `Category::ThreeD`.
- `mesure` : non applicable (constat de code). Vérification : appuyer sur une
  lettre non listée avec le graphe visible ne crée aucun node.
- `feedback` : absent. Rien n'indique que les nodes 3D n'ont pas de raccourci.
- `friction cognitive` : moyen. Le parcours « créer un Card 3D » demande 2 clics
  (onglet 3D puis tuile), ou 1 clic droit + recherche, là où un node 2D courant
  demande 1 frappe.
- `sévérité` : 2
- `fréquence` : 3
- `confiance` : haute
- `correctif proposé` : ajouter des raccourcis pour les nodes 3D les plus
  courants (Scene 3D, Camera 3D, Card 3D), ou documenter l'absence de raccourci
  3D dans l'infobulle de l'onglet.
- `test de non-régression` : test qui vérifie que chaque `NodeKind` listé dans
  `plain_create_node_kind` est bien créé par sa touche, et qu'une touche non
  listée ne crée rien.

---

## 3. Top 5 de la zone

Classement par `sévérité × fréquence`, pondéré par la confiance, avec remontée
d'office des findings de catégorie « blocage du thread UI » (cadre § 5).

| # | ID | Problème | Sév. | Fréq. | Score |
|---|---|---|---|---|---|
| 1 | **UX-NG-1** | Le node créé n'apparaît qu'après un rebuild complet du viewer et de toutes les vignettes — c'est la cause directe du sentiment « le logiciel ne réagit pas » sur le parcours Card 3D | 5 | 4 | 20 |
| 2 | **UX-NG-2** | `rebuild()` fait `thumbs.clear()` puis re-rend et re-uploade **chaque** node source, à chaque reconstruction, même quand l'image n'a pas changé | 5 | 4 | 20 |
| 3 | **UX-NG-7** | Le viewport 3D clone tout le graphe (`script::eval_graph_if` → `graph.clone()`) et recompile la scène à **chaque frame**, sans aucun cache | 5 | 4 | 20 |
| 4 | **UX-NG-9** | `input_labels()` renvoie un `Vec<String>` propriétaire, appelé 2 à 3 fois par port et par frame → ~1 200 `Vec` + ~2 400 `String` par frame sur 200 nodes | 4 | 5 | 20 |
| 5 | **UX-NG-8** | La boucle de dessin des connexions appelle `graph.node(*from)` (scan linéaire) pour chaque lien → O(E × n) par frame | 4 | 5 | 20 |

**Sur le parcours Card 3D specifically**, la combinaison la plus coûteuse est
UX-NG-1 + UX-NG-2 + UX-NG-3 : un clic sur la tuile déclenche, à la frame suivante,
un rebuild demi-résolution qui re-rend le Viewer **et** toutes les vignettes, puis
200 ms plus tard un second rebuild pleine résolution qui refait exactement la
même chose. Le node n'est visible qu'après le premier. UX-NG-4 (décodage des 12
icônes 3D au premier affichage de l'onglet) ajoute un à-coup initial, et UX-NG-7
prend le relais dès que l'utilisateur bascule le pane en mode « 3D ».

### Findings explicitement hors périmètre ou déjà corrigés

Non re-signalés, conformément à la consigne :

- synchronisation de la sélection, nettoyage des gestes orphelins,
  `press_origin`, position finale au relâchement — vérifiés présents et corrects
  dans `graphview.rs:24-69` et `graphview.rs:1440-1586` ;
- crash au zoom arrière (`f32::clamp` avec bornes inversées) — `clamp_header_height`
  (`graphview.rs:591-593`) délègue à `crate::util::clamp_f32` ;
- « layout-only edits stay off the render path » — `is_interacting`
  (`graphview.rs:308-315`) et `rebuild_request` (`app.rs:1101-1117`) sont en
  place. UX-NG-1 et UX-NG-3 décrivent la limite de cette optimisation : elle
  couvre les gestes **continus**, pas les gestes **ponctuels**.

---

## 4. Récapitulatif par sévérité

| Sévérité | Nombre | IDs |
|---|---|---|
| 5 | 3 | UX-NG-1, UX-NG-2, UX-NG-7 |
| 4 | 9 | UX-NG-3, UX-NG-4, UX-NG-5, UX-NG-6, UX-NG-8, UX-NG-9, UX-NG-13, UX-NG-17, UX-NG-18 |
| 3 | 6 | UX-NG-10, UX-NG-11, UX-NG-12, UX-NG-14, UX-NG-16, UX-NG-20 |
| 2 | 3 | UX-NG-15, UX-NG-19, UX-NG-22 |
| 1 | 1 | UX-NG-21 |
| **Total** | **22** | |

### Mesures à instrumenter

Aucun chiffre de performance n'est avancé dans ce rapport. Les points suivants
nécessitent une instrumentation avant toute décision de correctif :

1. `last_render_ms` (`app.rs:1847`) existe déjà — relever sa valeur à la frame
   suivant un ajout de node, sur un projet de référence.
2. Nombre d'appels à `render_guarded` et à `ctx.load_texture` par rebuild
   (UX-NG-2).
3. Nombre d'appels à `custools::scan` par frame avec le menu « Add Tool » ouvert
   (UX-NG-13).
4. Nombre d'appels à `compile_with_aspect` et à `script::eval_graph_if` par frame
   avec le pane 3D affiché (UX-NG-7).
5. Compteur d'allocations global par frame sur le pane graphe (UX-NG-9,
   UX-NG-15, UX-NG-21).
6. Temps de `SlateApp::snapshot` et de `edit_signature` sur un projet de
   200 nodes (UX-NG-6).
7. Frame time de la première frame après un changement d'onglet du shelf
   (UX-NG-4).

### Fichiers lus pour cet audit

`src/ui/graphview.rs` (intégral), `src/ui/shelf.rs` (intégral),
`src/ui/mod.rs` (intégral), `src/app.rs` (sections 730-976, 1085-1200, 1415-1560,
1645-1960, 2050-2100, 2330-2440, 2900-3260, 3719-3930, 4180-4600, 5210-5420,
5810-6240, 7120-7240), `src/ui/grouping.rs` (213-268), `src/ui/viewport3d.rs`
(626-690), `src/model/graph.rs` (80-500), `src/model/node.rs` (600-665, 884-1330,
1501-1530, 2860-2960), `src/model/custools.rs` (468-494), `src/ofx/host.rs`
(265-355), `src/script.rs` (1756-1793), `Cargo.toml`, et egui 0.29.1
(`src/input_state/mod.rs:840-1086`, `src/context.rs:2034-2052`) pour la sémantique
de `press_origin` et `load_texture`.
