package main

import (
	"context"
	"encoding/json"
	"errors"
	"path/filepath"
	"time"

	"github.com/derailed/k9s/internal"
	"github.com/derailed/k9s/internal/client"
	"github.com/derailed/k9s/internal/dao"
	"github.com/derailed/k9s/internal/model1"
	"github.com/derailed/k9s/internal/render"
	"github.com/derailed/k9s/internal/watch"
	"k8s.io/apimachinery/pkg/labels"
	"k8s.io/apimachinery/pkg/runtime"
	"k8s.io/client-go/informers"
	mv1beta1 "k8s.io/metrics/pkg/apis/metrics/v1beta1"
)

// Domaine render-container : la vue des conteneurs d'un pod (corpus/render/containers.json).
//
// Chaque cas est un pod. La liste des conteneurs vient du vrai dao.Container.List (ordre init,
// principaux, éphémères ; IDX ; statut de chaque conteneur), branché sur une fabrique qui ne connaît
// que ce pod. Les métriques, lues en Go par metrics-server, sont posées ensuite sur chaque ligne
// comme le fait List (cmx[nom]). Puis render.Container rend chaque conteneur.

// podFactory est un dao.Factory qui ne sait rendre qu'un pod : celui du cas.
type podFactory struct {
	pod runtime.Object
}

var _ dao.Factory = podFactory{}

var errNotSupported = errors.New("not supported")

func (podFactory) Client() client.Connection { return nil }

func (f podFactory) Get(*client.GVR, string, bool, labels.Selector) (runtime.Object, error) {
	return f.pod, nil
}

func (podFactory) List(*client.GVR, string, bool, labels.Selector) ([]runtime.Object, error) {
	return nil, errNotSupported
}

func (podFactory) ForResource(string, *client.GVR) (informers.GenericInformer, error) {
	return nil, errNotSupported
}

func (podFactory) CanForResource(string, *client.GVR, []string) (informers.GenericInformer, error) {
	return nil, errNotSupported
}

func (podFactory) WaitForCacheSync()            {}
func (podFactory) DeleteForwarder(string)       {}
func (podFactory) Forwarders() watch.Forwarders { return nil }

func init() {
	register("render-container", renderContainerDomain)
}

type containerPodOut struct {
	Name  string        `json:"name"`
	Rows  []renderedRow `json:"rows"`
	Error string        `json:"error"`
}

func renderContainerDomain(corpus, out string) error {
	var in []objectCase
	if err := readJSON(filepath.Join(corpus, "render", "containers.json"), &in); err != nil {
		return err
	}
	now := freshNow()
	var r render.Container
	h := r.Header("")
	pods := make([]containerPodOut, 0, len(in))
	for _, c := range in {
		pods = append(pods, renderContainers(c, now, r, h))
	}
	return writeJSON(filepath.Join(out, "rows.json"), map[string]any{
		"header": headerJSON(h), "in": in, "pods": pods,
	})
}

// podMetrics décode les métriques facultatives du cas.
func podMetrics(c objectCase, now time.Time) (mv1beta1.PodMetrics, error) {
	var mx mv1beta1.PodMetrics
	if len(c.Metrics) == 0 {
		return mx, nil
	}
	b, err := resolveRaw(c.Metrics, now)
	if err != nil {
		return mx, err
	}
	return mx, json.Unmarshal(b, &mx)
}

func renderContainers(c objectCase, now time.Time, r render.Container, h model1.Header) containerPodOut {
	o := containerPodOut{Name: c.Name}
	u, err := unstructuredOf(c.Object, now)
	if err != nil {
		o.Error = err.Error()
		return o
	}
	mx, err := podMetrics(c, now)
	if err != nil {
		o.Error = err.Error()
		return o
	}
	var co dao.Container
	co.Init(podFactory{pod: u}, client.CoGVR)
	ctx := context.WithValue(context.Background(), internal.KeyPath, c.NS+"/"+u.GetName())
	oo, err := co.List(ctx, c.NS)
	if err != nil {
		o.Error = err.Error()
		return o
	}
	o.Rows = make([]renderedRow, 0, len(oo))
	for _, x := range oo {
		cr, ok := x.(render.ContainerRes)
		if !ok {
			o.Error = "expected ContainerRes"
			return o
		}
		for i := range mx.Containers {
			if mx.Containers[i].Name == cr.Container.Name {
				cr.MX = &mx.Containers[i]
			}
		}
		var row model1.Row
		rerr := r.Render(cr, c.NS, &row)
		o.Rows = append(o.Rows, rendered(cr.Idx, c.NS, h, row, r.ColorerFunc(), rerr))
	}
	return o
}
