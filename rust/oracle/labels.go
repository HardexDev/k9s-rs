package main

import (
	"path/filepath"

	"k8s.io/apimachinery/pkg/labels"
)

// Domaine labels : le sélecteur de labels d'apimachinery (labels.Parse, String, Matches), utilisé par
// la barre de commande et pour filtrer les caches.

type labelsCorpus struct {
	Selectors []string            `json:"selectors"`
	Sets      []map[string]string `json:"sets"`
}

func init() {
	register("labels", func(corpus, out string) error {
		var in labelsCorpus
		if err := readJSON(filepath.Join(corpus, "labels.json"), &in); err != nil {
			return err
		}
		type selCase struct {
			In      string `json:"in"`
			String  string `json:"string"`
			Error   string `json:"error"`
			Matches []bool `json:"matches"`
		}
		cases := make([]selCase, 0, len(in.Selectors))
		for _, s := range in.Selectors {
			c := selCase{In: s, Matches: []bool{}}
			sel, err := labels.Parse(s)
			if err != nil {
				c.Error = err.Error()
			} else {
				c.String = sel.String()
				for _, set := range in.Sets {
					c.Matches = append(c.Matches, sel.Matches(labels.Set(set)))
				}
			}
			cases = append(cases, c)
		}
		return writeJSON(filepath.Join(out, "parse.json"), map[string]any{"sets": in.Sets, "cases": cases})
	})
}
