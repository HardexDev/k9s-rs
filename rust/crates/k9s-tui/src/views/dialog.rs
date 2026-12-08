//! Boîtes de dialogue (`internal/ui/dialog`) : un formulaire générique dans un cadre modal
//! (`tview.Form` dans un `tview.ModalForm`), une liste modale (`ui.ModalList`), et les
//! dialogues de k9s bâtis dessus.
//!
//! | Go | Ici |
//! |---|---|
//! | `ShowDelete` (`delete.go:31`) | [`DeleteDialog`] |
//! | `ShowError` (`error.go:17`) | [`ErrorDialog`] |
//! | `ShowConfirm` (`confirm.go:69`) | [`ConfirmDialog::new`] |
//! | `ShowConfirmAck` (`confirm.go:16`) | [`ConfirmDialog::ack`] |
//! | `ShowSelection` (`selection.go:14`) | [`SelectionDialog`] |
//!
//! Le formulaire a des champs (liste déroulante, case à cocher, texte) puis des boutons.
//! Tab/Shift-Tab et les flèches passent d'un élément à l'autre (dans un champ texte, Haut et
//! Bas seulement), Entrée ou espace ouvre la liste, coche la case ou presse le bouton, Échap
//! annule (ferme d'abord une liste ouverte).
//!
//! Géométrie de `ModalForm.Draw` : largeur du tiers de l'écran (au moins celle des boutons),
//! texte replié à cette largeur et centré, hauteur `lignes + champs + boutons + 5`, cadre
//! centré dans l'écran. Écart : le repli coupe aux espaces seulement (tview coupe aussi après
//! une ponctuation).

use k9s_kube::Gvr;
use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Clear, Widget};
use unicode_width::UnicodeWidthStr;

use crate::app::Cmd;
use crate::flash::FlashLevel;
use crate::key::Key;
use crate::theme::{Theme, color, named};
use crate::view::{Dialog, Effect};

/// Un champ du formulaire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Field {
    /// `AddDropDown`.
    DropDown {
        /// Libellé.
        label: String,
        /// Choix.
        options: Vec<String>,
        /// Choix courant.
        selected: usize,
    },
    /// `AddCheckbox`.
    Checkbox {
        /// Libellé.
        label: String,
        /// Coché.
        checked: bool,
    },
    /// `AddInputField`.
    Input {
        /// Libellé.
        label: String,
        /// Texte saisi.
        text: String,
        /// Largeur du champ (`fieldWidth`).
        width: usize,
    },
}

impl Field {
    /// `AddInputField(label, text, width, nil, …)`.
    pub fn input(label: impl Into<String>, text: impl Into<String>, width: usize) -> Self {
        Self::Input {
            label: label.into(),
            text: text.into(),
            width,
        }
    }

    fn label(&self) -> &str {
        match self {
            Self::DropDown { label, .. }
            | Self::Checkbox { label, .. }
            | Self::Input { label, .. } => label,
        }
    }

    /// La largeur du champ (`GetFieldWidth`) ; la liste déroulante prend son plus long choix.
    fn width(&self) -> usize {
        match self {
            Self::DropDown { options, .. } => options.iter().map(|o| o.width()).max().unwrap_or(0),
            Self::Checkbox { .. } => 1,
            Self::Input { width, .. } => *width,
        }
    }
}

/// Ce que devient une touche.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormEvent {
    /// Le formulaire reste ouvert.
    Pending,
    /// Bouton pressé (son indice).
    Button(usize),
    /// Échap.
    Cancel,
}

/// Un formulaire : champs puis boutons ; le focus parcourt les deux.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Form {
    /// Les champs.
    pub fields: Vec<Field>,
    /// Les boutons.
    pub buttons: Vec<String>,
    focus: usize,
    /// Liste déroulante ouverte : l'option sous le curseur.
    open: Option<usize>,
}

impl Form {
    /// Un formulaire, focus sur le premier élément.
    #[must_use]
    pub const fn new(fields: Vec<Field>, buttons: Vec<String>) -> Self {
        Self {
            fields,
            buttons,
            focus: 0,
            open: None,
        }
    }

    /// `SetFocus` : indice parmi les champs puis les boutons.
    pub fn set_focus(&mut self, i: usize) {
        self.focus = i.min(self.len().saturating_sub(1));
        self.open = None;
    }

    /// L'élément qui a le focus.
    #[must_use]
    pub const fn focus(&self) -> usize {
        self.focus
    }

