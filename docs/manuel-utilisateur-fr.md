# Noda — Mode d’emploi

*Manuel utilisateur — version 0.22. Les noms de nodes et de paramètres
conservent leur libellé exact de l’interface anglaise ; les descriptions sont
en français. La version anglaise se trouve dans [`docs/user-manual-en.md`](user-manual-en.md).*

## 1. À propos de Noda

Noda est un compositeur nodal en Rust. Il importe des images fixes, des
séquences et des vidéos, applique des opérateurs 2D et 3D, puis écrit le
résultat vers le viewer ou vers le disque. Le projet est un fichier JSON
`.noda` : il contient le graphe, les paramètres, les clés d’animation, les
expressions et les réglages de couleur. Les anciens projets `.slt`, `.slate`,
`.shk`, `.cfp` et `.json` peuvent encore être ouverts.

La distribution portable Windows fonctionne sans installation ni droits
administrateur. `noda.exe --selftest` rend une image de référence et permet de
vérifier rapidement une installation. Le moteur lit les EXR multicanaux, les
séquences DPX/TIFF et, avec FFmpeg, les films et les codecs de sortie.

## 2. Principes fondamentaux

### 2.1 Le graphe est la composition

Un node est un opérateur ; une liaison (« noodle ») transmet une image ou des
données. L’évaluation est *pull-based* : le viewer ou le FileOut demande une
frame à son entrée, chaque node ne calcule que ce dont il a besoin, et un cache
LRU borné évite de recalculer les branches inchangées. Le cache est indexé par
`(node, frame, largeur, hauteur)`.

Il n’existe pas de « scène 3D » séparée : une scène est une **lecture du
graphe**. `Scanline Render` consulte un `3D Scene`, lequel rassemble caméra,
plans, lumières et transformations. Le résultat redevient une image RGBA
ordinaire, consommable par n’importe quel node 2D.

### 2.2 Image linéaire, flottante et prémultipliée

Le moteur travaille en RGBA `f32` linéaire **prémultiplié**, au format par
défaut de 1920 × 1080. Les contrôles de couleur opèrent sur des valeurs
« straight », puis repassent en prémultiplié. L’exposition est exprimée en
stops (`×2^ev`).

Pendant les manipulations, le viewer utilise un proxy plein / ½ / ¼ ; il
revient en pleine résolution après une courte inactivité. Les paramètres
exprimés en pixels sont mis à l’échelle avec le proxy, puis le viewer rétablit
le format logique, ce qui garde le cadrage stable pendant les drags.

### 2.3 Masque universel et Strength

Presque chaque node possède un connecteur **Mask / Matte**. Le canal pilotant
le matte se choisit dans la section **Mask** de l’inspecteur : Alpha, Red,
Green, Blue ou Luminance, avec **Invert** et un mode de composition
(**Multiply**, **Add**, **Subtract**). Le matte mélange l’entrée non modifiée
avec le résultat traité ; pour un générateur, l’état « non modifié » est
transparent.

Le réglage final **Strength** fait l’interpolation entre l’image d’entrée et
le résultat du node : 1 applique l’effet, 0 ne change rien. Strength est
appliqué avant le masque. `FileOut` et `Viewer` n’ont pas de Strength.

### 2.4 Connecteurs et lecture du graphe

Les ports sont disposés pour une lecture verticale : l’entrée principale
(**Input**, **Source**, **Background/B**) est en haut, le premier plan
(**Foreground/A**) à gauche, le masque à droite, la sortie en bas. Les noodles
partent du bas et aimantent l’entrée compatible la plus proche dans un rayon
de 28 px. Le code couleur distingue les types de sockets : image, matte et
données (tracks, scène, matériau, caméra).

Un `Ctrl`+clic sur un noodle insère un `Null`. Glisser un node existant sur un
noodle l’insère entre les deux extrémités. `Alt`+clic sur un port ou un noodle
supprime la liaison. Glisser un générateur de matte (Roto, Cryptomatte, Key)
sur le corps d’un node le connecte directement à son entrée Mask.

### 2.5 Paramètres, clés et expressions

Tous les paramètres — nombres, couleurs, Vec2, textes, listes, points, courbes
et chemins — peuvent être animés. Une clé contient une frame exacte, une
valeur typée, une interpolation et des poignées Bezier facultatives. Les modes
sont **Constant**, **Linear**, **Smooth** et **Bezier**. Les courbes peuvent
dépasser la valeur des clés si les poignées sont tirées au-delà.

Le **Dope Sheet** donne une ligne par canal et une barre d’extrait par node ;
le **Curve Editor** affiche une arborescence de canaux et une courbe griddée.
Les courbes, clés et poignées Bezier utilisent des couleurs d’axe fixes : X/R
en rouge pur, Y/G en vert pur et Z/B en bleu pur. Les paramètres scalaires
nommés selon un axe — `Translate X`, `Rotate Z`, `X Scale`, `radius_y`, etc. —
suivent les mêmes couleurs ; les paramètres sans axe gardent la palette neutre.
La molette zoome autour du
pointeur, le clic molette déplace la vue, `F` cadre la sélection et `A`
sélectionne tous les canaux visibles.

Un paramètre peut aussi porter une expression native ou Python. La console
**Script** permet d’appeler des nodes et des paramètres par leur nom de classe
(« class name »), par exemple `Blur1.radius`. Les expressions sont évaluées
avant les clés et partagent le même cache de rendu.

### 2.6 Couleur et display

Noda intègre son propre moteur compatible OpenColorIO. La configuration ACES
officielle est embarquée, donc aucune installation externe n’est nécessaire.
L’espace de travail, le device d’affichage, la vue et le chemin de config sont
enregistrés **dans le projet** : deux machines voient la même image.

Le menu **View:** du viewer choisit la vue OCIO. Les formats display-referred
(PNG, TIFF, TGA, DPX, films) passent par cette transformation. L’EXR reste
linéaire et prémultiplié : y cuire une transformation d’affichage détruirait
le rendu. Le node `ColorSpace` convertit entre espaces nommés de la config.

### 2.7 Sortie et rendu

`FileOut` est un sink terminal : une seule entrée image, ni Masque ni sortie.
Son inspecteur propose **Render** pour la frame courante et **Range** pour la
plage de rendu. Avant l’écriture, l’image est ajustée au format du projet ; un
plate 4K dans un projet 1080p est donc redimensionné et l’opération est
signalée dans la barre d’état.

