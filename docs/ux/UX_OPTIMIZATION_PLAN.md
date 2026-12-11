# Plan d’optimisation maximale de l’UI — Noda

Date : 2026-12-06  
Scène de référence : `C:\Users\MU\Desktop\MHC_V01.noda`  
Statut : **Phases 0 et 1 implémentées et validées** ; phases 2 et 3 restent disponibles comme roadmap.

## 1. Ce qui a été mesuré

| Élément | Mesure |
|---|---|
| Scène | 3840×2160, 49 nodes, 11 FileIn, 3 Card 3D, 1 Scene 3D, 1 Camera 3D, 1 Roto |
| Roto | 14 formes Bezier, 60 points, `active=13` |
| Feather | 12 formes à `feather=0`, une à 6, une à 8 ; la forme active 13 est à 0 |
| Rendu complet headless | **3 974 ms**, `logs=None` |
| Trace session pendant gestes | rebuilds proxy à ~0,2–0,5 s d’intervalle, puis rebuild plein ~1,2 s plus tard |
| Branche 3D | Scene 3D **non connectée** au Viewer actif (Viewer ← Grade ← FileIn) |

La trace `session.log` montre des séries comme :

```text
1874.257s  render viewer Some(1) frame 0 scale 0.50
1874.933s  render viewer Some(1) frame 0 scale 0.50
1875.189s  render viewer Some(1) frame 0 scale 0.50
1875.493s  render viewer Some(1) frame 0 scale 0.50
1875.709s  render viewer Some(1) frame 0 scale 0.50
1876.915s  render viewer Some(1) frame 0 scale 1.00
```

Un seul geste déclanche donc plusieurs reconstructions du Viewer, dont une pleine résolution.

## 2. Diagnostic

### A. Roto : le vrai blocage n’est pas l’egui, c’est le raster

`src/engine/ops.rs:1232` alloue une image RGBA f32 pleine cadre pour chaque forme.  
`src/engine/ops.rs:1271-1293` teste ensuite chaque pixel contre **toutes les arêtes** :

```rust
let inside = point_in_poly(x, py, &edges);
let (dist, local_soft) = edges.iter().fold(..., |...| point_segment_distance(...));
```

Avec 14 formes, 60 points et ~720 segments Bezier tessellés, le coût approximatif est :

```text
8,29 M pixels × 720 arêtes × 2 balayages ≈ 12 milliards d’opérations
+ 14 allocations de ~126 MiB
```

`src/engine/roto.rs:1004-1150` retrace les 14 formes à chaque invalidation. Il n’y a ni bounding box, ni cache par forme, ni région sale. Chaque point inséré modifie `points` et `shapes`, donc `invalidate_from()` (`src/engine/mod.rs:1429`) détruit le cache du Roto et de son aval. Le rebuild proxy puis le rebuild plein 1,2 s plus tard font payer deux fois le même travail.

L’overlay egui n’est pas coupable : `src/ui/viewer.rs` ne dessine que la forme active pour les points Bezier.

### B. Card 3D : le geste n’est pas déclaré comme geste

`src/app.rs:6150` :

```rust
let continuous_interaction = self.graph.is_interacting() || pointer_down;
```

`src/ui/graphview.rs:311` ne couvre que les gestes du Node Graph 2D. Le drag du gizmo vit dans `Viewport3D.drag` (`src/ui/viewport3d.rs:209`) et n’est pas exposé à l’app. Dès que `pointer_down` n’est pas fiable, `rebuild_request()` renvoie `Preview` au lieu de `Deferred`, ce qui déclenche les rebuilds observés.

Le Scene 3D n’alimente pas le Viewer actif, mais une translation de Card 3D marque tout de même le rendu 2D comme sale. `render_signatures()` (`src/app.rs:1762`, `6428`) sérialise alors tous les nodes, y compris le JSON des 14 formes Roto, pour découvrir qu’aucun pixel 2D n’a changé.

