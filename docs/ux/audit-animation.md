# Audit UX — Zone Animation (Dope Sheet + Graph Editor)

Date : 2026-12-06
Périmètre : `src/ui/anim.rs` (2850 l.), contexte `src/ui/mod.rs`, `src/app.rs`,
`src/model/anim.rs`, `src/model/param.rs`, `src/model/graph.rs`.
Statut : **lecture seule**. Aucun fichier produit modifié.
Cadre : `docs/ux/UX_AUDIT_FRAMEWORK.md` (§ 3.2 pour la grille, § 5 pour le score).

Éléments **déjà livrés, non re-signalés** : `crate::util::clamp_i32` sur les drags de
clip + test `stale_clip_range_drag_does_not_panic` ; correction de l'overshoot Bezier ;
poignées d'overshoot du Curve Editor ; coalescence d'undo par geste
(`EditHistory::begin_frame` / `commit`, `app.rs:1202-1267`).

---

## 1. Vue d'ensemble des deux éditeurs

### 1.1 Disposition

Les deux éditeurs sont **un seul composant**, `anim::show` (`src/ui/anim.rs:1343`),
paramétré par `AnimState::tab` (`AnimTab::Dope` | `AnimTab::Curve`, `anim.rs:15-19`).
Il est appelé depuis deux points d'entrée, jamais les deux dans la même frame :

| Contexte | Appel | Onglet source |
|---|---|---|
| Workspace `Classic` | `app.rs:3892` (via `node_panel_contents`) | `NodeTab::Dope` / `NodeTab::Curve` |
| Workspaces alternatifs | `app.rs:4274` (via `bottom_tabs`) | `BottomTab::Dope` / `BottomTab::Graph` |

Structure horizontale commune (`anim.rs:1494-1531`) :

```
| node_w = 112 px | list_w = 150 px | track_w = reste        |
| colonne NODES   | libellés canaux | règle (22 px) + corps  |
```

- `draw_node_column` (`anim.rs:468`) : liste de **tous** les nœuds du graphe, 20 px par
  ligne, scroll vertical interne (`st.node_scroll`).
- `draw_ruler` (`anim.rs:786`) : règle en frames, graduations `step` = 1 / 5 / 10 selon
  `zoom`, plus le triangle de playhead. C'est aussi la zone de scrubbing.
- Corps : en Dope, une ligne `Row::Clip` par nœud (barre in/out) suivie des lignes
  `Row::Channel` ; en Curve, une ligne `Row::NodeHeader` par nœud suivie des
  `Row::Channel`, plus un champ `Filter` (`anim.rs:1568-1575`).
- En Curve, la zone de tracé (`plot`) est `track_left..track_left + track_w` sur toute
  la hauteur du corps (`anim.rs:1943`).

### 1.2 Ce qui s'exécute à chaque frame

`anim::show` ne possède **aucun cache de frame**. L'intégralité de la construction est
refaite à chaque appel, y compris pendant un simple survol ou pendant la lecture :

| Étape | Ligne | Nature |
|---|---|---|
| `project.format.clone()` | `anim.rs:1345` | copie de 5 scalaires (négligeable) |
| barre d'outils (≈ 20 widgets, 3 `format!`) | `anim.rs:1360-1480` | allocation de chaînes |
| `channels(project, filter)` | `anim.rs:1484` | **O(nœuds × params × composantes)**, 3-4 `String` par canal |
| filtre texte (`to_lowercase` × 2 par canal) | `anim.rs:1485-1491` | allocation |
| `animatable_nodes(project)` | `anim.rs:1492` | `String` par nœud + `any(is_animated)` |
| `rows: Vec<Row>` | `anim.rs:1543-1576` | `ch.clone()` par ligne, `any`/`filter` en O(nœuds × canaux) |
| `ensure_range` par ligne `Clip` | `anim.rs:1578-1582` | cache `st.ranges` (court-circuité) |
| `draw_ruler` | `anim.rs:1512` | O(largeur / (step × zoom)) segments |
| `show_dope` ou `show_curve` | `anim.rs:1624` / `1639` | voir ci-dessous |

`show_dope` (`anim.rs:1659`) fait **deux passes** sur `rows` : une passe de dessin
(`anim.rs:1676-1796`) et une passe d'interaction (`anim.rs:1799-1922`). `show_curve`
(`anim.rs:1927`) fait une passe d'arbre (`1947-1995`), une passe de grille
(`2032-2072`), une passe de **tessellation** (`2077-2129`), puis les interactions
(`2199-2417`).

### 1.3 Le coût dominant

Le coût par frame est gouverné par deux termes, tous deux proportionnels au nombre de
canaux visibles :

1. **Dope Sheet** — un `Param` **entier** est cloné pour chaque ligne de canal visible
   (`anim.rs:1845`). Un paramètre `Points` à N sommets et K clés représente
   `N × K` `MaskPoint` recopiés, et il est cloné une fois par canal, soit `3N` fois.
2. **Curve Editor** — chaque canal est retessellé à une densité fixe de 3 px
   (`anim.rs:2083`), chaque échantillon passant par `Param::value_at`
   (`param.rs:605`) → recherche linéaire de segment (`anim.rs:190-193`) → 24 itérations
   de dichotomie pour un segment Bezier (`anim.rs:153`) → `Value::lerp`
   (`param.rs:322`), qui **alloue un `Vec<MaskPoint>` complet** pour un paramètre
   `Points` (`param.rs:340-349`).

Un Roto à 40 sommets produit 120 canaux (`param.rs:240`). Avec une piste de 1000 px,
le Curve Editor exécute donc ≈ 120 × 334 ≈ **40 000 `value_at` par frame**, soit
≈ 40 000 allocations de `Vec` de 40 `MaskPoint` et ≈ 960 000 itérations de dichotomie.
C'est l'explication la plus plausible de la sensation de « lourdeur » rapportée.

---

## 2. Findings

### UX-ANIM-01 — Dope Sheet : clonage intégral du `Param` pour chaque ligne visible

- **parcours** : J-KEY (Dope Sheet → survol → sélection → drag de clé)
- **symptôme** : le Dope Sheet rame dès qu'un nœud expose beaucoup de canaux, même sans
  aucune interaction.
- **preuve** : `src/ui/anim.rs:1845-1846`
  ```rust
  let snapshot = param_ref(&project.graph, ch).cloned();
  let snapshot = snapshot.as_ref();
  ```
  `Param` (`src/model/param.rs:389-416`) contient `key`, `label`, `group`,
  `options: Vec<String>`, `value: Value` et `keys: Vec<Keyframe>` ; chaque `Keyframe`
  possède son propre `Value` (`src/model/anim.rs:87-99`). Pour
  `Value::Points(Vec<MaskPoint>)`, `component_count()` vaut `p.len() * 3`
  (`src/model/param.rs:240`) : le **même** `Param` est donc cloné `3N` fois par frame.
- **travail bloquant** : `Param::clone()` par ligne de canal visible, sur le thread UI,
  avant tout test d'interaction.
- **coût par frame** : O(lignes_visibles × (taille du Param)) — memcpy + `3N`
  allocations de `Vec<MaskPoint>` par paramètre `Points`.
- **hypothèse** : le clone existe pour contourner l'emprunt mutable de `project`
  pendant la passe d'interaction ; il n'est pas nécessaire car `param_ref` peut être
  réévalué après les mutations.
- **mesure** : projet avec 1 Roto de 40 sommets, 10 clés, Dope Sheet ouvert, panneau
  de 300 px de haut (15 lignes visibles). Compter les allocations par frame
  (`counting_allocator` ou `heaptrack`) et le frame time egui
  (`ctx.input(|i| i.unstable_dt)`). Attendu : ≥ 45 `Vec<MaskPoint>` de 40 éléments par
  frame. Sans instrumentation : `mesure : à instrumenter`.
- **feedback** : aucun feedback spécifique ; le symptôme est un retard global.
- **friction cognitive** : aucune (problème de performance pur).
- **sévérité** : 5
- **fréquence** : 5
- **confiance** : haute
- **correctif proposé** : remplacer le clone par une empreinte `(node, key)` et
  relire le `Param` via `param_ref` après chaque mutation ; ou ne cloner que
  `Vec<f32>` des frames de clés.
- **test de non-régression** : test unitaire asserant que le nombre d'appels à
  `Param::clone` pendant `show_dope` est nul (compteur injecté), ou test de
  performance : `show_dope` sur un Roto 40 sommets doit rester sous un budget de
  clones défini.

### UX-ANIM-02 — Curve Editor : tessellation recalculée chaque frame, sans cache

- **parcours** : J-CURVE (Graph Editor → affichage → survol → drag)
- **symptôme** : le Graph Editor est lent à chaque repaint, y compris quand rien ne
  change.
- **preuve** : `src/ui/anim.rs:2083-2090`
  ```rust
  let samples = (track_w / 3.0).max(2.0) as usize;
  let mut pts = Vec::with_capacity(samples + 1);
  for s in 0..=samples {
      let fx = track_left + s as f32 * track_w / samples as f32;
      let f = map.frame(fx);
      let v = param.value_at(f).component(ch.component);
      pts.push(Pos2::new(fx, value_to_y(v, lo, hi, plot.top(), plot.height())));
  }
  ```
  Chaque échantillon traverse `Param::value_at` (`src/model/param.rs:605-608`), qui
  appelle `value_at_with_repeat` → `value_in_range`, dont la recherche de segment est
  **linéaire** (`src/model/anim.rs:190-193`) :
  ```rust
  let mut i = 0;
  while i + 1 < keys.len() && keys[i + 1].frame <= frame { i += 1; }
  ```
  et dont un segment Bezier coûte **24 itérations de dichotomie**
  (`src/model/anim.rs:150-161`) :
  ```rust
  for _ in 0..24 {
      u = (lo + hi) * 0.5;
      if curve(u, 0) < t { lo = u; } else { hi = u; }
  }
  ```
- **travail bloquant** : `canaux × (track_w / 3)` appels à `value_at`, chacun avec
  recherche linéaire de segment, 24 itérations de dichotomie et une allocation de
  `Value` (`param.rs:322-349`).
- **coût par frame** : O(canaux × largeur/3 × (clés + 24)) + O(canaux × largeur/3)
  allocations. La densité est **fixée en pixels**, donc elle ne dépend pas de la plage
  de frames visible : zoomer sur 8 frames coûte la même chose qu'afficher 600 frames.
- **hypothèse** : la tessellation est écrite pour être exacte à chaque frame (les clés
  changent pendant un drag), sans invalidation ni cache par `(canal, scroll, zoom,
  signature des clés)`.
- **mesure** : 1 Roto 40 sommets (120 canaux), 10 clés Bezier, Curve Editor ouvert,
  piste de 1000 px, survol sans clic. Mesurer le frame time egui. Attendu : 120 × 334
  = 40 080 `value_at` par frame. `mesure : à instrumenter` pour la valeur absolue.
- **feedback** : la courbe est exacte, mais le coût est payé à chaque repaint, donc le
  survol d'une poignée devient visible comme un retard.
- **friction cognitive** : aucune.
- **sévérité** : 5
- **fréquence** : 5
- **confiance** : haute
- **correctif proposé** : mettre en cache les polylignes par canal, invalidées par un
  hash de `(frames, valeurs, interp, handles, scroll, zoom, plot)` ; remplacer la
  recherche linéaire de segment par une dichotomie ; ne pas retesseller pendant un
  simple survol.
- **test de non-régression** : test asserant que deux appels consécutifs de
  `show_curve` sans changement d'état ne recalculent pas la polyligne (compteur
  d'appels à `value_at`).

### UX-ANIM-03 — Curve Editor : la même courbe est réévaluée une fois par composante

- **parcours** : J-CURVE
- **symptôme** : le coût du Curve Editor explose sur les Rotos, proportionnellement au
  nombre de sommets.
- **preuve** : `src/ui/anim.rs:2077-2090` — la boucle `for (ci, ch) in channels.iter()`
  appelle `param.value_at(f)` pour **chaque canal**, alors que plusieurs canaux
  partagent le même `Param`. `channels()` produit un canal par composante scalaire
  (`src/ui/anim.rs:408-429`) et `Value::component_count()` vaut `p.len() * 3` pour
  `Points` (`src/model/param.rs:235-242`). `Value::lerp` reconstruit la **liste
  entière** pour `Points` (`src/model/param.rs:340-349`) :
  ```rust
  (Value::Points(a), Value::Points(b)) => Value::Points(
      (0..a.len().max(b.len()))
          .map(|i| match (a.get(i), b.get(i)) { ... })
          .collect(),
  ),
  ```
