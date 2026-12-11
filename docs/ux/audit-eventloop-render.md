# Audit UX — Boucle d'événements et rendu (zone #752)

Date : 2026-12-06
Statut : **audit lecture seule**. Aucune modification de code produit.
Périmètre : `src/app.rs`, `src/engine/mod.rs`, `src/ui/viewer.rs`, `src/ui/viewport3d.rs`,
`src/engine/scene/`, `src/model/project.rs`, `src/crash.rs`, `src/script.rs`,
`src/gpu/mod.rs`, `src/engine/sequence.rs`, `src/engine/tracking.rs`.
Livrable : `docs/ux/audit-eventloop-render.md`.

Les changements déjà livrés sont traités comme comportement existant et **évalués**,
pas re-signalés comme neufs : `rebuild_request()` + `RebuildRequest`, `FULL_REBUILD_DELAY`,
`continuous_interaction`, édition de mise en page hors chemin de rendu, autosave découplé
du rendu, historique borné avec coalescence de geste, `clamp_f32`/`clamp_i32`,
rebuilds différés, previews proxy, thread de rendu de range.

---

## 1. Carte de la boucle `update()`

`eframe::App::update()` est `src/app.rs:5911`. Il n'y a **aucun** `catch_unwind` autour :
une panic hors `render_guarded` tue le processus.

### 1.1 Séquence d'une frame

| # | Section | `file:line` | Quand s'exécute | Nature du coût |
|---|---|---|---|---|
| 0 | Réinstallation du thème | `app.rs:5915-5917` | conditionnel (comparaison `panel_fill`) | O(1) |
| 1 | `interactive` + `begin_frame(self.snapshot())` | `app.rs:5921-5933` | **tout événement d'entrée sauf `PointerMoved`** | **O(projet)** — clone profond + 2 sérialisations JSON (voir UX-LOOP-1) |
| 2 | Annulation des pickers (Esc) | `app.rs:5934-5941` | conditionnel | O(1) |
| 3 | `display_params()` / `colour.clone()` + `refresh_texture` | `app.rs:5942-5953` | changement d'exposition/gamma/canal/couleur | O(pixels) — `to_rgba8_display` + `TextureHandle::set` |
| 4 | `continuous_interaction` | `app.rs:5962-5963` | à chaque frame | O(1) |
| 5 | **Ordonnanceur de rebuild** | `app.rs:5964-5991` | à chaque frame | O(1) hors rebuild ; **O(nœuds × pixels) si rebuild** |
| 6 | `shortcuts()` | `app.rs:5994` → `app.rs:1931` | à chaque frame (sauf si un widget a le focus) | O(1) + quelques `format!` |
| 7 | Panneaux (menu, statut, timeline, splitters, node panel, main area / workspace) | `app.rs:5995-6015` | à chaque frame | O(nœuds) de layout egui + travail par pane |
| 8 | `params::show_expression_editor` | `app.rs:6017-6021` | à chaque frame (fenêtre fermée = no-op) | O(1) |
| 9 | `about_window` / `preferences_window` | `app.rs:6022-6023` | à chaque frame (fermées = no-op) | O(1) |
| 10 | **`apply(actions)`** | `app.rs:6024` → `app.rs:2999` | à chaque frame, mais ne fait du travail que s'il y a des actions | O(actions) ; certaines actions sont bloquantes (UX-LOOP-12/13/20) |
| 11 | **`autosave()`** | `app.rs:6025` → `app.rs:5824` | à chaque frame (gate temporel + `busy`) | **O(projet) + I/O disque** quand il se déclenche (UX-LOOP-8) |
| 12 | `sequence_window` | `app.rs:6026` → `app.rs:5630` | si `sequence_prompt` est `Some` | O(1) |
| 13 | `poll_track()` | `app.rs:6027` → `app.rs:5241` | si `tracking.is_some()` | O(événements en file) + invalidation (UX-LOOP-11) |
| 14 | `poll_range()` | `app.rs:6028` → `app.rs:5352` | si `range.is_some()` | O(événements) + `join()` (UX-LOOP-21) |
| 15 | `playback()` | `app.rs:6029` → `app.rs:5219` | si `timeline.playing` | O(1) + `request_repaint()` |
| 16 | **`finish_history()`** | `app.rs:6030` → `app.rs:1902` | à chaque frame où `frame`/`open` est `Some` | **O(projet)** — `edit_signature` + `signature()` (UX-LOOP-1) |
| 17 | Politique de repaint | `app.rs:6032-6040` | à chaque frame | O(1) |

### 1.2 Ce qui tourne inconditionnellement à chaque frame

1. **`scene_viewport()`** — `app.rs:4383`, appelé par `viewer_pane` (`app.rs:4583`) pour
   **chaque** pane en mode `Scene`. Contenu, sans aucun gate de saleté :
   - `script::eval_graph_if(...)` — `app.rs:4413-4418` → `script.rs:1762` fait
     `graph.clone()`, soit un **clone profond de tout le graphe** ;
   - `engine::scene::compile_with_aspect(...)` — `app.rs:4419-4424` ;
   - résolution des textures de cartes / projecteur / modèles — `app.rs:4434-4477`,
     avec `self.renderer.render(...)` **non gardé** (`app.rs:4441`, `4456`, `4466`) ;
   - `self.display_encode()` — `app.rs:4479` (clone de `ColourSettings`).
   Multiplié par le nombre de panes 3D (1, 2 ou 4) via `app.rs:4556-4563`.
2. **`viewer_image_panel()`** — `app.rs:4588`, par pane en mode `Image` :
   - `viewer_full_size()` — `app.rs:4635` → `app.rs:1618` : BFS amont avec `HashSet` neuf ;
   - `edit_space_map()` — `app.rs:4639` → `app.rs:300-394` : table d'adjacence du graphe
     entier + BFS + `eval_node_values` par `Transform` du chemin ;
   - `script::eval_node()` / `eval_node_values()` — `app.rs:4672`, `4697`, `4720` ;
   - `viewer::show(...)` — `app.rs:4743`.
3. **`status_bar()`** — `app.rs:3719` : 3 `format!` par frame.
4. **`menu()`** — `app.rs:3386` : les closures `menu_button` sont paresseuses, donc pas de
   coût caché.
5. **`shelf`** — `src/ui/shelf.rs:200-207` appelle `ofx::plugin_list()` **à chaque frame**
   quand l'onglet OFX est affiché (verrou global + N clones de `String` +
   N `to_ascii_lowercase`).

### 1.3 Ce qui ne tourne que sur entrée

- `begin_frame(self.snapshot())` — `app.rs:5931-5933` : **tout événement sauf
  `PointerMoved`**. C'est le point le plus coûteux de la frame (voir UX-LOOP-1).
- `shortcuts()` ne produit des actions que sur `key_pressed` (`app.rs:1931`).
- `apply()` ne travaille que sur les actions produites dans la frame.

### 1.4 Ce qui ne tourne que si « dirty »

- `rebuild()` — `app.rs:1713`, uniquement via `RebuildRequest::Preview` / `Full`
  (`app.rs:5979-5989`).
- `refresh_texture()` — `app.rs:1650`, sur changement de `display_params`/`colour`
  (`app.rs:5944`) ou en fin de `rebuild()` (`app.rs:1813`).
- `crash::trace()` — `app.rs:1726`, **une fois par rebuild**.

### 1.5 Politique de repaint

**Réponse : à la demande au repos, continu dès que la souris bouge.**

- Aucun `request_repaint()` inconditionnel. Au repos (pas de mouvement de souris, pas de
  bouton, pas de job), egui ne redessine pas.
- `app.rs:6032-6040` force un repaint **à chaque frame** tant que l'une de ces conditions
  est vraie : `dirty`, `deferred_rebuild`, `continuous_interaction`, `full_pending`,
  `range.is_some()`, `tracking.is_some()`.
  - `continuous_interaction` inclut `graph.is_interacting()` (`graphview.rs:308-315`), qui
    est vrai tant qu'un **éditeur de renommage** est ouvert (`graphview.rs:2252`) — donc
    boucle à pleine vitesse sans mouvement de souris (UX-LOOP-10).
- `playback()` — `app.rs:5236`, `poll_track` — `app.rs:5294`/`5346`, `poll_range` —
  `app.rs:5382`/`5410` : repaint continu.
- `autosave()` — `app.rs:5849-5852` : `request_repaint_after(intervalle − écoulé, min 100 ms)`.
  Correct : un réveil par intervalle d'autosave, pas un busy-loop.
- **Windows / eframe** : `eframe-0.29.1/src/native/glow_integration.rs:426-439` traite
  `winit::event::DeviceEvent::MouseMotion`, appelle `egui_winit.on_mouse_motion(delta)` et
  **retourne `EventResult::RepaintNext`**. `egui-winit-0.29.1/src/lib.rs:523-528` pousse
  `egui::Event::MouseMoved`. `winit-0.30.13/src/platform_impl/windows/raw_input.rs:133-164`
  enregistre la souris en raw input (`DeviceEvents::WhenFocused` par défaut). Conséquence :
  **tout mouvement de souris au-dessus de la fenêtre force un repaint**, bouton relâché ou non.

### 1.6 Chemin de frame long unique

Oui. `rebuild()` est appelé **avant** le dessin (`app.rs:5964-5991` précède `app.rs:5993`).
Pendant un rebuild :

- le thread UI est bloqué, donc **aucune entrée n'est traitée** ;
- le résultat n'apparaît qu'à la fin de la frame ;
- il n'existe aucun mécanisme d'annulation, de budget de temps, ni de découpage.

Le chemin le plus long est : `rebuild()` → `renderer.clear()` → rendu CPU complet →
marche GPU → `refresh_texture` → boucle de vignettes → `crash::trace` (écriture disque).

---

## 2. Chaîne d'invalidation

### 2.1 Action → pixel

```
Action produite par un panneau (menu, inspector, graphview, viewer…)
  └─ app.rs:6024  self.apply(actions, ctx)
       └─ app.rs:2999  for a in actions { … }
            └─ la plupart des bras : self.dirty = true
               (ex. app.rs:3031, 3043, 3052, 3066, 3076, 3095, 3115, 3132, 3143, 3151,
                    3182, 3212, 3231, 3267, 3360)
  └─ frame suivante : app.rs:5962-5963
       pointer_down   = ctx.input(|i| i.pointer.primary_down())
       continuous_interaction = self.graph.is_interacting() || pointer_down
  └─ app.rs:5964-5970  rebuild_request(dirty, deferred_rebuild, full_pending,
                                        continuous_interaction, last_change.elapsed())
       └─ app.rs:1101-1117
            interacting      → Deferred si (dirty || deferred), sinon None
            !interacting
              && (dirty||deferred) → Preview
            !interacting
              && full_pending
              && elapsed ≥ 200 ms → Full          (FULL_REBUILD_DELAY, app.rs:1089)
            sinon                → None
  └─ app.rs:5971-5991
       Deferred → deferred_rebuild = true ; dirty = false   (rien n'est rendu)
       Preview  → rebuild(ctx, self.proxy)  ; full_pending = proxy < 1.0
       Full     → rebuild(ctx, 1.0)         ; full_pending = false
  └─ app.rs:1713  rebuild()
       ├─ app.rs:1717  self.renderer.clear()            ← vide TOUT le cache de nœuds
       ├─ app.rs:1726  crash::trace(...)                ← écriture + flush disque
       ├─ app.rs:1724  fmt = scaled_format(format, scale)
       ├─ app.rs:1741-1770  render_guarded(renderer, graph, view, frame, fmt)
       │     └─ engine/mod.rs:1893 render()
       │          ├─ 1900-1904  hit de cache (id, frame, w, h) → touch_cache
       │          ├─ 1909       script::eval_node_with_errors (clone du nœud)
       │          ├─ 1916       self.eval(...)  — récursion sur tout l'amont
       │          └─ 1928-1931  cache.insert + trim_cache()
       ├─ app.rs:1791-1803  gpu.render(...)  si gpu_preview_enabled && !ocio_display
       │     └─ gpu/mod.rs:337 → eval() → cpu_frame() (gpu/mod.rs:596) en repli
       ├─ app.rs:1812-1814  refresh_texture() si gpu_frame.is_none() || tracker
       │     └─ app.rs:1655-1662  to_rgba8_display + ColorImage + TextureHandle::set
       ├─ app.rs:1816-1843  boucle de vignettes
       │     ├─ 1825  render_guarded(..., n.id, frame, &fmt)   ← au format PROJET
       │     ├─ 1834  img.resized(150, 92)
       │     ├─ 1835  small.to_rgba8(0.0, 1.0, 0)
       │     └─ 1837  ctx.load_texture(format!("thumb{}", n.id), …) ← nouvelle TextureId
       └─ app.rs:1847  last_render_ms
  └─ app.rs:5993+  dessin egui → texture à l'écran
```

### 2.2 Verdict : où la latence est introduite

