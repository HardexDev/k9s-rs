package main

// Domaine config-load : config.yaml (internal/config/config.go, k9s.go) : chargement, fusion,
// drapeaux, Refine (contexte et namespace actifs), validation et sauvegarde.

import (
	"os"
	"path/filepath"
	"sort"
	"strings"

	"github.com/derailed/k9s/internal/client"
	"github.com/derailed/k9s/internal/config"
	"k8s.io/cli-runtime/pkg/genericclioptions"
	"k8s.io/client-go/tools/clientcmd"
	"k8s.io/client-go/tools/clientcmd/api"
)

type loadInput struct {
	Name      string             `json:"name"`
	Env       map[string]string  `json:"env"`
	Files     map[string]string  `json:"files"`
	Current   string             `json:"current"`
	Contexts  map[string]kubeCtx `json:"contexts"`
	Force     bool               `json:"force"`
	Flags     *config.Flags      `json:"flags"`
	KubeFlags *struct {
		Context   *string `json:"context"`
		Namespace *string `json:"namespace"`
		Timeout   *string `json:"timeout"`
	} `json:"kubeFlags"`
	Save bool `json:"save"`
}

// resolveFiles remplace "@repo:<chemin>" par le contenu du fichier du dépôt et "$ROOT" par la racine.
func resolveFiles(files map[string]string, root string) (map[string]string, error) {
	out := map[string]string{}
	for k, v := range files {
		if p, ok := strings.CutPrefix(v, "@repo:"); ok {
			bb, err := os.ReadFile(p)
			if err != nil {
				return nil, err
			}
			v = string(bb)
		}
		out[k] = strings.ReplaceAll(v, "$ROOT", root)
	}
	return out, nil
}

func strFlag(p *string, root string) *string {
	if p == nil {
		return nil
	}
	s := strings.ReplaceAll(*p, "$ROOT", root)
	return &s
}

func init() {
	register("config-load", func(corpus, out string) error {
		var inputs []loadInput
		if err := readJSON(filepath.Join(corpus, "config", "load.json"), &inputs); err != nil {
			return err
		}
		cases := make([]map[string]any, 0, len(inputs))
		for _, in := range inputs {
			c := map[string]any{"name": in.Name}
			env := map[string]string{"K9S_CONFIG_DIR": "$ROOT/cfg", "XDG_DATA_HOME": "$ROOT/xdg-data"}
			for k, v := range in.Env {
				env[k] = v
			}
			if env["K9S_CONFIG_DIR"] == "" {
				delete(env, "K9S_CONFIG_DIR")
			}
			err := sandbox(env, func(root string) error {
				s := scrubber(root)
				files, err := resolveFiles(in.Files, root)
				if err != nil {
					return err
				}
				// Les configs de contexte du corpus vont sous AppContextsDir : "data/clusters/…".
				if err := writeFiles(root, files); err != nil {
					return err
				}
				if err := config.InitLogLoc(); err != nil {
					return err
				}
				if err := config.InitLocs(); err != nil {
					return err
				}
				if strings.HasPrefix(config.AppContextsDir, filepath.Join(root, "cfg")) {
					// Avec K9S_CONFIG_DIR, les contextes sont dans cfg/clusters : on y déplace data/clusters.
					src := filepath.Join(root, "data", "clusters")
					if _, err := os.Stat(src); err == nil {
						_ = os.RemoveAll(config.AppContextsDir)
						if err := os.Rename(src, config.AppContextsDir); err != nil {
							return err
						}
						_ = os.Remove(filepath.Join(root, "data"))
					}
				}
				ks := newFakeKube(in.Current, in.Contexts)
				cfg := config.NewConfig(ks)
				c["loadError"] = s(errText(cfg.Load(config.AppConfigFile, in.Force)))
				c["afterLoad"] = scrubValue(mustCanon(cfg), s)
				c["gpuVendors"] = config.KnownGPUVendors

				var flags *config.Flags
				if in.Flags != nil {
					flags = in.Flags
					flags.ScreenDumpDir = strFlag(flags.ScreenDumpDir, root)
					cfg.K9s.Override(flags)
				}
				c["derived"] = map[string]any{
					"headless":    cfg.K9s.IsHeadless(),
					"logoless":    cfg.K9s.IsLogoless(),
					"crumbsless":  cfg.K9s.IsCrumbsless(),
					"splashless":  cfg.K9s.IsSplashless(),
					"invert":      cfg.K9s.IsInvert(),
					"refreshRate": cfg.K9s.GetRefreshRate(),
					"readOnly":    cfg.IsReadOnly(),
				}
				if in.KubeFlags != nil {
					kc := filepath.Join(root, "kubeconfig")
					raw := api.NewConfig()
					raw.CurrentContext = in.Current
					names := make([]string, 0, len(in.Contexts))
					for n := range in.Contexts {
						names = append(names, n)
					}
					sort.Strings(names)
					for _, n := range names {
						ct := in.Contexts[n]
						raw.Clusters[ct.Cluster] = &api.Cluster{Server: "https://127.0.0.1:1"}
						raw.Contexts[n] = &api.Context{Cluster: ct.Cluster, Namespace: ct.Namespace}
					}
					if err := clientcmd.WriteToFile(*raw, kc); err != nil {
						return err
					}
					kf := genericclioptions.NewConfigFlags(false)
					kf.KubeConfig = &kc
					kf.Context = in.KubeFlags.Context
					kf.Namespace = in.KubeFlags.Namespace
					kf.Timeout = in.KubeFlags.Timeout
					c["refineError"] = s(errText(cfg.Refine(kf, flags, client.NewConfig(kf))))
					c["timeout"] = kf.Timeout
					_ = os.Remove(kc)
				}
				st := map[string]any{}
				st["activeContextName"] = cfg.ActiveContextName()
				st["activeNamespace"] = cfg.ActiveNamespace()
				st["activeView"] = cfg.ActiveView()
				st["favNamespaces"] = cfg.FavNamespaces()
				st["readOnly"] = cfg.IsReadOnly()
				st["logo"] = cfg.K9s.Logo()
				st["contextScreenDumpDir"] = s(cfg.K9s.ContextScreenDumpDir())
				if ct, err := cfg.CurrentContext(); err == nil {
					st["currentContext"] = scrubValue(mustCanon(ct), s)
				} else {
					st["currentContext"] = nil
					st["currentContextError"] = s(errText(err))
				}
				c["state"] = st
				c["afterRefine"] = scrubValue(mustCanon(cfg), s)
				if in.Save {
					c["saveError"] = s(errText(cfg.Save(true)))
				}
				c["proxies"] = *ks.proxies
				tree, err := listTree(root)
				if err != nil {
					return err
				}
				c["tree"] = tree
				contents, err := readTree(root)
				if err != nil {
					return err
				}
				scrubbed := map[string]string{}
				for k, v := range contents {
					scrubbed[userSegment(k)] = s(v)
				}
				c["files"] = scrubbed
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
