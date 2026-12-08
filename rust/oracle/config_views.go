package main

// Domaine config-views : colonnes personnalisées (internal/config/views.go) : chargement et
// choix du réglage d'une vue (getVS, via un écouteur), notification des écouteurs.

import (
	"os"
	"path/filepath"

	"github.com/derailed/k9s/internal/config"
)

type viewsInput struct {
	Name      string      `json:"name"`
	File      *string     `json:"file"`
	Queries   [][2]string `json:"queries"`
	Listeners [][2]string `json:"listeners"`
}

type viewListener struct {
	name  string
	ns    string
	calls *[]map[string]any
}

func (l *viewListener) ViewSettingsChanged(vs *config.ViewSetting) {
	var v any
	if vs != nil {
		v = mustCanon(vs)
	}
	*l.calls = append(*l.calls, map[string]any{"listener": l.name, "settings": v})
}

func (l *viewListener) GetNamespace() string { return l.ns }

func viewSettingInfo(vs config.ViewSetting) map[string]any {
	name, asc, err := vs.SortCol()
	return map[string]any{
		"hasCols": vs.HasCols(), "isBlank": vs.IsBlank(),
		"sortName": name, "sortAsc": asc, "sortError": errText(err),
	}
}

func init() {
	register("config-views", func(corpus, out string) error {
		var inputs []viewsInput
		if err := readJSON(filepath.Join(corpus, "config", "views.json"), &inputs); err != nil {
			return err
		}
		dir, err := os.MkdirTemp("", "k9s-oracle-views-")
		if err != nil {
			return err
		}
		defer os.RemoveAll(dir)
		cases := make([]map[string]any, 0, len(inputs))
		for _, in := range inputs {
			c := map[string]any{"name": in.Name}
			path := filepath.Join(dir, in.Name+".yaml")
			if in.File != nil {
				files, err := resolveFiles(map[string]string{"f": *in.File}, dir)
				if err != nil {
					return err
				}
				if err := os.WriteFile(path, []byte(files["f"]), 0o600); err != nil {
					return err
				}
			}
			v := config.NewCustomView()
			c["error"] = v.Load(path) != nil
			c["views"] = mustCanon(v)
			info := map[string]any{}
			for k, vs := range v.Views {
				info[k] = viewSettingInfo(vs)
			}
			c["info"] = info
			queries := make([]any, 0, len(in.Queries))
			for _, q := range in.Queries {
				calls := []map[string]any{}
				cv := config.NewCustomView()
				cv.Views = v.Views
				cv.AddListener(q[0], &viewListener{name: q[0], ns: q[1], calls: &calls})
				queries = append(queries, map[string]any{"gvr": q[0], "ns": q[1], "calls": calls})
			}
			c["queries"] = queries
			calls := []map[string]any{}
			cv := config.NewCustomView()
			cv.Views = v.Views
			for _, l := range in.Listeners {
				cv.AddListener(l[0], &viewListener{name: l[0], ns: l[1], calls: &calls})
			}
			c["listenerCalls"] = calls
			cases = append(cases, c)
		}
		return writeJSON(filepath.Join(out, "cases.json"), cases)
	})
}
