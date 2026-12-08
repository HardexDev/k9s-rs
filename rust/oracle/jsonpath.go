package main

import (
	"bytes"
	"encoding/json"
	"fmt"
	"path/filepath"
	"reflect"
	"slices"
	"strings"

	utiljson "k8s.io/apimachinery/pkg/util/json"
	"k8s.io/client-go/util/jsonpath"
	"k8s.io/kubectl/pkg/cmd/get"
)

// Domaine jsonpath : le moteur JSONPath de client-go (ADR-032), tel que k9s l'appelle dans
// render/cust_cols.go (New, AllowMissingKeys, Parse, FindResults), et le mode relaxed de kubectl
// (get.RelaxedJSONPathExpression) appelé par render/cust_col.go.
//
// Les objets sont décodés comme le contenu d'un Unstructured : entiers en int64, le reste en float64.
// Chaque cas est évalué en mode strict, en mode allowMissingKeys et, sur demande, en sortie JSON.
// Le parcours d'une map Go suit un ordre aléatoire : un cas dont la sortie change d'un essai à
// l'autre est marqué unordered, et ses résultats sont triés.

type jsonpathCase struct {
	Object   string `json:"object"`
	Template string `json:"template"`
	JSON     bool   `json:"json"`
}

type jsonpathCorpus struct {
	Objects map[string]json.RawMessage `json:"objects"`
	Cases   []jsonpathCase             `json:"cases"`
	Relaxed []string                   `json:"relaxed"`
}

// jpEval est le résultat d'une évaluation : sortie d'Execute, erreur ou panique, et les valeurs de
// FindResults, chacune écrite [type Go, json.Marshal, fmt %v].
type jpEval struct {
	Output    string       `json:"output"`
	Error     string       `json:"error"`
	Panic     string       `json:"panic"`
	Results   [][][]string `json:"results"`
	Unordered bool         `json:"unordered"`
}

type jpOut struct {
	Object     string   `json:"object"`
	Template   string   `json:"template"`
	ParseError string   `json:"parseError"`
	Tree       []string `json:"tree"`
	Strict     jpEval   `json:"strict"`
	Missing    jpEval   `json:"missing"`
	JSON       *jpEval  `json:"json"`
}

type jpRelaxed struct {
	In    string `json:"in"`
	Out   string `json:"out"`
	Error string `json:"error"`
}

const jpRuns = 64

func init() {
	register("jsonpath", func(corpus, out string) error {
		var in jsonpathCorpus
		if err := readJSON(filepath.Join(corpus, "jsonpath.json"), &in); err != nil {
			return err
		}
		objects := make(map[string]any, len(in.Objects))
		for name, raw := range in.Objects {
			var v any
			if err := utiljson.Unmarshal(raw, &v); err != nil {
				return fmt.Errorf("objet %s: %w", name, err)
			}
			objects[name] = v
		}

		cases := make([]jpOut, 0, len(in.Cases))
		for _, c := range in.Cases {
			o, err := jpCase(c, objects)
			if err != nil {
				return err
			}
			cases = append(cases, o)
		}
		golden := map[string]any{"objects": in.Objects, "cases": cases}
		if err := writeJSON(filepath.Join(out, "eval.json"), golden); err != nil {
			return err
		}

		relaxed := make([]jpRelaxed, 0, len(in.Relaxed))
		for _, s := range in.Relaxed {
			r, err := get.RelaxedJSONPathExpression(s)
			c := jpRelaxed{In: s, Out: r}
			if err != nil {
				c.Error = err.Error()
			}
			relaxed = append(relaxed, c)
		}
		return writeJSON(filepath.Join(out, "relaxed.json"), map[string]any{"cases": relaxed})
	})
}