| Frontière | `file:line` | Latence introduite |
|---|---|---|
| `dirty = true` → frame suivante | `app.rs:6024` → `app.rs:5964` | 1 frame de retard structurel (l'action est appliquée en fin de frame, l'ordonnanceur est passé avant). |
| **Pendant un geste** | `app.rs:1108-1109` | **Tout rendu est supprimé.** L'utilisateur ne voit rien jusqu'au relâchement. Correct pour la fluidité, mais le Viewer est figé pendant tout le geste. |
| **Au relâchement** | `app.rs:5979-5985` | **Un rebuild complet en proxy** : `clear()` + ré-évaluation de tout le graphe + upload + N vignettes + écriture disque. C'est le pic de latence perçu. |
| **+200 ms** | `app.rs:1112` → `app.rs:5986-5989` | **Un second rebuild complet en pleine résolution.** Coût ≈ 4× le premier pour un proxy 1/2. Souvent invisible pour l'utilisateur, mais il bloque l'UI. |
| `Full` annulé par une nouvelle interaction | `app.rs:1108-1109` | `full_pending` reste vrai ; si l'édition suivante arrive avant 200 ms, le `Full` est repoussé indéfiniment → **l'utilisateur ne voit que du proxy pendant toute une session d'édition** (UX-LOOP-9). |
| Rendu CPU **puis** marche GPU | `app.rs:1741-1770` puis `app.rs:1791-1803` | Le GPU n'économise que l'upload texture ; le rendu CPU est toujours fait (UX-LOOP-3). |
| Vignettes | `app.rs:1818-1843` | Rendu au format projet, pas à 150×92 (UX-LOOP-4). |
| `crash::trace` | `app.rs:1726` | `writeln!` + `flush()` sur `%APPDATA%/Noda/crashes/session.log` à chaque rebuild (UX-LOOP-7). |

### 2.3 Sur-invalidation / sous-invalidation

- **Sur-invalidation** : `renderer.clear()` (`app.rs:1717`) invalide **tout** le graphe pour
  n'importe quelle édition, y compris un slider d'un nœud aval. Il n'existe aucune
  invalidation par nœud. Le cache de fichiers (`Renderer::files`) survit, mais pas le cache
  de résultats.
- **Sur-invalidation** : `poll_track` fait `renderer.clear()` + `dirty = true` pour
  **chaque** frame analysée (`app.rs:5284-5285`).
- **Sur-invalidation** : `refresh_texture` est refait en fin de `rebuild()` même si
  l'encodeur d'affichage n'a pas changé.
- **Sous-invalidation** : `self.proxy` changé dans le menu met bien `dirty = true`
  (`app.rs:3598`) — correct.
- **Sous-invalidation** : pendant un geste (`RebuildRequest::Deferred`), le Viewer et les
  vignettes restent sur l'image d'avant le geste. Aucune indication visuelle ne dit que
  l'image est « en retard » (UX-LOOP-25).
- **Sous-invalidation** : un éditeur de renommage ouvert force `interacting = true`, donc
  **aucune** invalidation n'atteint le rendu (UX-LOOP-10).

### 2.4 Proxy / preview pendant les gestes continus

- **Utilisés, mais seulement après le geste.** `RebuildRequest::Deferred` (`app.rs:1108-1109`)
  supprime tout rendu pendant le geste ; le proxy n'est rendu qu'à la frame de relâchement
  (`app.rs:5979-5985`). Il n'y a donc **pas** de preview proxy pendant le drag lui-même.
- **Transition proxy → full** : elle se produit 200 ms après le dernier changement
  (`app.rs:1089`, `app.rs:1112`). Elle est **visible** uniquement par le texte
  `proxy 50%` → `full` de la barre de statut (`app.rs:3732-3741`) et par un changement de
  netteté de l'image. Le Viewer ne se redimensionne pas (`viewer.rs:1020-1024` utilise
  `full_size`), donc pas de saut de layout — c'est le bon choix. En revanche, aucun
  indicateur n'annonce le passage : l'image « se précise » sans explication (UX-LOOP-25).
- Le `full_pending` est armé dès qu'un rebuild proxy a lieu (`app.rs:5974`, `5982`), donc
  le coût full est **systématique** pour tout proxy < 1.0.

### 2.5 Le rebuild est-il sur le thread UI ? Y a-t-il un worker ?

- **Le rebuild viewer/vignettes est intégralement sur le thread UI.** Aucun worker.
- Le seul travail déporté est :
  - le **rendu de range** — `app.rs:5482` `thread::spawn`, résultat par
    `mpsc` + `poll_range` (`app.rs:5352`), `join()` sur le thread UI en `app.rs:5396-5399` ;
  - l'**analyse tracker** — `app.rs:2626` `thread::spawn`, résultat par
    `mpsc` + `poll_track` (`app.rs:5241`), `join()` en `app.rs:5314-5318` ;
  - l'**indexation des polices** — `app.rs:1299` `fonts::prefetch_catalog()`.
- **Le chargement de fichiers n'est pas déporté** : `engine/mod.rs:2408`
  `load_image_scaled(&path, …)` est synchrone, appelé depuis `eval()`, appelé depuis
  `rebuild()`, sur le thread UI.
- **La détection de séquence n'est pas déportée** : `app.rs:5582` `Sequence::detect`.
- **Le marshalling retour est bon marché** : `RenderEvent::Frame` ne transporte qu'un
  `String` de chemin (`app.rs:5531-5540`) ; `TrackEvent::Finished` déplace le `Graph`
  entier par valeur (`app.rs:2777-2785`) — pas de copie. En revanche
  `TrackEvent::Progress` alloue un `Vec` de points par frame (`app.rs:2659`).
- **Collisions possibles** :
  - `start_range` refuse un second job (`app.rs:5446-5449`) ; `track_node` aussi
    (`app.rs:2579-2582`). Pas de collision directe.
  - **Mais** le worker de range clone le graphe au départ (`app.rs:5471`) et le worker
    tracker aussi (`app.rs:2618`) : **toute modification faite pendant le job est perdue**
    à la fin, car `poll_track` fait `self.project.graph = graph` (`app.rs:5320`).
    `poll_range` n'écrase rien, mais son rendu ne reflète pas les modifications faites
    pendant le job.
  - `Action::NewProject` annule le tracker (`app.rs:3286-3288`) mais **pas** le rendu de range.

---

## 3. Findings

### UX-LOOP-1 — `MouseMoved` n'est pas filtré : clone complet du projet + 2 sérialisations JSON à chaque frame de mouvement de souris

- **parcours** : tous — J-DRAG (survol avant le press), J-ZOOM, J-PARAM, J-CARD3D
- **symptôme** : le logiciel « colle » dès que la souris bouge, avant même qu'un bouton
  soit enfoncé ; plus le projet est gros, plus le curseur traîne.
- **preuve** :
  - `src/app.rs:5921-5933`
    ```rust
    let interactive = ctx.input(|i| {
        i.pointer.primary_down()
            || i
                .events
                .iter()
                .any(|e| !matches!(e, egui::Event::PointerMoved(_)))
    });
    if interactive && self.history.open.is_none() {
        self.history.begin_frame(self.snapshot());
    }
    ```
  - `src/app.rs:1854-1860` — `snapshot()` fait `self.project.clone()`
  - `src/app.rs:1927-1928` — `finish_history` appelle `edit_signature(...)` puis
    `commit(...)`, qui appelle `baseline.signature()` (`src/app.rs:1246-1248`)
  - `src/app.rs:1134-1159` — `edit_signature` fait `serde_json::to_string` de tout le graphe
  - `egui-0.29.1/src/data/input.rs:432` et `:438` — `PointerMoved` **et** `MouseMoved` sont
    deux variantes distinctes
  - `egui-winit-0.29.1/src/lib.rs:523-528` — `on_mouse_motion` pousse `egui::Event::MouseMoved`
  - `eframe-0.29.1/src/native/glow_integration.rs:426-439` — `DeviceEvent::MouseMotion` →
    `on_mouse_motion` + `EventResult::RepaintNext`
  - `winit-0.30.13/src/platform_impl/windows/raw_input.rs:133-164` — raw input souris
    enregistré (`DeviceEvents::WhenFocused` par défaut)
- **travail bloquant** : `Project::clone()` (clone profond : `Vec<Node>`, chaque `Vec<Param>`,
  chaque `String` de `key`/`label`/`group`, chaque `Vec<String>` d'`options`, chaque
  `Vec<Keyframe>`) **+** deux `serde_json::to_string` du graphe entier.
- **coût par frame** : O(projet) — 1 clone profond + 2 sérialisations JSON complètes, à
  **chaque frame où la souris bouge**, bouton relâché.
- **hypothèse** : le filtre d'`interactive` ne couvre que `PointerMoved` ; sur Windows eframe
  émet aussi `MouseMoved` (mouvement brut) pour chaque motion, donc `interactive` est vrai
  en permanence dès que le pointeur bouge. Le commentaire `app.rs:5928-5930` montre que
  l'intention était explicitement d'éviter ce coût — le filtre est incomplet.
