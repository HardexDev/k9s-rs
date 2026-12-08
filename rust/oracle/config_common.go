package main

// Outils communs aux domaines config-* (internal/config).

import (
	"fmt"
	"maps"
	"net/http"
	"net/url"
	"os"
	"os/user"
	"path/filepath"
	"sort"
	"strings"

	"github.com/adrg/xdg"
	"github.com/derailed/k9s/internal/config"
	"gopkg.in/yaml.v3"
	"k8s.io/client-go/tools/clientcmd/api"
)

// Variables d'environnement que les domaines config-* manipulent. Elles sont toutes vidées
// avant chaque cas : l'oracle ne lit jamais la vraie config de l'utilisateur.
var configEnvVars = []string{
	"HOME", "TMPDIR", "K9S_CONFIG_DIR", "K9S_LOGS_DIR", "K9S_DEFAULT_PF_ADDRESS",
	"K9S_FEATURE_GATE_NODE_SHELL", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME",
	"XDG_CACHE_HOME", "XDG_DATA_DIRS", "XDG_CONFIG_DIRS", "XDG_RUNTIME_DIR", "XDG_BIN_HOME",
}

// defaultGPUVendors est la copie des vendeurs GPU par défaut, prise avant tout chargement :
// config.Merge écrit dans la map globale config.KnownGPUVendors.
var defaultGPUVendors = maps.Clone(config.KnownGPUVendors)

// sandbox prépare un dossier racine temporaire, vide l'environnement, applique env (où "$ROOT"
// est remplacé par la racine), recharge xdg et appelle fn. Il restaure ensuite l'environnement.
func sandbox(env map[string]string, fn func(root string) error) error {
	root, err := os.MkdirTemp("", "k9s-oracle-")
	if err != nil {
		return err
	}
	defer os.RemoveAll(root)
	root, err = filepath.EvalSymlinks(root)
	if err != nil {
		return err
	}

	saved := map[string]*string{}
	for _, k := range configEnvVars {
		if v, ok := os.LookupEnv(k); ok {
			saved[k] = &v
		} else {
			saved[k] = nil
		}
		_ = os.Unsetenv(k)
	}
	defer func() {
		for k, v := range saved {
			if v == nil {
				_ = os.Unsetenv(k)
			} else {
				_ = os.Setenv(k, *v)
			}
		}
		xdg.Reload()
	}()
	// Valeurs par défaut sûres : HOME et TMPDIR dans la racine.
	_ = os.Setenv("HOME", filepath.Join(root, "home"))
	_ = os.Setenv("TMPDIR", filepath.Join(root, "tmp"))
	for k, v := range env {
		_ = os.Setenv(k, strings.ReplaceAll(v, "$ROOT", root))
	}
	xdg.Reload()
	config.KnownGPUVendors = maps.Clone(defaultGPUVendors)

	return fn(root)
}

// scrubber remplace la racine temporaire et le nom d'utilisateur par des marqueurs stables.
func scrubber(root string) func(string) string {
	name := ""
	if u, err := user.Current(); err == nil {
		name = u.Username
	}
	return func(s string) string {
		s = strings.ReplaceAll(s, root, "$ROOT")
		if name != "" {
			s = strings.ReplaceAll(s, "/"+name+"/", "/$USER/")
		}
		return s
	}
}

// canon donne la forme canonique d'une valeur : yaml.Marshal puis yaml.Unmarshal dans un any
// (ADR-018). Les tests Rust produisent la même forme depuis leurs structs.
func canon(v any) (any, error) {
	bb, err := yaml.Marshal(v)
	if err != nil {
		return nil, err
	}
	var out any
	if err := yaml.Unmarshal(bb, &out); err != nil {
		return nil, err
	}
	return out, nil
}

func mustCanon(v any) any {
	c, err := canon(v)
	if err != nil {
		return map[string]any{"canonError": err.Error()}
	}
	return c
}

// scrubValue applique s à toutes les chaînes d'une valeur canonique.
func scrubValue(v any, s func(string) string) any {
	switch t := v.(type) {
	case string:
		return s(t)
	case []any:
		out := make([]any, len(t))
		for i, e := range t {
			out[i] = scrubValue(e, s)
		}
		return out
	case map[string]any:
		out := make(map[string]any, len(t))
		for k, e := range t {
			out[k] = scrubValue(e, s)
		}
		return out
	default:
		return v
	}
}

// errText renvoie le texte d'une erreur, ou "" sans erreur.
func errText(err error) string {
	if err == nil {
		return ""
	}
	return err.Error()
}

// kubeCtx décrit un contexte kubeconfig dans le corpus.
type kubeCtx struct {
	Cluster   string `json:"cluster"`
	Namespace string `json:"namespace"`
}

