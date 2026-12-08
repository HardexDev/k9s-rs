package main

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"strings"

	"github.com/derailed/k9s/internal/client"
	"github.com/fvbommel/sortorder"
	apiext "k8s.io/apiextensions-apiserver/pkg/apis/apiextensions/v1"
	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"
	"k8s.io/cli-runtime/pkg/genericclioptions"
	"k8s.io/client-go/rest"
	"k8s.io/client-go/tools/clientcmd"
	"k8s.io/client-go/tools/clientcmd/api"
)

// Domaines kube-config, kube-gvr et kube-ns : internal/client (config kube, GVR, aides de namespace).
//
// kube-config ne contacte jamais de cluster : seules les méthodes de client.Config qui lisent les
// kubeconfigs sont appelées. Chaque cas pointe vers des fixtures (KUBECONFIG ou --kubeconfig) ;
// un cas sans l'un ni l'autre lirait le ~/.kube/config réel et est refusé.

func init() {
	register("kube-config", kubeConfigDomain)
	register("kube-gvr", kubeGVRDomain)
	register("kube-ns", kubeNSDomain)
}

// ----------------------------------------------------------------------------
// kube-config

type kubeCaseFlags struct {
	KubeConfig           *string  `json:"kubeconfig"`
	Context              *string  `json:"context"`
	Cluster              *string  `json:"cluster"`
	User                 *string  `json:"user"`
	Namespace            *string  `json:"namespace"`
	As                   *string  `json:"as"`
	AsGroups             []string `json:"asGroups"`
	Insecure             *bool    `json:"insecure"`
	CertificateAuthority *string  `json:"certificateAuthority"`
	ClientKey            *string  `json:"clientKey"`
	ClientCertificate    *string  `json:"clientCertificate"`
	Token                *string  `json:"token"`
	RequestTimeout       *string  `json:"requestTimeout"`
}

type kubeOp struct {
	Op   string `json:"op"`
	Name string `json:"name"`
	To   string `json:"to,omitempty"`
}

type kubeCase struct {
	Name  string        `json:"name"`
	Env   []string      `json:"env"`
	Flags kubeCaseFlags `json:"flags"`
	Copy  [][2]string   `json:"copy"`
	Ops   []kubeOp      `json:"ops"`
}

type kubeConfigCorpus struct {
	Probes   []string   `json:"probes"`
	Timeouts []string   `json:"timeouts"`
	Cases    []kubeCase `json:"cases"`
}

// res est un résultat Go (valeur, erreur), écrit {"v": …, "err": "…"}.
type res struct {
	V   any    `json:"v"`
	Err string `json:"err"`
}

func mkRes(v any, err error) res {
	r := res{V: v}
	if err != nil {
		r.Err = err.Error()
	}
	return r
}

func kubeConfigDomain(corpus, out string) error {
	if os.Getenv("KUBERNETES_MASTER") != "" {
		return errors.New("KUBERNETES_MASTER est défini : client-go l'a lu à l'init, les goldens seraient faux")
	}
	// Sans ces deux variables, client-go n'essaie jamais la config in-cluster.
	for _, k := range []string{"KUBERNETES_SERVICE_HOST", "KUBERNETES_SERVICE_PORT"} {
		if err := os.Unsetenv(k); err != nil {
			return err
		}
	}
	client.Version = "dev"

	var in kubeConfigCorpus
	if err := readJSON(filepath.Join(corpus, "kube-config.json"), &in); err != nil {
		return err
	}
	root, err := os.Getwd()
	if err != nil {
		return err
	}

	cases := make([]json.RawMessage, 0, len(in.Cases))
	for _, c := range in.Cases {
		raw, e := runKubeCase(root, c, in.Probes)
		if e != nil {
			return fmt.Errorf("%s: %w", c.Name, e)
		}
		cases = append(cases, raw)
	}
	if e := writeJSON(filepath.Join(out, "cases.json"), cases); e != nil {
		return e
	}

	return writeJSON(filepath.Join(out, "timeouts.json"), kubeTimeouts(root, in.Timeouts))
}

