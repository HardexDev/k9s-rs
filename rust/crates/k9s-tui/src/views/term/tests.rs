//! Tests du panneau terminal : un faux processus pour le rendu, les touches et la fin ; un vrai
//! pty sur `/bin/sh` (aucun cluster, environnement explicite).

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use ratatui::style::Color;

use super::*;
use crate::app::{AppState, Cmd, Msg, update};
use crate::views::Help;

/// Faux processus : note ce qui est écrit et les tailles demandées.
#[derive(Default, Clone)]
struct Fake {
    written: Rc<RefCell<Vec<u8>>>,
    sizes: Rc<RefCell<Vec<(u16, u16)>>>,
    exit: Rc<RefCell<Option<Result<(), String>>>>,
    killed: Rc<Cell<bool>>,
}

impl TermProcess for Fake {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.written.borrow_mut().extend_from_slice(bytes);
        Ok(())
    }
    fn resize(&self, rows: u16, cols: u16) {
        self.sizes.borrow_mut().push((rows, cols));
    }
    fn exit(&self) -> Option<Result<(), String>> {
        self.exit.borrow().clone()
    }
    fn kill(&mut self) {
        self.killed.set(true);
    }
}

fn cmd() -> TermCommand {
    TermCommand {
        viewer: "stern".to_owned(),
        target: "team/api".to_owned(),
        ..TermCommand::default()
    }
}

fn fake_view(output: &[u8]) -> (TermView, Fake) {
    let mut p = vt100::Parser::new(24, 80, 0);
    p.process(output);
    let fake = Fake::default();
    let v = TermView::with_process(&cmd(), Arc::new(Mutex::new(p)), Box::new(fake.clone()));
    (v, fake)
}

fn row(buf: &Buffer, y: u16) -> String {
    (0..buf.area.width)
        .map(|x| buf[(x, y)].symbol().to_owned())
        .collect()
}

#[test]
fn encodage_des_touches() {
    let enc = |k| encode_key(k, false);
    assert_eq!(enc(Key::Char('a')), Some(b"a".to_vec()));
    assert_eq!(enc(Key::Char('é')), Some("é".as_bytes().to_vec()));
    assert_eq!(enc(Key::Char(':')), Some(b":".to_vec()));
    assert_eq!(enc(Key::Ctrl('c')), Some(vec![3]));
    assert_eq!(enc(Key::Ctrl('a')), Some(vec![1]));
    assert_eq!(enc(Key::Ctrl('z')), Some(vec![26]));
    assert_eq!(enc(Key::Ctrl(' ')), Some(vec![0]));
    assert_eq!(enc(Key::Ctrl('\\')), Some(vec![0x1c]));
    assert_eq!(enc(Key::Alt('x')), Some(b"\x1bx".to_vec()));
    assert_eq!(enc(Key::Enter), Some(b"\r".to_vec()));
    assert_eq!(enc(Key::Backspace), Some(vec![0x7f]));
    assert_eq!(enc(Key::Tab), Some(b"\t".to_vec()));
    assert_eq!(enc(Key::BackTab), Some(b"\x1b[Z".to_vec()));
    assert_eq!(enc(Key::Esc), Some(vec![0x1b]));
    assert_eq!(enc(Key::Up), Some(b"\x1b[A".to_vec()));
    assert_eq!(enc(Key::Down), Some(b"\x1b[B".to_vec()));
    assert_eq!(enc(Key::Right), Some(b"\x1b[C".to_vec()));
    assert_eq!(enc(Key::Left), Some(b"\x1b[D".to_vec()));
    assert_eq!(enc(Key::Home), Some(b"\x1b[H".to_vec()));
    assert_eq!(enc(Key::End), Some(b"\x1b[F".to_vec()));
    assert_eq!(enc(Key::PgUp), Some(b"\x1b[5~".to_vec()));
    assert_eq!(enc(Key::PgDn), Some(b"\x1b[6~".to_vec()));
    assert_eq!(enc(Key::Delete), Some(b"\x1b[3~".to_vec()));
    assert_eq!(enc(Key::Insert), Some(b"\x1b[2~".to_vec()));
    assert_eq!(enc(Key::ShiftLeft), Some(b"\x1b[1;2D".to_vec()));
    assert_eq!(enc(Key::F(1)), Some(b"\x1bOP".to_vec()));
    assert_eq!(enc(Key::F(4)), Some(b"\x1bOS".to_vec()));
    assert_eq!(enc(Key::F(5)), Some(b"\x1b[15~".to_vec()));
    assert_eq!(enc(Key::F(10)), Some(b"\x1b[21~".to_vec()));
    assert_eq!(enc(Key::F(12)), Some(b"\x1b[24~".to_vec()));
    assert_eq!(enc(Key::F(13)), None);
    // Mode curseur applicatif (DECCKM), demandé par less ou lnav.
    assert_eq!(encode_key(Key::Up, true), Some(b"\x1bOA".to_vec()));
    assert_eq!(encode_key(Key::End, true), Some(b"\x1bOF".to_vec()));
    assert_eq!(encode_key(Key::PgUp, true), Some(b"\x1b[5~".to_vec()));
}

