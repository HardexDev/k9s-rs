package main

// Domaine config-schemas : validation JSON schema des fichiers YAML (internal/config/json).
// Pour chaque entrée : validité, chemins des erreurs (segments) et messages de gojsonschema.

import (
	"os"
	"path/filepath"
	"sort"
	"strings"

	"github.com/derailed/k9s/internal/config/json"
	"github.com/xeipuuv/gojsonschema"
	"gopkg.in/yaml.v3"
)

type schemaInput struct {
	Name string `json:"name"`
	Kind string `json:"kind"`
	YAML string `json:"yaml"`
	File string `json:"file,omitempty"`
}

type schemaCase struct {
	Name     string     `json:"name"`
	Kind     string     `json:"kind"`
	File     string     `json:"file,omitempty"`
	YAML     *string    `json:"yaml,omitempty"`
	Valid    bool       `json:"valid"`
	Chosen   string     `json:"chosen,omitempty"`
	YAMLErr  bool       `json:"yamlError"`
	Paths    [][]string `json:"paths"`
	Messages []string   `json:"messages"`
	Error    string     `json:"error"`
}

// schemaPaths revalide avec gojsonschema pour récupérer le chemin de chaque erreur.
func schemaPaths(kind string, bb []byte) ([][]string, []string, bool, error) {
	var m any
	if err := yaml.Unmarshal(bb, &m); err != nil {
		return nil, nil, true, nil
	}
	raw, err := os.ReadFile(filepath.Join("internal", "config", "json", "schemas", kind))
	if err != nil {
		return nil, nil, false, err
	}
	res, err := gojsonschema.Validate(gojsonschema.NewBytesLoader(raw), gojsonschema.NewGoLoader(m))
	if err != nil {
		// json.Marshal refuse la valeur (clé non chaîne) : erreur sans chemin.
		return [][]string{}, []string{err.Error()}, false, nil
	}
	seen := map[string]bool{}
	paths := [][]string{}
	msgs := []string{}
	for _, re := range res.Errors() {
		msgs = append(msgs, re.Description())
		segs := strings.Split(re.Context().String("\x00"), "\x00")
		if len(segs) > 0 && segs[0] == "(root)" {
			segs = segs[1:]
		}
		key := strings.Join(segs, "\x00")
		if !seen[key] {
			seen[key] = true
			paths = append(paths, segs)
		}
	}
	sort.Slice(paths, func(i, j int) bool {
		return strings.Join(paths[i], "\x00") < strings.Join(paths[j], "\x00")
	})
	sort.Strings(msgs)
	return paths, msgs, false, nil
}

func init() {
	register("config-schemas", func(corpus, out string) error {
		var inputs []schemaInput
		if err := readJSON(filepath.Join(corpus, "config", "schemas.json"), &inputs); err != nil {
			return err
		}
		// Fichiers du dépôt : testdata de json/, de config/, skins/ et plugins/.
		testdata := map[string]string{
			"aliases": json.AliasesSchema, "context": json.ContextSchema, "hotkeys": json.HotkeysSchema,
			"k9s": json.K9sSchema, "plugins": "plugins", "skins": json.SkinSchema, "views": json.ViewsSchema,
		}
		dirs := make([]string, 0, len(testdata))
		for d := range testdata {
			dirs = append(dirs, d)
		}
		sort.Strings(dirs)
		for _, d := range dirs {
			ff, err := repoFiles(filepath.Join("internal", "config", "json", "testdata", d))
			if err != nil {
				return err
			}
			for _, f := range ff {
				inputs = append(inputs, schemaInput{Name: f, Kind: testdata[d], File: f})
			}
		}
		more := []struct{ dir, kind string }{
			{"internal/config/testdata/aliases", json.AliasesSchema},
			{"internal/config/testdata/configs", json.K9sSchema},
			{"internal/config/testdata/hotkeys", json.HotkeysSchema},
			{"internal/config/testdata/plugins", "plugins"},
			{"internal/config/testdata/plugins/dir", "plugins"},
			{"internal/config/testdata/skins", json.SkinSchema},
			{"internal/config/testdata/views", json.ViewsSchema},
			{"internal/config/data/testdata/configs", json.ContextSchema},
			{"skins", json.SkinSchema},
			{"plugins", "plugins"},
		}
		for _, m := range more {
			ff, err := repoFiles(m.dir)
			if err != nil {
				return err
			}
			for _, f := range ff {
				inputs = append(inputs, schemaInput{Name: f, Kind: m.kind, File: f})
			}
		}

		v := json.NewValidator()
		cases := make([]schemaCase, 0, len(inputs))
		for _, in := range inputs {
			bb := []byte(in.YAML)
			c := schemaCase{Name: in.Name, Kind: in.Kind, File: in.File}
			if in.File != "" {
				raw, err := os.ReadFile(in.File)
				if err != nil {
					return err
				}
				bb = raw
			} else {
				y := in.YAML
				c.YAML = &y
			}
			var err error
			kinds := []string{in.Kind}
			if in.Kind == "plugins" {
				c.Chosen, err = v.ValidatePlugins(bb)
				kinds = []string{json.PluginsSchema, json.PluginSchema, json.PluginMultiSchema}
				if c.Chosen != "" {
					kinds = []string{c.Chosen}
				}
			} else {
				err = v.Validate(in.Kind, bb)
			}
			c.Valid = err == nil
			c.Error = errText(err)
			c.Paths, c.Messages = [][]string{}, []string{}
			if !c.Valid {
				for _, k := range kinds {
					pp, mm, yerr, perr := schemaPaths(k, bb)
					if perr != nil {
						return perr
					}
					c.YAMLErr = yerr
					c.Paths = append(c.Paths, pp...)
					c.Messages = append(c.Messages, mm...)
				}
			}
			cases = append(cases, c)
		}
		return writeJSON(filepath.Join(out, "cases.json"), cases)
	})
}
