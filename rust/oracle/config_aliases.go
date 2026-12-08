package main

// Domaine config-aliases : alias (internal/config/alias.go) : alias intégrés, aliases.yaml global
// (créé depuis le modèle) et par contexte, résolution récursive d'une ligne de commande.

import (
	"path/filepath"
	"sort"

	"github.com/derailed/k9s/internal/client"
	"github.com/derailed/k9s/internal/config"
	"github.com/derailed/k9s/internal/view/cmd"
)

type aliasesInput struct {
	Name       string            `json:"name"`
	Files      map[string]string `json:"files"`
	Resolve    []string          `json:"resolve"`
	AliasesFor []string          `json:"aliasesFor"`
}

func init() {
	register("config-aliases", func(corpus, out string) error {
		var inputs []aliasesInput
		if err := readJSON(filepath.Join(corpus, "config", "aliases.json"), &inputs); err != nil {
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
				if err := config.InitLogLoc(); err != nil {
					return err
				}
				if err := config.InitLocs(); err != nil {
					return err
				}
				a := config.NewAliases()
				err = a.Load(filepath.Join(root, "ctx", "aliases.yaml"))
				c["error"] = err != nil
				c["aliases"] = mustCanon(a)
				res := make([]map[string]any, 0, len(in.Resolve))
				for _, line := range in.Resolve {
					p := cmd.NewInterpreter(line)
					gvr, ok := a.Resolve(p)
					r := map[string]any{"in": line, "ok": ok, "line": p.GetLine(), "cmd": p.Cmd()}
					if gvr != nil {
						r["gvr"] = gvr.String()
					} else {
						r["gvr"] = nil
					}
					res = append(res, r)
				}
				c["resolve"] = res
				af := map[string][]string{}
				for _, g := range in.AliasesFor {
					ss := a.AliasesFor(client.NewGVR(g)).UnsortedList()
					sort.Strings(ss)
					af[g] = ss
				}
				c["aliasesFor"] = af
				sn := map[string][]string{}
				for g, aa := range a.ShortNames() {
					cp := append([]string(nil), aa...)
					sort.Strings(cp)
					sn[g.String()] = cp
				}
				c["shortNames"] = sn
				tree, err := listTree(root)
				if err != nil {
					return err
				}
				c["tree"] = tree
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
