//! Tamanho das pastas, calculado em segundo plano.
//!
//! A unidade de trabalho é a leitura de UM diretório, alternando entre as pastas
//! pendentes: uma árvore enorme não trava a fila das pequenas. O que está na
//! tela tem prioridade, e o restante continua sendo calculado. Somente leitura.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

const WORKERS: usize = 4;
/// Sistemas virtuais: os "tamanhos" deles não significam espaço em disco.
const VIRTUAL: &[&str] = &["/proc", "/sys", "/dev", "/run"];

/// Prioridade baixa de CPU e disco, só para a thread atual.
fn lower_priority() {
    const BEST_EFFORT_LOWEST: libc::c_long = (2 << 13) | 7;
    const WHO_PROCESS: libc::c_long = 1;
    // SAFETY: chamadas sem ponteiros; no Linux, o id 0 é a própria thread.
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, 10);
        libc::syscall(libc::SYS_ioprio_set, WHO_PROCESS, 0 as libc::c_long, BEST_EFFORT_LOWEST);
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Size {
    pub bytes: u64,
    /// `false` enquanto o valor ainda está crescendo ou sendo recalculado.
    pub done: bool,
    /// Alguma subpasta não pôde ser lida.
    pub partial: bool,
}

struct Job {
    root: PathBuf,
    dev: u64,
    pending: Vec<PathBuf>,
    active: usize,
    bytes: u64,
    partial: bool,
    seen: HashSet<u64>,
}

struct Known {
    size: Size,
    generation: u64,
    job: u64,
}

#[derive(Default)]
struct State {
    jobs: HashMap<u64, Job>,
    /// Trabalhos com diretórios esperando leitura, em rodízio.
    queue: VecDeque<u64>,
    known: HashMap<PathBuf, Known>,
    focus: Vec<PathBuf>,
    generation: u64,
    next_id: u64,
}

#[derive(Clone, Default)]
pub struct Sizes {
    shared: Arc<(Mutex<State>, Condvar)>,
}

impl Sizes {
    pub fn start() -> Self {
        let sizes = Sizes::default();
        for i in 0..WORKERS {
            let worker = sizes.clone();
            // O primeiro ignora a prioridade, para o resto nunca parar.
            std::thread::spawn(move || {
                lower_priority();
                worker.work(i > 0)
            });
        }
        sizes
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.shared.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Pastas abertas na tela: os filhos delas são calculados primeiro.
    pub fn focus(&self, dirs: Vec<PathBuf>) {
        self.lock().focus = dirs;
    }

    /// Marca tudo como desatualizado; o valor antigo fica até sair o novo.
    pub fn invalidate(&self) {
        self.lock().generation += 1;
    }

    /// Devolve o que já se sabe e enfileira o que falta.
    pub fn request<'a>(&self, paths: impl Iterator<Item = &'a Path>) -> Vec<Option<Size>> {
        let mut state = self.lock();
        let mut added = false;
        let out = paths
            .map(|path| {
                let generation = state.generation;
                if let Some(k) = state.known.get(path).filter(|k| k.generation == generation) {
                    return Some(k.size);
                }
                if VIRTUAL.iter().any(|v| path == Path::new(v)) {
                    return None;
                }
                let meta = fs::symlink_metadata(path).ok().filter(|m| m.is_dir())?;
                let old = state.known.get(path).map(|k| (k.job, k.size));
                if let Some((job, _)) = old {
                    state.jobs.remove(&job);
                }
                let size = Size { done: false, ..old.map_or(Size { bytes: 0, done: false, partial: false }, |o| o.1) };
                state.next_id += 1;
                let id = state.next_id;
                state.jobs.insert(
                    id,
                    Job {
                        root: path.into(),
                        dev: meta.dev(),
                        pending: vec![path.into()],
                        active: 0,
                        bytes: meta.blocks() * 512,
                        partial: false,
                        seen: HashSet::new(),
                    },
                );
                state.queue.push_back(id);
                state.known.insert(path.into(), Known { size, generation, job: id });
                added = true;
                Some(size)
            })
            .collect();
        drop(state);
        if added {
            self.shared.1.notify_all();
        }
        out
    }

