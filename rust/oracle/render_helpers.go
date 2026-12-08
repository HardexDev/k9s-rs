package main

import (
	"path/filepath"
	"strconv"
	"time"

	"github.com/derailed/k9s/internal"
	"github.com/derailed/k9s/internal/model1"
	"github.com/derailed/k9s/internal/render"
	"github.com/derailed/k9s/internal/ui"
	"github.com/sahilm/fuzzy"
	"k8s.io/apimachinery/pkg/api/resource"
	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"
	"k8s.io/apimachinery/pkg/util/duration"
)

// Domaine render-helpers : fonctions pures du rendu et du filtrage.
//   - duration.HumanDuration et les âges (render.ToAge, render.AgeDecorator) ;
//   - resource.ParseQuantity, MilliValue et Value (CPU et mémoire des pods) ;
//   - fuzzy.Find de sahilm/fuzzy (filtre `-f`) ;
//   - model1.Less dans ses quatre modes (naturel, nombre, durée, capacité) ;
//   - les sélecteurs du filtre `/` (internal.IsLabelSelector, IsFuzzySelector, IsInverseSelector,
//     ui.ExtractLabelSelector).

type helpersCorpus struct {
	Durations  []string `json:"durations"`
	Ages       []string `json:"ages"`
	Quantities []string `json:"quantities"`
	Fuzzy      struct {
		Data     []string `json:"data"`
		Patterns []string `json:"patterns"`
	} `json:"fuzzy"`
	Less      []string `json:"less"`
	Selectors []string `json:"selectors"`
}

func init() {
	register("render-helpers", renderHelpersDomain)
}

func renderHelpersDomain(corpus, out string) error {
	var in helpersCorpus
	if err := readJSON(filepath.Join(corpus, "render", "helpers.json"), &in); err != nil {
		return err
	}
	steps := []func(helpersCorpus, string) error{
		helpersDurations, helpersAges, helpersQuantities, helpersFuzzy, helpersLess, helpersSelectors,
	}
	for _, f := range steps {
		if err := f(in, out); err != nil {
			return err
		}
	}
	return nil
}

func helpersDurations(in helpersCorpus, out string) error {
	type dCase struct {
		In    string `json:"in"`
		Nanos int64  `json:"nanos"`
		Human string `json:"human"`
	}
	cases := make([]dCase, 0, len(in.Durations))
	for _, s := range in.Durations {
		d, err := time.ParseDuration(s)
		if err != nil {
			return err
		}
		cases = append(cases, dCase{In: s, Nanos: int64(d), Human: duration.HumanDuration(d)})
	}
	return writeJSON(filepath.Join(out, "durations.json"), cases)
}

func helpersAges(in helpersCorpus, out string) error {
	type aCase struct {
		In      string `json:"in"`
		ToAge   string `json:"toAge"`
		Decor   string `json:"decorator"`
		IsStamp bool   `json:"isStamp"`
	}
	now := freshNow()
	cases := make([]aCase, 0, len(in.Ages))
	for _, s := range in.Ages {
		r, err := nowString(s, now)
		if err != nil {
			return err
		}
		c := aCase{In: s, Decor: render.AgeDecorator(r)}
		// ToAge prend un metav1.Time : seules les dates RFC3339 valides (ou vides) s'y prêtent.
		if t, err := time.Parse(time.RFC3339, r); err == nil {
			c.IsStamp, c.ToAge = true, render.ToAge(metav1.Time{Time: t})
		} else if r == "" {
			c.IsStamp, c.ToAge = true, render.ToAge(metav1.Time{})
		}
		cases = append(cases, c)
	}
	return writeJSON(filepath.Join(out, "ages.json"), cases)
}

func helpersQuantities(in helpersCorpus, out string) error {
	type qCase struct {
		In    string `json:"in"`
		OK    bool   `json:"ok"`
		Milli int64  `json:"milli"`
		Value int64  `json:"value"`
	}
	cases := make([]qCase, 0, len(in.Quantities))
	for _, s := range in.Quantities {
		c := qCase{In: s}
		if q, err := resource.ParseQuantity(s); err == nil {
			c.OK, c.Milli, c.Value = true, q.MilliValue(), q.Value()
		}
		cases = append(cases, c)
	}
	return writeJSON(filepath.Join(out, "quantities.json"), cases)
}

func helpersFuzzy(in helpersCorpus, out string) error {
	type fMatch struct {
		Str     string `json:"str"`
		Index   int    `json:"index"`
		Indexes []int  `json:"indexes"`
		Score   int    `json:"score"`
	}
	type fCase struct {
		Pattern string   `json:"pattern"`
		Matches []fMatch `json:"matches"`
	}
	cases := make([]fCase, 0, len(in.Fuzzy.Patterns))
	for _, p := range in.Fuzzy.Patterns {
		c := fCase{Pattern: p, Matches: []fMatch{}}
		for _, m := range fuzzy.Find(p, in.Fuzzy.Data) {
			c.Matches = append(c.Matches, fMatch{Str: m.Str, Index: m.Index, Indexes: m.MatchedIndexes, Score: m.Score})
		}
		cases = append(cases, c)
	}
	return writeJSON(filepath.Join(out, "fuzzy.json"), map[string]any{"data": in.Fuzzy.Data, "cases": cases})
}

// helpersLess écrit, pour chaque mode, la matrice Less(v[i], v[j]) avec les ids « id<i> » : une
// chaîne de 0 et de 1 par ligne.
func helpersLess(in helpersCorpus, out string) error {
	modes := map[string][3]bool{
		"natural": {false, false, false}, "number": {true, false, false},
		"duration": {false, true, false}, "capacity": {false, false, true},
	}
	res := map[string][]string{}
	for name, m := range modes {
		rows := make([]string, 0, len(in.Less))
		for i, a := range in.Less {
			b := make([]byte, 0, len(in.Less))
			for j, c := range in.Less {
				b = append(b, bit(model1.Less(m[0], m[1], m[2], idOf(i), idOf(j), a, c)))
			}
			rows = append(rows, string(b))
		}
		res[name] = rows
	}
	return writeJSON(filepath.Join(out, "less.json"), map[string]any{"values": in.Less, "matrix": res})
}

func idOf(i int) string { return "id" + strconv.Itoa(i) }

func helpersSelectors(in helpersCorpus, out string) error {
	type sCase struct {
		In       string   `json:"in"`
		IsLabel  bool     `json:"isLabel"`
		Fuzzy    Opt      `json:"fuzzy"`
		Inverse  bool     `json:"inverse"`
		Selector selector `json:"selector"`
	}
	cases := make([]sCase, 0, len(in.Selectors))
	for _, s := range in.Selectors {
		c := sCase{In: s, IsLabel: internal.IsLabelSelector(s), Inverse: internal.IsInverseSelector(s)}
		c.Fuzzy = opt(internal.IsFuzzySelector(s))
		if sel, err := ui.ExtractLabelSelector(s); err != nil {
			c.Selector.Error = err.Error()
		} else {
			c.Selector.Selector = sel.String()
		}
		cases = append(cases, c)
	}
	return writeJSON(filepath.Join(out, "selectors.json"), cases)
}
