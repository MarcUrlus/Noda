# Rapport d'audit UX — Noda

Date : 2026-12-06
Périmètre : Node Graph, Tools, Dope Sheet, Graph Editor, paramètres, Timeline,
boucle d'événements et rendu.
Statut : **étude uniquement**. Aucun code produit n'a été modifié.

Rapports détaillés par zone :

- [`audit-nodegraph-tools.md`](audit-nodegraph-tools.md) — 22 findings
- [`audit-animation.md`](audit-animation.md) — 42 findings
- [`audit-params-timeline.md`](audit-params-timeline.md) — 23 findings
- [`audit-eventloop-render.md`](audit-eventloop-render.md) — 26 findings
- [`UX_AUDIT_FRAMEWORK.md`](UX_AUDIT_FRAMEWORK.md) — méthode

---

## 1. Verdict principal

**Le logiciel n'est pas lent à cause de son interface. Il est lent à cause de
`rebuild()`.**

Les quatre audits de zone ont produit 113 findings, dont beaucoup pointent des
coûts par frame réels mais **secondaires**. J'ai mesuré les hypothèses les plus
coûteuses sur le projet réel de l'utilisateur (`MHC_Prep.noda`, 47 nodes,
1920×1080, 11 FileIn dont un PNG de 42 Mo) avec une sonde temporaire, supprimée
depuis.

Résultat : les coupables présumés sont innocents, et le vrai coupable n'était
dans aucune des quatre listes.

### 1.1 Hypothèses réfutées par la mesure

| Hypothèse des audits | Coût mesuré (p95) | Verdict |
|---|---|---|
| `Project::clone()` à chaque frame de mouvement de souris (UX-LOOP-1, « cause probable du logiciel qui ne réagit pas ») | **0,104 ms** | **Réfuté** — 0,6 % du budget 60 fps |
| Double sérialisation JSON du graphe par frame (UX-LOOP-1) | **0,204 ms** | **Réfuté** — 1,2 % du budget |
| `eval_graph_if` + `Graph::clone()` à chaque frame dans le viewport 3D (UX-NG-7, UX-LOOP-5) | **0,117 ms** | **Réfuté** — 0,7 % du budget |
| Tessellation du Curve Editor, 400 `value_at` par frame (UX-ANIM-02, 5×5) | **0,005 ms** | **Réfuté** — 0,03 % du budget |

Ces quatre findings étaient classés en sévérité 5. Ils sont réels en tant que
*code smell* — le travail existe — mais ils sont **trois ordres de grandeur**
trop petits pour expliquer le symptôme décrit. Les corriger n'apporterait aucun
gain perceptible.

### 1.2 Le vrai coût

`rebuild()` (`src/app.rs:1713`) est appelé sur le thread UI, et il paie :

```
rebuild(ctx, scale)
  ├── renderer.clear()                     ← vide TOUT le cache de rendu
  ├── rendu du Viewer                      ← 234 ms (proxy) / 767 ms (plein)
  └── pour CHAQUE node source :
        render_guarded(...)                ← 580 ms (proxy) / 2 468 ms (plein)
        + resized(150, 92) + to_rgba8
        + ctx.load_texture(...)
```

Mesuré sur le projet réel :

| Opération | Proxy 0,5 | Plein 1,0 |
|---|---|---|
| Viewer seul, après `clear()` | 234 ms | 767 ms |
| Vignettes seules, après `clear()` | 580 ms | 2 468 ms |
| **`rebuild()` complet** | **814 ms** | **3 235 ms** |
| Budget 60 fps | 16,7 ms | 16,7 ms |
| **Dépassement** | **×49** | **×194** |

Et `rebuild()` est déclenché **deux fois** par édition : une fois en proxy
(`app.rs:5983`), puis une fois en plein 200 ms plus tard
(`FULL_REBUILD_DELAY`, `app.rs:1089`, `app.rs:5988`).

**Une seule action utilisateur coûte donc jusqu'à ~4 secondes de thread UI
bloqué.** C'est exactement le symptôme décrit : « on a souvent l'impression que
le logiciel ne réagit pas ».

### 1.3 Pourquoi la création d'un Card 3D est particulièrement lente

Chaîne tracée (`audit-nodegraph-tools.md` § 1) :

1. Clic Tools → `Action::AddNodeAuto` (`app.rs:3164`). **Coût négligeable** :
   quelques scans O(n), 17 allocations de `Param`.
2. `self.dirty = true` (`app.rs:3185`).
3. **Mais `apply()` s'exécute à `app.rs:6024`, après le dessin des panneaux
   (6009/6010) et après `rebuild_request` (5964).** Le flag `dirty` n'est donc
   consommé qu'à la frame N+1 : le graphe a déjà été peint sans le node.