    /// Une liste déroulante est ouverte.
    #[must_use]
    pub const fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Le texte du champ `label` (`GetFormItemByLabel(...).GetText()`).
    #[must_use]
    pub fn text(&self, label: &str) -> Option<&str> {
        self.fields.iter().find_map(|f| match f {
            Field::Input { label: l, text, .. } if l == label => Some(text.as_str()),
            _ => None,
        })
    }

    fn len(&self) -> usize {
        self.fields.len() + self.buttons.len()
    }

    fn step(&mut self, forward: bool) {
        let n = self.len();
        if n > 0 {
            self.focus = if forward {
                (self.focus + 1) % n
            } else {
                (self.focus + n - 1) % n
            };
        }
    }

    /// Traite une touche.
    pub fn handle_key(&mut self, key: Key) -> FormEvent {
        if let Some(cur) = self.open {
            let Some(Field::DropDown {
                options, selected, ..
            }) = self.fields.get_mut(self.focus)
            else {
                self.open = None;
                return FormEvent::Pending;
            };
            match key {
                Key::Up | Key::Char('k') => self.open = Some(cur.saturating_sub(1)),
                Key::Down | Key::Char('j') => {
                    self.open = Some((cur + 1).min(options.len().saturating_sub(1)));
                }
                Key::Enter | Key::Char(' ') => {
                    *selected = cur;
                    self.open = None;
                }
                Key::Esc | Key::Tab | Key::BackTab => self.open = None,
                _ => {}
            }
            return FormEvent::Pending;
        }
        if let Some(Field::Input { text, .. }) = self.fields.get_mut(self.focus) {
            // `InputField.InputHandler` : les caractères vont au texte ; Entrée, Tab et Bas
            // finissent la saisie (élément suivant), Shift-Tab et Haut reviennent en arrière.
            match key {
                Key::Char(c) => text.push(c),
                Key::Backspace | Key::Ctrl('h') => {
                    text.pop();
                }
                Key::Ctrl('u') => text.clear(),
                Key::Esc => return FormEvent::Cancel,
                Key::Enter | Key::Tab | Key::Down => self.step(true),
                Key::BackTab | Key::Up => self.step(false),
                _ => {}
            }
            return FormEvent::Pending;
        }
        match key {
            Key::Esc => return FormEvent::Cancel,
            Key::Tab | Key::Right | Key::Down => self.step(true),
            Key::BackTab | Key::Left | Key::Up => self.step(false),
            Key::Enter | Key::Char(' ') => match self.fields.get_mut(self.focus) {
                Some(Field::DropDown { selected, .. }) => self.open = Some(*selected),
                Some(Field::Checkbox { checked, .. }) => *checked = !*checked,
                Some(Field::Input { .. }) => {}
                None => {
                    if key == Key::Enter {
                        return FormEvent::Button(self.focus - self.fields.len());
                    }
                }
            },
            _ => {}
        }
        FormEvent::Pending
    }

