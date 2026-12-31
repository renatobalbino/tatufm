//! Operações que alteram o sistema de arquivos. Cada função consulta o `Guard`
//! antes de tocar em qualquer coisa, e nenhuma sobrescreve arquivos existentes.

use crate::i18n::{tr, tf};
use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::guard::{Guard, resolve};

pub type OpResult<T = ()> = Result<T, String>;

/// Canal entre um trabalho em segundo plano e a interface.
#[derive(Clone, Default)]
pub struct Ctx {
    pub cancel: Arc<AtomicBool>,
    pub progress: Arc<Mutex<String>>,
}

impl Ctx {
    pub fn check(&self) -> OpResult {
        if self.cancel.load(Ordering::Relaxed) { Err(tr("cancelled", "cancelado").into()) } else { Ok(()) }
    }
    pub fn say(&self, msg: impl Into<String>) {
        if let Ok(mut p) = self.progress.lock() {
            *p = msg.into();
        }
    }
}

/// Como desfazer a última operação.
#[derive(Debug, Clone)]
pub enum Undo {
    /// Pares (onde está agora, onde estava).
    MoveBack(Vec<(PathBuf, PathBuf)>),
    /// Cópias criadas, que vão para a lixeira.
    TrashCopies(Vec<PathBuf>),
    /// Arquivo/pasta/link recém-criado (só remove se continuar vazio).
    RemoveNew(PathBuf),
    /// Caminhos enviados à lixeira.
    Restore(Vec<PathBuf>),
    Chmod(Vec<(PathBuf, u32)>),
}

fn ctx_err(what: &str, path: &Path) -> impl FnOnce(io::Error) -> String {
    let msg = format!("{what} {}", path.display());
    move |e| format!("{msg}: {e}")
}

pub fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// Primeiro nome livre: `foto.jpg`, `foto (1).jpg`, ...
pub fn unique(dir: &Path, name: &str) -> PathBuf {
    let mut candidate = dir.join(name);
    let (stem, ext) = match name.find(".tar.").or_else(|| name.rfind('.')) {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    };
    let mut n = 1;
    while exists(&candidate) {
        candidate = dir.join(format!("{stem} ({n}){ext}"));
        n += 1;
    }
    candidate
}

fn file_name(path: &Path) -> OpResult<String> {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| tf!("no file name: {}", "sem nome: {}", path.display()))
}

/// Destino para `src` dentro de `dir`, mantendo os bytes originais do nome.
fn target_in(dir: &Path, src: &Path) -> OpResult<PathBuf> {
    let name = src.file_name().ok_or_else(|| tf!("no file name: {}", "sem nome: {}", src.display()))?;
    let direct = dir.join(name);
    Ok(if exists(&direct) { unique(dir, &name.to_string_lossy()) } else { direct })
}

/// Renomeia sem nunca substituir um destino existente.
fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    let c = |p: &Path| CString::new(p.as_os_str().as_bytes()).map_err(|_| io::ErrorKind::InvalidInput);
    let (a, b) = (c(from)?, c(to)?);
    // Chamada direta: nem toda libc (musl) expõe `renameat2`.
    const NOREPLACE: libc::c_uint = 1;
    // SAFETY: os dois ponteiros vêm de `CString`s vivas durante a chamada.
    let ret = unsafe {
        libc::syscall(libc::SYS_renameat2, libc::AT_FDCWD, a.as_ptr(), libc::AT_FDCWD, b.as_ptr(), NOREPLACE)
    };
    if ret == 0 {
        return Ok(());
    }
    let err = io::Error::last_os_error();
    match err.raw_os_error() {
        // Sistemas de arquivos sem suporte à flag.
        Some(libc::EINVAL | libc::ENOSYS) if !exists(to) => fs::rename(from, to),
        _ => Err(err),
    }
}

