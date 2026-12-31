//! Estado da aplicação e tratamento de teclas.

use crate::i18n::{tr, tf};
use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::thread::JoinHandle;

use base64::Engine;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Position, Rect};
use ratatui::widgets::ListState;

use crate::archive;
use crate::caches;
use crate::command;
use crate::config::Config;
use crate::guard::{Guard, Verdict};
use crate::ops::{self, Ctx, OpResult, Undo};
use crate::panel::Panel;
use crate::sidebar::{self, Focus, Item, SIDE, TABS, Tab};
use crate::sizes::{Size, Sizes};
use crate::tools::{self, Row, clean};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Help, Settings, Palette, Quit, SwitchPanel, PrevPanel, DualPanel, Preview,
    FocusFiles, FocusPlaces, FocusMarks, FocusDisks, PrevTab, NextTab,
    Up, Down, PageUp, PageDown, Top, Bottom, Parent, Enter, Back, Forward, Home, GoTo, Reload,
    Select, SelectAll, Invert, SelectGlob, ClearSelection,
    Hidden, Sort, Reverse, Filter, Git,
    Copy, Cut, Paste, CopyOther, MoveOther, Rename, BulkRename,
    NewFile, NewDir, Symlink, Hardlink,
    Trash, Delete, TrashView, Undo,
    Chmod, Chown, Properties, Checksum,
    Find, Grep, DiskUsage, Caches, Duplicates, Mounts, Compare,
    Compress, Extract,
    Edit, View, Open, Command, Shell, CopyPath,
    Bookmark, Bookmarks,
}

/// (ação, teclas mostradas, descrição). Alimenta a ajuda e a paleta.
pub const ACTIONS: &[(Action, &str, &str, &str)] = &[
    (Action::Help, "? F1", "Help", "Ajuda"),
    (Action::Palette, ":", "Command palette", "Paleta de comandos"),
    (Action::Quit, "q", "Quit", "Sair"),
    (Action::SwitchPanel, "Tab", "Next panel", "Próximo painel"),
    (Action::PrevPanel, "Shift+Tab", "Previous panel", "Painel anterior"),
    (Action::FocusFiles, "1", "Go to Files", "Ir para Arquivos"),
    (Action::FocusPlaces, "2", "Go to Places", "Ir para Locais"),
    (Action::FocusMarks, "3", "Go to Bookmarks", "Ir para Favoritos"),
    (Action::FocusDisks, "4", "Go to Disks", "Ir para Discos"),
    (Action::PrevTab, "{", "Previous tab (right)", "Aba anterior (direita)"),
    (Action::NextTab, "}", "Next tab (right)", "Próxima aba (direita)"),
    (Action::DualPanel, "w", "One / two panels", "Um / dois painéis"),
    (Action::Preview, "v", "Toggle preview", "Ligar/desligar pré-visualização"),
    (Action::Up, "↑ k", "Cursor up", "Subir o cursor"),
    (Action::Down, "↓ j", "Cursor down", "Descer o cursor"),
    (Action::PageUp, "PgUp", "Page up", "Página acima"),
    (Action::PageDown, "PgDn", "Page down", "Página abaixo"),
    (Action::Top, "Home", "First item", "Primeiro item"),
    (Action::Bottom, "End", "Last item", "Último item"),
    (Action::Parent, "← h Bksp", "Parent folder", "Pasta acima"),
    (Action::Enter, "→ l Enter", "Enter folder / open file", "Entrar na pasta / abrir arquivo"),
    (Action::Back, "[", "History: back", "Histórico: voltar"),
    (Action::Forward, "]", "History: forward", "Histórico: avançar"),
    (Action::Home, "~", "Go to HOME", "Ir para o HOME"),
    (Action::GoTo, "g", "Go to a path", "Ir para um caminho"),
    (Action::Reload, "F5 Ctrl+r", "Reload", "Recarregar"),
    (Action::Select, "Space", "Mark item", "Marcar item"),
    (Action::SelectAll, "a", "Mark all", "Marcar tudo"),
    (Action::Invert, "A", "Invert marks", "Inverter marcação"),
    (Action::SelectGlob, "*", "Mark by pattern (*.log)", "Marcar por padrão (*.log)"),
    (Action::ClearSelection, "Esc", "Unmark / clear filter / cancel", "Desmarcar / limpar filtro / cancelar"),
    (Action::Hidden, ".", "Show hidden files", "Mostrar ocultos"),
    (Action::Sort, "s", "Change sort order", "Alternar ordenação"),
    (Action::Reverse, "S", "Reverse sort order", "Inverter ordenação"),
    (Action::Filter, "/", "Filter the list", "Filtrar a lista"),
    (Action::Git, "G", "Git markers (trusted repos)", "Marcadores git (repos confiáveis)"),
    (Action::Copy, "y", "Copy", "Copiar para a área do app"),
    (Action::Cut, "x", "Cut", "Recortar"),
    (Action::Paste, "p", "Paste here", "Colar aqui"),
    (Action::CopyOther, "c", "Copy to the other panel", "Copiar para o outro painel"),
    (Action::MoveOther, "m", "Move to the other panel", "Mover para o outro painel"),
    (Action::Rename, "r F2", "Rename", "Renomear"),
    (Action::BulkRename, "R", "Bulk rename in $EDITOR", "Renomear em massa no $EDITOR"),
    (Action::NewFile, "n", "New file", "Novo arquivo"),
    (Action::NewDir, "N F7", "New folder", "Nova pasta"),
    (Action::Symlink, "L", "Create a symbolic link to the item", "Criar link simbólico do item"),
    (Action::Hardlink, "K", "Create a hard link to the item", "Criar hardlink do item"),
    (Action::Trash, "d Del", "Move to trash", "Mover para a lixeira"),
    (Action::Delete, "D", "Delete permanently", "Excluir permanentemente"),
    (Action::TrashView, "T", "Trash (restore / purge)", "Lixeira (restaurar / apagar)"),
    (Action::Undo, "u", "Undo last operation", "Desfazer última operação"),
    (Action::Chmod, "P", "Permissions (chmod)", "Permissões (chmod)"),
    (Action::Chown, "O", "Owner and group (chown)", "Dono e grupo (chown)"),
    (Action::Properties, "i", "Properties", "Propriedades"),
    (Action::Checksum, "H", "Checksums md5/sha256/sha512", "Checksums md5/sha256/sha512"),
    (Action::Find, "f", "Find files by name", "Buscar arquivos por nome"),
    (Action::Grep, "F", "Search text in files", "Buscar texto nos arquivos"),
    (Action::DiskUsage, "U", "Disk usage", "Uso de disco"),
    (Action::Caches, "W", "Package manager caches", "Caches de gerenciadores de pacotes"),
    (Action::Duplicates, "Q", "Duplicate files", "Arquivos duplicados"),
    (Action::Mounts, "M", "Disks and mounts", "Discos e montagens"),
    (Action::Compare, "=", "Compare two items", "Comparar dois itens"),
    (Action::Compress, "z", "Compress", "Compactar"),
    (Action::Extract, "Z", "Extract into a new folder", "Extrair para pasta nova"),
    (Action::Edit, "e F4", "Edit in $EDITOR", "Editar no $EDITOR"),
    (Action::View, "V F3", "View in $PAGER", "Ver no $PAGER"),
    (Action::Open, "o", "Open with default application", "Abrir com o programa padrão"),
    (Action::Command, "!", "Run command (no guardrails)", "Executar comando (sem guardrails)"),
    (Action::Shell, "t", "Open shell here (no guardrails)", "Abrir shell aqui (sem guardrails)"),
    (Action::CopyPath, "C", "Copy path to clipboard", "Copiar caminho para o clipboard"),
    (Action::Settings, ",", "Settings: theme, language", "Configurações: tema, idioma"),
    (Action::Bookmark, "b", "Bookmark this folder", "Favoritar esta pasta"),
    (Action::Bookmarks, "B '", "Bookmarks", "Favoritos"),
];

/// (primeira ação do grupo em `ACTIONS`, nome do grupo).
const SECTIONS: &[(Action, &str, &str)] = &[
    (Action::Help, "General", "Geral"),
    (Action::Up, "Navigation", "Navegação"),
    (Action::Select, "Marking", "Marcação"),
    (Action::Hidden, "View", "Exibição"),
    (Action::Copy, "Files", "Arquivos"),
    (Action::Trash, "Trash", "Lixeira"),
    (Action::Chmod, "Information", "Informações"),
    (Action::Find, "Analysis", "Análise"),
    (Action::Compress, "Archives", "Compactados"),
    (Action::Edit, "Open", "Abrir"),
    (Action::Bookmark, "Bookmarks", "Favoritos"),
];

pub fn section_of(action: Action) -> &'static str {
    let mut section = "";
    for (a, ..) in ACTIONS {
        if let Some(s) = SECTIONS.iter().find(|s| s.0 == *a) {
            section = tr(s.1, s.2);
        }
        if *a == action {
            break;
        }
    }
    section
}

/// Minúsculas e sem acentos, para "permissoes" achar "Permissões".
fn fold(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' => 'a',
            'é' | 'ê' => 'e',
            'í' => 'i',
            'ó' | 'ô' | 'õ' => 'o',
            'ú' => 'u',
            'ç' => 'c',
            c => c,
        })
        .collect()
}