Les formats disponibles incluent PNG 8/16 bits, TIFF 8/16 bits, TGA, EXR
half/float, DPX, MP4 H.264/H.265, MOV ProRes 422 LT/HQ, ProRes 4444, DNxHD et
Qt RLE. La syntaxe `####` dans un chemin insère le numéro de frame zéro-paddé ;
`%04d` est accepté. Les films sont écrits par un seul processus FFmpeg en
flux continu.

### 2.8 Performance et undo

Les boucles pixel utilisent Rayon. Les octets de preview sont mis à l’échelle
avant conversion en f32, et le cache d’images garde la frame la plus récente
même si elle dépasse son budget. Un drag complet (node, gizmo, slider, point
de grille) forme une seule étape d’undo ; une analyse de tracker entière aussi.
L’historique conserve 32 éditions. La lecture, la sélection et le choix du
viewer ne consomment pas d’historique.

## 3. Interface

| Zone | Rôle |
| --- | --- |
| Menu haut | File, Edit, Tools, Viewers, Render, Workspace, Help. |
| Node View | Graphe, Dope Sheet et Curve Editor. Clic ou drag dans le vide désélectionne ; `F` cadre ; `J` ouvre les bookmarks, `Ctrl+J` en ajoute un. |
| Viewer | Image, alpha, LUT, exposition, gamma, vue OCIO, zoom/pan, sonde de pixel. Les onglets 3D proposent 1, 2 ou 4 vues et des gizmos. |
| Tools | Tablette à neuf catégories : Image, Color, Filter, Key, Layer, Transform, 3D, Other, OFX. Clic droit dans le graphe ouvre la même liste dans un menu cherchant et groupé par catégorie. |
| Parameters | Inspecteur du node sélectionné : Controls, sections propres, Mask, Inputs, Strength. Onglets Script, Project et Info. |
| Timeline | Transport, frame courante, règle, marqueurs In/Out, progression de rendu. `B` sans sélection ouvre les réglages projet. |

Quatre workspaces sont disponibles via le menu **Workspace**. Chaque panneau
peut être détaché dans une vraie fenêtre Windows, redimensionné, maximisé puis
re-docké ; leur disposition est mémorisée dans `preferences.json`, pas dans le
projet. `Ctrl+Space` ouvre un viewer plein écran avec seulement la timeline.

L’en-tête du Viewer possède aussi un bouton **Duplicate**, repris dans le menu
**Viewers → Duplicate Viewer Window**. Il ouvre une seconde fenêtre permanente
**Viewer — Control** qui suit le resultat du Viewer actif, la frame, le canal et
les réglages d’affichage. Cette fenêtre est en lecture seule : ni outils, ni
gizmos, ni sélection, et son cadrage indépendant ne modifie pas le Viewer de
travail. Placez-la sur un écran de contrôle, continuez à manipuler les masques
ou les objets 3D dans le Viewer principal, et les deux fenêtres montrent la
même image reconstruite. Sa position, sa taille et son état maximisé sont
mémorisés par workspace ; fermez-la avec **Close**, le menu ou la croix native.

### Raccourcis principaux

| Touche | Action |
| --- | --- |
| `Ctrl+N` / `Ctrl+O` / `Ctrl+S` | Nouveau / ouvrir / sauvegarder |
| `Ctrl+Z` / `Ctrl+Shift+Z` / `Ctrl+Y` | Undo / redo |
| `Ctrl+C` / `Ctrl+V` | Copier / coller des nodes dans le presse-papiers interne |
| `Alt+I` | Créer une instance (clone à knobs partagés) du node sélectionné |
| `Suppr` / `Backspace` | Supprimer la sélection |
| `Espace` | Lecture / arrêt |
| `B` | Bypass du node sélectionné, ou onglet Project si rien n’est sélectionné |
| `F` | Cadrer la sélection, ou tous les nodes, ou la plage de la timeline |
| `A` | Basculer Graph ↔ éditeur d’animation |
| `K` | Keyer tous les paramètres du node sélectionné |
| `M` / `V` / `O` / `G` / `T` | Ajouter Merge / Viewer / Roto / Grade / Transform |
| `1`–`9` | Afficher le Viewer correspondant |
| `Shift+X` | Inverser Foreground et Background d’un Merge/Under/ZCompose/Lightwrap |
| `Ctrl+click` noodle | Insérer un Null |
| `Alt+click` port | Déconnecter |

La liste complète et maintenue des raccourcis est
`docs/KEYBOARD-SHORTCUTS.md`. Elle est incluse dans chaque ZIP portable et doit
être mise à jour dans le même commit que toute modification de raccourci.

## 4. Flux de travail typiques

### 4.1 Compositer un plan

1. Ajouter `FileIn` et choisir le fichier ou la séquence ; cocher **Image Sequence**
   pour une suite numérotée, puis régler First/Last/Step et Timeline Start.
2. Ajouter un `Key` (LumaKey, ChromaKey, DiffKey, Speck ou Cryptomatte) et
   connecter son matte à l’entrée Mask du `Merge`.
3. Ajouter le `Background` ou le plate de fond dans l’entrée Background du
   `Merge`, l’élément keyé dans Foreground.
4. Corriger avec `Grade` / `ColorCorrect` / `Transform`, puis envoyer vers un
   `Viewer` et terminer par un `FileOut`.
5. Régler **Render Range** dans l’onglet Project, puis cliquer **Range** sur le
   FileOut.

### 4.2 Stabiliser ou suivre

1. Sélectionner `Tracking2D`, placer les points dans le viewer et lancer
   Track Backward / Forward / Both. Ajuster la taille de motif et de recherche.
2. connecter la sortie Tracks à un `Transform` ou exporter vers un
   `CameraTracker3D` dans les builds qui l’autorisent.
3. `PlanarTracker` fonctionne de la même manière avec quatre coins et propose
   corner pin, stabilisation ou translation de centroïde.

### 4.3 Monter une scène 3D

1. Créer `3D Scene` ; y brancher un `3D Camera` sur CAM.
2. Ajouter `3D Card`, `3D Light`, `3D Model`, `3D Text`, `3D Particles` et/ou
   `3D Projector` sur les entrées Object.
3. Utiliser `Transform 3D` comme pivot parent et `3D Material` comme surcharge
   PBR d’un modèle.
4. Brancher le hub sur l’entrée Scene de `Scanline Render`. L’image obtenue
   peut ensuite passer par n’importe quel node 2D.

Sur `3D Camera`, `3D Projector`, `3D Card`, `3D Text`, `3D Light`, `3D Model` et
`3D Particles`, les tiroirs Translate et Rotate n’ont pas de case **Link X/Y**.
Le tiroir Scale — ou Size pour 3D Card — porte une case **Lock Scale**,
également visible dans la barre d’outils de la vue 3D. Verrouiller rend le
curseur et le gizmo de scale inertes ; la saisie numérique reste possible.

