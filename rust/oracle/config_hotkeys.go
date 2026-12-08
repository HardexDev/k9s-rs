package main

// Domaine config-hotkeys : raccourcis (internal/config/hotkey.go) : hotkeys.yaml global puis
// celui du contexte.

import (
	"path/filepath"

	"github.com/derailed/k9s/internal/config"
)

type hotkeysInput struct {
	Name  string            `json:"name"`
	Files map[string]string `json:"files"`
}

func init() {
	register("config-hotkeys", func(corpus, out string) error {
		var inputs []hotkeysInput
		if err := readJSON(filepath.Join(corpus, "config", "hotkeys.json"), &inputs); err != nil {
			return err
		}
		cases := make([]map[string]any, 0, len(inputs))
		for _, in := range inputs {
			c := map[string]any{"name": in.Name}
			err := sandbox(map[string]string{"K9S_CONFIG_DIR": "$ROOT/cfg"}, func(root string) error {
				files, err := resolveFiles(in.Files, root)
				if err != nil {
					return err
				}
				if err := writeFiles(root, files); err != nil {
					return err
				}
				if err := config.InitLocs(); err != nil {
					return err
				}
				h := config.NewHotKeys()
				err = h.Load(filepath.Join(root, "ctx", "hotkeys.yaml"))
				c["error"] = err != nil
				c["hotkeys"] = mustCanon(h)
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