#[test]
fn rendu_de_l_ecran_vt100() {
    let (v, fake) = fake_view(b"\x1b[31mrouge\x1b[0m ok\r\nligne 2");
    let theme = Theme::stock();
    let area = Rect::new(0, 0, 30, 6);
    let mut buf = Buffer::empty(area);
    v.render(area, &mut buf, &theme);
    assert!(
        row(&buf, 0).contains("logs <stern> team/api"),
        "{}",
        row(&buf, 0)
    );
    assert!(row(&buf, 1).starts_with("│rouge ok"), "{}", row(&buf, 1));
    assert!(row(&buf, 2).starts_with("│ligne 2"), "{}", row(&buf, 2));
    assert_eq!(buf[(1, 1)].fg, Color::Indexed(1), "couleur de l'outil");
    assert_eq!(buf[(7, 1)].fg, Color::Reset);
    assert_eq!(
        *fake.sizes.borrow(),
        [(4, 28)],
        "pty mis à la taille de la zone intérieure"
    );
    v.render(area, &mut buf, &theme);
    assert_eq!(fake.sizes.borrow().len(), 1, "taille inchangée : rien");
    assert_eq!(v.title(), "logs <stern> team/api");
    assert_eq!(v.name(), TERM_NAME);
}

#[test]
fn rendu_dans_le_cadre_de_l_application() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let (v, _fake) = fake_view(b"stern says hi");
    let mut st = AppState::default();
    st.push_view(Box::new(Help::new(Vec::new())));
    st.push_view(Box::new(v));
    let mut term = Terminal::new(TestBackend::new(100, 30)).expect("terminal");
    term.draw(|f| crate::frame::view(&st, f)).expect("draw");
    let screen: String = (0..30)
        .map(|y| row(term.backend().buffer(), y))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(screen.contains("stern says hi"), "{screen}");
    assert!(screen.contains("<logs>"), "fil d'Ariane : {screen}");
}

#[test]
fn toutes_les_touches_vont_a_l_outil() {
    let (v, fake) = fake_view(b"");
    let mut st = AppState::default();
    st.push_view(Box::new(Help::new(Vec::new())));
    st.push_view(Box::new(v));
    let keys = [
        Key::Char(':'),
        Key::Char('/'),
        Key::Char('?'),
        Key::Esc,
        Key::Ctrl('c'),
        Key::Char('q'),
        Key::Ctrl('a'),
        Key::Char('['),
        Key::Char('-'),
        Key::Enter,
    ];
    for k in keys {
        let cmds = update(&mut st, Msg::Key(k));
        assert!(cmds.is_empty(), "{k:?} : {cmds:?}");
    }
    assert_eq!(*fake.written.borrow(), b":/?\x1b\x03q\x01[-\r");
    assert_eq!(st.stack.crumbs(), ["help", TERM_NAME], "la vue reste");
    assert!(!st.in_cmd_mode(), "pas de barre `:`");

    // Sans capture, `:` ouvre la barre et Ctrl-C quitte.
    let mut st = AppState::default();
    st.push_view(Box::new(Help::new(Vec::new())));
    assert!(update(&mut st, Msg::Key(Key::Char(':'))).is_empty());
    assert!(st.in_cmd_mode());
    assert_eq!(update(&mut st, Msg::Key(Key::Ctrl('c'))), [Cmd::Quit]);
}

#[test]
fn fin_de_l_outil_et_arret() {
    let (v, fake) = fake_view(b"");
    let mut st = AppState::default();
    st.push_view(Box::new(Help::new(Vec::new())));
    st.push_view(Box::new(v));
    update(&mut st, Msg::Tick(Instant::now()));
    assert_eq!(st.stack.len(), 2, "tourne encore");
    *fake.exit.borrow_mut() = Some(Err("exit status 3".to_owned()));
    update(&mut st, Msg::Tick(Instant::now()));
    assert_eq!(st.stack.crumbs(), ["help"], "dépilée");
    assert_eq!(
        st.flash().message(),
        Some((FlashLevel::Err, "Log viewer stern failed: exit status 3"))
    );
    assert!(fake.killed.get(), "lâchée : kill (sans effet, déjà finie)");

    let (v, fake) = fake_view(b"");
    let mut st = AppState::default();
    st.push_view(Box::new(Help::new(Vec::new())));
    st.push_view(Box::new(v));
    *fake.exit.borrow_mut() = Some(Ok(()));
    update(&mut st, Msg::Tick(Instant::now()));
    assert_eq!(st.stack.crumbs(), ["help"]);
    assert_eq!(st.flash().message(), None, "code 0 : pas de flash");

    let (v, fake) = fake_view(b"");
    let mut st = AppState::default();
    st.push_view(Box::new(Help::new(Vec::new())));
    st.push_view(Box::new(v));
    st.stack.clear();
    assert!(
        fake.killed.get(),
        "pile vidée (changement de vue) : processus tué"
    );
}

