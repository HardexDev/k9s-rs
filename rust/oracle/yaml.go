package main

import (
	"encoding/json"
	"fmt"
	"path/filepath"

	"github.com/derailed/k9s/internal/dao"
	"k8s.io/apimachinery/pkg/apis/meta/v1/unstructured"
	utiljson "k8s.io/apimachinery/pkg/util/json"
)

// Domaine yaml : le texte de la vue YAML de k9s (dao.ToYAML, printers.YAMLPrinter de cli-runtime,
// sigs.k8s.io/yaml puis yaml.v2) pour les objets du corpus (corpus/yaml/objects.json), avec et
// sans managedFields.
//
// Les objets sont décodés comme le fait le client dynamique : entiers en int64, le reste en
// float64, sans exiger de kind (un cas teste l'erreur de cli-runtime quand il manque).

type yamlCase struct {
	Name   string          `json:"name"`
	Object json.RawMessage `json:"object"`
}

type yamlOut struct {
	Name    string          `json:"name"`
	Object  json.RawMessage `json:"object"`
	YAML    string          `json:"yaml"`
	Managed string          `json:"managed"`
	Error   string          `json:"error,omitempty"`
}

func init() {
	register("yaml", yamlDomain)
}

func yamlDomain(corpus, out string) error {
	var in []yamlCase
	if err := readJSON(filepath.Join(corpus, "yaml", "objects.json"), &in); err != nil {
		return fmt.Errorf("read corpus: %w", err)
	}
	cases := make([]yamlOut, 0, len(in))
	for _, c := range in {
		var m map[string]any
		if err := utiljson.Unmarshal(c.Object, &m); err != nil {
			return fmt.Errorf("decode %q: %w", c.Name, err)
		}
		o := yamlOut{Name: c.Name, Object: c.Object}
		plain, perr := dao.ToYAML(&unstructured.Unstructured{Object: m}, false)
		// ToYAML copie l'objet avant d'ôter les managedFields : le même objet resert.
		managed, merr := dao.ToYAML(&unstructured.Unstructured{Object: m}, true)
		switch {
		case perr != nil:
			o.Error = perr.Error()
		case merr != nil:
			o.Error = merr.Error()
		}
		o.YAML, o.Managed = plain, managed
		cases = append(cases, o)
	}

	return writeJSON(filepath.Join(out, "objects.json"), map[string]any{"cases": cases})
}