La compilation de scène et les textures de cartes ne sont pas le coût dominant : les clés de cache restent valides pendant une translation. Le gel vient du rebuild 2D et de la validation de signatures inutiles.

### C. Feather : deux sources de vérité

`src/engine/roto.rs:1009-1015` remplace le `feather` de la forme active par `node.f("softness")`.  
`src/ui/roto.rs:944-959` affiche `DEFAULT_FEATHER = 8` quand une forme bistable est sélectionnée, mais ne persiste pas cette valeur :

```rust
let mut feather = if feather_enabled && shape.feather <= 0.0 {
    roto::DEFAULT_FEATHER
} else {
    shape.feather
};
```

Résultat : l’inspecteur annonce 8, le moteur rasterise 0. Le slider ne `.changed()` que lorsque l’utilisateur passe par une autre valeur, d’où le contournement « 6 → 8 → 6 ». Ce n’est pas un lag d’une frame, c’est une incohérence de modèle.

## 3. Principes directeurs

1. **Budget d’interaction** : accusé de réception < 16 ms, proxy < 50 ms p95, aucun rebuild plein pendant un geste.
2. **N’invalider que ce qui peut affecter des pixels** : utiliser l’accessibilité depuis le Viewer actif.
3. **Borner le travail à la région modifiée**, jamais à tout le cadre 4K.
4. **Une seule source de vérité par paramètre** : l’UI ne doit jamais afficher une valeur que le moteur n’utilise pas.
5. **Mesurer sur MHC_V01 après chaque étape** : le plan est revalidé par la scène réelle, pas par des micro-benchmarks synthétiques.

## 4. Plan priorisé

### Phase 0 — Correctifs rapides et à faible risque

| Priorité | Action | Effet attendu | Risque |
|---|---|---|---|
| P0-1 | Exposer `Viewport3D::is_interacting()` et l’ajouter à `continuous_interaction` | Plus aucun rebuild pendant le drag gizmo ; un seul au relâchement | Faible |
| P0-2 | Supprimer le fallback d’affichage Feather ou le persister dans `shape.feather` ; aligner moteur et inspecteur | Le feather affiché est toujours le feather rendu | Faible |
| P0-3 | Calculer les ancêtres du Viewer actif et n’invalider le rendu 2D que pour ces nodes | Une translation Card 3D ne touche plus le Viewer 2D | Faible/moyen |
| P0-4 | Exclure les nodes non atteignables du Viewer de `render_signatures()` | Le JSON Roto n’est plus sérialisé pour un geste 3D | Moyen |
| P0-5 | Ajouter un chrono par étape : signature, invalidate, raster, upload, texture | Chaque futur blocage est mesurable immédiatement | Faible |

Tests : drag gizmo sans appel à `rebuild()` ; un seul rebuild au release ; translation Card 3D laisse la signature 2D inchangée ; sélection d’une forme feather 0/6/8 donne la même valeur dans l’inspecteur et dans le rendu.

### Phase 1 — Roto borné et cache par forme

1. **Bounding box par forme** : calculer la bbox des points + feather + falloff ; rasteriser uniquement cette région avec un offset, puis composer dans le masque final.
2. **Cache par forme** : clé `(node, index, frame, géométrie/feather, taille, feather_enabled)`. Pendant l’édition de la forme active, les 13 autres sont réutilisées.
3. **Proxy pendant interaction** : rasteriser à 0,25 ou 0,5 avec moins de segments Bezier ; pleine qualité au relâchement uniquement.
4. **Région sale** : ne recomposer que l’union des bbox des formes modifiées.
5. **Modèle structuré** : conserver `shapes` en mémoire structurée ; ne ré-encoder le JSON qu’au commit, pas à chaque point.

Cible : édition d’un point avec 14 formes à 4K en < 50 ms proxy p95, commit plein < 200 ms p95, golden images identiques avant/après optimisation.

### Phase 2 — Architecture d’invalidation