La vue 3D propose **Textured** et **Lit**. Les plans et les modèles montrent
leur plaque de couleur, et les lumières de la scène colorent et atténuent les
surfaces ; le wireframe reste dessiné par-dessus pour conserver les poignées
d’édition. Le texte 3D n’a pas de plaque : en mode `Mesh`, il apparaît comme un
solide ombré dès que **Fill** est activé. Le rendu final reste produit par
`Scanline Render`.

### 4.4 Travailler avec les instances

`Alt+I` crée une tuile séparée dont les knobs restent liés au node maître et
aux autres instances de la même famille. Les câbles d’entrée restent propres à
chaque instance. Le badge ambre **I** identifie l’instance ; l’inspecteur
propose **Detach** (équivalent Nuke Declone). Supprimer le maître rend les
instances indépendantes. `Ctrl+C` / `Ctrl+V` produisent toujours des nodes
indépendants.

## 5. Catalogue des nodes

Les sections suivantes décrivent les 94 types définis dans le modèle, y compris
quelques nodes hérités qui ne figurent plus dans l’étagère. « Connecteurs »
donne l’ordre exact des sockets dans le graphe. `Mask` désigne le connecteur de
matte universel ; les autres noms correspondent aux libellés visibles sur le
node. Les réglages listés sont les libellés exacts de l’inspecteur, à
l’exception des réglages universels **Mask Channel**, **Invert Mask**,
**Mask Combine**, **Strength** et **Accelerate Preview**, déjà expliqués plus
haut.

### 5.1 Image

#### `FileIn`

- **Rôle :** Lire une image fixe, une vidéo ou un jeu complet de canaux EXR depuis le disque.
- **Connecteurs :** `Mask`
- **Réglages :** `File`, `Premultiply`, `Input Space`, `Sequence › Image Sequence`, `Sequence › First File`, `Sequence › Last File`, `Sequence › Frame Step`, `Sequence › Timeline Start`.

#### `FileOut`

- **Rôle :** Écrire le résultat de l’arbre sur le disque.
- **Connecteurs :** `Input`
- **Réglages :** `File`, `Format`, `Frame Rate`.

#### `Background`

- **Rôle :** Aplat de couleur uniforme au format du projet.
- **Connecteurs :** `Mask`
- **Réglages :** `Colour`, `Use Project Format`.

#### `ColorWheel`

- **Rôle :** Roue chromatique générée.
- **Connecteurs :** `Mask`
- **Réglages :** `Radius`, `Saturation`, `Rotate`, `Value`.

#### `Ramp`

- **Rôle :** Dégradé linéaire entre deux couleurs.
- **Connecteurs :** `Mask`
- **Réglages :** `Colour A`, `Colour B`, `Start`, `End`.

#### `Noise`

- **Rôle :** Bruit de valeur fractal.
- **Connecteurs :** `Mask`
- **Réglages :** `Scale`, `Octaves`, `Seed`, `Monochrome`.

#### `Checkerboard`

- **Rôle :** Damier de contrôle pour vérifier les transformations.
- **Connecteurs :** `Mask`
- **Réglages :** `Colour A`, `Colour B`, `Cell Size`.

#### `Roto`

- **Rôle :** Formes de rotoscopie en calques, style Natron, avec plume et transformation.
- **Connecteurs :** `Source` · `Mask`
- **Réglages :** `Items › Shapes`, `Items › Active Shape`, `Active Shape › Shape`, `Active Shape › Enable Feather`, `Active Shape › Feather`, `Active Shape › Invert`, `Active Shape › Points`, `Output › Components`, `Output › Mix`, `Motion Blur › Motion Blur`, `Motion Blur › Shutter`, `Motion Blur › Shutter Offset`, `Viewer › Overlay Color`, `Paint › Paint Tool`, `Paint › Size`, `Paint › Hardness`, `Paint › Spacing`, `Paint › Opacity`, `Paint › Build Up`, `Paint › Pressure Opacity`, `Paint › Pressure Size`, `Paint › Pressure Hardness`, `Clone › Time Offset`, `Clone › Translate`, `Clone › Rotate`, `Clone › Scale`, `Clone › Center`, `Clone › Filter`, `Clone › Black Outside`, `Planar Track › Track Paint`, `Planar Track › Tracker Node`.

#### `Text`

- **Rôle :** Texte multiligne éditable : police, alignement, gras, soulignement, couleur et position.
- **Connecteurs :** `Mask`
- **Réglages :** `Text`, `Content`, `Frame Offset`, `TC Start`, `Font`, `Align`, `Bold`, `Underline`, `Size`, `Spacing`, `Line Spacing`, `Shear`, `Scale`, `Color`, `Position`.

#### `Viewer`

- **Rôle :** Verrouiller le viewer sur cette entrée pendant que d’autres nodes sont édités.
- **Connecteurs :** `A` · `B`
- **Réglages :** `Viewer Slot`, `Compare A/B`, `Wipe Position`.

#### `ContactSheet`

- **Rôle :** Disposer des clips ou des plages de frames en grille de contact.
- **Connecteurs :** `Input 1`
- **Réglages :** `Grid › Resolution`, `Grid › Columns / Rows`, `Grid › Gap`, `Grid › Center in Cell`, `Grid › Row Order`, `Grid › Column Order`, `Frames › Frame Range`, `Frames › Absolute Frame Range`, `Selection › Enable Selection`, `Selection › Selection Input`, `Selection › Selection Frame`.

#### `Precomp`

- **Rôle :** Rendre un projet .slt référencé ou ses frames pré-rendues.
- **Connecteurs :** aucun
- **Réglages :** `Project › Project File`, `Project › Output Node`, `Pre-render › Write Node`, `Pre-render › Pre-Render`, `Pre-render › Rendered Sequence`, `Pre-render › First Frame`, `Pre-render › Last Frame`, `Pre-render › On Error`.

#### `DrawMask`

- **Rôle :** Dessiner un masque spline, rectangle ou ellipse dans le viewer. Node hérité, migré vers Roto.
- **Connecteurs :** `Mask`
- **Réglages :** `Shape`, `Softness`, `Invert`, `Points`.

#### `Null`

- **Rôle :** Laisser passer l’image et plier la connexion dans le graphe.
- **Connecteurs :** `Input`
- **Réglages :** aucun réglage propre.

### 5.2 Color

