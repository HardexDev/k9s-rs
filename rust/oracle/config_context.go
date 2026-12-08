package main

// Domaine config-context : config par contexte (internal/config/data) : chargement, création
// quand le fichier manque ou est vide, sauvegarde avec fusion des favoris.

import (
	"os"
	"path/filepath"

	"github.com/derailed/k9s/internal/config/data"
	"gopkg.in/yaml.v3"
	"k8s.io/client-go/tools/clientcmd/api"
)

type contextInput struct {
	Name      string            `json:"name"`
	Context   string            `json:"context"`
	Cluster   string            `json:"cluster"`
	Namespace string            `json:"namespace"`
	Files     map[string]string `json:"files"`
	Save      *string           `json:"save"`
}

func init() {
	register("config-context", func(corpus, out string) error {
		var inputs []contextInput
		if err := readJSON(filepath.Join(corpus, "config", "context.json"), &inputs); err != nil {
			return err
		}
		cases := make([]map[string]any, 0, len(inputs))
		for _, in := range inputs {
			c := map[string]any{"name": in.Name}
			err := sandbox(nil, func(root string) error {
				dirRoot := filepath.Join(root, "clusters")
				if err := writeFiles(dirRoot, in.Files); err != nil {
					return err
				}
				d := data.NewDir(dirRoot)
				ct := &api.Context{Cluster: in.Cluster, Namespace: in.Namespace}
				path := filepath.Join(dirRoot, data.SanitizeContextSubpath(in.Cluster, in.Context), data.MainConfigFile)
				if in.Save == nil {
					cfg, err := d.Load(in.Context, ct)
					c["error"] = errText(err)
					if cfg != nil {
						c["config"] = mustCanon(cfg)
					} else {
						c["config"] = nil
					}
				} else {
					var cfg data.Config
					if err := yaml.Unmarshal([]byte(*in.Save), &cfg); err != nil {
						return err
					}
					c["error"] = errText(d.Save(path, &cfg))
					c["config"] = mustCanon(&cfg)
				}
				tree, err := listTree(root)
				if err != nil {
					return err
				}
				c["tree"] = tree
				bb, err := os.ReadFile(path)
				if err == nil {
					c["file"] = string(bb)
				} else {
					c["file"] = nil
				}
				return nil
			})
			if err != nil {
				return err
			}
			cases = append(cases, c)
		}
		return writeJSON(filepath.Join(out, "cases.json"), cases)
	})
}
