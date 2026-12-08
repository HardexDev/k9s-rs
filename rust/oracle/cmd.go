package main

import (
	"path/filepath"

	"github.com/derailed/k9s/internal/view/cmd"
)

// Domaine cmd : l'interpréteur de la barre `:` (internal/view/cmd).

type cmdCorpus struct {
	Lines    []string    `json:"lines"`
	SwitchNS []string    `json:"switchNS"`
	Merges   [][2]string `json:"merges"`
	Amends   [][2]string `json:"amends"`
	Resets   [][3]string `json:"resets"`
	Suggest  struct {
		Namespaces []string `json:"namespaces"`
		Contexts   []string `json:"contexts"`
		Commands   []string `json:"commands"`
	} `json:"suggest"`
	ToLabels []string `json:"toLabels"`
}

type cmdState struct {
	Cmd        string          `json:"cmd"`
	Args       string          `json:"args"`
	Line       string          `json:"line"`
	IsBlank    bool            `json:"isBlank"`
	HasNS      bool            `json:"hasNS"`
	NS         Opt             `json:"ns"`
	Filter     Opt             `json:"filter"`
	Fuzzy      Opt             `json:"fuzzy"`
	HasContext Opt             `json:"hasContext"`
	Context    Opt             `json:"context"`
	Dir        Opt             `json:"dir"`
	Cow        Opt             `json:"cow"`
	RBAC       [3]any          `json:"rbac"`
	Xray       [3]any          `json:"xray"`
	Labels     selector        `json:"labels"`
	Is         map[string]bool `json:"is"`
	Aliases    []string        `json:"aliases"`
}

type selector struct {
	Selector string `json:"selector"`
	Error    string `json:"error"`
}

func stateOf(p *cmd.Interpreter) cmdState {
	s := cmdState{
		Cmd:     p.Cmd(),
		Args:    p.Args(),
		Line:    p.GetLine(),
		IsBlank: p.IsBlank(),
		HasNS:   p.HasNS(),
		Aliases: p.Aliases(),
		Is: map[string]bool{
			"cow": p.IsCowCmd(), "help": p.IsHelpCmd(), "bail": p.IsBailCmd(), "alias": p.IsAliasCmd(),
			"xray": p.IsXrayCmd(), "context": p.IsContextCmd(), "namespace": p.IsNamespaceCmd(),
			"dir": p.IsDirCmd(), "rbac": p.IsRBACCmd(),
		},
	}
	s.NS = opt(p.NSArg())
	s.Filter = opt(p.FilterArg())
	s.Fuzzy = opt(p.FuzzyArg())
	s.HasContext = opt(p.HasContext())
	s.Context = opt(p.ContextArg())
	s.Dir = opt(p.DirArg())
	s.Cow = opt(p.CowArg())
	sub, verb, ok := p.RBACArgs()
	s.RBAC = [3]any{sub, verb, ok}
	c, ns, ok := p.XrayArgs()
	s.Xray = [3]any{c, ns, ok}
	if sel, err := p.LabelsSelector(); err != nil {
		s.Labels.Error = err.Error()
	} else {
		s.Labels.Selector = sel.String()
	}
	if s.Aliases == nil {
		s.Aliases = []string{}
	}
	return s
}

func init() {
	register("cmd", func(corpus, out string) error {
		var in cmdCorpus
		if err := readJSON(filepath.Join(corpus, "cmd.json"), &in); err != nil {
			return err
		}

		type lineCase struct {
			Line     string              `json:"line"`
			State    cmdState            `json:"state"`
			SwitchNS map[string]cmdState `json:"switchNS"`
			ClearNS  cmdState            `json:"clearNS"`
		}
		lines := make([]lineCase, 0, len(in.Lines))
		for _, l := range in.Lines {
			c := lineCase{Line: l, State: stateOf(cmd.NewInterpreter(l)), SwitchNS: map[string]cmdState{}}
			for _, ns := range in.SwitchNS {
				p := cmd.NewInterpreter(l)
				p.SwitchNS(ns)
				c.SwitchNS[ns] = stateOf(p)
			}
			p := cmd.NewInterpreter(l)
			p.ClearNS()
			c.ClearNS = stateOf(p)
			lines = append(lines, c)
		}

		type pairCase struct {
			A     string   `json:"a"`
			B     string   `json:"b"`
			State cmdState `json:"state"`
		}
		var merges, amends []pairCase
		for _, m := range in.Merges {
			p := cmd.NewInterpreter(m[0])
			p.Merge(cmd.NewInterpreter(m[1]))
			merges = append(merges, pairCase{A: m[0], B: m[1], State: stateOf(p)})
		}
		for _, m := range in.Amends {
			p := cmd.NewInterpreter(m[0])
			p.Amend(cmd.NewInterpreter(m[1]))
			amends = append(amends, pairCase{A: m[0], B: m[1], State: stateOf(p)})
		}

		type resetCase struct {
			Line    string   `json:"line"`
			NewLine string   `json:"newLine"`
			Alias   string   `json:"alias"`
			State   cmdState `json:"state"`
		}
		var resets []resetCase
		for _, r := range in.Resets {
			p := cmd.NewInterpreter(r[0], "init-alias")
			p.Reset(r[1], r[2])
			resets = append(resets, resetCase{Line: r[0], NewLine: r[1], Alias: r[2], State: stateOf(p)})
		}

		nss := make(map[string]struct{}, len(in.Suggest.Namespaces))
		for _, n := range in.Suggest.Namespaces {
			nss[n] = struct{}{}
		}
		type suggestCase struct {
			Command     string   `json:"command"`
			Suggestions []string `json:"suggestions"`
		}
		var suggests []suggestCase
		for _, c := range in.Suggest.Commands {
			ss := cmd.SuggestSubCommand(c, nss, in.Suggest.Contexts)
			if ss == nil {
				ss = []string{}
			}
			suggests = append(suggests, suggestCase{Command: c, Suggestions: ss})
		}

		type labelsCase struct {
			In  string            `json:"in"`
			Out map[string]string `json:"out"`
		}
		var labels []labelsCase
		for _, s := range in.ToLabels {
			labels = append(labels, labelsCase{In: s, Out: cmd.ToLabels(s)})
		}

		files := map[string]any{
			"lines.json":    lines,
			"merges.json":   merges,
			"amends.json":   amends,
			"resets.json":   resets,
			"suggests.json": map[string]any{"namespaces": in.Suggest.Namespaces, "contexts": in.Suggest.Contexts, "cases": suggests},
			"tolabels.json": labels,
		}
		for name, v := range files {
			if err := writeJSON(filepath.Join(out, name), v); err != nil {
				return err
			}
		}
		return nil
	})
}
