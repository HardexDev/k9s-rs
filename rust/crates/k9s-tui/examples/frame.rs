//! Le cadre de k9s avec des données factices : en-tête (cluster, menu, logo), crumbs, flash,
//! barre `:` avec complétion, filtre `/`, une vue empilée, et `!` qui rend le terminal à
//! `$SHELL` (ADR-015).
//!
//! `cargo run -p k9s-tui --example frame`
//!
//! Touches : `:` commande (`yaml`, `pods`, `q`…), `/` filtre, `y` empile une vue, `q`/Échap
//! la dépile (ou quitte depuis la vue de base), `!` shell, `i`/`w`/`e` flash, `s` alerte du
//! logo, `0`-`2` namespaces favoris, Ctrl-E en-tête, Ctrl-G crumbs, Ctrl-C quitter.

use std::sync::mpsc::Sender;
use std::thread;
use std::time::Duration;

use k9s_config::k9s::K9s;
use k9s_tui::action::{KeyAction, KeyActions, favorite_namespace_keys};
use k9s_tui::{
    AppState, ChildCommand, ClusterMeta, Cmd, Completion, Effect, FlashLevel, Key, KeyOutcome,
    MenuHint, Msg, RowStyle, Runtime, Theme, View,
};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Widget};

/// Période de rafraîchissement de l'en-tête en Go (`clusterRefresh`).
const CLUSTER_REFRESH: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq, Eq)]
enum PodAct {
    Namespace(String),
    Yaml,
    Shell,
    Flash(FlashLevel),
    Status,
    Quit,
}

const PODS: [(&str, &str, RowStyle); 8] = [
    ("nginx-7c79c4bf97-2xkqz", "Running", RowStyle::Std),
    ("nginx-7c79c4bf97-9h6tp", "Running", RowStyle::Modified),
    ("redis-0", "ContainerCreating", RowStyle::Pending),
    ("api-5d8f6b7c9-x2v4q", "CrashLoopBackOff", RowStyle::Error),
    ("job-migrate-28411", "Completed", RowStyle::Completed),
    ("worker-6f9c8d7b5-k8s2m", "Running", RowStyle::Added),
    ("old-api-7b9c-zz1", "Terminating", RowStyle::Killed),
    ("coredns-76f75df574-abcde", "Running", RowStyle::Highlight),
];

/// La vue de base : une fausse liste de pods, filtrable.
struct Pods {
    actions: KeyActions<PodAct>,
    filter: String,
    ns: String,
    shell: String,
}

impl Pods {
    fn new(shell: String) -> Self {
        let mut actions = KeyActions::new();
        let favs = ["default".to_owned(), "kube-system".to_owned()];
        for (k, ns) in favorite_namespace_keys(true, &favs) {
            actions.add(k, KeyAction::new(ns.clone(), PodAct::Namespace(ns), true));
        }
        actions.bulk([
            (Key::Char('y'), KeyAction::new("YAML", PodAct::Yaml, true)),
            (Key::Char('!'), KeyAction::new("Shell", PodAct::Shell, true)),
            (
                Key::Char('i'),
                KeyAction::new("Flash Info", PodAct::Flash(FlashLevel::Info), true),
            ),
            (
                Key::Char('w'),
                KeyAction::new("Flash Warn", PodAct::Flash(FlashLevel::Warn), true),
            ),
            (
                Key::Char('e'),
                KeyAction::new("Flash Error", PodAct::Flash(FlashLevel::Err), true),
            ),
            (
                Key::Char('s'),
                KeyAction::new("Logo Status", PodAct::Status, true),
            ),
            (Key::Char('q'), KeyAction::new("Quit", PodAct::Quit, true)),
        ]);
        Self {
            actions,
            filter: String::new(),
            ns: "default".into(),
            shell,
        }
    }
}

impl View for Pods {
    fn name(&self) -> &str {
        "pods"
    }

    fn hints(&self) -> Vec<MenuHint> {
        self.actions.hints()
    }

    fn render(&self, area: Rect, buf: &mut Buffer, theme: &k9s_tui::Theme) {
        let t = &theme.styles.k9s.frame.title;
        let title = format!(" Pods({})[{}] ", self.ns, PODS.len());
        let block = Block::new()
            .borders(Borders::ALL)
            .border_style(Style::new().fg(k9s_tui::theme::color(
                &theme.styles.k9s.frame.border.focus_color,
            )))
            .title(Line::styled(
                title,
                Style::new()
                    .fg(k9s_tui::theme::color(&t.fg_color))
                    .add_modifier(Modifier::BOLD),
            ));
        let inner = block.inner(area);
        block.render(area, buf);
        let header = Style::new()
            .fg(k9s_tui::theme::color(
                &theme.styles.k9s.views.table.header.fg_color,
            ))
            .add_modifier(Modifier::BOLD);
        buf.set_string(
            inner.x + 1,
            inner.y,
            format!("{:<32}{}", "NAME", "STATUS"),
            header,
        );
        let rows = PODS
            .iter()
            .filter(|(n, ..)| n.contains(self.filter.as_str()));
        for (i, (name, status, style)) in rows.enumerate() {
            let y = inner.y + 1 + u16::try_from(i).unwrap_or(u16::MAX);
            if y >= inner.bottom() {
                break;
            }
            buf.set_string(
                inner.x + 1,
                y,
                format!("{name:<32}{status}"),
                theme.row_style(*style),
            );
        }
    }

