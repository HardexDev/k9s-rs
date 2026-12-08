package main

import (
	"path/filepath"

	"github.com/derailed/k9s/internal/view"
)

// Domaine env : la substitution de variables des plugins (internal/view/env.go).

type envCorpus struct {
	Env  map[string]string `json:"env"`
	Args []string          `json:"args"`
}

func init() {
	register("env", func(corpus, out string) error {
		var in envCorpus
		if err := readJSON(filepath.Join(corpus, "env.json"), &in); err != nil {
			return err
		}
		type envCase struct {
			Arg   string `json:"arg"`
			Out   string `json:"out"`
			Error string `json:"error"`
		}
		cases := make([]envCase, 0, len(in.Args))
		e := view.Env(in.Env)
		for _, a := range in.Args {
			s, err := e.Substitute(a)
			c := envCase{Arg: a, Out: s}
			if err != nil {
				c.Error = err.Error()
			}
			cases = append(cases, c)
		}
		return writeJSON(filepath.Join(out, "substitute.json"), map[string]any{"env": in.Env, "cases": cases})
	})
}
