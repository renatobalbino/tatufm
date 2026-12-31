//! User settings, stored as `key=value` lines in `~/.config/tatu/config`.

use std::fs;
use std::path::Path;

use crate::theme::THEMES;
use crate::{i18n, theme, tools};

const LIMITS_MB: &[u64] = &[1, 5, 10, 25, 50];

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub theme: usize,
    pub portuguese: bool,
    pub preview_mb: u64,
    pub show_hidden: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config { theme: 0, portuguese: false, preview_mb: 10, show_hidden: false }
    }
}

impl Config {
    /// Unknown keys and invalid values are ignored.
    pub fn parse(text: &str) -> Self {
        let mut c = Config::default();
        for (key, value) in text.lines().filter_map(|l| l.split_once('=')) {
            let value = value.trim();
            match key.trim() {
                "theme" => c.theme = THEMES.iter().position(|t| t.name == value).unwrap_or(c.theme),
                "language" => c.portuguese = value == "pt",
                "preview_limit_mb" => c.preview_mb = value.parse().unwrap_or(c.preview_mb),
                "show_hidden" => c.show_hidden = value == "true",
                _ => {}
            }
        }
        c
    }

    fn serialize(&self) -> String {
        format!(
            "theme={}\nlanguage={}\npreview_limit_mb={}\nshow_hidden={}\n",
            THEMES[self.theme].name,
            if self.portuguese { "pt" } else { "en" },
            self.preview_mb,
            self.show_hidden
        )
    }

    pub fn load(path: &Path) -> Self {
        fs::read_to_string(path).map(|t| Self::parse(&t)).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(path, self.serialize())
    }

    /// Makes the settings take effect.
    pub fn apply(&self) {
        theme::select(self.theme);
        i18n::set_portuguese(self.portuguese);
        tools::set_preview_limit(self.preview_mb << 20);
    }

    /// Rows of the settings screen, in the order used by `change`.
    pub fn rows(&self) -> Vec<(&'static str, String)> {
        let yes_no = |b| if b { i18n::tr("yes", "sim") } else { i18n::tr("no", "não") };
        vec![
            (i18n::tr("Theme", "Tema"), THEMES[self.theme].name.into()),
            (i18n::tr("Language", "Idioma"), if self.portuguese { "Português" } else { "English" }.into()),
            (i18n::tr("Preview size limit", "Limite da pré-visualização"), format!("{} MB", self.preview_mb)),
            (i18n::tr("Show hidden files", "Mostrar arquivos ocultos"), yes_no(self.show_hidden).into()),
        ]
    }

    /// Cycles the value of one setting.
    pub fn change(&mut self, row: usize, forward: bool) {
        let step = |now: usize, len: usize| (now + if forward { 1 } else { len - 1 }) % len;
        match row {
            0 => self.theme = step(self.theme, THEMES.len()),
            1 => self.portuguese = !self.portuguese,
            2 => {
                let now = LIMITS_MB.iter().position(|&l| l == self.preview_mb).unwrap_or(2);
                self.preview_mb = LIMITS_MB[step(now, LIMITS_MB.len())];
            }
            3 => self.show_hidden = !self.show_hidden,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_bad_input() {
        let c = Config { theme: 2, portuguese: true, preview_mb: 25, show_hidden: true };
        assert_eq!(Config::parse(&c.serialize()), c);
        assert_eq!(Config::parse("theme=Nope\ngarbage\npreview_limit_mb=x"), Config::default());
    }
}