// fakeKube implémente data.KubeSettings à partir du corpus.
type fakeKube struct {
	current string
	cts     map[string]kubeCtx
	proxies *[]string
}

func newFakeKube(current string, cts map[string]kubeCtx) *fakeKube {
	return &fakeKube{current: current, cts: cts, proxies: &[]string{}}
}

func (f *fakeKube) CurrentContextName() (string, error) { return f.current, nil }
func (f *fakeKube) CurrentClusterName() (string, error) {
	ct, err := f.GetContext(f.current)
	if err != nil {
		return "", err
	}
	return ct.Cluster, nil
}
func (*fakeKube) CurrentNamespaceName() (string, error) { return "default", nil }
func (f *fakeKube) ContextNames() (map[string]struct{}, error) {
	mm := map[string]struct{}{}
	for k := range f.cts {
		mm[k] = struct{}{}
	}
	return mm, nil
}
func (f *fakeKube) CurrentContext() (*api.Context, error) { return f.GetContext(f.current) }
func (f *fakeKube) GetContext(n string) (*api.Context, error) {
	ct, ok := f.cts[n]
	if !ok {
		return nil, fmt.Errorf("no context found for: %q", n)
	}
	return &api.Context{Cluster: ct.Cluster, Namespace: ct.Namespace}, nil
}
func (f *fakeKube) SetProxy(p func(*http.Request) (*url.URL, error)) {
	u, err := p(nil)
	if err != nil {
		*f.proxies = append(*f.proxies, "error: "+err.Error())
		return
	}
	*f.proxies = append(*f.proxies, u.String())
}

// userSegment remplace le nom d'utilisateur, quand c'est un segment du chemin relatif, par "$USER".
func userSegment(rel string) string {
	u, err := user.Current()
	if err != nil {
		return rel
	}
	segs := strings.Split(rel, "/")
	for i, s := range segs {
		if s == u.Username {
			segs[i] = "$USER"
		}
	}
	return strings.Join(segs, "/")
}

// listTree liste les fichiers et dossiers sous root : chemin relatif -> "d0744" ou "f0600:<taille>".
// Le nom d'utilisateur est remplacé par "$USER" dans les chemins ; la taille est celle du
// contenu nettoyé par scrubber.
func listTree(root string) (map[string]string, error) {
	out := map[string]string{}
	scrub := scrubber(root)
	err := filepath.Walk(root, func(p string, fi os.FileInfo, err error) error {
		if err != nil {
			return err
		}
		rel, _ := filepath.Rel(root, p)
		if rel == "." {
			return nil
		}
		rel = userSegment(rel)
		if fi.IsDir() {
			out[rel] = fmt.Sprintf("d%04o", fi.Mode().Perm())
		} else {
			// Taille du contenu nettoyé : elle ne dépend pas de la longueur de la racine.
			bb, err := os.ReadFile(p)
			if err != nil {
				return err
			}
			out[rel] = fmt.Sprintf("f%04o:%d", fi.Mode().Perm(), len(scrub(string(bb))))
		}
		return nil
	})
	return out, err
}

// readTree lit le contenu de tous les fichiers sous root.
func readTree(root string) (map[string]string, error) {
	out := map[string]string{}
	err := filepath.Walk(root, func(p string, fi os.FileInfo, err error) error {
		if err != nil {
			return err
		}
		if fi.IsDir() {
			return nil
		}
		rel, _ := filepath.Rel(root, p)
		bb, err := os.ReadFile(p)
		if err != nil {
			return err
		}
		out[rel] = string(bb)
		return nil
	})
	return out, err
}

// writeFiles écrit des fichiers du corpus sous root (chemins relatifs).
func writeFiles(root string, files map[string]string) error {
	names := make([]string, 0, len(files))
	for k := range files {
		names = append(names, k)
	}
	sort.Strings(names)
	for _, n := range names {
		p := filepath.Join(root, n)
		if err := os.MkdirAll(filepath.Dir(p), 0o755); err != nil {
			return err
		}
		if err := os.WriteFile(p, []byte(files[n]), 0o644); err != nil {
			return err
		}
	}
	return nil
}

// repoFiles liste les fichiers *.yaml d'un dossier du dépôt, triés.
func repoFiles(dir string) ([]string, error) {
	ee, err := os.ReadDir(dir)
	if err != nil {
		return nil, err
	}
	var out []string
	for _, e := range ee {
		if e.IsDir() || filepath.Ext(e.Name()) != ".yaml" {
			continue
		}
		out = append(out, filepath.Join(dir, e.Name()))
	}
	sort.Strings(out)
	return out, nil
}