fn not_inside_itself(src: &Path, dst_dir: &Path) -> OpResult {
    let src = resolve(src)?;
    let dst = dst_dir.canonicalize().map_err(ctx_err(tr("destination", "destino"), dst_dir))?;
    if fs::symlink_metadata(&src).is_ok_and(|m| m.is_dir()) && dst.starts_with(&src) {
        return Err(tf!("cannot put {} inside itself", "não dá para colocar {} dentro dele mesmo", src.display()));
    }
    Ok(())
}

/// Copia `src` para `dst` (que não pode existir).
fn copy_tree(src: &Path, dst: &Path, ctx: &Ctx) -> OpResult {
    ctx.check()?;
    let meta = fs::symlink_metadata(src).map_err(ctx_err(tr("read", "ler"), src))?;
    let kind = meta.file_type();
    if kind.is_symlink() {
        let target = fs::read_link(src).map_err(ctx_err(tr("read link", "ler link"), src))?;
        std::os::unix::fs::symlink(target, dst).map_err(ctx_err(tr("create link", "criar link"), dst))?;
    } else if kind.is_dir() {
        fs::create_dir(dst).map_err(ctx_err(tr("create folder", "criar pasta"), dst))?;
        for entry in fs::read_dir(src).map_err(ctx_err(tr("list", "listar"), src))? {
            let entry = entry.map_err(ctx_err(tr("list", "listar"), src))?;
            copy_tree(&entry.path(), &dst.join(entry.file_name()), ctx)?;
        }
        // Só no fim, para pastas somente-leitura ainda receberem o conteúdo.
        fs::set_permissions(dst, meta.permissions()).map_err(ctx_err(tr("permissions", "permissões"), dst))?;
    } else if kind.is_file() {
        copy_file(src, dst, &meta, ctx)?;
    } else {
        return Err(tf!("special file (socket/fifo/device): {}", "arquivo especial (socket/fifo/dispositivo): {}", src.display()));
    }
    Ok(())
}

fn copy_file(src: &Path, dst: &Path, meta: &fs::Metadata, ctx: &Ctx) -> OpResult {
    let mut input = File::open(src).map_err(ctx_err(tr("open", "abrir"), src))?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(dst)
        .map_err(ctx_err(tr("create", "criar"), dst))?;
    let mut buf = vec![0; 1 << 20];
    let mut done = 0u64;
    let mut run = || -> OpResult {
        loop {
            ctx.check()?;
            let n = input.read(&mut buf).map_err(ctx_err(tr("read", "ler"), src))?;
            if n == 0 {
                break;
            }
            output.write_all(&buf[..n]).map_err(ctx_err(tr("write", "gravar"), dst))?;
            done += n as u64;
            ctx.say(tf!("copying {} ({}%)", "copiando {} ({}%)",
                file_name(src)?,
                (done * 100).checked_div(meta.len()).unwrap_or(100).min(100)
            ));
        }
        output.set_permissions(meta.permissions()).map_err(ctx_err(tr("permissions", "permissões"), dst))?;
        if let Ok(modified) = meta.modified() {
            let _ = output.set_modified(modified);
        }
        output.sync_all().map_err(ctx_err(tr("sync", "sincronizar"), dst))
    };
    let result = run();
    if result.is_err() {
        // Remove o arquivo parcial que nós mesmos criamos.
        let _ = fs::remove_file(dst);
    }
    result
}

/// Remove sem seguir links simbólicos.
fn remove_tree(path: &Path) -> io::Result<()> {
    if fs::symlink_metadata(path)?.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) }
}

pub fn copy(guard: &Guard, src: &Path, dst_dir: &Path, confirmed: bool, ctx: &Ctx) -> OpResult<PathBuf> {
    guard.check_into(dst_dir).require(confirmed)?;
    not_inside_itself(src, dst_dir)?;
    let dst = target_in(dst_dir, src)?;
    copy_tree(src, &dst, ctx).map_err(|e| {
        if exists(&dst) { tf!("{e} (partial copy at {})", "{e} (cópia parcial em {})", dst.display()) } else { e }
    })?;
    Ok(dst)
}

