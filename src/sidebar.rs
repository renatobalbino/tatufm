//! Coluna lateral (locais, favoritos, discos) e abas da visão da direita.

use crate::i18n::{tr, tf};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::app::Action;
use crate::tools::{self, clean};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Focus {
    Files,
    Places,
    Marks,
    Disks,
}

pub const SIDE: [Focus; 3] = [Focus::Places, Focus::Marks, Focus::Disks];

impl Focus {
    /// Posição na lateral; `None` para os arquivos.
    pub fn side(self) -> Option<usize> {
        SIDE.iter().position(|&f| f == self)
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Tab {
    Content,
    Info,
    Usage,
}

pub const TABS: [(Tab, &str, &str); 3] =
    [(Tab::Content, "Content", "Conteúdo"), (Tab::Info, "Info", "Informações"), (Tab::Usage, "Usage", "Uso")];

pub struct Item {
    pub label: String,
    pub detail: String,
    pub path: Option<PathBuf>,
    /// Atalho que abre uma tela em vez de uma pasta.
    pub action: Option<Action>,
}

impl Item {
    pub fn folder(label: impl Into<String>, path: PathBuf) -> Self {
        Item { label: clean(&label.into()), detail: String::new(), path: Some(path), action: None }
    }
}

/// HOME, pastas XDG que existirem, raiz, lixeira e caches.
pub fn places(home: &Path) -> Vec<Item> {
    let mut items = vec![Item::folder(tr("~ Home", "~ Início"), home.into())];
    let dirs = fs::read_to_string(home.join(".config/user-dirs.dirs")).unwrap_or_default();
    for line in dirs.lines() {
        let Some((key, value)) = line.split_once('=') else { continue };
        if !key.starts_with("XDG_") {
            continue;
        }
        let value = value.trim_matches('"');
        let path = match value.strip_prefix("$HOME/") {
            Some(rest) => home.join(rest),
            None => PathBuf::from(value),
        };
        let trimmed: PathBuf = path.components().collect();
        if trimmed != home && trimmed.is_dir() {
            let name = trimmed.file_name().unwrap_or_default().to_string_lossy().into_owned();
            items.push(Item::folder(format!("  {name}"), trimmed));
        }
    }
    items.push(Item::folder(tr("/ Root", "/ Raiz"), "/".into()));
    for (label, action) in [(tr("♻ Trash", "♻ Lixeira"), Action::TrashView), (tr("⚙ Package caches", "⚙ Caches de pacotes"), Action::Caches)] {
        items.push(Item { label: label.into(), detail: String::new(), path: None, action: Some(action) });
    }
    items
}

/// Discos reais, um por dispositivo (subvolumes btrfs aparecem uma vez).
pub fn disks() -> Vec<Item> {
    const VIRTUAL: &[&str] = &["tmpfs", "devtmpfs", "efivarfs", "ramfs", "squashfs", "overlay", "fuse.portal"];
    let mut seen = HashSet::new();
    tools::mount_list()
        .into_iter()
        .filter(|m| !VIRTUAL.contains(&m.fstype.as_str()) && seen.insert(m.source.clone()))
        .map(|m| {
            let used = (m.total - m.free) * 100 / m.total;
            Item {
                label: clean(&m.path.display().to_string()),
                detail: tf!("{used}% · {} free", "{used}% · {} livres", tools::human(m.free)),
                path: Some(m.path),
                action: None,
            }
        })
        .collect()
}
