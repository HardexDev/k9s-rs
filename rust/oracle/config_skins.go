package main

// Domaine config-skins : skins (internal/config/styles.go) : skin intégré, chargement par-dessus
// les valeurs existantes, inversion des couleurs.

import (
	"os"
	"path/filepath"

	"github.com/derailed/k9s/internal/config"
)

type skinInput struct {
	Name string `json:"name"`
	YAML string `json:"yaml"`
}

func init() {
	register("config-skins", func(corpus, out string) error {
		var inputs []skinInput
		if err := readJSON(filepath.Join(corpus, "config", "skins.json"), &inputs); err != nil {
			return err
		}
		for _, dir := range []string{"skins", "internal/config/testdata/skins"} {
			ff, err := repoFiles(dir)
			if err != nil {
				return err
			}
			for _, f := range ff {
				inputs = append(inputs, skinInput{Name: f})
			}
		}

		stock := config.NewStyles()
		inv := config.NewStyles()
		inv.Reset(true)
		reset := config.NewStyles()
		reset.K9s.Body.FgColor = "pink"
		reset.Reset(false)
		base := map[string]any{
			"stock":        mustCanon(stock),
			"stockInvert":  mustCanon(inv),
			"resetRestore": mustCanon(reset),
		}
		if err := writeJSON(filepath.Join(out, "stock.json"), base); err != nil {
			return err
		}

		dir, err := os.MkdirTemp("", "k9s-oracle-skins-")
		if err != nil {
			return err
		}
		defer os.RemoveAll(dir)
		cases := make([]map[string]any, 0, len(inputs))
		for _, in := range inputs {
			path := in.Name
			c := map[string]any{"name": in.Name}
			if in.YAML != "" || filepath.Ext(in.Name) != ".yaml" {
				path = filepath.Join(dir, in.Name+".yaml")
				if err := os.WriteFile(path, []byte(in.YAML), 0o600); err != nil {
					return err
				}
				c["yaml"] = in.YAML
			} else {
				c["file"] = in.Name
			}
			for _, invert := range []bool{false, true} {
				s := config.NewStyles()
				err := s.Load(path, invert)
				key := "plain"
				if invert {
					key = "invert"
				}
				c[key] = map[string]any{
					"error":     err != nil,
					"styles":    mustCanon(s),
					"menuStyle": s.K9s.Frame.Menu.FgStyle.ToShortString(),
				}
			}
			cases = append(cases, c)
		}
		return writeJSON(filepath.Join(out, "cases.json"), cases)
	})
}
