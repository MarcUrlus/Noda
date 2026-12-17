# Noda — Keyboard shortcuts / Raccourcis clavier

This file is the canonical shortcut sheet for the portable distribution.
Update it **in the same commit as any shortcut change**. `scripts/package_portable.py`
copies it into `docs/KEYBOARD-SHORTCUTS.md` in every ZIP, and
`scripts/check_shortcuts.py` runs before packaging to catch accidental removal of
the core bindings.

Ce fichier est la liste canonique des raccourcis de la distribution portable.
Mettez-le à jour **dans le même commit que toute modification de raccourci**.
`scripts/package_portable.py` le copie dans `docs/KEYBOARD-SHORTCUTS.md` de chaque
ZIP, et `scripts/check_shortcuts.py` s’exécute avant l’empaquetage pour éviter la
suppression accidentelle des liaisons essentielles.

`Ctrl` also covers `Cmd` on macOS where the code accepts egui's `command`
modifier. `Maj` means `Shift`. Contextual shortcuts such as `J` and the viewer
`C` / `Z` keys are ignored while a text field has focus.

`Ctrl` couvre aussi `Cmd` sur macOS lorsque le code accepte le modificateur
`command` d’egui. `Maj` signifie `Shift`. Les raccourcis contextuels comme `J`
et les touches `C` / `Z` du Viewer sont ignorés lorsqu’un champ de texte a le
focus.

## 1. Global / Général

| Keys / Touches | Action (FR) | Action (EN) |
| --- | --- | --- |
| `Ctrl+N` | Nouveau projet | New project |
| `Ctrl+O` | Ouvrir un projet | Open a project |
| `Ctrl+S` | Sauvegarder | Save |
| `Ctrl+Z` | Annuler | Undo |
| `Ctrl+Shift+Z` / `Ctrl+Y` | Rétablir | Redo |
| `Ctrl+C` | Copier les nodes sélectionnés | Copy selected nodes |
| `Ctrl+V` | Coller les nodes au curseur du graphe | Paste nodes at the graph cursor |
| `Alt+I` | Créer une instance du node sélectionné | Create an instance of the selected node |
| `Suppr` / `Backspace` | Supprimer la sélection ; sur le Dope Sheet ou le Curve Editor, supprimer les keys sélectionnées | Delete the selection; over the Dope Sheet or Curve Editor, delete selected keys |
| `Espace` | Lecture / arrêt | Play / stop |
| `Ctrl+Espace` | Viewer plein écran / retour au layout | Toggle fullscreen Viewer |
| `F` | Cadrer la sélection, tous les nodes, la plage temporelle ou les keys sélectionnées selon le panneau survolé | Frame the selection, all nodes, the timeline range or selected keys, depending on the hovered panel |
| `A` | Graph ↔ éditeur d’animation ; sur le Dope Sheet / Curve Editor, sélectionner toutes les keys | Toggle Graph ↔ animation editor; over the Dope Sheet / Curve Editor, select all keys |
| `K` | Keyer le canal sélectionné, ou tous les paramètres du node sélectionné | Key the selected channel, or every parameter of the selected node |
| `Maj+K` / `Shift+K` | Aller à la key précédente | Go to the previous key |
| `B` | Bypass du node sélectionné, ou onglet Project si rien n’est sélectionné | Bypass the selected node, or open the Project tab when nothing is selected |
| `M` / `O` / `G` / `T` | Ajouter Merge / Roto / Grade / Transform | Add Merge / Roto / Grade / Transform |
| `V` | Connecter le node sélectionné au Viewer 1 (le crée si absent) | Connect the selected node to Viewer 1 (creating it if needed) |
| `V` puis `2`–`9` (`V2`…`V9`) | Connecter le même node sélectionné au Viewer numéroté correspondant | Connect that same selected node to the matching numbered Viewer |
| `1`–`9` | Activer le Viewer correspondant | Activate the matching Viewer slot |
| `Maj+X` / `Shift+X` | Inverser Foreground et Background d’un Merge/ZCompose/Lightwrap | Swap Foreground and Background on Merge/ZCompose/Lightwrap |
| `J` | Ouvrir le menu des bookmarks du graphe | Open the graph bookmark menu |
| `Ctrl+J` | Enregistrer la vue courante comme bookmark | Save the current view as a bookmark |
| `Échap` | Annuler un picker de couleur, quitter un panneau maximisé, fermer un menu ou annuler un renommage | Cancel a colour picker, leave a maximized pane, close a menu or cancel a rename |
| `Entrée` | Valider un renommage dans le graphe | Commit an in-graph rename |