/// Comandos que contêm todas as palavras digitadas.
pub fn palette_matches(query: &str) -> Vec<&'static (Action, &'static str, &'static str, &'static str)> {
    let query = fold(query);
    ACTIONS
        .iter()
        .filter(|(a, _, en, pt)| {
            let text = fold(&format!("{} {}", tr(en, pt), section_of(*a)));
            query.split_whitespace().all(|w| text.contains(w))
        })
        .collect()
}

fn action_for(key: KeyEvent) -> Option<Action> {
    use Action::*;
    if key.modifiers.contains(KeyModifiers::CONTROL) {
        return match key.code {
            KeyCode::Char('c') => Some(Quit),
            KeyCode::Char('r') => Some(Reload),
            _ => None,
        };
    }
    Some(match key.code {
        KeyCode::F(1) => Help,
        KeyCode::F(2) => Rename,
        KeyCode::F(3) => View,
        KeyCode::F(4) => Edit,
        KeyCode::F(5) => Reload,
        KeyCode::F(7) => NewDir,
        KeyCode::Tab => SwitchPanel,
        KeyCode::BackTab => PrevPanel,
        KeyCode::Up => Up,
        KeyCode::Down => Down,
        KeyCode::PageUp => PageUp,
        KeyCode::PageDown => PageDown,
        KeyCode::Home => Top,
        KeyCode::End => Bottom,
        KeyCode::Left | KeyCode::Backspace => Parent,
        KeyCode::Right | KeyCode::Enter => Enter,
        KeyCode::Delete => Trash,
        KeyCode::Esc => ClearSelection,
        KeyCode::Char(c) => match c {
            '?' => Help, ':' => Palette, 'q' => Quit, 'w' => DualPanel, 'v' => Preview,
            'k' => Up, 'j' => Down, 'h' => Parent, 'l' => Enter, '[' => Back, ']' => Forward,
            '~' => Home, 'g' => GoTo, ' ' => Select, 'a' => SelectAll, 'A' => Invert,
            '*' => SelectGlob, '.' => Hidden, 's' => Sort, 'S' => Reverse, '/' => Filter, 'G' => Git,
            'y' => Copy, 'x' => Cut, 'p' => Paste, 'c' => CopyOther, 'm' => MoveOther,
            'r' => Rename, 'R' => BulkRename, 'n' => NewFile, 'N' => NewDir, 'L' => Symlink,
            'K' => Hardlink, 'd' => Trash, 'D' => Delete, 'T' => TrashView, 'u' => Undo,
            'P' => Chmod, 'O' => Chown, 'i' => Properties, 'H' => Checksum, 'f' => Find, 'F' => Grep,
            'U' => DiskUsage, 'W' => Caches, 'Q' => Duplicates, 'M' => Mounts, '=' => Compare, 'z' => Compress,
            'Z' => Extract, 'e' => Edit, 'V' => View, 'o' => Open, '!' => Command, 't' => Shell,
            '1' => FocusFiles, '2' => FocusPlaces, '3' => FocusMarks, '4' => FocusDisks,
            '{' => PrevTab, '}' => NextTab, 'C' => CopyPath, ',' => Settings, 'b' => Bookmark, 'B' | '\'' => Bookmarks,
            _ => return None,
        },
        _ => return None,
    })
}

/// Operação que passa pelos guardrails antes de executar.
#[derive(Clone)]
pub enum Op {
    Trash(Vec<PathBuf>),
    Delete(Vec<PathBuf>),
    Paste { items: Vec<PathBuf>, dst: PathBuf, cut: bool },
    Rename(PathBuf, String),
    BulkRename(Vec<(PathBuf, String)>),
    NewFile(PathBuf, String),
    NewDir(PathBuf, String),
    Link { target: PathBuf, dir: PathBuf, name: String, hard: bool },
    Chmod(Vec<PathBuf>, u32, bool),
    Chown(Vec<PathBuf>, Option<u32>, Option<u32>, bool),
    Compress(Vec<PathBuf>, PathBuf, String),
    Extract(Vec<PathBuf>, PathBuf),
    Restore(trash::TrashItem),
    Purge(trash::TrashItem),
    PurgeAll(Vec<trash::TrashItem>),
}

impl Op {
    pub fn verdicts(&self, g: &Guard) -> Vec<Verdict> {
        let remove = |v: &[PathBuf]| v.iter().map(|p| g.check_remove(p)).collect::<Vec<_>>();
        match self {
            Op::Trash(v) | Op::Delete(v) => remove(v),
            Op::Paste { items, dst, cut } => {
                let mut out = if *cut { remove(items) } else { Vec::new() };
                out.push(g.check_into(dst));
                out
            }
            Op::Rename(p, _) => vec![g.check_remove(p)],
            Op::BulkRename(plan) => plan.iter().map(|(p, _)| g.check_remove(p)).collect(),
            Op::NewFile(d, _) | Op::NewDir(d, _) => vec![g.check_into(d)],
            Op::Link { target, dir, hard, .. } => {
                let mut out = vec![g.check_into(dir)];
                if *hard {
                    out.push(g.check_modify(target));
                }
                out
            }
            Op::Chmod(v, ..) | Op::Chown(v, ..) => v.iter().map(|p| g.check_modify(p)).collect(),
            Op::Compress(_, d, _) | Op::Extract(_, d) => vec![g.check_into(d)],
            // Validados em `ops::restore`; a lixeira já saiu das áreas protegidas.
            Op::Restore(_) | Op::Purge(_) | Op::PurgeAll(_) => Vec::new(),
        }
    }

    /// Executa. `confirmed` indica que o usuário aceitou os avisos.
    fn run(self, g: &Guard, confirmed: bool, ctx: &Ctx) -> Done {
        let mut errors = Vec::new();
        let mut undo = None;
        let mut focus = None;
        let message;
        // Aplica `f` a cada item, acumulando erros sem abortar os demais.
        fn each<T>(items: &[PathBuf], ctx: &Ctx, errors: &mut Vec<String>, mut f: impl FnMut(&Path) -> OpResult<T>) -> Vec<T> {
            let mut ok = Vec::new();
            for p in items {
                if let Err(e) = ctx.check() {
                    errors.push(e);
                    break;
                }
                ctx.say(p.display().to_string());
                match f(p) {
                    Ok(v) => ok.push(v),
                    Err(e) => errors.push(e),
                }
            }
            ok
        }
        macro_rules! single {
            ($result:expr, $msg:expr, $undo:expr) => {{
                match $result {
                    Ok(path) => {
                        undo = Some($undo(path.clone()));
                        focus = Some(path);
                        message = $msg.to_string();
                    }
                    Err(e) => {
                        errors.push(e);
                        message = String::new();
                    }
                }
            }};
        }
        match self {
            Op::Trash(v) => {
                let done = each(&v, ctx, &mut errors, |p| ops::trash(g, p, confirmed));
                message = tf!("{} item(s) moved to trash", "{} item(ns) na lixeira", done.len());
                undo = (!done.is_empty()).then_some(Undo::Restore(done));
            }
            Op::Delete(v) => {
                let done = each(&v, ctx, &mut errors, |p| ops::delete_permanent(g, p, confirmed));
                message = tf!("{} item(s) permanently deleted", "{} item(ns) excluídos permanentemente", done.len());
            }
            Op::Paste { items, dst, cut } => {
                let done = each(&items, ctx, &mut errors, |p| {
                    let out = if cut {
                        ops::move_into(g, p, &dst, confirmed, ctx)?
                    } else {
                        ops::copy(g, p, &dst, confirmed, ctx)?
                    };
                    Ok((out, p.to_path_buf()))
                });
                message = format!("{} item(ns) {}", done.len(), if cut { tr("moved", "movidos") } else { tr("copied", "copiados") });
                focus = done.first().map(|d| d.0.clone());
                if !done.is_empty() {
                    undo = Some(if cut {
                        Undo::MoveBack(done)
                    } else {
                        Undo::TrashCopies(done.into_iter().map(|d| d.0).collect())
                    });
                }
            }
            Op::Rename(p, name) => {
                single!(ops::rename(g, &p, &name, confirmed), tr("renamed", "renomeado"), |new| Undo::MoveBack(vec![(new, p.clone())]))
            }
            Op::BulkRename(plan) => match ops::bulk_rename(g, &plan, confirmed) {
                Ok(pairs) => {
                    message = tf!("{} item(s) renamed", "{} item(ns) renomeados", pairs.len());
                    undo = Some(Undo::MoveBack(pairs));
                }
                Err(e) => {
                    errors.push(e);
                    message = String::new();
                }
            },
            Op::NewFile(d, n) => single!(ops::create_file(g, &d, &n, confirmed), tr("file created", "arquivo criado"), Undo::RemoveNew),
            Op::NewDir(d, n) => single!(ops::mkdir(g, &d, &n, confirmed), tr("folder created", "pasta criada"), Undo::RemoveNew),
            Op::Link { target, dir, name, hard } => {
                let r = if hard {
                    ops::hardlink(g, &target, &dir, &name, confirmed)
                } else {
                    ops::symlink(g, &target, &dir, &name, confirmed)
                };
                single!(r, tr("link created", "link criado"), Undo::RemoveNew)
            }
            Op::Chmod(v, mode, rec) => {
                let old: Vec<_> = each(&v, ctx, &mut errors, |p| ops::chmod(g, p, mode, rec, confirmed))
                    .into_iter()
                    .flatten()
                    .collect();
                message = tf!("permissions {mode:o} applied to {} item(s)", "permissões {mode:o} aplicadas em {} item(ns)", old.len());
                undo = (!old.is_empty()).then_some(Undo::Chmod(old));
            }
            Op::Chown(v, uid, gid, rec) => {
                let done = each(&v, ctx, &mut errors, |p| ops::chown(g, p, uid, gid, rec, confirmed));
                message = tf!("owner changed on {} item(s)", "dono alterado em {} item(ns)", done.len());
            }
            Op::Compress(v, dir, name) => single!(
                archive::compress(g, &v, &dir, &name, confirmed, ctx),
                tr("compressed", "compactado"),
                |p| Undo::TrashCopies(vec![p])
            ),
            Op::Extract(v, dir) => {
                let done = each(&v, ctx, &mut errors, |p| archive::extract(g, p, &dir, confirmed, ctx));
                message = tf!("{} archive(s) extracted", "{} arquivo(s) extraídos", done.len());
                focus = done.first().cloned();
                undo = (!done.is_empty()).then_some(Undo::TrashCopies(done));
            }
            Op::Restore(item) => match ops::restore(g, item, confirmed) {
                Ok(()) => message = tr("restored", "restaurado").into(),
                Err(e) => {
                    errors.push(e);
                    message = String::new();
                }
            },
            Op::Purge(item) => return Op::PurgeAll(vec![item]).run(g, confirmed, ctx),
            Op::PurgeAll(items) => {
                let n = items.len();
                match trash::os_limited::purge_all(items) {
                    Ok(()) => message = tf!("{n} item(s) purged from trash", "{n} item(ns) apagados da lixeira"),
                    Err(e) => {
                        errors.push(e.to_string());
                        message = String::new();
                    }
                }
            }
        }
        Done { message, errors, undo, focus, rows: None, changed: true }
    }
}

