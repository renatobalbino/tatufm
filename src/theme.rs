//! Color themes.

use std::sync::atomic::{AtomicUsize, Ordering};

use ratatui::style::{Color, Style};

pub struct Theme {
    pub name: &'static str,
    pub bg: Color,
    pub fg: Color,
    pub accent: Color,
    pub dim: Color,
    pub dir: Color,
    pub link: Color,
    pub exec: Color,
    pub marked: Color,
    pub danger: Color,
    pub warn: Color,
}

const fn rgb(hex: u32) -> Color {
    Color::Rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

macro_rules! theme {
    ($name:expr, $($field:ident: $hex:expr),+) => {
        Theme { name: $name, $($field: rgb($hex)),+ }
    };
}

pub const THEMES: &[Theme] = &[
    // Follows the colors of the terminal itself.
    Theme {
        name: "Terminal",
        bg: Color::Reset,
        fg: Color::Reset,
        accent: Color::Cyan,
        dim: Color::DarkGray,
        dir: Color::Blue,
        link: Color::Magenta,
        exec: Color::Green,
        marked: Color::Yellow,
        danger: Color::Red,
        warn: Color::Yellow,
    },
    theme!("Catppuccin Mocha", bg: 0x1e1e2e, fg: 0xcdd6f4, accent: 0xcba6f7, dim: 0x6c7086, dir: 0x89b4fa,
        link: 0xf5c2e7, exec: 0xa6e3a1, marked: 0xf9e2af, danger: 0xf38ba8, warn: 0xfab387),
    theme!("Dracula", bg: 0x282a36, fg: 0xf8f8f2, accent: 0xbd93f9, dim: 0x6272a4, dir: 0x8be9fd,
        link: 0xff79c6, exec: 0x50fa7b, marked: 0xf1fa8c, danger: 0xff5555, warn: 0xffb86c),
    theme!("Gruvbox Dark", bg: 0x282828, fg: 0xebdbb2, accent: 0xfe8019, dim: 0x928374, dir: 0x83a598,
        link: 0xd3869b, exec: 0xb8bb26, marked: 0xfabd2f, danger: 0xfb4934, warn: 0xfe8019),
    theme!("Nord", bg: 0x2e3440, fg: 0xd8dee9, accent: 0x88c0d0, dim: 0x616e88, dir: 0x81a1c1,
        link: 0xb48ead, exec: 0xa3be8c, marked: 0xebcb8b, danger: 0xbf616a, warn: 0xd08770),
    theme!("High Contrast", bg: 0x000000, fg: 0xffffff, accent: 0xffff00, dim: 0xb0b0b0, dir: 0x00ffff,
        link: 0xff00ff, exec: 0x00ff00, marked: 0xffaf00, danger: 0xff5f5f, warn: 0xffaf00),
];

static CURRENT: AtomicUsize = AtomicUsize::new(0);

pub fn select(index: usize) {
    CURRENT.store(index % THEMES.len(), Ordering::Relaxed);
}

pub fn current() -> &'static Theme {
    &THEMES[CURRENT.load(Ordering::Relaxed)]
}

/// Default background and text color.
pub fn base() -> Style {
    Style::new().bg(current().bg).fg(current().fg)
}
