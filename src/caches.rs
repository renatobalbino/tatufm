//! Caches dos gerenciadores de pacotes instalados. Somente leitura: a limpeza
//! é feita pelo usuário (comando oficial, ou abrindo a pasta).

use crate::i18n::{tr, tf};
use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::ops::{Ctx, OpResult};
use crate::tools::{Row, human, tree_size};

/// Um cache conhecido e como limpá-lo.
struct Cache {
    name: &'static str,
    /// `~/...` é relativo ao HOME.
    path: &'static str,
    /// (variável, sufixo acrescentado ao valor dela)
    env: Option<(&'static str, &'static str)>,
    clean: &'static str,
}

macro_rules! cache {
    ($name:expr, $path:expr, $clean:expr) => {
        Cache { name: $name, path: $path, env: None, clean: $clean }
    };
    ($name:expr, $path:expr, $clean:expr, $var:expr, $suffix:expr) => {
        Cache { name: $name, path: $path, env: Some(($var, $suffix)), clean: $clean }
    };
}

const CACHES: &[Cache] = &[
    cache!("npm", "~/.npm/_cacache", "npm cache clean --force", "npm_config_cache", "_cacache"),
    cache!("npx", "~/.npm/_npx", "delete the folder", "npm_config_cache", "_npx"),
    cache!("yarn", "~/.cache/yarn", "yarn cache clean"),
    cache!("yarn berry", "~/.yarn/berry/cache", "yarn cache clean --mirror"),
    cache!("pnpm (store)", "~/.local/share/pnpm/store", "pnpm store prune"),
    cache!("bun", "~/.bun/install/cache", "bun pm cache rm"),
    cache!("deno", "~/.cache/deno", "deno clean", "DENO_DIR", ""),
    cache!("cargo (registry)", "~/.cargo/registry", "delete the folder (downloaded again)", "CARGO_HOME", "registry"),
    cache!("cargo (git)", "~/.cargo/git", "delete the folder", "CARGO_HOME", "git"),
    cache!("rustup (downloads)", "~/.rustup/downloads", "delete the folder", "RUSTUP_HOME", "downloads"),
    cache!("sccache", "~/.cache/sccache", "delete the folder", "SCCACHE_DIR", ""),
    cache!("pip", "~/.cache/pip", "pip cache purge", "PIP_CACHE_DIR", ""),
    cache!("uv", "~/.cache/uv", "uv cache clean", "UV_CACHE_DIR", ""),
    cache!("poetry", "~/.cache/pypoetry", "poetry cache clear --all <nome>", "POETRY_CACHE_DIR", ""),
    cache!("go (modules)", "~/go/pkg/mod", "go clean -modcache", "GOMODCACHE", ""),
    cache!("go (build)", "~/.cache/go-build", "go clean -cache", "GOCACHE", ""),
    cache!("maven", "~/.m2/repository", "delete the folder (downloaded again)"),
    cache!("gradle", "~/.gradle/caches", "gradle --stop, then delete", "GRADLE_USER_HOME", "caches"),
    cache!("composer", "~/.cache/composer", "composer clear-cache", "COMPOSER_CACHE_DIR", ""),
    cache!("composer (antigo)", "~/.composer/cache", "composer clear-cache"),
    cache!("nuget", "~/.nuget/packages", "dotnet nuget locals all --clear", "NUGET_PACKAGES", ""),
    cache!("bundler", "~/.bundle/cache", "delete the folder"),
    cache!("ccache", "~/.cache/ccache", "ccache -C", "CCACHE_DIR", ""),
    cache!("pacman", "/var/cache/pacman/pkg", "sudo paccache -r"),
    cache!("paru (AUR)", "~/.cache/paru", "paru -Sc"),
    cache!("yay (AUR)", "~/.cache/yay", "yay -Sc"),
    cache!("apt", "/var/cache/apt/archives", "sudo apt clean"),
    cache!("dnf", "/var/cache/dnf", "sudo dnf clean all"),
    cache!("dnf5", "/var/cache/libdnf5", "sudo dnf clean all"),
    cache!("zypper", "/var/cache/zypp", "sudo zypper clean"),
    cache!("flatpak (temp)", "/var/tmp/flatpak-cache", "flatpak uninstall --unused"),
];