/// Resultado de um trabalho em segundo plano.
#[derive(Default)]
pub struct Done {
    message: String,
    errors: Vec<String>,
    undo: Option<Undo>,
    focus: Option<PathBuf>,
    rows: Option<(String, Vec<Row>)>,
    /// Um comando pode ter mexido no disco mesmo devolvendo uma lista.
    changed: bool,
}

struct Job {
    label: String,
    ctx: Ctx,
    rx: Receiver<Done>,
    thread: JoinHandle<()>,
}

#[derive(Clone)]
pub enum InputKind {
    Filter, GoTo, SelectGlob, Find, Grep, Command,
    Rename(PathBuf), NewFile, NewDir,
    Link { target: PathBuf, hard: bool },
    Chmod(Vec<PathBuf>), Chown(Vec<PathBuf>), Compress(Vec<PathBuf>),
}

pub struct Input {
    pub title: String,
    pub text: Vec<char>,
    pub cursor: usize,
    pub kind: InputKind,
}

pub struct Confirm {
    pub lines: Vec<String>,
    /// Palavra a digitar; `None` aceita apenas s/n.
    pub word: Option<&'static str>,
    pub typed: String,
    op: Option<Op>,
    guard_confirmed: bool,
}

#[derive(PartialEq, Clone, Copy)]
pub enum ListKind {
    Help, Palette, Results, Trash, Bookmarks, Settings,
}

pub struct ListView {
    pub title: String,
    pub rows: Vec<Row>,
    pub cursor: usize,
    pub kind: ListKind,
    /// Texto digitado na paleta.
    pub query: String,
    trash: Vec<trash::TrashItem>,
}

pub enum Mode {
    Normal,
    Input(Input),
    Confirm(Confirm),
    List(ListView),
}

/// Programas externos que precisam do terminal.
pub enum External {
    Edit(PathBuf),
    View(PathBuf),
    Shell(PathBuf),
    Command(PathBuf, String),
    BulkRename(Vec<PathBuf>),
}

/// Item da aba "Uso".
pub struct Usage {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub bytes: u64,
    pub size: Option<Size>,
}

#[derive(Default)]
pub struct PreviewData {
    path: PathBuf,
    tab: Option<Tab>,
    /// Carga pendente: só começa quando o cursor para por um instante.
    wait_since: Option<std::time::Instant>,
    rx: Option<Receiver<Vec<String>>>,
    pub loading: bool,
    pub lines: Vec<String>,
    pub usage: Vec<Usage>,
}

/// Áreas clicáveis, registradas a cada desenho.
#[derive(Clone, Copy)]
pub enum Zone {
    Files { panel: usize, offset: usize },
    Side { focus: Focus, offset: usize },
    Tab(Tab),
}

pub struct App {
    pub focus: Focus,
    pub tab: Tab,
    pub side: [Vec<Item>; 3],
    pub side_state: [ListState; 3],
    pub zones: Vec<(Rect, Zone)>,
    last_click: Option<(Position, std::time::Instant)>,
    /// Leituras de pré-visualização em andamento.
    loaders: Arc<AtomicUsize>,
    pub guard: Guard,
    pub config: Config,
    config_file: PathBuf,
    pub panels: [Panel; 2],
    pub active: usize,
    pub dual: bool,
    pub preview_on: bool,
    pub preview: PreviewData,
    pub mode: Mode,
    pub status: String,
    pub status_error: bool,
    pub clipboard: (Vec<PathBuf>, bool),
    pub page: usize,
    pub external: Option<External>,
    pub quit: bool,
    job: Option<Job>,
    undo: Vec<Undo>,
    bookmarks_file: PathBuf,
    sizes: Sizes,
    /// Comandos já executados e posição ao navegar neles.
    history: Vec<String>,
    history_pos: usize,
}

