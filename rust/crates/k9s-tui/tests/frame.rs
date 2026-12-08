//! Rendu du cadre complet sur `TestBackend`, et machine à états de `update`.
//!
//! Aucun terminal réel, aucune config lue sur disque : skin intégré et données factices.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use k9s_tui::action::{KeyAction, KeyActions};
use k9s_tui::buffer::BufferKind;
use k9s_tui::frame::{self, HEADER_HEIGHT};
use k9s_tui::theme::named;
use k9s_tui::widgets::ClusterInfo;
use k9s_tui::{
    AppState, ChildCommand, ClusterMeta, Cmd, Completion, Effect, FlashLevel, Key, KeyOutcome,
    MenuHint, Msg, Theme, UiFlags, View, update,
};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};
use ratatui::text::Span;

const W: u16 = 120;
const H: u16 = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    Push,
    Back,
    Info,
    Shell,
    Ns,
}

/// Vue factice : écrit son nom et son filtre, réagit à quelques touches.
struct Dummy {
    name: &'static str,
    actions: KeyActions<Act>,
    filter: Rc<RefCell<String>>,
}

impl Dummy {
    fn boxed(name: &'static str, filter: &Rc<RefCell<String>>) -> Box<Self> {
        let actions = [
            (Key::Char('p'), KeyAction::new("Push", Act::Push, true)),
            (Key::Char('b'), KeyAction::new("Back", Act::Back, true)),
            (Key::Char('i'), KeyAction::new("Info", Act::Info, true)),
            (Key::Char('!'), KeyAction::new("Shell", Act::Shell, true)),
            (Key::Ctrl('d'), KeyAction::new("Delete", Act::Info, true)),
            (Key::Char('0'), KeyAction::new("all", Act::Ns, true)),
            (Key::Char('1'), KeyAction::new("default", Act::Ns, true)),
            (Key::Char('x'), KeyAction::new("Hidden", Act::Info, false)),
        ]
        .into_iter()
        .collect();
        Box::new(Self {
            name,
            actions,
            filter: filter.clone(),
        })
    }
}

impl View for Dummy {
    fn name(&self) -> &str {
        self.name
    }
    fn hints(&self) -> Vec<MenuHint> {
        self.actions.hints()
    }
    fn render(&self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        let s = format!("view:{} filter:{}", self.name, self.filter.borrow());
        buf.set_string(area.x, area.y, s, theme.base());
    }
    fn handle_key(&mut self, key: Key) -> KeyOutcome {
        let Some(a) = self.actions.get(key).map(|a| a.action) else {
            return KeyOutcome::Ignored;
        };
        let e = match a {
            Act::Push => Effect::Push(Self::boxed("yaml", &self.filter)),
            Act::Back => Effect::Pop,
            Act::Info => Effect::Flash(FlashLevel::Info, "hello".into()),
            Act::Shell => Effect::Cmd(Cmd::Handover(ChildCommand::new("sh", ["-c", "true"]))),
            Act::Ns => return KeyOutcome::handled(),
        };
        KeyOutcome::Handled(vec![e])
    }
    fn filterable(&self) -> bool {
        true
    }
    fn set_filter(&mut self, filter: &str) {
        filter.clone_into(&mut self.filter.borrow_mut());
    }
}

fn meta(cpu: Option<i64>, mem: Option<i64>) -> ClusterMeta {
    ClusterMeta {
        context: "kind-dev".into(),
        cluster: "kind-dev".into(),
        user: "admin".into(),
        k9s_version: "v0.60.0".into(),
        k9s_latest: None,
        k8s_version: "v1.33.1".into(),
        cpu,
        mem,
    }
}

fn state() -> (AppState, Rc<RefCell<String>>) {
    let filter = Rc::new(RefCell::new(String::new()));
    let mut s = AppState::default();
    s.completion = Completion {
        aliases: ["pods", "po", "deploy", "dp"].map(String::from).to_vec(),
        namespaces: ["default", "kube-system"].map(String::from).into(),
        contexts: vec!["kind-dev".into()],
    };
    s.push_view(Dummy::boxed("pods", &filter));
    (s, filter)
}

fn draw(s: &AppState) -> Buffer {
    let mut t = Terminal::new(TestBackend::new(W, H)).unwrap();
    t.draw(|f| frame::view(s, f)).unwrap();
    t.backend().buffer().clone()
}