    fn handle_key(&mut self, key: Key) -> KeyOutcome {
        let Some(a) = self.actions.get(key).map(|a| a.action.clone()) else {
            return KeyOutcome::Ignored;
        };
        let e = match a {
            PodAct::Namespace(ns) => {
                let msg = format!("Viewing pods in namespace {ns}...");
                self.ns = ns;
                Effect::Flash(FlashLevel::Info, msg)
            }
            PodAct::Yaml => Effect::Push(Box::new(Yaml)),
            PodAct::Shell => Effect::Cmd(Cmd::Handover(ChildCommand::new(
                self.shell.clone(),
                Vec::<String>::new(),
            ))),
            PodAct::Flash(l) => Effect::Flash(l, format!("a {l:?} flash message")),
            PodAct::Status => Effect::Status(FlashLevel::Warn, "Warning CPU level!".into()),
            PodAct::Quit => Effect::Cmd(Cmd::Quit),
        };
        KeyOutcome::Handled(vec![e])
    }

    fn filterable(&self) -> bool {
        true
    }

    fn set_filter(&mut self, filter: &str) {
        filter.clone_into(&mut self.filter);
    }
}

/// Une vue empilée, sans données.
struct Yaml;

impl View for Yaml {
    fn name(&self) -> &str {
        "yaml"
    }

    fn hints(&self) -> Vec<MenuHint> {
        vec![MenuHint::new("q", "Back"), MenuHint::new("Esc", "Back")]
    }

    fn render(&self, area: Rect, buf: &mut Buffer, theme: &k9s_tui::Theme) {
        let y = &theme.styles.k9s.views.yaml;
        let block = Block::new().borders(Borders::ALL).title(" YAML ");
        let inner = block.inner(area);
        block.render(area, buf);
        let lines = [
            ("apiVersion", "v1"),
            ("kind", "Pod"),
            ("metadata", ""),
            ("  name", "nginx"),
        ];
        for (i, (k, v)) in lines.iter().enumerate() {
            let row = inner.y + u16::try_from(i).unwrap_or(u16::MAX);
            if row >= inner.bottom() {
                break;
            }
            let (x, _) = buf.set_stringn(
                inner.x + 1,
                row,
                k,
                usize::MAX,
                Style::new().fg(k9s_tui::theme::color(&y.key_color)),
            );
            let (x, _) = buf.set_stringn(
                x,
                row,
                ": ",
                usize::MAX,
                Style::new().fg(k9s_tui::theme::color(&y.colon_color)),
            );
            buf.set_string(
                x,
                row,
                v,
                Style::new().fg(k9s_tui::theme::color(&y.value_color)),
            );
        }
    }

    fn handle_key(&mut self, key: Key) -> KeyOutcome {
        match key {
            Key::Char('q') | Key::Esc => KeyOutcome::Handled(vec![Effect::Pop]),
            _ => KeyOutcome::Ignored,
        }
    }
}

/// Une tâche qui envoie des infos cluster factices, comme `clusterUpdater`.
fn fake_cluster(tx: Sender<Msg>) {
    thread::spawn(move || {
        let cpu = [12, 35, 92, 40, 18];
        let mem = [40, 38, 55, 81, 42];
        for i in 0.. {
            let meta = ClusterMeta {
                context: "kind-dev".into(),
                cluster: "kind-dev".into(),
                user: "kind-dev".into(),
                k9s_version: "v0.60.0".into(),
                k9s_latest: None,
                k8s_version: "v1.33.1".into(),
                cpu: Some(cpu[i % cpu.len()]),
                mem: Some(mem[i % mem.len()]),
            };
            if tx.send(Msg::ClusterInfo(meta)).is_err() {
                return;
            }
            thread::sleep(CLUSTER_REFRESH);
        }
    });
}

fn main() -> std::io::Result<()> {
    let k9s = K9s::new("", "localhost");
    let mut state = AppState::from_k9s(Theme::stock(), &k9s);
    state.completion = Completion {
        aliases: [
            "pods", "po", "pod", "yaml", "deploy", "dp", "svc", "services", "ns", "ctx",
        ]
        .map(String::from)
        .to_vec(),
        namespaces: ["default", "kube-system", "monitoring"]
            .map(String::from)
            .into(),
        contexts: vec!["kind-dev".into(), "kind-prod".into()],
    };
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "sh".into());
    state.push_view(Box::new(Pods::new(shell)));

    let rt = Runtime::new();
    fake_cluster(rt.sender());
    rt.run(&mut state, |s, cmd| match cmd {
        Cmd::Command(line) => {
            let name = line.split_whitespace().next().unwrap_or_default();
            match name {
                "yaml" => s.push_view(Box::new(Yaml)),
                "pods" | "po" | "pod" => {
                    while !s.stack.is_last() {
                        s.pop_view();
                    }
                }
                _ => {
                    s.flash_mut().err(format!("`{line}` command not found"));
                    return;
                }
            }
            s.cmd_history.push(&line);
        }
        Cmd::Persist => s.flash_mut().info("current context config saved"),
        Cmd::Quit
        | Cmd::Handover(_)
        | Cmd::Replay(_)
        | Cmd::Push(_)
        | Cmd::UseContext(_)
        | Cmd::UseNamespace(_)
        | Cmd::Logs(_)
        | Cmd::Details(_)
        | Cmd::Delete(_) => {}
    })
}
