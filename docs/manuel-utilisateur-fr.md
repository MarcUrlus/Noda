# Noda — Mode d’emploi

*Manuel utilisateur — version 0.12.1. Les noms de nodes et de paramètres
conservent leur libellé exact de l’interface anglaise ; les descriptions sont
en français. La version anglaise se trouve dans [`docs/user-manual-en.md`](user-manual-en.md).*

## 1. À propos de Noda

Noda est un compositeur nodal en Rust. Il importe des images fixes, des
séquences et des vidéos, applique des opérateurs 2D et 3D, puis écrit le
résultat vers le viewer ou vers le disque. Le projet est un fichier JSON
`.noda` : il contient le graphe, les paramètres, les clés d’animation, les
expressions et les réglages de couleur. Les anciens fichiers de projet peuvent
encore être ouverts.

Master laisse volontairement deux chantiers de côté : **VDB Volume** et **3D
Camera Tracker**. Leurs nodes se chargent encore depuis les
projets enregistrés, mais ils n’apparaissent pas dans la shelf et sont ignorés
par le rendu, avec un message dans le journal. Leur code vit sur des branches
dédiées et peut être réactivé dans un build de développement en basculant la
constante correspondante dans `src/model/node.rs`.

La distribution portable Windows fonctionne sans installation ni droits
administrateur. `noda.exe --selftest` rend une image de référence et permet de
vérifier rapidement une installation. Le moteur lit les EXR multicanaux, les
séquences DPX/TIFF et, avec FFmpeg, les films et les codecs de sortie. Le ZIP
portable Windows contient FFmpeg dans `ffmpeg/bin` ; Noda le trouve aussi à
côté de `noda.exe`, dans le `PATH`, ou via `FFMPEG` / `FFPROBE`.

## 2. Principes fondamentaux

### 2.1 Le graphe est la composition

Un node est un opérateur ; une liaison (« noodle ») transmet une image ou des
données. L’évaluation est *pull-based* : le viewer ou le FileOut demande une
frame à son entrée, chaque node ne calcule que ce dont il a besoin, et un cache
LRU évite de recalculer les branches inchangées. Le cache garde jusqu’à 1 Gio
d’images calculées et 512 Mio de sources décodées, assez pour conserver les
intermédiaires d’un comp 4K ramifié pendant une manipulation. Il est indexé par
`(node, frame, largeur, hauteur)`.

Un `Reformat` ou un `Merge` sert aussi de **point de reprise** : lorsque tout ce
qui l’alimente est indépendant du temps, son dernier résultat est conservé comme
instantané et réutilisé aux frames suivantes. Le comp amont n’est donc pas
recalculé à chaque frame. L’instantané est abandonné dès qu’un node en amont
change (paramètre, liaison, bypass), dès que le format ou la configuration
couleur change, ou dès qu’une source animée (vidéo, séquence, keyframe) entre
dans la branche. Le cache d’instantanés utilise au plus la moitié du budget du
cache de rendu.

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
de 28 px. Les noodles sont toujours gris : leur couleur ne signale aucune
erreur. Le code couleur ne s’applique qu’aux pastilles des ports, pour
distinguer les types de sockets : image, matte et données (tracks, scène,
matériau, caméra).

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

Tous les nodes peuvent maintenant être renommés depuis le panneau **Paramètres**
ainsi que depuis le Graph Editor. Le nom du node en haut de l’inspecteur est un
champ éditable : Entrée ou clic ailleurs valide, Échap annule. Il utilise les
mêmes règles de noms uniques et réécrit les références d’expressions natives ou
Python exactement comme un renommage sur le canvas, afin que les liens
d’animation et les appels `node("Name")` continuent de fonctionner.

L’en-tête de chaque node contient aussi un bouton **Info**. Il ouvre une
fenêtre flottante avec la description de l’outil, les notes de workflow et les
explications longues ; ces textes ne sont plus écrits directement dans le
panneau Paramètres. Fermez la fenêtre avec son bouton **Close** ou son ×.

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
sélection Timeline entre le point d’entrée vert et le point de sortie rouge, et
non pour la plage de rendu du projet (B). Les deux boutons rendent en tâche de
fond et affichent une carte `FILE OUT Rendering` sur le viewer. La sortie garde
la résolution de l’image entrante : un plate 4K dans un projet 1080p exporte en
4K. Insérez `Reformat` avant FileOut si vous voulez un livrable au format du
projet. Le Format choisi commande l’encodage et l’extension : Render écrit aussi
ce format, avec un film d’une frame numéroté pour les formats film afin de ne
pas écraser le clip Range.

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
| Viewer | RGB/RGBA et canaux R/G/B/A séparés, alpha, LUT, exposition, gamma, vue OCIO, zoom/pan, sonde de pixel. Le menu Layout de l’en-tête — ainsi que le clic droit sur l’image et sur chaque vue 3D — propose 1, 2 ou 4 vues pour les panneaux image comme 3D, avec des gizmos. En mode 2 ou 4 vues, chaque panneau image secondaire a son menu `Source` : choisissez n’importe quel node du graphe ou `Follow Viewer` ; chaque panneau garde son image, son zoom et son fit. Revenir à `1` rend la main au Viewer principal d’édition. |
| Tools | Tablette à neuf catégories : Image, Color, Filter, Key, Layer, Transform, 3D, Other, OFX. `Tab` dans le graphe ouvre la même liste dans un menu cherchant et groupé par catégorie ; le clic droit n’ouvre que le menu contextuel du node / du backdrop. |
| Parameters | Inspecteur du node sélectionné : nom du node éditable dans l’en-tête, Controls, sections propres, Mask, Inputs, Strength. Onglets Script, Project et Info. |
| Timeline | Transport, frame courante, règle, marqueurs In/Out, progression de rendu. `B` sans sélection ouvre les réglages projet. |

Le menu de canaux du Viewer distingue **RGB** (opaque, alpha ignoré) de
**RGBA** (alpha conservé). Les deux vues respectent l’état alpha stocké dans
l’image : un RGB prémultiplié est divisé par l’alpha, alors qu’un RGB droit ou
opaque est affiché tel quel. Les vues **R**, **G** et **B** montrent toujours
des valeurs de canal droites.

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

### Fenêtre d’accueil, mises à jour et quitter

