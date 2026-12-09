# Décisions — réécriture de k9s en Rust

Source de vérité du port. Une décision changée = un nouvel ADR qui remplace l'ancien.
Les numéros ne sont jamais réattribués.

## ADR-001: Objectif — apprendre et usage perso
Status: accepted (2026-12-08)
Context: une réécriture de ~40k LOC Go sans critère de réussite n'a pas de fin.
Decision: le but est d'apprendre Rust/ratatui/kube-rs et d'obtenir un outil utilisé au quotidien par Alexis.
Consequences: la parité complète avec k9s n'est pas un objectif. Une fonction n'est portée que si elle sert
l'usage quotidien ou l'apprentissage. Le binaire n'est pas packagé pour un public avant décision contraire.

## ADR-002: Approche C — cœur natif, longue traîne déléguée aux CLI
Status: accepted (2026-12-08)
Context: k9s délègue déjà exec, attach, edit, cp, node shell et apply au binaire `kubectl`
(`internal/view/exec.go:58-98`). `kubectl describe`, drain, helm et grype n'ont pas d'équivalent Rust.
Un port fidèle par FFI (approche A) est inadapté : le code est collé à client-go et tview, et
`rust-anything analyze` classe k9s comme `cli` avec 98 dépendances sur 104 en fit `unknown`.
Decision: cœur Rust natif (client k8s, watch, rendu, TUI). Délégation en sous-processus :
`kubectl` pour exec, attach, edit, cp, describe, apply ; `helm` pour les écritures helm.
Lecture helm native (décodage des secrets `sh.helm.release.v1.*`).
Cordon, restart et rollback de ReplicaSet en natif (simples patchs).
Consequences: pas de cgo, pas de FFI. rust-anything sert seulement d'oracle sur des fonctions pures.

## ADR-003: Référence figée à k9s v0.60.0
Status: accepted (2026-12-08)
Context: upstream fait ~293 commits et +6,9k lignes par an, surtout dans `render/` et `view/`.
Decision: la référence est le commit `04f008ac` (Rel v0.60.0). On ne suit pas les releases suivantes.
Consequences: les goldens sont générés depuis ce commit. Toute reprise d'une évolution upstream est un choix
ponctuel, avec un nouvel ADR.

## ADR-004: Compatibilité stricte des configurations
Status: accepted (2026-12-08)
Context: le binaire doit être utilisable dès le premier jour avec la config k9s existante.
Decision: mêmes chemins (logique `internal/config/files.go`, `K9S_CONFIG_DIR`, XDG tel qu'`adrg/xdg` le
calcule), mêmes fichiers (`config.yaml`, `aliases.yaml`, `hotkeys.yaml`, `plugins.yaml` + dossiers plugins,
`views.yaml`, `jumps.yaml`, `skins/*.yaml`, `clusters/<cluster>/<ctx>/config.yaml`), mêmes 10 schémas JSON
(`internal/config/json/schemas`), même fusion au save, mêmes variables `K9S_*`, mêmes flags CLI.
Consequences: les schémas Go sont réutilisés tels quels. Les fixtures cool/toast deviennent des tests.
Les bizarreries existantes sont conservées (ex. `pipes` absent des schémas, `plugin.json` en
`additionalProperties: false`), sauf ADR contraire.

## ADR-005: `kubectl` et `helm` obligatoires dans le PATH
Status: accepted (2026-12-08)
Context: découle d'ADR-002.
Decision: au démarrage, k9s-rs vérifie la présence de `kubectl` et `helm`. Absence de `kubectl` = erreur
fatale. Absence de `helm` = actions helm en écriture désactivées avec un message flash.
Consequences: les versions minimales sont à mesurer pendant la phase 0.

## ADR-006: Linux d'abord, macOS en phase 5
Status: accepted (2026-12-08)
Decision: dev et CI sur Linux jusqu'à la phase 4. macOS (chemins `adrg/xdg` sous `~/Library`, presse-papier)
en phase 5. Windows hors périmètre.
Consequences: le code des chemins isole la logique par OS dès le départ, sans l'implémenter pour macOS.

## ADR-007: Hors MVP — scan d'images, benchmark, pulse, node shell
Status: accepted (2026-12-08)
Decision: ces quatre fonctions sortent des phases 0 à 3 et reviennent au plus tôt en phase 4.
Scan d'images via le CLI `grype` le moment venu, pas via une bibliothèque.
Consequences: `internal/vul`, `internal/perf`, `internal/tchart` et `view/pulse.go` ne sont pas portés
avant la phase 4. Les clés de config associées (`imageScans`, `benchmarks.yaml`, `featureGates.nodeShell`)
sont lues et validées, mais ignorées.

## ADR-008: Un seul checkpoint — fin de phase 2
Status: superseded by ADR-013 (2026-12-08)
Decision: le travail va jusqu'au critère de sortie de la phase 2 (MVP utilisable au quotidien) sans arrêt
pour validation, sauf blocage. Un spike de phase 0 qui échoue compte comme blocage.
Consequences: `rust/HANDOFF.md` est mis à jour à chaque fin de session pour reprendre sans perte.

