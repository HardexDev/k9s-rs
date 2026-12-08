//! Skins (`styles.go`) : arbre des couleurs, skin par défaut, chargement et inversion.

use std::collections::BTreeMap;
use std::fs;

use thiserror::Error;

use crate::color::{Color, Colors, invert_all};
use crate::go_yaml_struct;
use crate::paths::STOCK_SKIN_TPL;
use crate::schema::{SchemaKind, ValidationError, Validator};
use crate::yaml::{self, Decoder, GoDecode, GoEncode, Node, Out, YamlError};

/// Style de texte du menu (`config.TextStyle`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextStyle(pub String);

impl TextStyle {
    /// `ToShortString` : `-`, `b` ou `d`.
    #[must_use]
    pub fn to_short_string(&self) -> &'static str {
        match self.0.as_str() {
            "normal" => "-",
            "bold" => "b",
            _ => "d",
        }
    }
}

impl GoDecode for TextStyle {
    fn go_decode(&mut self, n: &Node, d: &mut Decoder) -> bool {
        self.0.go_decode(n, d)
    }
}

impl GoEncode for TextStyle {
    fn go_encode(&self) -> Out {
        self.0.go_encode()
    }
    fn is_zero(&self) -> bool {
        self.0.is_empty()
    }
}

/// Fichier de skin (`config.Styles`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Styles {
    /// Clé `k9s`.
    pub k9s: Style,
}
go_yaml_struct!(Styles { k9s => "k9s" });

/// Thème complet (`config.Style`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Style {
    /// `body`.
    pub body: Body,
    /// `prompt`.
    pub prompt: Prompt,
    /// `help`.
    pub help: Help,
    /// `frame`.
    pub frame: Frame,
    /// `info`.
    pub info: Info,
    /// `views`.
    pub views: Views,
    /// `dialog`.
    pub dialog: Dialog,
}
go_yaml_struct!(Style {
    body => "body",
    prompt => "prompt",
    help => "help",
    frame => "frame",
    info => "info",
    views => "views",
    dialog => "dialog",
});

/// Barre de commande.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Prompt {
    /// `fgColor`.
    pub fg_color: Color,
    /// `bgColor`.
    pub bg_color: Color,
    /// `suggestColor`.
    pub suggest_color: Color,
    /// `border`.
    pub border: PromptBorder,
}
go_yaml_struct!(Prompt {
    fg_color => "fgColor",
    bg_color => "bgColor",
    suggest_color => "suggestColor",
    border => "border",
});

/// Bordure de la barre de commande.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PromptBorder {
    /// `command`.
    pub command_color: Color,
    /// `default`.
    pub default_color: Color,
}
go_yaml_struct!(PromptBorder {
    command_color => "command",
    default_color => "default",
});

/// Aide.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Help {
    /// `fgColor`.
    pub fg_color: Color,
    /// `bgColor`.
    pub bg_color: Color,
    /// `sectionColor`.
    pub section_color: Color,
    /// `keyColor`.
    pub key_color: Color,
    /// `numKeyColor`.
    pub num_key_color: Color,
}
go_yaml_struct!(Help {
    fg_color => "fgColor",
    bg_color => "bgColor",
    section_color => "sectionColor",
    key_color => "keyColor",
    num_key_color => "numKeyColor",
});

/// Corps et logo.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Body {
    /// `fgColor`.
    pub fg_color: Color,
    /// `bgColor`.
    pub bg_color: Color,
    /// `logoColor`.
    pub logo_color: Color,
    /// `logoColorMsg`.
    pub logo_color_msg: Color,
    /// `logoColorInfo`.
    pub logo_color_info: Color,
    /// `logoColorWarn`.
    pub logo_color_warn: Color,
    /// `logoColorError`.
    pub logo_color_error: Color,
}
go_yaml_struct!(Body {
    fg_color => "fgColor",
    bg_color => "bgColor",
    logo_color => "logoColor",
    logo_color_msg => "logoColorMsg",
    logo_color_info => "logoColorInfo",
    logo_color_warn => "logoColorWarn",
    logo_color_error => "logoColorError",
});