type timeoutCase struct {
	In          string `json:"in"`
	CallTimeout int64  `json:"callTimeout"`
	Rest        res    `json:"rest"`
}

// kubeTimeouts compare CallTimeout (time.ParseDuration de k9s) et le Timeout du rest.Config
// (clientcmd.ParseTimeout) : les deux analyses diffèrent.
func kubeTimeouts(root string, in []string) []timeoutCase {
	tt := make([]timeoutCase, 0, len(in))
	kc := filepath.Join(root, "internal/client/testdata/config")
	for _, t := range in {
		f := newK9sFlags()
		*f.KubeConfig = kc
		*f.Timeout = t
		cfg := client.NewConfig(f)
		rc, err := cfg.RESTConfig()
		var d any
		if rc != nil {
			d = int64(rc.Timeout)
		}
		tt = append(tt, timeoutCase{In: t, CallTimeout: int64(cfg.CallTimeout()), Rest: mkRes(d, err)})
	}

	return tt
}

// newK9sFlags reproduit cmd/root.go : NewConfigFlags(true), puis cobra pose "" sur chaque flag enregistré.
func newK9sFlags() *genericclioptions.ConfigFlags {
	f := genericclioptions.NewConfigFlags(client.UsePersistentConfig)
	for _, p := range []*string{f.KubeConfig, f.Timeout, f.Context, f.ClusterName, f.AuthInfoName, f.Namespace,
		f.Impersonate, f.CAFile, f.KeyFile, f.CertFile, f.BearerToken} {
		*p = ""
	}
	*f.Insecure = false
	*f.ImpersonateGroup = []string{}

	return f
}

func setKubeEnv(env []string, explicit bool, expand func(string) string) error {
	if len(env) == 0 && !explicit {
		return errors.New("ni KUBECONFIG ni --kubeconfig : le cas lirait le vrai ~/.kube/config")
	}
	if len(env) == 0 {
		return os.Unsetenv("KUBECONFIG")
	}
	ee := make([]string, 0, len(env))
	for _, e := range env {
		ee = append(ee, expand(e))
	}

	return os.Setenv("KUBECONFIG", strings.Join(ee, string(os.PathListSeparator)))
}

func caseFlags(cf *kubeCaseFlags, expand func(string) string) *genericclioptions.ConfigFlags {
	f := newK9sFlags()
	setS := func(dst, src *string) {
		if src != nil {
			*dst = expand(*src)
		}
	}
	setS(f.KubeConfig, cf.KubeConfig)
	setS(f.Context, cf.Context)
	setS(f.ClusterName, cf.Cluster)
	setS(f.AuthInfoName, cf.User)
	setS(f.Namespace, cf.Namespace)
	setS(f.Impersonate, cf.As)
	setS(f.CAFile, cf.CertificateAuthority)
	setS(f.KeyFile, cf.ClientKey)
	setS(f.CertFile, cf.ClientCertificate)
	setS(f.BearerToken, cf.Token)
	setS(f.Timeout, cf.RequestTimeout)
	if cf.Insecure != nil {
		*f.Insecure = *cf.Insecure
	}
	if cf.AsGroups != nil {
		*f.ImpersonateGroup = cf.AsGroups
	}

	return f
}