1. Remplacer la sérialisation JSON complète par des signatures incrémentales maintenues lors des mutations.
2. Distinguer formellement deux domaines : `viewer2d_dirty` et `scene3d_dirty`.
3. Mettre en cache `ScenePlan` tant que la branche 3D ne change pas ; orbite et gizmo ne le recompilent pas.
4. Plafonner l’upload de texture egui au rendu proxy pendant les gestes ; réutiliser le `TextureHandle` quand la taille est identique.
5. Envisager tuiles CPU ou raster GPU seulement si la Phase 1 ne suffit pas.

### Phase 3 — UX et robustesse

- Feedback immédiat sur clic, sélection et drag même si le calcul suit.
- Badge « proxy » visible pendant l’interaction, retour pleine qualité explicite.
- Liste Roto affichant le feather réel de chaque layer, aucun default caché.
- Coalescence d’undo par geste, déjà partiellement en place, à vérifier avec 14 formes.
- HUD performance optionnel dans les préférences développeur.

## 5. Ce qu’il ne faut pas faire

- Ne pas paralleliser le raster avant d’avoir borné la bbox : 12 milliards d’opérations resteront 12 milliards d’opérations.
- Ne pas « optimiser » les clones JSON ou la tessellation du Curve Editor : déjà mesurés négligeables.
- Ne pas restaurer un `renderer.clear()` global : c’est la cause du gel précédent.
- Ne pas ajouter de repaint continu pour masquer la latence : cela dégrade encore l’UX.

## 6. Ordre d’exécution recommandé

1. P0-1, P0-2, P0-3 — correctifs de blocage et de cohérence.
2. Phase 1 complète — Roto borné avec cache et proxy.
3. P0-4 + Phase 2 — signatures incrémentales et séparation des domaines 2D/3D.
4. Phase 3 — polish UX et HUD.

Chaque étape sera livrée avec une release portable validée et rejouée sur `MHC_V01.noda`.

## 7. Résultat des phases 0 et 1

Les correctifs P0-1 à P0-5 et la Phase 1 sont implémentés dans le code produit :

- `Viewport3D::is_interacting()` expose le drag du gizmo 3D ; il rejoint le
  Node Graph dans `continuous_interaction`, donc aucun rebuild 2D n'est demandé
  pendant le déplacement d'une Card 3D.
- Le Feather n'a plus de valeur d'affichage fantôme : l'inspecteur montre
  `shape.feather`, et l'activation persiste `DEFAULT_FEATHER` dans la forme.
- `render_signatures()` ne signe plus que les nodes accessibles depuis le
  Viewer actif. La liste des ids accessibles fait partie de la signature
  globale, donc un rebranchement force un seul vidage complet.
- Chaque rebuild journalise ses étapes dans `session.log` :
  `signature`, `invalidate`, `render`, `texture`, `thumbs`, `total`.
- Chaque forme Bezier est rasterisée dans sa boîte englobante élargie de
  `feather + falloff + 4 px`, mise en cache par géométrie, avec 6 segments par
  span en proxy et 12 en pleine qualité. Les pixels hors boîte restent
  transparents, comme dans l'ancien rendu plein cadre.

Mesures sur `MHC_V01.noda`, release 2026-12-06 :

```text
Roto seul, proxy 0.50    854 ms -> 44 ms   (~19x plus rapide)
Roto seul, plein 1.00   3441 ms -> 175 ms  (~20x plus rapide)
Composition complète   3769 ms -> 626 ms   (~6x plus rapide)
```

Le PNG de la composition complète est **octet pour octet identique** à celui
de la release précédente (`SHA256 584c2b4a369e83784a9af189787f349a92dea6c4a2173b3a2a1e87776088e150`).
Un test de non-régression compare les mattes bornées au raster plein cadre sur
les 14 formes de la scène réelle ; il a détecté et permis de corriger un calcul
de marge qui additionnait mal `feather` et `falloff`.

Les phases 2 et 3 restent utiles pour les comps encore plus lourdes :
signatures incrémentales, séparation formelle `viewer2d_dirty` / `scene3d_dirty`,
tuiles ou raster GPU, HUD performance et feedback proxy explicite.
