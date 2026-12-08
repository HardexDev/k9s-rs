package main

import (
	"time"

	"github.com/derailed/k9s/internal/model1"
	"github.com/derailed/k9s/internal/render"
)

// Domaines render-svc, render-ns, render-sec, render-cm, render-sa, render-pv, render-pvc,
// render-ep et render-eps : les renderers natifs du cœur (model/registry.go) sur les objets de
// corpus/render/<x>.json. Même forme que render-dp.
//
// Les événements (ev) passent par la Table côté serveur (render.Event est un render.Table) : leurs
// cas sont dans render-table, et le filtre de Ctrl-Z (view/event.go) dans render-model.

// coreRenderer est ce que l'oracle appelle d'un renderer d'objets.
type coreRenderer interface {
	Header(string) model1.Header
	Render(any, string, *model1.Row) error
	ColorerFunc() model1.ColorerFunc
}

func init() {
	core := []struct {
		domain, file string
		r            coreRenderer
	}{
		{"render-svc", "svc.json", &render.Service{}},
		{"render-ns", "ns.json", &render.Namespace{}},
		{"render-sec", "sec.json", &render.Secret{}},
		{"render-cm", "cm.json", &render.ConfigMap{}},
		{"render-sa", "sa.json", &render.ServiceAccount{}},
		{"render-pv", "pv.json", &render.PersistentVolume{}},
		{"render-pvc", "pvc.json", &render.PersistentVolumeClaim{}},
		{"render-ep", "ep.json", &render.Endpoints{}},
		{"render-eps", "eps.json", &render.EndpointSlice{}},
	}
	for _, c := range core {
		register(c.domain, func(corpus, out string) error {
			return renderObjects(corpus, out, c.file, renderWith(c.r))
		})
	}
}

// renderWith rend un objet du corpus, décodé comme un informer, avec r.
func renderWith(r coreRenderer) objectRenderer {
	return func(c objectCase, now time.Time) (model1.Header, model1.Row, model1.ColorerFunc, error) {
		h := r.Header(c.NS)
		var row model1.Row
		u, err := unstructuredOf(c.Object, now)
		if err != nil {
			return h, row, nil, err
		}
		err = r.Render(u, c.NS, &row)
		return h, row, r.ColorerFunc(), err
	}
}