Au lancement, une fenêtre **Welcome to Noda** apparaît. Cliquez ailleurs dans
Noda ou appuyez sur **Continue** pour la fermer ; les clics dans la fenêtre, y
compris sur la case à cocher, ne la ferment pas. Sa case à cocher active la
vérification GitHub : la cocher lance immédiatement la vérification et la
fenêtre se ferme quand le résultat arrive. Noda lit la dernière version
publique, la compare à la version en cours et, si une version plus récente
existe, télécharge l’archive portable correspondante dans le dossier
Téléchargements de l’utilisateur. Le choix est mémorisé dans `preferences.json`
jusqu’à ce que vous décochiez la case. Noda n’installe jamais le téléchargement
et ne remplace pas l’exécutable en cours d’utilisation.

**File > Quit** et la croix native de la fenêtre ouvrent toutes les deux
**Quit Noda**. **Save** enregistre le projet puis quitte, **Abort** quitte sans
enregistrer, et **Cancel** revient à la session. Si aucun fichier n’a encore
été enregistré, **Save** ouvre la boîte Enregistrer sous ; annuler cette boîte
laisse Noda ouvert.

### Menu File et projets récents

**File** regroupe New, **Open…** (`Ctrl+O`), **Open Recent**, Import Media…,
Project Settings…, Save (`Ctrl+S`), Save As…, Render Current Frame, Render Range
et Quit. **Open Recent** conserve les dix projets les plus récents, du plus
récent au plus ancien : ouvrir ou enregistrer un projet le remonte en tête, et
un même fichier atteint par une autre orthographe est déplacé plutôt que
dupliqué. Chaque ligne affiche le nom du fichier qualifié par son dossier, le
chemin complet étant dans l’infobulle. Un projet déplacé ou supprimé reste
listé mais grisé jusqu’à ce qu’on le choisisse une fois — il est alors retiré
avec un message dans la barre d’état — ou jusqu’à ce que **Clear Menu** vide la
liste. La liste vit dans `preferences.json` : elle survit aux redémarrages et
est partagée par tous les projets.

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
| `M` / `O` / `G` / `T` | Ajouter Merge / Roto / Grade / Transform |
| `V` | Connecter le node sélectionné au Viewer 1, en le créant si besoin |
| `V` puis `2`–`9` (`V2`…`V9`) | Rediriger cette sélection vers le Viewer numéroté correspondant |
| `1`–`9` | Afficher le Viewer correspondant |
| `Shift+X` | Inverser Foreground et Background d’un Merge/ZCompose/Lightwrap |
| `Ctrl+click` noodle | Insérer un Null |
| `Ctrl+click` node | Retirer un node de la sélection (ou le rajouter) |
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
**3D Model** et **3D Card** ajoutent aussi **Uniform Scale** à côté de Lock
Scale, dans le tiroir Scale/Size comme dans la barre d’outils de la vue 3D.
Sur 3D Model, la case relie Scale X/Y/Z ; sur 3D Card, elle relie Width, Height
et Scale Z. Toute modification de l’un des trois, y compris un glissement du
gizmo, écrit la même valeur sur les trois axes. La poignée carrée au centre du
gizmo met toujours l’échelle uniformément. Les autres nodes 3D gardent des axes
indépendants.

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
- **Réglages :** `File`, `Premultiply`, `Input Space`, `Sequence › Image Sequence`, `Sequence › First File`, `Sequence › Last File`, `Sequence › Frame Step`, `Sequence › Timeline Start`, `Proxy › Build / Use Proxies`, `Proxy › Proxy Scale`, `Proxy › Proxy Folder`.
- **Proxies :** une image fixe dont le plus grand côté mesure au moins 4096 px génère automatiquement des PNG 1/2, 1/4 et 1/8 dans un dossier `NodaProxies` à côté du média. L’interaction lit **Proxy Scale** (1/4 par défaut) et le redimensionne à la taille d’interaction normale ; les rendus complets et les exports lisent toujours le fichier original. Le bouton **Proxy** à côté de **File** force la génération pour n’importe quelle image fixe. **Proxy Folder** change le dossier de sortie ; **Full** arrête la lecture des proxies sans supprimer les fichiers. À l’ouverture d’un projet, Noda reconstruit en arrière-plan les proxies manquants des `FileIn` dont **Use Proxies** est actif et dont **Proxy Scale** n’est pas **Full**, pour la frame courante. Les vidéos ne sont jamais copiées en proxies fixes.
- **Glisser-déposer :** faites glisser des images ou des vidéos depuis l’Explorateur/Finder. Déposez sur un `FileIn` sous le curseur, ou sur le `FileIn` sélectionné, pour remplir ce node ; déposez ailleurs pour créer un nouveau `FileIn` à cet endroit. Les images numérotées sont immédiatement chargées en séquence avec la plage du projet, et les vidéos adoptent leur format, leur FPS et leur plage. Plusieurs fichiers sans lien créent un node chacun ; plusieurs frames d’une même série sont regroupées en une seule séquence. Les fichiers non média sont ignorés.
- **Si FFmpeg manque :** la barre d’état indique que `ffmpeg.exe` / `ffprobe.exe` doivent être placés à côté de `noda.exe` ou dans `ffmpeg/bin`, ou que `FFMPEG` / `FFPROBE` doivent pointer vers eux. Aucun droit administrateur n’est nécessaire pour le dossier portable.

#### `FileOut`

- **Rôle :** Écrire le résultat de l’arbre sur le disque.
- **Connecteurs :** `Input`
- **Réglages :** `File`, `Format`, `Frame Rate`.
- **Render / Range :** les deux agissent sur ce FileOut. Render écrit la frame
  courante ; Range écrit la sélection Timeline vert → rouge. Une carte
  `FILE OUT Rendering` affiche la progression sur le viewer pendant le rendu.
- **Format :** les deux boutons écrivent le format sélectionné. Pour un format
  film, Render produit un clip d’une frame numéroté à la frame rate du node
  (`Test.0018.mp4`) sans écraser le clip Range. Le format remplace aussi
  l’extension du chemin : `out.png` devient `out.0001.exr` si EXR est choisi.
