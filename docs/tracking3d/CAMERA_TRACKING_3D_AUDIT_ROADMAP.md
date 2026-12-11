# Audit et roadmap — Camera Tracking 3D

Statut : **audit livré, plan en attente de validation**. Aucun code applicatif n’a été modifié pendant cette passe. La release `ux-max` reste inchangée.

Date : 2026-12-06  
Périmètre : chantier séparé de l’optimisation GUI, tâche `#741`.

---

## 1. Méthode

L’audit a porté sur :

* l’implémentation native : `src/engine/tracking3d.rs`, `src/engine/tracking3d_adapter.rs`, `src/engine/tracking3d_solve.rs` ;
* le nœud utilisateur : `NodeKind::CameraTracker3D` dans `src/model/node.rs` ;
* le chemin d’action : `Action::SolveCameraTracker` dans `src/ui/mod.rs`, `camera_tracker3d_controls()` dans `src/ui/params.rs`, `SlateApp::solve_camera_tracker()` dans `src/app.rs` ;
* les tests dédiés : 9 tests dans `tracking3d.rs`, 9 dans `tracking3d_adapter.rs`, 4 dans `tracking3d_solve.rs`, soit **22 tests unitaires** ;
* les workflows publics de 3DEqualizer, PFTrack, Blender et COLMAP comme références de comparaison.

Aucune mesure de performance sur métrage réel n’a encore été faite : le projet ne contient pas de plan de tournage annoté avec vérité-sol. Les critères ci-dessous sont donc des **objectifs de validation**, pas des résultats déjà atteints.

---

## 2. État actuel

### 2.1 Chaîne de données

```text
Tracking2D (courbe Value::Points, Y bas)
        │
        └─> adapt_tracker_graph()  ──> TrackObservation { frame, track, x, y, weight }
                                          │
Camera3D (focal, aperture, projection) ───┤
                                          └─> solve_camera_tracks()
                                                    │
                                                    └─> CameraPose / points 3D / inliers
                                                              │
                                                              └─> write_camera_keys()
                                                                        │
                                                                        └─> Camera3D translate_*, rotate_*
```

Le solve est une **action explicite** : il n’est jamais déclenché pendant le rendu. C’est un bon choix, car il modifie un autre nœud et doit rester une transaction undo distincte.

### 2.2 Ce qui est déjà solide

* Conventions cohérentes entre tracker 2D, rayons caméra et projection : pas de flip Y parasite ; le test `solver_rays_and_tracker_coordinates_use_the_same_origin()` le verrouille.
* Solveur robuste : RANSAC déterministe, score par nombre d’inliers, multistart, refinement alterné caméra/points.
* Évaluation bidirectionnelle 2D disponible en amont ; `track_confidence` devient `TrackObservation.weight` dans l’adaptateur.
* Kabsch pondéré, triangulation moindres carrés, seed multiple pour éviter un mauvais minimum local.
* Survey mathématiquement présent dans `solve_camera_tracks()` : avec des points mesurés, le solve devient métrique et orienté.
* Rapport utilisateur minimal mais réel : `solve_status`, `solved_frames`, `inliers`, `rejected`, `rms_error_px`.
* Les tests synthétiques couvrent déjà PnP, outliers, triangulation, poids faibles, écriture des clés et solving de bout en bout.

### 2.3 Limites structurelles observées