    fn work(&self, prioritize: bool) {
        loop {
            let (id, dir, dev) = {
                let mut state = self.lock();
                loop {
                    let s = &mut *state;
                    let preferred = prioritize
                        .then(|| {
                            s.queue.iter().position(|id| {
                                s.jobs.get(id).and_then(|j| j.root.parent()).is_some_and(|p| s.focus.iter().any(|f| f == p))
                            })
                        })
                        .flatten();
                    let Some(id) = s.queue.remove(preferred.unwrap_or(0)) else {
                        state = self.shared.1.wait(state).unwrap_or_else(|e| e.into_inner());
                        continue;
                    };
                    // Trabalhos substituídos deixam ids órfãos na fila.
                    let Some(job) = s.jobs.get_mut(&id) else { continue };
                    let Some(dir) = job.pending.pop() else { continue };
                    job.active += 1;
                    if !job.pending.is_empty() {
                        s.queue.push_back(id);
                    }
                    break (id, dir, job.dev);
                }
            };

            let (mut bytes, mut subdirs, mut links, mut partial) = (0, Vec::new(), Vec::new(), false);
            match fs::read_dir(&dir) {
                Ok(entries) => {
                    for entry in entries.flatten() {
                        // `metadata` do DirEntry não segue links.
                        let Ok(m) = entry.metadata() else { continue };
                        if m.dev() != dev {
                            continue;
                        }
                        if m.is_dir() {
                            subdirs.push(entry.path());
                        } else if m.nlink() > 1 {
                            links.push((m.ino(), m.blocks() * 512));
                            continue;
                        }
                        bytes += m.blocks() * 512;
                    }
                }
                Err(_) => partial = true,
            }

            let mut state = self.lock();
            let s = &mut *state;
            let Some(job) = s.jobs.get_mut(&id) else { continue };
            job.active -= 1;
            job.partial |= partial;
            job.bytes += bytes;
            for (ino, size) in links {
                if job.seen.insert(ino) {
                    job.bytes += size;
                }
            }
            let was_empty = job.pending.is_empty();
            job.pending.append(&mut subdirs);
            let requeue = was_empty && !job.pending.is_empty();
            let done = job.pending.is_empty() && job.active == 0;
            let (total, partial) = (job.bytes, job.partial);
            if let Some(known) = s.known.get_mut(&job.root) {
                // Ao recalcular, mantém o valor anterior até terminar.
                if done || total > known.size.bytes {
                    known.size = Size { bytes: total, done, partial };
                }
            }
            if done {
                s.jobs.remove(&id);
            }
            if requeue {
                s.queue.push_back(id);
                self.shared.1.notify_all();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait(sizes: &Sizes, path: &Path) -> Size {
        let start = Instant::now();
        loop {
            let s = sizes.request([path].into_iter())[0].unwrap();
            if s.done {
                return s;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "não terminou");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn sums_tree_counts_hardlinks_once_and_recomputes() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("r");
        fs::create_dir_all(root.join("a/b/c")).unwrap();
        fs::write(root.join("a/b/c/f"), vec![1; 100_000]).unwrap();
        fs::hard_link(root.join("a/b/c/f"), root.join("a/again")).unwrap();
        std::os::unix::fs::symlink("/usr", root.join("a/link")).unwrap();
        let sizes = Sizes::start();
        let first = wait(&sizes, &root);
        assert!((100_000..200_000).contains(&first.bytes), "{}", first.bytes);

        fs::write(root.join("a/g"), vec![1; 100_000]).unwrap();
        assert_eq!(wait(&sizes, &root), first, "sem invalidar, vem do cache");
        sizes.invalidate();
        assert!(wait(&sizes, &root).bytes >= first.bytes + 100_000);
    }
}