- **Résolution :** les images fixes et les films héritent de la taille de
  l’image entrante, indépendamment du format du projet.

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
- **Réglages :** `Format`, `Format › Width`, `Format › Height`, `Items › Shapes`, `Items › Layers`, `Items › Active Shape`, `Active Shape › Shape`, `Active Shape › Enable Feather`, `Active Shape › Feather`, `Active Shape › Invert`, `Active Shape › Points`, `Output › Components`, `Output › Mix`, `Motion Blur › Motion Blur`, `Motion Blur › Shutter`, `Motion Blur › Shutter Offset`, `Viewer › Overlay Color`, `Paint › Paint Tool`, `Paint › Size`, `Paint › Hardness`, `Paint › Spacing`, `Paint › Opacity`, `Paint › Edge Snap`, `Paint › Build Up`, `Paint › Pressure Opacity`, `Paint › Pressure Size`, `Paint › Pressure Hardness`, `Clone › Time Offset`, `Clone › Translate`, `Clone › Rotate`, `Clone › Scale`, `Clone › Center`, `Clone › Filter`, `Clone › Black Outside`, `Planar Track › Track Paint`, `Planar Track › Auto Tracker`, `Planar Track › Tracker Node`.

  Les calques restent des conteneurs plats : le parentage se règle sur les
  lignes de formes. Chaque ligne Bezier, Rectangle ou Circle propose un menu
  **Parent** à droite. Choisir une autre forme du même calque indent l’enfant
  et lui fait hériter de la chaîne de transformations des formes parentes.
  L’ordre des lignes continue de décider du mélange : un enfant ne change pas
  de place dans la pile. Les traits Brush, Clone et Reveal ne peuvent pas être
  parents. Un swatch de couleur compact se trouve à droite du menu **Parent**
  sur les lignes de formes : il ne modifie que la teinte RVB de l’item et ne
  change jamais l’alpha du matte. Choisir une couleur passe **Components** en
  `RGBA` pour rendre la teinte visible ; revenir à `Alpha` redonne un matte blanc.
  Les cycles, les liens entre calques et les références invalides sont
  rejetés ; renommer un parent met à jour ses enfants. Le **TF** d’un calque
  transforme toujours tous ses items. Les items Rectangle, Ellipse et Bezier
  fermés affichent un gizmo central à trois poignées : le cercle bleu tourne,
  le carré doré met à l’échelle uniformément et le losange vert situé sous le
  centre déplace toute la forme via ses paramètres Translate. Déplacer un parent
  avec cette poignée entraîne ses enfants. Chaque forme visible affiche aussi un
  petit **point mauve plein** à son vrai pivot, y compris après les
  transformations du parent et du calque ; le point de l’item actif est légèrement
  plus grand. La croix du gizmo marque le centre de la boîte englobante : le
  point mauve est donc la référence pour voir le pivot stocké. Rectangle et
  Ellipse utilisent tous les points transformés et ne se déforment plus en
  rotation ou en scale non uniforme.

  Le premier réglage de l’inspecteur est **Format**. **Project** conserve le
  comportement historique au format du projet. **Input** utilise la taille
  exacte du clip connecté à Source : un roto 8K reste donc 8K dans une comp
  2K. **Custom** affiche **W** et **H** (1 à 16384) et ajuste Source, ainsi
  que les frames décalées de Clone/Reveal, à ce format ; le mapping du tracker
  planaire est évalué à la même taille de sortie. Ce réglage appartient au
  node et est conservé après rechargement. L’overlay du Viewer et les éditions
  à la souris utilisent ce même format : un roto Custom UHD reste aligné sur
  une source UHD même si le format du projet est FHD. Lorsqu’un roto réglé sur
  **Project** alimente le socket Mask d’un node, la matte est rasterisée à la
  taille de sortie du node masqué ; l’overlay du Viewer et les éditions à la
  souris suivent alors le format de cette source et non celui du projet. Une
  comp FHD peut donc masquer une source UHD sans désaligner les formes.

#### `WizaM`

- **Rôle :** Outil Image d’extraction de matte par pinceau et segmentation classique par graphe.
- **Connecteurs :** `Source` · `Mask`
- **Réglages :** `Brush › Paint`, `Brush › Size`, `Brush › Hardness`, `Brush › Spacing`, `Segmentation › Iterations`, `Segmentation › Working Size`, `Segmentation › Foreground Balance`, `Segmentation › Edge Detail`, `Matte › Feather`, `Matte › Matte Gamma`, `Temporal › Propagate`, `Temporal › Source Frame`, `Temporal › Search Radius`, `Temporal › Block Size`, `Temporal › Block Step`.

  Sélectionnez le node et peignez directement dans le viewer. Les traits verts
  imposent le premier plan, les traits rouges l’arrière-plan ; chaque frame
  conserve ses propres contraintes. `Clear frame` supprime les traits de la
  frame courante et `Clear all` supprime toutes les frames. La matte est calculée
  localement : modèles de couleur gaussiens, coupe de graphe, puis postérieurs de
  couleur et filtre guidé respectant les contours. La V1 ne télécharge rien et
  n’utilise aucun modèle IA. Pour un plan peint une seule fois, activez
  **Propagate** et réglez **Source Frame** avec `Source = current` : les frames
  sans traits empruntent une matte recalée par blocs, puis la recoupent sur leurs
  propres pixels.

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
- Le viewer utilise la `Resolution` propre à la grille : un `File In` en amont n’écrase plus les vignettes dans le format de la source.

#### `Precomp`

- **Rôle :** Rendre un projet .noda référencé ou ses frames pré-rendues.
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

- **Rôle :** Mélanger les RGB vers une couleur ; l’alpha entrant est conservé.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Amount`, `Fade To`.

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

- **Rôle :** Décaler teinte, saturation et valeur. Les anciens nodes `HueCurves` migrent ici au chargement.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Hue`, `Saturation`, `Value`.

#### `ColorCorrect`

- **Rôle :** Étalonnage lift / gamma / gain.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Lift / Gamma / Gain › Lift`, `Lift / Gamma / Gain › Gamma`, `Lift / Gamma / Gain › Gain`, `Global › Saturation`, ainsi que le `Strength` universel.

#### `ColorSpace`

- **Rôle :** Convertir entre fonctions de transfert.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Convert`, `OpenColorIO › From`, `OpenColorIO › To`.

#### `ColorLookup`

- **Rôle :** Courbe de lookup noir / mi-blanc / blanc paramétrable par canal. Les deux points extrêmes se déplacent en Source et en Target ; un point extrême déplacé écrête la courbe hors de sa nouvelle plage source.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Curves › Master Curve`, `Curves › Red Curve`, `Curves › Green Curve`, `Curves › Blue Curve`, `Curves › Alpha Curve`, `Channels › Master`, `Channels › R`, `Channels › G`, `Channels › B`, `Channels › A`, `Curve › Range min`, `Curve › Range max`, `Curve › Display`, `Options › Master Curve Mode`, `Options › Luminance Math`, `Options › Clamp Black`, `Options › Clamp White`, `Options › (Un)premultiply`, `Options › Mix`.

#### `Grade`

- **Rôle :** Étalonnage point noir, point blanc et gamma sur RGB uniquement ; l’alpha passe sans changement.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Range › Black Point`, `Range › White Point`, `Grade › Lift`, `Grade › Gain`, `Grade › Multiply`, `Grade › Offset`, `Grade › Gamma`, `Options › Reverse`, `Options › Clamp Black`, `Options › Clamp White`, `Options › Mix`.
- **Picker :** stocke le RGB linéaire direct du viewer. Le swatch prévisualise cette valeur avec le transfert d’affichage sRGB : les demi-tons échantillonnés restent des gris visibles, et les valeurs HDR ne sont écrêtées que pour cet aperçu.
- **Sélecteur de couleur :** tous les swatches, y compris ceux de Grade, ouvrent le même panneau : molette de teinte et triangle saturation/valeur, onglets RGB/HSV/Hex, champs et curseurs R/G/B/A, boutons `Add`/`Clear` et une grille de 20 couleurs enregistrées. Les valeurs linéaires HDR de Grade restent saisissables directement dans les champs RGB ; la molette et le Hex travaillent en 0–1 d’affichage. Les presets sont partagés par tous les nodes et conservés dans les préférences. Le panneau est compact ; `Échap` ou le bouton `×` le ferme.

