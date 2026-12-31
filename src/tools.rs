//! Ferramentas somente-leitura: busca, uso de disco, duplicados, checksums,
//! propriedades, montagens, comparação e pré-visualização.

use crate::i18n::{tr, tf};
use std::collections::{HashMap, HashSet};
use std::ffi::CString;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use md5::Md5;
use sha2::{Digest, Sha256, Sha512};

use crate::archive;
use crate::guard::unescape_mount;
use crate::ops::{Ctx, OpResult};

const LIMIT: usize = 5000;

/// Linha de um resultado; `path` permite saltar até o arquivo.
pub struct Row {
    pub text: String,
    pub path: Option<PathBuf>,
}

impl Row {
    pub fn new(text: impl Into<String>, path: Option<PathBuf>) -> Self {
        Row { text: clean(&text.into()), path }
    }
}

/// Impede que nomes/conteúdos injetem sequências de escape no terminal.
pub fn clean(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\t' => ' ',
            c if c.is_control() || ('\u{202a}'..='\u{202e}').contains(&c) || ('\u{2066}'..='\u{2069}').contains(&c) => '�',
            c => c,
        })
        .collect()
}

pub fn human(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "K", "M", "G", "T", "P"];
    let (mut v, mut i) = (bytes as f64, 0);
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{bytes}B") } else { format!("{v:.1}{}", UNITS[i]) }
}

pub fn date(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0)
        .map(|d| d.with_timezone(&chrono::Local).format(tr("%y-%m-%d %H:%M", "%d/%m/%y %H:%M")).to_string())
        .unwrap_or_default()
}

pub fn mode_string(mode: u32) -> String {
    let kind = match mode & libc::S_IFMT {
        libc::S_IFDIR => 'd',
        libc::S_IFLNK => 'l',
        libc::S_IFCHR => 'c',
        libc::S_IFBLK => 'b',
        libc::S_IFIFO => 'p',
        libc::S_IFSOCK => 's',
        _ => '-',
    };
    let mut s = String::from(kind);
    for (shift, special, ch) in [(6, 0o4000, 's'), (3, 0o2000, 's'), (0, 0o1000, 't')] {
        let bits = mode >> shift;
        s.push(if bits & 4 != 0 { 'r' } else { '-' });
        s.push(if bits & 2 != 0 { 'w' } else { '-' });
        s.push(match (bits & 1 != 0, mode & special != 0) {
            (true, true) => ch,
            (false, true) => ch.to_ascii_uppercase(),
            (true, false) => 'x',
            (false, false) => '-',
        });
    }
    s
}

/// Percorre a árvore sem seguir links e sem entrar em /proc, /sys e /dev.
fn walk(root: &Path, ctx: &Ctx, f: &mut dyn FnMut(&Path, &fs::Metadata) -> bool) -> OpResult {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        ctx.check()?;
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else { continue };
            if !f(&path, &meta) {
                return Ok(());
            }
            if meta.is_dir() && !["/proc", "/sys", "/dev"].iter().any(|p| path == Path::new(p)) {
                stack.push(path);
            }
        }
    }
    Ok(())
}

fn relative(path: &Path, root: &Path) -> String {
    path.strip_prefix(root).unwrap_or(path).display().to_string()
}

/// Busca por nome: glob se tiver `*?[`, senão trecho sem diferenciar maiúsculas.
pub fn find(root: &Path, query: &str, ctx: &Ctx) -> OpResult<Vec<Row>> {
    let lower = query.to_lowercase();
    let pattern = if query.contains(['*', '?', '[']) {
        Some(glob::Pattern::new(&lower).map_err(|e| tf!("invalid pattern: {e}", "padrão inválido: {e}"))?)
    } else {
        None
    };
    let mut rows = Vec::new();
    walk(root, ctx, &mut |path, meta| {
        let name = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        if pattern.as_ref().map_or_else(|| name.contains(&lower), |p| p.matches(&name)) {
            let slash = if meta.is_dir() { "/" } else { "" };
            rows.push(Row::new(format!("{}{slash}", relative(path, root)), Some(path.into())));
            ctx.say(tf!("{} found", "{} encontrados", rows.len()));
        }
        rows.len() < LIMIT
    })?;
    Ok(rows)
}