    /// Dessine le formulaire dans un cadre modal (`ModalForm.Draw`) centré dans `area` (l'écran).
    pub fn render(&self, area: Rect, buf: &mut Buffer, theme: &Theme, modal: &Modal<'_>) {
        let d = &theme.styles.k9s.dialog;
        // `ModalForm` : fond `Styles.ContrastBackgroundColor`, soit le fond du skin.
        let base = Style::new().bg(theme.bg());
        let label = base.fg(color(&d.label_fg_color));
        let field = base.fg(modal.field_fg.unwrap_or_else(|| color(&d.field_fg_color)));
        let button = Style::new()
            .fg(color(&d.button_fg_color))
            .bg(color(&d.button_bg_color));
        let focused = Style::new()
            .fg(color(&d.button_focus_fg_color))
            .bg(color(&d.button_focus_bg_color));

        // Largeur : tiers de l'écran, au moins celle des boutons ; sans le cadre.
        let buttons_w = self
            .buttons
            .iter()
            .map(|b| b.width() + 4 + 2)
            .sum::<usize>()
            .saturating_sub(2);
        let width = (usize::from(area.width) / 3).max(buttons_w);
        let lines = word_wrap(modal.text, width);
        let height = lines.len() + self.fields.len() + self.buttons.len() + 5;
        let Some((inner, mut y)) = frame(area, buf, theme, modal.title, width + 4, height) else {
            return;
        };
        let text = base.fg(modal.text_fg.unwrap_or_else(|| color(&d.fg_color)));
        for l in &lines {
            if y >= inner.bottom() {
                return;
            }
            print_centered(buf, inner, y, l, text);
            y += 1;
        }
        if !lines.is_empty() {
            y += 1; // `SetBorders(0, 0, 1, …)` : une ligne entre le texte et le formulaire.
        }

        // `Form.Draw` : un champ par ligne, puis les boutons après une ligne vide ; si l'élément
        // qui a le focus sort du cadre, tout remonte d'autant (`offset`).
        let (top, bottom) = (usize::from(y), usize::from(inner.bottom()));
        let at = |row: usize| (top + row, top + row < bottom);
        let n = self.fields.len();
        let focus_row = if self.focus < n { self.focus } else { n + 1 };
        let offset = (top + focus_row + 1).saturating_sub(bottom);
        let row = |r: usize| r.checked_sub(offset).map(at).filter(|(_, ok)| *ok);

        let label_w = self
            .fields
            .iter()
            .map(|f| f.label().width())
            .max()
            .unwrap_or(0)
            + 1;
        let iw = usize::from(inner.width);
        let mut list_at = None;
        for (i, f) in self.fields.iter().enumerate() {
            let Some((yy, _)) = row(i) else { continue };
            let yy = u16::try_from(yy).unwrap_or(u16::MAX);
            buf.set_stringn(inner.x, yy, f.label(), iw, label);
            let vx = inner.x + u16::try_from(label_w).unwrap_or(u16::MAX);
            let fw = f.width().min(iw.saturating_sub(label_w));
            let st = if self.focus == i { focused } else { field };
            let value = match f {
                Field::DropDown {
                    options, selected, ..
                } => {
                    if self.focus == i && self.open.is_some() {
                        list_at = Some((vx, yy + 1, options, fw));
                    }
                    options.get(*selected).cloned().unwrap_or_default()
                }
                Field::Checkbox { checked, .. } => (if *checked { "X" } else { " " }).to_owned(),
                Field::Input { text, .. } => {
                    // Le texte défile pour garder la fin visible.
                    let skip = text.width().saturating_sub(fw.saturating_sub(1));
                    text.chars().skip(skip).collect()
                }
            };
            buf.set_stringn(vx, yy, format!("{value:<fw$}"), fw, st);
        }

        if let Some((yy, _)) = row(n + 1) {
            let yy = u16::try_from(yy).unwrap_or(u16::MAX);
            let total = self
                .buttons
                .iter()
                .map(|b| b.width() + 4 + 1)
                .sum::<usize>()
                .saturating_sub(1);
            let mut x = usize::from(inner.x) + iw.saturating_sub(total) / 2;
            for (i, b) in self.buttons.iter().enumerate() {
                let st = if self.focus == n + i { focused } else { button };
                let w = b.width() + 4;
                let xx = u16::try_from(x).unwrap_or(u16::MAX);
                buf.set_stringn(xx, yy, format!("{b:^w$}"), w, st);
                x += w + 1;
            }
        }

        if let (Some((x, y, options, w)), Some(cur)) = (list_at, self.open) {
            for (j, o) in options.iter().enumerate() {
                let y = y + u16::try_from(j).unwrap_or(0);
                if y >= buf.area.bottom() {
                    break;
                }
                let st = if j == cur { focused } else { base };
                buf.set_stringn(x, y, format!("{o:<w$}"), w, st);
            }
        }
    }
}

/// Le cadre d'un formulaire modal : titre, texte et couleurs.
#[derive(Debug, Clone, Copy)]
pub struct Modal<'a> {
    /// Titre du cadre (`<Delete>`…).
    pub title: &'a str,
    /// Texte au-dessus du formulaire (`SetText`).
    pub text: &'a str,
    /// Couleur du texte (`SetTextColor`) ; `None` : `dialog.fgColor`.
    pub text_fg: Option<Color>,
    /// Couleur des champs (`SetFieldTextColor`) ; `None` : `dialog.fieldFgColor`.
    pub field_fg: Option<Color>,
}

impl<'a> Modal<'a> {
    /// Un cadre aux couleurs du skin.
    #[must_use]
    pub const fn new(title: &'a str, text: &'a str) -> Self {
        Self {
            title,
            text,
            text_fg: None,
            field_fg: None,
        }
    }
}