/// Boîtes de dialogue.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Dialog {
    /// `fgColor`.
    pub fg_color: Color,
    /// `bgColor`.
    pub bg_color: Color,
    /// `buttonFgColor`.
    pub button_fg_color: Color,
    /// `buttonBgColor`.
    pub button_bg_color: Color,
    /// `buttonFocusFgColor`.
    pub button_focus_fg_color: Color,
    /// `buttonFocusBgColor`.
    pub button_focus_bg_color: Color,
    /// `labelFgColor`.
    pub label_fg_color: Color,
    /// `fieldFgColor`.
    pub field_fg_color: Color,
}
go_yaml_struct!(Dialog {
    fg_color => "fgColor",
    bg_color => "bgColor",
    button_fg_color => "buttonFgColor",
    button_bg_color => "buttonBgColor",
    button_focus_fg_color => "buttonFocusFgColor",
    button_focus_bg_color => "buttonFocusBgColor",
    label_fg_color => "labelFgColor",
    field_fg_color => "fieldFgColor",
});

/// Cadre : titre, bordure, menu, fil d'Ariane, statuts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Frame {
    /// `title`.
    pub title: Title,
    /// `border`.
    pub border: Border,
    /// `menu`.
    pub menu: Menu,
    /// `crumbs`.
    pub crumb: Crumb,
    /// `status`.
    pub status: Status,
}
go_yaml_struct!(Frame {
    title => "title",
    border => "border",
    menu => "menu",
    crumb => "crumbs",
    status => "status",
});

/// Vues.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Views {
    /// `table`.
    pub table: Table,
    /// `xray`.
    pub xray: Xray,
    /// `charts`.
    pub charts: Charts,
    /// `yaml`.
    pub yaml: Yaml,
    /// `picker`.
    pub picker: Picker,
    /// `logs`.
    pub log: Log,
}
go_yaml_struct!(Views {
    table => "table",
    xray => "xray",
    charts => "charts",
    yaml => "yaml",
    picker => "picker",
    log => "logs",
});

/// Couleurs des statuts de lignes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    /// `newColor`.
    pub new_color: Color,
    /// `modifyColor`.
    pub modify_color: Color,
    /// `addColor`.
    pub add_color: Color,
    /// `pendingColor`.
    pub pending_color: Color,
    /// `errorColor`.
    pub error_color: Color,
    /// `highlightColor`.
    pub highlight_color: Color,
    /// `killColor`.
    pub kill_color: Color,
    /// `completedColor`.
    pub completed_color: Color,
}
go_yaml_struct!(Status {
    new_color => "newColor",
    modify_color => "modifyColor",
    add_color => "addColor",
    pending_color => "pendingColor",
    error_color => "errorColor",
    highlight_color => "highlightColor",
    kill_color => "killColor",
    completed_color => "completedColor",
});

/// Vue des logs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Log {
    /// `fgColor`.
    pub fg_color: Color,
    /// `bgColor`.
    pub bg_color: Color,
    /// `indicator`.
    pub indicator: LogIndicator,
}
go_yaml_struct!(Log {
    fg_color => "fgColor",
    bg_color => "bgColor",
    indicator => "indicator",
});

/// Sélecteur.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Picker {
    /// `mainColor`.
    pub main_color: Color,
    /// `focusColor`.
    pub focus_color: Color,
    /// `shortcutColor`.
    pub shortcut_color: Color,
}
go_yaml_struct!(Picker {
    main_color => "mainColor",
    focus_color => "focusColor",
    shortcut_color => "shortcutColor",
});