pub fn move_into(guard: &Guard, src: &Path, dst_dir: &Path, confirmed: bool, ctx: &Ctx) -> OpResult<PathBuf> {
    guard.check_remove(src).require(confirmed)?;
    guard.check_into(dst_dir).require(confirmed)?;
    not_inside_itself(src, dst_dir)?;
    if resolve(src)?.parent() == dst_dir.canonicalize().ok().as_deref() {
        return Err(tr("source and destination are the same folder", "origem e destino são a mesma pasta").into());
    }
    let dst = target_in(dst_dir, src)?;
    move_to(src, &dst, ctx)?;
    Ok(dst)
}

fn move_to(src: &Path, dst: &Path, ctx: &Ctx) -> OpResult {
    match rename_noreplace(src, dst) {
        Ok(()) => Ok(()),
        Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {
            // Outro disco: só apaga a origem se a cópia terminou sem erros.
            copy_tree(src, dst, ctx).map_err(|e| tf!("{e} (source kept)", "{e} (origem preservada)"))?;
            remove_tree(src).map_err(ctx_err(tr("remove source", "remover origem"), src))
        }
        Err(e) => Err(tf!("move {}: {e}", "mover {}: {e}", src.display())),
    }
}

/// Um nome simples, sem separadores.
pub fn valid_name(name: &str) -> OpResult {
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\0') {
        return Err(tf!("invalid name: {name:?}", "nome inválido: {name:?}"));
    }
    Ok(())
}

pub fn rename(guard: &Guard, src: &Path, new_name: &str, confirmed: bool) -> OpResult<PathBuf> {
    valid_name(new_name)?;
    guard.check_remove(src).require(confirmed)?;
    let dst = src.with_file_name(new_name);
    rename_noreplace(src, &dst).map_err(ctx_err(tr("rename to", "renomear para"), &dst))?;
    Ok(dst)
}

/// Renomeia várias entradas de uma vez, inclusive trocas (a↔b). Se algo falhar,
/// volta tudo ao estado anterior.
pub fn bulk_rename(guard: &Guard, plan: &[(PathBuf, String)], confirmed: bool) -> OpResult<Vec<(PathBuf, PathBuf)>> {
    let mut targets = std::collections::HashSet::new();
    for (src, name) in plan {
        valid_name(name)?;
        guard.check_remove(src).require(confirmed)?;
        let dst = src.with_file_name(name);
        if !targets.insert(dst.clone()) {
            return Err(tf!("duplicate name: {name}", "nome repetido: {name}"));
        }
        if exists(&dst) && !plan.iter().any(|(s, _)| *s == dst) {
            return Err(tf!("already exists: {}", "já existe: {}", dst.display()));
        }
    }
    let mut done: Vec<(PathBuf, PathBuf)> = Vec::new();
    let step = |from: PathBuf, to: PathBuf, done: &mut Vec<(PathBuf, PathBuf)>| -> OpResult {
        rename_noreplace(&from, &to).map_err(ctx_err(tr("rename", "renomear"), &from))?;
        done.push((from, to));
        Ok(())
    };
    let temp = |i: usize, src: &Path| src.with_file_name(format!(".tatu-rename-{}-{i}", std::process::id()));
    let result = (|| {
        for (i, (src, _)) in plan.iter().enumerate() {
            step(src.clone(), temp(i, src), &mut done)?;
        }
        for (i, (src, name)) in plan.iter().enumerate() {
            step(temp(i, src), src.with_file_name(name), &mut done)?;
        }
        Ok::<(), String>(())
    })();
    if let Err(e) = result {
        for (from, to) in done.iter().rev() {
            let _ = rename_noreplace(to, from);
        }
        return Err(e);
    }
    Ok(plan.iter().map(|(src, name)| (src.with_file_name(name), src.clone())).collect())
}