/// Dessine le cadre modal de `width` × `height` centré dans `area` : bordure, titre en aqua,
/// marge d'une cellule (`SetBorderPadding(1, 1, 1, 1)`). Rend la zone intérieure et sa première
/// ligne, ou `None` s'il n'y a pas la place.
fn frame(
    area: Rect,
    buf: &mut Buffer,
    theme: &Theme,
    title: &str,
    width: usize,
    height: usize,
) -> Option<(Rect, u16)> {
    let w = u16::try_from(width).unwrap_or(u16::MAX).min(area.width);
    let h = u16::try_from(height).unwrap_or(u16::MAX).min(area.height);
    let r = Rect {
        x: area.x + (area.width - w) / 2,
        y: area.y + (area.height - h) / 2,
        width: w,
        height: h,
    };
    Clear.render(r, buf);
    let k = &theme.styles.k9s;
    let base = Style::new().bg(theme.bg());
    Block::bordered()
        .border_style(base.fg(color(&k.frame.border.focus_color)))
        .title(Line::styled(title.to_owned(), base.fg(named("aqua"))))
        .title_alignment(Alignment::Center)
        .style(base)
        .render(r, buf);
    let inner = Rect {
        x: r.x + 2,
        y: r.y + 2,
        width: r.width.saturating_sub(4),
        height: r.height.saturating_sub(4),
    };
    (inner.width > 0 && inner.height > 0).then_some((inner, inner.y))
}

fn print_centered(buf: &mut Buffer, inner: Rect, y: u16, s: &str, st: Style) {
    let iw = usize::from(inner.width);
    let x = inner.x + u16::try_from(iw.saturating_sub(s.width()) / 2).unwrap_or(0);
    buf.set_stringn(x, y, s, iw, st);
}

/// `tview.WordWrap` : coupe aux fins de ligne, puis aux espaces pour tenir dans `width`
/// colonnes (les espaces de la coupure tombent) ; un mot trop long est coupé net.
#[must_use]
pub fn word_wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut out = Vec::new();
    for raw in text.split('\n') {
        let mut line = raw;
        while line.width() > width {
            let mut cut = 0;
            let mut w = 0;
            let mut last_space = None;
            for (i, c) in line.char_indices() {
                let cw = c.to_string().width();
                if w + cw > width {
                    break;
                }
                if c == ' ' {
                    last_space = Some(i);
                }
                w += cw;
                cut = i + c.len_utf8();
            }
            if line[cut..].starts_with(' ') {
                last_space = Some(cut);
            }
            match last_space.filter(|&i| i > 0) {
                Some(i) => {
                    out.push(line[..i].to_owned());
                    line = line[i..].trim_start_matches(' ');
                }
                None => {
                    out.push(line[..cut].to_owned());
                    line = &line[cut..];
                }
            }
        }
        out.push(line.to_owned());
    }
    out
}

/// Les choix de propagation (`propagationOptions`).
pub const PROPAGATIONS: [&str; 4] = ["Background", "Foreground", "Orphan", "None"];

/// Une suppression demandée au contrôleur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeleteRequest {
    /// La ressource.
    pub gvr: Gvr,
    /// Les objets (`ns/nom`, `-/nom`).
    pub paths: Vec<String>,
    /// `PropagationPolicy` ; `None` : celle du serveur.
    pub propagation: Option<String>,
    /// `GracePeriodSeconds` ; `None` : celle de l'objet (`DefaultGrace`).
    pub grace: Option<i64>,
    /// Ctrl-K (`killCmd`) : erreurs sans l'accent grave de `resourceDelete`.
    pub kill: bool,
}

impl DeleteRequest {
    /// Le flash d'annonce (`Delete resource %s %s`, `Delete %d marked %s`).
    #[must_use]
    pub fn announce(&self) -> String {
        match self.paths.as_slice() {
            [one] => format!("Delete resource {} {one}", self.gvr),
            many => format!("Delete {} marked {}", many.len(), self.gvr),
        }
    }

    /// Les effets d'une suppression lancée : annonce, puis commande.
    #[must_use]
    pub fn effects(self) -> Vec<Effect> {
        vec![
            Effect::Flash(FlashLevel::Info, self.announce()),
            Effect::Cmd(Cmd::Delete(Box::new(self))),
        ]
    }
}

/// `ShowDelete` : propagation, force, Annuler / OK ; le focus part sur Annuler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeleteDialog {
    form: Form,
    msg: String,
    gvr: Gvr,
    paths: Vec<String>,
}

impl DeleteDialog {
    /// Titre de la boîte.
    pub const TITLE: &str = "<Delete>";

    /// La confirmation de suppression de `paths` (`deleteCmd`), message déjà formé.
    #[must_use]
    pub fn with_message(gvr: Gvr, paths: Vec<String>, msg: String) -> Self {
        let mut form = Form::new(
            vec![
                Field::DropDown {
                    label: "Propagation:".to_owned(),
                    options: PROPAGATIONS.map(str::to_owned).to_vec(),
                    selected: 0,
                },
                Field::Checkbox {
                    label: "Force:".to_owned(),
                    checked: false,
                },
            ],
            vec!["Cancel".to_owned(), "OK".to_owned()],
        );
        form.set_focus(2);
        Self {
            form,
            msg,
            gvr,
            paths,
        }
    }