- **travail bloquant** : `3N` évaluations complètes de la même courbe pour N sommets,
  chacune allouant un `Vec<MaskPoint>` de N éléments, pour n'en extraire qu'un `f32`.
- **coût par frame** : O(3N × largeur/3 × N) — **quadratique** en le nombre de sommets.
- **hypothèse** : l'abstraction « un canal = une composante scalaire » est appliquée
  jusqu'à la tessellation, alors qu'elle ne sert qu'à l'affichage.
- **mesure** : Roto de 40 puis de 80 sommets, mêmes conditions que UX-ANIM-02. Le frame
  time doit quadrupler entre 40 et 80 sommets si l'hypothèse est vraie.
  `mesure : à instrumenter`.
- **feedback** : aucun.
- **friction cognitive** : aucune.
- **sévérité** : 5
- **fréquence** : 4
- **confiance** : haute
- **correctif proposé** : évaluer `value_at` une fois par `Param` (et non par canal),
  puis projeter les `3N` composantes depuis le même `Value` ; à terme, évaluer
  directement la composante voulue sans passer par `Value::lerp`.
- **test de non-régression** : test asserant que, pour un `Param::Points` à N sommets,
  `show_curve` appelle `value_at` au plus `largeur/3` fois par frame, et non
  `3N × largeur/3`.

### UX-ANIM-04 — `channels()` reconstruit la liste des canaux à chaque frame

- **parcours** : tous (J-KEY, J-CURVE, J-PLAY)
- **symptôme** : un coût de base incompressible à chaque repaint, proportionnel à la
  taille du graphe.
- **preuve** : `src/ui/anim.rs:1484` puis `src/ui/anim.rs:396-433`
  ```rust
  for node in &project.graph.nodes {
      for param in &node.params {
          ...
          for c in 0..components {
              let axis = param.value.component_axis(c);
              ...
              let label = if matches!(param.value, Value::Points(_)) {
                  format!("{} {}", param.label, param.value.component_name(c))
              } else if components > 1 {
                  format!("{} · {}", param.label, param.value.component_name(c))
              } else { param.label.clone() };
              out.push(Channel {
                  node: node.id,
                  node_name: node.name.clone(),
                  key: param.key.clone(),
                  label, color: ..., component: c,
              });
  ```
  `component_name` alloue lui-même une `String`
  (`src/model/param.rs:261-272`, `format!("P{} {}", i / 3 + 1, ...)`), donc 2
  allocations par canal étiqueté. `node_name.clone()` et `param.key.clone()` en
  ajoutent 2.
- **travail bloquant** : parcours de **tous** les nœuds et de **tous** leurs paramètres,
  avec 3-4 allocations de `String` par canal produit.
- **coût par frame** : O(nœuds × params × composantes) + O(canaux) allocations.
- **hypothèse** : la liste n'est jamais mise en cache car son contenu dépend de
  `project.selected` et de `st.component_filter`, deux champs mutables.
- **mesure** : graphe de 50 nœuds, un Roto 40 sommets sélectionné → 120 canaux.
  Compter les allocations par frame. Attendu : ≈ 480 `String`.
  `mesure : à instrumenter`.
- **feedback** : aucun.
- **friction cognitive** : aucune.
- **sévérité** : 3
- **fréquence** : 5
- **confiance** : haute
- **correctif proposé** : cacher `Vec<Channel>` dans `AnimState` avec une clé
  d'invalidation `(selected, component_filter, curve_filter, version du graphe)` ;
  stocker des `Arc<str>` ou des index plutôt que des `String` clonées.
- **test de non-régression** : test asserant que `channels()` n'est pas réappelé quand
  `(selected, filter, graphe)` est inchangé entre deux frames.

### UX-ANIM-05 — `animatable_nodes()` et `rows` reconstruits à chaque frame

- **parcours** : tous
- **symptôme** : coût de base répété, plus une latence quand on change de nœud.
- **preuve** : `src/ui/anim.rs:1492` + `src/ui/anim.rs:444-455`
  ```rust
  .map(|n| NodeEntry { id: n.id, name: n.name.clone(),
                      animated: n.params.iter().any(|p| p.is_animated()) })
  ```
  puis `src/ui/anim.rs:1544-1557`
  ```rust
  for node in &nodes {
      let has_channels = channels.iter().any(|c| c.node == node.id);
      if !has_channels && Some(node.id) != project.selected
          && !st.ranges.contains_key(&node.id) { continue; }
      rows.push(Row::Clip(node.id, node.name.clone()));
      for ch in channels.iter().filter(|c| c.node == node.id) {
          rows.push(Row::Channel(ch.clone()));
      }
  }
  ```
- **travail bloquant** : un `String` par nœud, un `any` + un `filter` en
  O(nœuds × canaux) chacun, et un `Channel::clone()` (2 `String`) par ligne.
- **coût par frame** : O(nœuds × canaux) comparaisons + O(nœuds + lignes) allocations.
- **hypothèse** : `rows` est construit avant le rendu pour permettre le scroll, sans
  realising qu'il est reconstructible à partir d'un index.
- **mesure** : 50 nœuds, 120 canaux. `mesure : à instrumenter`.
- **feedback** : aucun.
- **friction cognitive** : aucune.
- **sévérité** : 3
- **fréquence** : 5
- **confiance** : haute
- **correctif proposé** : indexer les canaux par `NodeId` une fois par frame
  (`HashMap<NodeId, Vec<usize>>`) et ne cloner que les lignes visibles.
- **test de non-régression** : test de complexité asserant que la construction de
  `rows` reste O(canaux) et non O(nœuds × canaux) pour 50 nœuds.

### UX-ANIM-06 — `value_range()` recalculé pour chaque canal à chaque frame

- **parcours** : J-CURVE
- **symptôme** : le Graph Editor coûte cher même quand aucune courbe n'est visible.
- **preuve** : `src/ui/anim.rs:2079` (par canal) et `src/ui/anim.rs:2019-2028`
  (pour le canal sélectionné) appellent tous deux `value_range`
  (`src/ui/anim.rs:619-676`), qui parcourt **toutes** les clés, puis toutes les paires
  adjacentes :
  ```rust
  for k in &param.keys { let v = k.value.component(component); ... }
  for pair in param.keys.windows(2) {
      let (a, b) = (&pair[0], &pair[1]);
      if a.interp != Interp::Bezier { continue; }
      ...
  }
  ```
- **travail bloquant** : deux parcours complets des clés par canal et par frame, plus
  un parcours dédié au canal sélectionné.
- **coût par frame** : O(canaux × clés).
- **hypothèse** : la plage verticale est dérivée des clés à chaque frame pour rester
  exacte pendant un drag, sans cache.
- **mesure** : Roto 40 sommets, 50 clés → 120 canaux × 50 clés × 2 parcours.
  `mesure : à instrumenter`.
- **feedback** : aucun.
- **friction cognitive** : aucune.
- **sévérité** : 3
- **fréquence** : 5
- **confiance** : haute
- **correctif proposé** : cacher `(lo, hi)` par canal dans `AnimState`, invalidé quand
  les clés changent ; mutualiser le calcul entre `automatic_values` et la boucle de
  tessellation.
- **test de non-régression** : test asserant que `value_range` n'est pas réappelé pour
  un canal dont les clés sont inchangées entre deux frames.

### UX-ANIM-07 — `is_key_selected()` est linéaire : coût quadratique avec la sélection

- **parcours** : J-CURVE (marquee), J-KEY
- **symptôme** : après un « tout sélectionner » (A) ou une grande marquee, l'affichage
  ralentit nettement.
- **preuve** : `src/ui/anim.rs:261-270`
  ```rust
  pub fn is_key_selected(&self, node: NodeId, key: &str, index: usize, component: usize) -> bool {
      if self.selected_keys.iter().any(|sel| {
          sel.node == node && sel.key == key && sel.index == index && sel.component == component
      }) { return true; }
      ...
  ```
  appelé pour **chaque clé dessinée** : `src/ui/anim.rs:1790` (Dope) et
  `src/ui/anim.rs:2121` (Curve).
- **travail bloquant** : un balayage complet de `selected_keys` (avec comparaison de
  `String`) pour chaque clé visible.
- **coût par frame** : O(clés_visibles × |selected_keys|) — quadratique.
- **hypothèse** : `selected_keys` est un `Vec` (`src/ui/anim.rs:55`) jamais indexé.
- **mesure** : 120 canaux × 50 clés, `A` pour tout sélectionner (6000 clés), puis
  mesurer le frame time avant/après. Attendu : ≈ 6000 × 6000 / 2 comparaisons par
  frame dans le pire cas. `mesure : à instrumenter`.
- **feedback** : la sélection est visible (clés blanches) mais son coût est immédiat.
- **friction cognitive** : aucune.
- **sévérité** : 4
- **fréquence** : 4
- **confiance** : haute
- **correctif proposé** : indexer `selected_keys` dans un `HashSet<(NodeId, &str, usize,
  usize)>` construit une fois par frame, ou tester d'abord `selected`/`active_key`
  avant le balayage.
- **test de non-régression** : test de performance : `is_key_selected` sur 6000 clés
  sélectionnées doit rester sous un budget de temps linéaire.

### UX-ANIM-08 — Marquee : la sélection entière est reconstruite à chaque frame

- **parcours** : J-CURVE (marquee)
- **symptôme** : le rectangle de sélection saccade sur les projets chargés.
- **preuve** : `src/ui/anim.rs:2351-2363`
  ```rust
  if marquee_active {
      if let (Some(start), Some(px)) = (st.marquee_start, resp.interact_pointer_pos()) {
          let rect = Rect::from_two_pos(start, px);
          st.marquee_rect = Some(rect);
          st.set_selected_keys(keys_in_marquee(project, channels, map, plot, rect, st.value_view));
      }
  ```
  `keys_in_marquee` (`src/ui/anim.rs:748-783`) parcourt **tous** les canaux et
  **toutes** les clés sans élimination par la plage horizontale visible, appelle
  `value_range` par canal (`src/ui/anim.rs:761`), et clone une `String` par clé
  touchée. `set_selected_keys` (`src/ui/anim.rs:152-164`) remplace le `Vec` complet et
  reclone `first.key`.
- **travail bloquant** : O(canaux × clés) + O(canaux) `value_range` + O(sélection)
  allocations, à chaque frame de drag.
- **coût par frame** : O(canaux × clés) + allocations.
- **hypothèse** : la sélection est recalculée plutôt que mise à jour
  incrémentalement, et aucune élimination par `map.x` n'est faite (contrairement à
  `hovered_from`, qui élimine bien, `src/ui/anim.rs:2842`).
- **mesure** : Roto 40 sommets, 50 clés, marquee glissée sur 300 px.
  `mesure : à instrumenter`.
- **feedback** : le rectangle et la surbrillance sont présents, mais le frame time
  pendant le geste est le symptôme.
- **friction cognitive** : aucune.
- **sévérité** : 4
- **fréquence** : 3
- **confiance** : haute
- **correctif proposé** : élimination par plage horizontale avant le test de distance,
  réutilisation d'un `Vec` de travail, `HashSet` pour l'appartenance.
- **test de non-régression** : test asserant que `keys_in_marquee` n'examine pas les
  clés dont `map.x(frame)` est hors de `marquee` élargie.

### UX-ANIM-09 — `param_ref` / `param_mut` : recherche linéaire de nœud puis de paramètre

- **parcours** : tous
- **symptôme** : coût multiplié par le nombre de canaux, invisible mais constant.
- **preuve** : `src/model/graph.rs:342-347`
  ```rust
  pub fn node(&self, id: NodeId) -> Option<&Node> { self.nodes.iter().find(|n| n.id == id) }
  ```
  et `src/model/graph.rs:163-166`
  ```rust
  pub fn param(&self, key: &str) -> Option<&Param> {
      let key = Self::canonical_param_key(key);
      self.params.iter().find(|p| p.key == key)
  }
  ```
  Appelé par canal et par frame : `src/ui/anim.rs:1767`, `1845`, `2078`, `2133`,
  `2178`, `2230`, et deux fois dans `key_context_menu` (`src/ui/anim.rs:1049-1052`).
