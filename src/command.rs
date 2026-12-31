//! Comando digitado em `!`, com a saída capturada para mostrar dentro do app.
//! Não passa pelos guardrails.

use crate::i18n::{tr, tf};
use std::io::{BufRead, BufReader};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

use crate::ops::{Ctx, OpResult};
use crate::tools::Row;

const MAX_LINES: usize = 5000;

/// Remove cores e outras sequências ANSI.
fn strip_ansi(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            if c != '\r' {
                out.push(c);
            }
        } else if chars.next_if_eq(&'[').is_some() {
            chars.by_ref().find(|c| ('@'..='~').contains(c));
        } else {
            chars.next();
        }
    }
    out
}

pub fn run(dir: &Path, text: &str, ctx: &Ctx) -> OpResult<Vec<Row>> {
    let mut child = Command::new("/bin/sh")
        .arg("-c")
        .arg(format!("exec 2>&1\n{text}"))
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        // Grupo próprio: cancelar encerra também os filhos do comando.
        .process_group(0)
        .spawn()
        .map_err(|e| format!("sh: {e}"))?;
    let stdout = child.stdout.take().ok_or(tr("no output", "sem saída"))?;
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).split(b'\n').map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let mut rows = Vec::new();
    let mut omitted = 0;
    let status = loop {
        if let Err(e) = ctx.check() {
            // SAFETY: o grupo é o do processo que acabamos de criar.
            unsafe { libc::killpg(child.id() as i32, libc::SIGKILL) };
            let _ = child.wait();
            return Err(e);
        }
        let exited = child.try_wait().map_err(|e| e.to_string())?;
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(line) => {
                let line = strip_ansi(&String::from_utf8_lossy(&line));
                ctx.say(line.clone());
                if rows.len() < MAX_LINES {
                    rows.push(Row::new(line, None));
                } else {
                    omitted += 1;
                }
                continue;
            }
            // Um filho em segundo plano pode segurar o pipe aberto: se o
            // comando já saiu e não há mais saída, termina.
            Err(RecvTimeoutError::Timeout) if exited.is_none() => continue,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {}
        }
        match exited {
            Some(status) => break status,
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    if omitted > 0 {
        rows.push(Row::new(tf!("… {omitted} more lines omitted", "… mais {omitted} linhas omitidas"), None));
    }
    if rows.is_empty() {
        rows.push(Row::new(tr("(no output)", "(sem saída)"), None));
    }
    let result = if status.success() { tr("✓ done", "✓ concluído").to_string() } else { format!("✗ {status}") };
    rows.push(Row::new(result, None));
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captures_output_and_status() {
        let rows = run(Path::new("/"), "printf '\\033[31moi\\033[0m\\n'; echo err >&2; exit 3", &Ctx::default()).unwrap();
        let text: Vec<_> = rows.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(&text[..2], ["oi", "err"]);
        assert!(text[2].starts_with('✗'));
    }

    #[test]
    fn background_child_does_not_hang() {
        let start = std::time::Instant::now();
        run(Path::new("/"), "sleep 3 & echo ok", &Ctx::default()).unwrap();
        assert!(start.elapsed() < Duration::from_secs(2));
    }
}