func runKubeCase(root string, c kubeCase, probes []string) (json.RawMessage, error) {
	tmp, err := os.MkdirTemp("", "k9s-oracle-kube")
	if err != nil {
		return nil, err
	}
	defer os.RemoveAll(tmp)
	expand := func(s string) string {
		return strings.ReplaceAll(strings.ReplaceAll(s, "$ROOT", root), "$TMP", tmp)
	}
	files := make([]string, 0, len(c.Copy))
	for _, cp := range c.Copy {
		b, e := os.ReadFile(expand(cp[0]))
		if e != nil {
			return nil, e
		}
		if e := os.WriteFile(expand(cp[1]), b, 0o600); e != nil {
			return nil, e
		}
		files = append(files, expand(cp[1]))
	}

	explicit := c.Flags.KubeConfig != nil && *c.Flags.KubeConfig != ""
	if e := setKubeEnv(c.Env, explicit, expand); e != nil {
		return nil, e
	}
	defer os.Unsetenv("KUBECONFIG")

	cfg := client.NewConfig(caseFlags(&c.Flags, expand))
	steps := []map[string]any{snapshot(cfg, probes, files)}
	for _, op := range c.Ops {
		var e error
		switch op.Op {
		case "switch":
			e = cfg.SwitchContext(op.Name)
		case "del":
			e = cfg.DelContext(op.Name)
		case "rename":
			e = cfg.RenameContext(op.Name, op.To)
		default:
			return nil, fmt.Errorf("op inconnue %q", op.Op)
		}
		s := snapshot(cfg, probes, files)
		s["op"] = op
		s["opErr"] = errStr(e)
		steps = append(steps, s)
	}

	b, err := json.Marshal(map[string]any{"name": c.Name, "steps": steps})
	if err != nil {
		return nil, err
	}
	b = bytes.ReplaceAll(b, []byte(tmp), []byte("$TMP"))
	b = bytes.ReplaceAll(b, []byte(root), []byte("$ROOT"))

	return json.RawMessage(b), nil
}

func errStr(err error) string {
	if err == nil {
		return ""
	}

	return err.Error()
}

func derefS(s *string) string {
	if s == nil {
		return ""
	}

	return *s
}

func flagsSummary(f *genericclioptions.ConfigFlags) map[string]any {
	groups := []string{}
	if f.ImpersonateGroup != nil {
		groups = append(groups, *f.ImpersonateGroup...)
	}
	insecure := false
	if f.Insecure != nil {
		insecure = *f.Insecure
	}

	return map[string]any{
		"kubeconfig": derefS(f.KubeConfig), "context": derefS(f.Context), "cluster": derefS(f.ClusterName),
		"user": derefS(f.AuthInfoName), "namespace": derefS(f.Namespace), "as": derefS(f.Impersonate),
		"asGroups": groups, "asUID": derefS(f.ImpersonateUID), "insecure": insecure,
		"certificateAuthority": derefS(f.CAFile), "clientKey": derefS(f.KeyFile),
		"clientCertificate": derefS(f.CertFile), "token": derefS(f.BearerToken), "requestTimeout": derefS(f.Timeout),
	}
}

func snapshot(cfg *client.Config, probes, files []string) map[string]any {
	s := map[string]any{
		"flags":                   flagsSummary(cfg.Flags()),
		"callTimeout":             int64(cfg.CallTimeout()),
		"currentContextName":      mkRes(cfg.CurrentContextName()),
		"currentClusterName":      mkRes(cfg.CurrentClusterName()),
		"currentUserName":         mkRes(cfg.CurrentUserName()),
		"currentNamespaceName":    mkRes(cfg.CurrentNamespaceName()),
		"currentContextNamespace": mkRes(cfg.CurrentContextNamespace()),
		"currentGroupNames":       mkRes(cfg.CurrentGroupNames()),
		"impersonateGroups":       mkRes(cfg.ImpersonateGroups()),
		"impersonateUser":         mkRes(cfg.ImpersonateUser()),
	}
	ct, err := cfg.CurrentContext()
	s["currentContext"] = mkRes(ctxSummary(ct), err)

	cc, err := cfg.Contexts()
	var ccs map[string]any
	if cc != nil {
		ccs = make(map[string]any, len(cc))
		for k, v := range cc {
			ccs[k] = ctxSummary(v)
		}
	}
	s["contexts"] = mkRes(ccs, err)

	nn, err := cfg.ContextNames()
	var names []string
	if nn != nil {
		names = make([]string, 0, len(nn))
		for k := range nn {
			names = append(names, k)
		}
		slices.Sort(names)
	}
	s["contextNames"] = mkRes(names, err)

	gc := make(map[string]res, len(probes))
	for _, p := range probes {
		c, e := cfg.GetContext(p)
		gc[p] = mkRes(ctxSummary(c), e)
	}
	s["getContext"] = gc

	if raw, e := cfg.RawConfig(); e != nil {
		s["rawConfig"] = mkRes(nil, e)
	} else {
		s["rawConfig"] = mkRes(rawSummary(&raw), nil)
	}
	rc, err := cfg.RESTConfig()
	var rs any
	if rc != nil {
		rs = restSummary(rc)
	}
	s["rest"] = mkRes(rs, err)
	if acc, e := cfg.ConfigAccess(); e == nil {
		s["defaultFilename"] = acc.GetDefaultFilename()
	}
	ff := make(map[string]res, len(files))
	for _, p := range files {
		c, e := clientcmd.LoadFromFile(p)
		if e != nil {
			ff[p] = mkRes(nil, e)
			continue
		}
		ff[p] = mkRes(rawSummary(c), nil)
	}
	s["files"] = ff

	return s
}

