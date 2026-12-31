//! Compactar, extrair e listar arquivos (zip nativo; tar via o `tar` do sistema).

use crate::i18n::{tr, tf};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

use crate::guard::Guard;
use crate::ops::{Ctx, OpResult, exists, unique, valid_name};

const TAR_EXTS: &[&str] = &[".tar", ".tar.gz", ".tgz", ".tar.xz", ".txz", ".tar.zst", ".tar.bz2", ".tbz2"];
const ZIP_EXTS: &[&str] = &[".zip", ".jar", ".apk", ".epub"];

fn suffix<'a>(path: &Path, list: &[&'a str]) -> Option<&'a str> {
    let name = path.file_name()?.to_string_lossy().to_lowercase();
    list.iter().find(|e| name.ends_with(*e)).copied()
}

pub fn is_archive(path: &Path) -> bool {
    suffix(path, TAR_EXTS).or_else(|| suffix(path, ZIP_EXTS)).is_some()
}

fn wait(mut child: Child, ctx: &Ctx) -> OpResult {
    // stderr é lido em paralelo para o processo não travar com o pipe cheio.
    let stderr = child.stderr.take().map(|mut s| {
        std::thread::spawn(move || {
            let mut text = Vec::new();
            let _ = s.read_to_end(&mut text);
            String::from_utf8_lossy(&text).into_owned()
        })
    });
    loop {
        if let Err(e) = ctx.check() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(status) if status.success() => return Ok(()),
            Some(status) => {
                let text = stderr.and_then(|t| t.join().ok()).unwrap_or_default();
                let first = text.lines().next().unwrap_or("").to_string();
                return Err(tf!("tar failed ({status}): {first}", "tar falhou ({status}): {first}"));
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// Compacta `sources` (todos da mesma pasta) em `dir/name`.
pub fn compress(guard: &Guard, sources: &[PathBuf], dir: &Path, name: &str, confirmed: bool, ctx: &Ctx) -> OpResult<PathBuf> {
    valid_name(name)?;
    guard.check_into(dir).require(confirmed)?;
    let out = dir.join(name);
    if exists(&out) {
        return Err(tf!("already exists: {}", "já existe: {}", out.display()));
    }
    let base = sources.first().and_then(|p| p.parent()).ok_or(tr("nothing selected", "nada selecionado"))?;
    let is_zip = suffix(&out, ZIP_EXTS).is_some();
    if !is_zip && suffix(&out, TAR_EXTS).is_none() {
        return Err(tr("use .zip, .tar, .tar.gz, .tar.xz, .tar.zst or .tar.bz2", "use .zip, .tar, .tar.gz, .tar.xz, .tar.zst ou .tar.bz2").into());
    }
    // Senão o arquivo de saída entraria nele mesmo.
    let real_dir = dir.canonicalize().map_err(|e| e.to_string())?;
    if sources.iter().any(|s| s.is_dir() && !s.is_symlink() && real_dir.starts_with(s)) {
        return Err(tr("the destination is inside one of the compressed items", "o destino está dentro de um dos itens compactados").into());
    }
    let result = if is_zip {
        zip_create(sources, base, &out, ctx)
    } else {
        ctx.say(tr("compressing with tar...", "compactando com tar..."));
        let mut cmd = Command::new("tar");
        cmd.arg("-acf").arg(&out).arg("-C").arg(base).arg("--");
        for s in sources {
            cmd.arg(s.file_name().ok_or(tr("source has no name", "origem sem nome"))?);
        }
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
        cmd.spawn().map_err(|e| format!("tar: {e}")).and_then(|c| wait(c, ctx))
    };
    if let Err(e) = result {
        let _ = fs::remove_file(&out); // criado agora por nós
        return Err(e);
    }
    Ok(out)
}

fn zip_create(sources: &[PathBuf], base: &Path, out: &Path, ctx: &Ctx) -> OpResult {
    let file = File::create_new(out).map_err(|e| tf!("create zip: {e}", "criar zip: {e}"))?;
    let mut zip = ZipWriter::new(file);
    let mut stack: Vec<PathBuf> = sources.to_vec();
    while let Some(path) = stack.pop() {
        ctx.check()?;
        let err = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        let meta = fs::symlink_metadata(&path).map_err(|e| err(&e))?;
        let name = path.strip_prefix(base).map_err(|e| err(&e))?.to_str().ok_or_else(|| err(&tr("name is not UTF-8", "nome não é UTF-8")))?;
        let opts = SimpleFileOptions::default().unix_permissions(meta.permissions().mode()).large_file(true);
        ctx.say(format!("zip: {name}"));
        if meta.is_symlink() {
            let target = fs::read_link(&path).map_err(|e| err(&e))?;
            zip.add_symlink(name, target.to_string_lossy(), opts).map_err(|e| err(&e))?;
        } else if meta.is_dir() {
            zip.add_directory(name, opts).map_err(|e| err(&e))?;
            for entry in fs::read_dir(&path).map_err(|e| err(&e))? {
                stack.push(entry.map_err(|e| err(&e))?.path());
            }
        } else if meta.is_file() {
            zip.start_file(name, opts).map_err(|e| err(&e))?;
            io::copy(&mut File::open(&path).map_err(|e| err(&e))?, &mut zip).map_err(|e| err(&e))?;
        } else {
            return Err(err(&tr("special files cannot be compressed", "arquivo especial não pode ser compactado")));
        }
    }
    zip.finish().map_err(|e| e.to_string())?;
    Ok(())
}

/// Extrai sempre para uma pasta nova dentro de `dir`, sem sobrescrever nada.
pub fn extract(guard: &Guard, archive: &Path, dir: &Path, confirmed: bool, ctx: &Ctx) -> OpResult<PathBuf> {
    guard.check_into(dir).require(confirmed)?;
    let ext = suffix(archive, TAR_EXTS).or_else(|| suffix(archive, ZIP_EXTS)).ok_or(tr("unsupported format", "formato não suportado"))?;
    let name = archive.file_name().ok_or(tr("no file name", "sem nome"))?.to_string_lossy().into_owned();
    let stem = &name[..name.len() - ext.len()];
    let out = unique(dir, if stem.is_empty() { tr("extracted", "extraido") } else { stem });
    fs::create_dir(&out).map_err(|e| tf!("create {}: {e}", "criar {}: {e}", out.display()))?;
    if ZIP_EXTS.contains(&ext) {
        zip_extract(archive, &out, ctx)?;
    } else {
        ctx.say(tr("extracting with tar...", "extraindo com tar..."));
        // O GNU tar, por padrão, remove "/" inicial e recusa membros com "..".
        let child = Command::new("tar")
            .arg("-xf")
            .arg(archive)
            .arg("-C")
            .arg(&out)
            .arg("--keep-old-files")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("tar: {e}"))?;
        wait(child, ctx)?;
    }
    Ok(out)
}

/// Links simbólicos de zips são ignorados: poderiam apontar para fora de `out`.
fn zip_extract(archive: &Path, out: &Path, ctx: &Ctx) -> OpResult {
    let file = File::open(archive).map_err(|e| e.to_string())?;
    let mut zip = ZipArchive::new(file).map_err(|e| tf!("invalid zip: {e}", "zip inválido: {e}"))?;
    for i in 0..zip.len() {
        ctx.check()?;
        let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
        let name = entry.name().map_err(|e| e.to_string())?.into_owned();
        let rel = entry.enclosed_name().ok_or_else(|| tf!("dangerous path in zip: {name}", "caminho perigoso no zip: {name}"))?;
        if entry.is_symlink() {
            continue;
        }
        let dest = out.join(rel);
        let err = |e: io::Error| format!("{}: {e}", dest.display());
        ctx.say(tf!("extracting {name}", "extraindo {name}"));
        if entry.is_dir() {
            fs::create_dir_all(&dest).map_err(err)?;
            continue;
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(err)?;
        }
        let mut file = File::create_new(&dest).map_err(err)?;
        io::copy(&mut entry, &mut file).map_err(err)?;
        if let Some(mode) = entry.unix_mode() {
            // Descarta setuid/setgid/sticky vindos do arquivo.
            file.set_permissions(fs::Permissions::from_mode((mode & 0o777) | 0o600)).map_err(err)?;
        }
    }
    Ok(())
}

/// Primeiras entradas, para a pré-visualização.
pub fn list(archive: &Path, max: usize) -> OpResult<Vec<String>> {
    if suffix(archive, ZIP_EXTS).is_some() {
        let file = File::open(archive).map_err(|e| e.to_string())?;
        let zip = ZipArchive::new(file).map_err(|e| e.to_string())?;
        return Ok(zip.file_names().take(max).filter_map(Result::ok).map(|n| n.into_owned()).collect());
    }
    let mut child = Command::new("tar")
        .arg("-tf")
        .arg(archive)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let out = child.stdout.take().ok_or(tr("no output", "sem saída"))?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines().take(max).map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    // Compactados que demoram a listar são cortados.
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    let mut lines = Vec::new();
    while let Some(left) = deadline.checked_duration_since(std::time::Instant::now()) {
        match rx.recv_timeout(left) {
            Ok(line) => lines.push(line),
            Err(_) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn roundtrip_zip_and_tar() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let g = Guard::with(root.join("home"), vec![]);
        fs::create_dir_all(root.join("data/sub")).unwrap();
        fs::write(root.join("data/sub/f"), "oi").unwrap();
        let ctx = Ctx::default();
        for name in ["p.zip", "p.tar.gz"] {
            let a = compress(&g, &[root.join("data")], &root, name, false, &ctx).unwrap();
            assert!(compress(&g, &[root.join("data")], &root, name, false, &ctx).is_err());
            let out = extract(&g, &a, &root, false, &ctx).unwrap();
            assert_eq!(fs::read_to_string(out.join("data/sub/f")).unwrap(), "oi", "{name}");
            assert!(list(&a, 10).unwrap().iter().any(|l| l.contains("sub/f")));
        }
    }

    #[test]
    fn zip_traversal_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let g = Guard::with(root.join("home"), vec![]);
        let path = root.join("evil.zip");
        let mut zip = ZipWriter::new(File::create(&path).unwrap());
        zip.start_file("../escapou", SimpleFileOptions::default()).unwrap();
        zip.write_all(b"x").unwrap();
        zip.finish().unwrap();
        assert!(extract(&g, &path, &root, false, &Ctx::default()).is_err());
        assert!(!root.join("escapou").exists());
    }
}