/// Busca texto dentro dos arquivos (ignora binários e arquivos > 20 MB).
pub fn grep(root: &Path, query: &str, ctx: &Ctx) -> OpResult<Vec<Row>> {
    let needle = query.to_lowercase();
    let mut rows = Vec::new();
    walk(root, ctx, &mut |path, meta| {
        if !meta.is_file() || meta.len() > 20 << 20 {
            return true;
        }
        let Ok(file) = File::open(path) else { return true };
        ctx.say(tf!("{} matches; reading {}", "{} ocorrências; lendo {}", rows.len(), relative(path, root)));
        for (n, line) in BufReader::new(file).split(b'\n').enumerate() {
            let Ok(line) = line else { break };
            if line.contains(&0) || ctx.check().is_err() || rows.len() >= LIMIT {
                break;
            }
            let text = String::from_utf8_lossy(&line);
            if text.to_lowercase().contains(&needle) {
                let snippet: String = text.trim().chars().take(160).collect();
                rows.push(Row::new(format!("{}:{}: {snippet}", relative(path, root), n + 1), Some(path.into())));
            }
        }
        rows.len() < LIMIT
    })?;
    ctx.check()?;
    Ok(rows)
}

/// Bytes ocupados por `path`. Hardlinks contam uma vez e outros discos
/// (dispositivo diferente de `dev`) não são percorridos.
pub fn tree_size(path: &Path, meta: &fs::Metadata, dev: u64, seen: &mut HashSet<u64>, ctx: &Ctx) -> OpResult<u64> {
    let mut total = meta.blocks() * 512;
    if !meta.is_dir() || meta.dev() != dev {
        return Ok(total);
    }
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        ctx.check()?;
        let Ok(children) = fs::read_dir(&dir) else { continue };
        for child in children.flatten() {
            let Ok(m) = child.metadata() else { continue };
            if m.dev() != dev || (m.nlink() > 1 && !m.is_dir() && !seen.insert(m.ino())) {
                continue;
            }
            total += m.blocks() * 512;
            if m.is_dir() {
                stack.push(child.path());
            }
        }
    }
    Ok(total)
}

/// Espaço ocupado por cada item de `root`, do maior para o menor.
pub fn disk_usage(root: &Path, ctx: &Ctx) -> OpResult<Vec<Row>> {
    let dev = fs::metadata(root).map_err(|e| e.to_string())?.dev();
    let mut seen = HashSet::new();
    let mut sizes = Vec::new();
    for entry in fs::read_dir(root).map_err(|e| e.to_string())?.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else { continue };
        ctx.say(tf!("sizing {}", "medindo {}", path.display()));
        let total = tree_size(&path, &meta, dev, &mut seen, ctx)?;
        sizes.push((total, path, meta.is_dir()));
    }
    sizes.sort_by_key(|s| std::cmp::Reverse(s.0));
    let all: u64 = sizes.iter().map(|s| s.0).sum();
    let max = sizes.first().map_or(1, |s| s.0.max(1));
    let mut rows = vec![Row::new(format!("Total: {}", human(all)), None)];
    rows.extend(sizes.into_iter().map(|(size, path, is_dir)| {
        let bar = "█".repeat((size * 20 / max) as usize);
        let slash = if is_dir { "/" } else { "" };
        Row::new(format!("{:>8} {bar:<20} {}{slash}", human(size), relative(&path, root)), Some(path))
    }));
    Ok(rows)
}