#### `Add`

- **Rôle :** Ajouter une couleur constante.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Colour`.

#### `Brightness`

- **Rôle :** Appliquer un gain et un offset.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Gain`, `Offset`.

#### `ContrastLum`

- **Rôle :** Contraste autour d’un pivot de luminance.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Contrast`, `Pivot`.

#### `ContrastRGB`

- **Rôle :** Contraste indépendant par canal.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Contrast`.

#### `Gamma`

- **Rôle :** Appliquer une fonction puissance (gamma).
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Gamma`.

#### `Invert`

- **Rôle :** Produire le négatif de l’image.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Amount`.

#### `Fade`

- **Rôle :** Mettre l’opacité à l’échelle.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Opacity`, `Fade To`.

#### `Expand`

- **Rôle :** Relever le point noir.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Amount`.

#### `Compress`

- **Rôle :** Abaisser le point blanc.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Amount`.

#### `Clamp`

- **Rôle :** Limiter le signal à une plage donnée.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Low`, `High`.

#### `AdjustHSV`

- **Rôle :** Décaler teinte, saturation et valeur.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Hue`, `Saturation`, `Value`.

#### `HueCurves`

- **Rôle :** Rotation de teinte, saturation et gain.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Hue Rotate`, `Saturation`, `Gain`, `Mix`.

#### `ColorCorrect`

- **Rôle :** Étalonnage lift / gamma / gain.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Lift / Gamma / Gain › Lift`, `Lift / Gamma / Gain › Gamma`, `Lift / Gamma / Gain › Gain`, `Global › Saturation`, `Global › Mix`.

#### `ColorSpace`

- **Rôle :** Convertir entre fonctions de transfert.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Convert`, `OpenColorIO › From`, `OpenColorIO › To`.

#### `ColorLookup`

- **Rôle :** Courbe de lookup noir / mi-blanc / blanc paramétrable par canal.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Curves › Master Curve`, `Curves › Red Curve`, `Curves › Green Curve`, `Curves › Blue Curve`, `Curves › Alpha Curve`, `Channels › Master`, `Channels › R`, `Channels › G`, `Channels › B`, `Channels › A`, `Curve › Range min`, `Curve › Range max`, `Curve › Display`, `Options › Master Curve Mode`, `Options › Luminance Math`, `Options › Clamp Black`, `Options › Clamp White`, `Options › (Un)premultiply`, `Options › Mix`.

#### `Grade`

- **Rôle :** Étalonnage point noir, point blanc et gamma.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Range › Black Point`, `Range › White Point`, `Grade › Lift`, `Grade › Gain`, `Grade › Multiply`, `Grade › Offset`, `Grade › Gamma`, `Options › Reverse`, `Options › Clamp Black`, `Options › Clamp White`, `Options › Mix`.

#### `ChannelsManager`

- **Rôle :** Réorganiser les canaux RGBA ou sélectionner une couche EXR entière.
- **Connecteurs :** `A` · `B` · `Mask`
- **Réglages :** `Output › Output Layer`, `Output › UV Mapping`, `Channels › R`, `Channels › G`, `Channels › B`, `Channels › A`, `Channels › Set GBA From R`, `Output › Output Components`, `Options › Unpremultiply Output`.

#### `ColorSuppress`

- **Rôle :** Supprimer des teintes primaires ou secondaires, ou extraire un matte.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Suppress › Red Suppress`, `Suppress › Green Suppress`, `Suppress › Blue Suppress`, `Secondary › Cyan Suppress`, `Secondary › Magenta Suppress`, `Secondary › Yellow Suppress`, `Output › Output`, `Output › Preserve Luminance`, `Output › Luminance Math`, `Options › Unpremultiply`, `Options › Mix`.

#### `Saturation`

- **Rôle :** Mettre la saturation à l’échelle autour d’une luminance choisie.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Colour › Saturation`, `Colour › Luminance Math`, `Range › Clamp Black`, `Range › Clamp White`, `Options › Unpremultiply`, `Options › Mix`.

#### `Relight2D`

- **Rôle :** Relighting d’un beauty avec lampe mobile, carte normale et passe de profondeur.
- **Connecteurs :** `Input` · `Normal` · `Z` · `Mask`
- **Réglages :** `Light › Light X`, `Light › Light Y`, `Light › Light Height`, `Light › Light Colour`, `Light › Diffuse`, `Light › Exposure (EV)`, `Light › Specular`, `Light › Shininess`, `Normal › Normal is DirectX`, `Normal › Normal Strength`, `Depth › Depth From`, `Depth › Depth Influence`, `Output › Mix`.

### 5.3 Filter

#### `FilmLook`

- **Rôle :** Simulation film : grain, halation, bleach bypass, gate weave et LUT .cube.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Grain › RMS Granularity`, `Grain › Radius (px)`, `Grain › Colour`, `Grain › Seed`, `Grain › Tone Response`, `Halation › Amount`, `Halation › Size (px)`, `Halation › Threshold`, `Halation › Colour`, `Stock › Bleach Bypass`, `Stock › Gate Weave (px)`, `Stock › Weave Speed`, `Stock › Weave Seed`, `Vignette › Amount`, `Vignette › Start`, `Vignette › Softness`, `Vignette › Aspect`, `Dust & Hairs › Amount`, `Dust & Hairs › Size (px)`, `Dust & Hairs › Seed`, `Colour › Tint`, `Colour › Tint Strength`, `LUT › Enable LUT`, `LUT › Cube File`, `LUT › LUT Mix`, `Options › Mix`.

#### `Blur`

- **Rôle :** Flou gaussien séparable.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Amount`, `Passes`, `Mix`.

#### `Sharpen`

- **Rôle :** Accentuation par masque flou (unsharp mask).
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Amount`, `Radius`.

#### `Glow`

- **Rôle :** Flouter les hautes lumières puis les réajouter à l’image.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Threshold`, `Radius`, `Gain`, `Mix`.

#### `Defocus`

- **Rôle :** Flou de profondeur piloté par un buffer Z.
- **Connecteurs :** `Input` · `Z` · `Mask`
- **Réglages :** `Z › Use Z Buffer`, `Z › Depth From`, `Z › Focus Depth`, `Z › Focus Range`, `Z › Far Is Front`, `Blur › Near Blur`, `Blur › Far Blur`, `Blur › Max Radius`, `Blur › Mix`.

#### `Erode`