impl App {
    pub fn new(start: PathBuf) -> Self {
        let guard = Guard::system();
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| guard.home().join(".config"));
        let config_file = config.join("tatu/config");
        // Os testes não dependem das preferências de quem os roda.
        let settings = if cfg!(test) { Config::default() } else { Config::load(&config_file) };
        settings.apply();
        let status = if unsafe { libc::getuid() } == 0 {
            tr("WARNING: running as root. Avoid it; guardrails get stricter.", "ATENÇÃO: executando como root. Evite; os guardrails ficam mais restritos.").into()
        } else {
            tr("? help   : commands   , settings   q quit", "? ajuda   : comandos   q sair").into()
        };
        let mut app = App {
            focus: Focus::Files,
            tab: Tab::Content,
            side: Default::default(),
            side_state: Default::default(),
            zones: Vec::new(),
            last_click: None,
            loaders: Default::default(),
            panels: [Panel::new(start.clone()), Panel::new(start)].map(|mut p| {
                p.hidden = settings.show_hidden;
                p.apply();
                p
            }),
            config: settings,
            config_file,
            guard,
            active: 0,
            dual: false,
            preview_on: true,
            preview: Default::default(),
            mode: Mode::Normal,
            status,
            status_error: false,
            clipboard: (Vec::new(), false),
            page: 10,
            external: None,
            quit: false,
            job: None,
            undo: Vec::new(),
            bookmarks_file: config.join("tatu/bookmarks"),
            sizes: Sizes::start(),
            history: Vec::new(),
            history_pos: 0,
        };
        app.refresh_sidebar();
        app
    }

    fn refresh_sidebar(&mut self) {
        let marks = self
            .load_bookmarks()
            .into_iter()
            .map(|p| {
                let name = p.file_name().unwrap_or(p.as_os_str()).to_string_lossy().into_owned();
                Item::folder(name, p)
            })
            .collect();
        self.side = [sidebar::places(self.guard.home()), marks, sidebar::disks()];
        for (items, state) in self.side.iter().zip(&mut self.side_state) {
            let row = state.selected().unwrap_or(0).min(items.len().saturating_sub(1));
            state.select(Some(row));
        }
    }

    pub fn panel(&mut self) -> &mut Panel {
        &mut self.panels[self.active]
    }

    pub fn job_status(&self) -> Option<String> {
        self.job.as_ref().map(|j| {
            let detail = j.ctx.progress.lock().map(|p| p.clone()).unwrap_or_default();
            clean(&format!("{}: {detail}", j.label))
        })
    }

    fn info(&mut self, msg: impl Into<String>) {
        self.status = clean(&msg.into());
        self.status_error = false;
    }

    pub fn error(&mut self, msg: impl Into<String>) {
        self.status = clean(&msg.into());
        self.status_error = true;
    }

    fn report<T>(&mut self, r: Result<T, String>) {
        if let Err(e) = r {
            self.error(e);
        }
    }

    pub fn reload(&mut self) {
        self.panels.iter_mut().for_each(Panel::reload);
        self.preview = Default::default();
        self.refresh_sidebar();
    }

    pub fn external_returned(&mut self) {
        self.sizes.invalidate();
        self.reload();
    }

    pub fn tick(&mut self) {
        self.panels.iter_mut().for_each(Panel::poll_git);
        self.poll_job();
        let visible = if self.dual { vec![0, 1] } else { vec![self.active] };
        self.sizes.focus(visible.iter().map(|&i| self.panels[i].dir.clone()).collect());
        for i in visible {
            self.panels[i].update_sizes(&self.sizes);
        }
        if self.preview_on && !self.dual {
            self.update_preview();
        }
    }

    fn update_preview(&mut self) {
        let path = self.panels[self.active].current().map(|e| e.path.clone()).unwrap_or_default();
        if path != self.preview.path || Some(self.tab) != self.preview.tab {
            let mut data = PreviewData { path: path.clone(), tab: Some(self.tab), ..Default::default() };
            if !path.as_os_str().is_empty() {
                if self.tab == Tab::Usage {
                    data.usage = usage_of(&path);
                } else {
                    data.wait_since = Some(std::time::Instant::now());
                    data.loading = true;
                }
            }
            self.preview = data;
        }
        self.load_preview();
        // Os tamanhos das subpastas continuam chegando.
        let dirs: Vec<usize> = (0..self.preview.usage.len()).filter(|&i| self.preview.usage[i].is_dir).collect();
        if dirs.is_empty() {
            return;
        }
        let parent = self.preview.path.clone();
        self.sizes.focus(vec![self.panels[self.active].dir.clone(), parent]);
        let found = self.sizes.request(dirs.iter().map(|&i| self.preview.usage[i].path.as_path()));
        for (i, size) in dirs.into_iter().zip(found) {
            self.preview.usage[i].size = size;
            self.preview.usage[i].bytes = size.map_or(0, |s| s.bytes);
        }
        self.preview.usage.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.name.cmp(&b.name)));
    }

    /// Lê conteúdo e informações em outra thread, sem travar a interface.
    fn load_preview(&mut self) {
        const SETTLE: std::time::Duration = std::time::Duration::from_millis(150);
        if let Some(lines) = self.preview.rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.preview.lines = lines;
            self.preview.rx = None;
            self.preview.loading = false;
        }
        // Poucas leituras simultâneas, mesmo num disco lento.
        if !self.preview.wait_since.is_some_and(|t| t.elapsed() >= SETTLE) || self.loaders.load(Ordering::SeqCst) >= 2 {
            return;
        }
        self.preview.wait_since = None;
        let path = self.preview.path.clone();
        let info = self.tab == Tab::Info || tools::too_big(&path).is_some();
        let protection = if info { self.protection(&path) } else { String::new() };
        let (tx, rx) = channel();
        self.preview.rx = Some(rx);
        let loaders = self.loaders.clone();
        loaders.fetch_add(1, Ordering::SeqCst);
        let content = self.tab == Tab::Content;
        std::thread::spawn(move || {
            // Conteúdo (ou o aviso de arquivo grande) e, se couber, as informações.
            let mut lines = if content { tools::preview(&path, 200) } else { Vec::new() };
            if info {
                if content {
                    lines.push(String::new());
                }
                match tools::properties(&path, protection) {
                    Ok(rows) => lines.extend(rows.into_iter().map(|r| r.text)),
                    Err(e) => lines.push(clean(&e)),
                }
            }
            let _ = tx.send(lines);
            loaders.fetch_sub(1, Ordering::SeqCst);
        });
    }

    fn protection(&self, path: &Path) -> String {
        match self.guard.check_remove(path) {
            Verdict::Allow => tr("none", "nenhuma").to_string(),
            Verdict::Confirm(w) => tf!("needs confirmation: {w}", "exige confirmação: {w}"),
            Verdict::Block(w) => tf!("BLOCKED: {w}", "BLOQUEADO: {w}"),
        }
    }

    fn busy(&mut self) -> bool {
        if self.job.is_some() {
            self.error(tr("a task is running (Esc cancels)", "há uma tarefa em andamento (Esc cancela)"));
        }
        self.job.is_some()
    }

    fn spawn(&mut self, label: &str, f: impl FnOnce(&Ctx) -> Done + Send + 'static) {
        let ctx = Ctx::default();
        let (tx, rx) = channel();
        let worker = ctx.clone();
        let thread = std::thread::spawn(move || {
            let _ = tx.send(f(&worker));
        });
        self.job = Some(Job { label: label.into(), ctx, rx, thread });
    }

    /// Executa uma ferramenta que devolve uma lista de resultados.
    fn tool(&mut self, title: String, f: impl FnOnce(&Ctx) -> OpResult<Vec<Row>> + Send + 'static) {
        if self.busy() {
            return;
        }
        self.spawn(&title.clone(), move |ctx| match f(ctx) {
            Ok(rows) => Done { rows: Some((title, rows)), ..Done::default() },
            Err(e) => Done { errors: vec![e], ..Done::default() },
        });
    }

    fn poll_job(&mut self) {
        // Não interrompe um diálogo aberto com o resultado.
        if !matches!(self.mode, Mode::Normal) {
            return;
        }
        let Some(job) = &self.job else { return };
        let done = match job.rx.try_recv() {
            Ok(done) => done,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                Done { errors: vec![tr("the task ended unexpectedly", "a tarefa terminou inesperadamente").into()], ..Done::default() }
            }
        };
        if let Some(job) = self.job.take() {
            let _ = job.thread.join();
        }
        if let Some(u) = done.undo {
            self.undo.push(u);
        }
        if done.changed {
            self.sizes.invalidate();
        }
        self.reload();
        if let Some(path) = &done.focus {
            self.panel().focus(path);
        }
        if let Some((title, rows)) = done.rows {
            self.info(tf!("{}: {} line(s)", "{}: {} linha(s)", title, rows.len()));
            self.list(ListKind::Results, title, rows);
        } else if done.errors.is_empty() {
            self.info(done.message);
        } else {
            let extra = if done.errors.len() > 1 { tf!(" (+{} errors)", " (+{} erros)", done.errors.len() - 1) } else { String::new() };
            self.error(format!("{} {}{extra}", done.message, done.errors[0]));
        }
    }

    /// Cancela e espera a tarefa, para não deixar arquivo parcial ao sair.
    pub fn shutdown(&mut self) {
        if let Some(job) = self.job.take() {
            job.ctx.cancel.store(true, Ordering::Relaxed);
            let _ = job.thread.join();
        }
    }

    fn list(&mut self, kind: ListKind, title: String, rows: Vec<Row>) {
        self.mode = Mode::List(ListView { title: clean(&title), rows, cursor: 0, kind, query: String::new(), trash: Vec::new() });
    }

    /// Porta de entrada de toda alteração: bloqueia, pede confirmação ou executa.
    pub fn request(&mut self, op: Op) {
        if self.busy() {
            return;
        }
        if matches!(&op, Op::Trash(v) | Op::Delete(v) if v.is_empty()) {
            return;
        }
        self.guard.refresh();
        let verdicts = op.verdicts(&self.guard);
        if let Some(why) = verdicts.iter().find_map(|v| match v {
            Verdict::Block(why) => Some(why.clone()),
            _ => None,
        }) {
            return self.error(tf!("🔒 BLOCKED: {why}", "🔒 BLOQUEADO: {why}"));
        }
        let mut warnings: Vec<String> = verdicts
            .iter()
            .filter_map(|v| match v {
                Verdict::Confirm(why) => Some(format!("⚠ {why}")),
                _ => None,
            })
            .collect();
        warnings.dedup();
        let guard_confirmed = !warnings.is_empty();
        let names = |v: &[PathBuf]| {
            let mut out: Vec<String> = v.iter().take(8).map(|p| format!("  {}", p.display())).collect();
            if v.len() > 8 {
                out.push(tf!("  ... and {} more", "  ... e mais {}", v.len() - 8));
            }
            out
        };
        let (mut lines, word) = match &op {
            Op::Delete(v) => (
                [vec![tf!("PERMANENTLY DELETE {} item(s)? This cannot be undone.", "EXCLUIR PERMANENTEMENTE {} item(ns)? Não dá para desfazer.", v.len())], names(v)].concat(),
                Some(tr("DELETE", "EXCLUIR")),
            ),
            Op::Purge(i) => (vec![tf!("Purge from trash forever: {}?", "Apagar da lixeira para sempre: {}?", i.name.to_string_lossy())], Some(tr("DELETE", "EXCLUIR"))),
            Op::PurgeAll(v) => (vec![tf!("Empty the trash ({} items) forever?", "Esvaziar a lixeira ({} itens) para sempre?", v.len())], Some(tr("DELETE", "EXCLUIR"))),
            Op::Trash(v) => (
                [vec![tf!("Move {} item(s) to the trash?", "Mover {} item(ns) para a lixeira?", v.len())], names(v)].concat(),
                guard_confirmed.then_some(tr("CONFIRM", "CONFIRMAR")),
            ),
            _ if guard_confirmed => (vec![tr("Operation on a sensitive location.", "Operação em local sensível.").into()], Some(tr("CONFIRM", "CONFIRMAR"))),
            _ => return self.execute(op, false),
        };
        lines.extend(warnings);
        let lines = lines.iter().map(|l| clean(l)).collect();
        self.mode = Mode::Confirm(Confirm { lines, word, typed: String::new(), op: Some(op), guard_confirmed });
    }

    fn execute(&mut self, op: Op, confirmed: bool) {
        let guard = Guard::system();
        if matches!(op, Op::Paste { cut: true, .. }) {
            self.clipboard.0.clear();
        }
        self.panel().selected.clear();
        self.spawn(tr("working", "trabalhando"), move |ctx| op.run(&guard, confirmed, ctx));
    }

    fn ask(&mut self, title: &str, initial: &str, kind: InputKind) {
        let text: Vec<char> = initial.chars().collect();
        // Em renomeação, o cursor fica antes da extensão.
        let cursor = match (&kind, initial.rfind('.')) {
            (InputKind::Rename(_), Some(i)) if i > 0 => initial[..i].chars().count(),
            _ => text.len(),
        };
        self.mode = Mode::Input(Input { title: title.into(), text, cursor, kind });
    }

    pub fn key(&mut self, key: KeyEvent) {
        match std::mem::replace(&mut self.mode, Mode::Normal) {
            Mode::Normal => {
                if let Some(a) = action_for(key) {
                    // A mensagem anterior já foi lida.
                    self.status.clear();
                    self.status_error = false;
                    self.act(a);
                }
            }
            Mode::Input(input) => self.input_key(input, key),
            Mode::Confirm(confirm) => self.confirm_key(confirm, key),
            Mode::List(list) => self.list_key(list, key),
        }
    }

    pub fn paste_text(&mut self, text: &str) {
        if let Mode::Input(i) = &mut self.mode {
            for c in text.chars().filter(|c| !c.is_control()) {
                i.text.insert(i.cursor, c);
                i.cursor += 1;
            }
        }
    }

    fn input_key(&mut self, mut i: Input, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => {
                if matches!(i.kind, InputKind::Filter) {
                    self.panel().filter.clear();
                    self.panel().apply();
                }
                return;
            }
            KeyCode::Enter => return self.submit(i.kind, i.text.iter().collect()),
            KeyCode::Tab if matches!(i.kind, InputKind::Command) && !i.text.is_empty() => {
                let text: String = i.text.iter().collect();
                self.remember(&text);
                self.external = Some(External::Command(self.panels[self.active].dir.clone(), text));
                return;
            }
            KeyCode::Up | KeyCode::Down if matches!(i.kind, InputKind::Command) => {
                self.history_pos = if key.code == KeyCode::Up {
                    self.history_pos.saturating_sub(1)
                } else {
                    (self.history_pos + 1).min(self.history.len())
                };
                i.text = self.history.get(self.history_pos).map(|h| h.chars().collect()).unwrap_or_default();
                i.cursor = i.text.len();
            }
            KeyCode::Char('u') if ctrl => {
                i.text.drain(..i.cursor);
                i.cursor = 0;
            }
            KeyCode::Char(c) if !ctrl => {
                i.text.insert(i.cursor, c);
                i.cursor += 1;
            }
            KeyCode::Backspace if i.cursor > 0 => {
                i.cursor -= 1;
                i.text.remove(i.cursor);
            }
            KeyCode::Delete if i.cursor < i.text.len() => {
                i.text.remove(i.cursor);
            }
            KeyCode::Left => i.cursor = i.cursor.saturating_sub(1),
            KeyCode::Right => i.cursor = (i.cursor + 1).min(i.text.len()),
            KeyCode::Home => i.cursor = 0,
            KeyCode::End => i.cursor = i.text.len(),
            _ => {}
        }
        if matches!(i.kind, InputKind::Filter) {
            self.panel().filter = i.text.iter().collect();
            self.panel().apply();
        }
        self.mode = Mode::Input(i);
    }

    fn remember(&mut self, command: &str) {
        self.history.retain(|h| h != command);
        self.history.push(command.into());
    }

    fn confirm_key(&mut self, mut c: Confirm, key: KeyEvent) {
        let accept = match (key.code, c.word) {
            (KeyCode::Esc, _) => return self.info(tr("cancelled", "cancelado")),
            (KeyCode::Char('s' | 'y'), None) => true,
            (KeyCode::Char(_), None) => return self.info(tr("cancelled", "cancelado")),
            (KeyCode::Char(ch), Some(_)) => {
                c.typed.push(ch);
                false
            }
            (KeyCode::Backspace, Some(_)) => {
                c.typed.pop();
                false
            }
            (KeyCode::Enter, Some(word)) if c.typed == word => true,
            (KeyCode::Enter, Some(word)) => return self.error(tf!("cancelled: you had to type {word}", "cancelado: era preciso digitar {word}")),
            _ => false,
        };
        if !accept {
            self.mode = Mode::Confirm(c);
        } else if let Some(op) = c.op.take() {
            self.execute(op, c.guard_confirmed);
        } else {
            self.quit = true;
        }
    }

    /// Expande `~` e caminhos relativos ao painel ativo.
    fn expand(&self, text: &str) -> PathBuf {
        if text == "~" {
            return self.guard.home().to_path_buf();
        }
        match text.strip_prefix("~/") {
            Some(rest) => self.guard.home().join(rest),
            None => self.panels[self.active].dir.join(text),
        }
    }

    fn submit(&mut self, kind: InputKind, text: String) {
        let dir = self.panels[self.active].dir.clone();
        if text.is_empty() {
            return;
        }
        match kind {
            InputKind::Filter => {}
            InputKind::GoTo => {
                let path = self.expand(&text);
                let r = if path.is_file() {
                    let r = self.panel().go(path.parent().unwrap_or(Path::new("/")).into());
                    self.panel().focus(&path);
                    r
                } else {
                    self.panel().go(path)
                };
                self.report(r);
            }
            InputKind::SelectGlob => match glob::Pattern::new(&text) {
                Ok(p) => self.panel().select_where(|e| p.matches(&e.name.to_string_lossy())),
                Err(e) => self.error(tf!("invalid pattern: {e}", "padrão inválido: {e}")),
            },
            InputKind::Find => self.tool(tf!("Name search: {text}", "Busca por nome: {text}"), move |c| tools::find(&dir, &text, c)),
            InputKind::Grep => self.tool(tf!("Content search: {text}", "Busca no conteúdo: {text}"), move |c| tools::grep(&dir, &text, c)),
            InputKind::Command => {
                if self.busy() {
                    return;
                }
                self.remember(&text);
                let title = format!("$ {text}");
                self.spawn(tr("running", "executando"), move |ctx| match command::run(&dir, &text, ctx) {
                    Ok(rows) => Done { rows: Some((title, rows)), changed: true, ..Done::default() },
                    Err(e) => Done { errors: vec![e], changed: true, ..Done::default() },
                });
            }
            InputKind::Rename(p) => self.request(Op::Rename(p, text)),
            InputKind::NewFile => self.request(Op::NewFile(dir, text)),
            InputKind::NewDir => self.request(Op::NewDir(dir, text)),
            InputKind::Link { target, hard } => self.request(Op::Link { target, dir, name: text, hard }),
            InputKind::Compress(v) => self.request(Op::Compress(v, dir, text)),
            InputKind::Chmod(v) => {
                let (rec, mode) = match text.strip_prefix("-R ") {
                    Some(m) => (true, m.trim()),
                    None => (false, text.trim()),
                };
                match u32::from_str_radix(mode, 8) {
                    Ok(m) if m <= 0o7777 => self.request(Op::Chmod(v, m, rec)),
                    _ => self.error(tr("use an octal mode, e.g. 644 or -R 755", "use um modo octal, ex.: 644 ou -R 755")),
                }
            }
            InputKind::Chown(v) => {
                let (rec, spec) = match text.strip_prefix("-R ") {
                    Some(s) => (true, s.trim()),
                    None => (false, text.trim()),
                };
                let (user, group) = spec.split_once(':').unwrap_or((spec, ""));
                match (tools::parse_id("/etc/passwd", user), tools::parse_id("/etc/group", group)) {
                    (Ok(u), Ok(g)) => self.request(Op::Chown(v, u, g, rec)),
                    (Err(e), _) | (_, Err(e)) => self.error(e),
                }
            }
        }
    }

    fn palette_key(&mut self, mut l: ListView, key: KeyEvent) {
        let count = palette_matches(&l.query).len();
        match key.code {
            KeyCode::Esc => return,
            KeyCode::Enter => {
                if let Some(entry) = palette_matches(&l.query).get(l.cursor) {
                    self.act(entry.0);
                }
                return;
            }
            KeyCode::Up => l.cursor = l.cursor.saturating_sub(1),
            KeyCode::Down => l.cursor = (l.cursor + 1).min(count.saturating_sub(1)),
            KeyCode::PageUp => l.cursor = l.cursor.saturating_sub(10),
            KeyCode::PageDown => l.cursor = (l.cursor + 10).min(count.saturating_sub(1)),
            KeyCode::Backspace => {
                l.query.pop();
                l.cursor = 0;
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                l.query.push(c);
                l.cursor = 0;
            }
            _ => {}
        }
        self.mode = Mode::List(l);
    }

    fn show_settings(&mut self, cursor: usize) {
        let rows = self.config.rows().into_iter().map(|(name, value)| Row::new(format!("{name:<28} ‹ {value} ›"), None)).collect();
        self.list(ListKind::Settings, tr("Settings", "Configurações").into(), rows);
        if let Mode::List(l) = &mut self.mode {
            l.cursor = cursor;
        }
    }

    fn settings_key(&mut self, mut l: ListView, key: KeyEvent) {
        let forward = match key.code {
            KeyCode::Esc | KeyCode::Char('q' | ',') => return,
            KeyCode::Up | KeyCode::Char('k') => {
                l.cursor = l.cursor.saturating_sub(1);
                self.mode = Mode::List(l);
                return;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                l.cursor = (l.cursor + 1).min(l.rows.len().saturating_sub(1));
                self.mode = Mode::List(l);
                return;
            }
            KeyCode::Right | KeyCode::Enter | KeyCode::Char('l' | ' ') => true,
            KeyCode::Left | KeyCode::Char('h') => false,
            _ => {
                self.mode = Mode::List(l);
                return;
            }
        };
        let hidden = self.config.show_hidden;
        self.config.change(l.cursor, forward);
        self.config.apply();
        if hidden != self.config.show_hidden {
            for p in &mut self.panels {
                p.hidden = self.config.show_hidden;
                p.apply();
            }
        }
        // Textos já montados precisam ser refeitos no novo idioma.
        self.refresh_sidebar();
        self.preview = Default::default();
        if !cfg!(test) {
            let saved = self.config.save(&self.config_file).map_err(|e| e.to_string());
            self.report(saved);
        }
        self.show_settings(l.cursor);
    }

    fn list_key(&mut self, mut l: ListView, key: KeyEvent) {
        if l.kind == ListKind::Palette {
            return self.palette_key(l, key);
        }
        if l.kind == ListKind::Settings {
            return self.settings_key(l, key);
        }
        // A ajuda não tem linhas: o cursor é a rolagem, limitada no desenho.
        if l.kind == ListKind::Help {
            match key.code {
                KeyCode::Up | KeyCode::Char('k') => l.cursor = l.cursor.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => l.cursor += 1,
                KeyCode::PageUp => l.cursor = l.cursor.saturating_sub(self.page),
                KeyCode::PageDown => l.cursor += self.page,
                _ => return,
            }
            self.mode = Mode::List(l);
            return;
        }
        let max = l.rows.len().saturating_sub(1);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => return,
            KeyCode::Up | KeyCode::Char('k') => l.cursor = l.cursor.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => l.cursor = (l.cursor + 1).min(max),
            KeyCode::PageUp => l.cursor = l.cursor.saturating_sub(self.page),
            KeyCode::PageDown => l.cursor = (l.cursor + self.page).min(max),
            KeyCode::Home => l.cursor = 0,
            KeyCode::End => l.cursor = max,
            KeyCode::Char('r') if l.kind == ListKind::Trash => {
                if let Some(item) = l.trash.get(l.cursor) {
                    return self.request(Op::Restore(item.clone()));
                }
            }
            KeyCode::Char('d') if l.kind == ListKind::Trash => {
                if let Some(item) = l.trash.get(l.cursor) {
                    return self.request(Op::Purge(item.clone()));
                }
            }
            KeyCode::Char('E') if l.kind == ListKind::Trash && !l.trash.is_empty() => {
                return self.request(Op::PurgeAll(l.trash));
            }
            KeyCode::Char('d') if l.kind == ListKind::Bookmarks => {
                if l.cursor < l.rows.len() {
                    l.rows.remove(l.cursor);
                    let paths: Vec<_> = l.rows.iter().filter_map(|r| r.path.clone()).collect();
                    let r = self.save_bookmarks(&paths);
                    self.report(r);
                    self.refresh_sidebar();
                    l.cursor = l.cursor.min(l.rows.len().saturating_sub(1));
                }
            }
            KeyCode::Enter => match l.kind {
                ListKind::Trash | ListKind::Help | ListKind::Palette | ListKind::Settings => {}
                ListKind::Bookmarks | ListKind::Results => {
                    if let Some(path) = l.rows.get(l.cursor).and_then(|r| r.path.clone()) {
                        return self.jump(&path);
                    }
                }
            },
            _ => {}
        }
        self.mode = Mode::List(l);
    }

    /// Leva o painel até o arquivo (ou para dentro da pasta).
    fn jump(&mut self, path: &Path) {
        let hidden = path.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'));
        let r = if path.is_dir() {
            self.panel().go(path.into())
        } else {
            let r = self.panel().go(path.parent().unwrap_or(Path::new("/")).into());
            if hidden {
                self.panel().hidden = true;
                self.panel().apply();
            }
            self.panel().focus(path);
            r
        };
        self.report(r);
    }

    fn load_bookmarks(&self) -> Vec<PathBuf> {
        use std::os::unix::ffi::OsStringExt;
        fs::read(&self.bookmarks_file)
            .unwrap_or_default()
            .split(|&b| b == 0)
            .filter(|s| !s.is_empty())
            .map(|s| PathBuf::from(OsString::from_vec(s.to_vec())))
            .collect()
    }

    fn save_bookmarks(&self, paths: &[PathBuf]) -> OpResult {
        use std::os::unix::ffi::OsStrExt;
        let data: Vec<u8> = paths.iter().flat_map(|p| p.as_os_str().as_bytes().iter().copied().chain([0])).collect();
        let dir = self.bookmarks_file.parent().ok_or(tr("no configuration directory", "sem diretório de configuração"))?;
        fs::create_dir_all(dir)
            .and_then(|_| fs::write(&self.bookmarks_file, data))
            .map_err(|e| tf!("bookmarks: {e}", "favoritos: {e}"))
    }

    fn show_trash(&mut self) {
        match trash::os_limited::list() {
            Ok(mut items) => {
                items.sort_by_key(|i| std::cmp::Reverse(i.time_deleted));
                let rows = items
                    .iter()
                    .map(|i| Row::new(format!("{}  {}", tools::date(i.time_deleted), i.original_path().display()), None))
                    .collect();
                self.list(ListKind::Trash, tr("Trash", "Lixeira").into(), rows);
                if let Mode::List(l) = &mut self.mode {
                    l.trash = items;
                }
            }
            Err(e) => self.error(tf!("trash: {e}", "lixeira: {e}")),
        }
    }

    fn cycle_focus(&mut self, step: isize) {
        // Arquivos (um ou dois painéis) e depois a lateral.
        let files = if self.dual { 2 } else { 1 };
        let total = files + SIDE.len();
        let now = match self.focus.side() {
            Some(i) => files + i,
            None if self.dual => self.active,
            None => 0,
        };
        let next = (now as isize + step).rem_euclid(total as isize) as usize;
        if next < files {
            self.focus = Focus::Files;
            if self.dual {
                self.active = next;
            }
        } else {
            self.focus = SIDE[next - files];
        }
    }

    fn open_side(&mut self) {
        let Some(i) = self.focus.side() else { return };
        let Some(item) = self.side[i].get(self.side_state[i].selected().unwrap_or(0)) else { return };
        let (path, action) = (item.path.clone(), item.action);
        self.focus = Focus::Files;
        if let Some(path) = path {
            let r = self.panel().go(path);
            self.report(r);
        } else if let Some(action) = action {
            self.act(action);
        }
    }

    /// Teclas com o foco na lateral. Devolve `false` para ações globais.
    fn side_action(&mut self, action: Action) -> bool {
        use Action as A;
        let Some(i) = self.focus.side() else { return false };
        let max = self.side[i].len().saturating_sub(1);
        let row = self.side_state[i].selected().unwrap_or(0);
        match action {
            A::Up => self.side_state[i].select(Some(row.saturating_sub(1))),
            A::Down => self.side_state[i].select(Some((row + 1).min(max))),
            A::Top => self.side_state[i].select(Some(0)),
            A::Bottom => self.side_state[i].select(Some(max)),
            A::Enter => self.open_side(),
            A::Parent | A::ClearSelection => self.focus = Focus::Files,
            A::Trash if self.focus == Focus::Marks => {
                let mut paths: Vec<_> = self.side[i].iter().filter_map(|m| m.path.clone()).collect();
                if row < paths.len() {
                    paths.remove(row);
                    let r = self.save_bookmarks(&paths);
                    self.report(r);
                    self.refresh_sidebar();
                }
            }
            A::Help | A::Settings | A::Palette | A::Quit | A::SwitchPanel | A::PrevPanel | A::FocusFiles | A::FocusPlaces
            | A::FocusMarks | A::FocusDisks | A::PrevTab | A::NextTab | A::DualPanel | A::Preview
            | A::Reload | A::Bookmark | A::Bookmarks | A::TrashView | A::Caches | A::Mounts | A::GoTo
            | A::Home | A::Shell | A::Command => return false,
            _ => self.info(tr("that is a file action: press 1 to go back", "essa ação é dos arquivos: tecle 1 para voltar")),
        }
        true
    }

    pub fn mouse(&mut self, m: MouseEvent) {
        let pos = Position::new(m.column, m.row);
        let wheel = match m.kind {
            MouseEventKind::ScrollUp => Some(Action::Up),
            MouseEventKind::ScrollDown => Some(Action::Down),
            MouseEventKind::Down(MouseButton::Left) => None,
            _ => return,
        };
        // Em diálogos o mouse só rola listas; nunca confirma nada.
        if !matches!(self.mode, Mode::Normal) {
            if let (Some(a), Mode::List(_)) = (wheel, &self.mode) {
                let code = if a == Action::Up { KeyCode::Up } else { KeyCode::Down };
                self.key(KeyEvent::new(code, KeyModifiers::NONE));
            }
            return;
        }
        let Some((area, zone)) = self.zones.iter().find(|z| z.0.contains(pos)).copied() else { return };
        match zone {
            Zone::Files { panel, offset } => {
                self.active = panel;
                self.focus = Focus::Files;
                if let Some(a) = wheel {
                    return self.act(a);
                }
                // Borda e cabeçalho vêm antes da primeira linha.
                let Some(row) = m.row.checked_sub(area.y + 2) else { return };
                let row = offset + row as usize;
                if row >= self.panels[panel].view.len() || m.row + 1 >= area.bottom() {
                    return;
                }
                let double = self
                    .last_click
                    .take()
                    .is_some_and(|(p, at)| p == pos && at.elapsed().as_millis() < 400);
                self.panels[panel].table.select(Some(row));
                if double {
                    self.act(Action::Enter);
                } else {
                    self.last_click = Some((pos, std::time::Instant::now()));
                }
            }
            Zone::Side { focus, offset } => {
                self.focus = focus;
                if let Some(a) = wheel {
                    return self.act(a);
                }
                let Some(i) = focus.side() else { return };
                let Some(row) = m.row.checked_sub(area.y + 1) else { return };
                let row = offset + row as usize;
                if row < self.side[i].len() && m.row + 1 < area.bottom() {
                    self.side_state[i].select(Some(row));
                    self.open_side();
                }
            }
            Zone::Tab(tab) if wheel.is_none() => self.tab = tab,
            Zone::Tab(_) => {}
        }
    }

    pub fn act(&mut self, action: Action) {
        use Action as A;
        if self.side_action(action) {
            return;
        }
        let targets = self.panels[self.active].targets();
        let current = self.panels[self.active].current().map(|e| (e.path.clone(), e.is_dir, e.name.clone()));
        let dir = self.panels[self.active].dir.clone();
        let other = self.panels[1 - self.active].dir.clone();
        match action {
            A::Help => self.list(ListKind::Help, tr("Help", "Ajuda").into(), Vec::new()),
            A::Settings => self.show_settings(0),
            A::Palette => self.list(ListKind::Palette, tr("Commands", "Comandos").into(), Vec::new()),
            A::Quit => {
                if self.job.is_some() {
                    let lines = vec![tr("A task is still running. Cancel it and quit?", "Há uma tarefa em andamento. Cancelar e sair?").into()];
                    // Confirmação sem operação significa sair.
                    self.mode = Mode::Confirm(Confirm { lines, word: None, typed: String::new(), op: None, guard_confirmed: false });
                } else {
                    self.quit = true;
                }
            }
            A::SwitchPanel => self.cycle_focus(1),
            A::PrevPanel => self.cycle_focus(-1),
            A::FocusFiles => self.focus = Focus::Files,
            A::FocusPlaces => self.focus = Focus::Places,
            A::FocusMarks => self.focus = Focus::Marks,
            A::FocusDisks => self.focus = Focus::Disks,
            A::PrevTab | A::NextTab => {
                let step = if action == A::NextTab { 1 } else { TABS.len() - 1 };
                let now = TABS.iter().position(|t| t.0 == self.tab).unwrap_or(0);
                self.tab = TABS[(now + step) % TABS.len()].0;
            }
            A::DualPanel => self.dual = !self.dual,
            A::Preview => {
                self.preview_on = !self.preview_on;
                self.preview = Default::default();
            }
            A::Up => self.panel().move_by(-1),
            A::Down => self.panel().move_by(1),
            A::PageUp => {
                let n = self.page as isize;
                self.panel().move_by(-n);
            }
            A::PageDown => {
                let n = self.page as isize;
                self.panel().move_by(n);
            }
            A::Top => self.panel().move_by(isize::MIN / 2),
            A::Bottom => self.panel().move_by(isize::MAX / 2),
            A::Parent => {
                if let Some(parent) = dir.parent() {
                    let r = self.panel().go(parent.into());
                    self.report(r);
                }
            }
            A::Enter => match current {
                Some((path, true, _)) => {
                    let r = self.panel().go(path);
                    self.report(r);
                }
                Some(_) => self.act(A::View),
                None => {}
            },
            A::Back | A::Forward => {
                let r = self.panel().history(action == A::Forward);
                self.report(r);
            }
            A::Home => {
                let home = self.guard.home().to_path_buf();
                let r = self.panel().go(home);
                self.report(r);
            }
            A::GoTo => self.ask(tr("Go to", "Ir para"), "", InputKind::GoTo),
            A::Reload => {
                self.sizes.invalidate();
                self.reload();
            }
            A::Select => self.panel().toggle(),
            A::SelectAll => self.panel().select_where(|_| true),
            A::Invert => self.panel().invert(),
            A::SelectGlob => self.ask(tr("Select pattern", "Marcar padrão"), "*.", InputKind::SelectGlob),
            A::ClearSelection => {
                if let Some(job) = &self.job {
                    job.ctx.cancel.store(true, Ordering::Relaxed);
                    self.info(tr("cancelling...", "cancelando..."));
                } else {
                    let p = self.panel();
                    p.selected.clear();
                    p.filter.clear();
                    p.apply();
                }
            }
            A::Hidden | A::Sort | A::Reverse => {
                let p = self.panel();
                let path = p.current().map(|e| e.path.clone());
                match action {
                    A::Hidden => p.hidden = !p.hidden,
                    A::Sort => p.sort = p.sort.next(),
                    _ => p.reverse = !p.reverse,
                }
                p.apply();
                if let Some(path) = path {
                    p.focus(&path);
                }
                let msg = tf!("sort: {}{}", "ordem: {}{}", p.sort.label(), if p.reverse { tr(" (reversed)", " (invertida)") } else { "" });
                self.info(msg);
            }
            A::Filter => {
                let filter = self.panel().filter.clone();
                self.ask(tr("Filter", "Filtro"), &filter, InputKind::Filter);
            }
            A::Git => {
                let p = self.panel();
                p.git_on = !p.git_on;
                p.load_git();
                let on = p.git_on;
                self.info(if on { tr("git markers on", "marcadores git ligados") } else { tr("git markers off", "marcadores git desligados") });
            }
            A::Copy | A::Cut => {
                let cut = action == A::Cut;
                self.info(format!("{} item(ns) para {}; p cola", targets.len(), if cut { tr("move", "mover") } else { tr("copy", "copiar") }));
                self.clipboard = (targets, cut);
            }
            A::Paste => {
                let (items, cut) = self.clipboard.clone();
                if items.is_empty() {
                    self.error(tr("nothing to paste (use y or x)", "nada para colar (use y ou x)"));
                } else {
                    self.request(Op::Paste { items, dst: dir, cut });
                }
            }
            A::CopyOther | A::MoveOther => {
                if !self.dual {
                    self.dual = true;
                    self.info(tr("two panels open: pick the destination with Tab and repeat", "dois painéis abertos: escolha o destino com Tab e repita"));
                } else if !targets.is_empty() {
                    self.request(Op::Paste { items: targets, dst: other, cut: action == A::MoveOther });
                }
            }
            A::Rename => {
                if let Some((path, _, name)) = current {
                    match name.to_str() {
                        Some(n) => self.ask(tr("New name", "Novo nome"), n, InputKind::Rename(path)),
                        None => self.ask(tr("New name (current one is not UTF-8)", "Novo nome (o atual não é UTF-8)"), "", InputKind::Rename(path)),
                    }
                }
            }
            A::BulkRename if !targets.is_empty() => self.external = Some(External::BulkRename(targets)),
            A::NewFile => self.ask(tr("New file", "Novo arquivo"), "", InputKind::NewFile),
            A::NewDir => self.ask(tr("New folder", "Nova pasta"), "", InputKind::NewDir),
            A::Symlink | A::Hardlink => {
                if let Some((target, _, name)) = current {
                    let initial = format!("{}.link", name.to_string_lossy());
                    let hard = action == A::Hardlink;
                    self.ask(tr("Link name (in this folder)", "Nome do link (na pasta atual)"), &initial, InputKind::Link { target, hard });
                }
            }
            A::Trash => self.request(Op::Trash(targets)),
            A::Delete => self.request(Op::Delete(targets)),
            A::TrashView => self.show_trash(),
            A::Undo => {
                if self.busy() {
                } else if let Some(u) = self.undo.pop() {
                    let guard = Guard::system();
                    self.spawn(tr("undoing", "desfazendo"), move |ctx| match ops::undo(&guard, u, ctx) {
                        Ok(message) => Done { message, ..Done::default() },
                        Err(e) => Done { errors: vec![e], ..Done::default() },
                    });
                } else {
                    self.info(tr("nothing to undo", "nada para desfazer"));
                }
            }
            A::Chmod if !targets.is_empty() => {
                use std::os::unix::fs::PermissionsExt;
                let mode = fs::metadata(&targets[0]).map(|m| format!("{:o}", m.permissions().mode() & 0o7777));
                self.ask(tr("chmod (octal; -R for recursive)", "chmod (octal; -R para recursivo)"), &mode.unwrap_or_default(), InputKind::Chmod(targets));
            }
            A::Chown if !targets.is_empty() => {
                self.ask(tr("chown user:group (-R for recursive)", "chown usuario:grupo (-R para recursivo)"), "", InputKind::Chown(targets));
            }
            A::Properties => {
                if let Some((path, ..)) = current {
                    match tools::properties(&path, self.protection(&path)) {
                        Ok(rows) => self.list(ListKind::Results, tr("Properties", "Propriedades").into(), rows),
                        Err(e) => self.error(e),
                    }
                }
            }
            A::Checksum => self.tool(tr("Checksums", "Checksums").into(), move |c| tools::checksums(&targets, c)),
            A::Find => self.ask(tr("Find by name (text or glob)", "Buscar nome (trecho ou glob)"), "", InputKind::Find),
            A::Grep => self.ask(tr("Search text", "Buscar texto"), "", InputKind::Grep),
            A::DiskUsage => self.tool(tf!("Disk usage: {}", "Uso de disco: {}", dir.display()), move |c| tools::disk_usage(&dir, c)),
            A::Caches => {
                let home = self.guard.home().to_path_buf();
                self.tool(tr("Package caches", "Caches de pacotes").into(), move |c| caches::scan(&home, c));
            }
            A::Duplicates => self.tool(tf!("Duplicates: {}", "Duplicados: {}", dir.display()), move |c| tools::duplicates(&dir, c)),
            A::Mounts => self.list(ListKind::Results, tr("Disks and mounts", "Discos e montagens").into(), tools::mounts()),
            A::Compare => {
                let marked = self.panels[self.active].selected.len();
                let pair = if marked == 2 {
                    Some((targets[0].clone(), targets[1].clone()))
                } else {
                    let o = self.panels[1 - self.active].current().map(|e| e.path.clone());
                    current.map(|c| c.0).zip(o).filter(|_| self.dual)
                };
                match pair {
                    Some((a, b)) => self.tool(tr("Comparison", "Comparação").into(), move |c| tools::compare(&a, &b, c)),
                    None => self.error(tr("mark 2 items, or open two panels (w) and put the cursor on one in each", "marque 2 itens, ou abra dois painéis (w) e posicione um item em cada")),
                }
            }
            A::Compress if !targets.is_empty() => {
                let base = targets[0].file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.ask(tr("Compress as (.zip .tar.gz .tar.zst ...)", "Compactar como (.zip .tar.gz .tar.zst ...)"), &format!("{base}.tar.gz"), InputKind::Compress(targets));
            }
            A::Extract => {
                let archives: Vec<_> = targets.into_iter().filter(|p| archive::is_archive(p)).collect();
                if archives.is_empty() {
                    self.error(tr("no archive selected", "nenhum arquivo compactado selecionado"));
                } else {
                    self.request(Op::Extract(archives, dir));
                }
            }
            A::Edit => {
                if let Some((path, false, _)) = current {
                    self.guard.refresh();
                    match self.guard.check_modify(&path) {
                        Verdict::Block(why) => self.error(tf!("🔒 editing blocked ({why}); press V to view", "🔒 edição bloqueada ({why}); use V para ver")),
                        _ => self.external = Some(External::Edit(path)),
                    }
                }
            }
            A::View => {
                if let Some((path, false, _)) = current {
                    if path.is_file() {
                        self.external = Some(External::View(path));
                    } else {
                        self.error(tr("not a regular file", "não é um arquivo comum"));
                    }
                }
            }
            A::Open => {
                if let Some((path, ..)) = current {
                    use std::process::Stdio;
                    let spawned = std::process::Command::new("xdg-open")
                        .arg(&path)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn();
                    match spawned {
                        Ok(mut child) => {
                            std::thread::spawn(move || child.wait());
                            self.info(tr("opened with the default application", "aberto com o programa padrão"));
                        }
                        Err(e) => self.error(format!("xdg-open: {e}")),
                    }
                }
            }
            A::Command => {
                self.history_pos = self.history.len();
                self.ask(tr("Run a command here (no guardrails)", "Comando na pasta atual (sem guardrails)"), "", InputKind::Command);
            }
            A::Shell => self.external = Some(External::Shell(dir)),
            A::CopyPath => {
                let text = targets.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\n");
                // OSC 52: o próprio terminal grava no clipboard (funciona por SSH).
                let b64 = base64::engine::general_purpose::STANDARD.encode(text.as_bytes());
                let mut out = std::io::stdout();
                let r = write!(out, "\x1b]52;c;{b64}\x07").and_then(|_| out.flush()).map_err(|e| e.to_string());
                self.info(tr("path sent to the clipboard (needs OSC 52 support)", "caminho enviado ao clipboard (requer terminal com OSC 52)"));
                self.report(r);
            }
            A::Bookmark => {
                let mut marks = self.load_bookmarks();
                if !marks.contains(&dir) {
                    marks.push(dir);
                }
                match self.save_bookmarks(&marks) {
                    Ok(()) => {
                        self.refresh_sidebar();
                        self.info(tr("folder bookmarked", "pasta adicionada aos favoritos"));
                    }
                    Err(e) => self.error(e),
                }
            }
            A::Bookmarks => {
                let rows = self.load_bookmarks().into_iter().map(|p| Row::new(p.display().to_string(), Some(p))).collect();
                self.list(ListKind::Bookmarks, tr("Bookmarks", "Favoritos").into(), rows);
            }
            _ => {}
        }
    }

    /// Lê o resultado da edição em massa e pede a renomeação.
    pub fn apply_bulk_rename(&mut self, sources: Vec<PathBuf>, edited: &str) {
        let names: Vec<&str> = edited.lines().collect();
        if names.len() != sources.len() {
            return self.error(tr("the number of lines changed; nothing was renamed", "o número de linhas mudou; nada foi renomeado"));
        }
        let plan: Vec<(PathBuf, String)> = sources
            .into_iter()
            .zip(names)
            .filter(|(src, name)| src.file_name().is_some_and(|n| n != std::ffi::OsStr::new(name)))
            .map(|(src, name)| (src, name.to_string()))
            .collect();
        if plan.is_empty() {
            self.info(tr("no name changed", "nenhum nome alterado"));
        } else {
            self.request(Op::BulkRename(plan));
        }
    }
}