#### `ChannelsManager`

- **Rôle :** Réorganiser les canaux RGBA ou sélectionner une couche EXR entière.
- **Connecteurs :** `A` · `B` · `Mask`
- **Réglages :** `Output › Output Layer`, `Output › UV Mapping`, `Channels › R`, `Channels › G`, `Channels › B`, `Channels › A`, `Channels › Set GBA From R`, `Output › Output Components`, `Output › Output Alpha State`.
- **Output Alpha State :** `Premultiplied` (défaut), `Straight` ou `Opaque`. Noda suit la convention Natron : l’état voyage avec l’image et le Viewer ne divise le RGB par l’alpha que pour une image prémultipliée. Choisissez `Straight` pour garder un RGB visible avec `A = Zero`, et `Opaque` pour forcer l’alpha à un.
- Les nodes couleur, blur, warp et transform conservent automatiquement cet état. Merge, KeyMix et les autres nodes de composition convertissent les entrées droites en prémultipliées à leur frontière. **Premult** / **Unpremult** avec `By = None` changent seulement l’état enregistré, pas les pixels.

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

#### `Relight3D`

- **Rôle :** Relighting de type Nuke à partir d’une caméra 3D et des passes Normal / Z / Position.
- **Connecteurs :** `Input` · `Camera` · `Normal` · `Z` · `Position` · `Mask`
- **Caméra :** Connectez une `3D Camera` ou une `3D Scene` contenant une caméra. `Auto Camera` prend la première caméra du graphe ; sinon indiquez `Camera Node`.
- **Passes :** `Normal › Normal Pass`, `Normal › Normal is DirectX`, `Normal › Normal Strength`, `Position Pass`, `Depth From`, `Depth Units`, `Depth Far`. `World Signed` correspond à l’AOV Normal natif du raytrace ; si Position manque, elle est reconstruite depuis le rayon caméra et Z.
- **Lumières :** Quatre groupes `Light 1` à `Light 4` avec Enable, Type (Point / Directional), position, direction, couleur, intensité et rayon d’atténuation.
- **Shading / Sortie :** `Ambient`, `Use Image as Albedo`, `Diffuse`, `Specular`, `Roughness`, `Output` (Replace / Add), `Mix`, plus `Mask` et `Strength` universels.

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
- Les pixels hors de la grille déformée deviennent transparents, même avec une
  source JPG opaque. La couverture de la grille multiplie l'alpha source : un
  **Channels Manager** en amont réglé sur `Alpha = Zero` donne donc un résultat
  entièrement transparent. Utilisez `A.Color.A` ou `One` pour ce canal. À
  `Mix = 0`, l'image d'entrée reste inchangée.
- **Animation :** les points de grille peuvent être keyés ou pilotés par une
  expression héritée. Les boutons de presets Wiggle et Wave ont été retirés :
  les déformations procédurales sont désormais dans le node `Deform`, tandis que
  GridWarp reste un maillage éditable à la main. Les points aberrants restent
  écrêtés dans leur voisinage de cellule, et l’overlay du viewer, le rendu et le
  chargement de projet appliquent le même écrêtage à 0,6 cellule. Le rendu
  n'attribue de couverture que lorsque la résolution inverse ramène le pixel
  dans la cellule déformée : le bord extérieur reste donc transparent au lieu
  d'être étiré depuis un échantillon de bord.

#### `HeatDistortion`