/// Le texte d'une rangée ; les cellules masquées par un caractère large sont sautées.
fn row(buf: &Buffer, y: u16) -> String {
    let mut out = String::new();
    let mut skip = 0;
    for x in 0..buf.area.width {
        if skip > 0 {
            skip -= 1;
            continue;
        }
        let sym = buf[(x, y)].symbol();
        skip = Span::raw(sym).width().saturating_sub(1);
        out.push_str(sym);
    }
    out.trim_end().to_owned()
}

fn find(buf: &Buffer, needle: &str) -> (u16, u16) {
    for y in 0..buf.area.height {
        let line: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
        if let Some(i) = line.find(needle) {
            let x = line[..i].chars().count();
            return (u16::try_from(x).unwrap(), y);
        }
    }
    panic!("{needle:?} introuvable");
}

fn keys(s: &mut AppState, text: &str) -> Vec<Cmd> {
    text.chars()
        .flat_map(|c| update(s, Msg::Key(Key::Char(c))))
        .collect()
}

#[test]
fn cadre_complet() {
    let (mut s, _) = state();
    update(&mut s, Msg::ClusterInfo(meta(Some(12), Some(40))));
    update(&mut s, Msg::Flash(FlashLevel::Warn, "careful".into()));
    let b = draw(&s);

    // En-tête : infos cluster à gauche, menu, logo à droite.
    assert_eq!(&row(&b, 0)[..30], " Context: kind-dev [RW]       ");
    assert!(row(&b, 1).starts_with(" Cluster: kind-dev"));
    assert!(row(&b, 3).starts_with(" K9s Rev: v0.60.0"));
    assert!(row(&b, 5).starts_with(" CPU:     12%"));
    assert!(row(&b, 6).starts_with(" MEM:     40%"));
    assert!(row(&b, 0).ends_with(" ____  __ ________"));
    assert!(row(&b, 5).ends_with(r"         \/           \/"));

    // Libellés dans `info.fgColor`, valeurs en gras dans `info.sectionColor`.
    assert_eq!(b[(1, 0)].fg, named("orange"));
    let (x, y) = find(&b, "kind-dev [RW]");
    assert_eq!(b[(x, y)].fg, named("white"));
    assert!(b[(x, y)].modifier.contains(Modifier::BOLD));
    // Logo : orange gras.
    let (x, y) = find(&b, "|____|");
    assert_eq!(b[(x, y)].fg, named("orange"));

    // Contenu sous l'en-tête, puis crumbs et flash en bas.
    assert_eq!(row(&b, HEADER_HEIGHT), "view:pods filter:");
    assert_eq!(row(&b, H - 2), "  <pods>");
    let (x, y) = find(&b, "<pods>");
    assert_eq!(b[(x, y)].bg, named("orange"), "pastille active");
    assert_eq!(b[(x, y)].fg, named("black"));
    let flash = row(&b, H - 1);
    assert!(flash.trim_start().starts_with("😗 careful"), "{flash:?}");
    let (x, y) = find(&b, "careful");
    assert_eq!(b[(x, y)].fg, named("orange"));
    // Fond du corps partout.
    assert_eq!(b[(W - 1, H / 2)].bg, named("black"));
}

#[test]
fn menu_en_colonnes() {
    let (s, _) = state();
    let b = draw(&s);
    // Colonne des namespaces (chiffres) puis colonne des commandes, cadrées sur `<ctrl-d>`.
    let (x0, y0) = find(&b, "<0> all");
    let (x1, y1) = find(&b, "<1> default");
    assert_eq!((x0, y0 + 1), (x1, y1));
    let (xb, yb) = find(&b, "<b>");
    assert_eq!(yb, 0, "les commandes commencent une nouvelle colonne");
    assert!(xb > x0);
    // `Shift-1` contient un chiffre (`menuRX`) : il reste dans la colonne courante.
    let (xs, ys) = find(&b, "<shift-1>");
    assert_eq!((xs, ys), (xb, 4));
    // Tri par description : Back, Delete, Info, Push, Shell ; « Hidden » est masqué.
    let lines: Vec<String> = (0..5).map(|y| row(&b, y)).collect();
    for (y, txt) in [
        "<b>       Back",
        "<ctrl-d>  Delete",
        "<i>       Info",
        "<p>       Push",
        "<shift-1> Shell",
    ]
    .iter()
    .enumerate()
    {
        assert!(lines[y].contains(txt), "{y}: {:?}", lines[y]);
    }
    assert!(!lines.iter().any(|l| l.contains("Hidden")));
    // Couleurs : chiffres en `numKeyColor`, touches en `keyColor`, gras ; description atténuée.
    assert_eq!(b[(x0, y0)].fg, named("fuchsia"));
    assert!(b[(x0, y0)].modifier.contains(Modifier::BOLD));
    assert_eq!(b[(xs, ys)].fg, named("dodgerblue"));
    let (xd, yd) = find(&b, "Shell");
    assert_eq!(b[(xd, yd)].fg, named("white"));
    assert!(b[(xd, yd)].modifier.contains(Modifier::DIM));
}