## 2. Node Graph / Graphe de nodes

| Keys / Touches | Action (FR) | Action (EN) |
| --- | --- | --- |
| `Clic` ou `drag` dans le vide | Désélectionner tous les nodes | Clear the node selection |
| `Maj+clic` / `Shift+click` | Ajouter ou retirer un node de la sélection | Add or remove a node from the selection |
| `Ctrl+clic` sur un node / `Ctrl+click` on a node | Retirer ou ajouter un node de la sélection (bascule) | Remove or add a node from the selection (toggle) |
| `Maj+drag` / `Shift+drag` | Marquee additive | Additive marquee selection |
| `Tab` | Ouvrir la liste des outils au pointeur ; le clic droit n’ouvre que le menu du node / du backdrop | Open the tool list at the pointer; right-click only opens the node / backdrop menu |
| `Espace+drag` / `Space+drag` | Déplacer la vue du graphe | Pan the graph view |
| `Molette` / wheel | Zoomer / dézoomer le graphe | Zoom the graph view |
| `Ctrl+clic` sur un noodle | Insérer un Null | Insert a Null |
| `Alt+clic` sur un port | Déconnecter l’entrée, ou toutes les sorties branchées depuis un port de sortie | Disconnect an input, or every link leaving an output port |
| `Double-clic` sur l’en-tête | Renommer le node | Rename the node |
| `Double-clic` sur le node | Envoyer vers le Viewer | Send to the Viewer |

`Tab` est traité par le Node Graph avant la barre de menus : il ouvre la liste des outils même si un menu du haut garde le focus clavier. Il ne sert plus à naviguer de menu en menu.

`Tab` is handled by the Node Graph before the menu bar: it opens the tool list even when a top menu still owns keyboard focus. It no longer navigates between menus.

## 3. Viewer, masques et gizmos / Viewer, masks and gizmos

| Keys / Touches | Action (FR) | Action (EN) |
| --- | --- | --- |
| `C` sur le Viewer, point de masque sélectionné | Transformer le point en coin | Make the selected mask point a corner |
| `Z` sur le Viewer, point de masque sélectionné | Transformer le point en lisse | Make the selected mask point smooth |
| `Maj+clic` sur une poignée | Ajouter / retirer le point de la sélection ; sans `Maj`, créer un point | Toggle a point in the selection; without `Shift`, add a new point |
| `Alt+drag` sur une tangente | Rend les deux tangentes indépendantes ; sans `Alt`, elles restent symétriques | Make Bezier tangents independent; without `Alt` they stay mirrored |
| `Maj+drag` sur un gizmo Transform | Transformation uniforme | Uniform transform drag |
| `Ctrl/Cmd+drag` sur un gizmo Transform | Réglage fin | Fine transform drag |
| `Molette` / wheel | Zoomer / dézoomer le Viewer | Zoom the Viewer |
| `Maj+drag` sur un curseur de paramètre | Pas fin | Fine slider increments |

## 4. Animation et console / Animation and console

| Keys / Touches | Action (FR) | Action (EN) |
| --- | --- | --- |
| `A` dans Dope Sheet / Curve Editor | Sélectionner toutes les keys | Select all keys |
| `F` dans Dope Sheet / Curve Editor | Cadrer les keys sélectionnées | Frame selected keys |
| `Suppr` / `Backspace` dans Dope Sheet / Curve Editor | Supprimer les keys sélectionnées | Delete selected keys |
| `K` | Keyer le canal sélectionné, sinon tous les paramètres du node | Key the selected channel, otherwise every parameter of the node |
| `Maj+K` / `Shift+K` | Key précédente | Previous key |
| `↑` / `↓` dans la console | Historique des expressions | Expression history |
| `Entrée` dans la console | Exécuter l’expression | Execute the expression |
| `Ctrl/Cmd+Entrée` dans un champ d’expression | Appliquer l’expression | Apply the expression |

## Maintenance

When adding or renaming a shortcut:

1. Update `src/` and this file in the same commit.
2. Keep both the French and English action columns in sync.
3. Run `python scripts/check_shortcuts.py`.
4. Rebuild the ZIP with `python scripts/package_portable.py <output.zip>`.

Lors de l’ajout ou du renommage d’un raccourci :

1. Mettez à jour `src/` et ce fichier dans le même commit.
2. Gardez les colonnes française et anglaise synchronisées.
3. Exécutez `python scripts/check_shortcuts.py`.
4. Reconstruisez le ZIP avec `python scripts/package_portable.py <output.zip>`.