- **mesure** : ouvrir un projet de référence (≥ 150 nœuds, ≥ 20 clés d'animation), fenêtre
  au premier plan, bouger la souris en continu **sans** cliquer au-dessus du Node Graph.
  Instrumenter `SlateApp::snapshot()` et `edit_signature()` avec un compteur + `Instant`.
  Attendu : `snapshot()` appelé ~1 fois par frame de mouvement, `edit_signature()` ~2 fois.
  Métrique cible : frame time ≤ 4 ms sur ce projet ; `mesure : à instrumenter` pour la valeur
  absolue.
- **feedback** : aucun. Rien ne change à l'écran, mais la frame est allongée.
- **friction cognitive** : l'utilisateur attribue la lenteur au rendu ou au graphe, alors que
  c'est l'historique d'annulation. Le comportement est imprévisible : plus le projet est
  détaillé, plus le curseur ralentit, sans lien visible avec l'image.
- **sévérité** : 5
- **fréquence** : 5
- **confiance** : haute
- **correctif proposé** : filtrer explicitement `Event::MouseMoved` (et `Event::WindowFocused`,
  `Event::Touch`) en plus de `PointerMoved` ; ou, plus robuste, ne prendre un snapshot que
  lorsqu'une `Action` mutante a réellement été produite dans la frame, ou lorsqu'un
  `PointerButton`/`Key`/`MouseWheel` est présent. Ne jamais payer un clone pour un simple
  survol.
- **test de non-régression** : test unitaire sur une fonction extraite
  `fn is_mutating_frame(events: &[egui::Event], primary_down: bool) -> bool` asserting
  `false` pour `vec![Event::PointerMoved(..), Event::MouseMoved(..)]` et `true` pour
  `Event::PointerButton{..}` / `Event::Key{..}` / `Event::MouseWheel{..}`. Compléter par un
  test d'intégration qui compte les appels à `Project::clone` sur une frame de survol.

---

### UX-LOOP-2 — `rebuild()` vide le cache de rendu et ré-évalue tout le graphe, deux fois par édition

- **parcours** : J-PARAM (slider → release), J-CARD3D (ajout d'un node), J-DRAG (release),
  J-KEY, J-CURVE, J-TL
- **symptôme** : après chaque modification, l'image met un temps visible à se mettre à jour,
  et le curseur « saute » au relâchement.
- **preuve** :
  - `src/app.rs:1713-1717`
    ```rust
    fn rebuild(&mut self, ctx: &egui::Context, scale: f32) {
        let t0 = Instant::now();
        // GpuPreview textures are transient: they belong to this rebuild only.
        self.gpu_frame = None;
        self.renderer.clear();
    ```
  - `src/engine/mod.rs:1416-1422` — `clear()` vide `cache`, `cache_order`, `cache_bytes`
  - `src/app.rs:5979-5989` — `Preview` (proxy) puis `Full` (1.0)
  - `src/app.rs:1089` — `const FULL_REBUILD_DELAY: Duration = Duration::from_millis(200);`
  - `src/app.rs:1112` — `else if full_pending && elapsed >= FULL_REBUILD_DELAY { Full }`
- **travail bloquant** : `renderer.clear()` puis ré-évaluation récursive de **tout** l'amont
  du Viewer (`engine/mod.rs:1916` `self.eval(...)`), puis une seconde fois en pleine
  résolution 200 ms plus tard. Le cache de fichiers (`Renderer::files`) survit, mais pas le
  cache de résultats.
- **coût par frame** : O(nœuds × pixels) **× 2** par édition, sur le thread UI. Pour un proxy
  1/2, le `Full` coûte ≈ 4× le `Preview`.
- **hypothèse** : `clear()` est un raccourci d'invalidation : il est correct mais dégénéré.
  Il n'existe aucune invalidation par nœud, donc un slider sur un nœud aval invalide tout
  l'amont. Le double passage proxy/full est un choix de design assumé, mais son coût n'est
  pas amorti.
- **mesure** : projet de référence avec une chaîne de 8 nœuds 1080p (FileIn → Blur → Blur →
  ColorCorrect → Transform → Merge → Viewer). Modifier un paramètre du dernier Blur, mesurer
  `last_render_ms` (`app.rs:1847`) sur la frame de release et 250 ms après. Attendu :
  `last_render_ms` du `Full` ≈ 4× celui du `Preview`. Comparer ensuite avec la même mesure
  après avoir retiré `clear()` (mesure : à instrumenter).
- **feedback** : le Viewer passe du proxy au full 200 ms après ; la barre de statut affiche
  `proxy 50%` puis `full` (`app.rs:3732-3741`). Aucun indicateur « rendu en cours ».
- **friction cognitive** : l'utilisateur ne sait pas si l'image est « en train de se
  calculer » ou « déjà finie ». Le délai de 200 ms est arbitraire et invisible.
- **sévérité** : 5
- **fréquence** : 4
- **confiance** : haute
- **correctif proposé** : remplacer `clear()` par une invalidation ciblée (par `NodeId` et
  par aval) ; ne déclencher le `Full` que si l'image affichée est réellement un proxy **et**
  que le coût estimé est acceptable ; envisager un budget de temps par frame avec un rendu
  incrémental.
- **test de non-régression** : test sur `Renderer` asserting qu'après un `render()` réussi,
  un second `render()` du même `(id, frame, fmt)` ne rappelle pas `eval()` (compteur
  d'évaluations) ; et test sur `rebuild_request` asserting qu'une édition unique avec
  `proxy < 1.0` produit exactement `Preview` puis `Full` après `FULL_REBUILD_DELAY`, et
  `Preview` seul si `proxy == 1.0`.

---

### UX-LOOP-3 — `rebuild()` fait le rendu CPU complet **et** la marche GPU : le GPU n'économise que l'upload

- **parcours** : J-PARAM, J-CARD3D, J-DRAG (release), J-PLAY
- **symptôme** : l'activation du GPU Preview ne rend pas l'application sensiblement plus
  rapide ; le pic de latence au relâchement reste présent.
- **preuve** :
  - `src/app.rs:1741-1770` — le rendu CPU via `render_guarded` est **inconditionnel**
    ```rust
    self.image = if let Some((a, b, wipe)) = compare {
        let mut render = |id: NodeId| -> Option<Arc<Image>> { … };
        …
    } else {
        match view.map(|id| {
            render_guarded(&mut self.renderer, &self.project.graph, id, frame, &fmt)
        }) { … }
    };
    ```
  - `src/app.rs:1791-1803` — puis la marche GPU, **après** le rendu CPU
    ```rust
    let ocio_display = self.ocio_display_active();
    if self.gpu_preview_enabled && !ocio_display {
        if let (Some(gpu), Some(id)) = (self.gpu.as_mut(), view) {
            self.gpu_frame = gpu.render(&mut self.renderer, &self.project.graph, id, frame, &fmt);
        }
    } else { self.gpu_frame = None; }
    ```
  - `src/app.rs:1781-1783` — le commentaire annonce « on saute le `to_rgba8` + upload »
  - `src/gpu/mod.rs:596-606` — `cpu_frame()` rappelle `renderer.render(...)` en repli
  - `src/gpu/mod.rs:385-389` — tout nœud avec masque ou `gpu` à `false` retombe en CPU
- **travail bloquant** : rendu CPU complet du graphe + marche GPU récursive du même graphe
  (qui peut refaire du CPU via `cpu_frame`) + `upload()` (`gpu/mod.rs:613-626`) qui recopie
  `img.px` dans un `Vec<f32>` **en série** puis upload la texture.
- **coût par frame** : O(nœuds × pixels) CPU + O(nœuds) de marche GPU + O(pixels) de copie
  sérielle `px → Vec<f32>` + upload GL. Pour 1080p : ≈ 8,3 M `f32` recopiés en série.
- **hypothèse** : le commentaire `app.rs:1781-1783` décrit l'économie comme portant sur
  l'upload texture, ce qui est exact, mais le rendu CPU en amont n'est jamais conditionné
  au succès du GPU. Le CPU est nécessaire pour le pixel probing, les overlays, l'export,
  le tracking et l'OFX — donc le double travail est structurel.
- **mesure** : projet 1080p avec GPU Preview activé et OCIO désactivé. Mesurer
  `last_render_ms` avec `gpu_preview_enabled = true` puis `false`. Attendu : l'écart est
  inférieur au coût d'un `to_rgba8_display` + `TextureHandle::set` (~2 passes sur 2 M
  pixels), pas au coût d'un rendu de graphe. `mesure : à instrumenter`.
- **feedback** : la barre de statut affiche `· GPU` (`app.rs:3737-3741`), ce qui laisse
  croire à un gain de performance qui n'est pas là.
- **friction cognitive** : l'utilisateur active le GPU Preview en espérant un gain, ne le
  voit pas, et perd confiance dans le réglage.
- **sévérité** : 4
- **fréquence** : 4
- **confiance** : haute
- **correctif proposé** : soit rendre le rendu CPU conditionnel (ne garder que ce dont le
  pixel probe / les overlays ont besoin, ou le différer à la demande), soit assumer
  explicitement que le GPU ne sert qu'à l'affichage et retirer la promesse de performance.
  `upload()` devrait être parallélisé (rayon) au lieu d'une boucle sérielle.
- **test de non-régression** : test asserting que lorsque `gpu_frame.is_some()` et qu'aucun
  tracker n'est sélectionné, `refresh_texture` n'est **pas** appelé ; et test de performance
  sur `GpuPreview::upload` mesurant le débit de la copie `px → Vec<f32>`.

---

### UX-LOOP-4 — Les vignettes des nodes sources sont rendues au format projet, pas à 150×92

- **parcours** : J-CARD3D, J-PARAM, J-DRAG (release), J-PLAY
- **symptôme** : le Viewer se met à jour avant les vignettes du Node Graph, ou l'ensemble
  « saute » au relâchement.
- **preuve** :
  - `src/app.rs:1816-1843`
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
  - `src/app.rs:1724` — `fmt = scaled_format(&self.project.format, scale)` : c'est le
    **format du projet** (ou sa version proxy), pas un format vignette
  - `src/engine/mod.rs:1900` — clé de cache `(id, frame, fmt.width, fmt.height)`
  - `src/model/node.rs:1309-1322` — `shows_source_thumbnail()` = tout node `is_source()`
    sauf caméras/lumières/modèles 3D
- **travail bloquant** : pour chaque node source, `render_guarded` au format projet. Pour
  les nodes déjà dans l'amont du Viewer, c'est un hit de cache (`engine/mod.rs:1901`) ;
  pour les nodes sources **hors** de l'amont du Viewer, c'est un rendu complet de leur
  branche. Puis `resized(150, 92)` + `to_rgba8` + `ColorImage` + **nouvelle texture GPU**.
- **coût par frame** : O(N_sources × pixels) dans le pire cas, plus N allocations/libérations
  de textures GPU par rebuild. `resized(150, 92)` est bon marché (13 800 échantillons
  bilinéaires), c'est le `render_guarded` qui coûte.
- **hypothèse** : la boucle suppose que tous les nodes sources sont dans l'amont du Viewer.
  Dès qu'un FileIn alimente une branche secondaire (ou que le Viewer est déconnecté), son
  rendu est payé en plus, au format projet, à chaque rebuild — donc **deux fois par
  édition** (proxy + full).
- **mesure** : projet avec 3 FileIn 4K, dont un seul est connecté au Viewer. Mesurer
  `last_render_ms` avec `preview_collapsed = true` sur les 2 FileIn déconnectés, puis
  `false`. Attendu : l'écart ≈ 2 rendus 4K. `mesure : à instrumenter`.
- **feedback** : les vignettes apparaissent d'un coup en même temps que le Viewer, à la fin
  du rebuild.
- **friction cognitive** : `preview_collapsed` existe déjà comme échappatoire
  (`app.rs:1468-1477`), mais l'utilisateur ne sait pas qu'il peut plier une vignette pour
  accélérer.
- **sévérité** : 3
- **fréquence** : 4
- **confiance** : haute
- **correctif proposé** : rendre les vignettes avec un `Format` réduit (ex. 300×184) plutôt
  qu'avec `fmt` ; ne pas re-rendre une vignette dont le nœud n'est pas dans l'amont du
  Viewer sauf si elle est visible à l'écran (culling) ; réutiliser les textures au lieu d'en
  allouer de nouvelles (voir UX-LOOP-19).
- **test de non-régression** : test asserting que le `Format` passé à `render_guarded` dans
  la boucle de vignettes a une largeur ≤ 320, et que le nombre d'appels à `load_texture` par
  rebuild est borné par le nombre de vignettes visibles.

---

### UX-LOOP-5 — `scene_viewport()` s'exécute à chaque frame sans gate : clone complet du graphe + compilation de scène, multipliés par le nombre de panes

- **parcours** : J-CARD3D (création d'un Card 3D, vue 3D ouverte), J-DRAG (gizmo 3D),
  J-ZOOM (orbite 3D)
- **symptôme** : dès qu'un pane 3D est ouvert, l'application devient lente en permanence,
  même sans rien toucher ; l'orbite de la caméra « accroche ».
- **preuve** :
  - `src/app.rs:4383-4424`
    ```rust
    fn scene_viewport(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>, pane: usize) {
        …
        let scene_graph = crate::script::eval_graph_if(
            &self.project.graph,
            &self.project.format,
            frame as f32,
            |n| n.kind.category() == Category::ThreeD,
        );
        let plan = engine::scene::compile_with_aspect(
            &scene_graph, scene_slot, None, Some(scene_aspect),
        );
    ```
  - `src/script.rs:1756-1773`
    ```rust
    pub fn eval_graph_if(graph: &Graph, fmt: &Format, frame: f32,
                         include: impl Fn(&Node) -> bool) -> Graph {
        let mut baked = graph.clone();
        for node in &graph.nodes {
            if !include(node) { continue; }
            let evaluated = eval_node(node, graph, fmt, frame);
            if let Some(slot) = baked.node_mut(node.id) { slot.params = evaluated.params; }
        }
        baked
    }
    ```
  - `src/app.rs:4434-4477` — résolution des textures de cartes / projecteur / modèles avec
    `self.renderer.render(...)` à `scaled_format(format, self.proxy)`
  - `src/app.rs:4556-4563` — la boucle `for (pane, cell) in viewer_pane_rects(...)` appelle
    `viewer_pane` → `scene_viewport` **une fois par pane**
  - `src/model/graph.rs:342-347` — `Graph::node()` / `node_mut()` sont des scans linéaires,
    donc `eval_graph_if` est O(n²) en plus du clone
- **travail bloquant** : `graph.clone()` (clone profond de **tous** les nodes, y compris
  ceux hors 3D) + `eval_node` par node 3D + `compile_with_aspect` (walk récursif, lui-même
  O(n²) via `g.node(id)`) + `renderer.render` par source de texture + `display_encode`.
- **coût par frame** : O(projet) en allocations, **par pane 3D**, à **chaque frame**, sans
  aucune condition de saleté. Avec 4 panes en mode 3D : 4 clones de graphe + 4 compilations
  par frame.
- **hypothèse** : `eval_graph_if` a été conçu pour être appelé une fois par rendu, pas par
  frame. Le viewport 3D l'appelle à chaque frame parce que le plan de scène est passé en
  paramètre à `viewport3d::show` sans mise en cache. `frame_pending` (`app.rs:4425-4430`)
  montre qu'un mécanisme de « seulement quand nécessaire » existe déjà pour le cadrage,
  mais n'est pas appliqué au plan.
- **mesure** : projet avec 60 nodes dont 12 nodes 3D, un pane 3D ouvert. Mesurer le frame
  time en déplaçant la souris sans cliquer. Comparer 1 pane / 2 panes / 4 panes en mode 3D.
  Attendu : croissance linéaire du frame time avec le nombre de panes.
  `mesure : à instrumenter`.
- **feedback** : le viewport 3D reste visuellement correct (le plan est recompilé), donc
  l'utilisateur ne voit pas de défaut — seulement de la lenteur.
- **friction cognitive** : l'utilisateur ne peut pas deviner que le simple fait d'afficher
  la vue 3D coûte un clone du projet par frame. Le coût est invisible et permanent.
- **sévérité** : 4
- **fréquence** : 5
- **confiance** : haute
- **correctif proposé** : mettre en cache `(frame, format, hash du sous-graphe 3D)` → plan ;
  ne recalculer que si le sous-graphe 3D, la frame ou le format changent. Remplacer
  `graph.clone()` par une évaluation paresseuse des seuls nodes 3D. Mutualiser le plan entre
  les panes au lieu de le recalculer par pane.
- **test de non-régression** : test asserting que deux appels consécutifs à `scene_viewport`
  avec un graphe et une frame inchangés ne produisent qu'une seule compilation (compteur
  dans `compile_with_aspect`) ; et test sur `eval_graph_if` asserting que le nombre
  d'allocations est proportionnel aux nodes 3D, pas aux nodes totaux.

---

### UX-LOOP-6 — Les chemins de rendu du viewport 3D, d'autotrack et de Render Current ne sont pas sous `render_guarded`

- **parcours** : J-CARD3D (vue 3D), J-AUTOTRACK, J-RENDER
- **symptôme** : l'application se ferme brutalement sur certains projets, sans message,
  alors que le Viewer seul fonctionnait.
- **preuve** :
  - `src/app.rs:4441`, `4456`, `4466` — `self.renderer.render(&self.project.graph, src, frame, &fmt)`
  - `src/app.rs:2545` — `self.renderer.render(&self.project.graph, source, frame, &fmt)`
  - `src/app.rs:5429` — `self.renderer.render(&self.project.graph, id, frame, &fmt)`
  - à comparer avec `src/app.rs:1743`, `1761`, `1825` qui utilisent `render_guarded`
  - `src/app.rs:6256-6275` — `render_guarded` est le seul `catch_unwind` du code produit
  - `src/app.rs:5911` — `update()` n'a aucun `catch_unwind` de niveau supérieur
  - `src/gpu/mod.rs:596-606` — `cpu_frame` appelle `renderer.render` sans garde non plus
- **travail bloquant** : aucun travail supplémentaire, mais en cas de panic le processus
  entier meurt au lieu de remonter une erreur dans la barre de statut.
- **coût par frame** : nul en fonctionnement nominal ; coût de robustesse élevé.
- **hypothèse** : `render_guarded` a été introduit pour le chemin Viewer+vignettes
  (`app.rs:1743`, `1761`, `1825`) et n'a pas été propagé aux autres appelants de
  `Renderer::render`. Un node malformé (canal EXR extrait d'un clip plus petit, plaque
  tronquée) qui ne panic que dans une branche hors Viewer tue la session.
- **mesure** : test de robustesse : injecter un node qui panic (ex. un `Channels Manager`
  pointant sur un fichier absent avec un format plus petit) dans une branche 3D, lancer
  `noda`, ouvrir un pane 3D. Attendu : message dans la barre de statut, session préservée.
  `mesure : à instrumenter`.
- **feedback** : aucun — la fenêtre disparaît. Le rapport de crash est écrit
  (`crash.rs:182-255`) mais l'utilisateur ne le voit pas.
- **friction cognitive** : perte de travail non annoncée ; l'utilisateur ne peut pas
  identifier le node fautif.
- **sévérité** : 4
- **fréquence** : 2
- **confiance** : haute
- **correctif proposé** : router **tous** les appels à `Renderer::render` du thread UI par
  `render_guarded` ; à défaut, ajouter un `catch_unwind` de niveau frame autour de
  `update()` qui écrit un rapport et continue.
- **test de non-régression** : test d'intégration qui injecte un node paniquant dans une
  branche 3D et asserting que `scene_viewport` retourne sans unwind ; plus un test de
  fumée qui compte les appels à `catch_unwind` sur tous les chemins de rendu UI.

---

### UX-LOOP-7 — `crash::trace()` écrit et flushe un fichier sur le disque à chaque rebuild

- **parcours** : J-PLAY (chaque frame), J-PARAM, J-DRAG (release), J-TL (scrub)
- **symptôme** : en lecture, l'animation « saccade » ; le disque travaille en continu.
- **preuve** :
  - `src/app.rs:1726-1729`
    ```rust
    crash::trace(format!(
        "render viewer {:?} frame {} scale {:.2}",
        view, frame, scale
    ));
    ```
  - `src/crash.rs:99-100` — la documentation du module dit exactement le contraire :
    ```
    /// Append a breadcrumb. Called at meaningful boundaries only — opening a
    /// project, loading media, starting a render — never per frame.
    ```
  - `src/crash.rs:128-132`
    ```rust
    if let Some(file) = state.log.as_mut() {
        let _ = writeln!(file, "{}", line);
        let _ = file.flush();
        state.log_lines += 1;
    }
    ```
  - `src/crash.rs:22-24` — le commentaire reconnaît « Playback rebuilds one breadcrumb
    per frame »
  - `src/app.rs:5219-5236` — `playback()` met `dirty = true` à chaque frame → un rebuild
    par frame
- **travail bloquant** : `Mutex` global + 2 `format!` + `write` + **`flush()`** sur
  `%APPDATA%/Noda/crashes/session.log`, sur le thread UI, à chaque rebuild.
- **coût par frame** : 1 syscall d'écriture (plus le `flush`) par rebuild. En lecture :
  un syscall par frame.
- **hypothèse** : `flush()` sur un `std::fs::File` ne fsync pas, mais c'est un syscall
  d'écriture vers le sous-système de fichiers. Sur un chemin surveillé par un antivirus
  (cas par défaut sous Windows), un `write` sur `%APPDATA%` peut coûter de l'ordre de la
  milliseconde. L'intention documentée était de ne jamais appeler `trace` par frame.
- **mesure** : lancer `noda` en lecture (barre d'espace) sur un projet 1080p, mesurer le
  frame time avec et sans l'appel `crash::trace` de `rebuild()`. Surveiller
  `%APPDATA%/Noda/crashes/session.log` : le nombre de lignes doit croître d'une par frame.
  `mesure : à instrumenter`.
- **feedback** : aucun. Le fichier de log grossit silencieusement.
- **friction cognitive** : le pain de session est censé aider au diagnostic ; ici il
  **crée** le problème qu'il est censé diagnostiquer.
- **sévérité** : 3
- **fréquence** : 5
- **confiance** : haute
- **correctif proposé** : retirer `crash::trace` de `rebuild()` (ou ne l'émettre que sur les
  transitions de mode : proxy→full, changement de Viewer, changement de format) ; passer
  l'écriture du log sur un thread dédié avec un canal borné ; supprimer le `flush()` par
  ligne.
- **test de non-régression** : test asserting que le nombre d'écritures dans `session.log`
  sur une lecture de N frames est borné par une constante (et non N) ; ou test statique
  asserting qu'aucun appel à `crash::trace` n'est atteignable depuis `rebuild()`.

---

### UX-LOOP-8 — Autosave : trois sérialisations JSON complètes du projet + écriture disque + copie de backup + `read_dir`, sur le thread UI

- **parcours** : tous — l'autosave se déclenche toutes les 120 s par défaut
  (`preferences.rs:152`)
- **symptôme** : un à-coup périodique, non corrélé à une action de l'utilisateur.
- **preuve** :
  - `src/app.rs:5837-5843`
    ```rust
    if self.preferences.autosave_due(true, self.path.is_some(), elapsed, busy) {
        self.last_autosave = Instant::now();
        if has_unsaved_edits(
            &self.project, self.path.as_deref(), self.saved_edit_signature.as_deref(),
        ) {
            self.save_internal(false, true);
        }
    }
    ```
  - `src/app.rs:1163-1165` — `has_unsaved_edits` → `edit_signature` → `serde_json::to_string`
    du graphe entier (**1re sérialisation**)
  - `src/app.rs:5876` → `src/model/backup.rs:56` → `src/model/project.rs:530-531`
    `serde_json::to_string_pretty(self)` (**2e sérialisation**, en pretty)
  - `src/app.rs:5882` — `self.saved_edit_signature = Some(edit_signature(...))`
    (**3e sérialisation**)
  - `src/model/backup.rs:112` — `fs::copy(project, &temp_path)`
  - `src/model/backup.rs:130-143` — `fs::read_dir(dir)` + `fs::remove_file` pour l'élagage
  - `src/model/project.rs:557-559` — `fs::File::create` + `write_all`
- **travail bloquant** : 3 sérialisations JSON complètes du projet (compact, pretty,
  compact), création de fichier, écriture, renommage, copie du fichier de backup, lecture
  du dossier de backup, suppression des anciens backups.
- **coût par frame** : nul la plupart du temps ; O(projet) + O(I/O disque) au déclenchement.
  Un projet avec 5 000 clés d'animation produit un JSON pretty de plusieurs centaines de Ko.
- **hypothèse** : `has_unsaved_edits` et `saved_edit_signature` recalculent tous deux la
  signature alors que `save_internal` vient de sérialiser le projet — trois passes sur les
  mêmes données. Le gate `busy` (`app.rs:5826-5834`) évite correctement la collision avec
  un geste, donc le problème est la durée du blocage, pas son moment.
- **mesure** : projet de référence (150 nodes, 5 000 clés). Instrumenter `autosave()` avec
  `Instant`. Attendu : durée totale dominée par `to_string_pretty`. `mesure : à instrumenter`.
- **feedback** : la barre de statut affiche `autosaved <chemin>` (`app.rs:5886`) — mais
  seulement **après** le blocage, donc l'utilisateur voit un gel puis un message.
- **friction cognitive** : l'à-coup est imprévisible et non attribuable ; l'utilisateur
  peut croire à un bug de rendu.
- **sévérité** : 3
- **fréquence** : 2
- **confiance** : haute
- **correctif proposé** : ne sérialiser qu'une fois (réutiliser le JSON produit pour la
  signature) ; déplacer l'écriture disque et l'élagage des backups sur un thread ; ne
  recalculer `saved_edit_signature` qu'à partir des données déjà sérialisées.
- **test de non-régression** : test asserting qu'un `save_internal` n'appelle
  `serde_json::to_string` / `to_string_pretty` qu'une seule fois ; test de performance sur
  `edit_signature` avec un projet de 5 000 clés.

---

### UX-LOOP-9 — `preview_active` bloque l'autosave, et ne retombe qu'après un rebuild Full, qui exige 200 ms sans édition

- **parcours** : session d'édition continue (J-PARAM répétés, J-DRAG répétés, J-KEY)
- **symptôme** : après une longue session de réglages, l'autosave ne s'est jamais déclenché ;
  en cas de crash, le travail est perdu.
- **preuve** :
  - `src/app.rs:5826-5834`
    ```rust
    let busy = ctx.input(|i| i.pointer.primary_down())
        || self.graph.is_interacting()
        || self.history.open.is_some()
        || self.timeline.playing
        || self.range.is_some()
        || self.tracking.is_some()
        || self.deferred_rebuild
        || self.full_pending
        || self.preview_active;
    ```
  - `src/app.rs:1779` — `self.preview_active = scale < 1.0;` (dans `rebuild`)
  - `src/app.rs:1112` — `full_pending && elapsed >= FULL_REBUILD_DELAY` est la **seule**
    condition qui déclenche `Full`
  - `src/app.rs:5982` — chaque `Preview` remet `last_change = Instant::now()`
- **travail bloquant** : aucun ; c'est un défaut de conception du gate.
- **coût par frame** : nul. Coût : risque de perte de données.
- **hypothèse** : `preview_active` n'est remis à `false` que par un rebuild à `scale == 1.0`.
  Or ce rebuild n'a lieu que si `full_pending` est vrai **et** que 200 ms se sont écoulées
  depuis le dernier changement. Si l'utilisateur édite plus vite qu'une fois toutes les
  200 ms — ce qui est le cas d'un réglage de slider prolongé ou d'une série de drags —,
  `preview_active` reste vrai indéfiniment et `busy` bloque l'autosave pour toute la
  session.
- **mesure** : script de test : ouvrir un projet, modifier un paramètre toutes les 150 ms
  pendant 5 minutes, vérifier que `saved_edit_signature` n'a pas changé et qu'aucun
  fichier de backup n'a été créé. Attendu : 0 autosave. `mesure : à instrumenter`.
- **feedback** : aucun. L'interface ne dit pas que la sauvegarde automatique est suspendue.
- **friction cognitive** : l'utilisateur croit que son travail est sauvegardé. Le
  comportement est invisible et silencieux.
- **sévérité** : 4
- **fréquence** : 3
- **confiance** : moyenne
- **correctif proposé** : dissocier « rendu en cours » de « autosave possible ». L'autosave
  doit dépendre de `history.open` / `pointer_down` / `playing` / jobs, pas de l'état de
  qualité de l'image. Ajouter un indicateur visible « autosave en attente ».
- **test de non-régression** : test asserting que `busy` est `false` quand
  `preview_active == true`, `full_pending == true`, `history.open == None` et
  `pointer_down == false` ; et test d'intégration : 100 éditions espacées de 150 ms
  produisent au moins un autosave.

---

### UX-LOOP-10 — Un éditeur de renommage ouvert compte comme interaction continue : Viewer figé, autosave bloqué, boucle de repaint à pleine vitesse

- **parcours** : J-DRAG (double-clic / F2 sur un node → renommage), puis J-PARAM
- **symptôme** : pendant qu'on tape le nom d'un node, le Viewer ne se met plus à jour du
  tout, et le ventilateur monte.
- **preuve** :
  - `src/ui/graphview.rs:308-315`
    ```rust
    pub fn is_interacting(&self) -> bool {
        self.drag.is_some()
            || self.drag_link.is_some()
            || self.link.is_some()
            || self.rev_link.is_some()
            || self.resize.is_some()
            || self.rename.is_some()
    }
    ```
  - `src/ui/graphview.rs:2252` — `let Some((id, _)) = st.rename else { return; };` : `rename`
    reste `Some` pendant toute la durée de l'édition
  - `src/app.rs:5963` — `let continuous_interaction = self.graph.is_interacting() || pointer_down;`
  - `src/app.rs:1108-1109` — `if interacting { if dirty || deferred { Deferred } else { None } }`
  - `src/app.rs:6032-6040` — `continuous_interaction` → `ctx.request_repaint()` à chaque frame
  - `src/app.rs:5827-5828` — `|| self.graph.is_interacting() || self.history.open.is_some()`
    dans `busy` → autosave bloqué
- **travail bloquant** : aucun travail lourd, mais la boucle tourne à pleine vitesse en
  faisant tout le travail de layout et, si un pane 3D est ouvert, `eval_graph_if` +
  `compile_with_aspect` à chaque frame (UX-LOOP-5). Le rendu, lui, est **supprimé**.
- **coût par frame** : O(projet) si un pane 3D est ouvert (UX-LOOP-5), sinon O(nœuds) de
  layout — en pure perte, puisque rien ne change.
- **hypothèse** : `is_interacting()` est un prédicat « un geste de graphe est en cours »,
  mais `rename` est un **état d'UI**, pas un geste. Il est vrai aussi bien quand
  l'utilisateur tape que quand il laisse le champ ouvert sans rien faire. La
  conséquence est triple : rebuilds différés, autosave bloqué, repaint continu.
- **mesure** : ouvrir un projet avec un pane 3D, double-cliquer sur un node pour ouvrir le
  renommage, ne rien toucher, mesurer le frame time et le taux de repaint pendant 10 s.
  Attendu : repaint à 60+ Hz, frame time dominé par `scene_viewport`. Vérifier aussi que
  `last_render_ms` ne change pas et qu'aucun autosave n'a lieu.
  `mesure : à instrumenter`.
- **feedback** : le champ de renommage est bien visible, mais rien ne dit que le Viewer est
  gelé.
- **friction cognitive** : l'utilisateur peut taper un nom, changer un paramètre dans
  l'inspecteur, et ne pas voir le résultat. Le gel est perçu comme un bug.
- **sévérité** : 4
- **fréquence** : 3
- **confiance** : haute
- **correctif proposé** : sortir `rename` de `is_interacting()` (ou le distinguer dans un
  `is_gesturing()` séparé) ; ne pas appeler `request_repaint()` pour `rename` ; ne pas
  bloquer l'autosave pour `rename`.
- **test de non-régression** : test asserting que `GraphViewState::is_interacting()` est
  `false` quand seul `rename` est `Some` ; test d'intégration : `rename = Some(..)` +
  `dirty = true` + `pointer_down = false` → `rebuild_request` retourne `Preview`, pas
  `Deferred`.

---

### UX-LOOP-11 — `poll_track()` invalide tout le rendu à chaque frame analysée, puis écrase silencieusement le graphe

- **parcours** : J-AUTOTRACK / J-TRACK, puis édition pendant l'analyse
- **symptôme** : l'interface ralentit pendant le tracking, et les modifications faites
  pendant l'analyse disparaissent à la fin.
- **preuve** :
  - `src/app.rs:5274-5286`
    ```rust
    if engine::set_tracker_points_key(
        &mut self.project.graph, id, frame, &points,
    ) {
        self.project.current_frame = frame.clamp(
            self.project.format.start, self.project.format.end,
        );
        self.renderer.clear();
        self.dirty = true;
    }
    ```
  - `src/app.rs:5244-5251` — la boucle de drainage vide **toute** la file d'un coup
  - `src/app.rs:5293` — `format!` par événement
  - `src/app.rs:5319-5322`
    ```rust
    self.tracking = None;
    self.project.graph = graph;
    self.renderer.clear();
    self.dirty = true;
    ```
  - `src/app.rs:2618` — `let graph = self.project.graph.clone();` au moment du clic
  - `src/app.rs:1911-1917` — `finish_history` garde la transaction ouverte pendant
    l'analyse, donc aucune étape d'annulation intermédiaire
- **travail bloquant** : par événement de progression : mutation du graphe, `clear()` du
  cache, `format!` d'un `String`. À la fin : remplacement complet du graphe.
- **coût par frame** : O(événements en file) de mutations + 1 rebuild complet par frame UI
  (proxy) tant que l'analyse tourne, puisque `dirty` est vrai en continu.
- **hypothèse** : deux problèmes distincts. (1) Le rendu est réinvalidé pour chaque frame
  analysée alors que l'utilisateur regarde une analyse, pas une image — un seul rebuild
  final suffirait. (2) Le worker a reçu un **clone** du graphe au moment du clic ; à la fin,
  `self.project.graph = graph` **remplace** le graphe vivant. Toute modification faite
  pendant l'analyse est perdue sans avertissement.
- **mesure** : lancer un Auto Track sur 200 frames, puis pendant l'analyse déplacer un node
  et changer un paramètre. À la fin, vérifier que le déplacement et le paramètre sont
  perdus. Mesurer aussi le frame time pendant l'analyse.
  `mesure : à instrumenter`.
- **feedback** : la barre de statut affiche `tracking frame N (n/total)…` et la tête de
  lecture suit l'analyse (`app.rs:5280`). Le remplacement du graphe, lui, est silencieux.
- **friction cognitive** : perte de travail non annoncée. L'utilisateur ne peut pas savoir
  que l'analyse « verrouille » le graphe.
- **sévérité** : 4
- **fréquence** : 2
- **confiance** : haute
- **correctif proposé** : ne pas faire `renderer.clear()` + `dirty = true` par frame
  analysée ; reconstruire une fois à la fin (ou à cadence limitée). Ne pas écraser
  `self.project.graph` : fusionner les clés du tracker dans le graphe vivant, ou refuser /
  mettre en file les modifications pendant l'analyse.
- **test de non-régression** : test d'intégration : démarrer une analyse, modifier un node
  pendant l'analyse, asserting que la modification est toujours présente après
  `TrackEvent::Finished` ; et test asserting que `renderer.clear()` n'est pas appelé plus
  d'une fois par seconde pendant une analyse.

---

### UX-LOOP-12 — `autotrack_node()` : rendu pleine résolution + détection de features (4 tableaux pleine résolution, passe Sobel sérielle) sur le thread UI au clic

- **parcours** : J-AUTOTRACK (clic sur « Auto Track »)
- **symptôme** : l'application se fige plusieurs secondes au clic sur Auto Track, sans
  aucun message.
- **preuve** :
  - `src/app.rs:2543-2553`
    ```rust
    let frame = self.project.current_frame;
    let fmt = self.project.format.clone();
    let Some(image) = self.renderer.render(&self.project.graph, source, frame, &fmt) else {
        self.status = format!("{}: could not render the source frame", name);
        return;
    };
    let radius = [ … ];
    let features = engine::tracking::detect_features(&image, count, separation, radius);
    ```
  - `src/engine/tracking.rs:1309-1339`
    ```rust
    pub fn detect_features(img: &Image, count: usize, min_separation_px: f32,
                           pattern_radius: [usize; 2]) -> Vec<Feature> {
        …
        let mut luma = vec![0.0f32; w * h];
        let mut valid = vec![false; w * h];
        for (i, p) in img.px.iter().enumerate() { … }
        let mut gx_map = vec![0.0f32; w * h];
        let mut gy_map = vec![0.0f32; w * h];
        for y in 0..h { for x in 0..w { … } }
    ```
  - `src/app.rs:2544` — `fmt` est `self.project.format.clone()`, **pas** un format proxy
- **travail bloquant** : `renderer.render` au format projet complet (décodage du fichier
  inclus), puis `detect_features` : 4 tableaux pleine résolution (`luma`, `valid`, `gx`,
  `gy`) et une passe Sobel **sérielle** (aucun `rayon`), sur le thread UI.
- **coût par frame** : un seul événement, mais O(pixels) sériel + ~13 octets/pixel
  d'allocations. En 4K : 8,8 M pixels, ≈ 115 Mo alloués, une passe Sobel sérielle.
- **hypothèse** : `detect_features` est conçu pour être appelé par le worker (qui a son
  propre `Renderer` avec `analysis_target`), mais l'amorçage (`autotrack_node`) est fait
  sur le thread UI, en pleine résolution, sans plafond de décodage. Le worker, lui, utilise
  `analysis_target` pour décoder à la taille d'analyse (`engine/mod.rs:2313`, `2364-2366`).
- **mesure** : projet 4K avec un FileIn EXR, cliquer sur Auto Track, mesurer le temps entre
  le clic et le premier `TrackEvent::Progress`. Attendu : plusieurs centaines de ms à
  plusieurs secondes. `mesure : à instrumenter`.
- **feedback** : aucun pendant le calcul. Le message `seeded N feature(s); tracking both
  directions…` n'apparaît qu'après (`app.rs:2566-2570`).
- **friction cognitive** : l'utilisateur ne sait pas si le clic a été pris en compte.
- **sévérité** : 4
- **fréquence** : 2
- **confiance** : haute
- **correctif proposé** : faire l'amorçage dans le worker (envoyer `count`, `separation`,
  `pattern` et laisser le worker rendre la frame d'amorçage), ou au minimum rendre la frame
  d'amorçage à la taille d'analyse et paralléliser `detect_features` avec rayon.
- **test de non-régression** : test de performance sur `detect_features` avec une image 4K
  asserting un temps borné ; test d'intégration asserting que `autotrack_node` ne bloque pas
  le thread UI plus de X ms (via un `Instant` autour de l'appel).

---

### UX-LOOP-13 — `Sequence::detect()` : `read_dir` + un `stat` par entrée sur le thread UI à l'import d'un FileIn

- **parcours** : J-CARD3D / import de média (FileIn → sélection d'un fichier numéroté)
- **symptôme** : l'import d'une image dans un dossier de séquences se fige.
- **preuve** :
  - `src/app.rs:5577-5593`
    ```rust
    fn offer_sequence(&mut self, id: NodeId, path: &str) -> bool {
        let pb = PathBuf::from(path);
        if engine::video::is_video(&pb) { return false; }
        match Sequence::detect(&pb) { … }
    }
    ```
  - `src/engine/sequence.rs:81-101`
    ```rust
    for entry in fs::read_dir(scan_parent).ok()?.flatten() {
        let file = entry.path();
        if !file.is_file() { continue; }
        if file.extension().and_then(|s| s.to_str())?
            .to_ascii_lowercase() != ext_lower { continue; }
        …
    }
    ```
  - `src/app.rs:5705-5706` — `engine::video::probe(path)` (lancement de ffprobe) est
    également synchrone
- **travail bloquant** : `read_dir` du dossier parent + `file.is_file()` (un `stat` par
  entrée) + `to_ascii_lowercase()` par entrée + `last_number_run` par entrée. Pour un
  dossier de 5 000 images : 5 000 `stat`.
- **coût par frame** : un seul événement, O(entrées du dossier) en syscalls.
- **hypothèse** : la détection est déclenchée depuis `Action::DetectSequence`
  (`app.rs:3293`), lui-même émis après la fermeture du dialogue de fichier. L'utilisateur ne
  voit donc pas le blocage comme un « gel » mais comme un dialogue qui met du temps à se
  refermer.
- **mesure** : importer une image depuis un dossier de 5 000 EXR, mesurer le temps entre
  `Action::DetectSequence` et l'affichage de la fenêtre « Image sequence ».
  `mesure : à instrumenter`.
- **feedback** : le message `found N numbered images: …` (`app.rs:5584`) arrive après le
  blocage.
- **friction cognitive** : le délai est attribué au dialogue système, pas à Noda.
- **sévérité** : 3
- **fréquence** : 2
- **confiance** : haute
- **correctif proposé** : utiliser `DirEntry::file_type()` (déjà rempli par `read_dir` sur
  la plupart des plateformes) au lieu de `is_file()` ; déporter la détection sur un thread
  et afficher la fenêtre « Image sequence » quand le résultat arrive.
- **test de non-régression** : test de performance sur `Sequence::detect` avec un dossier
  synthétique de 5 000 fichiers, asserting un temps borné ; test asserting qu'aucun appel
  à `Path::is_file` n'est fait dans la boucle.

---

### UX-LOOP-14 — Le cache fichier (256 Mo) s'évince sur le thread UI et ne garde qu'une entrée au-delà du budget : avec ≥ 2 plaques lourdes, chaque rebuild relit et redécode depuis le disque

- **parcours** : J-PARAM, J-DRAG (release), J-PLAY — tout projet avec plusieurs plaques
  lourdes
- **symptôme** : sur les projets multi-plaques, chaque modification déclenche un
  rechargement complet des images depuis le disque.
- **preuve** :
  - `src/engine/mod.rs:141-142`
    ```rust
    const MAX_CACHE_BYTES: usize = 256 * 1024 * 1024;
    const MAX_FILE_BYTES: usize = 256 * 1024 * 1024;
    ```
  - `src/engine/mod.rs:1854-1866`
    ```rust
    fn trim_files(&mut self) {
        // Keep the newest frame even when it is larger than the budget. …
        while self.files_bytes > self.file_limit && self.files.len() > 1 {
            let Some(k) = self.files_order.pop_front() else { break; };
            if let Some(img) = self.files.remove(&k) {
                self.files_bytes = self.files_bytes.saturating_sub(image_bytes(&img));
            }
        }
    }
    ```
  - `src/engine/mod.rs:2427-2432` — insertion puis `trim_files()` sur le thread UI
  - `src/engine/mod.rs:2328-2334` — `capped_preview` exclut explicitement `.exr` et `.hdr`
    ```rust
    let capped_preview = self.file_decode_limit.filter(|_| {
        self.preview_scale < 1.0 && target.is_none() && !movie
            && !lower.ends_with(".exr") && !lower.ends_with(".hdr")
    });
    ```
  - `src/engine/mod.rs:1067-1079` — `image_bytes` compte les canaux EXR annexes
  - `src/app.rs:1305-1310` — l'app utilise `Renderer::new()` (256 Mo) avec
    `set_file_decode_limit(Some(2048))`
- **travail bloquant** : `trim_files()` (suppression de `Arc<Image>` → `free` de gros
  tampons) et `load_image_scaled` (décodage complet) sur le thread UI.
- **coût par frame** : O(pixels) de décodage + O(tampons) de `free` par rebuild, dès qu'il y
  a ≥ 2 plaques dépassant le budget.
- **hypothèse** : `trim_files` ne garde qu'une seule entrée au-delà du budget. Avec deux
  plaques 4K EXR (≈ 141 Mo chacune, plus les canaux annexes), l'insertion de la seconde
  évince la première ; le rebuild suivant doit redécoder la première, ce qui évince la
  seconde. Le cache oscille en permanence. Le plafond de décodage
  (`file_decode_limit = 2048`) ne s'applique pas aux EXR/HDR, donc les plaques les plus
  lourdes ne sont jamais réduites.
- **mesure** : projet avec 2 FileIn EXR 4K, mesurer `last_render_ms` et le nombre
  d'appels à `load_image_scaled` sur 10 rebuilds successifs. Attendu : 2 décodages par
  rebuild. `mesure : à instrumenter`.
- **feedback** : aucun. L'image est simplement lente à venir.
- **friction cognitive** : l'utilisateur ne peut pas deviner que la mémoire est la cause ;
  il voit seulement que « les gros projets sont lents ».
- **sévérité** : 4
- **fréquence** : 3
- **confiance** : moyenne
- **correctif proposé** : rendre le budget du cache fichier adaptatif (au moins
  `max(file_limit, 2 × plus grande plaque)`) ; appliquer un plafond de décodage aux EXR/HDR
  pendant l'interaction (lecture partielle des canaux) ; déporter le décodage sur un thread
  de prélecture.
- **test de non-régression** : test sur `Renderer::with_limits` : deux images de 150 Mo
  chacune, 10 `render()` alternés, asserting que le nombre de décodages est ≤ 2 et non 20.

---

### UX-LOOP-15 — FileIn : `image_dimensions()` ouvre le fichier à chaque évaluation, et `file_frame_for_preview()` réalloue et redimensionne toute la plaque à chaque hit de cache en mode proxy

- **parcours** : J-PARAM, J-DRAG (release), J-PLAY, J-TL
- **symptôme** : les projets multi-plaques sont plus lents qu'ils ne devraient, même quand
  tout est en cache.
- **preuve** :
  - `src/engine/mod.rs:2314-2324`
    ```rust
    let native_dims = if movie {
        None
    } else if lower.ends_with(".dpx") {
        dpx_io::dimensions(&path).ok()
    } else {
        image::image_dimensions(&path).ok()
    };
    if let Some((w, h)) = native_dims {
        self.source_sizes.insert(path.clone(), (w as usize, h as usize));
    }
    ```
    — exécuté **avant** la recherche en cache (`engine/mod.rs:2379-2384`)
  - `src/engine/mod.rs:2379-2384`
    ```rust
    if target.is_none() {
        if let Some(img) = self.files.get(&cache_key).cloned() {
            self.touch_file(&cache_key);
            return self.file_frame_for_preview(&img);
        }
    }
    ```
  - `src/engine/mod.rs:1403-1414`
    ```rust
    fn file_frame_for_preview(&self, img: &Arc<Image>) -> Arc<Image> {
        if self.preview_scale >= 1.0 { return Arc::clone(img); }
        let w = ((img.w as f32 * self.preview_scale).round() as usize).max(1);
        let h = ((img.h as f32 * self.preview_scale).round() as usize).max(1);
        if w == img.w && h == img.h { Arc::clone(img) }
        else { Arc::new(img.resized(w, h)) }
    }
    ```
  - `src/engine/mod.rs:2338-2340` et `2364-2378` — deux `format!` pour construire la clé
- **travail bloquant** : un `open` + lecture d'en-tête de fichier par FileIn et par
  évaluation, **même sur un hit de cache** ; un clone de `String` de chemin +
  `HashMap::insert` ; et en mode proxy, `img.resized(w, h)` qui alloue et remplit une
  nouvelle image complète à chaque accès.
- **coût par frame** : O(FileIn) syscalls + O(pixels) de redimensionnement par rebuild.
  `resized` est parallélisé (rayon) mais l'allocation ne l'est pas.
- **hypothèse** : la recherche de `native_dims` est nécessaire pour `decoded_target`, mais
  elle est faite avant le test de cache et n'est pas mémorisée (`source_sizes` est rempli
  mais pas réutilisé pour court-circuiter). `file_frame_for_preview` produit une image
  réduite qui n'est jamais mise en cache : chaque rebuild la recalcule.
- **mesure** : projet avec 3 FileIn PNG 4K, proxy 1/2. Instrumenter le nombre d'appels à
  `image::image_dimensions` et à `Image::resized` sur 10 rebuilds. Attendu : 30 et 30.
  `mesure : à instrumenter`.
- **feedback** : aucun.
- **friction cognitive** : l'utilisateur ne peut pas agir sur ce coût.
- **sévérité** : 3
- **fréquence** : 4
- **confiance** : haute
- **correctif proposé** : tester le cache **avant** de lire les dimensions ; mémoriser
  `native_dims` par chemin ; mettre en cache l'image réduite par `(cache_key, preview_scale)`
  au lieu de la recalculer.
- **test de non-régression** : test sur `Renderer` : après un premier `render()` en proxy,
  un second `render()` identique ne doit appeler ni `image_dimensions` ni `Image::resized`
  (compteurs).

---

### UX-LOOP-16 — `edit_space_map()` reconstruit la table d'adjacence du graphe et fait un BFS à chaque frame de chaque pane Image ; `eval_node_values()` est rappelé à chaque frame pour les gizmos

- **parcours** : J-ROTO (Roto sélectionné), J-TRANSFORM (gizmo de transformation),
  J-GRID (GridWarp), J-RELIGHT
- **symptôme** : le simple survol du Viewer devient lent dès qu'un Roto ou un Transform
  est sélectionné.
- **preuve** :
  - `src/app.rs:4638-4641`
    ```rust
    self.viewer.edit_map = match editable {
        Some((id, "mask")) => Self::edit_space_map(&self.project, id, full_size),
        _ => viewer::EditSpaceMap::identity(),
    };
    ```
  - `src/app.rs:309-331` — construction d'un `HashMap<NodeId, Vec<NodeId>>` d'adjacence
    sur **tous** les nodes, puis un BFS avec `HashMap<NodeId, Option<NodeId>>`
  - `src/app.rs:352-377` — `script::eval_node_values(project, id, …)` par node `Transform`
    du chemin
  - `src/app.rs:4671-4678` — `script::eval_node(...)` à chaque frame pour le GridWarp
  - `src/app.rs:4697` et `4720` — `script::eval_node_values(&self.project, id, frame)` à
    chaque frame pour Transform et Relight
  - `src/script.rs:1777-1793` — `eval_node_values` alloue un `HashMap<String, Value>` et
    évalue **tous** les params du node
- **travail bloquant** : construction de 2 `HashMap` sur tout le graphe + BFS +
  `eval_node_values` (un `ExprContext` + un `HashMap` + N évaluations) par Transform du
  chemin, **à chaque frame**, par pane Image.
- **coût par frame** : O(arêtes du graphe) en allocations + O(Transform du chemin × params)
  en évaluations, multiplié par le nombre de panes Image.
- **hypothèse** : `edit_map` et les valeurs de gizmo ne changent que si le graphe, la frame
  ou la sélection changent. Ils sont recalculés inconditionnellement parce qu'ils sont
  passés en paramètre à `viewer::show` sans mise en cache.
- **mesure** : projet avec 150 nodes, sélectionner un Roto en amont de 3 Transform, survoler
  le Viewer sans cliquer, mesurer le frame time. Comparer avec un node non éditable
  sélectionné. `mesure : à instrumenter`.
- **feedback** : aucun — le résultat est correct, seul le coût est visible.
- **friction cognitive** : l'utilisateur ne peut pas deviner que sélectionner un Roto
  ralentit le survol.
- **sévérité** : 3
- **fréquence** : 4
- **confiance** : haute
- **correctif proposé** : mettre en cache `edit_map` et les `TransformGizmoValues` /
  `RelightGizmoValues` sur `(node_id, frame, format, version du graphe)` ; ne recalculer que
  sur changement. Remplacer la table d'adjacence complète par une recherche en aval
  paresseuse.
- **test de non-régression** : test asserting que deux frames consécutives avec le même
  `(graphe, frame, sélection)` ne rappellent pas `eval_node_values` (compteur).

---

### UX-LOOP-17 — `viewer_full_size()` fait un BFS amont avec un `HashSet` neuf à chaque frame de chaque pane Image

- **parcours** : tous les parcours avec un pane Image ouvert
- **symptôme** : latence de base non expliquée sur les projets profonds.
- **preuve** :
  - `src/app.rs:4635` — `let full_size = self.viewer_full_size();` (par pane Image, par frame)
  - `src/app.rs:1612-1626`
    ```rust
    fn viewer_full_size(&self) -> [usize; 2] {
        …
        if let Some(view) = self.active_viewer() {
            if let Some(file) = upstream_of_kind(&self.project.graph, view, NodeKind::FileIn) {
                if let Some(node) = self.project.graph.node(file) {
                    let path = engine::file_in_path(node, self.project.current_frame);
                    if let Some(size) = self.renderer.source_size(&path) { return [size.0, size.1]; }
                }
            }
        }
    ```
  - `src/app.rs:6279-6298` — `upstream_of_kind` alloue un `HashSet` + un `VecDeque` et
    parcourt toute la branche amont
  - `src/app.rs:1617` — `active_viewer()` est un scan linéaire
  - `src/app.rs:1620` — `file_in_path` alloue un `String` et développe le motif de séquence
- **travail bloquant** : un BFS complet de l'amont du Viewer avec 2 allocations de
  conteneurs, un `String` de chemin, et un lookup `HashMap`, par pane Image et par frame.
- **coût par frame** : O(branch amont) en opérations de hachage + 3 allocations, par pane.
- **hypothèse** : `full_size` ne change que si le Viewer actif, la frame ou le format
  changent. Il est recalculé à chaque frame pour être passé à `viewer::show`.
- **mesure** : projet avec une chaîne de 60 nodes en amont du Viewer, 4 panes Image,
  mesurer le frame time au repos (repaint forcé par un mouvement de souris).
  `mesure : à instrumenter`.
- **feedback** : aucun.
- **friction cognitive** : aucune — c'est de la latence de base invisible.
- **sévérité** : 2
- **fréquence** : 4
- **confiance** : haute
- **correctif proposé** : mettre en cache `full_size` sur `(viewer_id, frame, format)`.
- **test de non-régression** : test asserting que `viewer_full_size` n'est pas recalculé
  quand `(viewer, frame, format)` sont inchangés.

---

### UX-LOOP-18 — Les textures de carte 3D sont mises en cache par pane et ré-uploadées via une nouvelle `TextureId` à chaque changement de frame

- **parcours** : J-CARD3D, J-TL (scrub avec un pane 3D), J-PLAY avec un pane 3D
- **symptôme** : en lecture, le pane 3D saccade ; en scrubbing, il accuse un retard sur le
  Viewer.
- **preuve** :
  - `src/ui/viewport3d.rs:213` — `textures: HashMap<(NodeId, i32), egui::TextureHandle>`
    (un cache **par pane**, dans `Viewport3D`)
  - `src/ui/viewport3d.rs:1947-1974`
    ```rust
    fn texture_for(state: &mut Viewport3D, ctx: &egui::Context, scene: &SceneFrame<'_>,
                   src: NodeId, frame: i32) -> egui::TextureHandle {
        let key = (src, frame);
        if let Some(tex) = state.textures.get(&key) { return tex.clone(); }
        …
        let small = downscale(img, MAX_TEXTURE_SIZE);
        let data = small.to_rgba8_display(0.0, 0, scene.encode);
        let ci = egui::ColorImage::from_rgba_unmultiplied([small.w, small.h], &data);
        let tex = ctx.load_texture(format!("viewport3d_{src}"), ci, egui::TextureOptions::LINEAR);
        // Only keep the current frame's textures; …
        state.textures.retain(|(_, f), _| *f == frame);
        state.textures.insert(key, tex.clone());
        tex
    }
    ```
  - `src/ui/viewport3d.rs:37` — `const MAX_TEXTURE_SIZE: usize = 512;`
  - `src/ui/viewport3d.rs:1978-1987` — `downscale` fait `img.clone()` quand l'image tient
    sous 512 px
  - `epaint-0.29.1/src/textures.rs:31-45` — `alloc` crée toujours une **nouvelle**
    `TextureId` (`self.next_id += 1`), jamais de réutilisation par nom
  - `src/app.rs:4502-4505` — la disposition est propagée à tous les `viewport3ds`, mais pas
    les textures
- **travail bloquant** : par changement de frame et par pane 3D : `img.clone()` (clone
  profond de l'image f32 si elle tient sous 512 px) ou `img.resized(...)`, puis
  `to_rgba8_display` + `ColorImage` + allocation d'une nouvelle texture GPU.
- **coût par frame** : en lecture, une allocation/libération de texture GPU par frame et
  par pane 3D, plus le clone d'image. `to_rgba8_display` est parallélisé.
- **hypothèse** : la clé `(src, frame)` est correcte pour borner le cache, mais le cache
  est dupliqué par pane : avec 4 panes 3D, la même plaque est uploadée 4 fois. Et
  `downscale` retourne un clone complet quand l'image est déjà petite, ce qui est le cas
  en proxy.
- **mesure** : projet avec 1 Card 3D texturé, 4 panes en mode 3D, lecture à 24 fps. Mesurer
  le frame time et compter les appels à `ctx.load_texture` par seconde. Attendu : ~24 par
  pane. `mesure : à instrumenter`.
- **feedback** : l'image du pane 3D suit la frame, avec un léger retard sur le Viewer.
- **friction cognitive** : l'utilisateur ne comprend pas pourquoi la vue 3D est plus lente
  que le Viewer.
- **sévérité** : 3
- **fréquence** : 3
- **confiance** : haute
- **correctif proposé** : mutualiser le cache de textures entre les panes (un seul
  `HashMap` dans `SlateApp`) ; éviter le `img.clone()` dans `downscale` (travailler par
  référence) ; réutiliser la texture par `TextureHandle::set` au lieu de `load_texture`.
- **test de non-régression** : test asserting que 4 panes 3D partageant la même source ne
  produisent qu'un seul appel à `load_texture` par frame ; test sur `downscale` asserting
  qu'aucun clone n'est fait quand l'image tient sous `MAX_TEXTURE_SIZE`.

---

### UX-LOOP-19 — `ctx.load_texture` alloue une nouvelle texture GPU à chaque appel : churn d'allocations pour les vignettes à chaque rebuild

- **parcours** : J-PARAM, J-DRAG (release), J-PLAY, J-CARD3D
- **symptôme** : saccades en lecture et à chaque rebuild, même sur de petits projets.
- **preuve** :
  - `src/app.rs:1816` — `self.thumbs.clear();`
  - `src/app.rs:1837-1842`
    ```rust
    let t = ctx.load_texture(
        format!("thumb{}", n.id),
        ci,
        egui::TextureOptions::LINEAR,
    );
    self.thumbs.insert(n.id, t);
    ```
  - `epaint-0.29.1/src/textures.rs:31-45`
    ```rust
    pub fn alloc(&mut self, name: String, image: ImageData, options: TextureOptions) -> TextureId {
        let id = TextureId::Managed(self.next_id);
        self.next_id += 1;
        self.metas.entry(id).or_insert_with(|| TextureMeta { name, … });
        self.delta.set.push((id, ImageDelta::full(image, options)));
        id
    }
    ```
    — `alloc` ne réutilise **jamais** une texture existante par nom
  - à comparer avec `src/app.rs:1657-1663` — `refresh_texture` utilise correctement
    `t.set(ci, …)`
- **travail bloquant** : par vignette et par rebuild : `format!` d'un nom, `alloc` d'une
  `TextureId`, `ImageDelta::full`, et libération de la texture précédente (`thumbs.clear()`
  fait tomber `retain_count` à 0).
- **coût par frame** : N_sources allocations + N_sources libérations de textures GPU par
  rebuild. En lecture : N par frame.
- **hypothèse** : `ctx.load_texture` est utilisé comme un « set », alors que c'est un
  « alloc ». Le nom `format!("thumb{}", n.id)` suggère que l'auteur croyait à une
  réutilisation par nom.
- **mesure** : projet avec 6 FileIn, lecture à 24 fps. Compter les `TextureId` allouées par
  seconde via `ctx.tex_manager().num_allocated()` (ou un compteur dans `alloc`).
  Attendu : ~144 par seconde. `mesure : à instrumenter`.
- **feedback** : aucun.
- **friction cognitive** : aucune — c'est un coût invisible.
- **sévérité** : 3
- **fréquence** : 4
- **confiance** : haute
- **correctif proposé** : conserver les `TextureHandle` dans `self.thumbs` et les mettre à
  jour avec `TextureHandle::set` ; ne pas faire `thumbs.clear()` ; ne réallouer que si la
  vignette n'existe pas encore ou si sa taille change.
- **test de non-régression** : test asserting que `ctx.tex_manager().num_allocated()` reste
  constant sur 100 rebuilds consécutifs avec le même jeu de vignettes.

---

### UX-LOOP-20 — `Render Current Frame` : rendu pleine résolution + écriture disque sur le thread UI, sans progress bar ni annulation

- **parcours** : J-RENDER (menu File → Render Current Frame)
- **symptôme** : l'application se fige au clic, sans indication de durée ni possibilité
  d'annuler.
- **preuve** :
  - `src/app.rs:5414-5443`
    ```rust
    fn render_current(&mut self) {
        let frame = self.project.current_frame;
        let out = … .find(|n| n.kind.is_output()) …;
        let Some((id, path, fmt_index)) = out else { … };
        let format = OutputFormat::from_index(fmt_index);
        let fmt = self.project.format.clone();
        if let Some(img) = self.renderer.render(&self.project.graph, id, frame, &fmt) {
            let p = frame_path(&path, frame, format);
            let display = self.display_encode();
            match engine::output::write_still_display(&img, &p, format, 0.0, &display) {
                Ok(_) => { self.status = format!("wrote {}  ({}x{}, {})", …); }
                Err(e) => self.status = format!("write failed: {}", e),
            }
        } else { self.status = "render failed".into(); }
    }
    ```
  - `src/app.rs:5429` — `self.renderer.render(...)` au format projet complet, **non gardé**
  - `src/app.rs:5434` — `write_still_display` : encodage + écriture disque
  - à comparer avec `src/app.rs:5445-5482` — `start_range` qui, lui, déporte le travail
- **travail bloquant** : rendu complet du graphe au format projet (décodage inclus) +
  encodage du fichier + écriture disque, sur le thread UI.
- **coût par frame** : un seul événement, O(pixels) + O(I/O).
- **hypothèse** : `start_range` a été déporté sur un thread (`app.rs:5482`), mais
  `render_current` est resté synchrone. Le rendu d'une seule frame est jugé « assez court »,
  alors qu'il inclut le décodage complet des plaques.
- **mesure** : projet 4K EXR, menu File → Render Current Frame, mesurer le temps entre le
  clic et le message `wrote …`. `mesure : à instrumenter`.
- **feedback** : le message `wrote <chemin> (WxH, format)` arrive après le blocage.
  Aucune progress bar, aucune annulation.
- **friction cognitive** : impossible de savoir si le rendu est en cours ou si le clic a été
  ignoré.
- **sévérité** : 3
- **fréquence** : 2
- **confiance** : haute
- **correctif proposé** : traiter `RenderCurrent` comme un `RenderRange` d'une seule frame,
  pour réutiliser le worker, la progress bar et l'annulation.
- **test de non-régression** : test d'intégration asserting que `Action::RenderCurrent`
  retourne en moins de X ms (via un `Instant` autour de `apply`) et que le fichier est écrit
  par un thread.

---

### UX-LOOP-21 — `poll_track` et `poll_range` appellent `JoinHandle::join()` sur le thread UI

- **parcours** : J-AUTOTRACK / J-TRACK (fin), J-RENDER (fin)
- **symptôme** : un micro-gel à la fin d'un job, alors que le message de fin est déjà
  affiché.
- **preuve** :
  - `src/app.rs:5314-5318`
    ```rust
    if let Some(job) = self.tracking.as_mut() {
        if let Some(h) = job.join.take() {
            let _ = h.join();
        }
    }
    ```
  - `src/app.rs:5396-5399`
    ```rust
    let handle = self.range.as_mut().and_then(|r| r.join.take());
    if let Some(h) = handle {
        let _ = h.join();
    }
    ```
  - `src/app.rs:2777-2785` — `TrackEvent::Finished` est envoyé **avant** la fin du thread
  - `src/app.rs:5555-5559` — idem pour `RenderEvent::Finished`
- **travail bloquant** : `join()` bloque le thread UI jusqu'à la fin effective du worker.
- **coût par frame** : O(1) nominal (le worker a déjà envoyé `Finished`), mais borné par la
  durée du teardown du thread.
- **hypothèse** : `join()` est appelé pour libérer proprement le thread, mais il n'est pas
  nécessaire : le `JoinHandle` peut être abandonné (`drop`), le thread se terminera seul.
  Le risque est qu'entre l'envoi de `Finished` et le retour du thread, le worker fasse
  encore du travail (libération de `Renderer`, d'`analysis_stream`, d'un processus FFmpeg).
- **mesure** : instrumenter la durée de `join()` sur un Auto Track de 200 frames et sur un
  rendu de range de 100 frames. `mesure : à instrumenter`.
- **feedback** : le message de fin est écrit avant le `join()` pour le tracker
  (`app.rs:5331-5345`) mais après pour le range (`app.rs:5402-5409`).
- **friction cognitive** : un gel de fin de job, sans cause visible.
- **sévérité** : 2
- **fréquence** : 2
- **confiance** : moyenne
- **correctif proposé** : ne pas `join()` sur le thread UI — `drop` le `JoinHandle`, ou
  faire le `join()` depuis un thread de nettoyage.
- **test de non-régression** : test asserting que `poll_track` / `poll_range` ne contiennent
  aucun appel bloquant (revue statique) ou, dynamiquement, que le temps passé dans `poll_*`
  est borné.

---

### UX-LOOP-22 — Le menu d'ajout (clic droit sur le canvas) refait `custools::scan()` et `ofx::plugin_list()` à chaque frame tant qu'il est ouvert

- **parcours** : J-CARD3D (clic droit → recherche d'un outil)
- **symptôme** : la saisie dans le champ de recherche du menu d'ajout est lente ; le menu
  « accroche » à chaque frappe.
- **preuve** :
  - `src/ui/graphview.rs:2447-2462`
    ```rust
    let ofx_rows: Vec<(String, String, String)> = crate::ofx::plugin_list()
        .into_iter()
        .filter_map(|(id, label)| { … })
        .collect();
    let custools_rows: Vec<_> = custools::scan(project_dir)
        .into_iter()
        .filter(|entry| { … })
        .map(|entry| { … })
        .collect();
    ```
  - `src/ui/graphview.rs:2212-2224` — `add_tool_menu` est appelé tant que `st.add_menu.is_some()`
  - `src/model/custools.rs:468-494`
    ```rust
    pub fn scan(project_dir: Option<&Path>) -> Vec<LibraryEntry> {
        …
        for dir in library_paths(project_dir) {
            let Ok(entries) = fs::read_dir(&dir) else { continue };
            for entry in entries.flatten() {
                …
                if let Ok(def) = CustoolDefinition::load(&path) { … }
            }
        }
    ```
  - `src/ofx/host.rs:275-287` — `plugin_list()` : `ensure_discovered()` + verrou global +
    clone de `String` par plugin
- **travail bloquant** : `fs::read_dir` de chaque dossier de la bibliothèque + lecture et
  **parse** de chaque fichier `.custools` (`CustoolDefinition::load`), plus le clonage de
  tous les identifiants et libellés OFX, à chaque frame tant que le menu est ouvert.
- **coût par frame** : O(fichiers .custools) en I/O + O(plugins OFX) en allocations, par
  frame de menu ouvert.
- **hypothèse** : la liste est filtrée par la recherche à chaque frame, ce qui est
  nécessaire, mais les sources (`scan`, `plugin_list`) sont relues au lieu d'être mises en
  cache. Le shelf a déjà un cache (`shelf.rs:163-165` : `custools_scanned`), mais pas le
  menu d'ajout.
- **mesure** : ouvrir un projet avec 20 fichiers `.custools` et 200 plugins OFX, ouvrir le
  menu d'ajout, taper 10 caractères, mesurer le frame time. `mesure : à instrumenter`.
- **feedback** : le menu s'affiche, mais chaque frappe est lente.
- **friction cognitive** : l'utilisateur croit que la recherche est cassée.
- **sévérité** : 3
- **fréquence** : 3
- **confiance** : haute
- **correctif proposé** : mettre en cache le résultat de `custools::scan` et
  `ofx::plugin_list` dans `GraphViewState`, invalidé sur changement de dossier de projet ou
  sur action explicite (« Re-scan »).
- **test de non-régression** : test asserting que `custools::scan` n'est pas appelé plus
  d'une fois tant que `add_menu` reste ouvert sans changement de projet.

---

### UX-LOOP-23 — L'onglet OFX du shelf appelle `ofx::plugin_list()` à chaque frame

- **parcours** : tous — dès que l'onglet « OFX » du shelf est affiché
- **symptôme** : latence de base permanente, sans rien toucher.
- **preuve** :
  - `src/ui/shelf.rs:200-207`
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
    ```
  - `src/ofx/host.rs:275-287` — `ensure_discovered()` + `registry().lock().unwrap()` +
    `String::clone` par plugin
  - `src/ui/shelf.rs:163-165` — le shelf a un cache pour `custools`, mais **pas** pour l'OFX
- **travail bloquant** : verrou global du registre OFX, 2 `String` alloués par plugin,
  2 `to_ascii_lowercase()` par plugin, puis un `Vec` — à chaque frame.
- **coût par frame** : O(plugins OFX) en allocations, par frame, tant que l'onglet est
  affiché. Avec 200 plugins : ~600 allocations par frame.
- **hypothèse** : `plugin_list()` est peu coûteux grâce à `ensure_discovered()`, mais il
  n'est pas mémoïsé et son résultat est reconstruit à chaque frame. Le shelf voisin a déjà
  le pattern de cache (`custools_scanned`) ; il n'a pas été appliqué à l'OFX.
- **mesure** : 200 plugins OFX installés, onglet OFX du shelf affiché, mesurer le frame
  time au repos (mouvement de souris). Comparer avec l'onglet « Tools ».
  `mesure : à instrumenter`.
- **feedback** : aucun.
- **friction cognitive** : aucune — latence de base invisible.
- **sévérité** : 2
- **fréquence** : 4
- **confiance** : haute
- **correctif proposé** : mémoïser la liste OFX dans `ShelfState` (comme `custools`), et
  filtrer sur des index pré-calculés.
- **test de non-régression** : test asserting que `ofx::plugin_list` n'est pas appelé plus
  d'une fois par session tant que le registre n'est pas invalidé.

---

### UX-LOOP-24 — Pendant un rendu de range, `range.is_some()` force un repaint à chaque frame et concurrence le worker

- **parcours** : J-RENDER (Render Range)
- **symptôme** : le rendu de range est plus lent que nécessaire, et l'interface reste
  occupée pendant tout le rendu.
- **preuve** :
  - `src/app.rs:6032-6040`
    ```rust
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
  - `src/app.rs:5380-5382` — `poll_range` appelle déjà `ctx.request_repaint()` sur chaque
    `RenderEvent::Frame`
  - `src/app.rs:5482` — le worker fait tout le rendu
- **travail bloquant** : aucun en soi, mais la boucle UI tourne à pleine vitesse et consomme
  des cœurs (layout, et `eval_graph_if` + `compile_with_aspect` si un pane 3D est ouvert —
  UX-LOOP-5) au detriment du worker.
- **coût par frame** : O(nœuds) de layout, plus O(projet) par pane 3D, à chaque frame
  pendant toute la durée du rendu.
- **hypothèse** : `self.range.is_some()` est un garde-fou pour ne pas manquer la fin du job,
  mais `poll_range` demande déjà un repaint sur chaque événement. Le repaint inconditionnel
  est redondant et transforme la boucle en busy-loop.
- **mesure** : projet avec un pane 3D, lancer un Render Range de 100 frames, mesurer le
  frame time et le débit du worker. Comparer avec `range.is_some()` retiré de la condition.
  `mesure : à instrumenter`.
- **feedback** : la progress bar de la barre de statut avance (`app.rs:3784-3791`).
- **friction cognitive** : l'utilisateur voit l'interface « occupée » alors que le rendu
  est censé être en arrière-plan.
- **sévérité** : 2
- **fréquence** : 2
- **confiance** : haute
- **correctif proposé** : remplacer le repaint inconditionnel par un
  `ctx.request_repaint_after(Duration::from_millis(100))` pendant un job, et laisser
  `poll_range` / `poll_track` demander un repaint sur événement.
- **test de non-régression** : test asserting que le nombre de frames UI par seconde pendant
  un rendu de range est borné (≤ 20).

---

### UX-LOOP-25 — Aucun feedback pendant un rebuild : le seul indice est le texte « proxy 50% » de la barre de statut

- **parcours** : J-PARAM, J-DRAG (release), J-CARD3D, J-TL
- **symptôme** : après un relâchement, l'image « se précise » 200 ms plus tard sans aucune
  explication ; l'utilisateur ne sait pas si le rendu est fini.
- **preuve** :
  - `src/app.rs:3732-3741`
    ```rust
    let quality = if self.preview_active {
        format!("proxy {}%", (self.proxy * 100.0).round() as u32)
    } else {
        "full".into()
    };
    let quality = if self.gpu_frame.is_some() {
        format!("{} · GPU", quality)
    } else {
        quality
    };
    ```
  - `src/app.rs:3773-3783` — le seul autre indicateur est `{:.1} ms` de `last_render_ms`
  - `src/app.rs:1779` — `self.preview_active = scale < 1.0;`
  - `src/app.rs:5986-5989` — la transition `Full` se fait sans aucun signal
  - `src/ui/viewer.rs:1017-1024` — `full_size` est utilisé pour le layout, donc le Viewer ne
    se redimensionne pas pendant la transition (bon choix)
- **travail bloquant** : aucun. C'est un défaut de feedback.
- **coût par frame** : nul.
- **hypothèse** : la distinction proxy/full est portée uniquement par une chaîne de
  9,5 pt dans la barre de statut, à l'opposé de l'image. Il n'existe aucun état
  « rendu en cours » : le rebuild est synchrone, donc l'UI ne peut pas afficher quoi que ce
  soit pendant qu'il tourne.
- **mesure** : test d'utilisabilité : demander à l'utilisateur de dire quand l'image est
  « finie » après un changement de paramètre. Attendu : erreur systématique.
  `mesure : à instrumenter`.
- **feedback** : absent pendant le rebuild (le thread UI est bloqué) ; minimal après.
- **friction cognitive** : l'utilisateur ne peut pas distinguer « l'image est basse
  résolution parce que je suis en train d'éditer » de « l'image est basse résolution parce
  que le rendu a échoué ».
- **sévérité** : 3
- **fréquence** : 4
- **confiance** : haute
- **correctif proposé** : afficher un liseré ou un badge « proxy » sur le Viewer lui-même
  (et non seulement dans la barre de statut), et un indicateur « rendu pleine résolution… »
  pendant les 200 ms d'attente. Rendre l'état visible dans le Node Graph (bordure des
  vignettes en proxy).
- **test de non-régression** : test d'interface asserting que `preview_active` est reflété
  par un widget dans le rectangle du Viewer, pas seulement par `status_bar`.

---

### UX-LOOP-26 — `touch_cache` / `touch_file` : recherche linéaire O(n) dans un `VecDeque` à chaque hit de cache

- **parcours** : tous les parcours avec un rendu
- **symptôme** : latence de base qui croît avec la taille du cache.
- **preuve** :
  - `src/engine/mod.rs:1823-1841`
    ```rust
    fn touch_cache(&mut self, key: CacheKey) {
        if let Some(pos) = self.cache_order.iter().position(|k| *k == key) {
            if let Some(k) = self.cache_order.remove(pos) {
                self.cache_order.push_back(k);
            }
        } else {
            self.cache_order.push_back(key);
        }
    }

    fn touch_file(&mut self, key: &str) {
        if let Some(pos) = self.files_order.iter().position(|k| k == key) { … }
        else { self.files_order.push_back(key.to_string()); }
    }
    ```
  - `src/engine/mod.rs:1901-1904` — `touch_cache` est appelé sur **chaque** hit de cache
  - `src/engine/mod.rs:2380-2381` — `touch_file` sur chaque hit de fichier
  - `src/engine/mod.rs:1179` / `1186` — `cache_order: VecDeque<CacheKey>`,
    `files_order: VecDeque<String>`
- **travail bloquant** : un scan linéaire + un `VecDeque::remove(pos)` (O(n) en décalage)
  par hit de cache.
- **coût par frame** : O(taille du cache) par hit. Avec un cache de 500 entrées et 20 hits
  par rebuild : 10 000 comparaisons + 20 décalages de 500 éléments.
- **hypothèse** : la LRU est implémentée avec un `VecDeque` au lieu d'un `HashMap` +
  liste chaînée ou d'un `IndexMap`. `files_order` n'est jamais vidé par `clear()`
  (`engine/mod.rs:1416-1422`), donc il croît sur toute la session.
- **mesure** : instrumenter `touch_cache` / `touch_file` avec un compteur de comparaisons
  sur un projet de 200 nodes. `mesure : à instrumenter`.
- **feedback** : aucun.
- **friction cognitive** : aucune — coût invisible.
- **sévérité** : 2
- **fréquence** : 4
- **confiance** : haute
- **correctif proposé** : remplacer `VecDeque` + `position()` par un `HashMap<CacheKey, usize>`
  avec un vecteur de génération, ou un `indexmap` ; borner `files_order` (il n'est pas
  synchronisé avec `files` après un `clear_files()` partiel).
- **test de non-régression** : test de performance sur `touch_cache` avec 10 000 entrées
  asserting un coût O(1) amorti.

---

## 4. Top 5 de la zone

Score = `sévérité × fréquence` (pondéré par la confiance). Les findings de blocage du
thread UI ou de fiabilité du geste sont remontés d'office, conformément au § 5 du cadre.

| Rang | id | Score | Titre |
|---|---|---|---|
| 1 | **UX-LOOP-1** | 25 | `MouseMoved` n'est pas filtré : clone complet du projet + 2 sérialisations JSON à chaque frame de mouvement de souris |
| 2 | **UX-LOOP-2** | 20 | `rebuild()` vide le cache de rendu et ré-évalue tout le graphe, deux fois par édition |
| 3 | **UX-LOOP-5** | 20 | `scene_viewport()` s'exécute à chaque frame sans gate : clone complet du graphe + compilation de scène, par pane |
| 4 | **UX-LOOP-3** | 16 | `rebuild()` fait le rendu CPU complet **et** la marche GPU |
| 5 | **UX-LOOP-7** | 15 | `crash::trace()` écrit et flushe un fichier sur le disque à chaque rebuild |

### Pourquoi cet ordre

1. **UX-LOOP-1** est le seul finding qui dégrade **toutes** les zones et **tous** les
   parcours, sans aucune action de l'utilisateur : il suffit de bouger la souris. Il
   explique directement le symptôme « on a souvent l'impression que le logiciel ne réagit
   pas ». Le commentaire `app.rs:5928-5930` montre que le coût était connu et supposé
   corrigé ; le filtre est incomplet.
2. **UX-LOOP-2** est le pic de latence au relâchement de chaque geste, et il est payé deux
   fois (proxy puis full). Il rend le « release » d'un slider ou d'un drag visiblement
   hésitant.
3. **UX-LOOP-5** est permanent dès qu'un pane 3D est ouvert — le point d'entrée J-CARD3D
   signalé par l'utilisateur. Quatre panes 3D multiplient le coût par quatre.
4. **UX-LOOP-3** rend le réglage « GPU Preview » trompeur et double le travail de rendu.
5. **UX-LOOP-7** est une écriture disque par frame en lecture, sur le thread UI, en
   contradiction explicite avec la documentation du module (`crash.rs:99-100`).

### Mentions honorables (promues au titre de la fiabilité du geste)

- **UX-LOOP-10** (score 12) — un éditeur de renommage ouvert fige le Viewer, bloque
  l'autosave et fait tourner la boucle à pleine vitesse. Promu car c'est un gel franc et
  reproductible.
- **UX-LOOP-9** (score 12) — l'autosave est silencieusement suspendu pendant toute session
  d'édition continue. Promu car c'est un risque de perte de travail.
- **UX-LOOP-11** (score 8) — le tracker écrase silencieusement les modifications faites
  pendant l'analyse. Promu pour la même raison.
- **UX-LOOP-6** (score 8) — les chemins de rendu 3D / autotrack / Render Current ne sont
  pas sous `render_guarded` : une panic tue la session.

### Répartition par sévérité

| Sévérité | Nombre | ids |
|---|---|---|
| 5 | 2 | UX-LOOP-1, UX-LOOP-2 |
| 4 | 8 | UX-LOOP-3, 5, 6, 9, 10, 11, 12, 14 |
| 3 | 11 | UX-LOOP-4, 7, 8, 13, 15, 16, 18, 19, 20, 22, 25 |
| 2 | 5 | UX-LOOP-17, 21, 23, 24, 26 |
| 1 | 0 | — |
| **Total** | **26** | |

Confiance : 22 haute, 4 moyenne (UX-LOOP-9, 14, 21, et 6 sur la fréquence).

### À instrumenter en priorité

Aucun finding ne repose sur un chiffre mesuré. Les mesures les plus rentables à mettre en
place en premier :

1. Compteur + durée dans `SlateApp::snapshot()`, `edit_signature()` et
   `EditSnapshot::signature()` (UX-LOOP-1, 8).
2. `last_render_ms` déjà disponible (`app.rs:1847`) — l'exploiter par frame et par mode
   (Preview / Full) plutôt que de l'afficher seulement dans la barre de statut
   (UX-LOOP-2, 3, 4, 14).
3. Compteurs d'appels sur `Renderer::eval`, `load_image_scaled`, `image::image_dimensions`,
   `Image::resized` (UX-LOOP-14, 15).
4. Compteur d'appels sur `engine::scene::compile_with_aspect` et `script::eval_graph_if`
   (UX-LOOP-5).
5. Compteur d'allocations de `TextureId` via `ctx.tex_manager().num_allocated()`
   (UX-LOOP-18, 19).
6. Compteur d'écritures dans `crash.rs` (UX-LOOP-7).

---

## Annexe A — Vérifications faites, non retenues comme findings

- **`Graph::node()` est un scan linéaire O(n)** (`src/model/graph.rs:342-344`), appelé
  depuis `eval_graph_if` (`src/script.rs:1768`), `scene::compile::walk`
  (`src/engine/scene/compile.rs:661`) et `active_viewer()` (`src/app.rs:1527-1544`).
  Sur des graphes de 100–300 nœuds, le coût est négligeable devant les clones ; pas de
  finding isolé.
- **`self.image.clone()`** (`src/app.rs:1651`) est un clone d'`Arc<Image>` — incrément de
  compteur, pas de copie. Correct.
- **`ocio::config_for`** (`src/engine/ocio/mod.rs:550-564`) est mis en cache. Correct.
- **`Self::thumbs` est bien lu** par le Node Graph (`src/ui/graphview.rs:1965`). Pas de
  vignette orpheline.
- **Le proxy modifiable depuis le menu** met bien `dirty = true` (`src/app.rs:3598`).
  Correct.
- **`rebuild_request` n'est pas appelé pendant un geste avec `dirty`** — le `Deferred`
  conserve bien l'invalidation via `deferred_rebuild` (`src/app.rs:5976-5977`). Correct.
- **`trim_cache`** (`src/engine/mod.rs:1843-1852`) s'exécute sur le thread UI mais en O(1)
  amorti par éviction ; pas de finding isolé (couvert par UX-LOOP-14 pour `trim_files`).
- **Le pixel probe du survol** (`src/ui/viewer.rs:1991-2011`) est un `pixel_at` unique.
  Correct.
- **`params::reset_flash_strength`** (`src/ui/params.rs:66-76`) demande un repaint pendant
  une animation bornée (`RESET_FLASH_SECONDS`). Correct.
- **Le gate `busy` de l'autosave** (`src/app.rs:5826-5834`) évite correctement la collision
  avec un geste, la lecture et les jobs. Seuls `preview_active` (UX-LOOP-9) et
  `graph.is_interacting()` (UX-LOOP-10) sont problématiques.
- **`Action::NewProject`** annule le tracker (`src/app.rs:3286-3288`) mais pas le rendu de
  range. Risque de confusion, hors périmètre de cet audit (robustesse des jobs).

## Annexe B — Chaîne `rebuild_request` complète, pour référence

`src/app.rs:1101-1117`

```rust
fn rebuild_request(
    dirty: bool,
    deferred: bool,
    full_pending: bool,
    interacting: bool,
    elapsed: Duration,
) -> RebuildRequest {
    if interacting {
        if dirty || deferred { RebuildRequest::Deferred } else { RebuildRequest::None }
    } else if dirty || deferred {
        RebuildRequest::Preview
    } else if full_pending && elapsed >= FULL_REBUILD_DELAY {
        RebuildRequest::Full
    } else {
        RebuildRequest::None
    }
}
```

`src/app.rs:5964-5991`

```rust
match rebuild_request(
    self.dirty,
    self.deferred_rebuild,
    self.full_pending,
    continuous_interaction,
    self.last_change.elapsed(),
) {
    RebuildRequest::Deferred => {
        if self.dirty {
            self.last_change = Instant::now();
            self.full_pending = self.proxy < 1.0;
        }
        self.deferred_rebuild = true;
        self.dirty = false;
    }
    RebuildRequest::Preview => {
        self.deferred_rebuild = false;
        self.last_change = Instant::now();
        self.full_pending = self.proxy < 1.0;
        self.rebuild(ctx, self.proxy);
        self.dirty = false;
    }
    RebuildRequest::Full => {
        self.full_pending = false;
        self.rebuild(ctx, 1.0);
    }
    RebuildRequest::None => {}
}
```

## Annexe C — Sources tierces lues pour tracer les événements

| Fichier | Ligne | Fait établi |
|---|---|---|
| `egui-0.29.1/src/data/input.rs` | 432, 438 | `PointerMoved(Pos2)` et `MouseMoved(Vec2)` sont deux variantes distinctes |
| `egui-winit-0.29.1/src/lib.rs` | 523-528 | `on_mouse_motion` pousse `egui::Event::MouseMoved` |
| `eframe-0.29.1/src/native/glow_integration.rs` | 426-439 | `DeviceEvent::MouseMotion` → `on_mouse_motion` + `EventResult::RepaintNext` |
| `winit-0.30.13/src/platform_impl/windows/raw_input.rs` | 133-164 | raw input souris enregistré, `DeviceEvents::WhenFocused` par défaut |
| `winit-0.30.13/src/platform_impl/windows/event_loop.rs` | 208-211, 2525-2529, 2559-2592 | `WM_INPUT` → `handle_raw_input` → `DeviceEvent::MouseMotion` |
| `epaint-0.29.1/src/textures.rs` | 31-45 | `TextureManager::alloc` crée toujours une nouvelle `TextureId` |
| `egui-0.29.1/src/context.rs` | 2034-2053 | `load_texture` → `alloc` (pas de réutilisation par nom) |