| ID | Gravité | Constat | Impact |
|---|---|---|---|
| A1 | Élevée | `survey_anchored` vaut toujours `false` dans `CameraSolveSettings::from_node()` ; aucun socket ni paramètre Survey n’est exposé. | Le nœud utilisateur ne sait pas produire un solve métrique, alors que le moteur le sait. Échelle et orientation restent arbitraires. |
| A2 | Élevée | Modèle de lentille strictement sténopé : `focal`, `aperture`, `projection`. Aucun `k1/k2/k3`, `p1/p2`, principal point ni sensor-fit. | Impossible de solver correctement un objectif réel déformé ; la reprojection reste biaisée sur les bords. |
| A3 | Élevée | Le solve tourne sur le thread UI dans `solve_camera_tracker()`. | Sur un plan long, cliquer « Solve Camera » peut geler l’application. Aucun progrès ni annulation. |
| A4 | Moyenne | Le score RANSAC compte un outlier comme `bool`, sans utiliser `TrackObservation.weight`. | Une track de faible pertinence mais corrompue peut consommer un vote d’inlier. Les poids 2D ne protègent que Kabsch, pas la robustesse. |
| A5 | Moyenne | La triangulation est non pondérée. | Les vues de mauvaise qualité comptent autant que les bonnes. |
| A6 | Moyenne | `MIN_PNP_POINTS = 6` partout. | Conservateur : avec intrinsèques connus, 3–4 points suffiraient souvent. Les plans pauvres en tracks échouent trop tôt. |
| A7 | Moyenne | Bootstrap monodulaire : frame 0 épinglée, recherche de 8 profondeurs, pas de test de dégénérescence homographique. | Risque de branche miroir ou de faux solve sur plan faible parallaxe. Le solveur peut converger vers un résultat stable mais faux. |
| A8 | Moyenne | Une clé linéaire est écrite à chaque frame résolue, sans lissage ni élagage. | Trajectoire bruitée, courbe d’animation lourde, interpolation linéaire sur les trous. |
| A9 | Moyenne | Aucune visualisation des résidus ni overlay de reprojection dans le Viewer. | L’artiste ne voit pas quelles tracks ont été rejetées ; l’itération « corriger puis re-solver » est aveugle. |
| A10 | Moyenne | Aucun export caméra/points/lentille. | Pas d’interopérabilité avec Nuke, Blender, 3DEqualizer, PFTrack ou COLMAP. |
| A11 | Faible | `track` est l’index du point dans la liste. | Si un utilisateur réordonne les points d’un tracker, les identités de tracks changent entre les keys. |
| A12 | Faible | Intrinsèques échantillonnés une seule fois à `frame_start`. | Une focale animée n’est pas prise en compte. |
| A13 | Faible | Si la caméra cible est sous un `Transform3D`, les clés sont écrites en local. | Comportement défendable, mais non explicité dans le rapport. |

---

## 3. Comparaison avec les références

| Outil | Force de référence | Écart actuel de Noda |
|---|---|---|
| **3DEqualizer** | Survey points de première classe, solve 2D/3D pondéré, calibration de lentille, multi-caméra, scripts d’export riches. | Le moteur a la base mathématique du survey, mais aucun UI ni socket. Une seule caméra, aucun export. |
| **PFTrack** | Calibration et gestion de distorsion intégrées, survey/orientation tools, reconstruction de scène, output « pipeline-ready ». | Autotrack avec score de pertinence est un bon début, mais il manque calibration, distortion, survey UI et exports. |
| **Blender** | Solve caméra + refinement accessibles, paramètres de lentille, coefficients de distorsion, statistiques de solve. | Le bouton « Solve Camera » et le RMS existent ; il manque refinement interactif, stats par track et modèle de lentille déformée. |
| **COLMAP** | Modèle sparse explicite : `cameras.txt`, `images.txt`, `points3D.txt`, modèles `SIMPLE_PINHOLE`, `PINHOLE`, `SIMPLE_RADIAL`, etc. | Aucun format d’échange. Le export devrait au minimum pouvoir produire un modèle COLMAP lisible. |

Lecture : Noda a déjà le **noyau mathématique**, mais pas encore le **produit de matchmoving**. Le prochain saut doit donc être orienté instrumentation, contraintes et interopérabilité, plutôt que réécriture du solveur.

---

## 4. Critères de validation mesurables

### 4.1 Synthétique — à ajouter avant tout métrage réel

| Critère | Protocole | Cible |
|---|---|---|
| Reprojection sans bruit | Caméra et 20 points connus, 30 frames, aucun bruit. | RMS < 0,5 px ; translation < 0,05 unité ; rotation matricielle < 0,01. Déjà couvert en partie. |
| Robustesse au bruit | Bruit gaussien 0,5 px sur toutes les observations. | RMS final < 1,5 px ; dérive de translation < 5 % entre frame 1 et frame 30. |
| Outliers pondérés | 20 % de tracks corrompues, dont la moitié avec `weight = 0,05`. | ≥ 80 % des outliers rejetés ; les outliers faiblement pondérés ne comptent pas comme inliers majoritaires. |
| Survey métrique | Points survey connus, échelle multipliée par 7, axe « up » tourné de 30°. | Erreur d’échelle < 2 % ; erreur d’axe < 2°. |
| Distorsion radiale | `k1 = -0,12`, `k2 = 0,03`, points près des bords. | RMS après undistort < 1 px ; pose retrouvée dans la tolérance sans bruit. |
| Faible parallaxe | Points quasi planaires, mouvement dominant en translation. | Le solveur doit **signaler** la dégénérescence, pas retourner une pose confiante fausse. |
| Stabilité de branch | Deux caméras symétriques possibles. | Le seed et le survey doivent sélectionner la même branche sur 10 exécutions répétées. |

