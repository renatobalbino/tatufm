//! Guardrails: decidem se um caminho pode ser removido, alterado ou receber arquivos.
//!
//! Toda operação em `ops` e `archive` consulta este módulo. Na dúvida (caminho
//! que não dá para resolver), o resultado é bloqueio.

use crate::i18n::{tr, tf};
use std::fs;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    /// Permitido somente após confirmação digitada.
    Confirm(String),
    /// Nunca permitido por este programa.
    Block(String),
}

impl Verdict {
    pub fn require(&self, confirmed: bool) -> Result<(), String> {
        match self {
            Verdict::Allow => Ok(()),
            Verdict::Confirm(_) if confirmed => Ok(()),
            Verdict::Confirm(why) => Err(tf!("needs confirmation: {why}", "requer confirmação: {why}")),
            Verdict::Block(why) => Err(tf!("BLOCKED: {why}", "BLOQUEADO: {why}")),
        }
    }
}

/// Árvores do sistema: elas e todo o conteúdo são intocáveis.
const SYSTEM_TREES: &[&str] = &[
    "/boot", "/efi", "/etc", "/usr", "/bin", "/sbin", "/lib", "/lib64", "/lib32", "/proc", "/sys",
    "/dev", "/root", "/var", "/run", "/nix", "/.snapshots", "/lost+found",
];
/// Exceções dentro das árvores do sistema (conteúdo do usuário).
const SYSTEM_EXCEPTIONS: &[&str] = &["/var/tmp", "/run/media"];
/// Diretórios cujos filhos diretos são "raízes" (lares, pontos de montagem).
const CONTAINERS: &[&str] = &["/", "/home", "/mnt", "/media", "/var", "/run/media"];
/// Segredos do usuário, relativos ao HOME.
const SECRETS: &[&str] = &[".ssh", ".gnupg", ".password-store", ".local/share/keyrings"];

pub struct Guard {
    home: PathBuf,
    uid: u32,
    mounts: Vec<PathBuf>,
    fixed_mounts: bool,
}

/// Resolve os links do diretório pai, mas não o último componente: remover um
/// link simbólico remove o link, nunca o alvo.
pub fn resolve(path: &Path) -> Result<PathBuf, String> {
    if path == Path::new("/") {
        return Ok(path.to_path_buf());
    }
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(tf!("invalid path: {}", "caminho inválido: {}", path.display()));
    };
    let parent = if parent.as_os_str().is_empty() { Path::new(".") } else { parent };
    let parent = parent
        .canonicalize()
        .map_err(|e| tf!("could not resolve {}: {e}", "não foi possível resolver {}: {e}", parent.display()))?;
    Ok(parent.join(name))
}

/// Contas de serviço podem ter HOME em `/` ou numa pasta do sistema; aceitar
/// isso liberaria a árvore inteira, então esse HOME é descartado.
fn sane_home(home: PathBuf) -> PathBuf {
    let system = home.parent().is_none()
        || SYSTEM_TREES.iter().any(|t| *t != "/root" && *t != "/var" && home.starts_with(t))
        || home == Path::new("/var");
    if system { PathBuf::from("/nonexistent-home") } else { home }
}

fn read_mounts() -> Vec<PathBuf> {
    let Ok(data) = fs::read("/proc/self/mounts") else {
        return Vec::new();
    };
    data.split(|&b| b == b'\n')
        .filter_map(|line| line.split(|&b| b == b' ').nth(1))
        .map(|field| PathBuf::from(std::ffi::OsString::from_vec(unescape_mount(field))))
        .collect()
}

/// `/proc/mounts` codifica espaço, tab etc. como `\ooo` (octal).
pub fn unescape_mount(field: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(field.len());
    let mut i = 0;
    while i < field.len() {
        if field[i] == b'\\' && i + 3 < field.len() {
            let oct = std::str::from_utf8(&field[i + 1..i + 4]).ok();
            if let Some(byte) = oct.and_then(|s| u8::from_str_radix(s, 8).ok()) {
                out.push(byte);
                i += 4;
                continue;
            }
        }
        out.push(field[i]);
        i += 1;
    }
    out
}

impl Guard {
    pub fn system() -> Self {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/root".into());
        let home = sane_home(home.canonicalize().unwrap_or(home));
        Guard { home, uid: unsafe { libc::getuid() }, mounts: read_mounts(), fixed_mounts: false }
    }