- **Rôle :** Déplacer les pixels avec un bruit procédural animé.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Amplitude`, `Scale`, `Octaves`, `Seed`, `Animation › Evolution`, `Animation › Direction`, `Options › Clamp Source`, `Options › Mix`.

#### `Deform`

- **Rôle :** Appliquer l’un de quatre déformateurs procéduraux, chacun dans son onglet.
- **Connecteurs :** `Input` · `UV` · `Mask`
- **Réglages :** `Options › Deformer`, `Options › Clamp Source`, `Options › Black Outside`, `Options › Mix`.
- **Onglet Heat :** `Heat › Amplitude`, `Heat › Scale`, `Heat › Octaves`, `Heat › Seed`, `Heat › Evolution`, `Heat › Direction`.
- **Onglet IDistort :** `IDistort › U Channel`, `IDistort › V Channel`, `IDistort › Alpha Channel`, `IDistort › Unpremultiply UV`, `IDistort › UV Offset`, `IDistort › UV Scale`, `IDistort › Filter`, `IDistort › Unpremultiply`. L’image UV est lue depuis le connecteur `UV`.
- **Onglet Wobble :** `Wobble › Jaggedness`, `Wobble › Phase`, `Wobble › X Scale`, `Wobble › Y Scale`, `Wobble › Random Seed`, `Wobble › Strength`, `Wobble › Wobble`, `Wobble › Speed`. C’est la déformation irrégulière et douce vue dans Fusion ; son Strength est distinct du Strength universel.
- **Onglet Wave :** `Wave › Amplitude`, `Wave › Cycles`, `Wave › Speed`, `Wave › Phase`, `Wave › Shape`, `Wave › Axis`, `Wave › Centre`, `Wave › Wavelength`. Shape propose `Linear` ou `Circular` ; en mode linéaire, Axis agit sur Both, X ou Y.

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
- **Réglages :** `Method › Method`, `Temporal › Neighbour Frames`, `Temporal › Temporal Amount`, `Temporal › Motion Threshold`, `Temporal › Flicker Reduction`, `Spatial › Spatial Amount`, `Spatial › Radius (px)`, `Spatial › Edge Threshold`, `Spatial › Chroma Amount`, `Profile › Noise Profile Gain`, `Options › Smart Sharpen`, `Options › Mix`.
- `Noise Profile Gain` met à l’échelle une estimation automatique du bruit dans les zones plates ; `0` retrouve l’ancienne protection par contours seulement. `Flicker Reduction` retire une partie de la dérive globale de luminosité avant la moyenne temporelle. `Smart Sharpen` est une correction unsharp légère et désactivée par défaut.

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
- **Fonctionnement :** la luminance RVB est retirée avant de mesurer la
  distance, afin que les zones d’écran ombrées et les couleurs neutres ou
  sombres du sujet ne soient pas détourées. Le résultat est un matte de premier
  plan prémultiplié : la couleur clé devient transparente et le sujet reste
  opaque. `Spill Suppress` retire l’excédent du canal dominant de la couleur
  clé.

#### `DiffKey`

- **Rôle :** Créer un matte à partir de la différence entre deux entrées.
- **Connecteurs :** `A` · `B` · `Mask`
- **Réglages :** `Gain`, `Invert`, `Premultiply`.

#### `Speck`

- **Rôle :** Keyer à clean plate de type IBK de Nuke, implémenté avec les contrôles et les conventions PIK, avec despill et masques.
- **Connecteurs :** `Fg` · `PFg` · `C` · `Bg` · `InM` · `OutM` · `Mask`
- **Réglages :** `Key › Screen Type`, `Key › Screen Colour`, `Key › No Key`, `Key › Red Weight`, `Key › Blue/Green Weight`, `Key › Alpha Bias`, `Despill › Despill Bias`, `Despill › Use Alpha Bias for Despill`, `Despill › Screen Subtraction`, `Screen Matte › Clamp`, `Screen Matte › Clip Black`, `Screen Matte › Clip White`, `Replace › Screen Replace`, `Replace › Screen Replace Colour`, `Replace › Source Alpha`, `Replace › Inside Replace`, `Replace › Inside Replace Colour`, `Background › Use Bg Luminance`, `Background › Use Bg Chroma`, `Background › Colorspace`, `Output › Output Mode`.
- **Screen Type `Pick`** utilise **Screen Colour** comme référence et ignore le clip `C`, comme PIK. La clé est un matte de premier plan (0 sur fond vert pur, 1 sur le sujet) : Combined Matte, Premultiplied et Composite gardent donc le sujet au lieu du fond. **Alpha Bias** est une référence grise divisée dans PFg et la couleur d’écran avant le key ; ajouter le même biais aux deux entrées ne l’annule plus.
- **Screen Subtraction** soustrait `(1 - matte) × couleur d’écran / despill bias`. Les pixels de premier plan opaque gardent donc leurs couleurs d’origine ; le biais de despill n’est plus ajouté comme une constante magenta.
- **Screen Replace** et **Inside Replace** n’agissent que sur la partie du matte réellement relevée par **Clip Black/White** ou par le masque intérieur. Un sujet déjà opaque garde donc sa couleur, même si ces réglages sont en `Soft Color`.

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

#### `MultiMerge`

- **Rôle :** Composer jusqu’à dix premiers plans matés sur un fond, dans l’ordre.
- **Connecteurs :** `Background` (en haut) · `FG0`…`FG9` (à gauche) ·
  `Mask0`…`Mask9` (à droite)
- **Réglages :** tiroirs `FG0`…`FG9`, chacun avec `Blend`, `Opacity`,
  `Mask Channel` et `Invert Mask`.

  Le fond entre par le haut et chaque FG numéroté par la gauche, comme les
  objets d’un `Scene 3D`. Les FG utilisent la couleur jaune de Merge et les
  mattes sa couleur bleue. Chaque FG possède son propre matte à droite :
  `Mask0` appartient à `FG0`, `Mask1` à `FG1`, et ainsi de suite. Il n’y a pas
  de connecteur `Mask` global supplémentaire : le premier matte est déjà
  `Mask0`. Brancher un FG laisse une nouvelle paire FG/Matte libre, jusqu’à
  FG9. Chaque matte s’applique à son FG avant que FG0 ne soit composé sur le
  fond, puis FG1 sur le résultat, et ainsi de suite. Les boutons `+ FG` / `− FG`
  de l’inspecteur ajoutent ou retirent une paire complète et contrôlent le
  nombre de tiroirs FG affichés.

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

- **Rôle :** Sélectionner une entrée parmi un nombre illimité de sources à chaque frame.
- **Connecteurs :** `Input 0` · `Input 1`, avec `+ Input` / `− Input` pour ajouter ou retirer des connecteurs sans limite haute.
- **Réglages :** `Input` (index de source en base zéro, keyé par paliers).

### 5.6 Transform

#### `STMap`

- **Rôle :** Remapper une image avec une carte UV normalisée.
- **Connecteurs :** `UV` · `Source` · `Mask`
- **Réglages :** `Channels › U Channel`, `Channels › V Channel`, `Channels › Alpha Channel`, `Channels › Unpremultiply UV`, `Mapping › UV Offset`, `Mapping › UV Scale`, `Mapping › V Origin`, `Mapping › Wrap U`, `Mapping › Wrap V`, `Sampling › Filter`, `Sampling › Clamp Output`, `Sampling › Black Outside`, `Options › Unpremultiply`, `Options › Mix`.

#### `Retime`

- **Rôle :** Modifier le timing d’un clip avec une vitesse et une courbe de warp.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Timing › Reverse Input`, `Timing › Speed`, `Warp › Warp Curve`, `Sampling › Filter`.
- Les points de la courbe peuvent devenir Bezier avec des poignées tangentes comme en Roto.

#### `Transform`

- **Rôle :** Translation, rotation et mise à l’échelle autour d’un centre, avec flou de mouvement de style Natron.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Translate › Translate X`, `Translate › Translate Y`, `Scale › Scale X`, `Scale › Scale Y`, `Rotate › Rotate`, `Pivot › Centre X`, `Pivot › Centre Y`, `Options › Wrap Edges`, `Motion Blur › Enable`, `Motion Blur › Shutter`, `Motion Blur › Offset`, `Motion Blur › Samples`.

#### `CornerPin`

- **Rôle :** Déformation perspective à quatre points.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Top Left`, `Top Right`, `Bottom Right`, `Bottom Left`.
- La sélection du node affiche quatre poignées déplaçables sur le Viewer, sans grille. Les sliders ne servent qu’au réglage fin ; les points image sont le contrôle principal.

#### `Crop`

