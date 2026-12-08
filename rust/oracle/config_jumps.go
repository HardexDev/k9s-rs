package main

// Domaine config-jumps : sauts entre ressources (internal/config/jumps.go) : chargement, règle
// par GVR, validation d'une règle.

import (
	"os"
	"path/filepath"

	"github.com/derailed/k9s/internal/client"
	"github.com/derailed/k9s/internal/config"
)

type jumpsInput struct {
	Name  string   `json:"name"`
	File  *string  `json:"file"`
	Rules []string `json:"rules"`
}

func init() {
	register("config-jumps", func(corpus, out string) error {
		var inputs []jumpsInput
		if err := readJSON(filepath.Join(corpus, "config", "jumps.json"), &inputs); err != nil {
			return err
		}
		dir, err := os.MkdirTemp("", "k9s-oracle-jumps-")
		if err != nil {
			return err
		}
		defer os.RemoveAll(dir)
		cases := make([]map[string]any, 0, len(inputs))
		for _, in := range inputs {
			c := map[string]any{"name": in.Name}
			path := filepath.Join(dir, in.Name+".yaml")
			if in.File != nil {
				if err := os.WriteFile(path, []byte(*in.File), 0o600); err != nil {
					return err
				}
			}
			j := config.NewCustomJumps()
			j.Jumps["pre/v1/existing"] = config.JumpRule{TargetGVR: "v1/pods", LabelSelector: "a=b"}
			c["error"] = j.Load(path) != nil
			c["jumps"] = mustCanon(j.Jumps)
			rules := make([]any, 0, len(in.Rules))
			for _, g := range in.Rules {
				r, ok := j.GetRule(client.NewGVR(g))
				e := map[string]any{"gvr": g, "found": ok}
				if ok {
					e["rule"] = mustCanon(r)
					e["validate"] = errText(r.ValidateRule())
				}
				rules = append(rules, e)
			}
			c["rules"] = rules
			cases = append(cases, c)
		}
		return writeJSON(filepath.Join(out, "cases.json"), cases)
	})
}
