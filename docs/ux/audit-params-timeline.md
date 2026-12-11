# Audit UX — Paramètres / Inspecteur et Timeline

Date : 2026-12-06
Zone : `src/ui/params.rs` (4106 l.), `src/ui/timeline.rs` (604 l.)
Statut : **lecture seule** — aucune modification de code produit.
Complément : `docs/ux/UX_AUDIT_FRAMEWORK.md` (grille, parcours, règles de priorisation).

Hors périmètre de ce rapport (déjà livré, non re-signalé) : Grade colour UI rework
(popup HDR + slider master), reset global par node, sensibilité réduite des sliders
de transform, durcissement `clamp_f32`/`clamp_i32`, contrôles autotrack avec
affichage de la confiance.

---

## 1. Vue d'ensemble

### 1.1 Inspecteur (`params::show`)

L'inspecteur est **entièrement reconstruit à chaque frame**, sans cache de layout
ni mémoïsation. `app.rs:4895` appelle `params::show(...)` dans le panneau de droite,
et `app.rs:6032-6040` demande un repaint tant que `dirty`, `deferred_rebuild`,
`continuous_interaction`, `full_pending`, `range` ou `tracking` est vrai :

```rust
// src/app.rs:6032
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

`continuous_interaction` vaut `self.graph.is_interacting() || pointer_down`
(`app.rs:5962-5963`) : **pendant tout drag de slider, l'inspecteur complet est
reconstruit à chaque frame de mouvement du pointeur**.

Chaîne par frame, pour le node sélectionné :

| Étape | Emplacement | Nature |
|---|---|---|
| `candidates` = tous les noms de nodes | `app.rs:4831-4837` | O(N nœuds), N `String` |
| `eval_node_values` | `app.rs:4888-4892` | HashMap + évaluation de **toutes** les expressions |
| sync des valeurs animées | `params.rs:1818-1825` | O(P), clone de `Value` |
| `default_params()` | `params.rs:2002-2006` | **Vec\<Param\> complet reconstruit** |
| boucle grille | `params.rs:2012-2739` | O(P) lignes, chacune avec lookups O(P) |
| `show_key_square` | `params.rs:2144-2153` | 3 parcours de `keys` par param |
| `attach_expression_menu` | `params.rs:2724` | clone `key` + `expression` par param |
| section Expressions | `params.rs:2926-3007` | 2ᵉ boucle O(P) + `expression_value_label` |
| sections spécifiques | `params.rs:3010-3473` | I/O fichier (Custools), catalogues, listes |

Le **rendu image** est bien différé pendant un geste continu
(`rebuild_request`, `app.rs:1101-1117`) : c'est une mitigation réelle et
importante. En revanche **le coût UI n'est pas différé** : la reconstruction de
l'inspecteur, elle, a lieu à chaque frame de drag.

### 1.2 Timeline (`timeline::show`)

`app.rs:3696-3710` :

```rust
fn timeline_contents(&mut self, ui: &mut egui::Ui) {
    let before = self.project.current_frame;
    let selected = self.selected_ids();
    let key_frames = timeline::key_frames(&self.project, &selected);
    let format_changed = timeline::show(/* … */);
    if format_changed || frame_change_needs_rebuild(before, self.project.current_frame) {
        self.dirty = true;
    }
}
```

`key_frames` est recalculé **à chaque frame** (`timeline.rs:104-119`) en parcourant
tous les params de tous les nodes sélectionnés, avec une déduplication en
`Vec::contains` (O(K²)) et un `graph.node()` linéaire par id. Le rendu de la règle
(`timeline.rs:324-343`) parcourt **toutes les frames de la plage visible**, pas
seulement celles qui reçoivent une graduation.

### 1.3 Lecture croisée

Les deux zones partagent le même défaut structurel : **aucune des deux ne
mémoïse quoi que ce soit entre deux frames**, alors que les deux sont repeintes en
continu pendant un drag (`continuous_interaction`). Le coût UI par frame est donc
entièrement payé pendant les gestes où l'utilisateur attend justement de la
fluidité.

---

## 2. Findings

### UX-PARAM-1 — `default_params()` reconstruit tout le jeu de paramètres par frame, puis est re-parcouru par param

- `parcours` : J-PARAM (sélection d'un node → affichage de l'inspecteur → drag d'un slider)
- `symptôme` : l'inspecteur paraît « lourd » dès qu'un node est sélectionné, même sans rien toucher, et le drag d'un slider semble moins fluide que le curseur ne le devrait.
- `preuve` :
  ```rust
  // src/ui/params.rs:2002
  let defaults = if node.kind == NodeKind::Ofx {
      crate::ofx::default_params_for(&node.t("plugin"))
  } else {
      node.kind.default_params()
  };
  ```
  ```rust
  // src/ui/params.rs:2103 — dans la boucle `for i in 0..node.params.len()`
  let default_param = defaults.iter().find(|d| d.key == key).cloned();
  ```
  `default_params()` (`src/model/node.rs:3061`) appelle `base_params()` puis pousse
  les params de masque : chaque `Param` alloue `key`, `label`, `group`, `options`.
- `travail bloquant` : construction d'un `Vec<Param>` complet (P params × 4+ `String`) sur le thread UI, puis P recherches linéaires **et** P clones de `Param` (dont `keys: Vec<Keyframe>` et `options: Vec<String>`).
- `coût par frame` : O(P²) comparaisons de `String` + O(P) clones de `Param` + O(P) allocations. redondant : `defaults` ne sert qu'à un `find` par clé et à `show_strength_row` (`params.rs:3534`).
- `hypothèse` : `defaults` est calculé par frame parce qu'il est utilisé à deux endroits de la même fonction ; un index `HashMap<&str, &Param>` (ou un cache par `NodeKind`) supprimerait la quasi-totalité du coût sans changer le comportement.
- `mesure` : sélectionner un node Blur (P ≈ 10), puis un node Transform ou Grade (P ≈ 20-30) ; mesurer le temps de `params::show` avec un compteur autour de l'appel (`app.rs:4895`). Attendu : le temps par frame croît quadratiquement avec P. `mesure : à instrumenter` pour les valeurs absolues.
- `feedback` : aucun feedback spécifique ; l'utilisateur ne perçoit qu'une latence globale.
- `friction cognitive` : aucune.
- `sévérité` : 3
- `fréquence` : 5
- `confiance` : haute
- `correctif proposé` : construire `defaults` une seule fois par frame **et** l'indexer par clé, ou le mettre en cache par `NodeKind` dans un `OnceLock`/`HashMap` ; ne cloner le `Param` par défaut que sur le clic de reset réel (`params.rs:2139`).
- `test de non-régression` : test unitaire asserant que `params::show` sur un node à P params n'alloue pas plus de K `Param` clones quand aucun reset n'est déclenché (compteur d'allocation, ou test de temps relatif P vs 2P).

---

### UX-PARAM-2 — `eval_node_values` évalue toutes les expressions du node à chaque frame

- `parcours` : J-PARAM (node avec expression → inspection → drag d'un slider)
- `symptôme` : un node portant une expression (notamment Python) rend l'inspecteur visiblement plus lent, et le drag d'un slider sur ce node devient saccadé.
- `preuve` :
  ```rust
  // src/app.rs:4888
  let expr_values = crate::script::eval_node_values(
      &self.project,
      id,
      self.project.current_frame as f32,
  );
  ```
  ```rust
  // src/script.rs:1777
  pub fn eval_node_values(project: &Project, id: NodeId, frame: f32) -> HashMap<String, Value> {
      let mut values = HashMap::new();
      /* … */
      for p in &node.params {
          if let Ok(value) = eval_param_value(p, id, &mut ctx) {
              values.insert(p.key.clone(), value);
          }
      }
      values
  }
  ```
  `eval_param_value` → `eval_param_value_detailed` (`script.rs:1286`) : sans
  expression, `param.value_at(ctx.frame)` (clone de `Value`) ; en mode Python,
  `eval_python_expression` (`script.rs:1669-1682`) fait `Python::attach` +
  `python_globals` + `py.eval`.
- `travail bloquant` : sur le thread UI, P clones de clé, P `Value` évalués, une `HashMap` complète ; pour chaque expression Python, une attach + eval d'interpréteur.
- `coût par frame` : O(P) allocations + O(E) évaluations d'expressions, dont E interpreters Python. La map est ensuite relue en `params.rs:1818-1825` avec un `.get(&p.key).cloned()` par param.
- `hypothèse` : la valeur n'est utile que pour les params réellement animés ou pilotés par expression ; évaluer tout le node à chaque frame est un raccourci qui paie P évaluations pour quelques params concernés.
- `mesure` : node avec 1 expression Python simple (`time`), puis 1 expression native ; mesurer le temps de `eval_node_values` par frame via un `Instant` autour de `app.rs:4888`. Comparer avec un node sans expression. `mesure : à instrumenter`.
- `feedback` : aucun ; l'expression est déjà visible dans l'inspecteur, mais son coût ne l'est pas.
- `friction cognitive` : aucune.
- `sévérité` : 4
- `fréquence` : 5
- `confiance` : haute
- `correctif proposé` : ne calculer `expr_values` que pour les params `is_animated() || expression.is_some()` (le filtre existe déjà côté lecture en `params.rs:1819`), et ne pas construire de `HashMap` intermédiaire quand le node n'a aucune expression.
- `test de non-régression` : test asserant que `eval_node_values` sur un node sans expression ni clé renvoie une map vide sans appeler l'évaluateur (mock/compteur sur `eval_param_value`).

---

### UX-PARAM-3 — L'éditeur d'expression valide et évalue le candidat à chaque frame, et `eval_expression_text` clone le graphe entier

- `parcours` : J-PARAM (clic droit sur une valeur → « Edit Expression… » → frappe)
- `symptôme` : la fenêtre d'expression se fige ou saccade à la frappe, proportionnellement à la taille du projet, alors qu'elle ne devrait faire que valider un texte.
- `preuve` :
  ```rust
  // src/ui/params.rs:501 — dans show_expression_editor, exécuté à chaque frame
  let preview = validate_expression_candidate(
      &state.text, &param, state.language, node_id, project, frame,
  );
  ```
  ```rust
  // src/ui/params.rs:452
  let mut candidate = param.clone();
  candidate.expression_language = language;
  eval_expression_text(expr, &candidate, node_id, &project.graph, &project.format, frame)
  ```
  ```rust
  // src/script.rs:1815 — dans eval_expression_text_detailed
  let mut graph = graph.clone();
  ```
  `show_expression_editor` est appelé inconditionnellement en `app.rs:6017`.
- `travail bloquant` : par frame et tant que la fenêtre est ouverte : `validate_expression_text` (parse complet, ou `compile()` Python en `script.rs:1691`), `param.clone()`, **clone intégral du `Graph`** (tous les nodes, tous les params, toutes les clés), puis évaluation. Le clone est fait pour installer le candidat dans un graphe jetable.
- `coût par frame` : O(taille totale du projet) en mémoire et en temps, à chaque frame, pour un simple aperçu de valeur.
- `hypothèse` : le clone du graphe sert uniquement à résoudre les références croisées (`Name.param`) pendant la validation ; il est proportionnel au projet et non au texte en cours de frappe.
- `mesure` : projet de 200 nodes avec ~10 clés par node ; ouvrir l'éditeur d'expression sur un node et mesurer le temps de `show_expression_editor` par frame. Attendu : le temps croît linéairement avec le nombre de nodes. `mesure : à instrumenter`.
- `feedback` : le feedback (ligne « frame N → valeur ») est présent et immédiat, ce qui rend le gel d'autant plus paradoxal pour l'utilisateur.
- `friction cognitive` : l'utilisateur ne peut pas deviner que la taille du projet affecte la frappe dans cette fenêtre.
- `sévérité` : 4
- `fréquence` : 4
- `confiance` : haute
- `correctif proposé` : ne valider que lorsque `state.text` ou `state.language` change (le code efface déjà `state.error` en `params.rs:582`, mais revalide quand même), et remplacer le clone du graphe par une résolution en lecture seule sur le graphe emprunté.
- `test de non-régression` : test asserant que `show_expression_editor` n'appelle pas l'évaluateur quand le texte est inchangé entre deux frames (compteur d'appels), et que la validation d'une expression sans référence croisée ne clone pas le graphe.

---

### UX-PARAM-4 — Un node Custools relit et re-parse son fichier `.custools` à chaque frame, puis ré-applique la définition

- `parcours` : J-PARAM (sélection d'un node Custom Tool → inspection → drag d'un contrôle)
- `symptôme` : l'inspecteur d'un Custom Tool est nettement plus lent que les autres, et le drag d'un de ses contrôles est visqueux.
- `preuve` :
  ```rust
  // src/ui/params.rs:1974
  if node.kind == NodeKind::Custools {
      let path = node.t("custools_file");
      if !path.trim().is_empty() {
          if let Ok(def) = crate::model::custools::CustoolDefinition::load(Path::new(&path)) {
              crate::model::custools::apply_definition(node, &def, &path);
          }
      }
  ```
  ```rust
  // src/model/custools.rs:153
  pub fn load(path: &Path) -> Result<Self, String> {
      let text = fs::read_to_string(path)/* … */?;
      let definition: Self = serde_json::from_str(&text)/* … */?;
      definition.validate()?;
      Ok(definition)
  }
  ```
  ```rust
  // src/model/custools.rs:338
  pub fn apply_definition(node: &mut Node, definition: &CustoolDefinition, path: &str) {
      let old: Vec<Param> = node.params.clone();
      node.params.retain(|p| !p.group.starts_with("Custool · "));
  ```
- `travail bloquant` : **I/O disque** (`fs::read_to_string`), désérialisation JSON, validation, puis `node.params.clone()` complet et reconstruction des params exposés — le tout sur le thread UI, à chaque frame, tant que le node est sélectionné.
- `coût par frame` : O(taille du fichier) + O(P) clones de `Param` + O(P) allocations. Le coût est celui d'un chargement de fichier par frame.
- `hypothèse` : la définition est rechargée pour suivre une modification externe du fichier ; aucune condition ne distingue « le fichier a changé » de « on redessine l'inspecteur ».
- `mesure` : sélectionner un node Custom Tool dont le `.custools` fait ~50 ko ; mesurer le temps de `params::show` par frame et le nombre d'ouvertures de fichier (compteur dans `CustoolDefinition::load`). Attendu : 1 lecture + 1 parse par frame. `mesure : à instrumenter`.
- `feedback` : aucun.
- `friction cognitive` : aucune.
- `sévérité` : 4
- `fréquence` : 5
- `confiance` : haute
- `correctif proposé` : ne recharger que si le `mtime` du fichier a changé, ou sur action explicite (bouton « Recharger ») ; mettre en cache la définition dans egui temp data.
- `test de non-régression` : test asserant que deux appels consécutifs de `params::show` sur un node Custools ne relisent pas le fichier (compteur d'appels sur `load`).

---

### UX-PARAM-5 — Les noms de tous les nodes sont clonés à chaque frame pour la liste des entrées

- `parcours` : J-PARAM (sélection d'un node → ouverture de la liste déroulante d'une entrée)
- `symptôme` : sur un projet dense, le simple fait d'afficher l'inspecteur coûte plus cher, et l'ouverture d'une liste d'entrées est moins instantanée.
- `preuve` :
  ```rust
  // src/app.rs:4831
  let candidates: Vec<(u64, String)> = self
      .project
      .graph
      .nodes
      .iter()
      .map(|n| (n.id, n.name.clone()))
      .collect();
  ```
  `candidates` est utilisé en `params.rs:3489-3516` pour les `ComboBox` d'entrées — y compris ceux qui sont fermés.
- `travail bloquant` : N allocations de `String` + un `Vec` par frame.
- `coût par frame` : O(N nœuds) allocations, indépendamment du fait qu'une liste est ouverte.
- `hypothèse` : la liste est construite eagerly parce que `params::show` en a besoin pour tous les sockets, alors qu'elle n'est réellement lue que dans les `show_ui` des `ComboBox` ouverts.
- `mesure` : projet de 500 nodes ; mesurer le temps de `app.rs:4831-4837` par frame. `mesure : à instrumenter`.
- `feedback` : aucun.
- `friction cognitive` : aucune.
- `sévérité` : 2
- `fréquence` : 5
- `confiance` : haute
- `correctif proposé` : ne construire les noms que dans le closure `show_ui` du `ComboBox` (donc seulement quand il est ouvert), ou emprunter `&str` au lieu de cloner.
- `test de non-régression` : test asserant qu'aucune allocation de `String` n'a lieu dans `timeline_contents`/`right_panel` quand aucune liste d'entrées n'est ouverte.

---

### UX-PARAM-6 — L'état de clé est recalculé pour chaque param à chaque frame, avec deux chaînes formatées par param animé

- `parcours` : J-PARAM (node animé → inspection → lecture des carrés de clé)
- `symptôme` : sur un node fortement animé, l'inspecteur est plus lent alors que rien ne change visuellement.
- `preuve` :
  ```rust
  // src/ui/params.rs:1169 — show_key_square, appelé par param (params.rs:2144)
  let animated = p.is_animated();
  let has_key = p.key_at(frame as f32).is_some();
  let (previous_key, next_key) = key_frames_around(p, frame);
  ```
  ```rust
  // src/ui/params.rs:1141
  fn key_frames_around(p: &Param, frame: i32) -> (Option<i32>, Option<i32>) {
      let f = frame as f32;
      (
          p.keys.iter().rev().find(|k| k.frame < f - 0.5)/* … */,
          p.keys.iter().find(|k| k.frame > f + 0.5)/* … */,
      )
  }
  ```
  ```rust
  // src/ui/params.rs:1228 — alloué même si le bouton n'est pas survolé
  .on_hover_text(match previous_key {
      Some(f) => format!("Previous key: frame {}", f),
      None => "No previous key".into(),
  });
  ```
  `key_at` est également un parcours linéaire (`src/model/param.rs:635`).
- `travail bloquant` : 3 parcours de `keys` par param par frame, plus 2 `format!()` par param animé par frame (y compris dans la liste « Driven controls », `params.rs:2964`).
- `coût par frame` : O(P × K) comparaisons + O(P_animés) allocations de `String`.
- `hypothèse` : `key_frames_around` est en O(K) alors que `keys` est trié (`set_key` insère en position triée, `param.rs:661-666`) ; une recherche dichotomique rendrait l'opération O(log K). Les `format!` d'infobulle sont évalués eagerly.
- `mesure` : node avec 20 params dont 10 animés à 100 clés chacun ; mesurer `params::show` par frame. Attendu : croissance linéaire en K. `mesure : à instrumenter`.
- `feedback` : les infobulles « Previous key: frame N » sont présentes et correctes.
- `friction cognitive` : les boutons `<` / `>` n'apparaissent que si `animated` (`params.rs:1220`) : un param non animé n'a aucun moyen de naviguer, ce qui est cohérent mais non expliqué.
- `sévérité` : 3
- `fréquence` : 5
- `confiance` : haute
- `correctif proposé` : recherche dichotomique sur `keys` (trié par construction) ; ne formater les infobulles que sur survol.
- `test de non-régression` : test de propriété sur `key_frames_around` comparant la version dichotomique à la version linéaire sur des jeux de clés aléatoires (y compris clés à `frame ± 0.5`).

---

### UX-PARAM-7 — Un menu contextuel d'expression est attaché à chaque cellule de valeur, à chaque frame

- `parcours` : J-PARAM (clic droit sur une valeur → menu Expression)
- `symptôme` : le clic droit sur une valeur met un temps perceptible à ouvrir le menu sur un node à beaucoup de paramètres.
- `preuve` :
  ```rust
  // src/ui/params.rs:2724 — fin de chaque ligne de la grille
  attach_expression_menu(ui, node.id, p, &mut changed);
  ```
  ```rust
  // src/ui/params.rs:336
  fn attach_expression_menu(ui: &mut egui::Ui, node_id: NodeId, param: &mut Param, changed: &mut bool) {
      let key = param.key.clone();
      let expression = param.expression.clone().unwrap_or_default();
      let language = param.expression_language;
      let has_expression = !expression.trim().is_empty();
      ui.response().context_menu(|ui| { /* … */ });
  }
  ```
- `travail bloquant` : 2 clones de `String` par param par frame + enregistrement d'un `context_menu` par cellule.
- `coût par frame` : O(P) clones + O(P) enregistrements de menu, que le menu soit ouvert ou non.
- `hypothèse` : le menu est attaché sur `ui.response()` pour couvrir toutes les cellules, sans vérifier si un clic droit est en cours.
- `mesure` : `mesure : à instrumenter` — mesurer le temps de la boucle grille `params.rs:2012-2739` sur un node à 30 params.
- `feedback` : le menu s'ouvre correctement.
- `friction cognitive` : l'entrée « Edit Expression… » n'est pas indiquée par un affordance visuelle ; seule l'infobulle « right-click a value to edit » (`params.rs:2942`) la mentionne, en bas de l'inspecteur.
- `sévérité` : 2
- `fréquence` : 5
- `confiance` : haute
- `correctif proposé` : n'attacher le menu que si un clic droit a été reçu sur la cellule dans cette frame.
- `test de non-régression` : test asserant que le nombre d'enregistrements de menu contextuel est nul quand aucun `Event::PointerButton` secondaire n'est présent dans l'input.

---

### UX-PARAM-8 — Le flash de reset alloue un `Id` avec `String` par param et peut forcer un repaint continu

- `parcours` : J-PARAM (clic sur le nom d'un param → reset)
- `symptôme` : après un reset, l'inspecteur continue de se redessiner pendant ~0,35 s, et le coût est payé pour tous les params du node.
- `preuve` :
  ```rust
  // src/ui/params.rs:52
  fn reset_flash_id(node: NodeId, key: &str) -> egui::Id {
      egui::Id::new(("slate-parameter-reset-flash", node, key.to_string()))
  }
  ```
  ```rust
  // src/ui/params.rs:66
  fn reset_flash_strength(ctx: &egui::Context, node: NodeId, key: &str) -> f32 {
      /* … */
      Some(seconds) if seconds < RESET_FLASH_SECONDS => {
          ctx.request_repaint();
          1.0 - seconds / RESET_FLASH_SECONDS
      }
      /* … */
  }
  ```
  ```rust
  // src/ui/params.rs:2104 — par param, par frame
  let flash = reset_flash_strength(ui.ctx(), node_id, &key);
  ```
- `travail bloquant` : une allocation de `String` + un hachage d'`Id` par param par frame ; après un « Reset All », `mark_reset_flash` est appelé pour **tous** les params (`params.rs:1868-1870`), donc P flashs actifs simultanément.
- `coût par frame` : O(P) allocations ; et pendant 0,35 s, un repaint forcé par param ayant un flash actif.
- `hypothèse` : l'`Id` est recalculé plutôt que dérivé d'un `Id` stable ; `request_repaint` est appelé par param au lieu d'une fois par frame.
- `mesure` : `mesure : à instrumenter` — compter les `request_repaint` et les allocations sur 0,4 s après un « Reset All » sur un node à 30 params.
- `feedback` : le flash orange est présent, lisible, et c'est un bon feedback.
- `friction cognitive` : le reset par clic sur le nom n'est pas découvrable autrement que par l'infobulle « Click to reset to default » (`params.rs:2125`).
- `sévérité` : 2
- `fréquence` : 3
- `confiance` : haute
- `correctif proposé` : stocker l'`Id` de flash une fois par node (ou utiliser `Id::new(node)` + index de param), et n'appeler `request_repaint` qu'une fois par frame si au moins un flash est actif.
- `test de non-régression` : test asserant qu'un « Reset All » sur un node à P params ne produit qu'un seul `request_repaint` par frame.

---

### UX-PARAM-9 — Chaque slider paie un clone/restauration de la table de styles et un dessin de graduations

- `parcours` : J-PARAM (drag d'un slider)
- `symptôme` : les sliders sont légèrement moins réactifs que le curseur, et le coût est payé même pour les sliders non survolés.
- `preuve` :
  ```rust
  // src/ui/params.rs:822
  fn with_thin_slider_style<T>(ui: &mut egui::Ui, width: f32, add: impl FnOnce(&mut egui::Ui) -> T) -> T {
      let old_interact = ui.spacing().interact_size.y;
      let old_slider_width = ui.spacing().slider_width;
      let old_body = ui.style().text_styles.get(&TextStyle::Body).cloned();
      ui.spacing_mut().interact_size.y = SLIDER_HEIGHT;
      ui.spacing_mut().slider_width = width;
      ui.style_mut().text_styles.insert(TextStyle::Body, FontId::proportional(5.0));
      let response = add(ui);
      /* … restauration … */
  }
  ```
  ```rust
  // src/ui/params.rs:1404 — add_slider_f32
  if stale_slider_edit(ui, &response) {
      *value = before;
  } else if response.changed() {
      *changed = true;
  }
  draw_graduations(ui, response.rect);
  reserve_graduations(ui);
  ```
  `draw_graduations` (`params.rs:780-817`) émet 1 `rect_filled` + 1 `rect_stroke`
  + 6 `line_segment` par slider ; `GRADUATIONS = 4` (`params.rs:19`).
- `travail bloquant` : par slider et par frame : 1 clone de `FontId`, 1 insertion + 1 réinsertion dans `text_styles`, 8 primitives de dessin.
- `coût par frame` : O(S sliders) × (allocation de style + 8 shapes). Sur un node à 20 sliders, 160 shapes et 20 mutations de style par frame.
- `hypothèse` : le style est muté puis restauré pour chaque widget au lieu d'être posé une fois pour toute la grille ; les graduations sont redessinées même quand le slider n'a pas bougé.
- `mesure` : node à 20 sliders ; mesurer le temps de `params::show` par frame, puis le nombre de shapes émis. `mesure : à instrumenter`.
- `feedback` : le feedback de drag est bon (le slider suit le pointeur, la graduation est lisible).
- `friction cognitive` : la graduation n'a pas d'étiquette de valeur ; seule l'infobulle du slider de précision donne une information (`params.rs:1480`).
- `sévérité` : 2
- `fréquence` : 5
- `confiance` : haute
- `correctif proposé` : poser le style mince une fois autour de la grille ; ne redessiner les graduations que si le rect a changé.
- `test de non-régression` : test asserant que `params::show` émet le même nombre de shapes pour deux frames consécutives sans interaction (absence de dérive de layout).

---

### UX-PARAM-10 — `paired_axis_scope` est un parcours O(P) avec allocations, appelé par param

- `parcours` : J-PARAM (node avec contrôles X/Y → affichage de l'inspecteur)
- `symptôme` : coût invisible mais constant sur tous les nodes possédant des paires X/Y.
- `preuve` :
  ```rust
  // src/ui/params.rs:2015 — dans la boucle grille
  let axis_scope = paired_axis_scope(node, &key);
  ```
  ```rust
  // src/ui/params.rs:196
  fn paired_axis_scope(node: &Node, key: &str) -> Option<String> {
      let partner = paired_axis_partner(key)?;
      if !node.params.iter().any(|p| p.key == partner) {
          return None;
      }
      /* … */
      Some(prefix.to_string())
  }
  ```
  `paired_axis_partner` (`params.rs:178-192`) alloue déjà un `String` avant même
  de savoir si le partenaire existe.
- `travail bloquant` : P × (1 `String` + 1 parcours de P params) par frame.
- `coût par frame` : O(P²) comparaisons + O(P) allocations.
- `hypothèse` : le résultat ne dépend que de `(node.kind, key)`, qui est statique pour un node donné ; il est recalculé par frame.
- `mesure` : `mesure : à instrumenter`.
- `feedback` : aucun.
- `friction cognitive` : la case « Link X/Y » n'apparaît que si `has_linkable_xy_controls` (`params.rs:1959`), ce qui est cohérent.
- `sévérité` : 2
- `fréquence` : 5
- `confiance` : haute
- `correctif proposé` : calculer l'ensemble des paires X/Y une fois par node (avant la boucle) plutôt que par param.
- `test de non-régression` : test asserant que le nombre d'appels à `paired_axis_partner` pour un node à P params est O(P) et non O(P²).

---

### UX-PARAM-11 — Les listes d'options (enum, canaux EXR, espaces colorimétriques, polices) sont reconstruites à chaque frame, même ComboBox fermé

- `parcours` : J-PARAM (node Channels Manager / ColorSpace / Text → inspection)
- `symptôme` : l'inspecteur de ces nodes est plus lent au repos, et l'ouverture d'une liste est moins immédiate.
- `preuve` :
  ```rust
  // src/ui/params.rs:2249
  let opts = p.options.clone();
  ```
  ```rust
  // src/ui/params.rs:2461 — Channels Manager, par frame
  for layer in crate::engine::exr_io::layer_names(channels)
      .into_iter()
      .chain(crate::engine::exr_io::layer_names(b_channels))
  ```
  ```rust
  // src/ui/params.rs:2553 — ColorSpace, par frame
  let options = crate::engine::ocio::config_for(colour.config.as_deref())
      .map(|cfg| cfg.color_space_names())
      .unwrap_or_default();
  ```
  `color_space_names` (`src/engine/ocio/mod.rs:307-316`) clone tous les noms et
  les trie. `config_for` est bien mis en cache (`ocio/mod.rs:550-564`), donc seul
  le `Vec<String>` est reconstruit.
  ```rust
  // src/ui/params.rs:2519 — Text, par frame
  for entry in crate::engine::fonts::catalog().iter() { /* … */ }
  ```
- `travail bloquant` : clones de `Vec<String>` + tri, sur le thread UI, par frame, pour des `ComboBox` fermés.
- `coût par frame` : O(options) allocations par param concerné. Pour un EXR à 40 layers, 40+ `String` par frame.
- `hypothèse` : les options sont construites avant le `show_ui` du `ComboBox`, alors qu'egui ne les lit que si la liste est ouverte.
- `mesure` : node Channels Manager sur un EXR à 40 layers ; mesurer `params::show` par frame. `mesure : à instrumenter`.
- `feedback` : le « Scanning installed fonts… » (`params.rs:2512`) est un bon feedback d'attente, mais il n'apparaît que dans la liste ouverte.
- `friction cognitive` : aucune.
- `sévérité` : 2
- `fréquence` : 4
- `confiance` : haute
- `correctif proposé` : déplacer la construction des options dans le closure `show_ui` des `ComboBox`.
- `test de non-régression` : test asserant que `layer_names` n'est pas appelé quand le `ComboBox` est fermé.

---

### UX-PARAM-12 — Un node OFX clone son descripteur et reconstruit la liste des plugins à chaque frame

- `parcours` : J-PARAM (sélection d'un node OpenFX → inspection)
- `symptôme` : l'inspecteur OFX est plus lent au repos, proportionnellement au nombre de plugins installés.
- `preuve` :
  ```rust
  // src/ui/params.rs:1826 — par frame
  let ofx_descriptor = if node.kind == NodeKind::Ofx {
      let id = node.t("plugin");
      if id.trim().is_empty() { None } else { Some(crate::ofx::plugin_descriptor(&id)) }
  } else { None };
  ```
  ```rust
  // src/ui/params.rs:3094 — par frame
  let plugins = crate::ofx::plugin_list();
  ```
  ```rust
  // src/ofx/host.rs:314 — plugin_descriptor
  .descriptors.get(identifier).cloned()
  ```
  ```rust
  // src/ofx/host.rs:275 — plugin_list
  ensure_discovered();
  let reg = registry().lock().unwrap();
  reg.plugins.iter().map(|p| { /* 2 clones de String par plugin */ }).collect()
  ```
- `travail bloquant` : un verrou de registre (`lock().unwrap()`) + un clone complet d'`OfxDescriptor` + une reconstruction de `Vec<(String, String)>` par frame.
- `coût par frame` : O(nombre de plugins) allocations + 1 clone de descripteur.
- `hypothèse` : `plugin_descriptor` renvoie un `OfxDescriptor` owned (clone) plutôt qu'un `Arc`, ce qui force le clone par frame ; `plugin_list` est appelé avant le `show_ui`.
- `mesure` : `mesure : à instrumenter` — mesurer `params::show` sur un node OFX avec 20 plugins installés.
- `feedback` : l'erreur « Plugin error: … » (`params.rs:3145`) est affichée, bon point.
- `friction cognitive` : aucune.
- `sévérité` : 3
- `fréquence` : 4
- `confiance` : moyenne
- `correctif proposé` : renvoyer `Arc<OfxDescriptor>` ; ne construire `plugin_list` que dans le closure du `ComboBox`.
- `test de non-régression` : test asserant que `plugin_descriptor` n'est pas appelé plus d'une fois par frame pour un node OFX donné.

---

### UX-PARAM-13 — Le drag d'un slider invalide le rendu à chaque frame de mouvement, et l'UI entière est repeinte

- `parcours` : J-PARAM (press sur un slider → drag → release)
- `symptôme` : le drag d'un slider est « collant » : le curseur suit, mais l'image ne se met à jour qu'au relâchement, et l'UI semble occupée pendant tout le geste.
- `preuve` :
  ```rust
  // src/ui/params.rs:1406 — add_slider_f32, à chaque frame de drag
  } else if response.changed() {
      *changed = true;
  }
  ```
  ```rust
  // src/ui/params.rs:1460 — add_precision_slider_f32
  if (*value - before).abs() > f32::EPSILON {
      *changed = true;
  }
  ```
  ```rust
  // src/app.rs:5962
  let pointer_down = ctx.input(|i| i.pointer.primary_down());
  let continuous_interaction = self.graph.is_interacting() || pointer_down;
  ```
  ```rust
  // src/app.rs:1108 — rebuild_request
  if interacting {
      if dirty || deferred { RebuildRequest::Deferred } else { RebuildRequest::None }
  }
  ```
  ```rust
  // src/app.rs:6034
  || continuous_interaction
  ```
- `travail bloquant` : le **rendu image est bien différé** jusqu'au relâchement (`RebuildRequest::Deferred`) — c'est un choix assumé et documenté (`app.rs:5954-5961`). En revanche `continuous_interaction` force `request_repaint` à chaque frame, donc l'inspecteur complet (UX-PARAM-1 à 12) est reconstruit à chaque frame de mouvement.
- `coût par frame` : O(N + P² + E) travail UI par frame de drag, pour un geste qui ne change qu'un `f32`.
- `hypothèse` : la mitigation du rendu (différer l'image) a été appliquée, mais pas la mitigation symétrique côté UI (ne reconstruire que la ligne en cours de drag).
- `mesure` : node Transform ; drag d'un slider sur 60 frames ; mesurer le frame time UI (hors rendu) et le nombre de frames où `RebuildRequest::Preview` est émis. Attendu : 1 seul `Preview`, mais 60 reconstructions complètes de l'inspecteur. `mesure : à instrumenter`.
- `feedback` : le feedback est **partiel** — le slider et sa valeur suivent le pointeur immédiatement, mais l'image du viewer ne change qu'au relâchement. Sur un node lent, l'écart entre le geste et l'image est perceptible.
- `friction cognitive` : l'utilisateur ne sait pas que l'image ne se mettra à jour qu'au relâchement ; il peut relâcher, ne rien voir, et re-drag.
- `sévérité` : 3
- `fréquence` : 5
- `confiance` : haute
- `correctif proposé` : pendant un drag, ne redessiner que la ligne du param édité (ou a minima la grille), et/ou afficher un indicateur « rendu en attente » pendant le geste pour expliquer le délai.
- `test de non-régression` : test asserant que pendant un drag de slider, `rebuild_request` ne renvoie jamais `Preview`, et que le nombre d'appels à `params::show` par frame de drag est borné.

---

### UX-PARAM-14 — La saisie numérique valide et invalide le rendu à chaque frappe

- `parcours` : J-PARAM (clic dans un champ numérique → frappe → validation)
- `symptôme` : taper une valeur dans un champ déclenche des recalculs à chaque touche, et l'image saute pendant la frappe.
- `preuve` :
  ```rust
  // src/ui/params.rs:2194 — DragValue, float
  let r = ui.add_sized([drag_w, 18.0], drag);
  if r.changed() {
      changed = true;
  }
  ```
  ```rust
  // src/ui/params.rs:2584 — TextEdit multiligne (Text, Backdrop)
  let r = ui.add(egui::TextEdit::multiline(t)/* … */);
  if r.changed() {
      changed = true;
  }
  ```
  ```rust
  // src/ui/params.rs:2594 — TextEdit monoligne (chemins, etc.)
  let r = ui.add_sized([160.0, 18.0], egui::TextEdit::singleline(t)/* … */);
  if r.changed() {
      changed = true;
  }
  ```
  `changed = true` → `app.rs:4911` `self.dirty = true`.
- `travail bloquant` : chaque frappe invalide le rendu. Le champ `Text` multiligne est le pire cas : chaque caractère saisi déclenche un rendu complet du node Text.
- `coût par frame` : 1 invalidation par frappe, donc un rendu complet par caractère.
- `hypothèse` : egui signale `changed()` à chaque modification du buffer ; le code ne distingue pas « frappe en cours » de « valeur validée » (`lost_focus` / Enter).
- `mesure` : node Text, taper 40 caractères ; compter les invalidations. Attendu : 40. `mesure : à instrumenter`.
- `feedback` : le texte apparaît immédiatement ; l'image également, ce qui est un feedback correct mais coûteux.
- `friction cognitive` : `DISPLAY_DECIMALS = 4` (`params.rs:14`) est appliqué en `min_decimals` **et** `max_decimals` sur tous les `DragValue` flottants (`params.rs:2188-2189`), ce qui force l'affichage de 4 décimales même pour des valeurs entières.
- `sévérité` : 2
- `fréquence` : 4
- `confiance` : haute
- `correctif proposé` : pour les champs `TextEdit`, ne valider que sur `lost_focus` ou Enter ; pour les `DragValue`, garder le commit immédiat (c'est l'usage attendu).
- `test de non-régression` : test asserant qu'une séquence de frappes sans perte de focus ne produit qu'une seule invalidation.

---

### UX-PARAM-15 — Le suivi (track / autotrack) vide le cache du renderer et invalide à chaque frame analysée

- `parcours` : J-PARAM (bouton « Auto Track » → analyse → progression)
- `symptôme` : pendant un tracking, le viewer saute de frame en frame et l'UI se fige par intermittence ; les boutons de l'inspecteur semblent ne plus répondre.
- `preuve` :
  ```rust
  // src/app.rs:5274 — poll_track, sur chaque TrackEvent::Progress
  if engine::set_tracker_points_key(&mut self.project.graph, id, frame, &points) {
      self.project.current_frame = frame.clamp(
          self.project.format.start,
          self.project.format.end,
      );
      self.renderer.clear();
      self.dirty = true;
  }
  ```
  ```rust
  // src/app.rs:5293
  self.status = format!("{}: tracking frame {} ({}/{})…", name, frame, done, total);
  ctx.request_repaint();
  ```
  `poll_track` est appelé à chaque frame depuis `update` (`app.rs:6027`), et
  `tracking.is_some()` force un repaint continu (`app.rs:6037`).
- `travail bloquant` : `self.renderer.clear()` invalide **tout** le cache de rendu (pas seulement le node tracker), et `self.project.current_frame` est déplacé de force vers la frame en cours d'analyse. La boucle `try_recv` (`app.rs:5245-5251`) vide tous les événements disponibles d'un coup.
- `coût par frame` : O(1) `renderer.clear()` mais suivi d'un rendu complet de la composition par frame analysée ; sur un clip de 500 frames, 500 rendus complets.
- `hypothèse` : le streaming des clés dans le graphe est voulu (le commentaire `app.rs:5271-5273` l'explique), mais `renderer.clear()` + `dirty` à chaque événement est plus large que nécessaire — seule la branche tracker est modifiée.
- `mesure` : clip de 200 frames, « Auto Track » ; mesurer le temps total, le nombre de rendus complets et la latence entre deux frames UI. `mesure : à instrumenter`.
- `feedback` : la barre de statut donne « tracking frame N (done/total)… » et `ctx.request_repaint()` est appelé — le feedback de progression **existe**. Il est toutefois placé dans la barre de statut, pas près du bouton.
- `friction cognitive` : aucun bouton « Cancel » visible dans `tracker_controls` (`params.rs:1621-1796`) alors que `Action::CancelTrack` existe (`src/ui/mod.rs:88`) ; l'utilisateur doit deviner comment arrêter. Les boutons « Track ◀ », « Track ▶ », « Both », « Auto Track » ne sont pas désactivés pendant une analyse en cours.
- `sévérité` : 4
- `fréquence` : 3
- `confiance` : haute
- `correctif proposé` : n'invalider que le cache de la branche du node tracker plutôt que `renderer.clear()` ; ne pas déplacer `current_frame` si l'utilisateur a bougé le playhead ; afficher la progression et un bouton « Cancel » à côté des boutons de track, et les désactiver pendant l'analyse.
- `test de non-régression` : test asserant que pendant un tracking, le nombre d'appels à `renderer.clear()` est borné (≤ 1 par frame), et que `current_frame` n'est pas modifié si l'utilisateur a interagi avec la timeline.

---

### UX-PARAM-16 — Deux contrôles « Reset » aux sémantiques différentes, dont un qui détruit les params dynamiques

- `parcours` : J-PARAM (reset d'un node)
- `symptôme` : l'utilisateur ne sait pas quel « Reset » utiliser, et le second peut faire disparaître des contrôles ajoutés dynamiquement.
- `preuve` :
  ```rust
  // src/ui/params.rs:1861 — en-tête : conserve les params dynamiques
  if ui.small_button("Reset All")
      .on_hover_text("Reset every parameter of this node to its default in one click")
      .clicked()
  {
      if reset_all_params(node) { /* … */ }
  }
  ```
  ```rust
  // src/ui/params.rs:3552 — bas de l'inspecteur : remplace tout
  if ui.small_button("Reset").clicked() {
      let defaults = if node.kind == NodeKind::Ofx {
          crate::ofx::default_params_for(&node.t("plugin"))
      } else {
          node.kind.default_params()
      };
      node.params = defaults;
      changed = true;
  }
  ```
  `reset_all_params` (`params.rs:108-124`) conserve explicitement les params sans
  défaut statique (« Parameters added dynamically by a node … are deliberately
  left untouched »), alors que `node.params = defaults` les supprime.
- `travail bloquant` : négligeable (un `Vec<Param>`), mais l'action est destructive.
- `coût par frame` : aucun (les deux sont dans des branches `clicked()`).
- `hypothèse` : le bouton du bas est un vestige antérieur à `reset_all_params` ; les deux coexistent sans distinction visible.
- `mesure` : non applicable — vérifier le comportement : node Scene 3D ou ContactSheet avec params dynamiques, cliquer « Reset » en bas, vérifier la disparition des contrôles.
- `feedback` : le « Reset All » a une infobulle explicite ; le « Reset » du bas n'en a **aucune**.
- `friction cognitive` : deux boutons au libellé quasi identique (« Reset All » vs « Reset »), à deux endroits opposés du panneau, avec des effets différents et une seule infobulle. Le « Reset » du bas est aussi placé à côté du label d'id/position, ce qui le rend peu visible.
- `sévérité` : 3
- `fréquence` : 2
- `confiance` : haute
- `correctif proposé` : supprimer le bouton du bas ou lui donner la même sémantique que `reset_all_params` et une infobulle ; à défaut, les renommer pour distinguer « réinitialiser les valeurs » de « recréer le node ».
- `test de non-régression` : test asserant que les deux chemins de reset préservent les params ajoutés dynamiquement (étendre `reset_all_restores_every_default_and_keeps_dynamic_controls`, `params.rs:3613`).

---

### UX-TL-1 — La règle de la timeline parcourt toutes les frames de la plage visible à chaque frame

- `parcours` : J-TL (lecture de la règle, scrubbing)
- `symptôme` : sur un projet long, la timeline est plus lente à dessiner, et le scrubbing est moins fluide.
- `preuve` :
  ```rust
  // src/ui/timeline.rs:324
  for f in vstart..=vend {
      if f < fmt.start || f > fmt.end || (f - vstart) % step != 0 {
          continue;
      }
      let x = x_of(f);
      let major = (f - vstart) % label_every == 0;
      p.line_segment(/* … */);
      if major {
          p.text(/* … format_time(f, fmt.fps, st.display) … */);
      }
  }
  ```
  Le `continue` filtre, mais l'itération elle-même parcourt **toutes** les frames
  entre `vstart` et `vend`. `vstart`/`vend` valent `st.view.unwrap_or((fmt.start, fmt.end))`
  (`timeline.rs:281`).
- `travail bloquant` : (vend − vstart) itérations avec 2 modulos et 2 comparaisons chacune, plus un `format_time` (allocation de `String`, `src/model/time.rs:71-76`) par graduation majeure.
- `coût par frame` : O(span visible) par frame, pour dessiner au plus ~largeur/34px graduations. Sur un projet de 100 000 frames non zoomé, 100 000 itérations par frame.
- `hypothèse` : la boucle devrait itérer sur `vstart..=vend` **par pas de `step`** (`(0..).map(|i| vstart + i * step)`), ce qui la rend O(span/step) au lieu de O(span). Le calcul de `step` (`timeline.rs:304-312`) garantit déjà que les graduations ne sont pas trop denses.
- `mesure` : projet `fmt.end = 100_000`, règle non zoomée ; mesurer le temps de `timeline::show` par frame. Attendu : croissance linéaire avec `fmt.end`. `mesure : à instrumenter`.
- `feedback` : la règle est correctement graduée.
- `friction cognitive` : `step` et `label_every` sont calculés mais la graduation n'a pas d'indication explicite de l'échelle courante.
- `sévérité` : 3
- `fréquence` : 5
- `confiance` : haute
- `correctif proposé` : itérer par pas de `step` ; ne formater les libellés que pour les graduations majeures (déjà le cas) et les mettre en cache si la plage est stable.
- `test de non-régression` : test asserant que le nombre d'itérations de la boucle de règle est borné par `span/step + 1` (instrumentation) et que le rendu est identique à la version actuelle pour une plage donnée.

---

### UX-TL-2 — Le résumé des clés du node sélectionné est recalculé à chaque frame en O(K²)

- `parcours` : J-TL (node animé sélectionné → affichage de la timeline)
- `symptôme` : la timeline est plus lente quand un node fortement animé est sélectionné, y compris au repos.
- `preuve` :
  ```rust
  // src/app.rs:3699 — dans timeline_contents, à chaque frame
  let key_frames = timeline::key_frames(&self.project, &selected);
  ```
  ```rust
  // src/ui/timeline.rs:104
  pub fn key_frames(project: &Project, ids: &[NodeId]) -> Vec<i32> {
      let mut frames = Vec::new();
      for id in ids {
          let Some(node) = project.graph.node(*id) else { continue };
          for param in &node.params {
              for key in &param.keys {
                  let frame = key.frame.round() as i32;
                  if !frames.contains(&frame) {
                      frames.push(frame);
                  }
              }
          }
      }
      frames.sort_unstable();
      frames
  }
  ```
  `project.graph.node()` est un parcours linéaire (`src/model/graph.rs:342-344`).
- `travail bloquant` : pour chaque id sélectionné, un parcours linéaire de tous les nodes du graphe ; puis tous les params, toutes les clés, avec une déduplication `Vec::contains` en O(K²) ; puis un tri.
- `coût par frame` : O(|ids| × N + P × K + K²) par frame. Avec 1000 clés uniques, ~1 000 000 de comparaisons par frame.
- `hypothèse` : la déduplication est faite par `contains` sur un `Vec` non trié au lieu d'un `HashSet` ou d'un tri + `dedup` ; le résultat ne change que si le projet change.
- `mesure` : node avec 1000 clés uniques ; mesurer le temps de `key_frames` par frame. Attendu : croissance quadratique en K. `mesure : à instrumenter`.
- `feedback` : les barres de clés sont correctement dessinées (`timeline.rs:348-363`).
- `friction cognitive` : les barres sont « thin vertical bars » par conception (`timeline.rs:345-347`) ; elles ne distinguent pas quel param est clé, ce qui est assumé.
- `sévérité` : 3
- `fréquence` : 5
- `confiance` : haute
- `correctif proposé` : collecter dans un `HashSet<i32>` (ou trier puis `dedup`), et ne recalculer que si la signature du projet ou la sélection a changé.
- `test de non-régression` : test de propriété comparant la sortie de `key_frames` actuelle à une version `HashSet` sur des jeux de clés aléatoires, et test de temps relatif K vs 2K.

---

### UX-TL-3 — Le scrubbing invalide le rendu à chaque frame de mouvement, et l'UI entière est repeinte

- `parcours` : J-TL (press sur la règle → drag → release)
- `symptôme` : le curseur de lecture suit le pointeur, mais l'image du viewer ne change qu'au relâchement ; pendant le geste l'UI paraît occupée.
- `preuve` :
  ```rust
  // src/ui/timeline.rs:436
  if st.range_drag.is_none() && (resp.clicked() || resp.dragged()) {
      if let Some(pos) = resp.interact_pointer_pos() {
          let f = frame_at(pos.x);
          *current = f.clamp(fmt.start, fmt.end);
      }
  }
  ```
  ```rust
  // src/app.rs:3707
  if format_changed || frame_change_needs_rebuild(before, self.project.current_frame) {
      self.dirty = true;
  }
  ```
  ```rust
  // src/app.rs:5963
  let continuous_interaction = self.graph.is_interacting() || pointer_down;
  ```
  ```rust
  // src/app.rs:1108 — rebuild_request : le rendu est différé
  if interacting {
      if dirty || deferred { RebuildRequest::Deferred } else { RebuildRequest::None }
  }
  ```
- `travail bloquant` : `current_frame` change à chaque frame de mouvement → `dirty = true` → `RebuildRequest::Deferred` (le rendu est mis en attente, c'est voulu). Mais `continuous_interaction` (`app.rs:6034`) force un repaint complet : timeline + inspecteur + viewer + node graph sont reconstruits à chaque frame de mouvement.
- `coût par frame` : O(N + P² + span + K²) par frame de scrubbing — la somme de tous les findings de cette zone, payée pendant le geste le plus fréquent de la timeline.
- `hypothèse` : le rendu est correctement différé, mais rien ne borne le travail UI pendant le scrub ; `key_frames` (UX-TL-2) et la règle (UX-TL-1) sont recalculés à chaque frame de mouvement alors que ni la sélection ni la plage ne changent.
- `mesure` : projet de 200 nodes, node animé sélectionné ; scrub sur 100 frames ; mesurer le frame time UI et le nombre de `RebuildRequest::Preview`. Attendu : 1 `Preview`, 100 reconstructions UI complètes. `mesure : à instrumenter`.
- `feedback` : **partiel**. Le curseur suit immédiatement, mais l'image ne change qu'au relâchement — sans indication explicite que le rendu est en attente.
- `friction cognitive` : l'utilisateur peut interpréter le délai comme un blocage ; il est tenté de cliquer plusieurs fois.
- `sévérité` : 3
- `fréquence` : 5
- `confiance` : haute
- `correctif proposé` : mettre en cache `key_frames` et le layout de la règle pendant un scrub (ils ne dépendent ni de `current_frame` ni du pointeur) ; afficher un indicateur de rendu en attente.
- `test de non-régression` : test asserant que pendant un scrub, `rebuild_request` ne renvoie jamais `Preview` avant le relâchement, et que `key_frames` n'est pas recalculé plus d'une fois par frame.

---

### UX-TL-4 — La lecture demande un repaint inconditionnel à chaque frame et perd le reliquat de temps

- `parcours` : J-PLAY (PLAY → avance des frames)
- `symptôme` : la lecture consomme du CPU même quand aucune frame n'avance, et la cadence de lecture dérive par rapport au fps du projet.
- `preuve` :
  ```rust
  // src/app.rs:5219
  fn playback(&mut self, ctx: &egui::Context) {
      if !self.timeline.playing {
          return;
      }
      let dt = ctx.input(|i| i.stable_dt).min(0.2);
      self.play_accum += dt;
      let step = 1.0 / self.project.format.fps.max(1.0);
      if self.play_accum >= step {
          self.play_accum = 0.0;
          let before = self.project.current_frame;
          let sel = self.timeline.selection(&self.project.format);
          self.project.current_frame =
              timeline::next_playback_frame(before, &self.project.format, sel);
          if frame_change_needs_rebuild(before, self.project.current_frame) {
              self.dirty = true;
          }
      }
      ctx.request_repaint();
  }
  ```
  `self.play_accum = 0.0` (`app.rs:5227`) jette le reliquat au lieu de le
  soustraire (`self.play_accum -= step`).
- `travail bloquant` : `ctx.request_repaint()` est appelé à **chaque** frame, que la frame ait avancé ou non. À 60 Hz d'affichage et 24 fps de projet, 60 reconstructions UI par seconde pour 24 avances. Chaque reconstruction paie l'inspecteur complet, `key_frames` et la règle.
- `coût par frame` : O(N + P² + span + K²) par frame d'affichage, pas par frame de projet.
- `hypothèse` : le repaint est nécessaire pour accumuler `dt`, mais il pourrait être remplacé par `request_repaint_after(step - play_accum)` ; la perte du reliquat fait dériver la cadence (à 60 Hz / 24 fps, on avance en moyenne toutes les 2,5 frames d'affichage, donc 3 frames → 20 fps effectif au lieu de 24).
- `mesure` : projet à 24 fps, lecture de 240 frames, mesurer le nombre de frames réellement advances par seconde. Attendu avec le code actuel : 20 fps. `mesure : à instrumenter` (vérifier par un test déterministe en simulant `stable_dt`).
- `feedback` : le bouton affiche « STOP » pendant la lecture (`timeline.rs:164`) et le curseur avance — bon feedback.
- `friction cognitive` : la dérive de cadence n'est pas visible ; l'utilisateur peut croire que le projet est simplement lourd.
- `sévérité` : 3
- `fréquence` : 4
- `confiance` : haute
- `correctif proposé` : `self.play_accum -= step` (ou `%= step`) pour conserver le reliquat ; remplacer le repaint inconditionnel par `ctx.request_repaint_after(Duration::from_secs_f32((step - self.play_accum).max(0.0)))`.
- `test de non-régression` : test déterministe simulant une séquence de `stable_dt` à 60 Hz sur un projet 24 fps et asserant que 240 frames de projet sont advances en exactement 10 s simulées.

---

### UX-TL-5 — Aucun zoom ni défilement dans la timeline, et les poignées in/out se confondent hors plage visible

- `parcours` : J-TL (zoom sur la règle, déplacement des marqueurs in/out)
- `symptôme` : impossible de zoomer la règle à la souris ; quand la plage in/out sort de la vue, les deux poignées se superposent et la poignée d'entrée masque celle de sortie.
- `preuve` :
  ```rust
  // src/ui/timeline.rs:293
  let x0 = x_of(in_frame).clamp(rect.left(), rect.right());
  let x1 = x_of(out_frame).clamp(rect.left(), rect.right()).max(x0);
  ```
  ```rust
  // src/ui/timeline.rs:403
  if resp.drag_started_by(egui::PointerButton::Primary) {
      if let Some(pos) = resp.interact_pointer_pos() {
          if (pos.x - x0).abs() <= 8.0 {
              st.range_drag = Some(RangeHandle::In);
          } else if (pos.x - x1).abs() <= 8.0 {
              st.range_drag = Some(RangeHandle::Out);
          }
      }
  }
  ```
  ```rust
  // src/ui/timeline.rs:281
  let (vstart, vend) = st.view.unwrap_or((fmt.start, fmt.end));
  ```
  ```rust
  // src/ui/timeline.rs:39 — reset_selection efface range ET view
  pub fn reset_selection(&mut self) {
      self.range = None;
      self.view = None;
  }
  ```
  `view` n'est écrit que par `frame_selection` (`timeline.rs:45-49`), lui-même
  appelé uniquement par le raccourci `F` (`app.rs:2144`). Aucun handler de molette
  n'existe dans `timeline::show`.
- `travail bloquant` : aucun — c'est un défaut d'ergonomie, pas de performance.
- `coût par frame` : aucun.
- `hypothèse` : quand les deux marqueurs sont hors de la plage visible (ou tous deux au-delà du bord), `x0` et `x1` sont ramenés au même pixel par le `clamp`, donc `|pos.x - x0| <= 8.0` est vrai en premier et la poignée `In` est toujours choisie. Le test `In` avant `Out` (`timeline.rs:405-408`) rend la poignée `Out` inatteignable dans ce cas.
- `mesure` : `fmt = 0..1000`, `st.view = Some((0, 100))`, `st.range = Some((500, 900))` ; presser sur le bord droit de la règle. Attendu : la poignée `Out` est saisie. Observé : la poignée `In`. Reproductible en test unitaire sur `timeline::show` avec un `RawInput` synthétique.
- `feedback` : les marqueurs sont dessinés en vert/rouge (`timeline.rs:382-401`) mais superposés, donc indistinguables.
- `friction cognitive` : (a) le zoom n'est accessible que par la touche `F`, sans indication dans l'UI ; (b) le bouton « Reset » (`timeline.rs:243-249`) efface **à la fois** la sélection in/out et le zoom, ce qui empêche de dézoomer sans perdre ses marqueurs ; (c) les bornes `Inc` (1..25, `timeline.rs:242`) ne sont pas expliquées.
- `sévérité` : 3
- `fréquence` : 3
- `confiance` : haute
- `correctif proposé` : ajouter un zoom molette et un défilement horizontal sur la règle ; tester la poignée la plus proche du pointeur plutôt que `In` d'abord ; séparer « Reset in/out » et « Reset zoom ».
- `test de non-régression` : test unitaire sur `timeline::show` avec `view = Some((0, 100))` et `range = Some((500, 900))`, asserant qu'un press sur le bord droit saisit `RangeHandle::Out`.

---

### UX-TL-6 — Le champ timecode valide et déplace le curseur à chaque frappe

- `parcours` : J-TL (bascule TC → clic dans le champ → frappe d'un timecode)
- `symptôme` : taper un timecode fait sauter l'image plusieurs fois pendant la saisie, et un timecode partiel qui se trouve être valide déplace déjà le curseur.
- `preuve` :
  ```rust
  // src/ui/timeline.rs:226
  if response.changed() {
      if let Some(frame) = parse(&st.tc_buffer, fmt.fps, st.display) {
          let frame = frame.clamp(fmt.start, fmt.end);
          if frame != *current {
              *current = frame;
              changed = true;
          }
      }
  }
  ```
  `parse` → `parse_smpte` (`src/model/time.rs:44-68`) exige exactement 4 champs
  séparés par `:`, donc `00:00:01:00` est valide dès la frappe complète ; mais
  `response.changed()` est vrai à chaque caractère.
- `travail bloquant` : un `parse` par frappe (alloue un `Vec<&str>`, `time.rs:50`), et une invalidation de rendu dès que le buffer est parsable.
- `coût par frame` : 1 allocation + 1 invalidation par frappe.
- `hypothèse` : `response.changed()` est traité comme une validation, alors que la validation devrait attendre `lost_focus` ou Enter — le code gère déjà `lost_focus` (`timeline.rs:222-225`) pour réécrire le buffer, mais pas pour décider de l'application.
- `mesure` : taper `00:00:01:00` (11 caractères) ; compter les invalidations. Attendu : 1 (au moment où le buffer devient parsable). `mesure : à instrumenter`.
- `feedback` : le champ se met à jour, mais `st.tc_buffer` n'est réécrit qu'à la perte de focus (`timeline.rs:224`) : pendant la frappe, le buffer peut diverger de `*current`.
- `friction cognitive` : la bascule « F » / « TC » (`timeline.rs:182-195`) n'a pas de raccourci clavier et n'est pas mentionnée ailleurs ; les deux modes ont des libellés de largeur différente (`desired_width(82.0)`), ce qui décale la barre d'outils.
- `sévérité` : 2
- `fréquence` : 3
- `confiance` : haute
- `correctif proposé` : n'appliquer le timecode que sur `lost_focus` ou Enter ; garder `response.changed()` uniquement pour effacer une éventuelle erreur.
- `test de non-régression` : test unitaire asserant qu'une séquence de frappes sans perte de focus ne modifie `current` qu'une fois, à la validation.

---

### UX-TL-7 — Le playhead et la plage sont silencieusement ramenés dans les bornes du projet

- `parcours` : J-TL (changement de format dans Project Settings → retour à la timeline)
- `symptôme` : après un changement de plage du projet, le curseur de lecture peut sauter sans que rien ne l'indique, et les marqueurs in/out sont déplacés silencieusement.
- `preuve` :
  ```rust
  // src/ui/timeline.rs:147
  if fmt.start > fmt.end {
      fmt.end = fmt.start;
      changed = true;
  }
  *current = (*current).clamp(fmt.start, fmt.end);
  st.range = clamp_range(st.range, fmt);
  st.view = clamp_range(st.view, fmt);
  let (in_frame, out_frame) = st.selection(fmt);
  ```
  ```rust
  // src/ui/timeline.rs:92
  fn clamp_range(range: Option<(i32, i32)>, fmt: &Format) -> Option<(i32, i32)> {
      range.map(|(a, b)| {
          let a = a.clamp(fmt.start, fmt.end);
          let b = b.clamp(fmt.start, fmt.end);
          (a.min(b), a.max(b))
      })
  }
  ```
- `travail bloquant` : 3 clamps par frame — négligeable. Le `changed = true` sur `fmt.end = fmt.start` invalide en revanche le rendu.
- `coût par frame` : O(1).
- `hypothèse` : les trois clamps sont des garde-fous silencieux ; `clamp_range` réordonne aussi `(a, b)`, ce qui est correct, mais rien ne signale à l'utilisateur que ses marqueurs ont bougé.
- `mesure` : `fmt = 0..100`, `st.range = Some((80, 100))` ; changer `fmt.end` à 50. Observé : `st.range` devient `Some((50, 50))` silencieusement. Reproductible en test unitaire.
- `feedback` : **absent** — aucun message, aucun flash. Le label de plage (`timeline.rs:252-256`) affiche `sel 50-50`, mais seulement si on le regarde.
- `friction cognitive` : l'utilisateur peut perdre ses marqueurs sans comprendre pourquoi ; `selection()` (`timeline.rs:34-36`) retombe sur la plage du projet quand `range` est `None`, ce qui rend l'état « sans marqueur » identique à « marqueurs = plage projet ».
- `sévérité` : 2
- `fréquence` : 2
- `confiance` : haute
- `correctif proposé` : émettre un message de statut quand un clamp modifie réellement `st.range` ou `*current` ; distinguer visuellement « pas de marqueur » de « marqueurs = plage projet ».
- `test de non-régression` : test unitaire asserant qu'un changement de `fmt.end` sous la plage courante produit un message de statut et conserve l'ordre `in <= out`.

---

## 3. Top 5 de la zone

Classement par coût par frame × fréquence, pondéré par la confiance.

| # | ID | Problème | Coût par frame | Sév. | Fréq. |
|---|---|---|---|---|---|
| 1 | **UX-PARAM-2** | `eval_node_values` évalue toutes les expressions du node (dont Python) à chaque frame | O(P) + E evals d'interpréteur | 4 | 5 |
| 2 | **UX-TL-2** | `key_frames` recalculé par frame, déduplication O(K²) + `graph.node()` linéaire | O(\|ids\|·N + P·K + K²) | 3 | 5 |
| 3 | **UX-PARAM-1** | `default_params()` reconstruit tout le jeu de params par frame, puis `find` + `clone` par param | O(P²) + O(P) clones de `Param` | 3 | 5 |
| 4 | **UX-PARAM-3** | L'éditeur d'expression clone le graphe entier par frame (`script.rs:1815`) | O(taille du projet) | 4 | 4 |
| 5 | **UX-PARAM-4** | Un node Custools relit + re-parse son fichier `.custools` par frame | I/O disque + parse JSON + O(P) clones | 4 | 5 |

**Note sur le cumul.** Les findings 1, 2, 3 et 5 sont **cumulatifs** : ils sont
tous payés à chaque frame tant que le node correspondant est sélectionné, et
`continuous_interaction` (`app.rs:5963`, `app.rs:6034`) garantit que ce « chaque
frame » inclut toutes les frames de drag. C'est la raison principale de
l'impression d'hésitation : le coût UI n'est pas proportionnel au geste, il est
constant et payé en continu.

**Ce qui est déjà bien fait** (à ne pas casser) :
- le rendu image est différé pendant tout geste continu (`rebuild_request`,
  `app.rs:1101-1117`, et son commentaire `app.rs:5954-5961`) ;
- le snapshot d'historique n'est pas cloné à chaque frame de drag
  (`app.rs:5928-5933`) ;
- `config_for` est mis en cache (`src/engine/ocio/mod.rs:550-564`) ;
- le catalogue de polices est scanné en arrière-plan (`src/engine/fonts.rs:298-303`) ;
- le feedback de progression du tracking existe (`app.rs:5293`) ;
- le flash de reset et les infobulles de navigation de clés sont présents.

---

## 4. Récapitulatif par sévérité

| Sévérité | Nombre | IDs |
|---|---|---|
| 5 | 0 | — |
| 4 | 4 | UX-PARAM-2, UX-PARAM-3, UX-PARAM-4, UX-PARAM-15 |
| 3 | 10 | UX-PARAM-1, UX-PARAM-6, UX-PARAM-12, UX-PARAM-13, UX-PARAM-16, UX-TL-1, UX-TL-2, UX-TL-3, UX-TL-4, UX-TL-5 |
| 2 | 9 | UX-PARAM-5, UX-PARAM-7, UX-PARAM-8, UX-PARAM-9, UX-PARAM-10, UX-PARAM-11, UX-PARAM-14, UX-TL-6, UX-TL-7 |
| 1 | 0 | — |

Total : 23 findings (16 `UX-PARAM`, 7 `UX-TL`).

Confiance : 22 haute, 1 moyenne (UX-PARAM-12).

Findings classés « à instrumenter » (mesure non déterminable depuis le code seul) :
UX-PARAM-1, UX-PARAM-2, UX-PARAM-3, UX-PARAM-4, UX-PARAM-5, UX-PARAM-6,
UX-PARAM-7, UX-PARAM-8, UX-PARAM-9, UX-PARAM-10, UX-PARAM-11, UX-PARAM-12,
UX-PARAM-13, UX-PARAM-14, UX-PARAM-15, UX-TL-1, UX-TL-2, UX-TL-3, UX-TL-4,
UX-TL-6. Les findings UX-TL-5 et UX-TL-7 ont des scénarios de reproduction
exacts (tests unitaires sur `timeline::show`).
