package main

import (
	"encoding/json"
	"fmt"
	"io"
	"log/slog"
	"slices"
	"strings"
	"time"

	"github.com/derailed/k9s/internal/model1"
	"github.com/derailed/tcell/v2"
)

// Aides communes aux domaines render-* (internal/model1 et internal/render).
//
// Horloge : render.ToAge lit time.Now, sans point d'injection. Le corpus écrit donc les dates sous la
// forme « $NOW », « $NOW-3h25m » ou « $NOW+1h » ; l'oracle les remplace par une date RFC3339 relative
// à un instant qui tombe pile sur une seconde (voir freshNow), puis rend aussitôt. Les âges affichés
// (« 3h25m ») ne dépendent alors pas du moment de la génération, et les goldens gardent les entrées
// avec leurs « $NOW » non résolus : le test Rust les résout avec une horloge fixe.

const nowTag = "$NOW"

// freshNow attend le début de la seconde suivante et la renvoie. Les dates du corpus sont à la
// seconde près : rendues dans la seconde qui suit, leur âge est la durée écrite plus moins d'une
// seconde, ce que HumanDuration tronque.
func freshNow() time.Time {
	now := time.Now()
	next := now.Truncate(time.Second).Add(time.Second)
	time.Sleep(next.Sub(now) + time.Millisecond)
	return next
}

// nowString résout « $NOW[±durée] » ; les autres chaînes sont rendues telles quelles.
func nowString(s string, now time.Time) (string, error) {
	if !strings.HasPrefix(s, nowTag) {
		return s, nil
	}
	rest := s[len(nowTag):]
	var d time.Duration
	if rest != "" {
		var err error
		if d, err = time.ParseDuration(rest); err != nil {
			return "", fmt.Errorf("date relative %q : %w", s, err)
		}
	}
	return now.Add(d).UTC().Format(time.RFC3339), nil
}

// resolveNow remplace récursivement les chaînes « $NOW… » d'une valeur JSON décodée.
func resolveNow(v any, now time.Time) (any, error) {
	switch x := v.(type) {
	case string:
		return nowString(x, now)
	case []any:
		out := make([]any, len(x))
		for i, e := range x {
			r, err := resolveNow(e, now)
			if err != nil {
				return nil, err
			}
			out[i] = r
		}
		return out, nil
	case map[string]any:
		out := make(map[string]any, len(x))
		for k, e := range x {
			r, err := resolveNow(e, now)
			if err != nil {
				return nil, err
			}
			out[k] = r
		}
		return out, nil
	default:
		return v, nil
	}
}

// resolveRaw résout les dates de raw et renvoie le JSON obtenu.
func resolveRaw(raw json.RawMessage, now time.Time) ([]byte, error) {
	var v any
	if err := json.Unmarshal(raw, &v); err != nil {
		return nil, err
	}
	r, err := resolveNow(v, now)
	if err != nil {
		return nil, err
	}
	return json.Marshal(r)
}

// Couleurs de ligne : model1 les laisse à zéro tant qu'aucun skin n'est chargé. L'oracle leur donne
// des valeurs distinctes pour retrouver le style sémantique (RowStyle côté Rust, ADR-011).
var rowStyles = []struct {
	name string
	c    *tcell.Color
}{
	{"Std", &model1.StdColor},
	{"Added", &model1.AddColor},
	{"Modified", &model1.ModColor},
	{"Pending", &model1.PendingColor},
	{"Error", &model1.ErrColor},
	{"Highlight", &model1.HighlightColor},
	{"Killed", &model1.KillColor},
	{"Completed", &model1.CompletedColor},
}

// paletteBase : les couleurs de ligne prennent des indices de palette au-delà des couleurs nommées
// de tcell (ColorGreen vaut PaletteColor(2)), pour ne pas confondre un style avec une couleur codée
// en dur par un renderer.
const paletteBase = 1000