    /// La confirmation de suppression de `paths` (`deleteCmd`).
    #[must_use]
    pub fn new(gvr: Gvr, paths: Vec<String>) -> Self {
        let msg = delete_message(&gvr, &paths, 0);
        Self::with_message(gvr, paths, msg)
    }

    /// Le message.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.msg
    }

    /// Le formulaire.
    #[must_use]
    pub const fn form(&self) -> &Form {
        &self.form
    }

    /// La demande que ferait OK.
    #[must_use]
    pub fn request(&self) -> DeleteRequest {
        let (mut propagation, mut force) = (None, false);
        for f in &self.form.fields {
            match f {
                Field::DropDown {
                    options, selected, ..
                } => {
                    propagation = options
                        .get(*selected)
                        .filter(|o| o.as_str() != "None")
                        .cloned();
                }
                Field::Checkbox { checked, .. } => force = *checked,
                Field::Input { .. } => {}
            }
        }
        DeleteRequest {
            gvr: self.gvr.clone(),
            paths: self.paths.clone(),
            propagation,
            // `ForceGrace` : 0 ; sinon `DefaultGrace`.
            grace: force.then_some(0),
            kill: false,
        }
    }
}

/// Le message de `deleteCmd` (`browser.go:502-507`) : un objet, ou `N marked`, et le nombre de
/// marques cachées par le filtre.
#[must_use]
pub fn delete_message(gvr: &Gvr, paths: &[String], hidden: usize) -> String {
    match paths {
        [one] => format!("Delete {} {one}?", gvr.r()),
        many => {
            let mut msg = format!("Delete {} marked {gvr}?", many.len());
            if hidden > 0 {
                msg.push_str(&format!(" ({hidden} currently hidden by filter)"));
            }
            msg
        }
    }
}

impl Dialog for DeleteDialog {
    fn render(&self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        self.form
            .render(area, buf, theme, &Modal::new(Self::TITLE, &self.msg));
    }

    fn handle_key(&mut self, key: Key) -> Option<Vec<Effect>> {
        match self.form.handle_key(key) {
            FormEvent::Pending => None,
            FormEvent::Button(1) => Some(self.request().effects()),
            FormEvent::Button(_) | FormEvent::Cancel => Some(Vec::new()),
        }
    }

    fn title(&self) -> &str {
        Self::TITLE
    }

    fn message(&self) -> &str {
        &self.msg
    }
}

/// La vache de `cowTalk` (`error.go:52`).
const COW: [&str; 5] = [
    r"\   ^__^            ",
    r" \  (oo)\_______    ",
    r"    (__)\       )\/\",
    r"        ||----w |   ",
    r"        ||     ||   ",
];

/// `cowTalk` : le message dans une bulle, puis la vache.
#[must_use]
pub fn cow_talk(says: &str) -> String {
    let mut out = vec![format!(
        "< Ruroh? {} >",
        says.strip_suffix('\n').unwrap_or(says)
    )];
    out.extend(COW.iter().map(|l| (*l).to_owned()));
    out.join("\n")
}

/// `ShowError` : la vache qui parle, un bouton Dismiss ; une erreur de commande `:`
/// (`gotoResource`) et `:cow`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorDialog {
    form: Form,
    text: String,
}

impl ErrorDialog {
    /// Titre de la boîte.
    pub const TITLE: &str = "<error>";

    /// La boîte d'erreur de `msg`.
    #[must_use]
    pub fn new(msg: &str) -> Self {
        Self {
            form: Form::new(Vec::new(), vec!["Dismiss".to_owned()]),
            text: cow_talk(msg),
        }
    }
}

impl Dialog for ErrorDialog {
    fn render(&self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        let modal = Modal {
            text_fg: Some(named("orangered")),
            field_fg: Some(named("indianred")),
            ..Modal::new(Self::TITLE, &self.text)
        };
        self.form.render(area, buf, theme, &modal);
    }

    fn handle_key(&mut self, key: Key) -> Option<Vec<Effect>> {
        match self.form.handle_key(key) {
            FormEvent::Pending => None,
            FormEvent::Button(_) | FormEvent::Cancel => Some(Vec::new()),
        }
    }

    fn title(&self) -> &str {
        Self::TITLE
    }

    fn message(&self) -> &str {
        &self.text
    }
}