pub fn trash(guard: &Guard, path: &Path, confirmed: bool) -> OpResult<PathBuf> {
    guard.check_remove(path).require(confirmed)?;
    let resolved = resolve(path)?;
    trash::delete(&resolved).map_err(|e| tf!("trash {}: {e}", "lixeira {}: {e}", path.display()))?;
    Ok(resolved)
}

pub fn delete_permanent(guard: &Guard, path: &Path, confirmed: bool) -> OpResult {
    guard.check_remove(path).require(confirmed)?;
    remove_tree(&resolve(path)?).map_err(ctx_err(tr("delete", "excluir"), path))
}

fn new_entry(guard: &Guard, dir: &Path, name: &str, confirmed: bool) -> OpResult<PathBuf> {
    valid_name(name)?;
    guard.check_into(dir).require(confirmed)?;
    Ok(dir.join(name))
}

pub fn mkdir(guard: &Guard, dir: &Path, name: &str, confirmed: bool) -> OpResult<PathBuf> {
    let p = new_entry(guard, dir, name, confirmed)?;
    fs::create_dir(&p).map_err(ctx_err(tr("create folder", "criar pasta"), &p))?;
    Ok(p)
}

pub fn create_file(guard: &Guard, dir: &Path, name: &str, confirmed: bool) -> OpResult<PathBuf> {
    let p = new_entry(guard, dir, name, confirmed)?;
    File::create_new(&p).map_err(ctx_err(tr("create", "criar"), &p))?;
    Ok(p)
}

pub fn symlink(guard: &Guard, target: &Path, dir: &Path, name: &str, confirmed: bool) -> OpResult<PathBuf> {
    let p = new_entry(guard, dir, name, confirmed)?;
    std::os::unix::fs::symlink(target, &p).map_err(ctx_err(tr("create link", "criar link"), &p))?;
    Ok(p)
}

pub fn hardlink(guard: &Guard, target: &Path, dir: &Path, name: &str, confirmed: bool) -> OpResult<PathBuf> {
    // Um hardlink dá outro nome ao mesmo inode: protege o alvo como alteração.
    guard.check_modify(target).require(confirmed)?;
    let p = new_entry(guard, dir, name, confirmed)?;
    fs::hard_link(target, &p).map_err(ctx_err(tr("create hardlink", "criar hardlink"), &p))?;
    Ok(p)
}

/// Visita `path` e, se `recursive`, o conteúdo. Links internos são ignorados.
fn visit(path: &Path, recursive: bool, f: &mut dyn FnMut(&Path, &fs::Metadata) -> OpResult) -> OpResult {
    let meta = fs::symlink_metadata(path).map_err(ctx_err(tr("read", "ler"), path))?;
    if meta.is_symlink() {
        return Ok(());
    }
    // Filhos primeiro: tirar o +x da pasta não impede alterar o conteúdo.
    if recursive && meta.is_dir() {
        for entry in fs::read_dir(path).map_err(ctx_err(tr("list", "listar"), path))? {
            visit(&entry.map_err(ctx_err(tr("list", "listar"), path))?.path(), true, f)?;
        }
    }
    f(path, &meta)
}

pub fn chmod(guard: &Guard, path: &Path, mode: u32, recursive: bool, confirmed: bool) -> OpResult<Vec<(PathBuf, u32)>> {
    guard.check_modify(path).require(confirmed)?;
    let real = path.canonicalize().map_err(ctx_err(tr("read", "ler"), path))?;
    let mut old = Vec::new();
    visit(&real, recursive, &mut |p, meta| {
        old.push((p.to_path_buf(), meta.mode() & 0o7777));
        fs::set_permissions(p, fs::Permissions::from_mode(mode)).map_err(ctx_err("chmod", p))
    })?;
    Ok(old)
}