- **travail bloquant** : O(nœuds) + O(params) comparaisons de `String` par appel.
- **coût par frame** : O(canaux × (nœuds + params)).
- **hypothèse** : `Graph` n'a pas d'index `NodeId → position` ; chaque accès est une
  recherche.
- **mesure** : 50 nœuds × 40 params × 120 canaux ≈ 120 × 90 comparaisons par frame,
  plus les appels de `key_context_menu`. `mesure : à instrumenter`.
- **feedback** : aucun.
- **friction cognitive** : aucune.
- **sévérité** : 3
- **fréquence** : 5
- **confiance** : haute
- **correctif proposé** : mettre en cache la paire `(index nœud, index param)` dans
  `Channel` lors de la construction de `channels()`.
- **test de non-régression** : test asserant que `show_dope` / `show_curve` n'appellent
  pas `Graph::node` plus d'une fois par canal et par frame.

### UX-ANIM-10 — Dope Sheet : les traits de liaison entre clés ne sont pas éliminés

- **parcours** : J-KEY
- **symptôme** : le Dope Sheet ralentit sur les canaux très fournis, même hors écran.
- **preuve** : `src/ui/anim.rs:1769-1784`
  ```rust
  if param.keys.len() > 1 {
      let mut from_x = map.x(param.keys[0].frame);
      for key in param.keys.iter().skip(1) {
          let to_x = map.x(key.frame);
          p.line_segment([Pos2::new(from_x, cy), Pos2::new(to_x, cy)], Stroke::new(...));
          from_x = to_x;
      }
  }
  ```
  Aucune élimination par `track_left` / `body_rect.right()`, contrairement aux marqueurs
  de clés qui sont bien éliminés (`src/ui/anim.rs:1787-1789`).
- **travail bloquant** : un `line_segment` par paire de clés, pour chaque ligne visible.
- **coût par frame** : O(lignes_visibles × clés) segments, indépendamment du zoom.
- **hypothèse** : la boucle a été écrite avant l'ajout de l'élimination des marqueurs.
- **mesure** : un canal de 500 clés, zoom 1 px/frame, 15 lignes visibles → 7 485
  segments par frame. `mesure : à instrumenter`.
- **feedback** : aucun.
- **friction cognitive** : aucune.
- **sévérité** : 3
- **fréquence** : 4
- **confiance** : haute
- **correctif proposé** : ne tracer que les segments qui intersectent la fenêtre, ou
  les fusionner en un seul segment continu par ligne.
- **test de non-régression** : test asserant que le nombre de `line_segment` émis est
  borné par la largeur visible et non par le nombre de clés.

### UX-ANIM-11 — Curve Editor : le `Param` sélectionné est cloné à chaque frame

- **parcours** : J-CURVE
- **symptôme** : le Graph Editor coûte cher même avec un seul canal, si ce canal est
  un `Points`.
- **preuve** : `src/ui/anim.rs:2230-2234`
  ```rust
  let Some((sel_param, _)) = (project.graph.node(sel.node).and_then(|n| n.param(&sel.key)))
      .map(|pa| (pa.clone(), ()))
  else { return changed; };
  ```
- **travail bloquant** : un `Param::clone()` complet par frame, sur le thread UI.
- **coût par frame** : O(taille du Param) — pour un `Points` à N sommets et K clés,
  N × K `MaskPoint`.
- **hypothèse** : même contrainte d'emprunt que UX-ANIM-01, contourné par un clone.
- **mesure** : Roto 40 sommets, 10 clés → 400 `MaskPoint` copiés par frame.
  `mesure : à instrumenter`.
- **feedback** : aucun.
- **friction cognitive** : aucune.
- **sévérité** : 3
- **fréquence** : 5
- **confiance** : haute
- **correctif proposé** : ne cloner que les champs réellement lus (`keys: Vec<(f32,
  Value)>` minimal, ou uniquement `(frame, component)`).
- **test de non-régression** : test asserant l'absence de `Param::clone` dans
  `show_curve`.

### UX-ANIM-12 — Allocations de chaînes par frame dans le rendu

- **parcours** : tous
- **symptôme** : pression constante sur l'allocateur pendant le survol.
- **preuve** :
  - `src/ui/anim.rs:827` — `format!("{}", f)` par graduation majeure de la règle ;
  - `src/ui/anim.rs:1725` — `format!("{} → {}", range.0, range.1)` par barre de clip ;
  - `src/ui/anim.rs:1733` — `format!("▾ {}", name)` par ligne de clip ;
  - `src/ui/anim.rs:1959` — `format!("▾ {}", name)` par en-tête de nœud ;
  - `src/ui/anim.rs:2051` — `format!("{:.3}", v)` × 9 par frame (graduations de valeur) ;
  - `src/ui/anim.rs:2110` — `ch.label.clone()` par canal, alors que `p.text` accepte
    `impl Into<WidgetText>` et pourrait emprunter.
- **travail bloquant** : allocations de `String` sur le thread UI à chaque repaint.
- **coût par frame** : O(graduations + lignes + canaux) allocations.
- **hypothèse** : `egui::Painter::text` prend une `String` par commodité ; les appelants
  ne réutilisent pas de tampon.
- **mesure** : compteur d'allocations sur une frame de `anim::show`.
  `mesure : à instrumenter`.
- **feedback** : aucun.
- **friction cognitive** : aucune.
- **sévérité** : 2
- **fréquence** : 5
- **confiance** : haute
- **correctif proposé** : réutiliser des tampons `String` dans `AnimState`, ou passer
  `&str` / `Arc<str>` quand c'est possible.
- **test de non-régression** : budget d'allocations par frame dans un test de rendu
  hors écran.

### UX-ANIM-13 — `nearest_key` est appelé pour chaque ligne visible à chaque frame

- **parcours** : J-KEY (survol)
- **symptôme** : le survol du Dope Sheet coûte proportionnellement au nombre de clés.
- **preuve** : `src/ui/anim.rs:1881-1883`
  ```rust
  let hovered_key = ui
      .input(|i| i.pointer.hover_pos())
      .and_then(|px| snapshot.and_then(|pa| nearest_key(pa, map, px.x, 10.0)));
  ```
  `nearest_key` (`src/ui/anim.rs:591-604`) parcourt **toutes** les clés avec un
  `map.x()` et un `partial_cmp` par clé.
- **travail bloquant** : un balayage complet des clés par ligne visible, par frame.
- **coût par frame** : O(lignes_visibles × clés).
- **hypothèse** : le survol est calculé pour toutes les lignes, pas seulement pour
  celle sous le pointeur.
- **mesure** : 15 lignes × 200 clés = 3 000 `map.x` par frame.
  `mesure : à instrumenter`.
- **feedback** : aucun feedback de survol n'est dessiné, donc ce travail est invisible.
- **friction cognitive** : aucune.
- **sévérité** : 3
- **fréquence** : 5
- **confiance** : haute
- **correctif proposé** : ne tester que la ligne sous le pointeur ; dichotomie sur les
  frames de clés (elles sont triées).
- **test de non-régression** : test asserant que `nearest_key` n'est appelé que pour la
  ligne survolée.

### UX-ANIM-14 — Un clone complet du projet et deux sérialisations JSON par geste

- **parcours** : J-KEY, J-CURVE (chaque clic, chaque drag, chaque raccourci)
- **symptôme** : chaque clic dans le Dope Sheet ou le Graph Editor provoque une
  saccade, même sans modification.
- **preuve** : `src/app.rs:5921-5932`
  ```rust
  let interactive = ctx.input(|i| {
      i.pointer.primary_down()
          || i.events.iter().any(|e| !matches!(e, egui::Event::PointerMoved(_)))
  });
  if interactive && self.history.open.is_none() {
      self.history.begin_frame(self.snapshot());
  }
  ```
  `snapshot()` clone **tout** le projet (`src/app.rs:1854-1860`) :
  ```rust
  EditSnapshot { project: self.project.clone(), path: self.path.clone(),
                 graph_selection: self.graph.selection.clone() }
  ```
  puis `finish_history` sérialise le projet entier en JSON
  (`src/app.rs:1927` → `src/app.rs:1134-1159`) :
  ```rust
  let current = edit_signature(&self.project, self.path.as_deref());
  self.history.commit(&current, pointer_down);
  ```
  `edit_signature` fait `serde_json::to_string` de `graph`, `format`, `render_range`,
  `colour`. Le coût est **par geste** (début + release), pas par frame de drag : les
  frames de drag sont bien court-circuitées (`src/app.rs:1923-1926`,
  `src/app.rs:1242-1245`).
- **travail bloquant** : 1 `Project::clone()` + 1 à 2 sérialisations JSON complètes
  sur le thread UI, pour **chaque** événement d'entrée, y compris un simple clic de
  sélection qui ne modifie rien.
- **coût par frame** : O(taille du projet) au premier et au dernier frame du geste.
- **hypothèse** : `interactive` est trop large — un survol, un défilement ou un
  raccourci sans effet déclenche un clone + une sérialisation pour rien. Le coût est
  significatif dès que le projet contient des `Points` et beaucoup de clés.
- **mesure** : projet avec 1 Roto 40 sommets × 20 clés + 30 nœuds. Cliquer 20 clés
  successivement dans le Dope Sheet, mesurer la latence clic → repaint. Attendu :
  20 clones + 20 sérialisations. `mesure : à instrumenter` pour la valeur absolue.