- **Rôle :** Rogner l’image à un rectangle et éventuellement recadrer le format de sortie.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Rectangle › Left`, `Rectangle › Top`, `Rectangle › Right`, `Rectangle › Bottom`, `Rectangle › Softness`, `Output › Reformat Output`, `Output › Black Outside`.
- Pendant la modification des valeurs, un guide gris clair montre les nouvelles limites dans le Viewer ; il disparaît quand les réglages se stabilisent.

#### `Reformat`

- **Rôle :** Redimensionner l’image vers un format prédéfini ou personnalisé.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Format › Preset`, `Format › Width`, `Format › Height`, `Options › Force This Shape`, `Options › Center`, `Options › Black Outside`, `Type › Type`.
- Les presets sont Custom, 480p, 576p, 720p, 1440p, FHD, 2K, UHD, 4K et 8K. Width/Height restent des champs numériques sans slider ; Scale et Scale X/Y ont été supprimés. Type arrive en dernier avec Project, Box, Width, Height, Fit, Fill et Distort.

#### `Tracking2D`

- **Rôle :** Suivre des points 2D et produire un mouvement de type path, stabilisation ou affine.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Tracks`, `Active Track`, `Auto Track › Auto Tracks`, `Auto Track › Auto Separation (px)`, `Reference Frame`, `Output`, `Pattern Size (px)`, `Search Area (px)`, `Match Metric`, `Pre-Blur`, `Match Against`, `Prediction`, `Min Match`, `Match Margin`, `If Match Is Low`, `Transform Model`, `Jitter Period`.

  Les images analysées reçoivent le même pré-flou que les motifs mémorisés.
  Un candidat doit être confirmé par une recherche inverse dans l’image
  précédente ; un pic vérifié proche de la prédiction peut départager une
  égalité de score, sinon les autres pics distincts sont essayés avant
  d’écrire un frame en hold. Les explications sont masquées derrière le bouton
  **Info** de l’inspecteur et s’ouvrent dans une fenêtre flottante refermable.

#### `PlanarTracker`

- **Rôle :** Suivre un plan et produire un corner pin, une stabilisation ou une translation.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Corners`, `Reference Frame`, `Output`, `Patch Size (px)`, `Search Area (px)`, `Feature Grid`, `Min Match`.

  Les nouveaux nodes utilisent **Track Only** par défaut : l’image n’est pas
  déformée, mais l’homographie des coins pilote quand même le Track Paint de
  Roto et les exports Transform. Choisissez **Corner Pin**, **Stabilize** ou
  **Translate** seulement si le tracker doit déformer sa propre image. Les
  projets sauvegardés conservent leur mode Output. En Stabilize l’image recule,
  mais la peinture Roto suit toujours le mouvement de la surface référence →
  courante.

  La grille est ajustée en pixels avec une homographie RANSAC robuste. Les
  points aberrants sont rejetés, le modèle dégrade vers la similarité ou la
  translation si nécessaire, et un coin qui sauterait plus loin que la fenêtre
  de recherche conserve le quad précédent au lieu d’écrire une clé bloquée à
  la limite du format. Les explications sont masquées derrière le bouton
  **Info** de l’inspecteur et s’ouvrent dans une fenêtre flottante refermable.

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

- **Rôle :** Lampe ponctuelle, directionnelle, ambiante, à aire, spot ou environnement HDRI dans la scène 3D. Les lampes ponctuelles projettent des ombres et peuvent ombrer chaque objet sur lui-même.
- **Connecteurs :** aucun
- **Réglages :** `Light › Type`, `Light › Colour`, `Light › Intensity`, `Light › Lock Intensity`, `Light › Range`, `Area › Area Width`, `Area › Area Height`, `Area › Area Samples`, `Spot › Spot Angle`, `Spot › Spot Penumbra`, `HDRI › HDRI File`, `HDRI › HDRI Rotation`, `HDRI › HDRI Samples`, `HDRI › Specular`, `HDRI › AO Strength`, `HDRI › AO Samples`, `HDRI › AO Radius`, `Shadow › Cast Shadow`, `Shadow › Self Shadow`, `Shadow › Shadow Softness`, `Shadow › Shadow Bias`, `Light Linking › Light Linking`, `Light Linking › Linked Objects`, `Translate › Translate X`, `Translate › Translate Y`, `Translate › Translate Z`, `Rotate › Rotate X`, `Rotate › Rotate Y`, `Rotate › Rotate Z`, `Scale › Scale`, `Scale › Lock Scale`.
- **HDRI :** choisir `Type = HDRI`, puis utiliser le bouton **Load** à côté de **HDRI File** : il ouvre un sélecteur d’OpenEXR flottant et de fichiers Radiance `.hdr`/`.pic`, inutile de taper le chemin. **Colour** teinte l’environnement et **Intensity** met son échelle. **HDRI Rotation** décale la longitude du panorama ; **HDRI Samples** (1-256) règle la qualité de l’intégration hémisphérique diffuse. **Specular** (0-4) contrôle les reflets filtrés par la rugosité à partir d’une pyramide de radiance ; les métaux teintent le reflet avec leur couleur de base. **AO Strength**, **AO Samples** et **AO Radius** ajoutent une occlusion hémisphérique déterministe de la géométrie de scène à la lumière diffuse et spéculaire, avec **Shadow Bias** comme décalage des rayons. Aucun fond HDRI n’est affiché. Pour les lampes ponctuelles, **Cast Shadow** active les ombres portées et **Self Shadow** permet à un maillage de bloquer ses propres rayons ; le tiroir **Shadow** est ouvert par défaut. `Comps/HDRI Reference.noda` est la référence HDRI et `Comps/3D Shadow.noda` celle des ombres.

#### `Card3D`

- **Rôle :** Plan texturé placé dans l’espace 3D.
- **Connecteurs :** `IMG`
- **Réglages :** `Translate › Translate X`, `Translate › Translate Y`, `Translate › Translate Z`, `Rotate › Rotate X`, `Rotate › Rotate Y`, `Rotate › Rotate Z`, `Size › Width`, `Size › Height`, `Size › Project Ratio`, `Size › Lock Scale`, `Size › Scale Z`, `Size › Uniform Scale`, `Mesh › Subdivisions X`, `Mesh › Subdivisions Y`, `Bend › Bend Angle`, `Bend › Bend Axis`, `Bend › Bend Origin`, `Options › Opacity`, `Options › Double Sided`.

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
- **Réglages :** `Model › Geometry`, `Model › Model (glb/gltf/obj/fbx/abc)`, `Model › Size`, `Model › Detail`, `Translate › Translate X`, `Translate › Translate Y`, `Translate › Translate Z`, `Rotate › Rotate X`, `Rotate › Rotate Y`, `Rotate › Rotate Z`, `Scale › Scale X`, `Scale › Scale Y`, `Scale › Scale Z`, `Scale › Lock Scale`, `Scale › Uniform Scale`, `Model › Visible`.
- **Primitives :** mettre `Geometry` sur `Plane`, `Cube` ou `Sphere` construit un maillage UV au lieu de lire un fichier. `Size` est la plus grande dimension et `Detail` règle les subdivisions du plan ou les segments de la sphère. Les primitives acceptent une image de matériau 3D, le déplacement, les plaques projectées et les ombres comme les maillages importés ; `File` conserve le chemin du modèle enregistré.

