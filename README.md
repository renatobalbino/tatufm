```
           __.-----.__                _         _
        .-'  | | | |  '-.            | |_  __ _| |_ _   _
   __  /   | | | | | |   \           | __|/ _` | __| | | |
  (o )_|___|_|_|_|_|_|____|~~-.      | |_| (_| | |_| |_| |
   \/     '-'-'     '-'-'             \__|\__,_|\__|\__,_|
```

# tatu

**A terminal file manager for Linux that will not let you shoot yourself in the foot.**

[![CI](https://github.com/renatobalbino/tatufm/actions/workflows/ci.yml/badge.svg)](https://github.com/renatobalbino/tatufm/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

*Tatu* is Portuguese for armadillo: it digs through your folders and it wears armor.

```
╭ [2] Places ──────╮╭ [1] ~ ─────────────────────────╮╭ Content  Info  Usage ──╮
│ ~ Home           ││   Name           Size ↓        ││ projects               │
│ / Root           ││ ! .config/       1.2G ━━━━━━━━ ││ 824M · drwxr-xr-x      │
│ ♻ Trash          ││   projects/      824M ━━━━━─── ││ ────────────────────── │
│ ⚙ Package caches ││ ⊘ .ssh/           16K ──────── ││   610M ━━━━━━━━ target │
╰──────────────────╯│   notes.md       4.0K ──────── ││   214M ━━━───── assets │
╭ [3] Bookmarks ───╮│                                ││                        │
╭ [4] Disks ───────╮│                                ││                        │
╰──────────────────╯╰ 4 items · 2.0G ────────────────╯╰────────────────────────╯
 ? Help   : Commands   Tab Panels   Space Mark   y Copy   d Trash   q Quit
```

## Features

- **Navigation:** one or two file panels, sidebar with places, bookmarks and disks,
  history, filtering, sorting, mouse support
- **Folder sizes:** computed in parallel, at low priority, while you keep browsing
- **Preview:** text, hex, folders and archives, plus *Info* and *Usage* tabs.
  Large files are never opened, only described
- **File operations:** copy, move, rename (also in bulk with `$EDITOR`), create,
  symlinks and hard links, `chmod`, `chown`
- **Safety net:** system trash (XDG) with restore, and undo
- **Tools:** find by name or content, duplicates, disk usage, checksums, compare,
  compress and extract (`zip`, `tar.*`)
- **Package caches:** see what npm, yarn, pnpm, cargo, pip, uv, go, maven, pacman
  and others are keeping on your disk, and how to clean each one
- **Command palette** (`:`) with search, and commands (`!`) with output shown in the app
- **Themes:** Terminal, Catppuccin Mocha, Dracula, Gruvbox Dark, Nord, High Contrast
- **Languages:** English and Portuguese

## Guardrails

| What you touch | What happens |
|---|---|
| `/`, `/etc`, `/usr`, `/boot`, `/var`, `/proc`, `/sys`, `/dev`, `/run`, `/root`, `/nix`… | ⊘ blocked |
| Direct children of `/`, `/home`, `/mnt`, `/media` | ⊘ blocked |
| Your `HOME`, mount points, and any folder containing them | ⊘ blocked |
| `~/.ssh`, `~/.gnupg`, `~/.password-store`, `~/.local/share/keyrings` | ⊘ blocked |
| Dotfiles, `~/.config`, `~/.local`, git repositories, files of other users, `/opt`, `/srv` | `!` you must type `CONFIRM` |
| Permanent delete and emptying the trash | you must type `DELETE` |

Exceptions: the contents of `/var/tmp` and of removable drives under `/run/media`.

Also: nothing is ever overwritten (conflicts become `name (1)`), deleting a symlink
never touches its target, archives are always extracted into a new folder, and file
actions are disabled while the sidebar has focus.

### What the guardrails do **not** cover

- Commands (`!`), the shell (`t`), your editor and programs opened with `o` run
  outside of them.
- They protect against accidents. They are not a security sandbox: another process
  swapping folders for links in the middle of an operation is not detected.
- Do not run it with `sudo` unless you have to.

This is a young project that deletes files. Keep backups.

## Install

### From source (any distro)

You need Rust 1.89 or newer and a C compiler.

```sh
cargo install --locked --git https://github.com/renatobalbino/tatufm
```

### Prebuilt packages

Static `x86_64` and `aarch64` binaries, `.deb` and `.rpm` packages are attached to
each [release](https://github.com/renatobalbino/tatufm/releases).

```sh
sudo apt install ./tatufm_*.deb      # Debian, Ubuntu, Mint
sudo dnf install ./tatufm-*.rpm      # Fedora
```

### Arch Linux and CachyOS

Tatu is not on the AUR yet. After the first release, the
[`PKGBUILD`](packaging/arch/PKGBUILD) builds a native package:

```sh
git clone https://github.com/renatobalbino/tatufm
cd tatufm/packaging/arch && makepkg -si
```

### Optional tools

`tar` is needed for `tar.*` archives. `diff`, `file`, `less`, `xdg-open` and `git`
enable comparing, content type, viewing, opening and git markers.

## Usage

```sh
tatu              # opens your HOME
tatu .            # opens the current folder
./run.sh          # build and run from a clone
```

Press `?` for every key. The essentials:

| Key | Action | Key | Action |
|---|---|---|---|
| `1`–`4`, `Tab` | switch panel | `y` / `x` / `p` | copy / cut / paste |
| `↑↓` or `jk` | move | `r` / `R` | rename / bulk rename |
| `←→` or `hl` | parent / enter | `n` / `N` | new file / folder |
| `Space` | mark | `d` / `D` | trash / delete |
| `/` | filter | `T` / `u` | trash view / undo |
| `f` / `F` | find name / text | `{` `}` | preview tabs |
| `s` / `S` | sort | `W` | package caches |
| `.` | hidden files | `,` | settings |
| `:` | command palette | `q` | quit |

With the mouse on, hold `Shift` to select text in your terminal.

## Settings

Press `,` to pick the theme, language, preview size limit and hidden files. Changes
apply immediately and are saved to `~/.config/tatu/config`. The named themes need a
terminal with true color; `Terminal` follows your terminal's own palette.

## Contributing

Issues and pull requests are welcome. Safety rules live in
[`src/guard.rs`](src/guard.rs); any change there should come with a test.

```sh
cargo test
cargo clippy --all-targets
```

## License

[MIT](LICENSE)