4. Frame N+1 : `rebuild(ctx, 0.5)` → 814 ms. Le node apparaît enfin.
5. 200 ms plus tard : `rebuild(ctx, 1.0)` → 3 235 ms.

L'utilisateur clique, **rien ne se passe pendant ~0,8 s**, puis le node apparaît,
puis l'interface se fige à nouveau ~3 s. C'est la définition exacte de
« lent et hésitant ».

Point important : **la création d'un Card 3D ne compile aucune scène 3D.** Elle
ne passe pas par `select_node_without_render`, donc `reveal_selected_scene`
(`app.rs:2951`) n'est jamais appelé. Tout le temps est dans le rendu d'image et
les vignettes, pas dans la 3D.

### 1.4 Le détail qui rend le coût des vignettes absurde

`rebuild()` fait `self.thumbs.clear()` (`app.rs:1816`) puis **re-rend chaque
node source à la résolution complète du projet**, pour ensuite réduire à
150×92 pixels (`app.rs:1834`).

Le projet contient `FileIn4` → `Nebuleuse_Orange_2.png`, **42 Mo**. Son rendu
coûte à lui seul **1 716 ms** en plein, **451 ms** en proxy — pour produire une
vignette de 150×92 pixels qui sera jetée au prochain `rebuild()`.

C'est le poste le plus rentable de tout l'audit : **les vignettes sont
décoratives, jetées et recalculées à chaque frame, à pleine résolution.**

### 1.5 Gain mesuré d'un cache de vignettes

| Échelle | Vignettes aujourd'hui | Vignettes avec cache | Gain |
|---|---|---|---|
| Proxy 0,5 | 580 ms | **0,002 ms** | **−580 ms (−100 %)** |
| Plein 1,0 | 2 468 ms | 2 496 ms | aucun |

En proxy — le chemin emprunté pendant et juste après chaque geste — le gain est
total. En plein, le cache de rendu (256 Mo, `engine/mod.rs:141`) est saturé par
les images 1920×1080 en f32, donc les vignettes sont évincées de toute façon ;
c'est un second problème, à traiter séparément (voir P3).

---

## 2. Les 10 problèmes les plus coûteux

### P1 — `rebuild()` bloque le thread UI pendant des secondes
`sévérité 5 · fréquence 5 · confiance haute · mesuré`

`src/app.rs:1713-1852`. `renderer.clear()` vide tout le cache (`engine/mod.rs:1416`),
puis le Viewer et **toutes** les vignettes sont re-rendus. Mesuré : 814 ms en
proxy, 3 235 ms en plein, sur `MHC_Prep.noda`. Déclenché deux fois par édition.

**Correctif proposé** — trois axes, du plus rentable au plus structurel :
1. Ne jamais re-rendre les vignettes dans `rebuild()` : les mettre en cache par
   `(node id, frame, échelle)` et ne les recalculer que si l'entrée a changé.
2. Rendre les vignettes à une résolution bornée (≈256 px de large), pas à la
   résolution du projet. Le `file_decode_limit` est déjà à 2048
   (`app.rs:1309`) mais ne s'applique pas au chemin vignette.
3. Remplacer `renderer.clear()` par une invalidation ciblée des nodes affectés.

**Test de non-régression** — `rebuild_with_unchanged_sources_does_not_rerender_thumbnails` :
compter les appels de rendu par node source sur deux `rebuild()` successifs sans
changement d'entrée ; le second doit être à zéro.

### P2 — Le node créé n'apparaît qu'après un `rebuild()` complet
`sévérité 5 · fréquence 4 · confiance haute · mesuré`

`src/app.rs:6024` (`apply()`) s'exécute après le dessin des panneaux et après
`rebuild_request` (`app.rs:5964`). Le `dirty` posé par la création n'est consommé
qu'à la frame suivante, et seulement après 814 ms de rendu.

**Correctif proposé** — deux mesures :
1. Insérer le node dans le graphe et peindre immédiatement, sans attendre le
   rendu d'image. Une création de node est une édition de **mise en page** : elle
   ne devrait pas invalider les pixels, sauf si elle modifie la chaîne du Viewer.
2. Réordonner `update()` : `apply(actions)` **avant** `rebuild_request()`.

**Test de non-régression** — `created_node_is_visible_on_the_creation_frame` :
créer un node, vérifier que le graphe le contient à la frame N et que le rendu
d'image n'a pas été relancé.

### P3 — Le cache de rendu est saturé, donc le chemin « chaud » ne l'est jamais
`sévérité 4 · fréquence 5 · confiance haute · mesuré`