#### `Material3D`

- **Rôle :** Matériau PBR réutilisable pour les objets 3D. Il s’applique au maillage importé par `Model3D` et au maillage de `Text3D` via son connecteur **Material** ; il ne s’applique ni aux `Card3D` ni aux `Particle3D`.
- **Connecteurs :** `A` · `COLOR` · `METAL` · `ROUGH` · `DISP` (de haut en bas ; `DISP` est l’entrée du bas)
- **Réglages :** `Material › Material Type`, `Surface › Base Colour`, `Surface › Metallic`, `Surface › Roughness`, `Surface › Reflection`, `Surface › Alpha Cutoff`, `Emission › Emissive`, `Displacement › Displacement Scale`, `Displacement › Displacement Midlevel`, `Displacement › Displacement Direction`, `Options › Double Sided`.
- **Reflection :** vaut `1` par défaut, soit le lobe GGX physiquement correct. Une valeur plus faible réduit le lobe spéculaire dans le raytracing ; `0` supprime l’image réfléchie tout en conservant l’éclairage diffus et les ombres. La probabilité spéculaire inutilisée est rendue à la branche diffuse, donc la surface ne s’assombrit pas. Cette triche ne concerne que Raytrace Render.
- **UV :** les images sont échantillonnées avec les UV interpolés du maillage (`TEXCOORD_0` glTF, `vt` OBJ, `LayerElementUV` FBX ou `uv` Alembic). `COLOR` donne l’albedo, `METAL` et `ROUGH` utilisent sa luminance, `A` sert de seuil alpha par texel et `DISP` déplace les sommets à leur UV. Le filtrage est au texel le plus proche avec répétition ; sans UV, l’image est lue en `(0, 0)`.

#### `Text3D`

- **Rôle :** Maillage 3D de texte réellement extrudé, construit à partir des contours des glyphes, avec taille, espacement et chanfrein ; la police peut être choisie parmi toutes les fontes installées sur l’ordinateur. **Geometry** permet de repasser sur `Legacy`, l’empilement de plaques historique, et **Shading** choisit entre `Unlit` (la couleur saisie arrive telle quelle dans l’image) et `Lit` (coloré par les 3D Light).
- **Connecteurs :** `Material` (un `Material3D` ; il remplace la couleur unie et est toujours éclairé en PBR)
- **UV :** automatiques. Tout le bloc est projeté dans un seul repère plan, `u` de gauche à droite et `v` de bas en haut ; les murs latéraux utilisent une projection boîte du même repère, `v` allant du capot arrière au capot avant.
- **Réglages :** `Translate › Translate X`, `Translate › Translate Y`, `Translate › Translate Z`, `Rotate › Rotate X`, `Rotate › Rotate Y`, `Rotate › Rotate Z`, `Scale › Scale X`, `Scale › Scale Y`, `Scale › Scale Z`, `Scale › Lock Scale`, `Text › Text`, `Text › Font`, `Text › Size`, `Text › Resolution (px/unit)`, `Geometry › Geometry`, `Geometry › Extrude`, `Geometry › Bevel`, `Geometry › Bevel Resolution`, `Paragraph › Character Spacing`, `Paragraph › Line Spacing`, `Paragraph › Align`, `Paragraph › Shear`, `Style › Bold`, `Style › Underline`, `Options › Colour`, `Options › Shading`, `Options › Opacity`, `Options › Double Sided`.

#### `Particle3D`

- **Rôle :** Émetteur 3D déterministe propre à Noda. Les anciens modèles Fyrox/Legacy ont été retirés de Master ; le système livré partage la même mémoire et les mêmes formules entre CPU et GPU. Les positions naissent dans un volume **Point**, **Sphere** ou **Box**, puis sont animées par gravité, traînée et turbulence curl-noise déterministe, avec des courbes de taille/opacité/couleur sur la durée de vie. Une icône sphère repère le nœud ; une plaque IMG facultative fournit la couleur et l’alpha du sprite. L’état d’une frame est reconstruit depuis un cache d’instantanés toutes les 30 frames : l’ordre de navigation dans la timeline ne change jamais le résultat. Les sprites font face à la caméra et commencent verticalement : **Random Rotation** est désactivé par défaut, donc une planche de sprites se lit à l’endroit et **Spin** n’a aucun effet. Activez **Random Rotation** pour donner à chaque particule un angle initial aléatoire animé par **Spin**. Les sprites sont triés de l’arrière vers l’avant. **Blend** vaut `Add` par défaut : les particules émettent de la lumière et les bords translucides d’un sprite étiré ne peuvent pas assombrir une particule plus brillante derrière eux. Choisissez `Over` pour de la fumée ou des drapeaux qui doivent occulter l’arrière-plan. Les cartes de particules n’écrivent jamais le tampon de profondeur.
- **Connecteurs :** `IMG` (sprite facultatif)
- **Réglages :** `Translate › Translate X/Y/Z`, `Scale › Scale`, `Scale › Lock Scale` ; `Emitter › Initial State`, `Emitter › Face Camera`, `Emitter › Random Rotation`, `Emitter › Blend` (`Add`/`Over`), `Emitter Shape`, `Random Seed`, `Max Particles`, `Birth Rate / s`, `Sphere Radius`, `Box Width`, `Box Height`, `Box Depth` ; `Physics › Velocity X/Y/Z`, `Velocity Variance`, `Gravity X/Y/Z`, `Drag`, `Turbulence`, `Noise Scale`, `Noise Speed` ; `Lifetime › Life Min/Max`, `Size Start/End`, `Opacity Start/End`, `Curve Exponent`, `Spin` ; `Motion › Motion Blur` ; `Colour › Start Colour`, `End Colour`.

#### `VdbIn`