- **feedback** : la sélection est immédiate, mais le coût est payé avant.
- **friction cognitive** : aucune.
- **sévérité** : 4
- **fréquence** : 4
- **confiance** : haute
- **correctif proposé** : ne prendre un snapshot que si l'événement peut réellement
  muter le projet (filtre sur les zones d'interaction) ; remplacer `edit_signature`
  par un hash incrémental des champs éditables.
- **test de non-régression** : test asserant qu'un clic de sélection dans le Dope Sheet
  ne déclenche aucun `Project::clone`.

### UX-ANIM-15 — Les gestes d'animation invalident l'image composée, sans mise à jour visible

- **parcours** : J-KEY, J-CURVE (drag de clé, drag de poignée)
- **symptôme** : pendant un drag de clé ou de tangente, l'image du viewer ne change
  pas ; elle ne se met à jour qu'au relâchement.
- **preuve** : `src/ui/anim.rs:2299` (poignée Bezier)
  ```rust
  if let Some(pa) = param_mut(&mut project.graph, &sel) {
      set_bezier_handle(pa, ki, incoming, xf, yf);
  }
  changed = true;
  ```
  `src/ui/anim.rs:1914` et `2390` (`changed |= moved`) pour les drags de clé. `changed`
  remonte à `self.dirty = true` (`src/app.rs:3893`, `src/app.rs:4275`). Puis
  `src/app.rs:5962-5978`
  ```rust
  let pointer_down = ctx.input(|i| i.pointer.primary_down());
  let continuous_interaction = self.graph.is_interacting() || pointer_down;
  match rebuild_request(self.dirty, self.deferred_rebuild, self.full_pending,
                        continuous_interaction, self.last_change.elapsed()) {
      RebuildRequest::Deferred => { ...; self.deferred_rebuild = true; self.dirty = false; }
  ```
  et `src/app.rs:1108-1109`
  ```rust
  if interacting { if dirty || deferred { RebuildRequest::Deferred } else { RebuildRequest::None } }
  ```
- **travail bloquant** : aucun pendant le drag (le rebuild est différé), mais
  l'invalidation est posée à chaque frame.
- **coût par frame** : O(1) — le coût est dans le report de feedback, pas dans le calcul.
- **hypothèse** : le report a été introduit pour les drags du graphe et des sliders ;
  il s'applique tel quel aux drags d'animation, où l'utilisateur attend de voir la
  valeur bouger.
- **mesure** : draguer une clé de 0 à 50 px dans le Graph Editor, mesurer le délai
  entre le release et le premier frame du viewer modifié. Attendu : 1 frame après le
  release.
- **feedback** : absent pendant le geste, présent au release. La courbe et la clé
  bougent bien (feedback local), mais l'image non.
- **friction cognitive** : l'utilisateur ne peut pas juger l'effet de sa tangente
  avant de relâcher.
- **sévérité** : 3
- **fréquence** : 4
- **confiance** : haute
- **correctif proposé** : pour les drags d'animation, demander un rebuild de preview
  throttlé (une frame sur N) plutôt qu'un report complet.
- **test de non-régression** : test asserant que `rebuild_request` renvoie `Preview`
  pendant un drag de clé d'animation, et `Deferred` pendant un drag de nœud.

### UX-ANIM-16 — Le scrubbing de la règle ne met pas à jour l'image pendant le geste

- **parcours** : J-TL / J-KEY (scrubbing via la règle du Dope Sheet)
- **symptôme** : glisser le playhead dans la règle du Dope Sheet ne rafraîchit pas le
  viewer tant que le bouton est enfoncé.
- **preuve** : `src/ui/anim.rs:1512-1524`
  ```rust
  if let Some(f) = draw_ruler(ui, ruler_rect, &fmt, project.current_frame, &map, ui.id().with("ruler")) {
      if f != project.current_frame {
          project.current_frame = f;
          changed = true;
      }
  }
  ```
  Combiné à `src/app.rs:1108-1109` (cf. UX-ANIM-15) : pendant le drag,
  `continuous_interaction` vaut `true` car le pointeur principal est enfoncé, donc
  `RebuildRequest::Deferred`.
- **travail bloquant** : aucun pendant le geste ; le rebuild est reporté.
- **coût par frame** : O(1).
- **hypothèse** : la règle du Dope Sheet est traitée comme un drag d'édition continue,
  alors qu'un scrubbing de playhead est une navigation pure.
- **mesure** : glisser le playhead de la frame 0 à 300 via la règle du Dope Sheet,
  mesurer le nombre de frames où le viewer change. Attendu : 1 (au release) au lieu
  d'un par frame.
- **feedback** : le triangle de playhead bouge ; l'image non. C'est le geste le plus
  naturellement associé à « voir le résultat ».
- **friction cognitive** : incohérence avec la Timeline, dont le scrubbing est
  probablement direct.
- **sévérité** : 4
- **fréquence** : 4
- **confiance** : haute
- **correctif proposé** : distinguer un scrubbing de playhead d'une édition continue
  dans `rebuild_request` (un changement de `current_frame` sans modification de
  paramètre doit demander `Preview`).
- **test de non-régression** : test asserant que `rebuild_request(dirty = true,
  interacting = true)` renvoie `Preview` quand le seul changement est
  `project.current_frame`.

### UX-ANIM-17 — La lecture paie le coût complet de l'éditeur à chaque frame

- **parcours** : J-PLAY
- **symptôme** : lancer la lecture avec le Graph Editor ouvert fait chuter la cadence.
- **preuve** : `anim::show` est appelé inconditionnellement à chaque frame
  (`src/app.rs:3892` / `src/app.rs:4274`) et `self.playback(ctx)` est appelé après
  (`src/app.rs:6029`). Aucune des étapes de `anim.rs:1484-1654` n'est conditionnée à
  un changement d'état : `channels()`, `animatable_nodes()`, `rows`, `value_range`
  par canal, et la tessellation complète (`anim.rs:2083-2090`) sont recalculés à
  chaque frame de lecture.
- **travail bloquant** : la totalité du travail de UX-ANIM-02 à UX-ANIM-13, à chaque
  frame de lecture.
- **coût par frame** : identique à un repaint statique — donc le coût de lecture est
  `coût_éditeur + coût_rendu`.
- **hypothèse** : `anim::show` ne reçoit aucune information sur la nature de la frame ;
  il ne peut pas se contenter d'un redraw.
- **mesure** : projet de référence (Roto 40 sommets), lecture de 100 frames avec et
  sans le Curve Editor ouvert, comparer le frame time moyen.
  `mesure : à instrumenter`.
- **feedback** : la lecture reste fonctionnelle mais plus lente.
- **friction cognitive** : aucune.
- **sévérité** : 4
- **fréquence** : 3
- **confiance** : moyenne (le chemin de lecture n'a pas été tracé ligne à ligne)
- **correctif proposé** : mettre en cache les polylignes et `rows` (cf. UX-ANIM-02,
  UX-ANIM-05) ; l'avance de playhead ne doit invalider que les éléments dépendant de
  `current_frame` (étiquette de courbe `anim.rs:2101`, triangle de playhead).
- **test de non-régression** : test asserant que l'avance de `current_frame` seule ne
  déclenche pas de recalcul de polyligne.

### UX-ANIM-18 — Suppr / Retour arrière supprime le **nœud**, pas la clé sélectionnée

- **parcours** : J-KEY (Dope Sheet → clic sur une clé → Suppr)
- **symptôme** : presser Suppr après avoir sélectionné une clé détruit le nœud entier
  au lieu de supprimer la clé.
- **preuve** : `src/app.rs:1994` est le **seul** endroit où `Key::Delete` /
  `Key::Backspace` est lu dans tout `src/` (vérifié par recherche exhaustive) :
  ```rust
  i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace),
  ```
  et `src/app.rs:2037-2042`
  ```rust
  if del {
      for id in self.selected_ids() { self.delete_node(id); }
      self.graph.selection.clear();
  }
  ```
  Or les deux éditeurs **sélectionnent le nœud** dès qu'on clique une clé :
  `src/ui/anim.rs:1853-1855`
  ```rust
  st.select_key(ch.node, ch.key.clone(), key, ch.component);
  if project.selected != Some(ch.node) { project.selected = Some(ch.node); }
  ```
  idem `src/ui/anim.rs:2208-2210`, `2317-2319`, `2343-2345`.
- **travail bloquant** : `delete_node` + `dirty = true` + rebuild.
- **coût par frame** : O(1) ; le coût est la perte de données.
- **hypothèse** : aucun routeur de raccourcis ne distingue « clé d'animation
  sélectionnée » de « nœud sélectionné ».
- **mesure** : Dope Sheet, sélectionner un nœud, poser 3 clés sur `radius`, cliquer la
  clé du milieu, presser Suppr. Attendu : la clé disparaît. Observé : le nœud disparaît
  (avec ses 3 clés).
- **feedback** : `self.status = format!("deleted {}", name)` (`src/app.rs:2176`) —
  l'utilisateur est informé, mais après la perte.
- **friction cognitive** : élevé. La suppression de clé n'existe que dans le menu
  contextuel (`src/ui/anim.rs:1108`), sans raccourci clavier. L'annulation (Ctrl+Z)
  est la seule issue.
- **sévérité** : 5
- **fréquence** : 3
- **confiance** : haute
- **correctif proposé** : router Suppr vers la suppression de clé quand le pointeur est
  dans `dope_sheet_rect` / `curve_editor_rect` et qu'une clé est active ; ne retomber
  sur la suppression de nœud que sinon.
- **test de non-régression** : test asserant que Suppr avec `st.active_key = Some(i)`
  et le pointeur dans `dope_sheet_rect` supprime la clé et laisse le nœud intact.

### UX-ANIM-19 — Le double-clic du Graph Editor écrase la valeur d'une clé existante

- **parcours** : J-CURVE (double-clic pour créer une clé)
- **symptôme** : un double-clic près d'une clé existante modifie silencieusement sa
  valeur.
- **preuve** : `src/ui/anim.rs:2395-2407`
  ```rust
  if !handle_drag_active && !marquee_active && resp.double_clicked() {
      if let Some(px) = resp.interact_pointer_pos() {
          let f = map.frame(px.x).round().max(fmt.start as f32);
          let v = y_to_value(px.y, plot.top(), plot.height(), lo, hi);
          let idx = if let Some(pa) = param_mut(&mut project.graph, &sel) {
              let value = pa.value_at(f).with_component(sel.component, v);
              let interp = pa.key_interp_at(f);
              pa.set_key(f, value, interp);
  ```
  `Param::set_key` (`src/model/param.rs:651-657`) **remplace** la clé existante :
  ```rust
  if let Some(k) = self.key_at_mut(frame) { k.value = value; k.interp = interp; ... }
  ```
  et `with_component` (`src/model/param.rs:285-313`) écrit la valeur du pointeur dans
  la composante. Le Dope Sheet, lui, préserve la valeur (`src/ui/anim.rs:1861-1863`) :
  ```rust
  let v = pa.value_at(f);
  let interp = pa.key_interp_at(f);
  pa.set_key(f, v, interp);
  ```
- **travail bloquant** : `set_key` + `changed = true` + rebuild + une étape d'undo.
- **coût par frame** : O(clés) pour `key_at_mut`.
- **hypothèse** : les deux éditeurs ont divergé ; la version Curve suppose que le
  double-clic crée toujours une clé nouvelle.
- **mesure** : poser une clé à la frame 10 avec la valeur 5.0 ; double-cliquer à la
  frame 10 mais 40 px plus haut. Attendu : aucune modification. Observé : la clé vaut
  la valeur correspondant à 40 px plus haut.
- **feedback** : `changed = true` inconditionnel (`src/ui/anim.rs:2406`) — l'image se
  met à jour et l'utilisateur voit un changement qu'il n'a pas voulu.
- **friction cognitive** : élevé, et incohérent avec le Dope Sheet.
- **sévérité** : 4
- **fréquence** : 2
- **confiance** : haute
- **correctif proposé** : refuser le double-clic quand `pa.key_at(f)` existe déjà, ou
  aligner la sémantique sur celle du Dope Sheet (reposer la valeur interpolée).
- **test de non-régression** : test asserant qu'un double-clic sur une frame déjà
  clavée laisse `keys[i].value` inchangé.

### UX-ANIM-20 — Une sélection multiple ne peut pas être déplacée

- **parcours** : J-CURVE (marquee) puis drag
- **symptôme** : après une marquee ou « A », glisser déplace une seule clé ; les autres
  restent en place.
- **preuve** : Dope Sheet, `src/ui/anim.rs:1896-1899`
  ```rust
  let idx = st
      .active_key
      .filter(|&i| snapshot.map(|pa| i < pa.keys.len()).unwrap_or(false))
      .or_else(|| snapshot.and_then(|pa| nearest_key(pa, map, px.x, 10.0)));
  ```
  Curve Editor, `src/ui/anim.rs:2374-2377` : même logique avec `sel_param`. Aucune
  branche ne consulte `st.selected_keys`. De plus, chaque frame de drag appelle
  `st.select_key(...)` (`src/ui/anim.rs:1915`, `2391`), qui **remplace**
  `selected_keys` par 0 ou 1 entrée (`src/ui/anim.rs:135-144`).
- **travail bloquant** : un seul `sort_by` de clés par frame (`src/ui/anim.rs:1909`,
  `2387`).
- **coût par frame** : O(clés log) pour le tri.
- **hypothèse** : le drag n'a été écrit que pour la clé active ; `selected_keys` sert
  uniquement à l'affichage (`is_key_selected`) et au cadrage F.
- **mesure** : marquee sur 5 clés, drag de 20 frames. Attendu : 5 clés déplacées.
  Observé : 1 clé déplacée, 4 restées.
- **feedback** : la sélection multiple s'effondre visiblement au début du drag (les
  clés cessent d'être blanches) — c'est le seul signal.
- **friction cognitive** : élevé ; la surbrillance promet un geste que le code
  n'implémente pas.
- **sévérité** : 4
- **fréquence** : 3
- **confiance** : haute
- **correctif proposé** : déplacer l'ensemble de `selected_keys` par le même delta,
  avec tri et remappage des index.
- **test de non-régression** : test asserant qu'un drag après `set_selected_keys(3
  clés)` déplace les 3 clés du même delta.

### UX-ANIM-21 — Aucune sélection multiple dans le Dope Sheet

- **parcours** : J-KEY
- **symptôme** : impossible de sélectionner plusieurs clés dans le Dope Sheet, ni de
  faire une marquee.
- **preuve** : `src/ui/anim.rs:1346-1348` — le Dope Sheet **efface** explicitement la
  marquee :
  ```rust
  if st.tab == AnimTab::Dope {
      st.marquee_start = None;
      st.marquee_rect = None;
  ```
  et `src/ui/anim.rs:1848-1856` : le clic remplace toute la sélection via
  `select_key`, sans lire `i.modifiers`. `set_selected_keys`
  (`src/ui/anim.rs:152-164`) remplace également, sans mode additif. Aucune lecture de
  `shift` / `ctrl` n'existe dans `anim.rs` pour la sélection de clés.
- **travail bloquant** : aucun coût notable ; c'est une absence fonctionnelle.
- **coût par frame** : néant.
- **hypothèse** : la marquee a été implémentée uniquement pour le Curve Editor ; le
  Dope Sheet a hérité de la sélection simple.
- **mesure** : tenter une marquee dans le Dope Sheet. Attendu : sélection rectangulaire.
  Observé : rien.
- **feedback** : absence totale — l'utilisateur ne sait pas que la fonction n'existe
  pas.
- **friction cognitive** : élevé ; le Curve Editor et le Dope Sheet sont présentés
  comme deux vues du même modèle.
- **sévérité** : 3
- **fréquence** : 3
- **confiance** : haute
- **correctif proposé** : autoriser la marquee et les modificateurs additifs dans le
  Dope Sheet, en réutilisant `keys_in_marquee` avec une géométrie de ligne.
- **test de non-régression** : test asserant qu'un drag rectangle dans le Dope Sheet
  remplit `selected_keys`.

### UX-ANIM-22 — Les lignes sont identifiées par leur index, qui change avec la sélection

- **parcours** : J-KEY (clic sur une clé puis drag)
- **symptôme** : un drag de clé peut s'interrompre ou s'appliquer à une autre ligne
  quand la liste des lignes change en cours de geste.
- **preuve** : les identifiants d'interaction egui sont **basés sur l'index de ligne** :
  - `src/ui/anim.rs:1808` — `ui.interact(rect, ui.id().with(("animrow", ri)), Sense::click_and_drag())`
  - `src/ui/anim.rs:2205` — `ui.id().with(("curvechan", ri))`
  - `src/ui/anim.rs:2214` — `ui.id().with(("curvenode", ri))`

  Or le contenu de `rows` dépend de `project.selected` : `channels()`
  (`src/ui/anim.rs:396-433`) ne garde que les paramètres du nœud sélectionné, et le
  Dope Sheet filtre les nœuds sur `has_channels || Some(node.id) == project.selected ||
  st.ranges.contains_key(&node.id)` (`src/ui/anim.rs:1546-1552`). Un clic sur une ligne
  de canal **change** `project.selected` (`src/ui/anim.rs:1853-1855`) et réinitialise
  `st.row_scroll = 0.0` (`src/ui/anim.rs:1536`).
- **travail bloquant** : reconstruction de `rows` et de `channels` à la frame suivante.
- **coût par frame** : cf. UX-ANIM-04 / UX-ANIM-05.
- **hypothèse** : entre le press et le premier `dragged()`, `rows` peut changer de
  longueur et d'ordre ; l'`Id` `("animrow", ri)` désigne alors une autre ligne, et
  `resp.dragged_by()` n'est plus lu sur la bonne ligne. Le `match row` peut même
  tomber sur `Row::Clip` et ignorer le drag.
- **mesure** : sélectionner le nœud A (5 canaux) dans le Dope Sheet, cliquer une clé du
  canal 4, glisser immédiatement. Vérifier que la clé suit le pointeur jusqu'au bout.
  `mesure : à instrumenter`.
- **feedback** : le drag peut s'arrêter net, sans message.
- **friction cognitive** : élevé — un geste qui « lâche » sans raison.
- **sévérité** : 4
- **fréquence** : 3
- **confiance** : moyenne (le comportement exact d'egui sur un changement d'`Id` en
  cours de geste n'a pas été mesuré)
- **correctif proposé** : identifier les lignes par `(node, key, component)` plutôt que
  par `ri` ; stabiliser `rows` pendant un geste.
- **test de non-régression** : test d'intégration egui simulant press → changement de
  sélection → drag → release sur une ligne de canal, asserant que la clé atteint la
  position finale.

### UX-ANIM-23 — Les zones de saisie des poignées Bezier se chevauchent

- **parcours** : J-CURVE (drag de tangente)
- **symptôme** : sur un segment court, il est difficile de saisir la bonne poignée ;
  le clic peut attraper la clé ou l'autre poignée.
- **preuve** : `src/ui/anim.rs:2271-2276`
  ```rust
  for (incoming, span, hpos) in handles {
      let hrect = Rect::from_center_size(hpos, Vec2::splat(12.0));
      let hresp = ui.interact(hrect, ui.id().with(("bezier-handle", sel.node, &sel.key, ki, incoming)), Sense::click_and_drag());
      if hresp.hovered() || hresp.dragged() {
          st.handle = Some((sel.node, sel.key.clone(), ki, incoming));
      }
  ```
  Le rayon de la poignée est de 6 px (côté 12 px), alors que le rayon de saisie d'une
  clé est de 10 px (`src/ui/anim.rs:2844` : `if d <= 10.0`). Sur un segment court, la
  poignée sortante et la poignée entrante de la clé voisine sont à quelques pixels
  l'une de l'autre, et les deux `ui.interact` se chevauchent : egui donne la priorité
  au dernier enregistré, sans règle explicite.
- **travail bloquant** : 2 `ui.interact` + 2 `hovered_from` par frame.
- **coût par frame** : O(canaux × clés) pour `hovered_from`.
- **hypothèse** : aucune priorité n'est définie entre poignée et clé, et aucune
  séparation minimale n'est imposée entre les deux poignées.
- **mesure** : deux clés séparées de 8 frames, zoom 8 px/frame, poignées par défaut
  (0.35). Mesurer la distance en pixels entre les deux poignées et tenter de saisir
  la seconde. `mesure : à instrumenter`.
- **feedback** : la poignée survolée passe en blanc (`src/ui/anim.rs:2153`, `2169`),
  ce qui indique laquelle sera saisie — mais seulement après le survol.
- **friction cognitive** : moyen ; l'utilisateur doit viser.
- **sévérité** : 3
- **fréquence** : 3
- **confiance** : moyenne
- **correctif proposé** : donner la priorité aux poignées sur les clés, et choisir la
  poignée la plus proche du pointeur plutôt que la dernière enregistrée.
- **test de non-régression** : test asserant que `hovered_from` et les poignées
  désignent la même cible quand elles se chevauchent.

### UX-ANIM-24 — `st.handle` est posé au survol et jamais effacé au relâchement

- **parcours** : J-CURVE
- **symptôme** : une poignée reste affichée en « sélectionnée » (blanche) après le
  relâchement, tant qu'on ne touche pas à une autre clé.
- **preuve** : `src/ui/anim.rs:2274-2276` pose `st.handle` sur simple survol :
  ```rust
  if hresp.hovered() || hresp.dragged() {
      st.handle = Some((sel.node, sel.key.clone(), ki, incoming));
  }
  ```
  Aucune remise à `None` sur `drag_stopped`. Les seules remises à zéro sont dans
  `select_key` (`src/ui/anim.rs:147`), `set_selected_keys` (`src/ui/anim.rs:163`) et
  `clear_selected_key` (`src/ui/anim.rs:280`). `st.handle` est lu pour la
  surbrillance (`src/ui/anim.rs:2153`, `2169`).
- **travail bloquant** : négligeable.
- **coût par frame** : O(1).
- **hypothèse** : l'état de surbrillance a été conçu pour le drag, puis étendu au
  survol sans nettoyage.
- **mesure** : survoler une poignée, éloigner le pointeur, observer sa couleur.
- **feedback** : trompeur — la poignée paraît encore active.
- **friction cognitive** : faible mais présent.
- **sévérité** : 2
- **fréquence** : 3
- **confiance** : haute
- **correctif proposé** : remettre `st.handle = None` quand aucune poignée n'est
  survolée ni en cours de drag.
- **test de non-régression** : test asserant que `st.handle` est `None` après un
  `drag_stopped` sans survol.

### UX-ANIM-25 — Un seul clip peut être déplacé à la fois

- **parcours** : J-KEY (barres in/out)
- **symptôme** : impossible de déplacer plusieurs clips ensemble.
- **preuve** : `src/ui/anim.rs:82`
  ```rust
  clip_drag: Option<(NodeId, ClipZone, i32)>,
  ```
  et `src/ui/anim.rs:1828-1842`
  ```rust
  let drag = st.clip_drag;
  if let Some((did, zone, last)) = drag {
      if did == *id && resp.dragged_by(egui::PointerButton::Primary) { ... }
      if resp.drag_stopped_by(egui::PointerButton::Primary) { st.clip_drag = None; }
  }
  ```
  `clip_drag` ne contient qu'un `NodeId` ; aucune branche ne traite une collection.
- **travail bloquant** : `apply_clip_drag` → `shift_node_keys` / `trim_node_keys`, qui
  parcourent tous les paramètres du nœud et **retrient** chaque vecteur de clés
  (`src/ui/anim.rs:1204-1234`).
- **coût par frame** : O(params du nœud × clés log) par nœud déplacé.
- **hypothèse** : le drag de clip a été conçu pour un nœud unique ; la sélection
  multiple de nœuds n'a pas été branchée.
- **mesure** : sélectionner 3 nœuds, tenter de glisser leurs barres ensemble.
  Observé : une seule barre suit.
- **feedback** : la barre active change de teinte (`src/ui/anim.rs:1703-1708`), les
  autres non.
- **friction cognitive** : moyen ; aucune indication que le geste n'est pas supporté.
- **sévérité** : 3
- **fréquence** : 2
- **confiance** : haute
- **correctif proposé** : étendre `clip_drag` à une liste de `(NodeId, ClipZone, i32)`,
  ou supporter la multi-sélection de nœuds.
- **test de non-régression** : test asserant qu'un drag de corps de clip déplace les
  clés de tous les nœuds sélectionnés.

### UX-ANIM-26 — `st.ranges` est mis en cache définitivement : la barre ne suit pas les nouvelles clés

- **parcours** : J-KEY (créer une clé hors de la barre)
- **symptôme** : ajouter une clé à l'extérieur de la barre in/out ne l'élargit pas ; la
  barre ment sur l'étendue réelle de l'animation.
- **preuve** : `src/ui/anim.rs:1177-1180`
  ```rust
  fn ensure_range(st: &mut AnimState, project: &Project, id: NodeId, fmt: &Format) -> (i32, i32) {
      if let Some(range) = st.ranges.get(&id) { return *range; }
  ```
  `st.ranges` n'est écrit que dans `ensure_range` (`src/ui/anim.rs:1200`) et
  `apply_clip_drag` (`src/ui/anim.rs:1319`), et vidé uniquement par
  `reset_clip_view` (`src/ui/anim.rs:116-121`), appelé au chargement de projet et à
  l'import de média (`src/app.rs:1597`, `5621`, `5715`, `5785`). Ni `set_key`, ni
  `key_selected_channel`, ni le double-clic n'invalident l'entrée.
- **travail bloquant** : aucun.
- **coût par frame** : O(1) (le cache est justement ce qui rend le coût nul).
- **hypothèse** : le cache a été introduit pour éviter de recalculer l'étendue à chaque
  frame, sans mécanisme d'invalidation.
- **mesure** : nœud avec une barre (10, 20). Double-cliquer dans le Dope Sheet à la
  frame 200 pour créer une clé. Attendu : la barre devient (10, 200). Observé :
  (10, 20).
- **feedback** : la barre affiche `format!("{} → {}", range.0, range.1)`
  (`src/ui/anim.rs:1725`) — une information fausse, affichée en toutes lettres.
- **friction cognitive** : élevé ; l'utilisateur se fie à la barre pour juger de
  l'étendue.
- **sévérité** : 3
- **fréquence** : 3
- **confiance** : haute
- **correctif proposé** : invalider l'entrée de `st.ranges` quand le nombre ou
  l'étendue des clés du nœud change (compteur de version par nœud).
- **test de non-régression** : test asserant que `ensure_range` après `set_key` hors
  barre renvoie l'étendue incluant la nouvelle clé.

### UX-ANIM-27 — Le drag de clé du Graph Editor ne respecte pas `min`/`max` du paramètre

- **parcours** : J-CURVE (drag vertical d'une clé)
- **symptôme** : on peut glisser une clé hors de la plage déclarée du paramètre, alors
  que l'éditeur de valeur du menu contextuel l'empêche.
- **preuve** : `src/ui/anim.rs:2373` puis `2384`
  ```rust
  let v = y_to_value(px.y, plot.top(), plot.height(), lo, hi);
  ...
  k.value = old_value.with_component(sel.component, v);
  ```
  Aucune borne `param.min` / `param.max`. En comparaison,
  `src/ui/anim.rs:1015-1017` (éditeur de valeur) borne explicitement :
  ```rust
  if numeric_range { drag = drag.range(min..=max); }
  ```
  `with_component` (`src/model/param.rs:285-313`) n'applique aucune borne non plus.
- **travail bloquant** : un `sort_by` + un `position`.
- **coût par frame** : O(clés log).
- **hypothèse** : le drag vertical se fie à la plage de la vue (`lo`, `hi`), qui inclut
  l'overshoot Bezier et peut donc dépasser `param.min`/`param.max`
  (`src/ui/anim.rs:646-665`).
- **mesure** : paramètre `radius` borné 0..10 avec un overshoot qui élargit la vue à
  -2..14. Glisser une clé tout en haut. Attendu : valeur ≤ 10. Observé : jusqu'à 14.
- **feedback** : la clé sort de la plage sans avertissement.
- **friction cognitive** : incohérence entre deux chemins d'édition de la même valeur.
- **sévérité** : 3
- **fréquence** : 3
- **confiance** : haute
- **correctif proposé** : borner `v` à `param.min..=param.max` quand
  `param.has_bounded_range()`, comme le fait l'éditeur de valeur.
- **test de non-régression** : test asserant qu'un drag vertical au-delà de `param.max`
  laisse la clé à `param.max`.

### UX-ANIM-28 — Le drag de clé du Dope Sheet n'est borné qu'en bas

- **parcours** : J-KEY (drag horizontal)
- **symptôme** : une clé peut être glissée au-delà de la fin de la plage du projet.
- **preuve** : `src/ui/anim.rs:1895`
  ```rust
  let f = map.frame(px.x).round().max(fmt.start as f32);
  ```
  Seul `fmt.start` est appliqué ; `fmt.end` est ignoré. Le Curve Editor a la même
  borne (`src/ui/anim.rs:2372`), alors que `apply_clip_drag` borne bien les deux côtés
  (`src/ui/anim.rs:1295-1307`).
- **travail bloquant** : un `sort_by` par frame.
- **coût par frame** : O(clés log).
- **hypothèse** : la borne basse a été ajoutée pour un cas précis ; la borne haute a été
  oubliée.
- **mesure** : `fmt = (0, 100)`, glisser une clé à la frame 400. Attendu : 100.
  Observé : 400.
- **feedback** : la clé sort de la zone de la règle sans avertissement.
- **friction cognitive** : faible.
- **sévérité** : 2
- **fréquence** : 3
- **confiance** : haute
- **correctif proposé** : borner à `fmt.start..=fmt.end`, ou laisser déborder
  volontairement mais l'indiquer visuellement.
- **test de non-régression** : test asserant qu'un drag au-delà de `fmt.end` est borné.

### UX-ANIM-29 — Aucun aimantation (snap) et aucun modificateur pour la désactiver

- **parcours** : J-KEY, J-CURVE
- **symptôme** : il est impossible d'aligner une clé sur une autre ou sur le playhead ;
  on ne peut que viser au pixel.
- **preuve** : Dope Sheet `src/ui/anim.rs:1895` et Curve Editor
  `src/ui/anim.rs:2372` :
  ```rust
  let f = map.frame(px.x).round();
  ```
  L'arrondi à l'entier est la seule contrainte. Aucune lecture de `i.modifiers`, aucun
  test de proximité avec une autre clé ou avec `project.current_frame`.
- **travail bloquant** : aucun.
- **coût par frame** : néant.
- **hypothèse** : l'aimantation n'a jamais été implémentée ; l'arrondi entier a été
  jugé suffisant.
- **mesure** : 10 clés espacées de 7 frames, zoom 8 px/frame. Glisser une clé entre
  deux autres et mesurer la distance finale. Attendu : alignement exact sur une clé
  voisine ou sur le playhead.
- **feedback** : aucun guide visuel d'alignement.
- **friction cognitive** : élevé pour un travail de précision ; c'est un geste
  quotidien dans un outil de compositing.
- **sévérité** : 3
- **fréquence** : 4
- **confiance** : haute
- **correctif proposé** : aimantation sur les clés voisines et le playhead dans un
  rayon de N pixels, désactivable par Alt, avec un guide visuel.
- **test de non-régression** : test asserant qu'une clé glissée à moins de 4 px d'une
  autre clé s'y aligne exactement.

### UX-ANIM-30 — F au-dessus du Dope Sheet cadre le graphe de nœuds

- **parcours** : J-KEY (cadrage)
- **symptôme** : presser F dans le Dope Sheet ne cadre rien d'utile : le logiciel
  cadre les nœuds du graphe, qui n'est même pas visible.
- **preuve** : `src/ui/anim.rs:1349-1356`
  ```rust
  if st.tab == AnimTab::Dope {
      ...
      st.curve_plot_rect = Rect::NOTHING;
      st.curve_editor_rect = Rect::NOTHING;
      st.dope_sheet_rect = ui.clip_rect();
  } else { ... st.curve_editor_rect = ui.clip_rect(); }
  ```
  `src/app.rs:2008-2011`
  ```rust
  frame_curve_selection = i.key_pressed(egui::Key::F)
      && i.pointer.hover_pos().map_or(false, |p| curve_rect.contains(p)),
  ```
  `curve_rect` vaut `Rect::NOTHING` en mode Dope, donc `frame_curve_selection` est
  faux. `src/app.rs:2143-2164` — aucune branche ne traite le Dope Sheet, et l'on
  retombe sur :
  ```rust
  } else if frame_selection && self.graph.canvas.width() > 20.0 {
      let ids = self.graph.selection.clone();
      self.graph.fit_ids(&self.project.graph, &ids, self.graph.canvas);
      self.status = if ids.is_empty() { "framed all nodes".into() } else { ... };
  ```
- **travail bloquant** : `graph.fit_ids` sur le canvas du graphe.
- **coût par frame** : O(nœuds) une fois.
- **hypothèse** : il n'existe pas de `frame_dope_selection` ; `frame_selected_keys`
  n'est atteignable que par le chemin Curve.
- **mesure** : Dope Sheet ouvert, survoler la zone des clés, presser F. Attendu : cadre
  les clés. Observé : status « framed N node(s) », aucun changement visible.
- **feedback** : un message de statut qui parle de nœuds alors qu'on est dans le Dope
  Sheet — un feedback qui induit en erreur.
- **friction cognitive** : élevé ; F est le raccourci de cadrage standard.
- **sévérité** : 4
- **fréquence** : 3
- **confiance** : haute
- **correctif proposé** : ajouter une branche `frame_dope_selection` utilisant
  `dope_rect`, et cadrer horizontalement les clés sélectionnées.
- **test de non-régression** : test asserant que F avec le pointeur dans
  `dope_sheet_rect` modifie `st.zoom` / `st.scroll` et non `graph.canvas`.

### UX-ANIM-31 — « Fit » ne réinitialise pas le zoom

- **parcours** : J-ZOOM
- **symptôme** : après un zoom à 120 px/frame, « Fit » ne montre toujours que 8 frames.
- **preuve** : `src/ui/anim.rs:1398-1405`
  ```rust
  if ui.small_button("Fit").on_hover_text("Fit the frame range and reset value zoom").clicked() {
      st.scroll = fmt.start as f32;
      st.value_view = None;
  }
  ```
  `st.zoom` n'est pas touché. Le tooltip promet « Fit the frame range ».
- **travail bloquant** : aucun.
- **coût par frame** : néant.
- **hypothèse** : le bouton a été écrit pour réinitialiser le scroll et la vue
  verticale, sans considérer le zoom.
- **mesure** : zoom 120 px/frame, cliquer Fit. Attendu : toute la plage visible.
  Observé : toujours ~8 frames.
- **feedback** : le bouton ne change rien de perceptible si le scroll était déjà à
  `fmt.start`.
- **friction cognitive** : moyen ; le nom du bouton est faux.
- **sévérité** : 3
- **fréquence** : 3
- **confiance** : haute
- **correctif proposé** : calculer `st.zoom = track_w / (fmt.end - fmt.start + marge)`
  et borner à `1.0..=120.0`.
- **test de non-régression** : test asserant que Fit rend `fmt.start` et `fmt.end`
  tous deux visibles dans `body_rect`.

### UX-ANIM-32 — Aucun zoom ni panoramique vertical dans le Graph Editor

- **parcours** : J-ZOOM / J-CURVE
- **symptôme** : impossible d'agrandir une zone de valeurs ; la molette au-dessus du
  graphe fait défiler le **temps**.
- **preuve** : `src/ui/anim.rs:1589-1607`
  ```rust
  let scroll_delta = ui.input(|i| i.smooth_scroll_delta);
  if body_rect.contains(ui.input(|i| i.pointer.hover_pos().unwrap_or(Pos2::ZERO))) {
      if scroll_delta.x.abs() > 0.0 || scroll_delta.y.abs() > 0.0 {
          let span = fmt.end as f32 - fmt.start as f32 + 10.0;
          st.scroll = crate::util::clamp_f32(
              st.scroll + scroll_delta.x + scroll_delta.y * 0.5,
              fmt.start as f32 - 4.0, fmt.start as f32 + span);
          if scroll_delta.y.abs() > scroll_delta.x.abs() {
              st.row_scroll = crate::util::clamp_f32(st.row_scroll - scroll_delta.y * 0.5, 0.0, max_scroll);
          }
      }
  }
  ```
  `st.value_view` n'est écrit que par `frame_selected_keys`
  (`src/ui/anim.rs:313`) et remis à `None` par Fit (`src/ui/anim.rs:1404`) et
  `reset_clip_view` (`src/ui/anim.rs:120`). Aucune interaction molette ne modifie la
  plage verticale.
- **travail bloquant** : aucun.
- **coût par frame** : néant.
- **hypothèse** : le zoom vertical n'a jamais été implémenté ; seul le cadrage F
  existe.
- **mesure** : courbe avec des valeurs entre 9.9 et 10.1, zoom molette sur le graphe.
  Attendu : la plage verticale s'élargit. Observé : la vue horizontale défile.
- **feedback** : la molette produit un mouvement horizontal alors qu'on est dans un
  graphe — un feedback contre-intuitif.
- **friction cognitive** : élevé ; dans tous les outils de compositing, la molette
  verticale dans un graph editor zoome l'axe des valeurs.
- **sévérité** : 4
- **fréquence** : 4
- **confiance** : haute
- **correctif proposé** : molette = panoramique vertical, Ctrl+molette = zoom vertical,
  Shift+molette = panoramique horizontal, avec un état `value_view` éditable.
- **test de non-régression** : test asserant qu'un événement de scroll vertical sur
  `plot` modifie `st.value_view`.

### UX-ANIM-33 — `value_view` est global : après F, toutes les courbes sont écrasées

- **parcours** : J-CURVE (cadrage puis lecture d'une autre courbe)
- **symptôme** : après avoir cadré une courbe avec F, les autres courbes deviennent
  plates ou sortent du graphe, jusqu'à ce qu'on clique Fit.
- **preuve** : `src/ui/anim.rs:68`
  ```rust
  pub value_view: Option<(f32, f32)>,
  ```
  `src/ui/anim.rs:286-289`
  ```rust
  pub fn curve_value_range(&self, param: &Param, component: usize) -> (f32, f32) {
      self.value_view.unwrap_or_else(|| value_range(param, component))
  }
  ```
  et `src/ui/anim.rs:2079`
  ```rust
  let (lo, hi) = st.curve_value_range(param, ch.component);
  ```
  La même plage est appliquée à **tous** les canaux. Le champ n'est remis à `None` que
  par Fit (`src/ui/anim.rs:1404`), `reset_clip_view` (`src/ui/anim.rs:120`) et
  `frame_selected_keys` sans échantillon (`src/ui/anim.rs:297`).
- **travail bloquant** : aucun surcoût ; c'est un problème de lisibilité.
- **coût par frame** : néant.
- **hypothèse** : la vue partagée a été introduite pour que le cadrage remplisse le
  graphe verticalement, sans prévoir le cas multi-canaux.
- **mesure** : deux canaux, l'un entre 0 et 1, l'autre entre 0 et 1000. Cadrer le
  premier avec F. Attendu : le second reste lisible. Observé : le second est un trait
  plat ou hors cadre.
- **feedback** : le cadrage est immédiat, mais l'effet de bord n'est pas signalé.
- **friction cognitive** : élevé ; l'utilisateur doit comprendre qu'il faut cliquer Fit.
- **sévérité** : 4
- **fréquence** : 3
- **confiance** : haute
- **correctif proposé** : soit stocker une plage par canal, soit n'appliquer
  `value_view` qu'au canal cadré et laisser les autres en automatique.
- **test de non-régression** : test asserant que `frame_selected_keys` sur le canal A
  ne modifie pas la plage utilisée pour le canal B.

### UX-ANIM-34 — Les graduations de valeur décrivent un seul canal alors que toutes les courbes sont tracées

- **parcours** : J-CURVE
- **symptôme** : l'axe des valeurs affiche une échelle qui ne correspond qu'à une seule
  courbe ; les autres sont lues sur une échelle invisible.
- **preuve** : `src/ui/anim.rs:2019-2030`
  ```rust
  let automatic_values = selected_ch
      .map(|ch| { project.graph.node(ch.node).and_then(|n| n.param(&ch.key))
          .map(|pa| value_range(pa, ch.component)).unwrap_or((0.0, 1.0)) })
      .unwrap_or((0.0, 1.0));
  let (vmin, vmax) = st.value_view.unwrap_or(automatic_values);
  let show_value_labels = st.value_view.is_some() || selected_ch.is_some();
  ```
  alors que chaque canal est tracé avec **sa propre** plage
  (`src/ui/anim.rs:2079`). Les étiquettes sont dessinées en `src/ui/anim.rs:2046-2055`.
- **travail bloquant** : un `value_range` + 9 `format!("{:.3}")`.
- **coût par frame** : O(clés) + 9 allocations.
- **hypothèse** : l'axe a été conçu pour un affichage mono-canal, puis les courbes
  multiples ont été ajoutées sans changer l'axe.
- **mesure** : 3 canaux de plages (0..1), (0..100), (-5..5), sélectionner le premier.
  Attendu : une échelle par courbe, ou un mode « normalisé ». Observé : une seule
  échelle, celle du premier.
- **feedback** : les étiquettes sont vertes et discrètes, ce qui masque partiellement
  l'incohérence.
- **friction cognitive** : élevé — l'utilisateur lit des valeurs fausses.
- **sévérité** : 3
- **fréquence** : 4
- **confiance** : haute
- **correctif proposé** : soit normaliser toutes les courbes sur une échelle commune
  (et l'indiquer), soit n'afficher les étiquettes que pour la courbe sélectionnée, en
  la surlignant.
- **test de non-régression** : test asserant que les étiquettes de valeur correspondent
  à la plage réellement utilisée pour le canal sélectionné.

### UX-ANIM-35 — La molette au-dessus du Dope Sheet fait deux choses contradictoires

- **parcours** : J-ZOOM / J-KEY
- **symptôme** : un coup de molette verticale fait défiler les lignes **et** le temps
  en même temps, dans des directions différentes.
- **preuve** : `src/ui/anim.rs:1592-1605` (extrait ci-dessus, UX-ANIM-32) — pour un
  même `scroll_delta.y`, on applique `st.scroll += scroll_delta.y * 0.5` (ligne 1595)
  **et** `st.row_scroll -= scroll_delta.y * 0.5` (ligne 1600-1604).
- **travail bloquant** : aucun.
- **coût par frame** : néant.
- **hypothèse** : le code visait à laisser « un peu de report vertical » ; les deux
  branches s'appliquent simultanément.
- **mesure** : Dope Sheet, molette verticale de 100 px. Attendu : un seul axe bouge.
  Observé : les lignes montent et la règle avance.
- **feedback** : deux mouvements simultanés, ce qui est désorientant.
- **friction cognitive** : moyen.
- **sévérité** : 3
- **fréquence** : 4
- **confiance** : haute
- **correctif proposé** : router la molette selon la zone survolée (liste des canaux →
  scroll vertical ; piste → panoramique temporel).
- **test de non-régression** : test asserant qu'un scroll vertical sur la liste des
  canaux ne modifie pas `st.scroll`.

### UX-ANIM-36 — `dope_sheet_is_visible` teste le mauvais onglet

- **parcours** : J-KEY (workspaces alternatifs)
- **symptôme** : dans les workspaces WideGraph / ViewerLeft / GraphLeft, presser A
  au-dessus du Dope Sheet bascule l'onglet du panneau de nœuds au lieu de sélectionner
  toutes les clés.
- **preuve** : `src/app.rs:6320-6335`
  ```rust
  fn dope_sheet_is_visible(fullscreen: bool, workspace: Workspace, tab: anim::AnimTab,
                           node_tab: NodeTab, bottom_tab: BottomTab) -> bool {
      if fullscreen || tab != anim::AnimTab::Dope { return false; }
      if workspace == Workspace::Classic {
          node_tab == NodeTab::Dope
      } else {
          bottom_tab == BottomTab::Graph     // <-- devrait être BottomTab::Dope
      }
  }
  ```
  Conséquence : `dope_rect = Rect::NOTHING` (`src/app.rs:1955-1959`), donc
  `anim_hover` est faux (`src/app.rs:1985-1987`), donc
  `select_all_anim_keys` est faux et `toggle_anim` vaut `true`
  (`src/app.rs:1988-1992`, `2000`), ce qui bascule `self.node_tab`
  (`src/app.rs:2087-2096`).
- **travail bloquant** : `select_all_keys` ou un changement d'onglet.
- **coût par frame** : néant.
- **hypothèse** : erreur de copier-coller entre `curve_editor_is_visible` et
  `dope_sheet_is_visible`.
- **mesure** : workspace WideGraph, onglet DopeSheet, survoler le Dope Sheet, presser
  A. Attendu : status « selected N animation key(s) ». Observé : l'onglet du panneau
  de nœuds change.
- **feedback** : aucun message ; l'onglet change, ce qui est un feedback trompeur.
- **friction cognitive** : élevé, et le raccourci A est surchargé
  (`src/app.rs:2000`).
- **sévérité** : 3
- **fréquence** : 3
- **confiance** : haute
- **correctif proposé** : corriger en `bottom_tab == BottomTab::Dope`.
- **test de non-régression** : test unitaire sur `dope_sheet_is_visible` couvrant les
  3 workspaces × les 3 onglets.

### UX-ANIM-37 — La création de clé n'est discoverable que par double-clic, sans feedback

- **parcours** : J-KEY (création)
- **symptôme** : rien n'indique qu'un double-clic crée une clé, et aucune confirmation
  n'est affichée.
- **preuve** : Dope Sheet `src/ui/anim.rs:1857-1871`
  ```rust
  if resp.double_clicked() {
      if let Some(px) = resp.interact_pointer_pos() {
          let f = map.frame(px.x).round().max(fmt.start as f32);
          let idx = if let Some(pa) = param_mut(&mut project.graph, ch) {
              let v = pa.value_at(f);
              let interp = pa.key_interp_at(f);
              pa.set_key(f, v, interp);
  ```
  Curve Editor `src/ui/anim.rs:2395-2407`. Aucun `self.status` n'est mis à jour dans
  ces deux chemins. Le seul chemin qui informe l'utilisateur est le raccourci K
  (`src/app.rs:2097-2104`) :
  ```rust
  if self.anim.key_selected_channel(&mut self.project, frame) {
      self.dirty = true;
      self.status = format!("keyed selected channel at frame {}", self.project.current_frame);
  ```
  et, sans canal sélectionné, K clé **tous les paramètres de tous les nœuds
  sélectionnés** (`src/app.rs:2108-2124`).
- **travail bloquant** : `set_key` + `position` + rebuild.
- **coût par frame** : O(clés) par frame de double-clic.
- **hypothèse** : le double-clic a été ajouté sans affordance ni retour textuel, K
  ayant été écrit avant.
- **mesure** : demander à un utilisateur de créer une clé sans documentation ;
  mesurer le temps de découverte.
- **feedback** : la clé apparaît (feedback visuel), mais aucun message. Le raccourci K
  est documenté uniquement dans un tooltip (`src/ui/anim.rs:1419`).
- **friction cognitive** : élevé ; et le repli de K (claver tout le nœud) est
  surprising.
- **sévérité** : 3
- **fréquence** : 3
- **confiance** : haute
- **correctif proposé** : ajouter une entrée de menu contextuel « Add key here », un
  curseur `+` au survol, et un message de statut sur le double-clic.
- **test de non-régression** : test asserant que `self.status` est mis à jour après un
  double-clic créateur.

### UX-ANIM-38 — Le double-clic sans canal sélectionné clave silencieusement le premier canal

- **parcours** : J-CURVE
- **symptôme** : un double-clic dans le graphe, sans rien avoir sélectionné, modifie
  un canal arbitraire.
- **preuve** : `src/ui/anim.rs:2227`
  ```rust
  let Some(sel) = selected_ch.cloned().or_else(|| channels.first().cloned()) else {
      return changed;
  };
  ```
  `channels.first()` est le premier canal de la liste, qui dépend de l'ordre des nœuds
  et du filtre courant. `src/ui/anim.rs:2399-2402` écrit alors dedans.
- **travail bloquant** : `set_key` + rebuild + étape d'undo.
- **coût par frame** : O(clés).
- **hypothèse** : le repli a été ajouté pour que le double-clic « fonctionne toujours »,
  sans garde-fou.
- **mesure** : Curve Editor, aucune sélection, double-clic dans le graphe. Attendu :
  refus ou demande de sélection. Observé : une clé est créée sur le premier canal.
- **feedback** : un changement d'image non sollicité.
- **friction cognitive** : élevé ; l'utilisateur ne sait pas quel canal a été modifié.
- **sévérité** : 3
- **fréquence** : 2
- **confiance** : haute
- **correctif proposé** : refuser le double-clic sans canal sélectionné, avec un
  message de statut explicite.
- **test de non-régression** : test asserant qu'un double-clic sans `st.selected` ne
  modifie aucun paramètre.

### UX-ANIM-39 — Les étiquettes de courbe sont tracées dans le graphe et sautent au scrubbing

- **parcours** : J-CURVE, J-TL
- **symptôme** : les noms de canaux se superposent dans le graphe et bougent verticalement
  dès qu'on déplace le playhead.
- **preuve** : `src/ui/anim.rs:2100-2113`
  ```rust
  let v_now = param.value_at(project.current_frame as f32).component(ch.component);
  let ly = crate::util::clamp_f32(
      value_to_y(v_now, lo, hi, plot.top(), plot.height()),
      plot.top() + 8.0, plot.bottom() - 4.0);
  p.text(Pos2::new(plot.left() + 6.0, ly), egui::Align2::LEFT_CENTER,
         ch.label.clone(), FontId::proportional(theme::scaled(8.0)), ch.color);
  ```
  La position dépend de la valeur **au playhead** ; deux canaux de même valeur à la
  frame courante se superposent exactement.
- **travail bloquant** : un `value_at` + un `clone()` de `String` par canal et par
  frame.
- **coût par frame** : O(canaux × clés) + O(canaux) allocations.
- **hypothèse** : l'étiquette a été ancrée à la courbe pour être lisible, sans
  considérer les collisions ni la stabilité.
- **mesure** : 6 canaux de même valeur, Curve Editor ouvert, déplacer le playhead.
  Compter les étiquettes qui se chevauchent.
- **feedback** : les noms sont présents mais illisibles en cas de collision, et leur
  mouvement est un bruit visuel pendant le scrubbing.
- **friction cognitive** : moyen.
- **sévérité** : 3
- **fréquence** : 4
- **confiance** : haute
- **correctif proposé** : ancrer les étiquettes à une position fixe (haut du graphe, en
  colonnes), ou les remplacer par une légende dédiée ; passer `&str` au lieu d'un clone.
- **test de non-régression** : test asserant que deux canaux de même valeur à la frame
  courante reçoivent des positions d'étiquette distinctes.

### UX-ANIM-40 — Pas de légende reliant l'arbre des canaux et le graphe

- **parcours** : J-CURVE
- **symptôme** : il faut faire correspondre une courbe à son canal d'après une bande
  de 3 px, sans autre repère.
- **preuve** : `src/ui/anim.rs:1976-1980`
  ```rust
  p.rect_filled(Rect::from_min_size(rect.min, Vec2::new(3.0, row_h)), 0.0, ch.color);
  ```
  et `src/ui/anim.rs:2091-2098` — la couleur de la courbe est
  `CHANNEL_COLORS[c % 6]` (`src/ui/anim.rs:381-388`), donc **au plus 6 couleurs
  distinctes** pour un nombre quelconque de canaux.
- **travail bloquant** : aucun.
- **coût par frame** : néant.
- **hypothèse** : la palette a été dimensionnée pour un petit nombre de composantes
  (X/Y/Z/A), pas pour des Rotos à 120 canaux.
- **mesure** : Roto 40 sommets (120 canaux), Curve Editor ouvert. Compter les canaux
  partageant une couleur. Attendu : 6 couleurs pour 120 canaux.
- **feedback** : la surbrillance du canal sélectionné (`src/ui/anim.rs:1970-1974`,
  `2091`) aide pour un canal, pas pour les autres.
- **friction cognitive** : élevé dès que le nombre de canaux dépasse 6.
- **sévérité** : 2
- **fréquence** : 4
- **confiance** : moyenne (l'utilisabilité exacte à 6 couleurs n'a pas été testée)
- **correctif proposé** : étendre la palette (teinte par canal), ou n'afficher que les
  canaux survolés / sélectionnés à pleine opacité.
- **test de non-régression** : test asserant que deux canaux distincts d'un même nœud
  reçoivent des couleurs distinctes au-delà de 6 canaux.

### UX-ANIM-41 — « Time scale / Apply » est modal, sans aperçu, et parcourt tout le projet

- **parcours** : J-KEY (retiming)
- **symptôme** : le changement d'échelle de temps ne se voit qu'après le clic sur
  Apply ; on ne peut pas l'annuler visuellement.
- **preuve** : `src/ui/anim.rs:1445-1472`
  ```rust
  if ui.small_button("Apply").on_hover_text("Scale key times ...").clicked() {
      let target = st.selected.clone();
      for node in &mut project.graph.nodes {
          if let Some((node_id, _)) = &target { if node.id != *node_id { continue; } }
          for param in &mut node.params {
              if !param.is_animated() { continue; }
              if let Some((_, param_key)) = &target { if param.key != *param_key { continue; } }
              param.scale_times(frame as f32, st.time_scale);
              changed = true;
          }
      }
      st.active_key = None;
      st.active_component = 0;
  }
  ```
  `scale_times` (`src/model/param.rs:679-681` → `src/model/anim.rs:273-279`) retrie les
  clés. `st.active_key = None` casse la sélection après coup.
- **travail bloquant** : un parcours de tous les nœuds × paramètres + un `sort_by` par
  paramètre animé, dans un seul frame.
- **coût par frame** : O(nœuds × params) + O(clés log) une fois.
- **hypothèse** : l'outil a été écrit comme une commande ponctuelle plutôt que comme un
  geste interactif.
- **mesure** : 50 nœuds, 20 clés chacun, Apply avec un facteur 0.5. Mesurer le temps du
  frame. `mesure : à instrumenter`.
- **feedback** : aucun avant Apply ; après, la sélection active disparaît.
- **friction cognitive** : moyen ; l'absence d'aperçu oblige à annuler pour comparer.
- **sévérité** : 2
- **fréquence** : 2
- **confiance** : haute
- **correctif proposé** : prévisualiser le résultat (clés fantômes) pendant le drag du
  `DragValue`, et ne parcourir que le canal sélectionné.
- **test de non-régression** : test asserant que Apply conserve `st.active_key` quand
  l'index reste valide.

### UX-ANIM-42 — Le filtre de composante a une garde morte et « A » ne capture que les couleurs

- **parcours** : J-CURVE (filtre de composante)
- **symptôme** : cliquer « A » sur un Roto ou un vecteur ne filtre rien d'utile, sans
  explication.
- **preuve** : `src/ui/anim.rs:411`
  ```rust
  if filter.map(|f| f != 0 && f != axis).unwrap_or(false) { continue; }
  ```
  `f != 0` est toujours vrai pour les valeurs utilisées (`Some(1)..Some(4)`,
  `src/ui/anim.rs:1373`), donc la garde est morte. `component_axis`
  (`src/model/param.rs:276-282`) renvoie `i % 3 + 1` pour `Points` (1/2/3) et `i + 1`
  sinon — la valeur 4 n'est produite que par `Value::Color`. Le tooltip
  (`src/ui/anim.rs:1376-1380`) ne le précise que pour `Z/B`.
- **travail bloquant** : aucun.
- **coût par frame** : néant.
- **hypothèse** : le filtre a été écrit pour les couleurs 4 composantes, puis étendu aux
  points sans revoir les libellés.
- **mesure** : Roto 40 sommets, cliquer « A ». Attendu : un message « aucune composante
  A ». Observé : la liste se vide sans explication.
- **feedback** : le message « No matching channels » (`src/ui/anim.rs:1616`) est
  générique.
- **friction cognitive** : faible mais réel.
- **sévérité** : 1
- **fréquence** : 2
- **confiance** : haute
- **correctif proposé** : griser les filtres inapplicables au type courant, ou libeller
  explicitement « A (couleur) ».
- **test de non-régression** : test asserant que `channels(project, Some(4))` sur un
  `Points` renvoie une liste vide **et** que l'UI le signale.

---

## 3. Top 5 de la zone

Classement par coût par frame × fréquence, avec remontée d'office des findings de
fiabilité du geste et de blocage du thread UI (§ 5 du cadre).

| Rang | ID | Problème | Coût par frame | Sév. × Fréq. | Confiance |
|---|---|---|---|---|---|
| 1 | **UX-ANIM-02** | Tessellation du Curve Editor recalculée à chaque frame : `canaux × (largeur/3)` appels à `value_at`, chacun avec recherche linéaire de segment et 24 itérations de dichotomie | O(canaux × largeur/3 × (clés + 24)) + autant d'allocations | 5 × 5 = 25 | haute |
| 2 | **UX-ANIM-03** | La même courbe est réévaluée une fois par composante scalaire (3N fois pour un Roto à N sommets), chaque `Value::lerp` allouant la liste de points complète | O(3N × largeur/3 × N) — quadratique en N | 5 × 4 = 20 | haute |
| 3 | **UX-ANIM-01** | Dope Sheet : `Param` entier cloné pour chaque ligne de canal visible (donc 3N fois pour un Roto) | O(lignes × taille du Param) + allocations | 5 × 5 = 25 | haute |
| 4 | **UX-ANIM-18** | Suppr / Retour arrière supprime le **nœud** au lieu de la clé sélectionnée — perte de données, aucune issue hors Ctrl+Z | perte de données | 5 × 3 = 15 | haute |
| 5 | **UX-ANIM-07** | `is_key_selected` linéaire sur `selected_keys` pour chaque clé dessinée — quadratique avec la taille de la sélection | O(clés visibles × \|sélection\|) | 4 × 4 = 16 | haute |

Justification de l'ordre : UX-ANIM-02 et UX-ANIM-03 sont les seuls findings dont le
coût croît **quadratique**ment avec le contenu du projet tout en étant payés à chaque
repaint, y compris pendant un simple survol et pendant la lecture (UX-ANIM-17) ; ils
expliquent directement la sensation de lourdeur rapportée. UX-ANIM-01 a le même score
brut mais reste linéaire — il est classé 3ᵉ. UX-ANIM-18 est remonté d'office malgré un
score inférieur : c'est une perte de données silencieuse sur un geste naturel.
UX-ANIM-07 est le seul finding dont le coût dépend de **l'action de l'utilisateur**
(taille de la sélection), ce qui le rend imprévisible.

### Points d'attention hors Top 5

- **UX-ANIM-20** et **UX-ANIM-21** — la sélection multiple existe visuellement mais ne
  permet aucun geste collectif ; c'est la promesse la plus trompeuse de la zone.
- **UX-ANIM-19** — perte de valeur sur un double-clic près d'une clé existante, et
  divergence avec le Dope Sheet.
- **UX-ANIM-14** — un clone de projet + une sérialisation JSON par **clic**, même quand
  le clic ne modifie rien. Le coût par frame a déjà été réduit (les frames de drag sont
  court-circuitées), mais le coût par geste reste entier.
- **UX-ANIM-30** et **UX-ANIM-36** — deux défauts de routage de raccourcis (F et A) qui
  envoient l'utilisateur vers le mauvais panneau.

### Recommandation d'ordre de traitement

1. **Mesurer avant de corriger.** Instrumenter `anim::show` (compteur d'appels à
   `value_at`, compteur d'allocations, frame time) sur un projet de référence — c'est
   la seule façon de confirmer UX-ANIM-02/03/01 et de calibrer le reste. Tous les
   champs `mesure` marqués « à instrumenter » en dépendent.
2. **Sécuriser les gestes destructeurs** — UX-ANIM-18, puis UX-ANIM-19. Ce sont des
   corrections petites, à fort effet sur la confiance.
3. **Traiter le coût quadratique** — UX-ANIM-03 (évaluer une fois par `Param`), puis
   UX-ANIM-02 (cache de polyligne + dichotomie de segment), puis UX-ANIM-01
   (supprimer le clone).
4. **Stabiliser les identifiants de ligne** — UX-ANIM-22, prerequisite à toute
   amélioration de la fiabilité des drags.
5. **Corriger le routage des raccourcis et le cadrage** — UX-ANIM-30, UX-ANIM-36,
   UX-ANIM-31, UX-ANIM-32.

---

## Annexe — Récapitulatif

| ID | Sévérité | Fréquence | Confiance |
|---|---|---|---|
| UX-ANIM-01 | 5 | 5 | haute |
| UX-ANIM-02 | 5 | 5 | haute |
| UX-ANIM-03 | 5 | 4 | haute |
| UX-ANIM-04 | 3 | 5 | haute |
| UX-ANIM-05 | 3 | 5 | haute |
| UX-ANIM-06 | 3 | 5 | haute |
| UX-ANIM-07 | 4 | 4 | haute |
| UX-ANIM-08 | 4 | 3 | haute |
| UX-ANIM-09 | 3 | 5 | haute |
| UX-ANIM-10 | 3 | 4 | haute |
| UX-ANIM-11 | 3 | 5 | haute |
| UX-ANIM-12 | 2 | 5 | haute |
| UX-ANIM-13 | 3 | 5 | haute |
| UX-ANIM-14 | 4 | 4 | haute |
| UX-ANIM-15 | 3 | 4 | haute |
| UX-ANIM-16 | 4 | 4 | haute |
| UX-ANIM-17 | 4 | 3 | moyenne |
| UX-ANIM-18 | 5 | 3 | haute |
| UX-ANIM-19 | 4 | 2 | haute |
| UX-ANIM-20 | 4 | 3 | haute |
| UX-ANIM-21 | 3 | 3 | haute |
| UX-ANIM-22 | 4 | 3 | moyenne |
| UX-ANIM-23 | 3 | 3 | moyenne |
| UX-ANIM-24 | 2 | 3 | haute |
| UX-ANIM-25 | 3 | 2 | haute |
| UX-ANIM-26 | 3 | 3 | haute |
| UX-ANIM-27 | 3 | 3 | haute |
| UX-ANIM-28 | 2 | 3 | haute |
| UX-ANIM-29 | 3 | 4 | haute |
| UX-ANIM-30 | 4 | 3 | haute |
| UX-ANIM-31 | 3 | 3 | haute |
| UX-ANIM-32 | 4 | 4 | haute |
| UX-ANIM-33 | 4 | 3 | haute |
| UX-ANIM-34 | 3 | 4 | haute |
| UX-ANIM-35 | 3 | 4 | haute |
| UX-ANIM-36 | 3 | 3 | haute |
| UX-ANIM-37 | 3 | 3 | haute |
| UX-ANIM-38 | 3 | 2 | haute |
| UX-ANIM-39 | 3 | 4 | haute |
| UX-ANIM-40 | 2 | 4 | moyenne |
| UX-ANIM-41 | 2 | 2 | haute |
| UX-ANIM-42 | 1 | 2 | haute |

Répartition par sévérité : **sévérité 5 → 4** · **sévérité 4 → 8** · **sévérité 3 → 21**
· **sévérité 2 → 8** · **sévérité 1 → 1** — total 42.
Répartition par confiance : haute 38 · moyenne 4 · faible 0.