### 4.2 Métrage réel — scénarios d’acceptation

1. **Plan statique grand-angle, 24 mm, 80 frames, 25 tracks.** Cible RMS < 2 px, pas de saut > 5 px entre frames consécutives.
2. **Plan handheld 35 mm, 120 frames, 40 tracks autotrackées.** Cible RMS < 2,5 px, au moins 70 % d’inliers, overlay de reprojection lisible.
3. **Dolly avec forte parallaxe, 60 frames, 30 tracks + 6 points survey.** Cible échelle < 3 % par rapport à la mesure, axe up < 3°.
4. **Plan faible texture / greenscreen, 50 frames, 15 tracks.** Le solveur doit soit réussir avec RMS < 3 px, soit refuser avec un message explicite, jamais produire une caméra plausible mais fausse.
5. **Plan avec objectif déformé connu.** Après saisie des coefficients, RMS doit tomber sous 2 px ; sans coefficients, l’augmentation du RMS doit être visible dans le rapport.

### 4.3 Performance et UX

* Le clic « Solve Camera » ne doit pas bloquer l’UI plus de **100 ms**. Le travail réel passe en tâche de fond avec progrès et annulation.
* Objectif initial : 100 frames × 40 tracks en moins de **3 s** sur la machine de référence, après profiling. À mesurer avant optimisation.
* Chaque solve reste **une seule étape undo**, y compris la création automatique de caméra.
* Le rapport doit afficher : frames résolues, trous, inliers/rejected, RMS global, RMS par track, badge « échelle arbitraire » et avertissement dégénérescence.

---

## 5. Plan priorisé

### P0 — Sécurité et lisibilité (à valider en premier)

1. **Instrumentation du solve**
   * Ajouter `SolveDiagnostics` : RMS par frame, RMS par track, flags inliers, trous, branche/scale note.
   * Overlay Viewer : points projetés, vecteurs résiduels, couleur inlier/outlier.
   * Fichiers : `tracking3d.rs`, `tracking3d_solve.rs`, `src/ui/viewer.rs`, `src/ui/params.rs`.

2. **Poids réellement robustes**
   * Le score RANSAC doit utiliser `weight` dans le compte d’inliers et le RMS.
   * Triangulation pondérée par `weight` et par le résidu de chaque vue.
   * Fichiers : `tracking3d.rs`.

3. **Solve non bloquant**
   * Extraire le solve dans un job avec `SolveRequest` / `SolveProgress` / `SolveResult`, bouton Cancel.
   * Garder l’écriture des clés sur le thread UI, en une transaction undo.
   * Fichiers : `src/app.rs`, `src/ui/params.rs`, nouveau module `src/engine/tracking3d_job.rs`.

4. **Refus explicite des cas dégénérés**
   * Détecter planéité / faible parallaxe et ambiguïté miroir ; retourner un statut d’échec documenté.
   * Fichiers : `tracking3d.rs`, `tracking3d_solve.rs`.

### P1 — Productivité matchmove

5. **Survey UI**
   * Socket `Survey` sur `CameraTracker3D`, ou sous-nœud `SurveyPoint3D`.
   * Contraintes minimales : distance connue, axe up, plan ground, point fixé.
   * Exposer `survey_anchored` et retirer le badge « échelle arbitraire » quand le solve est métrique.
   * Fichiers : `src/model/node.rs`, `tracking3d_solve.rs`, `src/ui/params.rs`.

6. **Modèle de lentille déformée**
   * Ajouter `k1/k2/k3`, `p1/p2`, principal point optionnel au modèle caméra.
   * Undistort les observations avant solve ; redistort pour l’overlay si nécessaire.
   * Fichiers : `src/engine/scene/camera.rs`, `tracking3d.rs`, `tracking3d_adapter.rs`.

