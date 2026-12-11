# Cadre d'audit UX — Noda

Date : 2026-12-06
Statut : audit **lecture seule**. Aucune modification de code produit tant que le
rapport consolidé n'est pas validé par l'utilisateur.

## 1. Objectif

Le logiciel donne une impression de lenteur et d'hésitation, en particulier lors de
la création d'un node **Card 3D**. Avant toute correction, il faut :

1. identifier les **points de blocage** réels (et non supposés) ;
2. identifier les **ralentissements potentiels** sur l'ensemble des interactions ;
3. identifier les **gestions de fonctions améliorables** (ergonomie, feedback, cohérence) ;
4. produire un rapport **priorisé**, appuyé sur des preuves dans le code, avec des
   scénarios de mesure reproductibles.

## 2. Périmètre

| Zone | Fichiers principaux | Tâche |
|---|---|---|
| Node Graph | `src/ui/graphview.rs` (3902 l.) | #749 |
| Tools / shelf | `src/ui/shelf.rs` (728 l.) | #749 |
| Dope Sheet | `src/ui/anim.rs` (2850 l.) | #750 |
| Graph Editor | `src/ui/anim.rs` | #750 |
| Paramètres / inspecteur | `src/ui/params.rs` (4106 l.) | #751 |
| Timeline | `src/ui/timeline.rs` (604 l.) | #751 |
| Boucle d'événements / rendu | `src/app.rs` (7508 l.), `src/engine/mod.rs` (6499 l.) | #752 |
| Viewer / viewport 3D (contexte) | `src/ui/viewer.rs`, `src/ui/viewport3d.rs` | #749 / #752 |

Hors périmètre pour l'instant : `src/ofx`, `src/gpu`, `src/engine/ocio` (sauf s'ils
apparaissent sur un chemin chaud d'interaction).

## 3. Méthode

### 3.1 Parcours utilisateur (user journeys)

Chaque finding doit être rattaché à un parcours concret, par exemple :

- **J-CARD3D** — Tools → clic sur Card 3D → insertion dans le graphe → activation
  de la vue 3D → compilation de scène → reconstruction viewer/vignette → repaint.
- **J-DRAG** — survol → press → drag → release → sélection → prochain drag.
- **J-ZOOM** — zoom molette → culling → repaint → hit-test.
- **J-KEY** — Dope Sheet → sélection de clé → déplacement → release → invalidation.
- **J-CURVE** — Graph Editor → sélection → drag tangente → release.
- **J-PARAM** — inspecteur → slider → drag → release → rebuild.
- **J-TL** — Timeline → scrubbing → refresh viewer.
- **J-PLAY** — lecture → avance frame → rendu.

### 3.2 Grille de lecture d'un finding

Chaque finding doit contenir, sans exception :

| Champ | Contenu attendu |
|---|---|
| `id` | `UX-<ZONE>-<n>` |
| `parcours` | identifiant de parcours (§ 3.1) |
| `symptôme` | ce que l'utilisateur perçoit, en une phrase |
| `preuve` | `fichier:ligne` + extrait significatif |
| `travail bloquant` | ce qui s'exécute sur le thread UI pendant l'interaction |
| `coût par frame` | nature du coût (O(n) nœuds, O(pixels), sérialisation, allocation…) |
| `hypothèse` | cause probable, formulée comme hypothèse vérifiable |
| `mesure` | scénario reproductible + métrique attendue (frame time, latence clic→pixel) |
| `feedback` | présence / absence / délai du feedback visuel |
| `friction cognitive` | raccourcis, découvrabilité, cohérence, erreurs possibles |
| `sévérité` | 1 (gêne) → 5 (bloquant) |
| `fréquence` | 1 (rare) → 5 (chaque geste) |
| `confiance` | haute / moyenne / faible (qualité de la preuve) |
| `correctif proposé` | piste de correction, sans l'implémenter |
| `test de non-régression` | test à écrire pour verrouiller le comportement |

### 3.3 Critères de qualité UX évalués

1. **Réactivité** — latence entre l'entrée utilisateur et le retour visuel.
2. **Continuité** — absence de gel pendant un geste continu.
3. **Fiabilité du geste** — un press→drag→release doit toujours aboutir.
4. **Feedback** — l'utilisateur doit voir immédiatement que l'action est prise en compte.
5. **Prévisibilité** — même comportement quel que soit le contexte (zoom, sélection).
6. **Découvrabilité** — la fonction est-elle trouvable sans documentation ?
7. **Cohérence** — mêmes conventions entre Node Graph, Dope Sheet, Timeline.
8. **Récupération** — annulation, reset, retour à l'état stable après une erreur.
9. **Charge cognitive** — nombre d'actions pour accomplishir une tâche courante.

### 3.4 Ce qui est explicitement interdit

- Modifier le code produit.
- Proposer une refonte sans preuve mesurée.
- Inventer des chiffres de performance non mesurés : si une mesure manque, écrire
  `mesure : à instrumenter`.
- Étendre le périmètre au-delà des zones listées.

## 4. Livrable

`docs/ux/UX_AUDIT_REPORT.md` — rapport consolidé, trié par priorité
(sévérité × fréquence), avec pour chaque finding la grille complète du § 3.2, et en
tête une **liste des 10 problèmes les plus coûteux** avec le correctif proposé.

Rapports intermédiaires par zone :

- `docs/ux/audit-nodegraph-tools.md`
- `docs/ux/audit-animation.md`
- `docs/ux/audit-params-timeline.md`
- `docs/ux/audit-eventloop-render.md`

## 5. Définition de « prioritaire »

Score = `sévérité × fréquence`, pondéré par la confiance :

- confiance haute : score plein ;
- confiance moyenne : score × 0,8 ;
- confiance faible : score × 0,5, et le finding est classé « à instrumenter ».

Les findings de catégorie **fiabilité du geste** ou **blocage du thread UI** sont
remontés d'office en tête, quel que soit le score, car ils détruisent la confiance
dans le logiciel.

## 6. Point d'entrée prioritaire

Le parcours **J-CARD3D** est le point d'entrée obligatoire de l'audit #749 :
c'est le symptôme explicitement signalé par l'utilisateur. Il faut le tracer
étape par étape avec un point de mesure à chaque frontière :

```
clic Tools
  → Action::AddNodeAuto / création du node
    → insertion dans le graphe (position, auto-connexion)
      → activation de la vue 3D
        → compilation de scène
          → reconstruction viewer / vignette
            → repaint
```

Tout travail synchrone sur le thread UI dans cette chaîne est un finding de
sévérité ≥ 4.
