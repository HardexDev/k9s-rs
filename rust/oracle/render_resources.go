package main

import (
	"encoding/json"
	"fmt"
	"path/filepath"
	"time"

	"github.com/derailed/k9s/internal/model1"
	"github.com/derailed/k9s/internal/render"
	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"
	"k8s.io/apimachinery/pkg/apis/meta/v1/unstructured"
	"k8s.io/apimachinery/pkg/runtime"
	mv1beta1 "k8s.io/metrics/pkg/apis/metrics/v1beta1"
	kjson "sigs.k8s.io/json"
)

// Domaines render-pod, render-dp et render-table : les renderers de internal/render sur des objets
// du corpus (corpus/render/{pods,deployments,tables}.json).
//
// Chaque golden garde l'entrée (avec ses « $NOW » non résolus), l'en-tête, puis pour chaque objet la
// ligne rendue et le style de ligne pour chaque genre d'événement, ou l'erreur de rendu.

type objectCase struct {
	Name    string          `json:"name"`
	NS      string          `json:"ns"`
	Object  json.RawMessage `json:"object"`
	Metrics json.RawMessage `json:"metrics,omitempty"`
}

type tableCase struct {
	Name       string          `json:"name"`
	NS         string          `json:"ns"`
	Namespaced bool            `json:"namespaced"`
	Table      json.RawMessage `json:"table"`
}

func init() {
	register("render-pod", func(corpus, out string) error {
		return renderObjects(corpus, out, "pods.json", renderPod)
	})
	register("render-dp", func(corpus, out string) error {
		return renderObjects(corpus, out, "deployments.json", renderDeployment)
	})
	register("render-table", renderTableDomain)
}

// objectRenderer rend un cas du corpus : l'en-tête, la ligne et le colorer.
type objectRenderer func(c objectCase, now time.Time) (model1.Header, model1.Row, model1.ColorerFunc, error)

func renderObjects(corpus, out, file string, fn objectRenderer) error {
	var in []objectCase
	if err := readJSON(filepath.Join(corpus, "render", file), &in); err != nil {
		return err
	}
	now := freshNow()
	var header model1.Header
	rows := make([]renderedRow, 0, len(in))
	for _, c := range in {
		h, row, colorer, err := fn(c, now)
		header = h
		rows = append(rows, rendered(c.Name, c.NS, h, row, colorer, err))
	}
	return writeJSON(filepath.Join(out, "rows.json"), map[string]any{
		"header": headerJSON(header), "in": in, "rows": rows,
	})
}

func rendered(name, ns string, h model1.Header, row model1.Row, f model1.ColorerFunc, err error) renderedRow {
	if err != nil {
		return renderedRow{Name: name, Error: err.Error()}
	}
	r := rowJSON(row)
	return renderedRow{Name: name, Row: &r, Colors: colorsOf(f, ns, h, row)}
}

// unstructuredOf résout les dates et décode comme un informer : nombres entiers en int64.
func unstructuredOf(raw json.RawMessage, now time.Time) (*unstructured.Unstructured, error) {
	b, err := resolveRaw(raw, now)
	if err != nil {
		return nil, err
	}
	var u unstructured.Unstructured
	if err := u.UnmarshalJSON(b); err != nil {
		return nil, err
	}
	return &u, nil
}

func renderPod(c objectCase, now time.Time) (model1.Header, model1.Row, model1.ColorerFunc, error) {
	p := render.NewPod()
	h := p.Header(c.NS)
	var row model1.Row
	u, err := unstructuredOf(c.Object, now)
	if err != nil {
		return h, row, nil, err
	}
	pwm := render.PodWithMetrics{Raw: u}
	if len(c.Metrics) > 0 {
		b, err := resolveRaw(c.Metrics, now)
		if err != nil {
			return h, row, nil, err
		}
		var mx mv1beta1.PodMetrics
		if err := json.Unmarshal(b, &mx); err != nil {
			return h, row, nil, err
		}
		pwm.MX = &mx
	}
	err = p.Render(&pwm, c.NS, &row)
	return h, row, p.ColorerFunc(), err
}

func renderDeployment(c objectCase, now time.Time) (model1.Header, model1.Row, model1.ColorerFunc, error) {
	var d render.Deployment
	h := d.Header(c.NS)
	var row model1.Row
	u, err := unstructuredOf(c.Object, now)
	if err != nil {
		return h, row, nil, err
	}
	err = d.Render(u, c.NS, &row)
	return h, row, d.ColorerFunc(), err
}

func renderTableDomain(corpus, out string) error {
	var in []tableCase
	if err := readJSON(filepath.Join(corpus, "render", "tables.json"), &in); err != nil {
		return err
	}
	now := freshNow()
	type tOut struct {
		Name   string        `json:"name"`
		Header []headerCol   `json:"header"`
		Rows   []renderedRow `json:"rows"`
	}
	res := make([]tOut, 0, len(in))
	for _, c := range in {
		table, err := decodeServerTable(c, now)
		if err != nil {
			return fmt.Errorf("%s: %w", c.Name, err)
		}
		var r render.Table
		r.SetTable(c.NS, table)
		h := r.Header(c.NS)
		o := tOut{Name: c.Name, Header: headerJSON(h), Rows: make([]renderedRow, 0, len(table.Rows))}
		for i, tr := range table.Rows {
			var row model1.Row
			err := r.Render(tr, c.NS, &row)
			o.Rows = append(o.Rows, rendered(fmt.Sprintf("%s[%d]", c.Name, i), c.NS, h, row, r.ColorerFunc(), err))
		}
		res = append(res, o)
	}
	return writeJSON(filepath.Join(out, "tables.json"), map[string]any{"in": in, "out": res})
}

// decodeServerTable décode une réponse Table comme le client REST de k9s (sigs.k8s.io/json, entiers
// en int64), puis applique dao.decodeTable : colonne Namespace en tête si la ressource est
// namespacée, objets décodés en Unstructured. decodeTable n'est pas exporté : sa logique est
// recopiée ici, sans le pool de goroutines.
func decodeServerTable(c tableCase, now time.Time) (*metav1.Table, error) {
	b, err := resolveRaw(c.Table, now)
	if err != nil {
		return nil, err
	}
	var table metav1.Table
	if err := kjson.UnmarshalCaseSensitivePreserveInts(b, &table); err != nil {
		return nil, err
	}
	if c.Namespaced {
		table.ColumnDefinitions = append(
			[]metav1.TableColumnDefinition{{Name: "Namespace", Type: "string"}}, table.ColumnDefinitions...,
		)
	}
	for i := range table.Rows {
		row := &table.Rows[i]
		if row.Object.Raw == nil || row.Object.Object != nil {
			continue
		}
		converted, err := runtime.Decode(unstructured.UnstructuredJSONScheme, row.Object.Raw)
		if err != nil {
			return nil, err
		}
		row.Object.Object = converted
		var ns string
		if m, ok := converted.(metav1.Object); ok {
			ns = m.GetNamespace()
		}
		if c.Namespaced {
			row.Cells = append([]any{ns}, row.Cells...)
		}
	}
	return &table, nil
}