pub fn chown(guard: &Guard, path: &Path, uid: Option<u32>, gid: Option<u32>, recursive: bool, confirmed: bool) -> OpResult {
    guard.check_modify(path).require(confirmed)?;
    let real = path.canonicalize().map_err(ctx_err(tr("read", "ler"), path))?;
    visit(&real, recursive, &mut |p, _| std::os::unix::fs::lchown(p, uid, gid).map_err(ctx_err("chown", p)))
}

/// Restaura o item mais recente da lixeira que veio de `original`.
fn restore_latest(guard: &Guard, original: &Path) -> OpResult {
    let items = trash::os_limited::list().map_err(|e| e.to_string())?;
    let item = items
        .into_iter()
        .filter(|i| i.original_path() == original)
        .max_by_key(|i| i.time_deleted)
        .ok_or_else(|| tf!("no longer in the trash: {}", "não está mais na lixeira: {}", original.display()))?;
    restore(guard, item, true)
}

pub fn restore(guard: &Guard, item: trash::TrashItem, confirmed: bool) -> OpResult {
    let parent = item.original_parent.clone();
    // A pasta original pode não existir mais: valida o ancestral que existe.
    let existing = parent.ancestors().find(|a| a.exists()).unwrap_or(Path::new("/"));
    guard.check_into(existing).require(confirmed)?;
    trash::os_limited::restore_all([item]).map_err(|e| tf!("restore: {e}", "restaurar: {e}"))
}