- **Rôle :** Importer une image ou une séquence numérotée `.vdb` OpenVDB comme volume de scène. Les grilles scalaires comme `density` et `flames` d’Embergen sont décodées et raymarchées ; les grilles vectorielles comme velocity conservent leurs métadonnées mais ne sont pas échantillonnées.
- **Connecteurs :** aucun
- **Réglages :** `File › File`, `Sequence › VDB Sequence`, `First File`, `Last File`, `Frame Step`, `Timeline Start`, `Volume › Grids`, `Coordinate System`, `Shading › Density Grid`, `Emission Grid`, `Emission Mode` (`Heat`, `Blackbody`, `RGB Grids`), `Emission Gain`, `Smoke Colour`, `Fire Colour`, `Temperature Grid`, `Kelvin Scale`, `Red/Green/Blue Grid`, `Density Threshold`, `Density Gamma`, `Density Scale`, `Ray Steps`, `Memory › Cached Frames`, plus `Translate` et `Scale`. Blackbody lit une grille de température en kelvin et **Emission Gain** pilote l’intensité émissive ; RGB Grids prend la couleur dans trois grilles scalaires et utilise l’émission amplifiée comme intensité. Smoke Colour et Fire Colour définissent la teinte Heat et le repli lorsqu’une grille manque. Seules les frames visitées sont décodées et mises en cache. Le bouton de parcours **File** filtre désormais les fichiers `.vdb` et détecte la série numérotée à côté de la frame choisie, y compris les noms Embergen sans zéro de padding comme `explosion_12.vdb` ; le bouton **Seq** permet de rescanner un chemin saisi manuellement. **Coordinate System** `Z-up (Blender)` tourne la grille de -90° autour de X pour l’amener dans la scène Y-up de Noda : les exports EmberGen et Blender restent droits ; `Y-up (Maya)` laisse la transformation inchangée. **Scale** pivote autour du centre des bornes de la grille : un gros volume importé rétrécit sur place au lieu de sortir du cadre. Un VDB portant ses propres unités, une explosion importée est en général bien plus grande que la scène ; **Fit to Volume** lit les bornes de densité de la frame affichée et règle **Scale** et **Translate** pour poser le volume sur l’origine avec son plus grand côté à 2 unités, en sautant les frames vides comme la frame 0 d’une déflagration. Cadrez ensuite la caméra de scène sur l’origine pour le voir. Le pic de densité de chaque frame est normalisé sur une référence fixe avant **Density Scale**, afin qu’un export très dense ne sature pas et qu’un feu de camp faible ne disparaisse pas ; **Density Threshold** s’applique dans ces unités normalisées, en CPU comme en GPU. Placez le nœud sous un `3D Scene` et reliez ce hub à `Scanline Render` ; `Comps/VDB Reference.noda` est un exemple fonctionnel avec la frame de feu de camp CC0 fournie, et `Comps/VDB Test1 Fixed.noda` montre le cadrage corrigé de `Gasoline_Explosion_01`.

#### `ScanlineRender`

- **Rôle :** Rastériser la scène 3D à travers la caméra du hub.
- **Connecteurs :** `Scene`
- **Réglages :** `Sampling › Anti-aliasing`, `Options › Backend`, `Options › Background`.

#### `RaytraceRender`

- **Rôle :** Path tracing progressif en WGSL sur le même sous-graphe 3D. Seuls les maillages `Model3D` compilés participent : les cards, particules et volumes restent sur le chemin scanline. La caméra vient du connecteur CAM du hub Scene. Un BVH borné est construit par maillage et sur les instances, ce qui évite l’épuisement de la pile avec les modèles importés denses. Les réflexions spéculaires utilisent un échantillonnage GGX des normales visibles avec Fresnel de Schlick : à roughness 1, le sol garde un large halo diffus et non une copie nette de la scène. Pour une triche artistique, mettez **Reflection** du matériau à 0 : la réflexion disparaît alors que l’éclairage diffus et les ombres restent.
- **Connecteurs :** `Scene`
- **Réglages :** `Sampling › Samples`, `Sampling › Sampler` (`PCG`, `Halton`, `Sobol`), `Sampling › Tile Size`, `Output › Output` (`Beauty`, `Albedo`, `Normal`, `Depth`, `Position`, `ObjectID`).

### 5.8 Other

#### `Custools`

- **Rôle :** Outil personnalisé réutilisable chargé depuis un fichier .custools.
- **Connecteurs :** `Input` · `Mask`
- **Réglages :** `Custom Tool › Custom Tool`, `Custom Tool › Tool Name`, `Custom Tool › Description`.

#### `Backdrop`

- **Rôle :** Cadre graphique qui regroupe des nodes avec une étiquette et une couleur.
- **Connecteurs :** aucun
- **Réglages :** `Label`, `Colour`, `Width`, `Height`.
- **Interaction graphe :** un Backdrop ouvert se sélectionne et se déplace uniquement par sa barre de titre ; son corps reste du canevas, donc un marquee tracé à l’intérieur sélectionne les nodes qu’il contient. Le coin inférieur droit sert au redimensionnement.

### 5.9 OFX

#### `Ofx`

- **Rôle :** Exécuter un plugin OpenFX installé sur le système.
- **Connecteurs :** `Source` · `Mask`
- **Réglages :** `OFX Plugin` et les paramètres découverts dans le plugin. Les paramètres de type bouton poussoir OFX sont dessinés comme des boutons et envoient l’action utilisateur au plugin ; un plugin peut s’en servir pour ouvrir sa propre fenêtre.
- L’hôte fournit l’InteractSuite OFX et crée/détruit les interacts de paramètres personnalisés, mais ne dessine pas les widgets OpenGL du plugin dans le panneau de paramètres de Noda.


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

## 7. Pilotage MCP en direct

Noda 0.12.1 contient un serveur MCP dans tous les builds normaux. Il est désactivé
par défaut ; activez-le dans **Edit > Preferences > Live Control (MCP)**. Le
serveur écoute uniquement `127.0.0.1` et utilise Streamable HTTP/JSON-RPC à
l’adresse `http://127.0.0.1:7654/mcp`. Définissez un jeton bearer avant
d’exposer ce point d’accès via un tunnel. Pour les clients MCP de bureau,
utilisez plutôt le pont stdio :

```sh
noda --mcp-attach
noda --mcp-attach 7777
NODA_MCP_TOKEN=secret noda --mcp-attach 7777
```

Les outils de lecture inspectent le projet, la sélection et le statut en direct.
Les outils d’édition modifient les paramètres, les nodes, les liens, la tête de
lecture et le Viewer, et créent des états d’annulation normaux. Les outils
Fichiers et Rendu ont leurs propres autorisations. La suppression d’un node,
la sauvegarde du projet et un rendu vers un fichier demandent confirmation dans
une fenêtre flottante. Les appels sont placés dans une file traitée par le
thread UI : ils suivent les mêmes règles de recalcul que les éditions locales
et ne modifient jamais le projet depuis un thread secondaire. Un journal borné
est écrit dans `mcp-audit.jsonl` à côté du fichier de préférences.

L’ancien mode `noda --mcp <projet>` reste un pont stdio en lecture seule. Il
n’ouvre aucune fenêtre et ne peut pas modifier le projet.