/// `ShowConfirm` et `ShowConfirmAck` : Annuler / OK, focus sur le premier élément ; OK applique
/// les effets retenus. Avec `ack`, un champ `Confirm:` doit contenir ce texte pour que OK agisse.
pub struct ConfirmDialog {
    form: Form,
    title: String,
    msg: String,
    ack: Option<String>,
    ok: Option<Vec<Effect>>,
}

impl std::fmt::Debug for ConfirmDialog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConfirmDialog")
            .field("title", &self.title)
            .field("msg", &self.msg)
            .finish_non_exhaustive()
    }
}

impl ConfirmDialog {
    /// `ShowConfirm(title, msg, ack)` : titre `<title>`.
    #[must_use]
    pub fn new(title: &str, msg: &str, ok: Vec<Effect>) -> Self {
        Self {
            form: Form::new(Vec::new(), vec!["Cancel".to_owned(), "OK".to_owned()]),
            title: format!("<{title}>"),
            msg: msg.to_owned(),
            ack: None,
            ok: Some(ok),
        }
    }

    /// `ShowConfirmAck(acceptStr, override=true, …)` : OK n'agit que si le champ `Confirm:`
    /// (30 colonnes) vaut `accept`. Le focus part sur le champ.
    #[must_use]
    pub fn ack(title: &str, msg: &str, accept: &str, ok: Vec<Effect>) -> Self {
        let mut d = Self::new(title, msg, ok);
        d.form.fields.push(Field::input("Confirm:", "", 30));
        d.ack = Some(accept.to_owned());
        d
    }

    /// Le formulaire.
    #[must_use]
    pub const fn form(&self) -> &Form {
        &self.form
    }
}

impl Dialog for ConfirmDialog {
    fn render(&self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        self.form
            .render(area, buf, theme, &Modal::new(&self.title, &self.msg));
    }

    fn handle_key(&mut self, key: Key) -> Option<Vec<Effect>> {
        match self.form.handle_key(key) {
            FormEvent::Pending => None,
            FormEvent::Button(1) => {
                if let Some(want) = &self.ack
                    && self.form.text("Confirm:") != Some(want.as_str())
                {
                    return None;
                }
                Some(self.ok.take().unwrap_or_default())
            }
            FormEvent::Button(_) | FormEvent::Cancel => Some(Vec::new()),
        }
    }

    fn title(&self) -> &str {
        &self.title
    }

    fn message(&self) -> &str {
        &self.msg
    }
}

/// `ShowSelection` (`ui.ModalList`) : une liste, Entrée ou espace choisit, Échap ferme sans rien
/// faire (`action(-1)`, ignoré par l'appelant).
pub struct SelectionDialog {
    title: String,
    options: Vec<(String, Vec<Effect>)>,
    cursor: usize,
}

impl std::fmt::Debug for SelectionDialog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SelectionDialog")
            .field("title", &self.title)
            .field("cursor", &self.cursor)
            .finish_non_exhaustive()
    }
}

impl SelectionDialog {
    /// Une liste titrée `<title>` ; chaque choix porte ses effets.
    #[must_use]
    pub fn new(title: &str, options: Vec<(String, Vec<Effect>)>) -> Self {
        Self {
            title: format!("<{title}>"),
            options,
            cursor: 0,
        }
    }

    /// Les libellés.
    #[must_use]
    pub fn labels(&self) -> Vec<&str> {
        self.options.iter().map(|(l, _)| l.as_str()).collect()
    }

    /// L'option sous le curseur.
    #[must_use]
    pub const fn cursor(&self) -> usize {
        self.cursor
    }
}

impl Dialog for SelectionDialog {
    fn render(&self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        // `ModalList.Draw` : largeur du plus long choix + 4, hauteur choix + 4.
        let width = self
            .options
            .iter()
            .map(|(l, _)| l.len() + 2)
            .max()
            .unwrap_or(0)
            + 2;
        let height = self.options.len() + 4;
        let Some((inner, y)) = frame(area, buf, theme, &self.title, width, height) else {
            return;
        };
        let d = &theme.styles.k9s.dialog;
        let base = Style::new().fg(color(&d.fg_color)).bg(theme.bg());
        let focused = Style::new()
            .fg(color(&d.button_focus_fg_color))
            .bg(color(&d.button_focus_bg_color));
        for (i, (l, _)) in self.options.iter().enumerate() {
            let y = y + u16::try_from(i).unwrap_or(u16::MAX);
            if y >= inner.bottom() {
                break;
            }
            let st = if i == self.cursor { focused } else { base };
            buf.set_stringn(inner.x, y, l, usize::from(inner.width), st);
        }
    }

