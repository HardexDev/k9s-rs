# MAP — réécriture de k9s en Rust

**But** : une TUI Kubernetes en Rust, utilisée au quotidien, qui relit la config k9s existante
(ADR-001, ADR-004). Référence : k9s v0.60.0, commit `04f008ac` (ADR-003).

À lire avant de travailler : `DECISIONS.md`, `GLOSSARY.md`, puis `HANDOFF.md` s'il existe.
Une session **réclame** une unité (`claimed by <session> <date>`) avant de commencer et la passe à `done`
avec ses résultats de tests.

## Index des ADR

| ADR | Sujet | Statut |
|---|---|---|
| 001 | Objectif : apprendre + usage perso | accepted |
| 002 | Approche C : cœur natif + CLI | accepted |
| 003 | Référence figée v0.60.0 | accepted |
| 004 | Compatibilité stricte des configs | accepted |
| 005 | `kubectl` et `helm` obligatoires | accepted |
| 006 | Linux d'abord, macOS en phase 5 | accepted |
| 007 | Hors MVP : grype, bench, pulse, node shell | accepted |
| 008 | Checkpoint unique : fin de phase 2 | superseded by 013 |
| 009 | Pile technique | accepted (YAML → 017, JSONPath → 032) |
| 010 | Conformité par goldens extraits du Go | accepted |
| 011 | Rendu indépendant du terminal | accepted |
| 012 | Pas d'état global | accepted |
| 013 | Un arrêt par phase | accepted (amendé : phase 2 sortie sans semaine d'usage) |
| 014 | Règles du client kube | accepted |
| 015 | Entrée clavier pausable, rendre la main | accepted |
| 016 | Widget de logs maison | accepted |
| 017 | YAML avec serde-saphyr | accepted |
| 018 | Goldens : format et règles | accepted |
| 019 | Tri naturel porté à la main | accepted |
| 020 | Cache disque de la discovery propre à k9s-rs | accepted |
| 021 | Couche YAML maison compatible yaml.v3 | accepted |
| 022 | k9s-watch : store par (Gvr, ns), CanI dans la tâche | accepted |
| 023 | TUI à la Elm : effets et actions par identifiant | accepted |
| 024 | Goldens liés à l'heure : dates `$NOW±durée` | accepted |
| 025 | Pas d'écriture de la config k9s en phase 2 (sauf `K9S_RS_WRITE_CONFIG=1`) | superseded by 031 |
| 026 | Binaire `k9s-rs`, erreurs de commande en flash | superseded by 037 (erreurs) |
| 027 | Logs : couture `LogSource`, boîte bornée, réveil par tick | accepted |
| 028 | Changement de contexte : état en mémoire, cluster injoignable | accepted (amendé par 035) |
| 029 | Vue YAML en yaml.v2, describe par kubectl, dialogues modaux | accepted |
| 030 | Entrée dérivée des `SetEnterFn` du Go, objet lu sans bloquer | accepted |
| 031 | Phase 3 : écriture de l'état par contexte seul, d'un bloc, avec `.bak` | accepted |
| 032 | Moteur JSONPath porté de client-go | accepted |
| 033 | Port-forward natif par kube-rs, après un spike | accepted |
| 034 | Drain et rollback par kubectl, patchs simples en natif | accepted |
| 035 | Renommer/supprimer un contexte par `kubectl config` | accepted |
| 036 | Les 30 renderers natifs portés, presse-papier par CLI | accepted |
| 037 | Erreur de commande en dialogue, comme Go | accepted |
| 038 | Coutures par méthodes par défaut, sans toucher au démarrage | accepted |
| 039 | Visionneuse de logs externe dans un panneau terminal (écart voulu) | accepted |
| 040 | « RS » dans le logo (écart voulu) | accepted |

## Phase 0 — spikes (jetables, dans `rust/spikes/`)

| Unité | Question | Critère | État |
|---|---|---|---|
| S1 reflector | kube-rs tient-il ~50 GVR dynamiques sur un vrai cluster ? | RAM et 1re synchro ≤ k9s | done 2026-12-08 : RSS 415 Mio vs 920 Mio (k9s), ADR-014 ; 1re synchro de k9s non mesurée |
| S2 table | Requête Table côté serveur via `Client::request` | lignes CRD + Events décodées | done 2026-12-08 : CRD keda/gateway, 15 000 Events (31 pages, 4,4 s), pods |
| S3 logview | Widget logs : 5000 lignes ANSI, wrap, recherche | 60 fps, pas de saut au scroll | done 2026-12-08 : 0,24 ms/image, ADR-016 |
| S4 handover | `kubectl exec` en sous-processus, rendre/reprendre le terminal | zéro frappe perdue | done 2026-12-08, ADR-015 ; validé avec un vrai `kubectl exec -it … -- sh` par Alexis |

Sortie : ADR-009 passe à `accepted`, ou un ADR le remplace. **Arrêt pour validation (ADR-013).**

## Phase 1 — socle et oracle

| Unité | Source Go | État |
|---|---|---|
| oracle Go (goldens JSON) | `view/cmd`, `view/env.go`, `labels`, `config`, `client` (render : phase 2) | done 2026-12-08 : cmd, env, labels, config-*, kube-* |
| workspace cargo | — | done 2026-12-08 (`rust/Cargo.toml`, `crates/*`) |
| `k9s-config` | `internal/config` (+ `data`, `json`) | done 2026-12-08 (goldens config-*, 13 fichiers) |
| `k9s-kube` | `internal/client` | done 2026-12-08 (goldens kube-config, kube-gvr, kube-ns) |
| `k9s-cmd` | `internal/view/cmd`, `view/env.go`, `labels` d'apimachinery | done 2026-12-08 (goldens cmd, env, labels) |

Sortie : `cargo test` vert sur les goldens config, cmd et env. **Atteinte et validée le 2026-12-08.**

## Phase 2 — tranche verticale (MVP)

| Unité | Source Go | État |
|---|---|---|
| `k9s-watch` | `internal/watch` | done 2026-12-08 (17 tests sur serveur simulé, ADR-022) |
| `k9s-render` : Table générique, pod, deploy | `render/table.go`, `pod.go`, `dp.go`, `model1` | done 2026-12-08 (goldens render-*, ADR-024) |
| TUI : app, header, crumbs, flash, menu, prompt | `internal/ui`, `view/app.go` | done 2026-12-08 (43 tests `TestBackend`, ADR-023) ; aspect à vérifier à la main |
| Navigateur générique + stack de vues | `view/browser.go`, `view/page_stack.go` | done 2026-12-08 (binaire `k9s-rs`, ADR-026) ; essayé par Alexis sur un vrai cluster : OK, rapide, config intacte |
| Filtres `/` (regex, `!`, `-f`, `-l`) | `model1/table_data.go:144-165` | done 2026-12-08 |
| Changement de ns / ctx | `view/command.go`, `view/context.go` | done 2026-12-08 (ADR-028) ; à essayer sur un vrai cluster |
| YAML, describe (kubectl), suppression | `view/yaml.go`, `dao/describe.go` | done 2026-12-08 (ADR-029, golden `yaml`) ; à essayer sur un vrai cluster |
| Logs | `view/log.go`, `model/log.go`, `dao/pod.go` | done 2026-12-08 (ADR-027) ; à essayer sur un vrai cluster |
| Entrée comme Go (conteneurs, showPods…) | `SetEnterFn` des vues, `view/container.go`, `render/container.go` | done 2026-12-08 (retour d'Alexis ; ADR-030, golden `render-container`, `views/browser/enter.rs`) ; à essayer sur un vrai cluster |

Sortie : une semaine d'usage quotidien à la place de k9s. **Arrêt pour validation.**
Toutes les unités faites le 2026-12-08 (271 tests). **Sortie sans la semaine d'usage le 2026-12-08**
(choix d'Alexis, ADR-013 amendé) : l'usage continue en phase 3, ses retours passent en premier.

## Phase 3 — parité du cœur

Lancée le 2026-12-08 (ADR-013 amendé). Tickets 18 à 50 du vault (`projets/k9s-rs/tickets/`), inventaire
fait depuis `registrar.go` et les `bindKeys` de chaque vue (méthode de l'ADR-030). Décisions : ADR-031 à 036.
Les vagues se lancent dans l'ordre ; dans une vague, les tickets qui touchent `views/browser.rs` passent
l'un après l'autre (rien n'est commité, pas de worktree possible).

| Ticket | Source Go | État |
|---|---|---|
| 18 Écriture de l'état par contexte (ADR-031) | `config/data/*.go` (`Config.Save`), `view/app.go` (ns actif, dernière vue) | done 2026-12-08 (golden `config-state` 14 cas, `.bak`, écriture d'un bloc, sauvegarde à la sortie) ; à essayer sur un vrai cluster |
| 19 Marques et sélection multiple, suppression et kill multiples | `ui/select_table.go:131-215`, `view/table.go:228-230` | done 2026-12-08 (Espace, Ctrl-Espace, Ctrl-\\ ; suppression multiple) ; à essayer sur un vrai cluster |
| 20 Edit `e` par `kubectl edit`, main rendue à kubectl | `view/browser.go:668`, `view/exec.go:58-300` | done 2026-12-08 (`kubectl edit` par `Cmd::Handover`, `K9S_EDITOR`) ; à essayer sur un vrai cluster |
| 21 Shell `s` et attach `a`, choix du conteneur | `view/pod.go:95-108`, `view/container.go:66-80`, `view/picker.go`, `pod.go:479` `buildShellArgs` | vague 2 ; blocked by 20 |
| 22 Logs `l`/`p` sur sts, ds, job, svc | `view/logs_extender.go:35`, `sts.go:29`, `ds.go:28`, `job.go:29`, `svc.go:40` | done 2026-12-08 ; à essayer sur un vrai cluster |
| 23 Copie `c`/`n` et `c` des détails (presse-papier par CLI, ADR-036) | `view/browser.go:659,716`, `view/details.go:143`, `view/clipboard.go` | done 2026-12-08 (`c`/`n`, `c` des détails ; pas de `c` dans les logs) ; à essayer sur un vrai cluster |
| 24 Shift-J vers le propriétaire et sauts personnalisés | `view/owner_extender.go:40`, `view/custom_jump.go` | done 2026-12-08 (Shift-J, `jumps.yaml` ; gabarits `.a.b`, `index` seulement) ; à essayer sur un vrai cluster |
| 25 Dialogues formulaire (texte, case, liste, erreur), erreur de commande en dialogue | `ui/dialog/*.go` | done 2026-12-08 (erreur, confirmation, choix ; erreur de commande en dialogue, ADR-037) ; à essayer sur un vrai cluster |
| 26 Scale `s` et restart `r` | `view/scale_extender.go:48`, `view/restart_extender.go:37` | vague 2 ; blocked by 19, 25 |
| 27 Set image `i` | `view/image_extender.go:64` | vague 2 ; blocked by 25 |
| 28 Cordon, uncordon, drain `c`/`u`/`r` (drain par kubectl, ADR-034) | `view/node.go:45-70`, `view/drain_dialog.go` | vague 3 ; blocked by 19, 25 |
| 29 Trigger/suspend de cronjob, rollback de rs (kubectl, ADR-034), `z` replicasets | `view/cronjob.go:89`, `view/rs.go:38`, `view/dp.go:48` | vague 2 ; blocked by 25 |
| 30 Pod : `o` nœud, `z` sanitize, `t` transfert (kubectl cp) | `view/pod.go:109-132`, `dao/pod.go:615` | vague 2 ; blocked by 20, 25 |
| 31 Renderers natifs core : svc, ns, sec, cm, sa, pv, pvc, ev (Ctrl-Z), ep, eps | `render/*.go`, `model/registry.go:16-200` | done 2026-12-08 (goldens `render-<x>` par type, `NativeRenderer`, ev reste sur la Table serveur comme Go) ; à essayer sur un vrai cluster |
| 32 Renderers natifs apps et batch : sts, ds, rs, job, cj, crd, np, sc, pdb | `render/*.go` | vague 2 ; blocked by 31 |
| 33 Renderers natifs rbac : cr, crb, ro, rob | `render/*.go` | vague 2 ; blocked by 31 |
| 34 Métriques : colonnes MX de po/co, renderer node, CPU/MEM de l'en-tête | `client/metrics.go`, `dao/node.go:150`, `view/helpers.go:230`, `render/node.go` | vague 2 ; blocked by 31 |
| 35 Hotkeys et splash | `view/actions.go:60-107`, `ui/splash.go` | vague 1 ; blocked by — (non commencé, repoussé en vague 2) |
| 36 Plugins : portée, raccourci, confirmation, arrière-plan, pipes | `view/actions.go:115-260`, `config/plugin.go` | vague 2 ; blocked by 20, 25 |
| 37 Saisies des plugins (`inputs`) | `ui/dialog/plugin_inputs.go` | vague 3 ; blocked by 36 |
| 38 Moteur JSONPath porté de client-go (ADR-032) | `k8s.io/client-go/util/jsonpath` | done 2026-12-08 (crate `k9s-jsonpath`, golden `jsonpath` : 583 cas + 35 relaxed) |
| 39 `views.yaml` : colonnes personnalisées, sortColumn, jq (`jaq`) | `render/cust_col*.go` | vague 3 ; blocked by 38, 31 |
| 40 Spike : tunnel port-forward natif kube-rs (ADR-033) | `internal/port`, `dao/port_forwarder.go`, `watch/forwarders.go` | vague 2 ; blocked by — |
| 41 Port-forward : `F`, `f`, vue `:pf`, colonne PF, annotations | `view/pf_extender.go:42`, `view/pf.go`, `port/ann.go` | vague 3 ; blocked by 40, 25 |
| 42 UsedBy `u` (vue Reference) | `view/reference.go`, `dao/reference.go` | vague 3 ; blocked by 31 |
| 43 Règles RBAC : Entrée sur cr/crb/ro/rob et sa/usr/grp | `view/rbac.go`, `dao/rbac.go`, `view/sa.go:35`, `user.go:32`, `group.go:32` | vague 3 ; blocked by 33 |
| 44 Vue `:can` (policy, subjects) | `view/policy.go`, `dao/rbac_policy.go` | vague 4 ; blocked by 43 |
| 45 Vue workloads | `view/workload.go`, `dao/workload.go` | vague 3 ; blocked by 20 |
| 46 Helm par CLI : liste, values `v`, uninstall | `view/helm_chart.go`, `view/value_extender.go`, `dao/helm*.go` | vague 3 ; blocked by 25 |
| 47 Helm : historique, rollback `r` | `view/helm_history.go:83` | vague 4 ; blocked by 46 |
| 48 Xray : modèle d'arbre | `internal/xray`, `model/tree.go` | vague 3 ; blocked by 31 |
| 49 Xray : vue et touches | `view/xray.go:140-230` | vague 4 ; blocked by 48, 21 |
| 50 Contexte : renommer et supprimer (`kubectl config`, ADR-035) | `view/context.go:50-51` | vague 4 ; blocked by 25 |
| 51 Visionneuse de logs externe dans un panneau terminal (écart voulu, ADR-039) | aucune (le plus proche : `plugins/log-stern.yaml`, `log-lnav.yaml`) | done 2026-12-09 (`k9s-rs.yaml` section `logViewer`, repli `all` ; `l` ouvre l'outil dans un panneau terminal `TermView` (portable-pty + tui-term/vt100), Shift-L la vue native, `p` natif ; variables des plugins ; toutes les touches à l'outil ; dépilé à sa fin, flash si code ≠ 0 ; introuvable : flash + vue native) ; à essayer sur un vrai cluster |

Hors phase 3 : ADR-007 (scan d'images `v`/`V`, bench `b`, pulse, shell de nœud) et phase 4.
Sortie : goldens de rendu à 100 %, plugins de la communauté (`plugins/`) chargés sans erreur, parité essayée
par Alexis sur un vrai cluster. **Arrêt pour validation.**

## Phase 4 — longue traîne

Scan d'images (CLI grype), benchmark, pulse, node shell, screen dumps, vue dir/apply, presse-papier
OSC52, lecture seule, rechargement à chaud.

## Phase 5 — durcissement

Mesures face à k9s, macOS, binaire statique musl, snapshots d'UI (`TestBackend` + `insta`) sur `kind` en CI.

## Questions ouvertes

- Versions minimales de `kubectl` et `helm` (ADR-005).
- Port-forward natif de kube-rs face aux vieux API servers : spike du ticket 40 (ADR-033).
- 401 isolé vu une fois pendant S1 (rotation du token GKE ?) : à surveiller en phase 2.
- k9s-config : `Refine` lit le contexte via `KubeSettings::current_context_name` et non le client ;
  vérifier au câblage avec k9s-kube (phase 2). Le contrôle de proxy de `Connection` n'est pas testé.
- k9s-kube : chemins TLS, exec-auth et certificat client de `RestConfig::to_kube_config` jamais testés
  contre un vrai serveur ; proxy socks5 non vérifié. À valider en phase 2 sur un vrai cluster.
- Filtrage par labels des objets (`matches_labels`) et fuzzy/regex hors ASCII : pas de golden.

## Hors périmètre

Windows. Code mort du Go : `view/cow.go`, `dao.Dynamic`, `render.HorizontalPodAutoscaler`, `render.Generic`.
Bibliothèques grype/syft et `rakyll/hey`.