fn digest<D: Digest>(path: &Path, ctx: &Ctx) -> OpResult<String> {
    let mut file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut hasher = D::new();
    let mut buf = vec![0; 1 << 16];
    loop {
        ctx.check()?;
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

pub fn checksums(paths: &[PathBuf], ctx: &Ctx) -> OpResult<Vec<Row>> {
    let mut rows = Vec::new();
    for p in paths {
        if !p.is_file() {
            continue;
        }
        ctx.say(tf!("hashing {}", "calculando {}", p.display()));
        rows.push(Row::new(p.display().to_string(), Some(p.clone())));
        rows.push(Row::new(format!("  md5    {}", digest::<Md5>(p, ctx)?), None));
        rows.push(Row::new(format!("  sha256 {}", digest::<Sha256>(p, ctx)?), None));
        rows.push(Row::new(format!("  sha512 {}", digest::<Sha512>(p, ctx)?), None));
    }
    Ok(rows)
}

/// Arquivos com conteúdo idêntico (mesmo tamanho e SHA-256).
pub fn duplicates(root: &Path, ctx: &Ctx) -> OpResult<Vec<Row>> {
    let mut by_size: HashMap<u64, Vec<PathBuf>> = HashMap::new();
    let mut inodes = HashSet::new();
    walk(root, ctx, &mut |path, meta| {
        if meta.is_file() && meta.len() > 0 && inodes.insert((meta.dev(), meta.ino())) {
            by_size.entry(meta.len()).or_default().push(path.into());
        }
        true
    })?;
    let mut groups = Vec::new();
    for (size, files) in by_size.into_iter().filter(|(_, f)| f.len() > 1) {
        let mut by_hash: HashMap<String, Vec<PathBuf>> = HashMap::new();
        for f in files {
            ctx.check()?;
            ctx.say(tf!("comparing {}", "comparando {}", relative(&f, root)));
            if let Ok(h) = digest::<Sha256>(&f, ctx) {
                by_hash.entry(h).or_default().push(f);
            }
        }
        groups.extend(by_hash.into_values().filter(|g| g.len() > 1).map(|g| (size, g)));
    }
    groups.sort_by_key(|(size, g)| std::cmp::Reverse(size * (g.len() as u64 - 1)));
    let mut rows = Vec::new();
    for (size, mut files) in groups {
        files.sort();
        rows.push(Row::new(tf!("── {} copies of {}", "── {} cópias de {}", files.len(), human(size)), None));
        rows.extend(files.into_iter().map(|f| Row::new(format!("   {}", relative(&f, root)), Some(f))));
    }
    Ok(rows)
}

pub fn compare(a: &Path, b: &Path, ctx: &Ctx) -> OpResult<Vec<Row>> {
    let flag = if a.is_dir() && b.is_dir() {
        "-rq"
    } else if a.is_file() && b.is_file() {
        "-u"
    } else {
        return Err(tr("compare two files or two folders", "compare dois arquivos ou duas pastas").into());
    };
    ctx.say(tr("comparing...", "comparando..."));
    let mut child = Command::new("diff")
        .args([flag, "--no-dereference", "--"])
        .args([a, b])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("diff: {e}"))?;
    let out = child.stdout.take().ok_or(tr("no output", "sem saída"))?;
    let mut rows = Vec::new();
    for line in BufReader::new(out).split(b'\n').take(LIMIT) {
        if ctx.check().is_err() {
            break;
        }
        rows.push(Row::new(String::from_utf8_lossy(&line.map_err(|e| e.to_string())?), None));
    }
    let _ = child.kill();
    let _ = child.wait();
    ctx.check()?;
    if rows.is_empty() {
        rows.push(Row::new(tr("No differences.", "Sem diferenças."), None));
    }
    Ok(rows)
}

fn lookup(file: &str, id: u32) -> String {
    let name = fs::read_to_string(file).ok().and_then(|data| {
        data.lines().find_map(|l| {
            let mut f = l.split(':');
            let name = f.next()?;
            (f.nth(1)?.parse::<u32>().ok()? == id).then(|| name.to_string())
        })
    });
    name.unwrap_or_else(|| id.to_string())
}

/// Converte nome ou número em uid/gid.
pub fn parse_id(file: &str, text: &str) -> OpResult<Option<u32>> {
    if text.is_empty() {
        return Ok(None);
    }
    if let Ok(n) = text.parse() {
        return Ok(Some(n));
    }
    let data = fs::read_to_string(file).map_err(|e| e.to_string())?;
    data.lines()
        .find_map(|l| {
            let mut f = l.split(':');
            (f.next()? == text).then(|| f.nth(1)?.parse().ok())?
        })
        .map(Some)
        .ok_or_else(|| tf!("not found in {file}: {text}", "não encontrado em {file}: {text}"))
}

pub fn properties(path: &Path, protection: String) -> OpResult<Vec<Row>> {
    let m = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    let t = m.file_type();
    let kind = if t.is_symlink() {
        tr("symbolic link", "link simbólico")
    } else if t.is_dir() {
        tr("folder", "pasta")
    } else if t.is_file() {
        tr("file", "arquivo")
    } else if t.is_socket() {
        "socket"
    } else if t.is_fifo() {
        "fifo"
    } else {
        tr("device", "dispositivo")
    };
    let mut lines = vec![
        tf!("Path        {}", "Caminho     {}", path.display()),
        tf!("Type        {kind}", "Tipo        {kind}"),
        tf!("Size        {} ({} bytes)", "Tamanho     {} ({} bytes)", human(m.len()), m.len()),
        tf!("On disk     {}", "No disco    {}", human(m.blocks() * 512)),
        tf!("Permissions {} ({:o})", "Permissões  {} ({:o})", mode_string(m.mode()), m.mode() & 0o7777),
        tf!("Owner       {} : {}", "Dono        {} : {}", lookup("/etc/passwd", m.uid()), lookup("/etc/group", m.gid())),
        tf!("Modified    {}", "Modificado  {}", date(m.mtime())),
        tf!("Changed     {}", "Alterado    {}", date(m.ctime())),
        tf!("Accessed    {}", "Acessado    {}", date(m.atime())),
        tf!("Inode       {} (device {}, {} links)", "Inode       {} (dispositivo {}, {} links)", m.ino(), m.dev(), m.nlink()),
        tf!("Protection  {protection}", "Proteção    {protection}"),
    ];
    if t.is_symlink()
        && let Ok(target) = fs::read_link(path) {
            lines.push(tf!("Points to   {}", "Aponta para {}", target.display()));
        }
    if let Ok(out) = Command::new("file").arg("-b").arg("--").arg(path).output() {
        lines.push(tf!("Content     {}", "Conteúdo    {}", String::from_utf8_lossy(&out.stdout).trim()));
    }
    Ok(lines.into_iter().map(|l| Row::new(l, None)).collect())
}

/// (total, livre para o usuário) do sistema de arquivos de `path`.
pub fn space(path: &Path) -> Option<(u64, u64)> {
    let c = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    (unsafe { libc::statvfs(c.as_ptr(), &mut s) } == 0)
        .then(|| (s.f_blocks * s.f_frsize, s.f_bavail * s.f_frsize))
}

pub struct Mount {
    pub source: String,
    pub path: PathBuf,
    pub fstype: String,
    pub total: u64,
    pub free: u64,
}

pub fn mount_list() -> Vec<Mount> {
    let data = fs::read("/proc/self/mounts").unwrap_or_default();
    data.split(|&b| b == b'\n')
        .filter_map(|line| {
            let f: Vec<&[u8]> = line.split(|&b| b == b' ').collect();
            if f.len() < 3 {
                return None;
            }
            let path = PathBuf::from(std::ffi::OsString::from_vec(unescape_mount(f[1])));
            let (total, free) = space(&path).filter(|s| s.0 > 0)?;
            let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
            Some(Mount { source: text(f[0]), path, fstype: text(f[2]), total, free })
        })
        .collect()
}

pub fn mounts() -> Vec<Row> {
    mount_list()
        .into_iter()
        .map(|m| {
            let used = (m.total - m.free) * 100 / m.total;
            Row::new(
                format!(
                    "{used:>3}%  livre {:>8} de {:>8}  {:<8} {}",
                    human(m.free),
                    human(m.total),
                    m.fstype,
                    m.path.display()
                ),
                Some(m.path),
            )
        })
        .collect()
}

/// Acima disto o conteúdo não é aberto na pré-visualização.
static PREVIEW_LIMIT: AtomicU64 = AtomicU64::new(10 << 20);

pub fn set_preview_limit(bytes: u64) {
    PREVIEW_LIMIT.store(bytes, Ordering::Relaxed);
}

pub fn preview_limit() -> u64 {
    PREVIEW_LIMIT.load(Ordering::Relaxed)
}

/// Tamanho do arquivo, se ele for grande demais para pré-visualizar.
pub fn too_big(path: &Path) -> Option<u64> {
    fs::metadata(path).ok().filter(|m| m.is_file() && m.len() > preview_limit()).map(|m| m.len())
}

pub fn preview(path: &Path, max: usize) -> Vec<String> {
    let lines = preview_raw(path, max).unwrap_or_else(|e| vec![format!("({e})")]);
    lines.iter().map(|l| clean(l)).collect()
}

fn preview_raw(path: &Path, max: usize) -> OpResult<Vec<String>> {
    let meta = fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.is_dir() {
        let mut names: Vec<String> = fs::read_dir(path)
            .map_err(|e| e.to_string())?
            .take(2000)
            .flatten()
            .map(|e| {
                let slash = if e.path().is_dir() { "/" } else { "" };
                format!("{}{slash}", e.file_name().to_string_lossy())
            })
            .collect();
        names.sort_by_key(|n| (!n.ends_with('/'), n.to_lowercase()));
        if names.is_empty() {
            names.push(tr("(empty folder)", "(pasta vazia)").into());
        }
        return Ok(names);
    }
    // Abrir fifo ou dispositivo travaria a interface.
    if !meta.is_file() {
        return Ok(vec![tr("(special file)", "(arquivo especial)").into()]);
    }
    // Nem compactados: listar um .tar.gz exige descompactá-lo.
    if meta.len() > preview_limit() {
        return Ok(vec![tf!("Large file ({}): content not loaded.", "Arquivo grande ({}): conteúdo não carregado.", human(meta.len()))]);
    }
    if archive::is_archive(path) {
        return archive::list(path, max);
    }
    let mut data = Vec::new();
    File::open(path)
        .map_err(|e| e.to_string())?
        .take(64 << 10)
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    if data.contains(&0) {
        return Ok(data
            .chunks(16)
            .take(max)
            .enumerate()
            .map(|(i, c)| {
                let hex: String = c.iter().map(|b| format!("{b:02x} ")).collect();
                let ascii: String =
                    c.iter().map(|&b| if (32..127).contains(&b) { b as char } else { '.' }).collect();
                format!("{:06x}  {hex:<48} {ascii}", i * 16)
            })
            .collect());
    }
    Ok(String::from_utf8_lossy(&data).lines().take(max).map(String::from).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_duplicates_and_checksums() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir(tmp.path().join("d")).unwrap();
        fs::write(tmp.path().join("a.TXT"), "Olá mundo\n").unwrap();
        fs::write(tmp.path().join("d/b.bin"), "Olá mundo\n").unwrap();
        let ctx = Ctx::default();
        assert_eq!(find(tmp.path(), "*.txt", &ctx).unwrap().len(), 1);
        assert_eq!(grep(tmp.path(), "olá", &ctx).unwrap().len(), 2);
        assert_eq!(duplicates(tmp.path(), &ctx).unwrap().len(), 3);
        assert_eq!(disk_usage(tmp.path(), &ctx).unwrap().len(), 3);
    }

    #[test]
    fn big_files_are_not_opened() {
        let tmp = tempfile::tempdir().unwrap();
        for name in ["g.txt", "g.tar.gz"] {
            let path = tmp.path().join(name);
            File::create(&path).unwrap().set_len(preview_limit() + 1).unwrap();
            assert!(too_big(&path).is_some());
            assert!(preview(&path, 10)[0].starts_with("Large file"), "{name}");
        }
    }

    #[test]
    fn formatting() {
        assert_eq!(mode_string(libc::S_IFDIR | 0o1755), "drwxr-xr-t");
        assert_eq!(human(1536), "1.5K");
        assert_eq!(clean("a\x1b[2Jb"), "a�[2Jb");
    }
}
