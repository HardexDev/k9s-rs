package main

import (
	"path/filepath"
	"slices"
	"time"

	"github.com/derailed/k9s/internal/client"
	"github.com/derailed/k9s/internal/config"
	"github.com/derailed/k9s/internal/model1"
	"github.com/derailed/k9s/internal/render"
)

// Domaine render-model : le modèle de tableau de internal/model1.
//   - en-têtes : IndexOf, FilterColIndices, ColumnNames, HasAge, IsTimeCol ;
//   - deltas : NewDeltaRow, IsBlank ;
//   - DefaultColorer ;
//   - TableData : suites d'Update (événements et deltas), Filter (regex, `!`, `-f`, labels, toast),
//     Sort et ComputeSortCol.
//
// Hors périmètre, faute d'appelant hors de model1 (code mort) : les familles Diff, Customize,
// MapIndices et Labelize.
//
// Les en-têtes « pod » et « dp » sont ceux des renderers Go ; les autres viennent du corpus.

type modelRow struct {
	ID     string   `json:"id"`
	Fields []string `json:"fields"`
	Age    string   `json:"age"`
}

type modelViewSetting struct {
	Columns    []string `json:"columns"`
	SortColumn string   `json:"sortColumn"`
}

type modelSortCol struct {
	Name string `json:"name"`
	ASC  bool   `json:"asc"`
}

type modelFilter struct {
	Filter string `json:"filter"`
	Toast  bool   `json:"toast"`
}

type modelSortColCase struct {
	VS     *modelViewSetting `json:"vs"`
	SC     modelSortCol      `json:"sc"`
	Manual bool              `json:"manual"`
}

type modelScenario struct {
	Name     string             `json:"name"`
	NS       string             `json:"ns"`
	Header   string             `json:"header"`
	Updates  [][]modelRow       `json:"updates"`
	Filters  []modelFilter      `json:"filters"`
	Sorts    []modelSortCol     `json:"sorts"`
	SortCols []modelSortColCase `json:"sortCols"`
}

type modelCorpus struct {
	Headers   map[string][]headerCol `json:"headers"`
	HeaderOps struct {
		IndexOf    []string `json:"indexOf"`
		Namespaces []string `json:"namespaces"`
	} `json:"headerOps"`
	Deltas struct {
		Header string        `json:"header"`
		Pairs  [][2][]string `json:"pairs"`
	} `json:"deltas"`
	Colorer []struct {
		Header string   `json:"header"`
		NS     string   `json:"ns"`
		Fields []string `json:"fields"`
	} `json:"colorer"`
	Scenarios []modelScenario `json:"scenarios"`
}

func init() {
	register("render-model", renderModelDomain)
}

func renderModelDomain(corpus, out string) error {
	var in modelCorpus
	if err := readJSON(filepath.Join(corpus, "render", "model.json"), &in); err != nil {
		return err
	}
	headers := map[string]model1.Header{
		"pod": render.NewPod().Header(""),
		"dp":  render.Deployment{}.Header(""),
	}
	for n, cc := range in.Headers {
		headers[n] = headerOf(cc)
	}
	if err := modelHeaders(in, headers, out); err != nil {
		return err
	}
	if err := modelDeltas(in, headers, out); err != nil {
		return err
	}
	if err := modelColorer(in, headers, out); err != nil {
		return err
	}
	return modelScenarios(in, headers, out)
}

func modelHeaders(in modelCorpus, headers map[string]model1.Header, out string) error {
	type hOut struct {
		Header      []headerCol         `json:"header"`
		ColumnNames map[string][]string `json:"columnNames"`
		HasAge      bool                `json:"hasAge"`
		IndexOf     [][2][2]any         `json:"indexOf"`
		FilterCols  [][2][]int          `json:"filterCols"`
		TimeCols    []bool              `json:"timeCols"`
	}
	res := map[string]hOut{}
	ops := in.HeaderOps
	for n, h := range headers {
		o := hOut{
			Header: headerJSON(h),
			ColumnNames: map[string][]string{
				"false": nonNil(h.ColumnNames(false)), "true": nonNil(h.ColumnNames(true)),
			},
			HasAge: h.HasAge(),
		}
		for _, c := range ops.IndexOf {
			var pair [2][2]any
			for w, wide := range []bool{false, true} {
				i, ok := h.IndexOf(c, wide)
				pair[w] = [2]any{i, ok}
			}
			o.IndexOf = append(o.IndexOf, pair)
		}
		for _, ns := range ops.Namespaces {
			var pair [2][]int
			for w, wide := range []bool{false, true} {
				pair[w] = []int{}
				if s := h.FilterColIndices(ns, wide); s != nil {
					pair[w] = s.UnsortedList()
					slices.Sort(pair[w])
				}
			}
			o.FilterCols = append(o.FilterCols, pair)
		}
		// IsTimeCol de -1 à len(h) inclus.
		for i := -1; i <= len(h); i++ {
			o.TimeCols = append(o.TimeCols, h.IsTimeCol(i))
		}
		res[n] = o
	}
	return writeJSON(filepath.Join(out, "headers.json"), map[string]any{"ops": ops, "headers": res})
}