pub fn undo(guard: &Guard, action: Undo, ctx: &Ctx) -> OpResult<String> {
    match action {
        Undo::MoveBack(pairs) => {
            let n = pairs.len();
            if n > 1 && pairs.iter().all(|(now, before)| now.parent() == before.parent()) {
                let plan = pairs
                    .iter()
                    .map(|(now, before)| Ok((now.clone(), file_name(before)?)))
                    .collect::<OpResult<Vec<_>>>()?;
                bulk_rename(guard, &plan, true)?;
            } else {
                for (now, before) in pairs {
                    guard.check_remove(&now).require(true)?;
                    let parent = before.parent().ok_or(tr("invalid destination", "destino inválido"))?;
                    guard.check_into(parent).require(true)?;
                    move_to(&now, &before, ctx)?;
                }
            }
            Ok(tf!("undone: {n} item(s) moved back", "desfeito: {n} item(ns) voltaram ao lugar"))
        }
        Undo::TrashCopies(paths) => {
            for p in &paths {
                trash(guard, p, true)?;
            }
            Ok(tf!("undone: {} copy(ies) sent to the trash", "desfeito: {} cópia(s) enviadas à lixeira", paths.len()))
        }
        Undo::RemoveNew(p) => {
            guard.check_remove(&p).require(true)?;
            let meta = fs::symlink_metadata(&p).map_err(ctx_err(tr("read", "ler"), &p))?;
            if meta.is_dir() {
                fs::remove_dir(&p).map_err(ctx_err(tr("remove folder (must be empty)", "remover pasta (precisa estar vazia)"), &p))?;
            } else if meta.is_symlink() || meta.len() == 0 || meta.nlink() > 1 {
                fs::remove_file(&p).map_err(ctx_err(tr("remove", "remover"), &p))?;
            } else {
                return Err(tf!("{} now has content; not deleting it", "{} já tem conteúdo; não vou apagar", p.display()));
            }
            Ok(tr("undone: the new item was removed", "desfeito: item criado foi removido").into())
        }
        Undo::Restore(paths) => {
            for p in &paths {
                restore_latest(guard, p)?;
            }
            Ok(tf!("undone: {} item(s) restored", "desfeito: {} item(ns) restaurados", paths.len()))
        }
        Undo::Chmod(list) => {
            // Pais primeiro, para recuperar o acesso aos filhos.
            for (p, mode) in list.iter().rev() {
                guard.check_modify(p).require(true)?;
                fs::set_permissions(p, fs::Permissions::from_mode(*mode)).map_err(ctx_err("chmod", p))?;
            }
            Ok(tr("undone: permissions restored", "desfeito: permissões restauradas").into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, Guard, PathBuf, Ctx) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let home = root.join("home");
        fs::create_dir_all(home.join("src/sub")).unwrap();
        fs::create_dir_all(home.join("dst")).unwrap();
        fs::write(home.join("src/a.txt"), "novo").unwrap();
        fs::write(home.join("src/sub/b.txt"), "b").unwrap();
        (tmp, Guard::with(home.clone(), vec![]), home, Ctx::default())
    }

    #[test]
    fn copy_and_move_never_overwrite() {
        let (_t, g, home, ctx) = setup();
        fs::write(home.join("dst/a.txt"), "antigo").unwrap();
        let out = copy(&g, &home.join("src/a.txt"), &home.join("dst"), false, &ctx).unwrap();
        assert_eq!(out, home.join("dst/a (1).txt"));
        let out = move_into(&g, &home.join("src/a.txt"), &home.join("dst"), false, &ctx).unwrap();
        assert_eq!(out, home.join("dst/a (2).txt"));
        assert_eq!(fs::read_to_string(home.join("dst/a.txt")).unwrap(), "antigo");
        assert!(rename(&g, &out, "a.txt", false).is_err());
    }

    #[test]
    fn copy_into_itself_is_refused() {
        let (_t, g, home, ctx) = setup();
        assert!(copy(&g, &home.join("src"), &home.join("src/sub"), false, &ctx).is_err());
        assert!(move_into(&g, &home.join("src"), &home.join("src/sub"), false, &ctx).is_err());
    }

    #[test]
    fn delete_removes_the_link_not_the_target() {
        let (_t, g, home, _) = setup();
        let link = home.join("dst/link");
        std::os::unix::fs::symlink(home.join("src"), &link).unwrap();
        delete_permanent(&g, &link, false).unwrap();
        assert!(!exists(&link) && home.join("src/a.txt").exists());
    }

    #[test]
    fn guarded_operations_fail_even_when_confirmed() {
        let (_t, g, home, ctx) = setup();
        assert!(delete_permanent(&g, &home, true).is_err());
        assert!(trash(&g, Path::new("/etc/hostname"), true).is_err());
        assert!(copy(&g, &home.join("src/a.txt"), Path::new("/etc"), true, &ctx).is_err());
        assert!(chmod(&g, Path::new("/etc/passwd"), 0o777, false, true).is_err());
        assert!(home.join("src/a.txt").exists());
    }

    #[test]
    fn confirmation_is_enforced_here() {
        let (_t, g, home, _) = setup();
        fs::write(home.join(".rc"), "x").unwrap();
        assert!(delete_permanent(&g, &home.join(".rc"), false).is_err());
        delete_permanent(&g, &home.join(".rc"), true).unwrap();
    }

    #[test]
    fn bulk_rename_swaps_and_undoes() {
        let (_t, g, home, ctx) = setup();
        fs::write(home.join("src/c.txt"), "c").unwrap();
        let plan = [(home.join("src/a.txt"), "c.txt".into()), (home.join("src/c.txt"), "a.txt".into())];
        let pairs = bulk_rename(&g, &plan, false).unwrap();
        assert_eq!(fs::read_to_string(home.join("src/a.txt")).unwrap(), "c");
        undo(&g, Undo::MoveBack(pairs), &ctx).unwrap();
        assert_eq!(fs::read_to_string(home.join("src/a.txt")).unwrap(), "novo");
    }

    #[test]
    fn undo_new_file_keeps_content() {
        let (_t, g, home, ctx) = setup();
        let p = create_file(&g, &home, "n", false).unwrap();
        fs::write(&p, "importante").unwrap();
        assert!(undo(&g, Undo::RemoveNew(p.clone()), &ctx).is_err());
        assert!(p.exists());
    }
}
