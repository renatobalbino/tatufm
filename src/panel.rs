//! Um painel: diretório atual, listagem, seleção, filtro, ordem e histórico.

use crate::i18n::tr;
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};

use ratatui::widgets::TableState;

use crate::sizes::{Size, Sizes};

pub struct Entry {
    pub name: OsString,
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_link: bool,
    pub size: u64,
    pub mtime: i64,
    pub mode: u32,
    /// Só para pastas reais; chega aos poucos.
    pub dir_size: Option<Size>,
}

impl Entry {
    /// Bytes para ordenar e somar.
    pub fn bytes(&self) -> u64 {
        match self.dir_size {
            Some(s) => s.bytes,
            None if self.is_dir => 0,
            None => self.size,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Sort {
    Name,
    Size,
    Date,
    Ext,
}

impl Sort {
    pub fn next(self) -> Self {
        match self {
            Sort::Name => Sort::Size,
            Sort::Size => Sort::Date,
            Sort::Date => Sort::Ext,
            Sort::Ext => Sort::Name,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Sort::Name => tr("name", "nome"),
            Sort::Size => tr("size", "tamanho"),
            Sort::Date => tr("date", "data"),
            Sort::Ext => tr("extension", "extensão"),
        }
    }
}

pub struct Panel {
    pub dir: PathBuf,
    all: Vec<Entry>,
    /// Índices de `all` visíveis com o filtro atual.
    pub view: Vec<usize>,
    pub table: TableState,
    pub selected: HashSet<PathBuf>,
    pub filter: String,
    pub hidden: bool,
    pub sort: Sort,
    pub reverse: bool,
    pub error: Option<String>,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
    pub git: HashMap<OsString, char>,
    git_rx: Option<Receiver<HashMap<OsString, char>>>,
    pub git_on: bool,
}

impl Panel {
    pub fn new(dir: PathBuf) -> Self {
        let mut p = Panel {
            dir,
            all: Vec::new(),
            view: Vec::new(),
            table: TableState::default(),
            selected: HashSet::new(),
            filter: String::new(),
            hidden: false,
            sort: Sort::Name,
            reverse: false,
            error: None,
            back: Vec::new(),
            forward: Vec::new(),
            git: HashMap::new(),
            git_rx: None,
            git_on: false,
        };
        p.reload();
        p
    }

    pub fn reload(&mut self) {
        let keep = self.current().map(|e| e.path.clone());
        // Se a pasta atual sumiu, sobe até a primeira que existe.
        while !self.dir.is_dir() && self.dir.pop() {}
        self.error = None;
        self.all.clear();
        match fs::read_dir(&self.dir) {
            Ok(entries) => {
                for e in entries.flatten() {
                    let path = e.path();
                    let Ok(meta) = fs::symlink_metadata(&path) else { continue };
                    let is_link = meta.is_symlink();
                    self.all.push(Entry {
                        name: e.file_name(),
                        is_dir: if is_link { path.is_dir() } else { meta.is_dir() },
                        is_link,
                        size: meta.len(),
                        mtime: meta.mtime(),
                        mode: meta.mode(),
                        dir_size: None,
                        path,
                    });
                }
            }
            Err(e) => self.error = Some(e.to_string()),
        }
        self.selected.retain(|p| fs::symlink_metadata(p).is_ok());
        self.apply();
        if let Some(path) = keep {
            self.focus(&path);
        }
        self.load_git();
    }

    /// Reordena e refiltra a listagem em memória.
    pub fn apply(&mut self) {
        let (sort, reverse) = (self.sort, self.reverse);
        self.all.sort_by(|a, b| {
            let lower = |e: &Entry| e.name.to_string_lossy().to_lowercase();
            let ext = |e: &Entry| Path::new(&e.name).extension().map(|x| x.to_ascii_lowercase());
            let ord = match sort {
                Sort::Name => std::cmp::Ordering::Equal,
                Sort::Size => b.bytes().cmp(&a.bytes()),
                Sort::Date => b.mtime.cmp(&a.mtime),
                Sort::Ext => ext(a).cmp(&ext(b)),
            }
            .then_with(|| lower(a).cmp(&lower(b)));
            // Pastas sempre primeiro, mesmo com ordem invertida.
            b.is_dir.cmp(&a.is_dir).then(if reverse { ord.reverse() } else { ord })
        });
        let filter = self.filter.to_lowercase();
        self.view = (0..self.all.len())
            .filter(|&i| {
                let e = &self.all[i];
                (self.hidden || !e.name.as_bytes().starts_with(b"."))
                    && e.name.to_string_lossy().to_lowercase().contains(&filter)
            })
            .collect();
        let max = self.view.len().saturating_sub(1);
        self.table.select(Some(self.table.selected().unwrap_or(0).min(max)));
    }

    /// Pede o tamanho das pastas visíveis e atualiza o que já chegou.
    pub fn update_sizes(&mut self, sizes: &Sizes) {
        let dirs: Vec<usize> =
            self.view.iter().copied().filter(|&i| self.all[i].is_dir && !self.all[i].is_link).collect();
        let found = sizes.request(dirs.iter().map(|&i| self.all[i].path.as_path()));
        let mut changed = false;
        for (i, size) in dirs.into_iter().zip(found) {
            changed |= self.all[i].dir_size != size;
            self.all[i].dir_size = size;
        }
        // Ordenando por tamanho, a lista se reorganiza sem perder o cursor.
        if changed && self.sort == Sort::Size {
            let current = self.current().map(|e| e.path.clone());
            self.apply();
            if let Some(path) = current {
                self.focus(&path);
            }
        }
    }

    pub fn measuring(&self) -> usize {
        self.view.iter().filter(|&&i| self.all[i].dir_size.is_some_and(|s| !s.done)).count()
    }

    pub fn entry(&self, row: usize) -> Option<&Entry> {
        self.view.get(row).map(|&i| &self.all[i])
    }

    pub fn current(&self) -> Option<&Entry> {
        self.entry(self.table.selected()?)
    }

    /// Selecionados; sem seleção, o item sob o cursor.
    pub fn targets(&self) -> Vec<PathBuf> {
        if self.selected.is_empty() {
            self.current().map(|e| e.path.clone()).into_iter().collect()
        } else {
            let mut v: Vec<_> = self.selected.iter().cloned().collect();
            v.sort();
            v
        }
    }

    pub fn focus(&mut self, path: &Path) {
        if let Some(row) = self.view.iter().position(|&i| self.all[i].path == path) {
            self.table.select(Some(row));
        }
    }

    pub fn move_by(&mut self, delta: isize) {
        let max = self.view.len().saturating_sub(1) as isize;
        let row = self.table.selected().unwrap_or(0) as isize;
        self.table.select(Some(row.saturating_add(delta).clamp(0, max) as usize));
    }

    pub fn toggle(&mut self) {
        if let Some(path) = self.current().map(|e| e.path.clone()) {
            if !self.selected.remove(&path) {
                self.selected.insert(path);
            }
            self.move_by(1);
        }
    }

    pub fn select_where(&mut self, f: impl Fn(&Entry) -> bool) {
        for &i in &self.view {
            if f(&self.all[i]) {
                self.selected.insert(self.all[i].path.clone());
            }
        }
    }

    pub fn invert(&mut self) {
        for &i in &self.view {
            let p = &self.all[i].path;
            if !self.selected.remove(p) {
                self.selected.insert(p.clone());
            }
        }
    }

    fn set_dir(&mut self, dir: PathBuf) -> Result<(), String> {
        let dir = dir.canonicalize().map_err(|e| format!("{}: {e}", dir.display()))?;
        fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let previous = std::mem::replace(&mut self.dir, dir);
        self.selected.clear();
        self.filter.clear();
        self.table = TableState::default();
        self.git.clear();
        self.reload();
        self.focus(&previous);
        Ok(())
    }

    pub fn go(&mut self, dir: PathBuf) -> Result<(), String> {
        let old = self.dir.clone();
        self.set_dir(dir)?;
        if old != self.dir {
            self.back.push(old);
            self.forward.clear();
        }
        Ok(())
    }

    pub fn history(&mut self, forward: bool) -> Result<(), String> {
        let stack = if forward { &mut self.forward } else { &mut self.back };
        let Some(dir) = stack.pop() else { return Ok(()) };
        let old = self.dir.clone();
        self.set_dir(dir)?;
        if forward { self.back.push(old) } else { self.forward.push(old) }
        Ok(())
    }

    /// Marcadores de `git status`, calculados em outra thread. Desligado por
    /// padrão: o git pode executar filtros configurados no próprio repositório.
    pub fn load_git(&mut self) {
        self.git_rx = None;
        if !self.git_on {
            self.git.clear();
            return;
        }
        let dir = self.dir.clone();
        let (tx, rx) = channel();
        self.git_rx = Some(rx);
        std::thread::spawn(move || {
            let run = |args: &[&str]| {
                std::process::Command::new("git")
                    .args(["--no-optional-locks", "-c", "core.fsmonitor=false", "-C"])
                    .arg(&dir)
                    .args(args)
                    .output()
                    .ok()
                    .filter(|o| o.status.success())
                    .map(|o| o.stdout)
            };
            let prefix = run(&["rev-parse", "--show-prefix"]).unwrap_or_default();
            let prefix = prefix.strip_suffix(b"\n").unwrap_or(&prefix);
            let mut map = HashMap::new();
            if let Some(out) = run(&["status", "--porcelain", "-z", "--no-renames", "--", "."]) {
                for rec in out.split(|&b| b == 0).filter(|r| r.len() > 3) {
                    let Some(rel) = rec[3..].strip_prefix(prefix) else { continue };
                    let Some(first) = rel.split(|&b| b == b'/').next() else { continue };
                    let mark = if rec[0] == b'?' { '?' } else if rec[1] != b' ' { 'M' } else { '+' };
                    map.insert(std::ffi::OsStr::from_bytes(first).to_os_string(), mark);
                }
            }
            let _ = tx.send(map);
        });
    }

    pub fn poll_git(&mut self) {
        if let Some(map) = self.git_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.git = map;
            self.git_rx = None;
        }
    }
}