/// As dicas que não são comandos também são traduzidas.
fn hint(clean: &'static str) -> &'static str {
    match clean {
        "delete the folder" => tr(clean, "apagar a pasta"),
        "delete the folder (downloaded again)" => tr(clean, "apagar a pasta (é baixada de novo)"),
        "gradle --stop, then delete" => tr(clean, "gradle --stop e apagar"),
        command => command,
    }
}

fn locate(c: &Cache, home: &Path, env: &dyn Fn(&str) -> Option<PathBuf>) -> PathBuf {
    if let Some((var, suffix)) = c.env
        && let Some(base) = env(var) {
            return if suffix.is_empty() { base } else { base.join(suffix) };
        }
    match c.path.strip_prefix("~/") {
        // XDG_CACHE_HOME realoca tudo que fica em ~/.cache.
        Some(rest) => match (rest.strip_prefix(".cache/"), env("XDG_CACHE_HOME")) {
            (Some(sub), Some(base)) => base.join(sub),
            _ => home.join(rest),
        },
        None => PathBuf::from(c.path),
    }
}

/// Caches existentes nesta máquina, do maior para o menor.
pub fn scan(home: &Path, ctx: &Ctx) -> OpResult<Vec<Row>> {
    let env = |var: &str| std::env::var_os(var).filter(|v| !v.is_empty()).map(PathBuf::from);
    let mut found = Vec::new();
    let mut visited = HashSet::new();
    for c in CACHES {
        let path = locate(c, home, &env);
        let Ok(meta) = fs::metadata(&path) else { continue };
        if !meta.is_dir() || !visited.insert((meta.dev(), meta.ino())) {
            continue;
        }
        ctx.say(tf!("sizing {}", "medindo {}", c.name));
        let size = tree_size(&path, &meta, meta.dev(), &mut HashSet::new(), ctx)?;
        // Sem permissão de leitura o tamanho fica incompleto.
        let partial = if fs::read_dir(&path).is_err() { tr(" (no permission)", " (sem permissão)") } else { "" };
        found.push((size, c, path, partial));
    }
    found.sort_by_key(|f| std::cmp::Reverse(f.0));
    let total: u64 = found.iter().map(|f| f.0).sum();
    let mut rows = vec![Row::new(tf!("{} cache(s), {} in total", "{} cache(s), {} no total", found.len(), human(total)), None)];
    for (size, c, path, partial) in found {
        rows.push(Row::new(
            format!("{:>8}  {:<22} {}{partial}", human(size), c.name, path.display()),
            Some(path),
        ));
        rows.push(Row::new(tf!("{:>10}clean: {}", "{:>10}limpar: {}", "", hint(c.clean)), None));
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_overrides_change_location() {
        let npm = &CACHES[0];
        let pip = CACHES.iter().find(|c| c.name == "pip").unwrap();
        let none = |_: &str| None;
        assert_eq!(locate(npm, Path::new("/h"), &none), PathBuf::from("/h/.npm/_cacache"));
        let custom = |v: &str| (v == "npm_config_cache").then(|| PathBuf::from("/x"));
        assert_eq!(locate(npm, Path::new("/h"), &custom), PathBuf::from("/x/_cacache"));
        let xdg = |v: &str| (v == "XDG_CACHE_HOME").then(|| PathBuf::from("/c"));
        assert_eq!(locate(pip, Path::new("/h"), &xdg), PathBuf::from("/c/pip"));
    }

    #[test]
    fn lists_only_what_exists() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join(".m2/repository")).unwrap();
        fs::write(tmp.path().join(".m2/repository/a.jar"), "x").unwrap();
        let rows = scan(tmp.path(), &Ctx::default()).unwrap();
        assert!(rows.iter().any(|r| r.text.contains("maven")));
    }
}