/// Indicateurs de la vue des logs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LogIndicator {
    /// `fgColor`.
    pub fg_color: Color,
    /// `bgColor`.
    pub bg_color: Color,
    /// `toggleOnColor`.
    pub toggle_on_color: Color,
    /// `toggleOffColor`.
    pub toggle_off_color: Color,
}
go_yaml_struct!(LogIndicator {
    fg_color => "fgColor",
    bg_color => "bgColor",
    toggle_on_color => "toggleOnColor",
    toggle_off_color => "toggleOffColor",
});

/// Vue YAML.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Yaml {
    /// `keyColor`.
    pub key_color: Color,
    /// `valueColor`.
    pub value_color: Color,
    /// `colonColor`.
    pub colon_color: Color,
}
go_yaml_struct!(Yaml {
    key_color => "keyColor",
    value_color => "valueColor",
    colon_color => "colonColor",
});

/// Titre des vues.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Title {
    /// `fgColor`.
    pub fg_color: Color,
    /// `bgColor`.
    pub bg_color: Color,
    /// `highlightColor`.
    pub highlight_color: Color,
    /// `counterColor`.
    pub counter_color: Color,
    /// `filterColor`.
    pub filter_color: Color,
}
go_yaml_struct!(Title {
    fg_color => "fgColor",
    bg_color => "bgColor",
    highlight_color => "highlightColor",
    counter_color => "counterColor",
    filter_color => "filterColor",
});

/// Bloc d'infos du cluster.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Info {
    /// `sectionColor`.
    pub section_color: Color,
    /// `fgColor`.
    pub fg_color: Color,
    /// `cpuColor`.
    pub cpu_color: Color,
    /// `memColor`.
    pub mem_color: Color,
    /// `k9sRevColor`.
    pub k9s_rev_color: Color,
}
go_yaml_struct!(Info {
    section_color => "sectionColor",
    fg_color => "fgColor",
    cpu_color => "cpuColor",
    mem_color => "memColor",
    k9s_rev_color => "k9sRevColor",
});

/// Bordures.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Border {
    /// `fgColor`.
    pub fg_color: Color,
    /// `focusColor`.
    pub focus_color: Color,
}
go_yaml_struct!(Border {
    fg_color => "fgColor",
    focus_color => "focusColor",
});

/// Fil d'Ariane.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Crumb {
    /// `fgColor`.
    pub fg_color: Color,
    /// `bgColor`.
    pub bg_color: Color,
    /// `activeColor`.
    pub active_color: Color,
}
go_yaml_struct!(Crumb {
    fg_color => "fgColor",
    bg_color => "bgColor",
    active_color => "activeColor",
});

/// Tableaux.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Table {
    /// `fgColor`.
    pub fg_color: Color,
    /// `bgColor`.
    pub bg_color: Color,
    /// `cursorFgColor`.
    pub cursor_fg_color: Color,
    /// `cursorBgColor`.
    pub cursor_bg_color: Color,
    /// `markColor`.
    pub mark_color: Color,
    /// `header`.
    pub header: TableHeader,
}
go_yaml_struct!(Table {
    fg_color => "fgColor",
    bg_color => "bgColor",
    cursor_fg_color => "cursorFgColor",
    cursor_bg_color => "cursorBgColor",
    mark_color => "markColor",
    header => "header",
});

/// En-tête des tableaux.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TableHeader {
    /// `fgColor`.
    pub fg_color: Color,
    /// `bgColor`.
    pub bg_color: Color,
    /// `sorterColor`.
    pub sorter_color: Color,
    /// `selectedSortColumnColor`.
    pub selected_sort_column_color: Color,
}
go_yaml_struct!(TableHeader {
    fg_color => "fgColor",
    bg_color => "bgColor",
    sorter_color => "sorterColor",
    selected_sort_column_color => "selectedSortColumnColor",
});