## ADR-009: Pile technique
Status: accepted (2026-12-08, après la phase 0) — crate YAML et JSONPath toujours ouverts ; précisé par ADR-014 à 016
Decision:
- Client k8s : `kube` + `k8s-openapi`. Objets non typés via `DynamicObject` et `Discovery`.
- Watch : `kube::runtime::reflector` + `watcher`, un store par (Gvr, namespace), démarrage paresseux.
- Rendu générique : requête brute `Client::request` avec `Accept: application/json;as=Table;v=v1;g=meta.k8s.io`.
- TUI : `ratatui` + `crossterm`. Async : `tokio`.
- Architecture Elm : un seul thread possède l'`AppState`, les tâches envoient des `Msg` sur un `mpsc`.
- jq : `jaq`. Tri naturel : `natord`. Flou : `nucleo`. Fichiers : `notify`. Schémas : `jsonschema`.
  Arbre : `tui-tree-widget`. CLI : `clap`.
- Ouverts : crate YAML (`serde_yaml` est archivé) et dialecte JSONPath de k8s.
Consequences: chaque crate retenue est confirmée ou remplacée par un nouvel ADR.

## ADR-010: Conformité prouvée par des goldens extraits du Go
Status: accepted (2026-12-08)
Context: « ça a l'air pareil » n'est pas un critère de parité.
Decision: un programme Go (`rust/oracle/`, compilé contre la référence ADR-003) produit des fichiers JSON
attendus : rendu des fixtures `internal/render/testdata`, parsing de commandes `internal/view/cmd`,
substitution d'env `internal/view/env.go`, regex de `render/cust_col.go`, validation des schémas.
Les tests Rust lisent ces goldens. Un écart est un bug du port, sauf ADR explicite.
Consequences: la phase 1 commence par l'oracle, avant le code Rust qu'il vérifie.

## ADR-011: Le modèle de rendu ne dépend pas du terminal
Status: accepted (2026-12-08)
Context: en Go, `ColorerFunc` renvoie un `tcell.Color` et `render/` produit des tags tview : le modèle
de données dépend de l'UI.
Decision: `k9s-render` produit des cellules typées (texte + style sémantique : ok, warn, error, added,
modified…). Seule la crate TUI traduit un style sémantique en couleur, via le skin.
Consequences: les goldens comparent le texte des cellules et le style sémantique, jamais des tags tview.

## ADR-012: Pas d'état global
Status: accepted (2026-12-08)
Context: le Go utilise des singletons (`model.Registry`, `dao.MetaAccess`, `client.MetricsDial`,
`vul.ImgScanner`), des registres indexés par adresse de `*GVR` internalisé, des DAO partagés modifiés à
chaque refresh et ~28 `ContextKey` comme injection de dépendances.
Decision: `Gvr` est un type valeur (`Hash`, `Eq`). Un `AppContext` explicite remplace singletons et
`ContextKey`. Chaque vue possède son DAO et son renderer. Les capacités d'une ressource (logs, scale,
restart…) sont déclarées dans un registre, sans chaîne de décorateurs ni assertion de type.
Consequences (phase 1) : dans k9s-config, l'environnement (`Env`), les chemins (`Locations`) et
`config::Runtime` sont passés explicitement ; le global `KnownGPUVendors` devient le champ
`K9s::known_gpu_vendors`. k9s-config reçoit `is_k8s_res` en closure pour ne pas dépendre de k9s-kube.
Le renderer de pods reçoit ces vendeurs en paramètre (`k9s_render::default_gpu_vendors()` par défaut).

## ADR-013: Un arrêt par phase
Status: accepted (2026-12-08) — remplace ADR-008
Context: ADR-008 (un seul arrêt en fin de phase 2) contredit ADR-001 : avec un seul checkpoint, Alexis
découvrirait d'un bloc des milliers de lignes écrites sans lui, donc n'apprendrait rien.
Decision: arrêt pour validation après les spikes de la phase 0, puis à la fin de chaque phase.
Un blocage arrête aussi le travail.
Consequences: `rust/HANDOFF.md` est mis à jour à chaque arrêt.
Amendé le 2026-12-08 : la phase 2 sort sans sa semaine d'usage (choix d'Alexis, risque accepté : ns/ctx,
logs, YAML/describe/suppression jamais essayés en vrai). L'usage continue pendant la phase 3 ; un retour
d'usage passe avant les tickets de phase 3 en cours.

## ADR-014: Règles du client kube (issues du spike S1)
Status: accepted (2026-12-08)
Context: sur un cluster GKE de dev (1.35, ~4 100 pods), une grosse réponse de liste bloque parfois sans
jamais finir, sans erreur. Reproduit aussi avec `kubectl --disable-compression` : c'est le chemin
réseau, pas kube-rs. Sans délai de lecture, le reflector ne se synchronise jamais.
La discovery complète prend 1,3 à 3,5 s à chaque démarrage. Un 401 isolé est apparu une fois en cours
de run (rotation du token GKE probable, non expliqué).
Decision:
- `kube` avec la feature `gzip` (client-go compresse aussi), toujours.
- `read_timeout` court (20 s) et watch fermé par le serveur (`watcher::Config::timeout(15)`), sinon un
  GVR calme dépasse le délai de lecture. Le backoff du watcher relance la liste.
- Les `managedFields` sont retirés à l'entrée du cache (`.modify()`) : −25 % de RSS sur les pods.
- Discovery mise en cache sur disque, comme k9s (`~/.kube/cache`, 5 min).
- Les erreurs de watch (401, timeouts) remontent à l'UI ; le 401 reste à surveiller en phase 2.
- Ajout phase 1 : feature `http-proxy`, pour honorer le `proxy-url` du kubeconfig comme client-go
  (socks5 non vérifié).