func jpCase(c jsonpathCase, objects map[string]any) (jpOut, error) {
	name := c.Object
	if name == "" {
		name = "doc"
	}
	data, ok := objects[name]
	if !ok {
		return jpOut{}, fmt.Errorf("objet inconnu %q pour %q", name, c.Template)
	}
	o := jpOut{Object: name, Template: c.Template, Tree: []string{}}
	if p, err := jsonpath.Parse("tree", c.Template); err != nil {
		o.ParseError = err.Error()
	} else {
		o.Tree = jpTree(o.Tree, p.Root)[1:]
	}
	var err error
	if o.Strict, err = jpStable(c.Template, data, false, false); err != nil {
		return o, err
	}
	if o.Missing, err = jpStable(c.Template, data, true, false); err != nil {
		return o, err
	}
	if c.JSON {
		var e jpEval
		if e, err = jpStable(c.Template, data, true, true); err != nil {
			return o, err
		}
		o.JSON = &e
	}
	return o, nil
}

// jpTree aplatit l'arbre en profondeur, comme collectNode dans parser_test.go de client-go.
func jpTree(acc []string, n jsonpath.Node) []string {
	acc = append(acc, n.String())
	switch n := n.(type) {
	case *jsonpath.ListNode:
		for _, c := range n.Nodes {
			acc = jpTree(acc, c)
		}
	case *jsonpath.FilterNode:
		acc = jpTree(acc, n.Left)
		acc = jpTree(acc, n.Right)
	case *jsonpath.UnionNode:
		for _, c := range n.Nodes {
			acc = jpTree(acc, c)
		}
	}
	return acc
}

// jpStable évalue plusieurs fois : si la sortie varie (ordre d'une map), les résultats sont triés.
// Une erreur qui varie d'un essai à l'autre n'est pas comparable : le cas doit sortir du corpus.
func jpStable(tpl string, data any, allowMissing, outputJSON bool) (jpEval, error) {
	first := jpRun(tpl, data, allowMissing, outputJSON)
	for range jpRuns {
		e := jpRun(tpl, data, allowMissing, outputJSON)
		if e.Error != first.Error || e.Panic != first.Panic {
			return first, fmt.Errorf("erreur instable pour %q : %q / %q", tpl, first.Error, e.Error)
		}
		if !reflect.DeepEqual(e, first) {
			first.Unordered = true
		}
	}
	if first.Unordered {
		first.Output = ""
		first.Results = jpSorted(first.Results)
	}
	return first, nil
}

// jpSorted trie chaque groupe, puis les groupes, sur leur forme jointe par "\x00" et "\x01".
func jpSorted(rr [][][]string) [][][]string {
	key := func(v []string) string { return strings.Join(v, "\x00") }
	for _, g := range rr {
		slices.SortFunc(g, func(a, b []string) int { return strings.Compare(key(a), key(b)) })
	}
	gkey := func(g [][]string) string {
		parts := make([]string, 0, len(g))
		for _, v := range g {
			parts = append(parts, key(v))
		}
		return strings.Join(parts, "\x01")
	}
	slices.SortFunc(rr, func(a, b [][]string) int { return strings.Compare(gkey(a), gkey(b)) })
	return rr
}

func jpRun(tpl string, data any, allowMissing, outputJSON bool) (e jpEval) {
	e.Results = [][][]string{}
	defer func() {
		if r := recover(); r != nil {
			e = jpEval{Panic: fmt.Sprint(r), Results: [][][]string{}}
		}
	}()
	j := jsonpath.New("column0").AllowMissingKeys(allowMissing)
	j.EnableJSONOutput(outputJSON)
	// Comme cust_cols.go : une erreur de parse est ignorée, FindResults la signale ensuite.
	_ = j.Parse(tpl)
	rr, err := j.FindResults(data)
	if err != nil {
		e.Error = err.Error()
		return e
	}
	for _, g := range rr {
		vv := make([][]string, 0, len(g))
		for _, v := range g {
			vv = append(vv, jpValue(v))
		}
		e.Results = append(e.Results, vv)
	}
	var buf bytes.Buffer
	for _, g := range rr {
		if perr := j.PrintResults(&buf, g); perr != nil {
			e.Error = perr.Error()
			return e
		}
	}
	e.Output = buf.String()
	return e
}

func jpValue(v reflect.Value) []string {
	if !v.IsValid() {
		return []string{"invalid", "", ""}
	}
	i := v.Interface()
	b, err := json.Marshal(i)
	if err != nil {
		b = []byte("!" + err.Error())
	}
	return []string{fmt.Sprintf("%T", i), string(b), fmt.Sprintf("%v", i)}
}