    /// Guard com HOME e montagens arbitrários (testes).
    #[cfg(test)]
    pub fn with(home: PathBuf, mounts: Vec<PathBuf>) -> Self {
        Guard { home, uid: unsafe { libc::getuid() }, mounts, fixed_mounts: true }
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    /// Relê a tabela de montagens (pendrives entram e saem com o app aberto).
    pub fn refresh(&mut self) {
        if !self.fixed_mounts {
            self.mounts = read_mounts();
        }
    }

    /// Para remover, mover ou renomear `path`.
    pub fn check_remove(&self, path: &Path) -> Verdict {
        match resolve(path) {
            Ok(p) => self.classify(&p),
            Err(e) => Verdict::Block(e),
        }
    }

    /// Para alterar conteúdo ou metadados (segue links simbólicos).
    pub fn check_modify(&self, path: &Path) -> Verdict {
        match path.canonicalize() {
            Ok(p) => self.classify(&p),
            Err(e) => Verdict::Block(tf!("could not resolve {}: {e}", "não foi possível resolver {}: {e}", path.display())),
        }
    }

    /// Para criar entradas novas dentro de `dir`.
    pub fn check_into(&self, dir: &Path) -> Verdict {
        let p = match dir.canonicalize() {
            Ok(p) => p,
            Err(e) => return Verdict::Block(tf!("invalid destination {}: {e}", "destino inválido {}: {e}", dir.display())),
        };
        if p == Path::new("/") {
            return Verdict::Block(tr("creating files in / is not allowed", "não é permitido criar arquivos na raiz /").into());
        }
        if SECRETS.iter().any(|s| p.starts_with(self.home.join(s))) {
            return Verdict::Confirm(tf!("{} holds keys/secrets", "{} guarda chaves/segredos", p.display()));
        }
        if p.starts_with(&self.home) {
            return Verdict::Allow;
        }
        if let Some(why) = self.system_reason(&p) {
            return Verdict::Block(why);
        }
        if self.uid == 0 {
            return Verdict::Confirm(tr("running as root outside HOME", "executando como root fora do HOME").into());
        }
        Verdict::Allow
    }

    fn system_reason(&self, p: &Path) -> Option<String> {
        let excepted = SYSTEM_EXCEPTIONS.iter().any(|e| p.starts_with(e) && p != Path::new(e));
        if !excepted
            && let Some(tree) = SYSTEM_TREES.iter().find(|t| p.starts_with(t)) {
                return Some(tf!("{} belongs to the system area {tree}", "{} pertence à área do sistema {tree}", p.display()));
            }
        self.alias_reason(p)
    }

    /// Detecta bind mounts que expõem uma área protegida por outro caminho,
    /// comparando (dispositivo, inode) dos ancestrais.
    fn alias_reason(&self, p: &Path) -> Option<String> {
        let protected: Vec<(u64, u64, PathBuf)> = ["/etc", "/usr", "/boot", "/var/lib"]
            .iter()
            .map(PathBuf::from)
            .chain(SECRETS.iter().map(|s| self.home.join(s)))
            .filter_map(|r| fs::metadata(&r).ok().map(|m| (m.dev(), m.ino(), r)))
            .collect();
        for ancestor in p.ancestors() {
            let Ok(meta) = fs::symlink_metadata(ancestor) else { continue };
            for (dev, ino, root) in &protected {
                if meta.dev() == *dev && meta.ino() == *ino && !p.starts_with(root) {
                    return Some(tf!("{} is a mirror of {}", "{} é um espelho de {}", ancestor.display(), root.display()));
                }
            }
        }
        None
    }

    /// Classifica um caminho já resolvido, para remoção ou alteração.
    fn classify(&self, p: &Path) -> Verdict {
        use Verdict::*;
        let show = p.display();
        if p == Path::new("/") {
            return Block(tr("the filesystem root", "a raiz do sistema").into());
        }
        if self.home.starts_with(p) {
            return Block(tf!("{show} is (or contains) your HOME directory", "{show} é (ou contém) o seu diretório HOME"));
        }
        if let Some(m) = self.mounts.iter().find(|m| m.starts_with(p)) {
            return Block(tf!("{show} is (or contains) the mount point {}", "{show} é (ou contém) o ponto de montagem {}", m.display()));
        }
        for secret in SECRETS {
            let s = self.home.join(secret);
            if p.starts_with(&s) || s.starts_with(p) {
                return Block(tf!("{show} involves keys/secrets (~/{secret})", "{show} envolve chaves/segredos (~/{secret})"));
            }
        }
        if let Ok(rel) = p.strip_prefix(&self.home) {
            if let Some(why) = self.alias_reason(p) {
                return Block(why);
            }
            let first = rel.components().next().map(|c| c.as_os_str().to_string_lossy().into_owned());
            let first = first.unwrap_or_default();
            let top_level = rel.components().count() == 1;
            if (top_level && first.starts_with('.')) || first == ".config" || first == ".local" {
                return Confirm(tf!("{show} is personal configuration", "{show} é configuração pessoal"));
            }
            return self.content_warning(p);
        }
        if p.parent().is_some_and(|parent| CONTAINERS.iter().any(|c| parent == Path::new(c))) {
            return Block(tf!("{show} is a top-level system directory", "{show} é um diretório raiz do sistema"));
        }
        if let Some(why) = self.system_reason(p) {
            return Block(why);
        }
        if self.uid == 0 {
            return Confirm(tr("running as root outside HOME", "executando como root fora do HOME").into());
        }
        if fs::symlink_metadata(p).is_ok_and(|m| m.uid() != self.uid) {
            return Confirm(tf!("{show} belongs to another user", "{show} pertence a outro usuário"));
        }
        if p.starts_with("/opt") || p.starts_with("/srv") {
            return Confirm(tf!("{show} is in a software/services area", "{show} está em área de software/serviços"));
        }
        self.content_warning(p)
    }

    fn content_warning(&self, p: &Path) -> Verdict {
        if p.components().any(|c| c.as_os_str() == ".git") {
            return Verdict::Confirm(tf!("{} is part of a git repository", "{} faz parte de um repositório git", p.display()));
        }
        let is_dir = fs::symlink_metadata(p).is_ok_and(|m| m.is_dir());
        if is_dir && p.join(".git").exists() {
            return Verdict::Confirm(tf!("{} contains a git repository", "{} contém um repositório git", p.display()));
        }
        Verdict::Allow
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, Guard, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap().join("home/u");
        for d in [".ssh", ".config/app", ".local/share", "docs", "repo/.git", "usb"] {
            fs::create_dir_all(home.join(d)).unwrap();
        }
        fs::write(home.join(".ssh/id"), "k").unwrap();
        fs::write(home.join("docs/a.txt"), "a").unwrap();
        fs::write(home.join(".bashrc"), "x").unwrap();
        let guard = Guard::with(home.clone(), vec!["/".into(), home.join("usb")]);
        (tmp, guard, home)
    }

    fn blocked(v: Verdict) -> bool {
        matches!(v, Verdict::Block(_))
    }

    #[test]
    fn system_paths_are_blocked() {
        let (_t, g, _) = setup();
        for p in ["/", "/etc", "/etc/passwd", "/usr/bin/env", "/bin", "/boot", "/proc/1", "/var", "/var/lib", "/home", "/tmp", "/opt", "/dev/null"] {
            assert!(blocked(g.check_remove(Path::new(p))), "{p} deveria estar bloqueado");
        }
        assert!(blocked(g.check_into(Path::new("/etc"))));
        assert!(blocked(g.check_into(Path::new("/usr"))));
    }

    #[test]
    fn traversal_does_not_escape() {
        let (_t, g, home) = setup();
        let sneaky = home.join("docs/../.ssh/id");
        assert!(blocked(g.check_remove(&sneaky)));
        assert!(blocked(g.check_remove(&home.join("docs/.."))));
    }

    #[test]
    fn home_secrets_and_mounts_are_blocked() {
        let (_t, g, home) = setup();
        for p in [home.clone(), home.parent().unwrap().to_path_buf(), home.join(".ssh"), home.join(".ssh/id"), home.join(".local"), home.join("usb")] {
            assert!(blocked(g.check_remove(&p)), "{p:?} deveria estar bloqueado");
        }
    }

    #[test]
    fn config_and_git_need_confirmation() {
        let (_t, g, home) = setup();
        for p in [".bashrc", ".config", ".config/app", "repo", "repo/.git"] {
            assert!(matches!(g.check_remove(&home.join(p)), Verdict::Confirm(_)), "{p}");
        }
        assert_eq!(g.check_remove(&home.join("docs/a.txt")), Verdict::Allow);
    }

    #[test]
    fn symlink_removal_judges_the_link_but_modify_judges_the_target() {
        let (_t, g, home) = setup();
        let link = home.join("docs/etc-link");
        std::os::unix::fs::symlink("/etc", &link).unwrap();
        assert_eq!(g.check_remove(&link), Verdict::Allow);
        assert!(blocked(g.check_modify(&link)));
        assert!(blocked(g.check_into(&link)));
        assert!(blocked(g.check_remove(&link.join("passwd"))));
    }

    #[test]
    fn system_home_is_ignored() {
        for h in ["/", "/etc", "/usr/share/x", "/var"] {
            assert_eq!(sane_home(h.into()), PathBuf::from("/nonexistent-home"), "{h}");
        }
        for h in ["/home/u", "/root", "/var/home/u"] {
            assert_eq!(sane_home(h.into()), PathBuf::from(h), "{h}");
        }
    }

    #[test]
    fn mount_escapes() {
        assert_eq!(unescape_mount(br"/run/media/u/My\040Disk"), b"/run/media/u/My Disk");
    }
}