Consequences: mesures S1 (pods -A, 4 100 objets) : 1re synchro 1,8 à 2,6 s ; RSS 415 Mio contre 920 Mio
pour k9s v0.60 sur la même vue. 50 GVR (~55 000 objets) : 1,2 Gio, cas qui n'existe pas dans k9s.

## ADR-015: Entrée clavier par un thread pausable, protocole pour rendre la main
Status: accepted (2026-12-08)
Context: spike S4. Un thread qui lit le clavier pendant que l'enfant tourne lui vole des touches.
`terminal.clear()` de ratatui interroge la position du curseur (`ESC[6n`) et échoue si personne ne répond.
Ctrl-C envoie SIGINT à tout le groupe de premier plan, donc aussi à l'app.
Decision: un thread dédié lit le clavier (`poll` 50 ms + `read`) et l'envoie sur un canal. Pour rendre
la main : pause du thread avec accusé de réception, purge des touches en attente, `ratatui::restore()`,
handler SIGINT temporaire (jamais `SIG_IGN`, hérité par l'enfant), lancement de l'enfant,
`ratatui::init()`, effacement brut par crossterm, reprise du thread **dans tous les cas**.
Consequences: validé dans un pty (deux passages, touches tapées tout de suite reçues par l'enfant, app
vivante après SIGINT). Validé le 2026-12-08 avec un vrai `kubectl exec -it … -- sh` (Alexis, à la main).
Porté dans `k9s_tui::{Input, hand_over}`. Après `unregister`, signal-hook laisse son handler installé :
sans effet en mode brut, à garder en tête si on sort un jour du mode brut sans enfant.

## ADR-016: Widget de logs maison, rendu en O(lignes visibles)
Status: accepted (2026-12-08)
Context: spike S3. `Paragraph` de ratatui met en page tout le texte à chaque image.
Decision: ring buffer de lignes parsées une fois (`ansi-to-tui`), texte brut gardé pour la recherche ;
position ancrée sur une ligne logique (numéro absolu + rangée interne) ; rendu direct dans le `Buffer`,
seulement des rangées visibles ; surlignage des correspondances par plages d'octets du texte brut.
Consequences: 5 000 lignes, 200×50, retour à la ligne et recherche actifs : 0,18 à 0,24 ms par image ;
ingestion 650 000 lignes/s. Retour à la ligne par caractère, pas par mot. Vérifié en phase 2 : tview v0.8.5 a `wordWrap=false` par
défaut et k9s ne l'active pas pour les logs, donc k9s coupe aussi par caractère.

## ADR-017: YAML avec serde-saphyr
Status: accepted (2026-12-08)
Context: `serde_yaml` est archivé (0.9.34+deprecated) et `serde_yml` est marqué déprécié. k9s lit et écrit
ses configs avec `gopkg.in/yaml.v3` (YAML 1.2, schéma core). Candidats maintenus : `serde-saphyr` 3.0
(pur Rust, YAML 1.2), `serde_norway` 0.9 et `serde_yaml_ng` 0.10 (forks de serde_yaml sur libyaml).
Decision: `serde-saphyr` pour lire et écrire. Si une fonction manque (écriture, valeur dynamique,
message d'erreur exploitable), repli sur `serde_norway`, avec un nouvel ADR.
Consequences: les écarts yaml.v3 / serde-saphyr qui changent un résultat sont des bugs du port et
passent par les goldens.
Ajout phase 1 : `kube-client` 5.3 dépend lui-même de serde-saphyr 2.x pour son parse interne ; nos
crates restent sur 3.x. Les deux versions coexistent dans l'arbre, sans effet sur nos résultats
(goldens kube verts avec 3.x).

## ADR-018: Goldens : format et règles
Status: accepted (2026-12-08)
Context: ADR-010 fixe le principe ; la phase 1 fixe la forme.
Decision:
- L'oracle Go vit dans `rust/oracle/` (paquet `main` du module k9s, il peut importer `internal/`).
  Un fichier Go par domaine, enregistré par `register`. Entrées dans `rust/oracle/corpus/`.
- `go run ./rust/oracle -out rust/goldens [domaine...]` depuis la racine du repo écrit
  `rust/goldens/<domaine>/*.json`. Un golden ne se modifie jamais à la main : on change le corpus et on
  régénère.
- Les tests Rust (`crates/<crate>/tests/goldens.rs`) lisent ces fichiers et comparent des
  `serde_json::Value`.
- Les messages d'erreur ne sont pas comparés mot pour mot quand ils viennent d'une bibliothèque tierce
  (gojsonschema, validation k8s) : on compare la présence de l'erreur et, si possible, son chemin.
  Chaque exception est listée dans le test, avec sa raison.
- L'oracle et les tests ne touchent jamais la vraie config de l'utilisateur ni un cluster : dossiers
  temporaires, kubeconfigs de fixtures.

## ADR-019: Tri naturel porté à la main
Status: accepted (2026-12-08)
Context: k9s trie noms et GVR avec `fvbommel/sortorder` (`NaturalCompare`). Le crate `natord` ne donne
pas le même ordre (zéros de tête, octets non ASCII), et l'ordre des lignes est visible.
Decision: port octet pour octet de `NaturalCompare` v1.2.1 dans `k9s_kube::natural`, vérifié par une
matrice 41×41 dans le golden `kube-gvr`.
Consequences: une fonction de 60 lignes à maintenir, pas de dépendance ; tout tri « naturel » du port
passe par elle.

## ADR-020: Cache disque de la discovery propre à k9s-rs
Status: accepted (2026-12-08)
Context: ADR-014 demande un cache de discovery. Le format de client-go (un fichier par group/version
sous `~/.kube/cache/discovery/<hôte>`) n'est pas exposé par kube-rs, et l'écrire nous-mêmes risquerait
de corrompre le cache de kubectl.
Decision: un seul fichier JSON versionné,
`<KUBECACHEDIR ou ~/.kube/cache>/k9s-rs/discovery/<hôte>/servergroups-and-resources.json`, durée de
vie 5 min (`cacheExpiry` de k9s). Rien n'est écrit si un groupe a échoué.
Consequences: pas de partage de cache avec kubectl/k9s ; le premier démarrage de k9s-rs paie la
discovery complète. Discovery agrégée (`/apis` en un appel) non portée, à rouvrir si le démarrage
reste lent.

## ADR-021: Couche YAML maison compatible yaml.v3, sur les événements de granit-parser
Status: accepted (2026-12-08, validé par Alexis à l'arrêt de phase 1)
Context: k9s lit ses configs avec `yaml.Unmarshal` dans des structures Go déjà remplies de valeurs par
défaut. Règles de yaml.v3 que serde ne reproduit pas : décodage dans une valeur existante (les clés
absentes gardent leur valeur, y compris en profondeur), erreurs de type non fatales (le reste est
décodé), `null` qui laisse un scalaire intact, texte brut d'un scalaire copié dans un champ `string`.
L'écriture doit sortir comme yaml.v3 (indentation 2, ordre des clés, style des scalaires).
Decision: complète ADR-017 sans le remplacer. Le texte est lu par `granit-parser` (réexporté par
serde-saphyr 3), un arbre `Node` est construit, puis décodé et réémis avec les règles de yaml.v3
(`k9s_config::yaml` : `GoDecode`, `GoEncode`, `emit`). serde-saphyr reste la voie normale hors config
k9s (kubeconfig dans k9s-kube).
Consequences: ~1 800 lignes à maintenir, couvertes par les goldens `config-*` (load : 367 cas, skins :
116). Écarts connus : les clés de fusion `<<` sont lues comme des clés ordinaires ; les horodatages
dans les valeurs `any` restent des chaînes. Alternative rejetée : serde + `#[serde(default)]`, qui
perd le décodage partiel et les règles du `null`.

## ADR-022: k9s-watch : un store par (Gvr, ns), CanI dans la tâche, snapshot non trié
Status: accepted (2026-12-08)
Context: port de `internal/watch` sur les reflectors de kube-rs. L'UI relit le cache toutes les 2 s
depuis un thread qui n'est pas async.
Decision:
- `k9s_watch::Registry` : poignée clonable, utilisable hors runtime ; verrous jamais tenus pendant un
  `await`, ordre `forwarders` puis `stores`.
- Un store par (Gvr, ns) démarré à la première lecture ; `all` et `-` partagent le même ; un ns précis a
  son store même si `all` tourne (comme Go). `terminate` arrête tout au changement de contexte.
- `list()` rend la main tout de suite : un `Snapshot` (objets non triés, le tri est au rendu) et un
  `Status` (synchro, dernière erreur de watch, version). Le `CanI` de liste se fait dans la tâche du
  store : un refus apparaît dans `Status.error` au tick suivant, au lieu d'une erreur directe en Go.
- Les objets d'une liste n'ont ni `kind` ni `apiVersion` (client-go les remplit, kube-rs non) ; ceux des
  événements watch les ont. Qui en a besoin (vue YAML) les remplit depuis le `Gvr` et la discovery.
Consequences: écarts avec Go : `validate_port_forwards` ne tue rien sur un cache de pods froid ; l'attente
de 500 ms porte sur ce store seul ; `get("nom")` sans ns trouve l'objet cluster. Non vérifié contre un
vrai cluster (phase 2, ticket navigateur).

## ADR-023: TUI à la Elm : les vues renvoient des effets, les actions sont des identifiants
Status: accepted (2026-12-08)
Context: en Go, chaque vue modifie l'app directement (`app.inject`, `app.Flash()`…) et les raccourcis
portent des closures. Avec un seul propriétaire de l'état (architecture Elm), une vue ne peut pas
toucher l'app.
Decision: `k9s_tui::View` a un `render(&self, …)` pur et un `handle_key` qui renvoie des `Effect`
(`Push`, `Pop`, `Flash`, `Status`, `Cmd`) ; `update` les applique. Un raccourci est une entrée de
`KeyActions<A>` : touche → description + identifiant `A` (options visible, shared, dangerous), pas de
closure. L'état de défilement d'une vue se garde dans une `Cell` pour que `render` reste `&self`.
`Runtime::run` traite seul Quit et la main rendue au terminal (ADR-015) ; les commandes `:` et la
sauvegarde partent à l'appelant.
Consequences: les vues se testent sans terminal ni app. Écarts avec Go : pas de délai de 100/800 ms sur la
saisie ; un filtre entre dans l'historique dès qu'il n'est pas vide ; un menu qui déborde ignore le
surplus au lieu de paniquer. Bizarreries gardées : historique plein qui refuse les entrées, Haut donne
la suggestion suivante. Couleurs de ligne : `frame.status.*` du skin.

## ADR-024: Goldens qui dépendent de l'heure : dates `$NOW±durée`
Status: accepted (2026-12-08)
Context: les renderers de k9s calculent l'âge avec `time.Now` (`ToAge`), sans point d'injection en Go.
Un golden qui contient « 3h25m » dépend de l'heure de génération.
Decision: le corpus écrit les dates `$NOW-3h25m`. L'oracle attend le début d'une seconde, résout les dates
et rend tout de suite ; le test Rust les résout avec une heure fixe. En Rust, `now: jiff::Timestamp` est un
paramètre de chaque rendu (pas de lecture d'horloge dans `k9s-render`).
Consequences: règle à suivre pour tout golden lié à l'horloge (logs, events, jobs…). L'âge des lignes d'une
Table côté serveur reste la chaîne du serveur, comme en Go ; la date de création ne sert qu'au tri.

## ADR-025: Le binaire n'écrit pas la config k9s tant que la phase 2 n'est pas validée
Status: superseded by 031 (2026-12-08)
Context: compat stricte (ADR-004) : k9s-rs lit et écrit les mêmes fichiers que k9s (`config.yaml`, état
par contexte sous `clusters/`). Alexis garde k9s v0.60 en parallèle ; un bug d'écriture de k9s-rs
abîmerait la config de son vrai k9s.
Decision: pendant la phase 2, le binaire lit la config réelle mais n'écrit rien dedans, sauf si
`K9S_RS_WRITE_CONFIG=1`. Le reste (logs, cache de discovery sous `~/.kube/cache/k9s-rs`) s'écrit
normalement. Le binaire affiche une fois en flash que la sauvegarde est coupée.
Consequences: le ns actif et la dernière vue ne sont pas retenus d'une session à l'autre tant que la
variable n'est pas posée. À rouvrir à l'arrêt de phase 2.

## ADR-026: Binaire `k9s-rs`, erreurs de commande en flash
Status: accepted (2026-12-08) ; partie « erreurs en flash » remplacée par ADR-037
Context: Alexis garde k9s v0.60 dans son PATH pendant tout le port. En Go, une commande `:` inconnue
ouvre une boîte de dialogue ; les dialogues ne sont pas encore portés.
Decision: le binaire s'appelle `k9s-rs` (crate `k9s`). Une erreur de commande s'affiche en flash
d'erreur (`` `x` command not found ``), pas en dialogue.
Consequences: les deux outils cohabitent. Le flash disparaît seul, la boîte de Go demandait une touche ;
à revoir quand les dialogues arriveront (phase 3).

## ADR-027: Logs : couture `LogSource`, boîte bornée, réveil par tick
Status: accepted (2026-12-08)
Context: port de `view/log.go` et `dao/pod.go` (TailLogs) sur le widget d'ADR-016. Un pod bavard produit des
milliers de lignes par seconde ; un `Msg` par ligne noierait la boucle Elm (ADR-023).
Decision: le contrôleur construit une `LogRequest` (`Cmd::Logs`) ; `KubeLogSource` lance une tâche tokio par
conteneur sur `ApiClient::dial_logs` (20 essais avec backoff, arrêt si le pod est supprimé ou terminé ; pour
un deployment, les pods de son sélecteur). Les lignes vont dans une `Inbox` bornée (`logger.buffer`), et
les tâches réveillent la boucle par `Msg::Tick`, au plus toutes les 50 ms. Les flux s'arrêtent quand la vue
est lâchée. Ctrl-S écrit dans `screen-dumps/<cluster>/<ctx>/` : écriture demandée, hors config (ADR-025).
Consequences: écarts avec Go : `/` filtre à chaque frappe sur tout le buffer, le flou garde l'ordre
chronologique ; `s` sur Off fige la vue mais les lignes continuent d'arriver ; une vue empilée dessus
n'arrête pas les flux ; pas de `CanI` sur `pods/log` ; `c` (copie) non porté ; le modèle garde
`logger.buffer` lignes (Go : `tail`).

## ADR-028: Changement de contexte : état par contexte en mémoire, cluster injoignable géré
Status: accepted (2026-12-08)
Context: port de `view/app.go` (switchContext), `view/command.go` (`:ctx`, `@ctx`), `view/context.go` et
`view/ns.go`. ADR-025 interdit d'écrire la config ; Go garde l'état de chaque contexte dans ses fichiers.
Decision:
- Sans `K9S_RS_WRITE_CONFIG`, `Config::save` garde la config du contexte en mémoire et l'activation d'un
  contexte la reprend : un contexte quitté puis repris retrouve son ns, sa vue et ses favoris.
- Enchaînement : arrêt de la vue et de tous les watchs (`Registry::terminate`), `ApiClient::switch_context`,
  réactivation de la config du contexte, rechargement des alias, de la discovery, du skin, de l'en-tête et
  de la complétion, puis la vue active. Le kubeconfig n'est jamais modifié (amendé par ADR-035 : renommer et
  supprimer un contexte passent par `kubectl config`).
- Contexte injoignable : `switch_context` échoue alors que le client a déjà changé. On continue et on ouvre
  la vue des contextes avec l'erreur (Go reste dans un état incohérent).
- Au démarrage, sans connexion ou si la vue de départ échoue, la vue des contextes s'ouvre (comme Go).
Consequences: écarts avec Go : pas de `CanI` sur les touches de favoris (un refus remonte par l'erreur du
watch) ; vue des contextes figée, renommer et supprimer non portés ; vue des namespaces décorée sur la
Table côté serveur.

## ADR-029: Vue YAML en yaml.v2, describe par kubectl, dialogues modaux
Status: accepted (2026-12-08)
Context: ticket 15. k9s affiche le YAML avec `sigs.k8s.io/yaml` (yaml.v2 : clés triées, repli à 80
colonnes, YAML 1.1), pas yaml.v3 comme ses configs. `kubectl describe` est une bibliothèque en Go
(ADR-002 : on la délègue). Les dialogues n'existaient pas encore.
Decision:
- Émetteur yaml.v2 porté dans `k9s_config::yaml::v2`, à côté de la couche yaml.v3 (ADR-021) ; golden `yaml`.
  L'objet est relu sur le serveur (`k9s_kube::get_object`), `kind`/`apiVersion` remplis (ADR-022).
- Describe : `kubectl describe` avec les arguments tirés de la session (contexte, ns, kubeconfig, `--as`…).
  `--token` n'est jamais passé (il se lirait dans la liste des processus) : un jeton donné en flag à
  `k9s-rs` n'atteint pas kubectl.
- Dialogues : une boîte modale dans `AppState` (`Effect::Dialog`), dessinée par-dessus la vue. Suppression :
  Ctrl-D ouvre `<Delete>` (propagation, force, focus sur Cancel) ; Ctrl-K sur un pod supprime sans
  confirmation avec un délai de grâce de 1, comme Go (`NowGrace`). `--readonly` retire ces actions.
Consequences: écarts avec Go : `--as-group` répété par groupe ; recherche à chaque frappe ; pas de
marques donc pas de suppression multiple ; copie, edit, décodage des secrets non portés (phase 3).


## ADR-030: Entrée dérivée des `SetEnterFn` du Go, objet lu sans bloquer
Status: accepted (2026-12-08)
Context: ticket 17, retour d'Alexis : Entrée sur un pod ouvrait le describe, k9s ouvre les conteneurs.
Les tickets 12 et 15 avaient porté le describe par défaut de `view/browser.go` sans relever les vues
qui le remplacent. Plusieurs de ces vues (workloads, services) lisent l'objet entier pour son
sélecteur (`Factory.Get`), alors que le navigateur n'a qu'une Table aux métadonnées partielles.
Decision:
- Le comportement d'Entrée vient de la table des `SetEnterFn` de v0.60 (`views/browser/enter.rs`) :
  pod → conteneurs, conteneur → logs, dp/sts/ds/rs/job/svc → pods du sélecteur, node → pods du nœud
  (`spec.nodeName`, tous namespaces), cronjob → ses jobs (propriétaire par nom, comme `dao.Job.List`),
  crd → ses ressources, le reste → describe. Toute action clavier portée part désormais de cette table.
- `DataSource::get` rend `Got::{Ready, Pending, Failed}` : l'objet est demandé dans une tâche
  (`Registry::get_wait`) et Entrée reprend au tick suivant tant qu'il n'est pas arrivé. Pas d'appel
  bloquant dans `update` (ADR-023).
- Comme `showPods` du Go, ces Entrées changent le namespace actif (en mémoire, ADR-025).
- `Spec.fields` : sélecteur de champs, filtré dans le cache pour les pods, envoyé au serveur pour une Table.
Consequences: non portés : sauts personnalisés (`CustomJumps`), vue des règles RBAC (rôles et liaisons
restent en describe), shell/attach/port-forward depuis les conteneurs (phase 3). Colonne PF des
conteneurs toujours `●`.

## ADR-031: En phase 3, k9s-rs écrit l'état par contexte, jamais `config.yaml`
Status: accepted (2026-12-08) — remplace ADR-025
Context: arrêt de phase 2 (ADR-025 à rouvrir). L'écriture n'a jamais été essayée en vrai (ADR-013 amendé),
et Alexis garde k9s v0.60 sur les mêmes fichiers.
Decision: le binaire écrit l'état par contexte comme Go (`clusters/<cluster>/<ctx>/config.yaml` : ns actif,
favoris, dernière vue), d'un bloc (fichier temporaire puis `rename`), avec une copie `<fichier>.bak` à la
première écriture de chaque fichier dans la session. `config.yaml` global (et les autres fichiers de
config) reste en lecture seule, sauf avec `K9S_RS_WRITE_CONFIG=1`. Le flash « sauvegarde coupée » disparaît.
Consequences: un bug d'écriture touche au pire l'état d'un contexte, réparable par le `.bak`. Les réglages
modifiés depuis l'UI qui vont dans `config.yaml` en Go ne sont pas retenus. À rouvrir à l'arrêt de phase 3.
Précisé le 2026-12-08 (ticket 18) : comme Go, l'état est écrit à l'activation d'un contexte (fichier absent),
au changement de contexte, sur Ctrl-P et à la sortie ; jamais au changement de ns ou de vue (mémoire seule).
Le `.bak` est refait à chaque session (il garde l'état d'avant la session). Un fichier neuf est créé en `0600`.
Le flash « sauvegarde coupée » est supprimé : Go n'écrit `config.yaml` que s'il manque.

## ADR-032: Moteur JSONPath porté de client-go
Status: accepted (2026-12-08) — ferme le point JSONPath de l'ADR-009
Context: `views.yaml` décrit des colonnes en JSONPath au dialecte de k8s (templates `{range}…{end}`, mode
relaxed de kubectl). Les crates Rust suivent la RFC 9535, un autre langage.
Decision: port à la main de `k8s.io/client-go/util/jsonpath` (parser et évaluateur), vérifié par un domaine
de l'oracle sur les expressions de `views.yaml` et de la doc de kubectl.
Consequences: code à maintenir soi-même ; comportement identique à k9s, erreurs comprises.
Précisé le 2026-12-08 (ticket 38) : crate `k9s-jsonpath` ; dépend de `regex` pour les classes Unicode de Go
(`IsLetter`, `IsDigit`, `IsPrint`) dans les messages d'erreur. Écarts : une panique Go devient une `Error`
au même texte (`is_panic`) ; parcours des maps dans l'ordre de `serde_json` (aléatoire en Go, goldens triés) ;
le template n'est pas tronqué après un `range` ; `\xNN` > 0x7F donne U+FFFD ; `-0` reste `-0`.

## ADR-033: Port-forward natif par kube-rs, après un spike
Status: accepted (2026-12-08)
Context: phase 3. k9s ouvre ses tunnels lui-même (client-go) et suit leur état (colonne PF, vue `:pf`).
Le comportement de kube-rs face aux vieux API servers est une question ouverte de la MAP.
Decision: tunnel WebSocket de kube-rs dans le processus, comme le Go. Un spike sur le cluster d'Alexis
(ticket 40) passe avant la vue et les touches (ticket 41).
Consequences: si le spike échoue, on rouvre l'ADR (repli : `kubectl port-forward` en sous-processus).

## ADR-034: Drain et rollback délégués à kubectl, les patchs simples en natif
Status: accepted (2026-12-08) — précise ADR-002
Context: phase 3. Le Go draine avec la bibliothèque de kubectl et fait le rollback d'un replicaset par patch.
L'éviction (PDB, DaemonSets, emptyDir, délai) est une logique riche et risquée à réécrire.
Decision: `kubectl drain` et `kubectl rollout undo`, avec les options du dialogue de k9s traduites en flags.
Scale, restart, set image, cordon/uncordon, trigger/suspend de cronjob restent des patchs natifs (simples,
testés sur serveur simulé).
Consequences: messages d'erreur de kubectl et non de k9s pour ces deux actions.

## ADR-035: Renommer et supprimer un contexte par `kubectl config`
Status: accepted (2026-12-08) — amende ADR-028
Context: la vue `:ctx` du Go renomme et supprime un contexte en écrivant le kubeconfig. L'ADR-028 interdit
à k9s-rs de l'écrire.
Decision: `kubectl config rename-context` / `delete-context`, après le dialogue de k9s. k9s-rs n'écrit
jamais le kubeconfig lui-même.
Consequences: le kubeconfig suit les règles d'écriture de kubectl (premier fichier de `KUBECONFIG`).

## ADR-036: Les 30 renderers natifs portés, presse-papier par CLI
Status: accepted (2026-12-08)
Context: phase 3. Le Go rend nativement 30 types (`model/registry.go`) ; le port ne rend que po, dp et co,
le reste par la Table du serveur (autres colonnes et couleurs, pas de Ctrl-Z).
Decision: les 30 renderers sont portés, un golden de l'oracle chacun, en trois tickets (core, apps/batch,
rbac) ; leurs objets entiers vivent dans le cache de k9s-watch. Le presse-papier appelle `wl-copy`,
`xclip` ou `xsel` comme `atotto/clipboard` (pas de crate ; OSC52 reste en phase 4). jq : `jaq` (ADR-009).
Consequences: plus de RAM pour ces types (objets entiers en cache, ADR-014 à surveiller).
Précisé le 2026-12-08 (ticket 31) : ev reste sur la Table du serveur, comme `render.Event` en Go ; son
Ctrl-Z et son tri `LAST SEEN` sont vérifiés par le golden `render-model`.

## ADR-037: Erreur de commande en dialogue, comme Go
Status: accepted (2026-12-08) — remplace la partie « erreurs » de l'ADR-026
Context: ticket 25, les dialogues existent (erreur, confirmation, choix). L'ADR-026 mettait une erreur de
commande en flash faute de dialogue.
Decision: une erreur de `gotoResource` ouvre la boîte `<error>` de Go ; les commandes spéciales gardent leur
flash, comme en Go.
Consequences: le binaire reste `k9s-rs` (ADR-026).

## ADR-038: Coutures par méthodes par défaut, sans toucher au démarrage
Status: accepted (2026-12-08)
Context: vague 1 de la phase 3, plusieurs agents en parallèle ; les nouvelles capacités (kubectl edit,
presse-papier, sauts) devaient s'injecter sans modifier `boot.rs` ni les faux des tests existants.
Decision: une capacité nouvelle passe par une méthode par défaut d'un trait existant : `Session`
(`kubectl_target`, `env`, `copy`, `custom_jumps`), `View` (`selected_items`, `delete_marks`), ou par
`AppState::post` (commandes postées, vidées par la boucle après `on_cmd`). Les processus externes passent par
`ChildCommand` (`env`, `clear`, `failure`), remplaçable en test.
Consequences: les faux existants compilent sans changement ; une méthode par défaut oubliée dans la vraie
`Session` se voit seulement à l'usage, d'où les tests du binaire sur la vraie session.

## ADR-039: Visionneuse de logs externe dans un panneau terminal (écart voulu)
Status: accepted (2026-12-09)
Context: Alexis veut lire les logs avec l'outil de son choix (stern, lnav…) sans quitter l'interface. Le Go
le permet déjà par un plugin `override: true` sur `l` (`plugins/log-stern.yaml`, `log-lnav.yaml`), mais en
plein écran : k9s disparaît le temps de l'outil. Stern écrit des lignes, lnav est une interface interactive :
un seul mécanisme doit couvrir les deux. Le schéma de `config.yaml` refuse toute clé inconnue
(`additionalProperties: false`) : une clé ajoutée là ferait signaler une erreur au k9s Go à chaque démarrage.
Decision:
- L'outil tourne dans un pseudo-terminal affiché comme une vue de la pile, à la place du tableau : en-tête,
  fil d'Ariane et menu restent, le cadre suit le thème. Toutes les touches vont à l'outil, y compris `:`,
  `/`, `?`, Échap et Ctrl-C ; la vue se ferme quand l'outil se termine, avec un flash si son code de sortie
  n'est pas 0.
- Config dans un fichier propre à k9s-rs, `k9s-rs.yaml` du dossier de config de k9s, que le Go ignore. Section
  `logViewer` : une entrée `command` + `args` par portée (`pods`, `containers`, `deployments`,
  `statefulsets`, `daemonsets`, `jobs`, `services`, `all` en repli). Les arguments acceptent les variables
  des plugins (`defaultEnv`, `k8sEnv` : `$NAMESPACE`, `$NAME`, `$CONTEXT`, `$CLUSTER`, `$USER`, `$GROUPS`,
  `$KUBECONFIG`, `$COL-<colonne>`, `$POD` sur les conteneurs). Clé inconnue : flash d'erreur, pas de
  visionneuse externe.
- Touches : si une portée a une visionneuse, `l` l'ouvre et Shift-L ouvre la vue native ; `p` (logs
  précédents) reste natif. Sans config, rien ne change par rapport au Go. Outil introuvable dans le `PATH` :
  flash d'erreur et vue native.