func modelDeltas(in modelCorpus, headers map[string]model1.Header, out string) error {
	type dOut struct {
		Delta   []string `json:"delta"`
		IsBlank bool     `json:"isBlank"`
	}
	h := headers[in.Deltas.Header]
	res := make([]dOut, 0, len(in.Deltas.Pairs))
	for _, p := range in.Deltas.Pairs {
		d := model1.NewDeltaRow(model1.Row{Fields: p[0]}, model1.Row{Fields: p[1]}, h)
		res = append(res, dOut{Delta: nonNil(d), IsBlank: d.IsBlank()})
	}
	return writeJSON(filepath.Join(out, "deltas.json"), map[string]any{"in": in.Deltas, "deltas": res})
}

func modelColorer(in modelCorpus, headers map[string]model1.Header, out string) error {
	res := make([]map[string]string, 0, len(in.Colorer))
	for _, c := range in.Colorer {
		res = append(res, colorsOf(model1.DefaultColorer, c.NS, headers[c.Header], model1.Row{Fields: c.Fields}))
	}
	return writeJSON(filepath.Join(out, "colorer.json"), map[string]any{"in": in.Colorer, "colors": res})
}

type eventOut struct {
	Kind   string   `json:"kind"`
	ID     string   `json:"id"`
	Fields []string `json:"fields"`
	Deltas []string `json:"deltas"`
}

type scenarioOut struct {
	Name     string         `json:"name"`
	In       modelScenario  `json:"in"`
	Steps    [][]eventOut   `json:"steps"`
	Filters  [][]string     `json:"filters"`
	Sorts    [][]string     `json:"sorts"`
	SortCols []modelSortCol `json:"sortCols"`
}

func modelScenarios(in modelCorpus, headers map[string]model1.Header, out string) error {
	now := freshNow()
	res := make([]scenarioOut, 0, len(in.Scenarios))
	for _, sc := range in.Scenarios {
		o, err := runScenario(sc, headers[sc.Header], now)
		if err != nil {
			return err
		}
		res = append(res, o)
	}
	return writeJSON(filepath.Join(out, "tables.json"), res)
}

func runScenario(sc modelScenario, h model1.Header, now time.Time) (scenarioOut, error) {
	o := scenarioOut{Name: sc.Name, In: sc}
	td := model1.NewTableDataFull(client.NewGVR("v1/pods"), sc.NS, h, model1.NewRowEvents(10))
	for _, up := range sc.Updates {
		rows := make(model1.Rows, 0, len(up))
		for _, r := range up {
			row := model1.Row{ID: r.ID, Fields: r.Fields}
			if r.Age != "" {
				s, err := nowString(r.Age, now)
				if err != nil {
					return o, err
				}
				if row.Age, err = time.Parse(time.RFC3339, s); err != nil {
					return o, err
				}
			}
			rows = append(rows, row)
		}
		td.Update(rows)
		o.Steps = append(o.Steps, eventsOf(td.GetRowEvents()))
	}
	for _, f := range sc.Filters {
		o.Filters = append(o.Filters, idsOf(td.Filter(model1.FilterOpts{Filter: f.Filter, Toast: f.Toast})))
	}
	for _, s := range sc.Sorts {
		c := td.Clone()
		c.Sort(model1.SortColumn{Name: s.Name, ASC: s.ASC})
		o.Sorts = append(o.Sorts, idsOf(c))
	}
	for _, c := range sc.SortCols {
		var vs *config.ViewSetting
		if c.VS != nil {
			vs = &config.ViewSetting{Columns: c.VS.Columns, SortColumn: c.VS.SortColumn}
		}
		r := td.ComputeSortCol(vs, model1.SortColumn{Name: c.SC.Name, ASC: c.SC.ASC}, c.Manual)
		o.SortCols = append(o.SortCols, modelSortCol{Name: r.Name, ASC: r.ASC})
	}
	return o, nil
}

func eventsOf(rr *model1.RowEvents) []eventOut {
	out := make([]eventOut, 0, rr.Len())
	rr.Range(func(_ int, re model1.RowEvent) bool {
		out = append(out, eventOut{
			Kind: kindName(re.Kind), ID: re.Row.ID, Fields: nonNil(re.Row.Fields), Deltas: nonNil(re.Deltas),
		})
		return true
	})
	return out
}

func idsOf(td *model1.TableData) []string {
	ids := []string{}
	td.RowsRange(func(_ int, re model1.RowEvent) bool {
		ids = append(ids, re.Row.ID)
		return true
	})
	return ids
}

func nonNil[S ~[]string](s S) []string {
	if s == nil {
		return []string{}
	}
	return []string(s)
}

func bit(b bool) byte {
	if b {
		return '1'
	}
	return '0'
}
