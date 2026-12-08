package main

// Domaine config-state : l'état par contexte écrit pendant une session (ticket 18, ADR-031).
// Démarrage comme cmd/root.go (Load, Refine, Save(false)), puis des étapes : changement de ns et
// de vue (en mémoire), Save(true) (Ctrl-P de ui/app.go, sortie par BailOut), changement de
// contexte (view/context.go useContext puis view/app.go switchContext), et écriture externe d'un
// fichier (un vrai k9s qui tourne à côté). Le corpus fournit toujours config.yaml : Go ne
// l'écrit alors jamais, et le port ne l'écrit pas non plus.

import (
	"fmt"
	"os"
	"path/filepath"

	"github.com/derailed/k9s/internal/config"
	"k8s.io/cli-runtime/pkg/genericclioptions"
)

type stateStep struct {
	Op      string `json:"op"`
	Arg     string `json:"arg"`
	Content string `json:"content"`
}

type stateInput struct {
	Name     string             `json:"name"`
	Files    map[string]string  `json:"files"`
	Current  string             `json:"current"`
	Contexts map[string]kubeCtx `json:"contexts"`
	Steps    []stateStep        `json:"steps"`
}

// stateEnv : config dans xdg-config, état par contexte dans xdg-data, logs dans xdg-state.
var stateEnv = map[string]string{
	"XDG_CONFIG_HOME": "$ROOT/xdg-config",
	"XDG_DATA_HOME":   "$ROOT/xdg-data",
	"XDG_STATE_HOME":  "$ROOT/xdg-state",
}

func stateStepRun(cfg *config.Config, root string, st stateStep) error {
	switch st.Op {
	case "ns":
		return cfg.SetActiveNamespace(st.Arg)
	case "view":
		cfg.SetActiveView(st.Arg)
		return nil
	case "save":
		return cfg.Save(true)
	case "switch":
		// useContext sauve avant le changement ; switchContext fait Reset, ActivateContext,
		// puis sauve le nouveau contexte.
		if err := cfg.Save(true); err != nil {
			return err
		}
		cfg.Reset()
		if _, err := cfg.ActivateContext(st.Arg); err != nil {
			return err
		}
		return cfg.Save(true)
	case "write":
		p := filepath.Join(root, st.Arg)
		if err := os.MkdirAll(filepath.Dir(p), 0o755); err != nil {
			return err
		}
		return os.WriteFile(p, []byte(st.Content), 0o644)
	}
	return fmt.Errorf("unknown step %q", st.Op)
}

func stateCase(in stateInput, root string) (map[string]any, error) {
	s := scrubber(root)
	if err := writeFiles(root, in.Files); err != nil {
		return nil, err
	}
	if err := config.InitLogLoc(); err != nil {
		return nil, err
	}
	if err := config.InitLocs(); err != nil {
		return nil, err
	}
	c := map[string]any{"name": in.Name}
	cfg := config.NewConfig(newFakeKube(in.Current, in.Contexts))
	c["loadError"] = s(errText(cfg.Load(config.AppConfigFile, false)))
	kf := genericclioptions.NewConfigFlags(false)
	kf.Context = &in.Current
	c["refineError"] = s(errText(cfg.Refine(kf, nil, nil)))
	c["bootSaveError"] = s(errText(cfg.Save(false)))
	errs := make([]string, 0, len(in.Steps))
	snaps := make([]map[string]string, 0, len(in.Steps))
	for _, st := range in.Steps {
		errs = append(errs, s(errText(stateStepRun(cfg, root, st))))
		snap, err := readTree(filepath.Join(root, "xdg-data"))
		if err != nil {
			return nil, err
		}
		snaps = append(snaps, snap)
	}
	c["stepErrors"] = errs
	// Les fichiers d'état après chaque étape (chemins relatifs à xdg-data).
	c["snapshots"] = snaps
	c["state"] = map[string]any{
		"activeContextName": cfg.ActiveContextName(),
		"activeNamespace":   cfg.ActiveNamespace(),
		"activeView":        cfg.ActiveView(),
		"favNamespaces":     cfg.FavNamespaces(),
	}
	tree, err := listTree(root)
	if err != nil {
		return nil, err
	}
	c["tree"] = tree
	contents, err := readTree(root)
	if err != nil {
		return nil, err
	}
	scrubbed := map[string]string{}
	for k, v := range contents {
		scrubbed[userSegment(k)] = s(v)
	}
	c["files"] = scrubbed
	return c, nil
}

func init() {
	register("config-state", func(corpus, out string) error {
		var inputs []stateInput
		if err := readJSON(filepath.Join(corpus, "config", "state.json"), &inputs); err != nil {
			return err
		}
		cases := make([]map[string]any, 0, len(inputs))
		for _, in := range inputs {
			err := sandbox(stateEnv, func(root string) error {
				c, err := stateCase(in, root)
				if err != nil {
					return err
				}
				cases = append(cases, c)
				return nil
			})
			if err != nil {
				return fmt.Errorf("case %q: %w", in.Name, err)
			}
		}
		return writeJSON(filepath.Join(out, "cases.json"), cases)
	})
}
