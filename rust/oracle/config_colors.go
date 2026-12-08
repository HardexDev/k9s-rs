package main

// Domaine config-colors : table des noms de couleurs tcell (fork derailed) et couleurs de skin
// (internal/config/color.go) : String, Color, InvertColor (OKLCH).

import (
	"path/filepath"
	"sort"

	"github.com/derailed/k9s/internal/config"
	"github.com/derailed/tcell/v2"
)

func init() {
	register("config-colors", func(corpus, out string) error {
		names := map[string]int32{}
		all := make([]string, 0, len(tcell.ColorNames))
		for n, c := range tcell.ColorNames {
			names[n] = c.TrueColor().Hex()
			all = append(all, n)
		}
		sort.Strings(all)
		if err := writeJSON(filepath.Join(out, "tcell-names.json"), names); err != nil {
			return err
		}

		var extra []string
		if err := readJSON(filepath.Join(corpus, "config", "colors.json"), &extra); err != nil {
			return err
		}
		type colorCase struct {
			In     string `json:"in"`
			String string `json:"string"`
			Hex    int32  `json:"hex"`
			Invert string `json:"invert"`
		}
		cases := make([]colorCase, 0, len(all)+len(extra))
		for _, s := range append(all, extra...) {
			c := config.NewColor(s)
			cases = append(cases, colorCase{
				In:     s,
				String: c.String(),
				Hex:    c.Color().Hex(),
				Invert: string(c.InvertColor()),
			})
		}
		return writeJSON(filepath.Join(out, "colors.json"), cases)
	})
}