/// Vue xray.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Xray {
    /// `fgColor`.
    pub fg_color: Color,
    /// `bgColor`.
    pub bg_color: Color,
    /// `cursorColor`.
    pub cursor_color: Color,
    /// `cursorTextColor`.
    pub cursor_text_color: Color,
    /// `graphicColor`.
    pub graphic_color: Color,
}
go_yaml_struct!(Xray {
    fg_color => "fgColor",
    bg_color => "bgColor",
    cursor_color => "cursorColor",
    cursor_text_color => "cursorTextColor",
    graphic_color => "graphicColor",
});

/// Menu des raccourcis.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Menu {
    /// `fgColor`.
    pub fg_color: Color,
    /// `fgStyle`.
    pub fg_style: TextStyle,
    /// `keyColor`.
    pub key_color: Color,
    /// `numKeyColor`.
    pub num_key_color: Color,
}
go_yaml_struct!(Menu {
    fg_color => "fgColor",
    fg_style => "fgStyle",
    key_color => "keyColor",
    num_key_color => "numKeyColor",
});

/// Graphiques (pulse).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Charts {
    /// `bgColor`.
    pub bg_color: Color,
    /// `dialBgColor`.
    pub dial_bg_color: Color,
    /// `chartBgColor`.
    pub chart_bg_color: Color,
    /// `defaultDialColors`.
    pub default_dial_colors: Colors,
    /// `defaultChartColors`.
    pub default_chart_colors: Colors,
    /// `resourceColors`.
    pub resource_colors: BTreeMap<String, Colors>,
    /// `focusFgColor`.
    pub focus_fg_color: Color,
    /// `focusBgColor`.
    pub focus_bg_color: Color,
}
go_yaml_struct!(Charts {
    bg_color => "bgColor",
    dial_bg_color => "dialBgColor",
    chart_bg_color => "chartBgColor",
    default_dial_colors => "defaultDialColors",
    default_chart_colors => "defaultChartColors",
    resource_colors => "resourceColors",
    focus_fg_color => "focusFgColor",
    focus_bg_color => "focusBgColor",
});

impl Style {
    /// `newStyle` : valeurs codées en dur, utilisées si le skin intégré est illisible.
    #[must_use]
    pub fn new() -> Self {
        Self {
            body: Body::new(),
            prompt: Prompt::new(),
            help: Help::new(),
            frame: Frame::new(),
            info: Info::new(),
            views: Views::new(),
            dialog: Dialog::new(),
        }
    }
}

impl Prompt {
    /// Valeurs par défaut (`newPrompt`).
    #[must_use]
    pub fn new() -> Self {
        Self {
            fg_color: Color::new("cadetblue"),
            bg_color: Color::new("black"),
            suggest_color: Color::new("dodgerblue"),
            border: PromptBorder::new(),
        }
    }

    /// Inverse les couleurs (`Invert`).
    pub fn invert(&mut self) {
        self.fg_color = self.fg_color.invert();
        self.bg_color = self.bg_color.invert();
        self.suggest_color = self.suggest_color.invert();
        self.border.invert();
    }
}

impl PromptBorder {
    /// Valeurs par défaut (`newPromptBorder`).
    #[must_use]
    pub fn new() -> Self {
        Self {
            command_color: Color::new("aqua"),
            default_color: Color::new("seagreen"),
        }
    }

    /// Inverse les couleurs (`Invert`).
    pub fn invert(&mut self) {
        self.command_color = self.command_color.invert();
        self.default_color = self.default_color.invert();
    }
}

impl Help {
    /// Valeurs par défaut (`newHelp`).
    #[must_use]
    pub fn new() -> Self {
        Self {
            fg_color: Color::new("cadetblue"),
            bg_color: Color::new("black"),
            section_color: Color::new("green"),
            key_color: Color::new("dodgerblue"),
            num_key_color: Color::new("fuchsia"),
        }
    }

    /// Inverse les couleurs (`Invert`).
    pub fn invert(&mut self) {
        self.fg_color = self.fg_color.invert();
        self.bg_color = self.bg_color.invert();
        self.section_color = self.section_color.invert();
        self.key_color = self.key_color.invert();
        self.num_key_color = self.num_key_color.invert();
    }
}