- **Rôle :** Rétrécir ou dilater les mattes clairs avec un noyau rectangulaire.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Size X`, `Size Y`, `Operation`, `Iterations`, `Boundary`, `Unpremultiply`, `Mix`.

#### `IDistort`

- **Rôle :** Déformer une image avec des valeurs de déplacement UV.
- **Connecteurs :** `Input` · `UV` · `Mask`
- **Réglages :** `Channels › U Channel`, `Channels › V Channel`, `Channels › Alpha Channel`, `Channels › Unpremultiply UV`, `Mapping › UV Offset`, `Mapping › UV Scale`, `Sampling › Filter`, `Sampling › Clamp`, `Sampling › Black Outside`, `Options › Unpremultiply`, `Options › Mix`.

#### `DirectionalBlur`

- **Rôle :** Étaler l’image le long d’un chemin de transformation.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Transform › Translate`, `Transform › Rotate`, `Transform › Scale`, `Transform › Uniform Scale`, `Transform › Skew X`, `Transform › Skew Y`, `Transform › Skew Order`, `Blur › Amount`, `Blur › Center`, `Blur › Invert`, `Blur › Filter`, `Blur › Samples`, `Blur › Centered`, `Blur › Fading`, `Sampling › Clamp`, `Sampling › Black Outside`, `Options › Mix`.

#### `Godray`

- **Rôle :** Moyenner des copies mises à l’échelle autour d’un centre lumineux.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Transform › Rotate`, `Transform › Scale`, `Transform › Uniform Scale`, `Transform › Skew X`, `Transform › Skew Y`, `Transform › Skew Order`, `Rays › Amount`, `Rays › Center`, `Rays › Invert`, `Sampling › Filter`, `Sampling › Clamp`, `Sampling › Black Outside`, `Colour › From Color`, `Colour › To Color`, `Colour › Gamma`, `Rays › Steps`, `Rays › Max`, `Options › Mix`.

#### `Soften`

- **Rôle :** Adoucir les détails en réduisant le contraste laplacien local.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Amount`, `Size`, `Uniform Size`, `Filter`, `Options › Unpremultiply`, `Options › Mix`.

#### `GridWarp`

- **Rôle :** Déformer une image avec une grille éditable directement dans le viewer.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Grid › Columns`, `Grid › Rows`, `Grid › Grid Points`, `Options › Clamp Source`, `Options › Mix`.

#### `HeatDistortion`

- **Rôle :** Déplacer les pixels avec un bruit procédural animé.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Amplitude`, `Scale`, `Octaves`, `Seed`, `Animation › Evolution`, `Animation › Direction`, `Options › Clamp Source`, `Options › Mix`.

#### `LensDistorsion`

- **Rôle :** Ajouter ou corriger une distorsion de lentille radiale et anamorphique, style Nuke.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Lens › K1`, `Lens › K2`, `Lens › Distortion Center`, `Lens › Squeeze`, `Lens › Asymmetric`, `Lens › Direction`, `Lens › Output Mode`, `Sampling › Filter`, `Sampling › Black Outside`, `Options › Mix`.

#### `EdgeDetect`

- **Rôle :** Construire un matte à partir de l’amplitude du gradient de l’image.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Edge › Filter`, `Edge › Multi-Channel`, `Edge › Blur Size`, `Edge › Erode Size`, `Edge › Non-Maxima Suppression`, `Options › Unpremultiply`, `Options › Mix`.

#### `DepthMap`

- **Rôle :** Générer une plaque de profondeur Z relative pour ZCompose et Defocus à partir d’une image ou d’une vidéo.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Depth › Provider`, `Depth › Method`, `Depth › Detail`, `Matte › Adjust Map Levels`, `Matte › Near Limit`, `Matte › Gamma`, `Finesse › Postprocessing`, `Finesse › Edge Blur`, `Finesse › Contract / Expand`, `Model › Model (.onnx)`, `Model › ONNX Runtime`, `Model › Working Size (px)`, `Model › Cache Frames`, `Depth › Invert Depth`, `Depth › Normalize Range`, `Depth › Smooth (px)`, `Output › Output`, `Output › Write Z Channel`, `Output › Mix`.

#### `NormalMap`

- **Rôle :** Générer une carte normale en espace tangent pour le relighting, à partir d’une hauteur ou d’une profondeur.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Normal › Method`, `Normal › Height From`, `Normal › Normal Strength`, `Normal › Detail Scale`, `Height › Blur`, `Height › Sharpen`, `Levels › Black Level`, `Levels › White Level`, `Levels › Gamma`, `Height › Invert Height`, `Height › Edge Wrap`, `Output › Invert Y (DirectX)`, `Output › Write Height to Z`, `Output › Mix`.

#### `Degrain`

- **Rôle :** Réduire le bruit par rejet des frames voisines et filtrage spatial sensible aux contours.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Method › Method`, `Temporal › Neighbour Frames`, `Temporal › Temporal Amount`, `Temporal › Motion Threshold`, `Spatial › Spatial Amount`, `Spatial › Radius (px)`, `Spatial › Edge Threshold`, `Options › Mix`.

#### `Normalize`

- **Rôle :** Remapper un canal Depth ou scalaire de son minimum à son maximum vers 0–1.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Depth › Value From`, `Depth › Range`.

### 5.4 Key

#### `LumaKey`

- **Rôle :** Créer un matte à partir de la luminance.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Low`, `High`, `Invert`, `Premultiply`.

#### `ChromaKey`

- **Rôle :** Créer un matte à partir de la distance chromatique.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Key Colour`, `Tolerance`, `Softness`, `Spill Suppress`.

#### `DiffKey`

- **Rôle :** Créer un matte à partir de la différence entre deux entrées.
- **Connecteurs :** `A` · `B` · `Mask`
- **Réglages :** `Gain`, `Invert`, `Premultiply`.

#### `Speck`

- **Rôle :** Keyer à clean plate style PIK / IBK, avec despill et masques.
- **Connecteurs :** `Fg` · `PFg` · `C` · `Bg` · `InM` · `OutM` · `Mask`
- **Réglages :** `Key › Screen Type`, `Key › Screen Colour`, `Key › No Key`, `Key › Red Weight`, `Key › Blue/Green Weight`, `Key › Alpha Bias`, `Despill › Despill Bias`, `Despill › Use Alpha Bias for Despill`, `Despill › Screen Subtraction`, `Screen Matte › Clamp`, `Screen Matte › Clip Black`, `Screen Matte › Clip White`, `Replace › Screen Replace`, `Replace › Screen Replace Colour`, `Replace › Source Alpha`, `Replace › Inside Replace`, `Replace › Inside Replace Colour`, `Background › Use Bg Luminance`, `Background › Use Bg Chroma`, `Background › Colorspace`, `Output › Output Mode`.