func ctxSummary(c *api.Context) any {
	if c == nil {
		return nil
	}

	return map[string]any{"cluster": c.Cluster, "user": c.AuthInfo, "namespace": c.Namespace}
}

func clusterSummary(v *api.Cluster) map[string]any {
	return map[string]any{
		"server": v.Server, "insecure": v.InsecureSkipTLSVerify, "certificateAuthority": v.CertificateAuthority,
		"hasCAData": len(v.CertificateAuthorityData) > 0, "tlsServerName": v.TLSServerName, "proxyURL": v.ProxyURL,
		"disableCompression": v.DisableCompression,
	}
}

func execSummary(e *api.ExecConfig) any {
	if e == nil {
		return nil
	}

	return map[string]any{"apiVersion": e.APIVersion, "command": e.Command, "interactiveMode": string(e.InteractiveMode)}
}

func userSummary(v *api.AuthInfo) map[string]any {
	var ap string
	if v.AuthProvider != nil {
		ap = v.AuthProvider.Name
	}

	return map[string]any{
		"clientCertificate": v.ClientCertificate, "clientKey": v.ClientKey,
		"hasClientCertificateData": len(v.ClientCertificateData) > 0, "hasClientKeyData": len(v.ClientKeyData) > 0,
		"token": v.Token, "tokenFile": v.TokenFile, "as": v.Impersonate,
		"asGroups": append([]string{}, v.ImpersonateGroups...), "username": v.Username,
		"hasPassword": v.Password != "", "exec": execSummary(v.Exec), "authProvider": ap,
	}
}

func rawSummary(c *api.Config) map[string]any {
	cl := make(map[string]any, len(c.Clusters))
	for k, v := range c.Clusters {
		cl[k] = clusterSummary(v)
	}
	us := make(map[string]any, len(c.AuthInfos))
	for k, v := range c.AuthInfos {
		us[k] = userSummary(v)
	}
	cc := make(map[string]any, len(c.Contexts))
	for k, v := range c.Contexts {
		cc[k] = ctxSummary(v)
	}

	return map[string]any{"currentContext": c.CurrentContext, "clusters": cl, "users": us, "contexts": cc}
}

func restSummary(rc *rest.Config) map[string]any {
	var ap string
	if rc.AuthProvider != nil {
		ap = rc.AuthProvider.Name
	}

	return map[string]any{
		"host": rc.Host, "userAgent": rc.UserAgent, "timeout": int64(rc.Timeout), "qps": rc.QPS, "burst": rc.Burst,
		"insecure": rc.Insecure, "serverName": rc.ServerName, "caFile": rc.CAFile, "hasCAData": len(rc.CAData) > 0,
		"certFile": rc.CertFile, "keyFile": rc.KeyFile, "hasCertData": len(rc.CertData) > 0,
		"hasKeyData": len(rc.KeyData) > 0, "bearerToken": rc.BearerToken, "bearerTokenFile": rc.BearerTokenFile,
		"username": rc.Username, "hasPassword": rc.Password != "",
		"impersonate": map[string]any{
			"user": rc.Impersonate.UserName, "uid": rc.Impersonate.UID,
			"groups": append([]string{}, rc.Impersonate.Groups...),
		},
		"exec": execSummary(rc.ExecProvider), "authProvider": ap, "disableCompression": rc.DisableCompression,
		"hasProxy": rc.Proxy != nil,
	}
}