impl Body {
    /// Valeurs par défaut (`newBody`).
    #[must_use]
    pub fn new() -> Self {
        Self {
            fg_color: Color::new("cadetblue"),
            bg_color: Color::new("black"),
            logo_color: Color::new("orange"),
            logo_color_msg: Color::new("white"),
            logo_color_info: Color::new("green"),
            logo_color_warn: Color::new("mediumvioletred"),
            logo_color_error: Color::new("red"),
        }
    }

    /// Inverse les couleurs (`Invert`).
    pub fn invert(&mut self) {
        self.fg_color = self.fg_color.invert();
        self.bg_color = self.bg_color.invert();
        self.logo_color = self.logo_color.invert();
        self.logo_color_msg = self.logo_color_msg.invert();
        self.logo_color_info = self.logo_color_info.invert();
        self.logo_color_warn = self.logo_color_warn.invert();
        self.logo_color_error = self.logo_color_error.invert();
    }
}

impl Dialog {
    /// Valeurs par défaut (`newDialog`).
    #[must_use]
    pub fn new() -> Self {
        Self {
            fg_color: Color::new("cadetblue"),
            bg_color: Color::new("black"),
            button_fg_color: Color::new("black"),
            button_bg_color: Color::new("darkslateblue"),
            button_focus_fg_color: Color::new("black"),
            button_focus_bg_color: Color::new("dodgerblue"),
            label_fg_color: Color::new("white"),
            field_fg_color: Color::new("white"),
        }
    }

    /// Inverse les couleurs (`Invert`).
    pub fn invert(&mut self) {
        self.fg_color = self.fg_color.invert();
        self.bg_color = self.bg_color.invert();
        self.button_fg_color = self.button_fg_color.invert();
        self.button_bg_color = self.button_bg_color.invert();
        self.button_focus_fg_color = self.button_focus_fg_color.invert();
        self.button_focus_bg_color = self.button_focus_bg_color.invert();
        self.label_fg_color = self.label_fg_color.invert();
        self.field_fg_color = self.field_fg_color.invert();
    }
}

impl Frame {
    /// Valeurs par défaut (`newFrame`).
    #[must_use]
    pub fn new() -> Self {
        Self {
            title: Title::new(),
            border: Border::new(),
            menu: Menu::new(),
            crumb: Crumb::new(),
            status: Status::new(),
        }
    }

    /// Inverse les couleurs (`Invert`).
    pub fn invert(&mut self) {
        self.title.invert();
        self.border.invert();
        self.menu.invert();
        self.crumb.invert();
        self.status.invert();
    }
}

impl Views {
    /// Valeurs par défaut (`newViews`).
    #[must_use]
    pub fn new() -> Self {
        Self {
            table: Table::new(),
            xray: Xray::new(),
            charts: Charts::new(),
            yaml: Yaml::new(),
            picker: Picker::new(),
            log: Log::new(),
        }
    }

    /// Inverse les couleurs (`Invert`).
    pub fn invert(&mut self) {
        self.table.invert();
        self.xray.invert();
        self.charts.invert();
        self.yaml.invert();
        self.picker.invert();
        self.log.invert();
    }
}

impl Status {
    /// Valeurs par défaut (`newStatus`).
    #[must_use]
    pub fn new() -> Self {
        Self {
            new_color: Color::new("lightskyblue"),
            modify_color: Color::new("greenyellow"),
            add_color: Color::new("dodgerblue"),
            pending_color: Color::new("darkorange"),
            error_color: Color::new("orangered"),
            highlight_color: Color::new("aqua"),
            kill_color: Color::new("mediumpurple"),
            completed_color: Color::new("lightslategray"),
        }
    }

    /// Inverse les couleurs (`Invert`).
    pub fn invert(&mut self) {
        self.new_color = self.new_color.invert();
        self.modify_color = self.modify_color.invert();
        self.add_color = self.add_color.invert();
        self.pending_color = self.pending_color.invert();
        self.error_color = self.error_color.invert();
        self.highlight_color = self.highlight_color.invert();
        self.kill_color = self.kill_color.invert();
        self.completed_color = self.completed_color.invert();
    }
}