#### `SpeckColor`

- **Rôle :** Construire une pseudo clean plate style PIKColor pour Speck.
- **Connecteurs :** `Source` · `InM` · `Mask`
- **Réglages :** `Plate › Screen Type`, `Plate › Size`, `Plate › Darks`, `Plate › Lights`, `Refine › Erode`, `Refine › Patch Black`, `Refine › Filter`, `Output › Level`.

#### `Cryptomatte`

- **Rôle :** Générer un matte à partir des identifiants d’objets Cryptomatte d’un EXR.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `EXR Override`, `View Mode`, `Set`, `Objects`, `Gain`, `Threshold`, `Invert`.

#### `Lightwrap`

- **Rôle :** Enrouler la lumière floue du fond autour du contour alpha.
- **Connecteurs :** `Foreground` · `Background` · `Mask`
- **Réglages :** `Wrap Size`, `Edge Spread`, `Softness`, `Background Gain`, `Mix`, `Blend`.

### 5.5 Layer

#### `Merge`

- **Rôle :** Composer le premier plan sur le fond.
- **Connecteurs :** `Foreground` · `Background` · `Mask`
- **Réglages :** `Opacity`, `Blend`.

#### `Under`

- **Rôle :** Composer sous un fond.
- **Connecteurs :** `Foreground` · `Background` · `Mask`
- **Réglages :** `Opacity`.

#### `Mix`

- **Rôle :** Mélange linéaire de deux entrées.
- **Connecteurs :** `A` · `B` · `Mask`
- **Réglages :** `Mix`.

#### `KeyMix`

- **Rôle :** Mélange piloté par une entrée matte.
- **Connecteurs :** `A` · `B` · `Matte` · `Mask`
- **Réglages :** `Mix`.

#### `ZCompose`

- **Rôle :** Composer deux calques selon leur profondeur.
- **Connecteurs :** `Foreground` · `Background` · `Mask`
- **Réglages :** `Depth From`, `Far Is Front`, `Softness`, `Mix`.

#### `FrameHold`

- **Rôle :** Figer une frame ou une plage sous-échantillonnée de frames.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `First Frame`, `Increment`.

#### `Premult`

- **Rôle :** Multiplier la couleur par l’alpha pour obtenir du prémultiplié.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `By`, `Clamp`.

#### `Unpremult`

- **Rôle :** Diviser la couleur par l’alpha pour revenir à du straight.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `By`, `Clamp`.

#### `Switch`

- **Rôle :** Sélectionner une entrée parmi dix à chaque frame.
- **Connecteurs :** `Input 1` · `Input 2`
- **Réglages :** `Input`.

### 5.6 Transform

#### `STMap`

- **Rôle :** Remapper une image avec une carte UV normalisée.
- **Connecteurs :** `UV` · `Source` · `Mask`
- **Réglages :** `Channels › U Channel`, `Channels › V Channel`, `Channels › Alpha Channel`, `Channels › Unpremultiply UV`, `Mapping › UV Offset`, `Mapping › UV Scale`, `Mapping › V Origin`, `Mapping › Wrap U`, `Mapping › Wrap V`, `Sampling › Filter`, `Sampling › Clamp Output`, `Sampling › Black Outside`, `Options › Unpremultiply`, `Options › Mix`.

#### `Retime`

- **Rôle :** Modifier le timing d’un clip avec une vitesse et une courbe de warp.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Timing › Reverse Input`, `Timing › Speed`, `Warp › Warp Curve`, `Sampling › Filter`.

#### `Transform`

- **Rôle :** Translation, rotation et mise à l’échelle autour d’un centre, avec flou de mouvement de style Natron.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Translate › Translate X`, `Translate › Translate Y`, `Scale › Scale X`, `Scale › Scale Y`, `Rotate › Rotate`, `Pivot › Centre X`, `Pivot › Centre Y`, `Options › Wrap Edges`, `Motion Blur › Enable`, `Motion Blur › Shutter`, `Motion Blur › Offset`, `Motion Blur › Samples`.

#### `CornerPin`

- **Rôle :** Déformation perspective à quatre points.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Top Left`, `Top Right`, `Bottom Right`, `Bottom Left`.

#### `Crop`

- **Rôle :** Rogner l’image à un rectangle et éventuellement recadrer le format de sortie.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Rectangle › Left`, `Rectangle › Top`, `Rectangle › Right`, `Rectangle › Bottom`, `Rectangle › Softness`, `Output › Reformat Output`, `Output › Black Outside`.

#### `Reformat`

- **Rôle :** Redimensionner l’image vers un autre format ou facteur d’échelle.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Format › Type`, `Format › Width`, `Format › Height`, `Scale › Scale X`, `Scale › Scale Y`, `Options › Force This Shape`, `Options › Center`, `Options › Black Outside`.

#### `Tracking2D`

- **Rôle :** Suivre des points 2D et produire un mouvement de type path, stabilisation ou affine.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Tracks`, `Active Track`, `Auto Track › Auto Tracks`, `Auto Track › Auto Separation (px)`, `Reference Frame`, `Output`, `Pattern Size (px)`, `Search Area (px)`, `Match Metric`, `Pre-Blur`, `Match Against`, `Prediction`, `Min Match`, `Match Margin`, `If Match Is Low`, `Transform Model`, `Jitter Period`.

#### `PlanarTracker`

- **Rôle :** Suivre un plan et produire un corner pin, une stabilisation ou une translation.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Corners`, `Reference Frame`, `Output`, `Patch Size (px)`, `Search Area (px)`, `Feature Grid`, `Min Match`.

#### `Move2D`

- **Rôle :** Ancien Move2D, migré automatiquement vers Transform au chargement.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `X`, `Y`, `X Scale`, `Y Scale`, `Angle`, `Centre X`, `Centre Y`, `Wrap Edges`. Nom de classe/script : `Transform`.

#### `Rotate`

- **Rôle :** Ancien Rotate, migré automatiquement vers Transform au chargement.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Angle`, `Centre X`, `Centre Y`. Nom de classe/script : `Transform`.

#### `Scale`

- **Rôle :** Ancien Scale, migré automatiquement vers Transform au chargement.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `X Scale`, `Y Scale`, `Centre X`, `Centre Y`. Nom de classe/script : `Transform`.

### 5.7 3D

#### `Camera3D`

