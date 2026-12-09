# Glossaire — termes de k9s et leur nom en Rust

| Terme k9s | Sens | Nom Rust |
|---|---|---|
| GVR | Group/Version/Resource d'une ressource k8s ; k9s y ajoute des pseudo-ressources (`ctx`, `helm`, `pf`…) | `k9s_kube::Gvr` (type valeur) |
| Alias | Nom court qui résout vers un GVR ou une commande, récursivement | `k9s_config::alias::Aliases` |
| Factory | Ensemble des informers d'un contexte, un par (GVR, ns) | `k9s_watch::Registry` |
| Informer | Cache local d'une ressource, alimenté par watch | `kube::runtime::reflector::Store` |
| DAO | Accès aux données d'une ressource (list, get, delete, logs…) | `k9s_kube::Resource` + capacités |
| Capacité | Ce qu'une ressource sait faire : logs, scale, restart, drain… | `k9s_kube::Capability` |
| Extender | Décorateur Go qui ajoute des actions à une vue | remplacé par les capacités (ADR-012) |
| Renderer | Transforme un objet en ligne de tableau | `k9s_render::Renderer` |
| Row / Header | Ligne et en-têtes d'un tableau rendu | `k9s_render::{Row, Header}` |
| Row style | Couleur sémantique d'une ligne (`model1` colorer), traduite par le skin | `k9s_render::RowStyle` |
| Generic renderer | Rendu d'une Table côté serveur (CRD, events…) | `k9s_render::TableRenderer` |
| PodWithMetrics | Un pod et ses métriques optionnelles, entrée du renderer de pods | `k9s_render::PodWithMetrics` |
| TableData | Lignes d'une vue : mises à jour, filtres `/ ! -f -l`, tri | `k9s_render::TableData` |
| Delta | Valeurs précédentes des cellules changées d'une ligne | `k9s_render::Delta` |
| Table côté serveur | Rendu `meta.k8s.io/v1 Table` fourni par l'API server | `k9s_kube::server_table` |
| Browser | Vue tableau générique d'une ressource | `k9s_tui::views::Browser` |
| Stack | Pile de vues ; push arrête la vue du dessous | `k9s_tui::Stack` |
| Crumbs | Fil d'Ariane de la pile, en bas | `k9s_tui::widgets::Crumbs` |
| Flash | Message temporaire (info, warn, erreur) | `k9s_tui::FlashState` (modèle), `k9s_tui::widgets::Flash` (widget) |
| Menu / Hints | Raccourcis affichés en haut | `k9s_tui::widgets::Menu` |
| Interpreter | Une ligne de la barre `:` découpée : commande, ns, filtre `/`, fuzzy `-f`, labels, contexte `@` | `k9s_cmd::Interpreter` |
| Label selector | Sélecteur `a=b,c in (d)` d'apimachinery, côté commande et filtrage des caches | `k9s_cmd::labels::Selector` |
| Env (plugins) | Variables `$NAMESPACE`, `$COL-NAME`… substituées dans les args d'un plugin | `k9s_cmd::Env` |
| Prompt / CmdBuff | Barre `:` ou `/`, avec complétion | `k9s_tui::CmdBuff` (FishBuff fusionné), `k9s_tui::widgets::Prompt` |
| Hotkey | Raccourci clavier vers une commande (`hotkeys.yaml`) | `k9s_config::hotkey::Hotkey` |
| Plugin | Commande externe liée à un raccourci et à des scopes (`plugins.yaml`) | `k9s_config::plugin::Plugin` |
| Skin | Thème de couleurs (`skins/<nom>.yaml`) | `k9s_config::styles::Styles` |
| View settings | Colonnes custom et tri par GVR (`views.yaml`) | `k9s_config::views::ViewSetting` |
| Jump | Navigation d'une ressource vers une autre (`jumps.yaml`) | `k9s_config::jumps::{JumpRule, CustomJumps}` |
| Context config | État par contexte : ns actif, favoris, dernière vue | `k9s_config::context::ContextConfig` |
| Favorites | Jusqu'à 9 namespaces sur les touches 0-9 | `ContextConfig::favorites` |
| Xray | Vue arborescente des dépendances d'une ressource | `k9s_tui::views::Xray` |
| Screen dump | Export CSV/YAML/log dans le dossier de dumps | `k9s_tui::dump` |
| ApiClient | Le client d'un contexte, son cycle de vie et ses caches (CanI, namespaces, métriques) | `k9s_kube::ApiClient` |
| Dialer | Point d'injection qui fabrique le `kube::Client` (réel ou simulé en test) | `k9s_kube::Dialer` |
| rest.Config | Config de connexion résolue depuis le kubeconfig et les flags | `k9s_kube::RestConfig` |
| Discovery cache | Cache disque des groupes et ressources du serveur (ADR-020) | `k9s_kube::DiscoveryCache` |
| Snapshot | Les objets d'un (Gvr, ns) lus dans le cache à un tick, avec l'état du watch | `k9s_watch::Snapshot` |
| Forwarders | Les port-forwards actifs (démarrage en phase 3) | `k9s_watch::Forwarders` |
| App (Elm) | État unique, messages, effets de bord demandés | `k9s_tui::{AppState, Msg, Cmd, update, view}` |
| Component | Une vue de la pile ; rend et réagit aux touches par effets | `k9s_tui::{View, Effect}` |
| KeyActions | Raccourcis d'une vue : touche → description + identifiant | `k9s_tui::{KeyActions, Key}` |
| Skin → couleurs | Traduction des couleurs du skin et des styles de ligne | `k9s_tui::{Theme, RowStyle}` |
| Suspend / Resume | Rendre le terminal à `kubectl` puis le reprendre (ADR-015) | `k9s_tui::{Input, hand_over}` |
| Browser | Vue tableau générique : typée (pods, deploy) ou Table serveur | `k9s_tui::views::Browser` |
| DataSource | Ce qui fournit les lignes au navigateur (registre + Table serveur, ou faux en test) | `k9s_tui::views::source` |
| Got | Réponse de `DataSource::get` : objet prêt, en attente (Entrée reprise au tick) ou échec | `k9s_tui::views::source` |
| Backups | Copie `<fichier>.bak` faite à la première écriture d'un fichier d'état dans la session ; sans copie, pas d'écriture (ADR-031) | `k9s_config::context` |
| NativeRenderer | Les renderers natifs (dp, svc, ns, sec, cm, sa, pv, pvc, ep, eps…), choisis par GVR (`for_gvr`) ; leurs objets viennent du cache k9s-watch (ADR-036) | `k9s_render::native` |
| RowStyle::Named | Couleur codée en dur dans un renderer Go (ex. vert des PV `Available`), hors des couleurs du skin | `k9s_render` |
| JsonPath | Moteur JSONPath de client-go porté (templates `{range}`, filtres, `allowMissingKeys`, mode relaxed) (ADR-032) | `k9s_jsonpath` |
| Item | Valeur trouvée par `JsonPath` ; `Display` = `%v` de Go, `to_json` = `json.Marshal` | `k9s_jsonpath` |
| ErrorDialog / ConfirmDialog / SelectionDialog | Dialogues de `ui/dialog` : erreur, confirmation, liste de choix (ADR-037) | `k9s_tui::views::dialog` |
| Marques | Lignes sélectionnées (Espace, Ctrl-Espace, Ctrl-\\) sur lesquelles agissent suppression, kill et copie | `k9s_tui::views::table` |
| ChildCommand | Processus externe (kubectl edit, presse-papier) avec son env, effacement d'écran et message d'échec ; remplaçable en test (ADR-038) | `k9s::exec` |
| AppState::post | Commandes postées par une vue, vidées par la boucle après `on_cmd` (ADR-038) | `k9s_tui::app` |
| Saut personnalisé | Règle de `jumps.yaml` lue avant Entrée : GVR source → commande, gabarit Go simplifié | `k9s_tui::views::browser::jump` |
| Jump / OwnerJump | Saut vers une commande ; Shift-J vers le propriétaire (liste `<Jump To>` s'il y en a plusieurs) | `k9s_tui::views::browser::jump` |
| Spec.instance | Vue limitée à un objet (`SetInstance` du Go) | `k9s_tui::views::browser` |
| Enter | Ce que fait Entrée sur une ressource, tiré des `SetEnterFn` du Go (ADR-030) | `k9s_tui::views::browser::enter` |
| Containers (vue) | Les conteneurs d'un pod (init, éphémères, réguliers), lus dans le cache des pods ; Entrée ouvre leurs logs | `k9s_render::container`, navigateur sur `containers` |
| Log (vue) | Vue des logs d'un pod, conteneur ou deployment | `k9s_tui::views::logs::LogView` |
| Logger / TextView | Le widget qui affiche les lignes (ADR-016) | `k9s_tui::views::logs::LogPane` |
| LogItem | Une ligne de log avec son pod, son conteneur et son horodatage | `k9s_tui::views::logs::LogItem` |
| LogOptions | Options d'un flux : conteneur, tail, since, previous, timestamps | `LogOptions` / `LogRequest` |
| LogChan / Loggable | La source des lignes et sa boîte bornée | `LogSource` + `Inbox` ; réel : `k9s::logs::KubeLogSource` |
| Session | Ce que le contrôleur du binaire demande à la config et au client (changer de ctx, de ns, sauver) | `k9s::session::{Session, ConfigSession}` |
| Namespace marks | État des ns dans la vue `:ns` : actif `(*)`, favori `+` | `k9s_tui::views::ns::NsState` |
| Details / LiveView | Vue texte en lecture seule (YAML, describe) avec recherche | `k9s_tui::views::details::DetailsView` |
| Dialog | Boîte modale par-dessus la vue (suppression…) | `k9s_tui::views::dialog::{Form, DeleteDialog}`, `Effect::Dialog` |
| Nuker | Ce qui supprime une ressource (Ctrl-D, Ctrl-K) | `k9s::details::{Deleter, KubeDeleter}` |
| Visionneuse externe | Outil de logs choisi par l'utilisateur (stern, lnav…) ouvert par `l` à la place de la vue native, déclaré par portée dans `k9s-rs.yaml` (ADR-039, écart voulu) | `k9s_tui::views::{LogViewers, ExternalViewer}`, `k9s::viewer` |
| `k9s-rs.yaml` | Config propre à k9s-rs, à côté de `config.yaml`, ignorée par le Go ; section `logViewer` (ADR-039) | `k9s_config::k9s_rs::K9sRs` |
| Panneau terminal | Vue de la pile qui fait tourner une commande dans un pseudo-terminal et dessine son écran vt100 ; prend toutes les touches (`captures_input`) | `k9s_tui::views::TermView` |