impl Log {
    /// Valeurs par défaut (`newLog`).
    #[must_use]
    pub fn new() -> Self {
        Self {
            fg_color: Color::new("lightskyblue"),
            bg_color: Color::new("black"),
            indicator: LogIndicator::new(),
        }
    }

    /// Inverse les couleurs (`Invert`).
    pub fn invert(&mut self) {
        self.fg_color = self.fg_color.invert();
        self.bg_color = self.bg_color.invert();
        self.indicator.invert();
    }
}

impl Picker {
    /// Valeurs par défaut (`newPicker`).
    #[must_use]
    pub fn new() -> Self {
        Self {
            main_color: Color::new("white"),
            focus_color: Color::new("aqua"),
            shortcut_color: Color::new("aqua"),
        }
    }

    /// Inverse les couleurs (`Invert`).
    pub fn invert(&mut self) {
        self.main_color = self.main_color.invert();
        self.focus_color = self.focus_color.invert();
        self.shortcut_color = self.shortcut_color.invert();
    }
}

impl LogIndicator {
    /// Valeurs par défaut (`newLogIndicator`).
    #[must_use]
    pub fn new() -> Self {
        Self {
            fg_color: Color::new("dodgerblue"),
            bg_color: Color::new("black"),
            toggle_on_color: Color::new("limegreen"),
            toggle_off_color: Color::new("gray"),
        }
    }

    /// Inverse les couleurs (`Invert`).
    pub fn invert(&mut self) {
        self.fg_color = self.fg_color.invert();
        self.bg_color = self.bg_color.invert();
        self.toggle_on_color = self.toggle_on_color.invert();
        self.toggle_off_color = self.toggle_off_color.invert();
    }
}

impl Yaml {
    /// Valeurs par défaut (`newYaml`).
    #[must_use]
    pub fn new() -> Self {
        Self {
            key_color: Color::new("steelblue"),
            value_color: Color::new("papayawhip"),
            colon_color: Color::new("white"),
        }
    }

    /// Inverse les couleurs (`Invert`).
    pub fn invert(&mut self) {
        self.key_color = self.key_color.invert();
        self.value_color = self.value_color.invert();
        self.colon_color = self.colon_color.invert();
    }
}

impl Title {
    /// Valeurs par défaut (`newTitle`).
    #[must_use]
    pub fn new() -> Self {
        Self {
            fg_color: Color::new("aqua"),
            bg_color: Color::new("black"),
            highlight_color: Color::new("fuchsia"),
            counter_color: Color::new("papayawhip"),
            filter_color: Color::new("seagreen"),
        }
    }

    /// Inverse les couleurs (`Invert`).
    pub fn invert(&mut self) {
        self.fg_color = self.fg_color.invert();
        self.bg_color = self.bg_color.invert();
        self.highlight_color = self.highlight_color.invert();
        self.counter_color = self.counter_color.invert();
        self.filter_color = self.filter_color.invert();
    }
}

impl Info {
    /// Valeurs par défaut (`newInfo`).
    #[must_use]
    pub fn new() -> Self {
        Self {
            section_color: Color::new("white"),
            fg_color: Color::new("orange"),
            cpu_color: Color::new("lawngreen"),
            mem_color: Color::new("darkturquoise"),
            k9s_rev_color: Color::new("aqua"),
        }
    }

    /// Inverse les couleurs (`Invert`).
    pub fn invert(&mut self) {
        self.section_color = self.section_color.invert();
        self.fg_color = self.fg_color.invert();
        self.cpu_color = self.cpu_color.invert();
        self.mem_color = self.mem_color.invert();
        self.k9s_rev_color = self.k9s_rev_color.invert();
    }
}