#[test]
fn barre_de_commande() {
    let (mut s, _) = state();
    s.cmd_history.push("pods");
    assert!(keys(&mut s, ":").is_empty());
    assert!(s.in_cmd_mode());
    // À vide, l'historique est proposé.
    assert_eq!(s.cmd_buff().suggestion(), "pods");

    keys(&mut s, "de");
    assert_eq!(s.cmd_buff().suggestion(), "ploy");
    let b = draw(&s);
    // La barre s'insère sous l'en-tête, cadre `command` (aqua).
    let y = HEADER_HEIGHT;
    assert_eq!(b[(0, y)].symbol(), "┌");
    assert_eq!(b[(0, y)].fg, named("aqua"));
    assert!(
        row(&b, y + 1).starts_with("│ 🐶> deploy"),
        "{:?}",
        row(&b, y + 1)
    );
    let (x, yy) = find(&b, "ploy");
    assert_eq!(b[(x, yy)].fg, named("dodgerblue"), "suggestion");
    // `│`, marge, 🐶 (2 colonnes), `>`, espace, puis le texte saisi en gras.
    assert_eq!(b[(6, y + 1)].symbol(), "d");
    assert!(b[(6, y + 1)].modifier.contains(Modifier::BOLD));
    assert!(!b[(4, y + 1)].modifier.contains(Modifier::BOLD));
    assert_eq!(b[(4, y + 1)].fg, named("cadetblue"), "prompt.fgColor");
    assert_eq!(row(&b, y + 3), "view:pods filter:", "la vue descend");

    // Tab complète, Entrée envoie la commande et ferme la barre.
    update(&mut s, Msg::Key(Key::Tab));
    assert_eq!(s.cmd_buff().text(), "deploy");
    let cmds = update(&mut s, Msg::Key(Key::Enter));
    assert_eq!(cmds, [Cmd::Command("deploy".into())]);
    assert!(!s.in_cmd_mode());

    // `:q` quitte ; Échap ferme sans rien envoyer.
    keys(&mut s, ":q");
    assert_eq!(update(&mut s, Msg::Key(Key::Enter)), [Cmd::Quit]);
    keys(&mut s, ":po");
    assert!(update(&mut s, Msg::Key(Key::Esc)).is_empty());
    assert!(!s.in_cmd_mode());
    // Barre fermée : Entrée part à la vue (ignorée ici).
    assert!(update(&mut s, Msg::Key(Key::Enter)).is_empty());
}

#[test]
fn touches_de_la_barre_avant_la_vue() {
    let (mut s, _) = state();
    keys(&mut s, ":");
    // `p` et `i` sont des actions de la vue, mais la barre les avale.
    keys(&mut s, "pi");
    assert_eq!(s.cmd_buff().text(), "pi");
    assert_eq!(s.stack.len(), 1);
    // Ctrl-U vide la barre ; Ctrl-E (barre ouverte) valide sans basculer l'en-tête.
    update(&mut s, Msg::Key(Key::Ctrl('u')));
    assert!(s.cmd_buff().is_empty());
    update(&mut s, Msg::Key(Key::Ctrl('e')));
    assert!(s.ui.show_header);
    assert!(!s.in_cmd_mode());
}

#[test]
fn filtre() {
    let (mut s, filter) = state();
    s.filter_history.push("nginx");
    keys(&mut s, "/");
    assert_eq!(s.filter_buff().kind(), BufferKind::Filter);
    keys(&mut s, "ng");
    assert_eq!(*filter.borrow(), "ng");
    assert_eq!(s.filter_buff().suggestion(), "inx");
    let b = draw(&s);
    assert_eq!(b[(0, HEADER_HEIGHT)].fg, named("seagreen"));
    assert!(row(&b, HEADER_HEIGHT + 1).starts_with("│ 🐩/ ng"));
    assert_eq!(row(&b, HEADER_HEIGHT + 3), "view:pods filter:ng");

    update(&mut s, Msg::Key(Key::Tab));
    update(&mut s, Msg::Key(Key::Enter));
    assert_eq!(*filter.borrow(), "nginx");
    assert!(!s.in_cmd_mode());
    // Échap sur une barre rouverte efface le filtre.
    keys(&mut s, "/x");
    update(&mut s, Msg::Key(Key::Esc));
    assert_eq!(*filter.borrow(), "");
    s.filter_history.push("redis");
    assert_eq!(s.filter_history.list(), ["nginx", "redis"]);
}

