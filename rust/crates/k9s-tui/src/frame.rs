//! Le cadre de l'application (`view.App.layout`, `buildHeader`, `ui.App.BufferActive`) et
//! `view(state, frame)`, pur.
//!
//! De haut en bas : en-tête (infos cluster | menu | logo) ou ligne d'état, barre `:`/`/` si
//! ouverte, vue du sommet, fil d'Ariane, flash.

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::widgets::{Block, Widget};

use crate::app::{AppState, LOGO_ART_HEIGHT, LOGO_WIDTH};
use crate::widgets::{ClusterInfo, Crumbs, Flash, Indicator, Logo, Menu, PROMPT_HEIGHT, Prompt};

/// Hauteur de l'en-tête (`LogoArtHeight + 1`).
pub const HEADER_HEIGHT: u16 = LOGO_ART_HEIGHT as u16 + 1;

/// Les zones du cadre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameLayout {
    /// En-tête complet, si affiché.
    pub header: Option<HeaderLayout>,
    /// Ligne d'état, si l'en-tête est masqué.
    pub indicator: Option<Rect>,
    /// Barre `:`/`/`, si ouverte.
    pub prompt: Option<Rect>,
    /// La vue du sommet.
    pub content: Rect,
    /// Fil d'Ariane, si affiché.
    pub crumbs: Option<Rect>,
    /// Flash.
    pub flash: Rect,
}

/// Les colonnes de l'en-tête.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeaderLayout {
    /// Infos du cluster.
    pub cluster_info: Rect,
    /// Menu.
    pub menu: Rect,
    /// Logo, si affiché.
    pub logo: Option<Rect>,
}

/// Découpe `area` selon l'état.
#[must_use]
pub fn layout(state: &AppState, area: Rect) -> FrameLayout {
    let top = if state.ui.show_header {
        HEADER_HEIGHT
    } else {
        1
    };
    let prompt = if state.in_cmd_mode() {
        PROMPT_HEIGHT
    } else {
        0
    };
    if state.stack.top().is_some_and(|v| v.full_screen()) {
        // Plein écran (`SetFullScreen` des logs) : la vue prend tout, sauf la barre ouverte.
        let [prompt_area, content] =
            Layout::vertical([Constraint::Length(prompt), Constraint::Fill(1)]).areas(area);
        return FrameLayout {
            header: None,
            indicator: None,
            prompt: (prompt > 0).then_some(prompt_area),
            content,
            crumbs: None,
            flash: Rect {
                height: 0,
                ..content
            },
        };
    }
    let crumbs = u16::from(state.ui.show_crumbs);
    let [top_area, prompt_area, content, crumbs_area, flash] = Layout::vertical([
        Constraint::Length(top),
        Constraint::Length(prompt),
        Constraint::Fill(1),
        Constraint::Length(crumbs),
        Constraint::Length(1),
    ])
    .areas(area);

    let header = state.ui.show_header.then(|| {
        let cluster = state.cluster().map_or("", |(c, _)| c.cluster.as_str());
        let logo_w = if state.ui.show_logo { LOGO_WIDTH } else { 0 };
        let [cluster_info, menu, logo] = Layout::horizontal([
            Constraint::Length(ClusterInfo::width(cluster)),
            Constraint::Fill(1),
            Constraint::Length(logo_w),
        ])
        .areas(top_area);
        HeaderLayout {
            cluster_info,
            menu,
            logo: state.ui.show_logo.then_some(logo),
        }
    });
    FrameLayout {
        header,
        indicator: (!state.ui.show_header).then_some(top_area),
        prompt: (prompt > 0).then_some(prompt_area),
        content,
        crumbs: state.ui.show_crumbs.then_some(crumbs_area),
        flash,
    }
}

/// `view` : dessine l'état dans le cadre, et place le curseur dans la barre ouverte.
pub fn view(state: &AppState, frame: &mut Frame) {
    let area = frame.area();
    render(state, area, frame.buffer_mut());
    if let (Some(b), Some(r)) = (state.prompt(), layout(state, area).prompt) {
        frame.set_cursor_position(Prompt::new(b, state.ui.no_icons, &state.theme).cursor(r));
    }
}

/// Dessine tout le cadre dans `buf`.
pub fn render(state: &AppState, area: Rect, buf: &mut Buffer) {
    let theme = &state.theme;
    let l = layout(state, area);
    Block::new().style(theme.base()).render(area, buf);

    if let Some(h) = l.header {
        ClusterInfo::new(
            state.cluster(),
            state.ui.read_only,
            state.ui.no_icons,
            theme,
        )
        .render(h.cluster_info, buf);
        let hints = state.stack.top().map(|v| v.hints()).unwrap_or_default();
        Menu::new(&hints, theme).render(h.menu, buf);
        if let Some(r) = h.logo {
            Logo::new(&state.logo, state.logo_status(), theme).render(r, buf);
        }
    }
    if let Some(r) = l.indicator {
        Indicator::new(state.cluster(), state.indicator_message(), theme).render(r, buf);
    }
    if let (Some(b), Some(r)) = (state.prompt(), l.prompt) {
        Prompt::new(b, state.ui.no_icons, theme).render(r, buf);
    }
    if let Some(v) = state.stack.top() {
        v.render(l.content, buf, theme);
    }
    if let Some(r) = l.crumbs {
        Crumbs::new(&state.stack.crumbs(), theme).render(r, buf);
    }
    Flash::new(state.flash().message(), state.ui.no_icons).render(l.flash, buf);
    // `Pages.AddPage(dialog)` : la boîte est centrée dans l'écran, par-dessus tout.
    if let Some(d) = state.dialog() {
        d.render(area, buf, theme);
    }
}
