# HANDOFF — phase 3 en cours (2026-12-08)

**Où on en est :** toutes les unités de la phase 2 sont faites (tickets 09 à 16). `cargo test --workspace` :
330 tests verts, `clippy -D warnings` et `fmt` propres, tous les goldens se régénèrent à l'identique.
Tout est commité sur `master`. Le navigateur a passé un premier essai d'Alexis sur un vrai cluster (rapide, config
intacte) ; ns/ctx, logs, YAML/describe/suppression n'ont pas encore été essayés en vrai.
Premier retour d'Alexis corrigé (ticket 17, ADR-030) : Entrée suit les `SetEnterFn` du Go (pod →
conteneurs, workloads → pods, node, cronjob, crd).

**Phase 2 sortie sans sa semaine d'usage** (ADR-013 amendé, choix d'Alexis) : l'usage continue pendant la
phase 3 et ses retours passent en premier. Phase 3 découpée en tickets 18 à 50 (MAP.md, ADR-031 à 038) ;
vague 1 faite le 2026-12-08 (18, 19, 20, 22, 23, 24, 25, 31, 38 ; 35 repoussé en vague 2), rien essayé en vrai.
Commits sur `master` : les 4 commits du 2026-12-08 sur k9s-config, k9s-render, k9s-tui et k9s ont pris des
modifications à moitié faites de la vague 1 et ne compilent pas seuls ; le commit de fin de vague 1 recompile.

À lire : `MAP.md` (état des unités, questions ouvertes), `DECISIONS.md` ADR-022 à 040.

## Lancer

```
cd rust && cargo run --release -p k9s --bin k9s-rs -- [--context X] [-n ns] [-c dp]
```

Prérequis : `kubectl` dans le PATH (ADR-005). La config k9s réelle est lue ; seul l'état par contexte est écrit
(`clusters/<cluster>/<ctx>/config.yaml`, avec `config.yaml.bak` refait à chaque session ; ADR-031).
`config.yaml` n'est écrit qu'avec `K9S_RS_WRITE_CONFIG=1`. Les logs vont dans le fichier de logs de k9s.

## Visionneuse de logs externe (ticket 51, ADR-039)

Facultatif : `k9s-rs.yaml` dans le dossier de config de k9s (`~/.config/k9s/`, ou `$K9S_CONFIG_DIR`), lu
seulement par k9s-rs. Avec une entrée pour la portée (ou `all`), `l` ouvre l'outil dans un panneau terminal,
Shift-L ouvre la vue native, `p` reste natif. Toutes les touches vont à l'outil : on en sort en le quittant
(`q` pour lnav, Ctrl-C pour stern). Variables des plugins : `$NAMESPACE`, `$NAME`, `$CONTEXT`, `$CLUSTER`,
`$USER`, `$GROUPS`, `$KUBECONFIG`, `$COL-<colonne>`, `$POD` sur les conteneurs. Pas de shell sauf `sh -c` :
les arguments sont passés tels quels.

```yaml
logViewer:
  pods:
    command: stern
    args: ["--context", "$CONTEXT", "-n", "$NAMESPACE", "--tail", "200", "^$NAME$"]
  containers:
    command: stern
    args: ["--context", "$CONTEXT", "-n", "$NAMESPACE", "--tail", "200", "-c", "^$NAME$", "^$POD$"]
  deployments:
    command: stern
    args: ["--context", "$CONTEXT", "-n", "$NAMESPACE", "--tail", "200", "deployment/$NAME"]
  statefulsets:
    command: sh
    args: ["-c", "kubectl logs --context '$CONTEXT' -n '$NAMESPACE' --all-pods --all-containers --tail 2000 statefulset/$NAME 2>&1 | lnav"]
  jobs:
    command: sh
    args: ["-c", "kubectl logs --context '$CONTEXT' -n '$NAMESPACE' --all-pods --all-containers --tail 2000 job/$NAME 2>&1 | lnav"]
```

Portées : `pods`, `containers`, `deployments`, `statefulsets`, `daemonsets`, `jobs`, `services`, et `all` en
repli pour celles qui n'ont pas d'entrée (ici daemonsets et services gardent la vue native). Une commande
écrite pour un pod (`kubectl logs $NAME`) ne convient pas en `all` : préférer une entrée par portée
(`kind/$NAME`). Le panneau se ferme quand la commande lancée se termine. Avec
`sh -c "kubectl logs -f … | lnav"`, quitter lnav laisse `sh` attendre `kubectl -f` jusqu'à sa prochaine ligne :
préférer `--tail` sans `-f` derrière un tube. Fichier invalide (clé inconnue) : flash au démarrage, pas de
visionneuse.

## Crates

| Crate | Port de | Vérifié par |
|---|---|---|
| `k9s-cmd` | `view/cmd`, `view/env.go`, `labels.Parse` | goldens `cmd`, `env`, `labels` |
| `k9s-config` | `internal/config` (+ couche YAML yaml.v3, ADR-021) | goldens `config-*` |
| `k9s-kube` | `internal/client` | goldens `kube-*`, client sur service simulé |
| `k9s-watch` | `internal/watch` | 17 tests sur serveur simulé (ADR-022) |
| `k9s-render` | `model1`, `render` (Table serveur, pod, deploy, container) | goldens `render-*` (ADR-024) |
| `k9s-tui` | `internal/ui`, navigateur, aide, alias | `TestBackend`, source factice (ADR-023) |
| `k9s` | `cmd/root.go`, `view/command.go`, démarrage | flags, dispatch, lecture seule |

Oracle : `go run ./rust/oracle -out rust/goldens [domaine...]` depuis la racine (ADR-018). Tous les goldens
se régénèrent à l'identique.

## Pas fait, à savoir

- Non porté (phase 3, vagues 2 à 4) : shell/attach, scale/restart, set image, cordon/drain, port-forward,
  plugins, hotkeys, splash, métriques (colonnes MX cachées), renderers natifs apps/batch/rbac, `views.yaml`,
  UsedBy, règles RBAC et `:can`, workloads, helm, xray, renommer/supprimer un contexte, décodage des secrets.
  Phase 4 : dir, scan d'images, bench, pulse, shell de nœud, OSC52.
- Describe : un `--token` passé en flag à `k9s-rs` n'est pas transmis à `kubectl` (ADR-029).
- Le flash ADR-025 sort après 3 s et peut être masqué par un flash « Unable to sync » répété.
