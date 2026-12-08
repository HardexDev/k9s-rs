// Oracle du port Rust (ADR-010) : fait passer des entrées connues dans le code Go de k9s v0.60
// et écrit les sorties attendues en JSON. Les tests Rust lisent ces goldens.
//
//	go run ./rust/oracle -out rust/goldens [domaine...]
//
// Chaque domaine (cmd, env, config, kube…) vit dans son propre fichier et s'enregistre avec register.
package main

import (
	"encoding/json"
	"flag"
	"fmt"
	"os"
	"path/filepath"
	"slices"
)

type domain func(corpus, outDir string) error

var domains = map[string]domain{}

func register(name string, fn domain) { domains[name] = fn }

func main() {
	out := flag.String("out", "rust/goldens", "dossier de sortie des goldens")
	corpus := flag.String("corpus", "rust/oracle/corpus", "dossier des entrées")
	flag.Parse()

	names := flag.Args()
	if len(names) == 0 {
		for n := range domains {
			names = append(names, n)
		}
		slices.Sort(names)
	}
	for _, n := range names {
		fn, ok := domains[n]
		if !ok {
			fmt.Fprintf(os.Stderr, "domaine inconnu : %s\n", n)
			os.Exit(2)
		}
		dir := filepath.Join(*out, n)
		if err := os.MkdirAll(dir, 0o755); err != nil {
			fail(err)
		}
		if err := fn(*corpus, dir); err != nil {
			fail(fmt.Errorf("%s: %w", n, err))
		}
		fmt.Printf("ok %s\n", n)
	}
}

func fail(err error) {
	fmt.Fprintln(os.Stderr, err)
	os.Exit(1)
}

// writeJSON écrit v en JSON indenté ; les clés de map sortent triées, donc le fichier est stable.
func writeJSON(path string, v any) error {
	b, err := json.MarshalIndent(v, "", "  ")
	if err != nil {
		return err
	}
	return os.WriteFile(path, append(b, '\n'), 0o644)
}

// readJSON lit un fichier du corpus.
func readJSON(path string, v any) error {
	b, err := os.ReadFile(path)
	if err != nil {
		return err
	}
	return json.Unmarshal(b, v)
}

// Opt est une valeur optionnelle à la Go (valeur, ok), écrite en JSON comme {"v": …, "ok": …}.
type Opt struct {
	V  string `json:"v"`
	OK bool   `json:"ok"`
}

func opt(v string, ok bool) Opt { return Opt{V: v, OK: ok} }