impl Border {
    /// Valeurs par défaut (`newBorder`).
    #[must_use]
    pub fn new() -> Self {
        Self {
            fg_color: Color::new("dodgerblue"),
            focus_color: Color::new("lightskyblue"),
        }
    }

    /// Inverse les couleurs (`Invert`).
    pub fn invert(&mut self) {
        self.fg_color = self.fg_color.invert();
        self.focus_color = self.focus_color.invert();
    }
}

impl Crumb {
    /// Valeurs par défaut (`newCrumb`).
    #[must_use]
    pub fn new() -> Self {
        Self {
            fg_color: Color::new("black"),
            bg_color: Color::new("aqua"),
            active_color: Color::new("orange"),
        }
    }

    /// Inverse les couleurs (`Invert`).
    pub fn invert(&mut self) {
        self.fg_color = self.fg_color.invert();
        self.bg_color = self.bg_color.invert();
        self.active_color = self.active_color.invert();
    }
}

impl Table {
    /// Valeurs par défaut (`newTable`).
    #[must_use]
    pub fn new() -> Self {
        Self {
            fg_color: Color::new("aqua"),
            bg_color: Color::new("black"),
            cursor_fg_color: Color::new("black"),
            cursor_bg_color: Color::new("aqua"),
            mark_color: Color::new("palegreen"),
            header: TableHeader::new(),
        }
    }

    /// Inverse les couleurs (`Invert`).
    pub fn invert(&mut self) {
        self.fg_color = self.fg_color.invert();
        self.bg_color = self.bg_color.invert();
        self.cursor_fg_color = self.cursor_fg_color.invert();
        self.cursor_bg_color = self.cursor_bg_color.invert();
        self.mark_color = self.mark_color.invert();
        self.header.invert();
    }
}

impl TableHeader {
    /// Valeurs par défaut (`newTableHeader`).
    #[must_use]
    pub fn new() -> Self {
        Self {
            fg_color: Color::new("white"),
            bg_color: Color::new("black"),
            sorter_color: Color::new("aqua"),
            selected_sort_column_color: Color::new("lightskyblue"),
        }
    }

    /// Inverse les couleurs (`Invert`).
    pub fn invert(&mut self) {
        self.fg_color = self.fg_color.invert();
        self.bg_color = self.bg_color.invert();
        self.sorter_color = self.sorter_color.invert();
        self.selected_sort_column_color = self.selected_sort_column_color.invert();
    }
}

impl Xray {
    /// Valeurs par défaut (`newXray`).
    #[must_use]
    pub fn new() -> Self {
        Self {
            fg_color: Color::new("aqua"),
            bg_color: Color::new("black"),
            cursor_color: Color::new("dodgerblue"),
            cursor_text_color: Color::new("black"),
            graphic_color: Color::new("cadetblue"),
        }
    }

    /// Inverse les couleurs (`Invert`).
    pub fn invert(&mut self) {
        self.fg_color = self.fg_color.invert();
        self.bg_color = self.bg_color.invert();
        self.cursor_color = self.cursor_color.invert();
        self.cursor_text_color = self.cursor_text_color.invert();
        self.graphic_color = self.graphic_color.invert();
    }
}

impl Menu {
    /// Valeurs par défaut (`newMenu`).
    #[must_use]
    pub fn new() -> Self {
        Self {
            fg_color: Color::new("white"),
            fg_style: TextStyle::default(),
            key_color: Color::new("dodgerblue"),
            num_key_color: Color::new("fuchsia"),
        }
    }

    /// Inverse les couleurs (`Invert`).
    pub fn invert(&mut self) {
        self.fg_color = self.fg_color.invert();
        self.key_color = self.key_color.invert();
        self.num_key_color = self.num_key_color.invert();
    }
}

