# k9s-rs

Réécriture de [k9s](https://github.com/derailed/k9s) en Rust : une TUI Kubernetes qui relit la config k9s
existante à l'identique (skins, alias, hotkeys, plugins, état par contexte). Projet perso, pour apprendre
Rust, ratatui et kube-rs, et pour l'usage quotidien. Référence : k9s v0.60.0, commit `04f008ac` (ADR-003).

Le binaire s'appelle `k9s-rs`, pour vivre à côté de `k9s`.

## État

En cours, phase 3 (parité du cœur). Ce qui marche : navigation dans toutes les ressources, filtres `/`,
changement de namespace et de contexte, YAML, describe, suppression (simple et multiple), logs, edit
(`kubectl edit`), copie, sauts (Entrée, Shift-J, `jumps.yaml`), 12 renderers natifs.

Pas encore porté : shell et attach, port-forward, scale et restart, plugins, hotkeys, métriques (colonnes
CPU/MEM), splash, xray, helm, vue RBAC. La liste à jour est dans [`MAP.md`](MAP.md).

Linux seulement pour l'instant (macOS en phase 5, Windows hors périmètre).

## Installer

### Prérequis

| Outil | Pourquoi | Obligatoire |
|---|---|---|
| Rust 1.95 ou plus (`rustup`) | compiler | oui |
| `kubectl` dans le `PATH` | describe, edit, drain, rollback (ADR-005) | oui |
| `wl-copy`, `xclip` ou `xsel` | copie `c` / `n` | non |
| `stern`, `lnav`… | visionneuse de logs externe (ADR-039) | non |

### Compiler et installer

Depuis la racine du repo :

```sh
cargo install --path rust/crates/k9s --bin k9s-rs --locked
```

Le binaire va dans `~/.cargo/bin/k9s-rs`. Ce dossier doit être dans le `PATH` (`rustup` l'y met).

Variante pour suivre le développement : compiler en release et lier le binaire dans un dossier du `PATH`.
Chaque `cargo build --release` met alors la commande à jour, sans réinstaller.

```sh
cd rust
cargo build --release -p k9s --bin k9s-rs
ln -s "$PWD/target/release/k9s-rs" ~/.local/bin/k9s-rs
```

Ne garde qu'une des deux installations : sinon, celle qui gagne dépend de l'ordre du `PATH`.

### Vérifier

```sh
k9s-rs version
k9s-rs info      # chemins de config, de logs et d'état utilisés
```

### Mettre à jour, désinstaller

```sh
git pull && cargo install --path rust/crates/k9s --bin k9s-rs --locked   # mise à jour
cargo uninstall k9s                                                       # désinstallation
rm ~/.local/bin/k9s-rs                                                    # variante par lien
```

## Lancer

```sh
k9s-rs [--context X] [-n ns] [-c dp] [--readonly]
```

Mêmes flags que k9s (`k9s-rs --help`). Les logs vont dans le fichier de logs de k9s (`k9s-rs info`).

## Ce que k9s-rs écrit

k9s-rs lit toute la config de k9s et en écrit le moins possible (ADR-031) :

- l'état par contexte (`clusters/<cluster>/<contexte>/config.yaml` : namespace actif, dernière vue), d'un
  bloc, avec une copie `config.yaml.bak` à la première écriture de chaque session ;
- jamais `config.yaml`, sauf avec `K9S_RS_WRITE_CONFIG=1`.

Pour revenir en arrière : fermer k9s-rs, puis `mv config.yaml.bak config.yaml` dans le dossier du contexte.

## Écarts voulus avec k9s

| Écart | ADR |
|---|---|
| Visionneuse de logs externe (stern, lnav…) dans un panneau terminal | [039](DECISIONS.md) |
| « RS » dans le logo | [040](DECISIONS.md) |

Tout autre écart avec k9s v0.60.0 est un bug du port (ADR-010).

### Visionneuse de logs externe

Facultatif. Dans `k9s-rs.yaml`, à côté de `config.yaml` (`~/.config/k9s/` ou `$K9S_CONFIG_DIR`), fichier
ignoré par k9s. Avec une entrée pour la ressource (ou `all`), `l` ouvre l'outil dans un panneau terminal,
Shift-L ouvre la vue native, `p` (logs précédents) reste natif. Toutes les touches vont à l'outil ; le
panneau se ferme quand il se termine (`q` pour lnav, Ctrl-C pour stern).

```yaml
logViewer:
  pods:
    command: sh
    args: ["-c", "kubectl logs --context '$CONTEXT' -n '$NAMESPACE' --all-containers --tail 5000 '$NAME' 2>&1 | lnav"]
  containers:
    command: sh
    args: ["-c", "kubectl logs --context '$CONTEXT' -n '$NAMESPACE' -c '$NAME' --tail 5000 '$POD' 2>&1 | lnav"]
  deployments:
    command: stern
    args: ["--context", "$CONTEXT", "-n", "$NAMESPACE", "--tail", "200", "deployment/$NAME"]
```

Ressources : `pods`, `containers`, `deployments`, `statefulsets`, `daemonsets`, `jobs`, `services`, et
`all` en repli. Variables : celles des plugins (`$NAMESPACE`, `$NAME`, `$CONTEXT`, `$CLUSTER`, `$USER`,
`$GROUPS`, `$KUBECONFIG`, `$COL-<colonne>`, `$POD` sur les conteneurs).

- Pas de `-f` derrière un tube : quitter lnav laisserait `kubectl logs -f` tourner jusqu'à sa ligne
  suivante.
- Pour un workload, `kubectl logs --all-pods` lit tous les pods ; sans lui, kubectl n'en prend qu'un.
- Outil introuvable : flash d'erreur et vue native. Clé inconnue dans le fichier : flash d'erreur au
  démarrage, pas de visionneuse.

## Développer

```sh
cd rust
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Les tests sont hermétiques : aucun ne contacte de cluster ni ne touche la vraie config.

La conformité avec k9s est prouvée par des goldens JSON produits par le Go de référence (ADR-010). Pour
les régénérer, depuis la racine du repo : `go run ./rust/oracle -out rust/goldens [domaine...]`. Ne jamais
les modifier à la main.

À lire avant de contribuer : [`MAP.md`](MAP.md) (état des unités), [`DECISIONS.md`](DECISIONS.md) (ADR),
[`GLOSSARY.md`](GLOSSARY.md), [`HANDOFF.md`](HANDOFF.md) (où en est la dernière session).

| Crate | Port de |
|---|---|
| `k9s-cmd` | parsing des commandes `:`, substitution d'env, sélecteurs de labels |
| `k9s-config` | `internal/config` (+ couche YAML compatible yaml.v3) |
| `k9s-kube` | `internal/client` |
| `k9s-watch` | `internal/watch` |
| `k9s-render` | `model1`, `render` |
| `k9s-jsonpath` | JSONPath de client-go |
| `k9s-tui` | `internal/ui`, vues |
| `k9s` | `cmd/root.go`, démarrage, binaire `k9s-rs` |

Licence : Apache-2.0, comme k9s.