    fn handle_key(&mut self, key: Key) -> Option<Vec<Effect>> {
        let n = self.options.len();
        if key == Key::Esc {
            return Some(Vec::new());
        }
        if n == 0 {
            return None;
        }
        // `List.InputHandler`, en boucle (`wrapAround`).
        match key {
            Key::Tab | Key::Down | Key::Right => self.cursor = (self.cursor + 1) % n,
            Key::BackTab | Key::Up | Key::Left => self.cursor = (self.cursor + n - 1) % n,
            Key::Home => self.cursor = 0,
            Key::End => self.cursor = n - 1,
            Key::Enter | Key::Char(' ') => {
                return Some(std::mem::take(&mut self.options[self.cursor].1));
            }
            _ => {}
        }
        None
    }

    fn title(&self) -> &str {
        &self.title
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw(d: &dyn Dialog, w: u16, h: u16) -> Buffer {
        let mut buf = Buffer::empty(Rect::new(0, 0, w, h));
        d.render(buf.area, &mut buf, &Theme::stock());
        buf
    }

    fn lines(buf: &Buffer) -> Vec<String> {
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect()
    }

    #[test]
    fn navigation_du_formulaire() {
        let mut d = DeleteDialog::new(Gvr::new("v1/pods"), vec!["ns/p".into()]);
        assert_eq!(d.message(), "Delete pods ns/p?");
        assert_eq!(d.form().focus(), 2, "focus sur Annuler");
        assert!(
            matches!(d.handle_key(Key::Enter), Some(v) if v.is_empty()),
            "Annuler"
        );

        let mut d = DeleteDialog::new(Gvr::new("v1/pods"), vec!["ns/p".into()]);
        d.handle_key(Key::BackTab);
        d.handle_key(Key::Char(' '));
        assert_eq!(d.request().grace, Some(0));
        d.handle_key(Key::BackTab);
        d.handle_key(Key::Enter);
        assert!(d.form().is_open());
        d.handle_key(Key::Down);
        d.handle_key(Key::Down);
        d.handle_key(Key::Esc);
        assert!(!d.form().is_open(), "Échap ferme d'abord la liste");
        assert_eq!(d.request().propagation.as_deref(), Some("Background"));
        assert!(
            matches!(d.handle_key(Key::Esc), Some(v) if v.is_empty()),
            "puis annule"
        );
    }

    #[test]
    fn plusieurs_objets() {
        let d = DeleteDialog::new(
            Gvr::new("apps/v1/deployments"),
            vec!["a/x".into(), "a/y".into()],
        );
        assert_eq!(d.message(), "Delete 2 marked apps/v1/deployments?");
        assert_eq!(
            d.request().announce(),
            "Delete 2 marked apps/v1/deployments"
        );
        let paths = vec!["a/x".to_owned(), "a/y".to_owned()];
        assert_eq!(
            delete_message(&Gvr::new("v1/pods"), &paths, 1),
            "Delete 2 marked v1/pods? (1 currently hidden by filter)"
        );
    }

    #[test]
    fn repli_du_texte() {
        assert_eq!(word_wrap("a b c", 10), ["a b c"]);
        assert_eq!(word_wrap("hello big world", 9), ["hello big", "world"]);
        assert_eq!(word_wrap("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(word_wrap("x\ny", 10), ["x", "y"]);
    }

    #[test]
    fn boite_d_erreur_et_sa_vache() {
        let mut d = ErrorDialog::new("`nope` command not found\n");
        assert_eq!(
            d.message(),
            "< Ruroh? `nope` command not found >\n\\   ^__^            \n \\  (oo)\\_______    \n    (__)\\       )\\/\\\n        ||----w |   \n        ||     ||   "
        );
        // 120 colonnes : largeur 40 + 4 ; hauteur 6 lignes + 0 champ + 1 bouton + 5.
        let buf = draw(&d, 120, 20);
        let ll = lines(&buf);
        let top = ll
            .iter()
            .position(|l| l.contains("<error>"))
            .expect("titre");
        assert_eq!(top, 4, "(20 - 12) / 2");
        assert_eq!(ll[top].find('┌'), Some(38), "(120 - 44) / 2");
        assert!(
            ll[top + 2].contains("< Ruroh? `nope` command not found >"),
            "{ll:#?}"
        );
        assert!(ll[top + 3].contains(r"\   ^__^"), "{ll:#?}");
        assert!(ll[top + 9].contains("Dismiss"), "bouton remonté : {ll:#?}");
        assert!(ll[top + 11].contains('└'), "{ll:#?}");
        // Plus étroit, le message se replie.
        let ll = lines(&draw(&d, 90, 20));
        assert!(
            ll.iter()
                .any(|l| l.contains("< Ruroh? `nope` command not ")),
            "{ll:#?}"
        );
        assert!(ll.iter().any(|l| l.contains(" found > ")), "{ll:#?}");
        assert!(d.handle_key(Key::Char('x')).is_none());
        assert!(matches!(d.handle_key(Key::Enter), Some(v) if v.is_empty()));
        let mut d = ErrorDialog::new("boom");
        assert!(matches!(d.handle_key(Key::Esc), Some(v) if v.is_empty()));
    }

    #[test]
    fn confirmation_simple() {
        let ok = || vec![Effect::Flash(FlashLevel::Info, "done".to_owned())];
        let mut d = ConfirmDialog::new("Confirm Delete", "Delete it?", ok());
        assert_eq!(d.title(), "<Confirm Delete>");
        assert_eq!(d.form().focus(), 0, "focus sur Cancel");
        assert!(matches!(d.handle_key(Key::Enter), Some(v) if v.is_empty()));
        let mut d = ConfirmDialog::new("Confirm Delete", "Delete it?", ok());
        assert!(d.handle_key(Key::Tab).is_none());
        let fx = d.handle_key(Key::Enter).expect("fermé");
        assert!(matches!(fx.as_slice(), [Effect::Flash(FlashLevel::Info, m)] if m == "done"));

        let buf = draw(
            &ConfirmDialog::new("Confirm Delete", "Delete it?", ok()),
            90,
            20,
        );
        let ll = lines(&buf);
        assert!(ll.iter().any(|l| l.contains("<Confirm Delete>")));
        assert!(
            ll.iter()
                .any(|l| l.contains(" Cancel ") && l.contains(" OK "))
        );
    }

    #[test]
    fn confirmation_avec_saisie() {
        let ok = || vec![Effect::Flash(FlashLevel::Info, "done".to_owned())];
        let mut d = ConfirmDialog::ack("Sanitize", "Sure?", "Yes Please!", ok());
        assert_eq!(d.form().focus(), 0, "focus sur le champ");
        for c in "Yes Please".chars() {
            assert!(d.handle_key(Key::Char(c)).is_none());
        }
        // Entrée dans le champ passe au bouton suivant (Cancel), Tab à OK.
        d.handle_key(Key::Enter);
        d.handle_key(Key::Tab);
        assert!(
            d.handle_key(Key::Enter).is_none(),
            "texte faux : OK ne fait rien"
        );
        d.handle_key(Key::BackTab);
        d.handle_key(Key::BackTab);
        d.handle_key(Key::Char('!'));
        assert_eq!(d.form().text("Confirm:"), Some("Yes Please!"));
        d.handle_key(Key::Backspace);
        d.handle_key(Key::Char('!'));
        d.handle_key(Key::Tab);
        d.handle_key(Key::Tab);
        let fx = d.handle_key(Key::Enter).expect("fermé");
        assert_eq!(fx.len(), 1);
        let buf = draw(&ConfirmDialog::ack("Sanitize", "Sure?", "x", ok()), 90, 20);
        assert!(lines(&buf).iter().any(|l| l.contains("Confirm:")));
    }

    #[test]
    fn liste_de_choix() {
        let opt = |s: &str| {
            (
                s.to_owned(),
                vec![Effect::Flash(FlashLevel::Info, s.to_owned())],
            )
        };
        let mut d = SelectionDialog::new("Jump To", vec![opt("0: ReplicaSet"), opt("1: Job")]);
        assert_eq!(d.labels(), ["0: ReplicaSet", "1: Job"]);
        let buf = draw(&d, 40, 12);
        let ll = lines(&buf);
        // Largeur 13 + 2 + 2 = 17, hauteur 2 + 4 = 6.
        assert!(ll[3].contains("<Jump To>"), "{ll:#?}");
        assert_eq!(ll[3].find('┌'), Some(11));
        assert!(ll[5].contains("0: ReplicaSet"), "{ll:#?}");
        assert!(d.handle_key(Key::Up).is_none());
        assert_eq!(d.cursor(), 1, "en boucle");
        let fx = d.handle_key(Key::Enter).expect("choisi");
        assert!(matches!(fx.as_slice(), [Effect::Flash(_, m)] if m == "1: Job"));
        let mut d = SelectionDialog::new("Jump To", vec![opt("a")]);
        assert!(matches!(d.handle_key(Key::Esc), Some(v) if v.is_empty()));
    }
}
