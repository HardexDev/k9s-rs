package main

// Domaine config-plugins : plugins (internal/config/plugin.go) : plugins.yaml global et par
// contexte, trois formes de fichiers, dossiers XDG k9s/plugins, validation des entrées.

import (
	"errors"
	"os"
	"path/filepath"
	"sort"
	"strings"

	"github.com/derailed/k9s/internal/config"
	"gopkg.in/yaml.v3"
)

type pluginsInput struct {
	Name      string            `json:"name"`
	Env       map[string]string `json:"env"`
	Context   string            `json:"context"`
	LoadExtra bool              `json:"loadExtra"`
	Files     map[string]string `json:"files"`
	Symlinks  map[string]string `json:"symlinks"`
}

// pluginErrors aplatit les erreurs jointes de Plugins.Load en feuilles décrites par leur nature.
func pluginErrors(err error, s func(string) string) []map[string]string {
	if err == nil {
		return []map[string]string{}
	}
	var out []map[string]string
	var walk func(e error)
	walk = func(e error) {
		if j, ok := e.(interface{ Unwrap() []error }); ok {
			for _, x := range j.Unwrap() {
				walk(x)
			}
			return
		}
		inner := errors.Unwrap(e)
		leaf := map[string]string{"message": s(e.Error())}
		switch {
		case inner == nil:
			leaf["kind"] = "io"
		default:
			leaf["head"] = s(strings.TrimSuffix(e.Error(), ": "+inner.Error()))
			var te *yaml.TypeError
			_, joined := inner.(interface{ Unwrap() []error })
			switch {
			case joined || strings.HasPrefix(leaf["head"], "plugin validation failed") && !strings.HasPrefix(inner.Error(), "duplicate") && !strings.HasPrefix(inner.Error(), "default value"):
				leaf["kind"] = "schema"
			case errors.As(inner, &te) || strings.HasPrefix(inner.Error(), "yaml:"):
				leaf["kind"] = "yaml"
			default:
				leaf["kind"] = "invalid"
				leaf["reason"] = inner.Error()
			}
		}
		out = append(out, leaf)
	}
	walk(err)
	return out
}

func init() {
	register("config-plugins", func(corpus, out string) error {
		var inputs []pluginsInput
		if err := readJSON(filepath.Join(corpus, "config", "plugins.json"), &inputs); err != nil {
			return err
		}
		cases := make([]map[string]any, 0, len(inputs))
		for _, in := range inputs {
			c := map[string]any{"name": in.Name}
			env := map[string]string{"K9S_CONFIG_DIR": "$ROOT/cfg", "XDG_DATA_HOME": "$ROOT/xdg-data"}
			for k, v := range in.Env {
				env[k] = v
			}
			err := sandbox(env, func(root string) error {
				s := scrubber(root)
				files, err := resolveFiles(in.Files, root)
				if err != nil {
					return err
				}
				if err := writeFiles(root, files); err != nil {
					return err
				}
				links := make([]string, 0, len(in.Symlinks))
				for k := range in.Symlinks {
					links = append(links, k)
				}
				sort.Strings(links)
				for _, l := range links {
					p := filepath.Join(root, l)
					if err := os.MkdirAll(filepath.Dir(p), 0o755); err != nil {
						return err
					}
					if err := os.Symlink(strings.ReplaceAll(in.Symlinks[l], "$ROOT", root), p); err != nil {
						return err
					}
				}
				if err := config.InitLocs(); err != nil {
					return err
				}
				pp := config.NewPlugins()
				err = pp.Load(filepath.Join(root, in.Context), in.LoadExtra)
				c["errors"] = pluginErrors(err, s)
				c["plugins"] = mustCanon(pp)
				info := map[string]any{}
				for k, p := range pp.Plugins {
					info[k] = map[string]any{"string": p.String(), "shouldConfirm": p.ShouldConfirm()}
				}
				c["info"] = info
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