impl Charts {
    /// Valeurs par défaut (`newCharts`).
    #[must_use]
    pub fn new() -> Self {
        Self {
            bg_color: Color::new("black"),
            dial_bg_color: Color::new("black"),
            chart_bg_color: Color::new("black"),
            default_dial_colors: colors(&["palegreen", "orangered"]),
            default_chart_colors: colors(&["palegreen", "orangered"]),
            resource_colors: [
                ("cpu".to_owned(), colors(&["dodgerblue", "darkslateblue"])),
                ("memory".to_owned(), colors(&["yellow", "goldenrod"])),
            ]
            .into(),
            focus_fg_color: Color::new("white"),
            focus_bg_color: Color::new("orange"),
        }
    }

    /// Inverse les couleurs (`Invert`).
    pub fn invert(&mut self) {
        self.bg_color = self.bg_color.invert();
        self.dial_bg_color = self.dial_bg_color.invert();
        self.chart_bg_color = self.chart_bg_color.invert();
        self.default_dial_colors = invert_all(&self.default_dial_colors);
        self.default_chart_colors = invert_all(&self.default_chart_colors);
        for v in self.resource_colors.values_mut() {
            *v = invert_all(v);
        }
        self.focus_fg_color = self.focus_fg_color.invert();
        self.focus_bg_color = self.focus_bg_color.invert();
    }
}

impl Style {
    /// Inverse toutes les couleurs (`Style.Invert`).
    pub fn invert(&mut self) {
        self.body.invert();
        self.prompt.invert();
        self.help.invert();
        self.frame.invert();
        self.info.invert();
        self.views.invert();
        self.dialog.invert();
    }
}

fn colors(cc: &[&str]) -> Colors {
    cc.iter().map(|c| Color::new(c)).collect()
}

/// Erreurs de chargement d'un skin.
#[derive(Debug, Error)]
pub enum SkinError {
    /// Fichier illisible.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// Skin refusé par le schéma : rien n'est appliqué.
    #[error(transparent)]
    Schema(#[from] ValidationError),
    /// YAML illisible (le skin peut être appliqué en partie, comme en Go).
    #[error(transparent)]
    Yaml(#[from] YamlError),
}

impl Styles {
    /// `NewStyles` : le skin intégré, sinon les valeurs codées en dur.
    #[must_use]
    pub fn new() -> Self {
        let mut s = Self::default();
        if yaml::unmarshal(STOCK_SKIN_TPL, &mut s).is_ok() {
            return s;
        }
        Self { k9s: Style::new() }
    }

    /// `Reset` : relit le skin intégré par-dessus les valeurs actuelles, puis inverse si demandé.
    pub fn reset(&mut self, invert: bool) {
        if yaml::unmarshal(STOCK_SKIN_TPL, self).is_err() {
            self.k9s = Style::new();
        }
        if invert {
            self.k9s.invert();
        }
    }

    /// `Load` : valide le skin puis le décode par-dessus les valeurs actuelles.
    ///
    /// # Errors
    /// Fichier illisible, skin refusé par le schéma, ou YAML invalide.
    pub fn load(
        &mut self,
        path: &str,
        invert: bool,
        validator: &Validator,
    ) -> Result<(), SkinError> {
        let bb = fs::read(path)?;
        self.load_bytes(&bb, invert, validator)
    }

    /// [`Self::load`] sur un contenu déjà lu.
    ///
    /// # Errors
    /// Skin refusé par le schéma ou YAML invalide.
    pub fn load_bytes(
        &mut self,
        bb: &[u8],
        invert: bool,
        validator: &Validator,
    ) -> Result<(), SkinError> {
        validator.validate(SchemaKind::Skin, bb)?;
        yaml::unmarshal(bb, self)?;
        if invert {
            self.k9s.invert();
        }
        Ok(())
    }

    /// Couleur de texte du corps.
    #[must_use]
    pub const fn fg_color(&self) -> &Color {
        &self.k9s.body.fg_color
    }

    /// Couleur de fond du corps.
    #[must_use]
    pub const fn bg_color(&self) -> &Color {
        &self.k9s.body.bg_color
    }
}
