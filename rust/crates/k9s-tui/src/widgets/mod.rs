//! Les morceaux du cadre (`internal/ui` : menu, logo, crumbs, flash, prompt, indicateur ;
//! `view/cluster_info.go`). Chaque widget emprunte l'état et le thème, et dessine dans un
//! `Buffer` : aucun état propre.

mod cluster_info;
mod crumbs;
mod flash;
mod indicator;
mod logo;
mod menu;
mod prompt;

pub use cluster_info::{CLUSTER_INFO_PAD, CLUSTER_INFO_WIDTH, ClusterInfo};
pub use crumbs::Crumbs;
pub use flash::Flash;
pub use indicator::Indicator;
pub use logo::Logo;
pub use menu::{MAX_ROWS as MENU_ROWS, Menu};
pub use prompt::{PROMPT_HEIGHT, Prompt};

use ratatui::layout::Rect;

/// `SetBorderPadding(0, 0, 1, 1)` : une colonne de marge à gauche et à droite.
pub(crate) const fn pad_x(area: Rect) -> Rect {
    let w = area.width.saturating_sub(2);
    Rect {
        x: area.x + if area.width > 0 { 1 } else { 0 },
        width: w,
        ..area
    }
}
