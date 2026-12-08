//! Les vues portées : navigateur de ressources (`view.Browser`), aide (`view.Help`) et vue des
//! alias (`view.Alias`). Elles ne parlent jamais au cluster : leurs données passent par un
//! [`DataSource`] que le binaire fournit.

pub mod browser;
pub mod deltas;
pub mod details;
pub mod dialog;
pub mod help;
pub mod logs;
pub mod ns;
pub mod source;
pub mod table;

pub use browser::{
    Browser, BrowserEnv, CONTEXTS_NAME, Jump, OwnerJump, Spec, apply_template, context_header,
    label_selector_string, target_namespace,
};
pub use deltas::{CellDelta, deltas};
pub use details::{
    DetailKind, DetailRequest, DetailResult, DetailSettings, DetailSource, DetailsView, Pending,
};
pub use dialog::{
    ConfirmDialog, DeleteDialog, DeleteRequest, ErrorDialog, Field, Form, FormEvent, Modal,
    SelectionDialog, cow_talk, delete_message,
};
pub use help::Help;
pub use logs::{LogRequest, LogSettings, LogSource, LogView};
pub use ns::NsState;
pub use source::{DataSource, Fetch, Fetched, Got, Payload, Query};
pub use table::{Colorer, TableView, Title};
