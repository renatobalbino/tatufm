mod app;
mod archive;
mod caches;
mod command;
mod config;
mod i18n;
mod theme;
mod guard;
mod ops;
mod panel;
mod sidebar;
mod sizes;
mod tools;
mod ui;

use crate::i18n::{tr, tf};
use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, Event,
    KeyEventKind,
};
use ratatui::crossterm::execute;

use app::{App, External};

const LOGO: &str = r"
           __.-----.__                _         _
        .-'  | | | |  '-.            | |_  __ _| |_ _   _
   __  /   | | | | | |   \           | __|/ _` | __| | | |
  (o )_|___|_|_|_|_|_|____|~~-.      | |_| (_| | |_| |_| |
   \/     '-'-'     '-'-'             \__|\__,_|\__|\__,_|
";

fn main() -> io::Result<()> {
    let arg = std::env::args_os().nth(1);
    match arg.as_ref().and_then(|a| a.to_str()) {
        Some("-h" | "--help") => {
            println!("{LOGO}\nUsage: tatu [FOLDER]   (without FOLDER, opens your HOME)\nA TUI file manager with guardrails. Press ? inside it for help.");
            return Ok(());
        }
        Some("-V" | "--version") => {
            println!("tatu {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        _ => {}
    }
    let start = arg
        .or_else(|| std::env::var_os("HOME").filter(|h| !h.is_empty()))
        .map(PathBuf::from)
        .unwrap_or_else(|| "/".into())
        .canonicalize()?;
    if !start.is_dir() {
        return Err(io::Error::other(tf!("not a folder: {}", "não é uma pasta: {}", start.display())));
    }
    let mut app = App::new(start);
    let mut terminal = enter();
    let result = run(&mut terminal, &mut app);
    leave();
    app.shutdown();
    result
}

fn enter() -> DefaultTerminal {
    let terminal = ratatui::init();
    let _ = execute!(io::stdout(), EnableBracketedPaste, EnableMouseCapture);
    // O `restore` do panic hook não desliga o mouse.
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = execute!(io::stdout(), DisableMouseCapture, DisableBracketedPaste);
        previous(info);
    }));
    terminal
}

fn leave() {
    let _ = execute!(io::stdout(), DisableMouseCapture, DisableBracketedPaste);
    ratatui::restore();
}

fn run(terminal: &mut DefaultTerminal, app: &mut App) -> io::Result<()> {
    while !app.quit {
        app.tick();
        terminal.draw(|f| ui::draw(f, app))?;
        if event::poll(Duration::from_millis(100))? {
            match event::read()? {
                Event::Key(k) if k.kind != KeyEventKind::Release => app.key(k),
                Event::Paste(text) => app.paste_text(&text),
                Event::Mouse(m) => app.mouse(m),
                _ => {}
            }
        }
        if let Some(ext) = app.external.take() {
            leave();
            let outcome = external(ext);
            *terminal = enter();
            terminal.clear()?;
            app.external_returned();
            match outcome {
                Ok(Some((sources, edited))) => app.apply_bulk_rename(sources, &edited),
                Ok(None) => {}
                Err(e) => app.error(e.to_string()),
            }
        }
    }
    Ok(())
}

/// Comando definido por variável de ambiente, que pode conter argumentos.
fn from_env(vars: &[&str], fallback: &str) -> Command {
    let value = vars.iter().find_map(|v| std::env::var(v).ok().filter(|s| !s.trim().is_empty()));
    let value = value.unwrap_or_else(|| fallback.into());
    let mut parts = value.split_whitespace();
    let mut cmd = Command::new(parts.next().unwrap_or(fallback));
    cmd.args(parts);
    cmd
}

fn editor(path: &Path) -> io::Result<()> {
    let mut cmd = from_env(&["VISUAL", "EDITOR"], "nano");
    let status = cmd.arg(path).status()?;
    if status.success() { Ok(()) } else { Err(io::Error::other(tf!("editor exited with {status}", "editor saiu com {status}"))) }
}

type BulkResult = Option<(Vec<PathBuf>, String)>;

fn external(ext: External) -> io::Result<BulkResult> {
    match ext {
        External::Edit(p) => editor(&p)?,
        External::View(p) => {
            from_env(&["PAGER"], "less").arg(&p).status()?;
        }
        External::Shell(dir) => {
            println!(
                "{} {} — {}",
                tr("Shell in", "Shell em"),
                tools::clean(&dir.display().to_string()),
                tr("type `exit` to return to tatu.", "digite `exit` para voltar ao tatu.")
            );
            from_env(&["SHELL"], "/bin/sh").current_dir(dir).status()?;
        }
        External::Command(dir, text) => {
            let status = Command::new("/bin/sh").arg("-c").arg(text).current_dir(dir).status()?;
            print!("\n[{status}] {}", tr("Press Enter to return...", "Enter para voltar..."));
            io::stdout().flush()?;
            io::stdin().read_line(&mut String::new())?;
        }
        External::BulkRename(sources) => {
            let mut names = String::new();
            for s in &sources {
                let name = s.file_name().and_then(|n| n.to_str()).filter(|n| !n.contains(['\n', '\r']));
                let name = name.ok_or_else(|| io::Error::other(tr("some names cannot be edited as text", "há nomes que não podem ser editados em texto")))?;
                names.push_str(name);
                names.push('\n');
            }
            let base = std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_else(|| OsString::from(std::env::temp_dir()));
            let stamp = std::time::UNIX_EPOCH.elapsed().map(|d| d.as_nanos()).unwrap_or_default();
            let file = PathBuf::from(base).join(format!("tatu-rename-{}-{stamp}.txt", std::process::id()));
            // create_new + 0600: não segue links plantados em /tmp.
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&file)?
                .write_all(names.as_bytes())?;
            let result = editor(&file).and_then(|_| fs::read_to_string(&file));
            let _ = fs::remove_file(&file);
            return Ok(Some((sources, result?)));
        }
    }
    Ok(None)
}