#[test]
fn pile_et_effets() {
    let (mut s, _) = state();
    keys(&mut s, "p");
    assert_eq!(s.stack.crumbs(), ["pods", "yaml"]);
    let b = draw(&s);
    assert_eq!(row(&b, H - 2), "  <pods>   <yaml>");
    let (x, y) = find(&b, "<pods>");
    assert_eq!(b[(x, y)].bg, named("aqua"), "pastille inactive");
    let (x, y) = find(&b, "<yaml>");
    assert_eq!(b[(x, y)].bg, named("orange"));

    keys(&mut s, "b");
    keys(&mut s, "b");
    assert_eq!(s.stack.crumbs(), ["pods"], "la dernière vue reste");

    keys(&mut s, "i");
    assert_eq!(s.flash().message(), Some((FlashLevel::Info, "hello")));
    let cmds = keys(&mut s, "!");
    assert_eq!(
        cmds,
        [Cmd::Handover(ChildCommand::new("sh", ["-c", "true"]))]
    );
}

#[test]
fn ctrl_c() {
    let (mut s, _) = state();
    assert_eq!(update(&mut s, Msg::Key(Key::Ctrl('c'))), [Cmd::Quit]);
    keys(&mut s, ":");
    assert_eq!(update(&mut s, Msg::Key(Key::Ctrl('c'))), [Cmd::Quit]);
    s.ui.no_exit_on_ctrl_c = true;
    assert!(update(&mut s, Msg::Key(Key::Ctrl('c'))).is_empty());
}

#[test]
fn flash_efface_par_les_ticks() {
    let (mut s, _) = state();
    let t0 = Instant::now();
    update(&mut s, Msg::Flash(FlashLevel::Err, "boom".into()));
    update(&mut s, Msg::Tick(t0));
    let b = draw(&s);
    let (x, y) = find(&b, "boom");
    assert_eq!(b[(x, y)].fg, named("orangered"));
    update(&mut s, Msg::Tick(t0 + Duration::from_secs(5)));
    assert!(s.flash().message().is_some());
    update(&mut s, Msg::Tick(t0 + Duration::from_secs(6)));
    assert!(s.flash().message().is_none());
    assert_eq!(row(&draw(&s), H - 1), "");
}

#[test]
fn alerte_cpu_dans_le_logo() {
    let (mut s, _) = state();
    update(&mut s, Msg::Flash(FlashLevel::Info, "keep?".into()));
    update(&mut s, Msg::ClusterInfo(meta(Some(95), Some(10))));
    assert_eq!(
        s.logo_status(),
        Some((FlashLevel::Err, "Critical CPU level!"))
    );
    let b = draw(&s);
    let (x, y) = find(&b, "Critical CPU level!");
    assert_eq!(y, HEADER_HEIGHT - 1, "ligne d'état sous l'art");
    assert_eq!(b[(x, y)].bg, named("red"));
    assert_eq!(b[(x, y)].fg, named("white"));
    let (x, y) = find(&b, "|____|");
    assert_eq!(
        b[(x, y)].fg,
        named("red"),
        "l'art prend la couleur de l'alerte"
    );
    // Variation : 95 → 30 en baisse (vert), 10 → 50 en hausse (rouge).
    update(&mut s, Msg::ClusterInfo(meta(Some(30), Some(50))));
    let b = draw(&s);
    assert!(row(&b, 5).starts_with(" CPU:     30%↓"));
    assert!(row(&b, 6).starts_with(" MEM:     50%↑"));
    let (x, y) = find(&b, "↓");
    assert_eq!(b[(x, y)].fg, named("green"));
    let (x, y) = find(&b, "↑");
    assert_eq!(b[(x, y)].fg, named("red"));
    // Plus d'alerte : logo et flash remis à zéro, comme `ClearStatus(true)`.
    assert_eq!(s.logo_status(), None);
    assert!(s.flash().message().is_none());
}