/// Attend `cond` en suivant les réveils du panneau, 10 s au plus.
fn wait_for(rx: &mpsc::Receiver<()>, mut cond: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if cond() {
            return true;
        }
        let _ = rx.recv_timeout(Duration::from_millis(50));
    }
    cond()
}

fn sh(script: &str) -> TermCommand {
    TermCommand {
        program: "/bin/sh".to_owned(),
        args: vec!["-c".to_owned(), script.to_owned()],
        env: vec![
            ("PATH".to_owned(), "/usr/bin:/bin".to_owned()),
            ("TERM".to_owned(), "xterm-256color".to_owned()),
            ("HOME".to_owned(), "/".to_owned()),
        ],
        cwd: Some("/".to_owned()),
        viewer: "sh".to_owned(),
        target: "team/api".to_owned(),
    }
}

fn waker() -> (Wake, mpsc::Receiver<()>) {
    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(tx);
    let wake: Wake = Arc::new(move || {
        let _ = lock(&tx).send(());
    });
    (wake, rx)
}

#[test]
fn vrai_pty_sortie_touches_et_fin() {
    let (wake, rx) = waker();
    let v = TermView::spawn(
        &sh("printf 'bonjour %s\\r\\n' \"$TERM\"; read x; printf 'lu:%s' \"$x\"; exit 3"),
        Some(wake),
    )
    .expect("pty");
    let mut st = AppState::default();
    st.push_view(Box::new(Help::new(Vec::new())));
    st.push_view(Box::new(v));
    let contents = |st: &AppState| {
        let mut buf = Buffer::empty(Rect::new(0, 0, 40, 8));
        st.stack
            .top()
            .expect("vue")
            .render(buf.area, &mut buf, &Theme::stock());
        (0..8).map(|y| row(&buf, y)).collect::<Vec<_>>().join("\n")
    };
    assert!(
        wait_for(&rx, || contents(&st).contains("bonjour xterm-256color")),
        "{}",
        contents(&st)
    );
    for k in [Key::Char('o'), Key::Char('k'), Key::Enter] {
        update(&mut st, Msg::Key(k));
    }
    assert!(
        wait_for(&rx, || {
            update(&mut st, Msg::Tick(Instant::now()));
            st.stack.len() == 1
        }),
        "le panneau se dépile à la fin de l'outil"
    );
    assert_eq!(
        st.flash().message(),
        Some((FlashLevel::Err, "Log viewer sh failed: exit status 3"))
    );
}

#[test]
fn vrai_pty_redimensionne() {
    let (wake, rx) = waker();
    let v = TermView::spawn(&sh("read x; stty size; read y"), Some(wake)).expect("pty");
    let mut buf = Buffer::empty(Rect::new(0, 0, 50, 12));
    v.render(buf.area, &mut buf, &Theme::stock());
    let mut v = v;
    v.handle_key(Key::Enter);
    assert!(
        wait_for(&rx, || v.contents().contains("10 48")),
        "{:?}",
        v.contents()
    );
    assert!(!v.finished());
    drop(v);
}

#[test]
fn vrai_pty_ctrl_c_n_est_pas_un_echec() {
    let (wake, rx) = waker();
    let v = TermView::spawn(&sh("printf pret; sleep 30"), Some(wake)).expect("pty");
    let mut st = AppState::default();
    st.push_view(Box::new(Help::new(Vec::new())));
    st.push_view(Box::new(v));
    let ready = |st: &AppState| {
        let mut buf = Buffer::empty(Rect::new(0, 0, 20, 4));
        st.stack
            .top()
            .expect("vue")
            .render(buf.area, &mut buf, &Theme::stock());
        row(&buf, 1).contains("pret")
    };
    assert!(wait_for(&rx, || ready(&st)), "sortie avant Ctrl-C");
    update(&mut st, Msg::Key(Key::Ctrl('c')));
    assert!(
        wait_for(&rx, || {
            update(&mut st, Msg::Tick(Instant::now()));
            st.stack.len() == 1
        }),
        "Ctrl-C va à l'outil, qui se termine"
    );
    assert_eq!(st.flash().message(), None, "tué par SIGINT : pas de flash");
}

#[test]
fn programme_introuvable() {
    let mut c = sh("");
    c.program = "/nowhere/stern".to_owned();
    c.viewer = "stern".to_owned();
    let err = TermView::spawn(&c, None).expect_err("introuvable");
    assert!(err.starts_with("stern: "), "{err}");
}