`engine/mod.rs:141` : `MAX_CACHE_BYTES = 256 Mo`, images f32 1920×1080 ≈ 33 Mo
chacune. Le rendu du Viewer suivi des vignettes ne tient pas dans le cache, donc
les entrées sont évincées avant réutilisation. Mesuré : « vignettes, cache non
vidé » coûte 2 496 ms en plein — soit **aucun** bénéfice du cache.

**Correctif proposé** — ne pas mettre les vignettes dans le même cache que les
images du Viewer. Un cache séparé, borné en nombre d'entrées et en résolution,
résout P1 et P3 ensemble.

**Test de non-régression** — `thumbnail_cache_survives_a_full_rebuild`.

### P4 — Un `rebuild()` plein est déclenché 200 ms après chaque édition
`sévérité 4 · fréquence 5 · confiance haute · mesuré`

`app.rs:1089` (`FULL_REBUILD_DELAY = 200 ms`), `app.rs:1112`, `app.rs:5988`.
Chaque édition paie proxy (814 ms) **puis** plein (3 235 ms). L'utilisateur
ressent deux gels successifs.

**Correctif proposé** — ne déclencher le rendu plein que lorsque l'image est
réellement regardée en pleine résolution, et seulement à l'arrêt. Pendant un
geste, le proxy suffit. Réduire le proxy à 0,25 pendant l'interaction rendrait le
premier gel ≈ 200 ms.

**Test de non-régression** — `interaction_does_not_schedule_a_full_rebuild`.

### P5 — Le champ de renommage gèle le Viewer
`sévérité 4 · fréquence 3 · confiance haute`

`graphview.rs:308-315` : `is_interacting()` reste vrai pendant toute la vie d'un
champ de renommage ouvert. `app.rs:5963` en déduit `continuous_interaction`, donc
`app.rs:6032-6040` demande un repaint à chaque frame — une boucle à plein régime
avec le Viewer figé.

**Correctif proposé** — distinguer « transaction de renommage » et « geste de
graphe ». Le renommage est une édition de mise en page : il ne doit ni invalider
le rendu ni forcer un repaint continu.

**Test de non-régression** — `open_rename_field_does_not_force_continuous_repaint`.

### P6 — Le premier affichage de l'onglet Tools 3D décode 12 PNG
`sévérité 3 · fréquence 2 · confiance haute`

`shelf.rs` — à la première ouverture de l'onglet 3D, 12 icônes (~563 Ko) sont
décodées et 12 textures envoyées au GPU **dans la même frame**, sur le thread UI.
C'est précisément l'onglet où se trouve Card 3D : le premier clic sur Card 3D
paie ce coût.

**Correctif proposé** — précharger les icônes au démarrage, en arrière-plan, ou
étaler le chargement sur plusieurs frames.

**Test de non-régression** — `shelf_tab_switch_does_not_decode_icons_on_demand`.

### P7 — Les badges de raccourcis du shelf ne sont branchés à rien
`sévérité 2 · fréquence 3 · confiance haute`

`shelf.rs` — les badges `[D]`, `[I]`, `[C]`… sont dessinés, mais `hotkey()` n'a
que deux appelants dans toute la crate, tous deux décoratifs. L'interface
promet des raccourcis qui ne fonctionnent pas.

**Correctif proposé** — soit brancher les raccourcis, soit retirer les badges.
Une interface qui ment sur ses raccourcis dégrade la confiance.

**Test de non-régression** — `every_displayed_hotkey_badge_has_a_handler`.

### P8 — `Delete` supprime le node, pas la clé
`sévérité 4 · fréquence 3 · confiance haute`

`app.rs:1994` — un seul handler `Delete`/`Backspace`. Avec le curseur sur le Dope
Sheet, l'utilisateur qui veut supprimer une clé supprime le node entier. C'est un
risque de perte de travail, aggravé par le fait que l'annulation existe mais que
l'utilisateur ne s'attend pas à ce comportement.

**Correctif proposé** — router `Delete` selon le panneau survolé, comme `F` le
fait déjà (`app.rs:2008-2011`).

**Test de non-régression** — `delete_over_dope_sheet_removes_the_key_not_the_node`.

### P9 — `F` au-dessus du Dope Sheet cadre le graphe
`sévérité 3 · fréquence 3 · confiance haute`

`app.rs:2008-2011` — `F` est contextuel pour le Curve Editor, mais pas pour le
Dope Sheet : il cadre la sélection dans le Node Graph.

**Correctif proposé** — étendre le routage contextuel au Dope Sheet.

**Test de non-régression** — `f_over_dope_sheet_frames_the_dope_sheet`.