Consequences: deux dépendances, un pseudo-terminal et un émulateur vt100 (avec leur widget ratatui). Les
couleurs dans le panneau sont celles de l'outil, pas du thème. Pas de défilement arrière propre au panneau :
il vient de l'outil (lnav, ou `stern … | less -R`). Le même `plugins.yaml` reste valable pour les deux binaires.
Précision (2026-12-09, ticket 51) : crates `portable-pty` 0.9 (pty) et `tui-term` 0.3.4 (widget ratatui, sur
`ratatui-core` 0.1 et `ratatui-widgets` 0.3, les versions du workspace) avec son `vt100` 0.16 réexporté ; une
seule version de ratatui dans l'arbre. Le panneau est `k9s_tui::views::TermView` ; la couture d'entrée est
`View::captures_input` (ADR-038), respectée par `update` avant les raccourcis de l'application ; le réveil de la
boucle passe par `LogSource::waker` (le `Waker` de `logs.rs`, 50 ms). Le pty part en 24×80 et prend la taille de
la zone au premier rendu : le rendu le redimensionne (effet idempotent, comme l'état de défilement en `Cell`).
`k9s-rs.yaml` est relu à chaque vue, comme `jumps.yaml` ; ses commandes sont cherchées dans le `PATH` de la
session à ce moment-là (`look_path`), et une commande introuvable donne au `l` un flash puis la vue native.
Variables : `defaultEnv` + `Container.k9sEnv` du Go (`$NAME` = conteneur, `$POD` = pod) ; une variable
inconnue reste telle quelle. Un argument nombre ou booléen est pris pour son texte. Fin de l'outil = fin du
processus lancé (pas la fin de sa sortie) ; tué par SIGINT (Ctrl-C, la sortie normale de stern), ce n'est pas
un échec : pas de flash. Le quitter autrement envoie SIGHUP au processus puis ferme le
maître du pty (SIGHUP au groupe de premier plan de sa session). Le flash d'une config invalide part au
démarrage et peut être recouvert par le premier flash du navigateur (`Viewing …`) ; l'erreur est aussi dans le
fichier de logs.

## ADR-040: « RS » dans le logo (écart voulu)
Status: accepted (2026-12-09)
Context: Alexis veut distinguer k9s-rs du k9s Go d'un coup d'œil, sans perdre de ligne au tableau : l'en-tête
fait 7 lignes (6 de logo + 1 d'état) et « rs » dessous l'aurait rallongé de 1 à 5 lignes.
Decision: « RS » en majuscules dans le blanc de la dernière ligne de `LogoSmall`, sous le « 9s »
(`         \/    RS     \/ `). Même hauteur, même largeur, couleur du logo. Le `logo` de la config k9s garde
la priorité, comme en Go. Vaut aussi pour `k9s-rs version`.
Consequences: aucune sur la mise en page ; le splash (ticket 35) reprendra le logo tel quel.