func init() {
	// model1 et render journalisent les colonnes absentes et les regex invalides : bruit pour l'oracle.
	slog.SetDefault(slog.New(slog.NewTextHandler(io.Discard, nil)))
	for i, s := range rowStyles {
		*s.c = tcell.PaletteColor(paletteBase + i)
	}
}

// styleName : le nom du style de ligne, ou celui de la couleur tcell codée en dur par le renderer
// (« green » pour tcell.ColorGreen, RowStyle::Named côté Rust).
func styleName(c tcell.Color) string {
	for _, s := range rowStyles {
		if *s.c == c {
			return s.name
		}
	}
	names := make([]string, 0, len(tcell.ColorNames))
	for n := range tcell.ColorNames {
		names = append(names, n)
	}
	slices.Sort(names)
	for _, n := range names {
		if tcell.ColorNames[n] == c {
			return n
		}
	}
	return fmt.Sprintf("?%d", c)
}

// Les genres d'événements de ligne, par leur nom.
var eventKinds = []struct {
	name string
	kind model1.ResEvent
}{
	{"add", model1.EventAdd},
	{"update", model1.EventUpdate},
	{"unchanged", model1.EventUnchanged},
	{"delete", model1.EventDelete},
}

func kindName(k model1.ResEvent) string {
	for _, e := range eventKinds {
		if e.kind == k {
			return e.name
		}
	}
	return fmt.Sprintf("?%d", k)
}

// colorsOf applique un colorer à une ligne pour chaque genre d'événement.
func colorsOf(f model1.ColorerFunc, ns string, h model1.Header, row model1.Row) map[string]string {
	out := make(map[string]string, len(eventKinds))
	for _, e := range eventKinds {
		re := model1.NewRowEvent(e.kind, row)
		out[e.name] = styleName(f(ns, h, &re))
	}
	return out
}

// headerCol est une colonne d'en-tête en JSON, dans les deux sens.
type headerCol struct {
	Name     string `json:"name"`
	Align    int    `json:"align"`
	Wide     bool   `json:"wide"`
	Show     bool   `json:"show"`
	MX       bool   `json:"mx"`
	MXC      bool   `json:"mxc"`
	MXM      bool   `json:"mxm"`
	Time     bool   `json:"time"`
	Capacity bool   `json:"capacity"`
	VS       bool   `json:"vs"`
	Hide     bool   `json:"hide"`
}

func headerJSON(h model1.Header) []headerCol {
	out := make([]headerCol, 0, len(h))
	for _, c := range h {
		out = append(out, headerCol{
			Name: c.Name, Align: c.Align, Wide: c.Wide, Show: c.Show, MX: c.MX, MXC: c.MXC, MXM: c.MXM,
			Time: c.Time, Capacity: c.Capacity, VS: c.VS, Hide: c.Hide,
		})
	}
	return out
}

func headerOf(cc []headerCol) model1.Header {
	h := make(model1.Header, 0, len(cc))
	for _, c := range cc {
		h = append(h, model1.HeaderColumn{Name: c.Name, Attrs: model1.Attrs{
			Align: c.Align, Wide: c.Wide, Show: c.Show, MX: c.MX, MXC: c.MXC, MXM: c.MXM,
			Time: c.Time, Capacity: c.Capacity, VS: c.VS, Hide: c.Hide,
		}})
	}
	return h
}

// rowOut est une ligne rendue. HasAge dit si l'horodatage de tri (Row.Age) est posé ; sa valeur
// dépend de l'horloge et n'est pas écrite.
type rowOut struct {
	ID     string   `json:"id"`
	Fields []string `json:"fields"`
	HasAge bool     `json:"hasAge"`
}

func rowJSON(r model1.Row) rowOut {
	return rowOut{ID: r.ID, Fields: nonNil(r.Fields), HasAge: !r.Age.IsZero()}
}

// renderedRow est le rendu d'un objet : la ligne et ses couleurs, ou l'erreur.
type renderedRow struct {
	Name   string            `json:"name"`
	Row    *rowOut           `json:"row"`
	Colors map[string]string `json:"colors"`
	Error  string            `json:"error"`
}