### P10 — L'autosave est silencieusement suspendu pendant l'édition continue
`sévérité 3 · fréquence 3 · confiance moyenne`

`app.rs:6025` — `autosave()` est appelé après `apply()`, mais la condition de
repaint continu et les transactions d'historique peuvent le repousser
indéfiniment pendant une longue session d'édition. L'utilisateur n'a aucun
signal.

**Correctif proposé** — afficher l'état de sauvegarde dans la barre de statut, et
garantir un autosave au plus tard N secondes après la dernière édition, quel que
soit l'état d'interaction.

**Test de non-régression** — `autosave_runs_during_continuous_editing`.

---

## 3. Ce qui est réel mais secondaire

Findings authentiques, à traiter **après** P1–P4, car leur gain est faible
au regard du coût de `rebuild()` :

- **UX-PARAM-2** — `eval_node_values` évalue tous les params du node sélectionné
  à chaque frame, y compris `Python::attach` + `py.eval`. Réel, mais le coût
  dépend du nombre d'expressions ; à mesurer sur un node à expressions.
- **UX-PARAM-1** — `default_params()` reconstruit la liste à chaque frame, puis
  `find().cloned()` par param → O(P²). Réel, quelques microsecondes.
- **UX-TL-2** — `timeline::key_frames` a une déduplication O(K²) par
  `Vec::contains`. Réel, mais K est petit.
- **UX-PARAM-4** — l'éditeur d'expression clone tout le graphe à chaque frame
  (`params.rs:501` → `script.rs:1815`). Réel, à corriger si l'éditeur est
  utilisé intensivement.
- **UX-ANIM-01** — le Dope Sheet clone le `Param` complet par ligne visible et
  par frame (`anim.rs:1845`). Réel, 3N clones.
- **UX-NG-4** — voir P6.
- **UX-LOOP-6** — les chemins 3D, autotrack et Render Current ne sont pas sous
  `render_guarded`. Risque de robustesse, pas de performance.

---

## 4. Ce que je recommande de ne pas faire

- **Ne pas optimiser `Project::clone()` ni `edit_signature()`.** Mesurés à
  0,104 ms et 0,204 ms. C'était l'hypothèse principale de l'audit de la boucle
  d'événements, et elle est fausse pour ce projet. Le commentaire
  `app.rs:5928-5930` montre que ce coût a déjà été corrigé une fois ; il est
  aujourd'hui négligeable.
- **Ne pas mettre en cache la tessellation du Curve Editor.** 0,005 ms pour 400
  échantillons. Le cache coûterait plus cher que le calcul.
- **Ne pas optimiser `eval_graph_if` dans le viewport 3D.** 0,117 ms. Le
  `graph.clone()` est réel mais insignifiant.
- **Ne pas faire de refonte large de l'interface** avant d'avoir traité P1–P4.
  Le problème perçu est un problème de rendu, pas de dessin.

---

## 5. Ordre de traitement proposé

| Rang | Action | Gain attendu | Risque |
|---|---|---|---|
| 1 | Cache de vignettes séparé (P1a + P3) | −580 ms par `rebuild()` proxy | faible |
| 2 | Vignettes rendues à résolution bornée (P1b) | −1 700 ms sur le PNG 42 Mo | faible |
| 3 | `apply()` avant `rebuild_request()` (P2) | node visible immédiatement | faible |
| 4 | Pas de `rebuild()` plein pendant un geste (P4) | supprime le second gel | moyen |
| 5 | Invalidation ciblée au lieu de `renderer.clear()` (P1c) | structurel | élevé |
| 6 | P5–P10 | robustesse et cohérence | faible |

Les étapes 1 à 3 sont indépendantes, à faible risque, et devraient rendre
l'interaction nettement plus fluide. L'étape 5 est la vraie correction de fond
mais mérite une conception à part.

**Aucune de ces corrections n'a été implémentée.** Ce rapport attend votre
validation.

---

## 6. Méthode et limites

- Les quatre audits de zone ont été menés en lecture seule, en parallèle, avec
  preuve `fichier:ligne` pour chaque finding.
- Les mesures de la section 1 proviennent d'une sonde temporaire
  (`examples/ux_probe.rs`), compilée en release, exécutée sur
  `C:\Users\MU\Desktop\MHC_Prep.noda`, puis **supprimée**. Aucun code produit
  n'a été modifié.
- Les valeurs p95 portent sur 6 à 50 itérations. Elles sont représentatives de
  ce projet et de cette machine, pas d'un parc.
- Le rendu plein est mesuré en 1920×1080. Un projet 8K coûtera sensiblement plus.
- Les findings non mesurés portent la mention `mesure : à instrumenter` dans
  leur rapport de zone.