// ----------------------------------------------------------------------------
// kube-gvr

type crdIn struct {
	Group    string `json:"group"`
	Kind     string `json:"kind"`
	Plural   string `json:"plural"`
	Versions []struct {
		Name       string `json:"name"`
		Served     bool   `json:"served"`
		Deprecated bool   `json:"deprecated"`
	} `json:"versions"`
}

type kubeGVRCorpus struct {
	GVRs     []string    `json:"gvrs"`
	Subs     []string    `json:"subresources"`
	FQNNames []string    `json:"fqnNames"`
	GVAndR   [][2]string `json:"gvAndR"`
	FromMeta [][3]string `json:"fromMeta"`
	CRDs     []crdIn     `json:"crds"`
	Natural  []string    `json:"natural"`
}

func gvrFields(g *client.GVR) map[string]any {
	gv, gvr, gvk, gr := g.GV(), g.GVR(), g.GVK(), g.GR()

	return map[string]any{
		"string": g.String(), "g": g.G(), "v": g.V(), "r": g.R(), "sr": g.SubResource(),
		"gvSub": g.GVSub(), "asResourceName": g.AsResourceName(),
		"gv":       map[string]string{"group": gv.Group, "version": gv.Version},
		"gvr":      map[string]string{"group": gvr.Group, "version": gvr.Version, "resource": gvr.Resource},
		"gvk":      map[string]string{"group": gvk.Group, "version": gvk.Version, "kind": gvk.Kind},
		"gr":       map[string]string{"group": gr.Group, "resource": gr.Resource},
		"isK8sRes": g.IsK8sRes(), "isAlias": g.IsAlias(), "isDecodable": g.IsDecodable(),
	}
}

func kubeGVRDomain(corpus, out string) error {
	var in kubeGVRCorpus
	if err := readJSON(filepath.Join(corpus, "kube-gvr.json"), &in); err != nil {
		return err
	}

	gg := make([]map[string]any, 0, len(in.GVRs))
	for _, s := range in.GVRs {
		g := client.NewGVR(s)
		m := gvrFields(g)
		m["in"] = s
		fqn := make(map[string]string, len(in.FQNNames))
		for _, n := range in.FQNNames {
			fqn[n] = g.FQN(n)
		}
		m["fqn"] = fqn
		ws := make(map[string]any, len(in.Subs))
		for _, sub := range in.Subs {
			ws[sub] = gvrFields(g.WithSubResource(sub))
		}
		m["withSub"] = ws
		gg = append(gg, m)
	}
	if err := writeJSON(filepath.Join(out, "gvrs.json"), gg); err != nil {
		return err
	}

	type built struct {
		In  []string       `json:"in"`
		Out map[string]any `json:"out"`
	}
	bb := make([]built, 0, len(in.GVAndR)+len(in.FromMeta))
	for _, p := range in.GVAndR {
		bb = append(bb, built{In: []string{"gvAndR", p[0], p[1]}, Out: gvrFields(client.FromGVAndR(p[0], p[1]))})
	}
	for _, t := range in.FromMeta {
		g := client.NewGVRFromMeta(&metav1.APIResource{Group: t[0], Version: t[1], Name: t[2]})
		bb = append(bb, built{In: []string{"fromMeta", t[0], t[1], t[2]}, Out: gvrFields(g)})
	}
	if err := writeJSON(filepath.Join(out, "builders.json"), bb); err != nil {
		return err
	}
	if err := writeJSON(filepath.Join(out, "crds.json"), kubeCRDs(in.CRDs)); err != nil {
		return err
	}

	return writeJSON(filepath.Join(out, "natural.json"), kubeNatural(in.Natural))
}