7. **Lissage et écriture des clés**
   * Options : `Smooth Keys`, `Key Every N Frames`, `Fill Gaps`, `Max Jump`.
   * Cible de RMS raisonnable avant d’écrire, pour éviter de figer du bruit.
   * Fichiers : `tracking3d_solve.rs`.
   * Implémenté : `max_jump` est un multiplicateur du pas typique (quartile bas), avec plancher lié à l’amplitude du canal ; `0` désactive le garde-fou. Le RMS reste rapporté dans le statut, sans seuil de rejet automatique.
   * Les clés lissées, comblées, écrétées et éclaircies sont écrites en une seule transaction undo, même quand le solve s’exécute en tâche de fond.

8. **Exports**
   * Priorité 1 : CSV générique + script Blender + COLMAP `cameras.txt` / `images.txt` / `points3D.txt`.
   * Priorité 2 : `.chan` Nuke, `.txt` générique 3DE/PFTrack.
   * Fichiers : nouveau `src/engine/tracking3d_export.rs`, `src/ui/params.rs`.
   * Implémenté : le solve stocke un instantané JSON autonome (`solve_data`) ; l’inspecteur propose CSV, Blender et COLMAP. Blender reconstruit une caméra avec des clés de matrice linéaires et conversion +Y→+Z. COLMAP convertit les quaternions en convention +Z avant, ignore les frames non résolues et n’écrit que des pistes d’au moins deux observations.

### P2 — Robustesse avancée

9. Seuils adaptatifs PnP (3–6 points) avec tests de dégénérescence.
10. Bundle adjustment global partageant intrinsèques et points, plutôt que alternance locale.
11. Calibration de lentille à partir de lignes droites.
12. Multi-caméra et rigs, en s’inspirant du format `rigs.txt` / `frames.txt` de COLMAP.
13. IDs de tracks stables par identifiant explicite plutôt que par index de liste.

### P3 — Différé tant que P0/P1 ne sont pas validés

* Solve GPU ou préconditionnement parallèle.
* Détection automatique de focal à partir d’un guessing initial.
* Reconstruction de scène et export mesh, inspiré de PFTrack/COLMAP.

---

## 6. Tests de régression à écrire après validation

Ces tests sont **spécifiés ici, pas encore implémentés** pour respecter la règle « pas de code avant validation du plan ».

```text
weighted_ransac_uses_confidence_for_inlier_votes
weighted_triangulation_favours_high_confidence_views
survey_anchor_recovers_scale_and_up_axis
radial_distortion_solve_recovers_pose_and_residual
low_parallax_reports_degenerate_instead_of_false_pose
mirror_branch_is_stable_across_repeated_solves
key_writer_thins_frames_and_marks_gaps
stable_track_ids_survive_point_reordering
export_roundtrip_keeps_reprojection_under_half_pixel
solve_job_cancel_restores_undo_state
```

---

## 7. Décisions à valider avant implémentation

1. **Modèle de lentille** : placer les coefficients de distorsion dans `Camera3D` ou uniquement dans `CameraTracker3D` ? Recommandation : dans `Camera3D`, pour que le rendu 3D et le solve partagent la même vérité.
2. **Survey** : socket `Survey` sur le solveur ou nœud `SurveyPoint3D` séparé ? Recommandation : socket sur le solveur pour P1, sous-nœud plus tard si plusieurs setups sont nécessaires.
3. **Priorité d’export** : recommandation `CSV + Blender + COLMAP` d’abord, `.chan` et formats 3DE/PFTrack ensuite.
4. **Solve en tâche de fond** : recommandation oui dès P0, même si le calcul reste mono-thread dans un premier temps.
5. **Seuil d’acceptation réel** : recommandation RMS < 2 px sur plan 24 mm contrôlé avant de considérer le solveur comme production-ready.

---

## 8. Snapshot

Un snapshot d’audit non invasif est conservé dans :

```text
Developpement/versions/2026-12-06-camera-track-3d-audit/
```

Il contient ce document et un `VERSION.md` avec les empreintes des fichiers sources audités. Aucun binaire ni release n’a été régénéré : la dernière release validée reste `dist/Noda-Portable-2026-12-06-ux-max.zip`.