#[test]
fn sans_metriques() {
    let (mut s, _) = state();
    update(&mut s, Msg::ClusterInfo(meta(None, None)));
    let b = draw(&s);
    assert!(row(&b, 5).starts_with(" CPU:     n/a"));
    let (x, y) = find(&b, "n/a");
    assert_eq!(b[(x, y)].fg, named("orangered"));
}

#[test]
fn sans_en_tete_ni_crumbs() {
    let (mut s, _) = state();
    update(&mut s, Msg::ClusterInfo(meta(Some(12), Some(40))));
    update(&mut s, Msg::Key(Key::Ctrl('e')));
    update(&mut s, Msg::Key(Key::Ctrl('g')));
    assert!(!s.ui.show_header && !s.ui.show_crumbs);
    let b = draw(&s);
    assert_eq!(
        row(&b, 0).trim(),
        "K9s v0.60.0 kind-dev:kind-dev:v1.33.1 12%::40%"
    );
    let (x, y) = find(&b, "K9s");
    assert_eq!(b[(x, y)].fg, named("orange"));
    assert_eq!(row(&b, 1), "view:pods filter:");
    assert_eq!(row(&b, H - 2), "", "pas de crumbs");

    // L'état va à la ligne d'état et s'efface après 5 s.
    let t0 = Instant::now();
    update(&mut s, Msg::Status(FlashLevel::Warn, "slow".into()));
    update(&mut s, Msg::Tick(t0));
    assert_eq!(row(&draw(&s), 0).trim(), "<slow>");
    update(&mut s, Msg::Tick(t0 + Duration::from_secs(5)));
    assert!(row(&draw(&s), 0).trim().starts_with("K9s"));
}

#[test]
fn sans_icones_et_lecture_seule() {
    let flags = UiFlags {
        no_icons: true,
        read_only: true,
        show_logo: false,
        ..UiFlags::default()
    };
    let mut s = AppState::new(Theme::stock(), flags);
    update(&mut s, Msg::ClusterInfo(meta(Some(1), Some(1))));
    update(&mut s, Msg::Flash(FlashLevel::Info, "ok".into()));
    keys(&mut s, ":");
    let b = draw(&s);
    // Sans icônes, pas d'indicateur `[R]`/`[RW]` (`ROIndicator`).
    assert_eq!(row(&b, 0), " Context: kind-dev");
    assert_eq!(ClusterInfo::ro_indicator(true, false), "[R]");
    assert!(!row(&b, 0).contains("____"), "pas de logo");
    assert!(row(&b, HEADER_HEIGHT + 1).starts_with("│  > "));
    // Sans emoji, le flash garde son espace de tête : « ␣ok » centré.
    let flash = row(&b, H - 1);
    assert_eq!(flash.trim(), "ok");
    // Le curseur suit le texte saisi.
    let mut t = Terminal::new(TestBackend::new(W, H)).unwrap();
    keys(&mut s, "po");
    t.draw(|f| frame::view(&s, f)).unwrap();
    t.backend_mut()
        .assert_cursor_position((2 + 3 + 2, HEADER_HEIGHT + 1));
}

#[test]
fn couleurs_par_defaut_du_terminal() {
    let mut styles = k9s_config::styles::Styles::new();
    styles.k9s.body.bg_color = k9s_config::color::Color::new("default");
    let s = AppState::new(Theme::new(styles), UiFlags::default());
    let b = draw(&s);
    assert_eq!(b[(0, 0)].bg, Color::Reset);
}

#[test]
fn boite_d_erreur_par_dessus_tout() {
    let (mut s, _) = state();
    s.flash_mut().info("sous la boîte");
    s.open_dialog(Box::new(k9s_tui::views::ErrorDialog::new("boom")));
    let buf = draw(&s);
    // 120 × 20 : cadre de 44 × 12, centré dans l'écran (pas dans la zone des vues).
    let (x, y) = find(&buf, "<error>");
    assert_eq!(y, 4);
    assert_eq!(buf[(38, y)].symbol(), "┌");
    assert!(x > 38);
    let (_, by) = find(&buf, "< Ruroh? boom >");
    assert_eq!(by, y + 2);
    assert_eq!(
        buf[find(&buf, "Dismiss")].bg,
        named("dodgerblue"),
        "bouton qui a le focus"
    );
    // La boîte prend les touches, sauf Ctrl-C.
    assert!(update(&mut s, Msg::Key(Key::Char(':'))).is_empty());
    assert!(!s.in_cmd_mode());
    assert!(update(&mut s, Msg::Key(Key::Enter)).is_empty());
    assert!(s.dialog().is_none());
}
