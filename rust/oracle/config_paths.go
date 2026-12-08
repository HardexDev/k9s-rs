package main

// Domaine config-paths : emplacements de k9s (internal/config/files.go) selon l'environnement,
// dossiers créés avec leurs droits, et fichiers créés par les fonctions Ensure*.

import (
	"path/filepath"

	"github.com/adrg/xdg"
	"github.com/derailed/k9s/internal/config"
)

type pathsInput struct {
	Name string            `json:"name"`
	Env  map[string]string `json:"env"`
}

// Noms de cluster et de contexte avec les caractères que SanitizeFileName remplace.
const (
	pathsCluster = "arn:aws:eks:us-east-1:123:cluster/fred"
	pathsContext = "ctx/one::two"
)

func init() {
	register("config-paths", func(corpus, out string) error {
		var inputs []pathsInput
		if err := readJSON(filepath.Join(corpus, "config", "paths.json"), &inputs); err != nil {
			return err
		}
		cases := make([]map[string]any, 0, len(inputs))
		for _, in := range inputs {
			c := map[string]any{"name": in.Name, "env": in.Env}
			err := sandbox(in.Env, func(root string) error {
				s := scrubber(root)
				errs := map[string]string{}
				errs["initLogLoc"] = errText(config.InitLogLoc())
				errs["initLocs"] = errText(config.InitLocs())
				tmp, err := config.UserTmpDir()
				errs["userTmpDir"] = errText(err)
				dataDirs := make([]string, 0, len(xdg.DataDirs))
				for _, d := range xdg.DataDirs {
					dataDirs = append(dataDirs, s(d))
				}
				c["locations"] = map[string]any{
					"configDir":      s(config.AppConfigDir),
					"configFile":     s(config.AppConfigFile),
					"hotkeysFile":    s(config.AppHotKeysFile),
					"aliasesFile":    s(config.AppAliasesFile),
					"pluginsFile":    s(config.AppPluginsFile),
					"viewsFile":      s(config.AppViewsFile),
					"jumpsFile":      s(config.AppJumpsFile),
					"skinsDir":       s(config.AppSkinsDir),
					"dumpsDir":       s(config.AppDumpsDir),
					"benchmarksDir":  s(config.AppBenchmarksDir),
					"contextsDir":    s(config.AppContextsDir),
					"logFile":        s(config.AppLogFile),
					"xdgDataHome":    s(xdg.DataHome),
					"xdgConfigHome":  s(xdg.ConfigHome),
					"xdgStateHome":   s(xdg.StateHome),
					"xdgDataDirs":    dataDirs,
					"contextDir":     s(config.AppContextDir(pathsCluster, pathsContext)),
					"contextAliases": s(config.AppContextAliasesFile(pathsCluster, pathsContext)),
					"contextPlugins": s(config.AppContextPluginsFile(pathsCluster, pathsContext)),
					"contextHotkeys": s(config.AppContextHotkeysFile(pathsCluster, pathsContext)),
					"contextConfig":  s(config.AppContextConfig(pathsCluster, pathsContext)),
					"skinStock":      s(config.SkinFileFromName("")),
					"skinFred":       s(config.SkinFileFromName("fred")),
					"userTmpDir":     s(tmp),
				}
				tree, err := listTree(root)
				if err != nil {
					return err
				}
				c["treeInit"] = tree

				ensured := map[string]string{}
				f, err := config.EnsureAliasesCfgFile()
				ensured["aliases"], errs["aliases"] = s(f), errText(err)
				f, err = config.EnsureHotkeysCfgFile()
				ensured["hotkeys"], errs["hotkeys"] = s(f), errText(err)
				f, err = config.EnsureBenchmarksCfgFile(pathsCluster, pathsContext)
				ensured["benchmarksCfg"], errs["benchmarksCfg"] = s(f), errText(err)
				f, err = config.EnsureBenchmarksDir(pathsCluster, pathsContext)
				ensured["benchmarksDir"], errs["benchmarksDir"] = s(f), errText(err)
				f, err = config.DumpsDir(pathsCluster, pathsContext)
				ensured["dumpsDir"], errs["dumpsDir"] = s(f), errText(err)
				c["ensured"] = ensured
				c["errors"] = errs
				tree, err = listTree(root)
				if err != nil {
					return err
				}
				c["treeEnsured"] = tree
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