- **Rôle :** Caméra placée dans l’espace, avec focale et film back.
- **Connecteurs :** `IMG`
- **Réglages :** `Translate › Translate X`, `Translate › Translate Y`, `Translate › Translate Z`, `Rotate › Rotate X`, `Rotate › Rotate Y`, `Rotate › Rotate Z`, `Scale › Scale`, `Scale › Lock Scale`, `Lens › Focal Length (mm)`, `Lens › Film Back (mm)`, `Lens › Projection`, `Lens › Ortho Height`, `Distortion › Radial K1`, `Distortion › Radial K2`, `Distortion › Radial K3`, `Distortion › Tangential P1`, `Distortion › Tangential P2`, `Distortion › Principal X`, `Distortion › Principal Y`, `Clipping › Near Clip`, `Clipping › Far Clip`, `Backdrop › Show Background`, `Backdrop › Background Image`, `Backdrop › Background Opacity`, `Backdrop › Plate Distance`, `FBX Import › FBX Unit Scale`, `FBX Import › FBX Status`.

#### `CameraTracker3D`

- **Rôle :** Résoudre un mouvement de caméra 3D keyé à partir de courbes de tracking 2D. Ce solver est désactivé dans la distribution actuelle.
- **Connecteurs :** `Tracks` · `CAM`
- **Réglages :** `Track › Tracks`, `Track › Auto Tracks`, `Track › Auto Separation (px)`, `Track › Reference Frame`, `Camera Info › Focal Length Known`, `Camera Info › Focal Length (mm)`, `Camera Info › Sensor Width (mm)`, `Camera Info › Radial K1`, `Camera Info › Radial K2`, `Camera Info › Radial K3`, `Camera Info › Tangential P1`, `Camera Info › Tangential P2`, `Camera Info › Principal X`, `Camera Info › Principal Y`, `Track Filter › Filter Tracks`, `Track Filter › Minimum Track Length`, `Track Filter › Maximum Track Error (px)`, `Track Filter › Maximum Solve Error (px)`, `Track Filter › Excluded Tracks`, `Solve › Use Project Range`, `Solve › Start Frame`, `Solve › End Frame`, `Solve › Inlier Threshold (px)`, `Solve › RANSAC Samples`, `Solve › Refinement Passes`, `Solve › Minimum Shared Tracks`, `Output › Replace Camera Keys`, `Output › Write Translation`, `Output › Write Rotation`, `Output › Smooth Keys`, `Output › Key Every N Frames`, `Output › Fill Gaps`, `Output › Max Jump (× median step)`, `Survey › Survey Points`, `Survey › Ground Tracks`, `Survey › Ground Width`, `Survey › Ground Depth`, `Survey › Ground Status`, `Report › Status`, `Report › Solved Frames`, `Report › Inliers`, `Report › Rejected`, `Report › RMS Error (px)`, `Report › Estimated Focal (mm)`, `Report › Focal Source`, `Report › Track Count`, `Report › Filtered Tracks`, `Report › Survey Anchored`, `Report › Reprojection Overlay`, `Report › Solve Export Data`.

#### `Projector3D`

- **Rôle :** Projeter une image à travers une caméra 3D sur tous les objets de la scène.
- **Connecteurs :** `IMG`
- **Réglages :** `Projection › Enabled`, `Translate › Translate X`, `Translate › Translate Y`, `Translate › Translate Z`, `Rotate › Rotate X`, `Rotate › Rotate Y`, `Rotate › Rotate Z`, `Scale › Scale`, `Scale › Lock Scale`, `Lens › Focal Length (mm)`, `Lens › Film Back (mm)`, `Lens › Projection`, `Lens › Ortho Height`, `Clipping › Near Clip`, `Clipping › Far Clip`, `Projection › Opacity`.

#### `Light3D`

- **Rôle :** Lampe ponctuelle, directionnelle, ambiante, à aire ou spot dans la scène 3D.
- **Connecteurs :** aucun
- **Réglages :** `Light › Type`, `Light › Colour`, `Light › Intensity`, `Light › Lock Intensity`, `Light › Range`, `Area › Area Width`, `Area › Area Height`, `Area › Area Samples`, `Spot › Spot Angle`, `Spot › Spot Penumbra`, `Shadow › Cast Shadow`, `Shadow › Shadow Softness`, `Shadow › Shadow Bias`, `Light Linking › Light Linking`, `Light Linking › Linked Objects`, `Translate › Translate X`, `Translate › Translate Y`, `Translate › Translate Z`, `Rotate › Rotate X`, `Rotate › Rotate Y`, `Rotate › Rotate Z`, `Scale › Scale`, `Scale › Lock Scale`.

#### `Card3D`

- **Rôle :** Plan texturé placé dans l’espace 3D.
- **Connecteurs :** `IMG`
- **Réglages :** `Translate › Translate X`, `Translate › Translate Y`, `Translate › Translate Z`, `Rotate › Rotate X`, `Rotate › Rotate Y`, `Rotate › Rotate Z`, `Size › Width`, `Size › Height`, `Size › Project Ratio`, `Size › Lock Scale`, `Mesh › Subdivisions X`, `Mesh › Subdivisions Y`, `Bend › Bend Angle`, `Bend › Bend Axis`, `Bend › Bend Origin`, `Options › Opacity`, `Options › Double Sided`.

#### `Scene3D`

- **Rôle :** Rassembler plans, transformations et caméras 3D en une seule scène.
- **Connecteurs :** `CAM` · `Object 1` · `Object 2`
- **Réglages :** `Scene › Inherit Transform`.

#### `Transform3D`

- **Rôle :** Transformation parente appliquée à la géométrie 3D branchée dessous.
- **Connecteurs :** `Input`
- **Réglages :** `Translate › Translate X`, `Translate › Translate Y`, `Translate › Translate Z`, `Rotate › Rotate X`, `Rotate › Rotate Y`, `Rotate › Rotate Z`, `Scale › Scale X`, `Scale › Scale Y`, `Scale › Scale Z`.

#### `Model3D`

- **Rôle :** Importer un modèle GLB, glTF, OBJ, FBX ou Alembic avec remplacement par un 3D Material.
- **Connecteurs :** `Material`
- **Réglages :** `Model › Model (glb/gltf/obj/fbx/abc)`, `Translate › Translate X`, `Translate › Translate Y`, `Translate › Translate Z`, `Rotate › Rotate X`, `Rotate › Rotate Y`, `Rotate › Rotate Z`, `Scale › Scale X`, `Scale › Scale Y`, `Scale › Scale Z`, `Scale › Lock Scale`, `Model › Visible`.

#### `Material3D`