/// Conteúdo de uma pasta para a aba "Uso" (os tamanhos das subpastas vêm depois).
fn usage_of(path: &Path) -> Vec<Usage> {
    use std::os::unix::fs::MetadataExt;
    if !fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(path) else { return Vec::new() };
    entries
        .flatten()
        .take(500)
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some(Usage {
                name: clean(&e.file_name().to_string_lossy()),
                path: e.path(),
                is_dir: m.is_dir(),
                bytes: if m.is_dir() { 0 } else { m.blocks() * 512 },
                size: None,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(app: &mut App, code: KeyCode) {
        app.key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    #[test]
    fn delete_of_system_file_is_blocked_before_any_dialog() {
        let mut app = App::new("/etc".into());
        press(&mut app, KeyCode::Char('D'));
        assert!(matches!(app.mode, Mode::Normal));
        assert!(app.status_error && app.status.contains("BLOCKED"), "{}", app.status);
    }

    #[test]
    fn permanent_delete_requires_the_word() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().canonicalize().unwrap().join("f");
        fs::write(&file, "x").unwrap();
        let mut app = App::new(tmp.path().into());
        press(&mut app, KeyCode::Char('D'));
        press(&mut app, KeyCode::Char('s'));
        press(&mut app, KeyCode::Enter);
        assert!(file.exists());
        press(&mut app, KeyCode::Char('D'));
        "DELETE".chars().for_each(|c| press(&mut app, KeyCode::Char(c)));
        press(&mut app, KeyCode::Enter);
        while app.job_status().is_some() {
            app.tick();
        }
        assert!(!file.exists());
    }

    #[test]
    fn palette_filters_without_accents() {
        assert_eq!(palette_matches("PERMISSIONS")[0].0, Action::Chmod);
        assert!(palette_matches("").len() == ACTIONS.len());
        let mut app = App::new("/".into());
        press(&mut app, KeyCode::Char(':'));
        "bookmark this".chars().for_each(|c| press(&mut app, KeyCode::Char(c)));
        assert!(matches!(&app.mode, Mode::List(l) if palette_matches(&l.query).len() == 1));
    }

    #[test]
    fn file_actions_are_disabled_in_the_sidebar() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("f"), "x").unwrap();
        let mut app = App::new(tmp.path().canonicalize().unwrap());
        for key in ['2', 'd'] {
            press(&mut app, KeyCode::Char(key));
        }
        assert!(matches!(app.mode, Mode::Normal) && app.focus == Focus::Places);
        press(&mut app, KeyCode::Char('D'));
        assert!(matches!(app.mode, Mode::Normal));
        press(&mut app, KeyCode::Char('1'));
        press(&mut app, KeyCode::Char('D'));
        assert!(matches!(app.mode, Mode::Confirm(_)));
    }

    #[test]
    fn every_listed_key_maps_to_its_action() {
        for (action, keys, ..) in ACTIONS {
            for key in keys.split(' ').filter(|k| k.chars().count() == 1 && !"↑↓←→".contains(*k)) {
                let c = key.chars().next().unwrap();
                let got = action_for(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
                assert_eq!(got, Some(*action), "tecla {key}");
            }
        }
    }
}