type crdOut struct {
	Name     string            `json:"name"`
	Versions map[string]string `json:"versions"`
}

func kubeCRDs(in []crdIn) []crdOut {
	cc := make([]crdOut, 0, len(in))
	for _, c := range in {
		crd := apiext.CustomResourceDefinition{}
		crd.Spec.Group = c.Group
		crd.Spec.Names.Kind = c.Kind
		crd.Spec.Names.Plural = c.Plural
		for _, v := range c.Versions {
			crd.Spec.Versions = append(crd.Spec.Versions, apiext.CustomResourceDefinitionVersion{
				Name: v.Name, Served: v.Served, Deprecated: v.Deprecated,
			})
		}
		vv := make(map[string]string)
		for g, v := range client.NewGVRFromCRD(&crd) {
			vv[g.String()] = v.Name
		}
		cc = append(cc, crdOut{Name: c.Plural + "." + c.Group, Versions: vv})
	}

	return cc
}

// kubeNatural donne l'ordre trié (stable) et la matrice de comparaison du tri naturel.
func kubeNatural(in []string) map[string]any {
	sorted := slices.Clone(in)
	slices.SortStableFunc(sorted, sortorder.NaturalCompare)
	mat := make([][]int, len(in))
	for i, a := range in {
		mat[i] = make([]int, len(in))
		for j, b := range in {
			switch {
			case sortorder.NaturalLess(a, b):
				mat[i][j] = -1
			case sortorder.NaturalLess(b, a):
				mat[i][j] = 1
			}
		}
	}

	return map[string]any{"in": in, "sorted": sorted, "less": mat}
}

// ----------------------------------------------------------------------------
// kube-ns

type canIn struct {
	Verbs []string `json:"verbs"`
	V     string   `json:"v"`
}

type kubeNSCorpus struct {
	Namespaces []string    `json:"namespaces"`
	Paths      []string    `json:"paths"`
	FQN        [][2]string `json:"fqn"`
	Can        []canIn     `json:"can"`
}

func kubeNSDomain(corpus, out string) error {
	var in kubeNSCorpus
	if err := readJSON(filepath.Join(corpus, "kube-ns.json"), &in); err != nil {
		return err
	}
	nn := make([]map[string]any, 0, len(in.Namespaces))
	for _, ns := range in.Namespaces {
		nn = append(nn, map[string]any{
			"ns": ns, "isClusterWide": client.IsClusterWide(ns), "print": client.PrintNamespace(ns),
			"cleanse": client.CleanseNamespace(ns), "isAllNamespace": client.IsAllNamespace(ns),
			"isAllNamespaces": client.IsAllNamespaces(ns), "isNamespaced": client.IsNamespaced(ns),
			"isClusterScoped": client.IsClusterScoped(ns),
		})
	}
	pp := make([][3]string, 0, len(in.Paths))
	for _, p := range in.Paths {
		ns, n := client.Namespaced(p)
		pp = append(pp, [3]string{p, ns, n})
	}
	ff := make([]map[string]string, 0, len(in.FQN))
	for _, p := range in.FQN {
		ff = append(ff, map[string]string{
			"ns": p[0], "n": p[1], "fqn": client.FQN(p[0], p[1]),
			"metaFqn": client.MetaFQN(&metav1.ObjectMeta{Namespace: p[0], Name: p[1]}),
		})
	}
	type canOut struct {
		Verbs []string `json:"verbs"`
		V     string   `json:"v"`
		Can   bool     `json:"can"`
	}
	co := make([]canOut, 0, len(in.Can))
	for _, c := range in.Can {
		co = append(co, canOut{Verbs: c.Verbs, V: c.V, Can: client.Can(c.Verbs, c.V)})
	}

	return writeJSON(filepath.Join(out, "helpers.json"), map[string]any{
		"namespaces": nn, "namespaced": pp, "fqn": ff, "can": co,
	})
}