- **Rôle :** Matériau PBR réutilisable pour les objets 3D. Il s’applique au maillage importé par `Model3D` et au maillage de `Text3D` via son connecteur **Material** ; il ne s’applique ni aux `Card3D` ni aux `Particle3D`.
- **Connecteurs :** `A` · `COLOR` · `METAL` · `ROUGH` · `DISP` (de haut en bas ; `DISP` est l’entrée du bas)
- **Réglages :** `Material › Material Type`, `Surface › Base Colour`, `Surface › Metallic`, `Surface › Roughness`, `Surface › Alpha Cutoff`, `Emission › Emissive`, `Displacement › Displacement Scale`, `Displacement › Displacement Midlevel`, `Displacement › Displacement Direction`, `Options › Double Sided`.
- **UV :** les images sont échantillonnées avec les UV interpolés du maillage (`TEXCOORD_0` glTF, `vt` OBJ, `LayerElementUV` FBX ou `uv` Alembic). `COLOR` donne l’albedo, `METAL` et `ROUGH` utilisent sa luminance, `A` sert de seuil alpha par texel et `DISP` déplace les sommets à leur UV. Le filtrage est au texel le plus proche avec répétition ; sans UV, l’image est lue en `(0, 0)`.

#### `Text3D`

- **Rôle :** Maillage 3D de texte réellement extrudé, construit à partir des contours des glyphes, avec taille, espacement et chanfrein ; la police peut être choisie parmi toutes les fontes installées sur l’ordinateur. **Geometry** permet de repasser sur `Legacy`, l’empilement de plaques historique, et **Shading** choisit entre `Unlit` (la couleur saisie arrive telle quelle dans l’image) et `Lit` (coloré par les 3D Light).
- **Connecteurs :** `Material` (un `Material3D` ; il remplace la couleur unie et est toujours éclairé en PBR)
- **UV :** automatiques. Tout le bloc est projeté dans un seul repère plan, `u` de gauche à droite et `v` de bas en haut ; les murs latéraux utilisent une projection boîte du même repère, `v` allant du capot arrière au capot avant.
- **Réglages :** `Translate › Translate X`, `Translate › Translate Y`, `Translate › Translate Z`, `Rotate › Rotate X`, `Rotate › Rotate Y`, `Rotate › Rotate Z`, `Scale › Scale X`, `Scale › Scale Y`, `Scale › Scale Z`, `Scale › Lock Scale`, `Text › Text`, `Text › Font`, `Text › Size`, `Text › Resolution (px/unit)`, `Geometry › Geometry`, `Geometry › Extrude`, `Geometry › Bevel`, `Geometry › Bevel Resolution`, `Paragraph › Character Spacing`, `Paragraph › Line Spacing`, `Paragraph › Align`, `Paragraph › Shear`, `Style › Bold`, `Style › Underline`, `Options › Colour`, `Options › Shading`, `Options › Opacity`, `Options › Double Sided`.

#### `Particle3D`

- **Rôle :** Émetteur de particules déterministe. Les nouveaux nœuds utilisent un émetteur de type Fyrox : volume cuboïde, sphérique, cylindrique ou **Plane** (rectangle XY plat), plages de durée, taille, croissance, vélocité, rotation et spin, accélération système, dégradé de couleur sur la durée de vie, coordonnées locales ou monde et interrupteur **Face Camera**. Quand Face Camera est désactivé, les sprites restent dans le plan XY de l’émetteur au lieu de se tourner vers la caméra. Les anciens projets conservent l’émetteur **Legacy** de style Effect Craft. Une icône sphère repère le nœud ; une plaque IMG facultative fournit la couleur et l’alpha du sprite.
- **Connecteurs :** `IMG` (sprite facultatif)
- **Réglages :** `Translate › Translate X/Y/Z`, `Scale › Scale`, `Scale › Lock Scale`, `Emitter › Model`, `Fyrox Emitter › Emitter Shape`, `Offset X/Y/Z`, `Radius`, `Box Width`, `Box/Cyl Height`, `Box Depth`, `Spawn Rate`, `Max Particles`, `Life Min/Max`, `Size Min/Max`, `Grow Min/Max`, `Velocity X/Y/Z Min/Max`, `Spin Min/Max`, `Rotation Min/Max`, `Resurrect`, `Fyrox Physics › Acceleration X/Y/Z`, `Coordinate System`, `Fyrox Particle › Face Camera`, `Visible Distance`, `Fade Margin`, `Legacy Emitter/Legacy Physics` (anciens réglages Birth Rate, Longevity, Radius X/Y/Z, Velocity, Gravity, Resistance, Axis et Spread), `Particle Sprite › Shape`, `Particle › Start Colour`, `End Colour`, `Random Seed` et `Legacy Particle › Size`, `Max Particles`.

#### `ScanlineRender`

- **Rôle :** Rastériser la scène 3D à travers la caméra du hub.
- **Connecteurs :** `Scene`
- **Réglages :** `Sampling › Anti-aliasing`, `Options › Backend`, `Options › Background`.

### 5.8 Other

#### `Custools`

- **Rôle :** Outil personnalisé réutilisable chargé depuis un fichier .custools.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Custom Tool › Custom Tool`, `Custom Tool › Tool Name`, `Custom Tool › Description`.

#### `Backdrop`

- **Rôle :** Cadre graphique qui regroupe des nodes avec une étiquette et une couleur.
- **Connecteurs :** aucun
- **Réglages :** `Label`, `Colour`, `Width`, `Height`.

### 5.9 OFX

#### `Ofx`

- **Rôle :** Exécuter un plugin OpenFX installé sur le système.
- **Connecteurs :** `Source` · `Mask`
- **Réglages :** `OFX Plugin`.


## 6. Limites connues

* `CameraTracker3D` reste dans le modèle pour que les anciens projets s’ouvrent,
  mais le solver est désactivé dans cette distribution : il n’est ni dans
  l’étagère, ni dans le menu de création, et la console refuse son appel.
* `DrawMask`, `Move2D`, `Rotate` et `Scale` sont des types hérités. À l’usage,
  remplacer `DrawMask` par `Roto` et les trois derniers par `Transform`.
* Le rendu 3D est un scanline CPU déterministe avec options GPU ; il ne fait
  ni raytracing général ni passe Z autonome. Le defocus 2D attend donc un
  fichier de profondeur, pas la scène 3D.
* Le projecteur ne gère qu’une plaque et seul le premier projecteur actif
  contribue au rendu ; il n’y a pas de couches de projection ni d’occlusion
  dédiée.
* Aucun plugin OFX n’est livré avec Noda : les effets doivent être installés
  séparément dans des bundles `.ofx`.
