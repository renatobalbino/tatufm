//! Desenho da interface.

use crate::i18n::{tr, tf};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Cell, Clear, List, ListState, Padding, Paragraph, Row, Table, TableState, Wrap,
};

use crate::app::{ACTIONS, App, InputKind, ListKind, ListView, Mode, Zone, palette_matches, section_of};
use crate::guard::Verdict;
use crate::panel::{Entry, Sort};
use crate::theme;
use crate::sidebar::{Focus, SIDE, TABS, Tab};
use crate::tools::{clean, date, human, mode_string, space};

fn accent() -> Color {
    theme::current().accent
}

fn dim() -> Color {
    theme::current().dim
}

/// Limpa a área de um diálogo, mantendo o fundo do tema.
fn clear(f: &mut Frame, area: Rect) {
    f.render_widget(Clear, area);
    f.render_widget(Block::new().style(theme::base()), area);
}
const SPINNER: [&str; 8] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧"];

fn spinner() -> &'static str {
    let ms = std::time::UNIX_EPOCH.elapsed().map(|d| d.as_millis()).unwrap_or_default();
    SPINNER[(ms / 120) as usize % SPINNER.len()]
}

fn block(title: impl Into<String>, color: Color) -> Block<'static> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(color))
        .title(Line::from(format!(" {} ", title.into())).bold())
}

/// Caminho com o HOME abreviado para `~`.
fn tilde(app: &App, path: &std::path::Path) -> String {
    let text = match path.strip_prefix(app.guard.home()) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    };
    clean(&text)
}

pub fn draw(f: &mut Frame, app: &mut App) {
    let [header, main, message, keys] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(f.area());
    app.page = main.height.saturating_sub(3).max(1) as usize;

    f.render_widget(Block::new().style(theme::base()), f.area());
    header_bar(f, app, header);
    app.zones.clear();

    // Telas estreitas: a lateral só aparece quando está em foco.
    let show_side = main.width >= 100 || app.focus.side().is_some();
    let side_width = if show_side { (main.width / 5).clamp(22, 30) } else { 0 };
    let [side, rest] = Layout::horizontal([Constraint::Length(side_width), Constraint::Fill(1)]).areas(main);
    if show_side {
        sidebar(f, app, side);
    }
    if app.dual {
        let [left, right] = Layout::horizontal([Constraint::Fill(1), Constraint::Fill(1)]).areas(rest);
        panel(f, app, 0, left);
        panel(f, app, 1, right);
    } else if app.preview_on && rest.width >= 80 {
        let [left, right] = Layout::horizontal([Constraint::Fill(3), Constraint::Fill(2)]).areas(rest);
        panel(f, app, app.active, left);
        preview(f, app, right);
    } else {
        panel(f, app, app.active, rest);
    }
    message_bar(f, app, message);
    key_bar(f, app, keys);
    overlay(f, app, main);
}

fn header_bar(f: &mut Frame, app: &App, area: Rect) {
    let p = &app.panels[app.active];
    let mut right = String::new();
    if !app.clipboard.0.is_empty() {
        let verb = if app.clipboard.1 { tr("cut", "recortado(s)") } else { tr("copied", "copiado(s)") };
        right.push_str(&format!("📋 {} {verb}   ", app.clipboard.0.len()));
    }
    if let Some((total, free)) = space(&p.dir) {
        right.push_str(&tf!("{} free of {} ", "{} livres de {} ", human(free), human(total)));
    }
    let [left_area, right_area] =
        Layout::horizontal([Constraint::Fill(1), Constraint::Length(right.chars().count() as u16 + 1)]).areas(area);
    let left = Line::from(vec![
        Span::styled(" tatu ", Style::new().fg(accent()).add_modifier(Modifier::REVERSED | Modifier::BOLD)),
        Span::raw(" "),
        Span::raw(tilde(app, &p.dir)).bold(),
    ]);
    f.render_widget(Paragraph::new(left), left_area);
    f.render_widget(Paragraph::new(right).fg(dim()).alignment(Alignment::Right), right_area);
}

fn entry_style(e: &Entry) -> Style {
    if e.is_dir {
        Style::new().fg(theme::current().dir).add_modifier(Modifier::BOLD)
    } else if e.is_link {
        Style::new().fg(theme::current().link)
    } else if e.mode & 0o111 != 0 {
        Style::new().fg(theme::current().exec)
    } else {
        Style::new()
    }
}

fn size_cell(e: &Entry) -> Line<'static> {
    let line = if e.is_dir && !e.is_link {
        match e.dir_size {
            Some(s) if s.done => {
                let mark = if s.partial { "≥" } else { "" };
                Line::raw(format!("{mark}{}", human(s.bytes)))
            }
            Some(s) if s.bytes > 0 => Line::from(format!("{} {}", spinner(), human(s.bytes))).fg(theme::current().marked),
            Some(_) => Line::from(spinner()).fg(theme::current().marked),
            None => Line::from("—").fg(dim()),
        }
    } else if e.is_dir {
        Line::from("link").fg(dim())
    } else {
        Line::raw(human(e.size))
    };
    line.right_aligned()
}

fn panel(f: &mut Frame, app: &mut App, index: usize, area: Rect) {
    let active = app.active == index && app.focus == Focus::Files;
    let number = if app.dual { format!("[1{}] ", ['a', 'b'][index]) } else { "[1] ".into() };
    let title = number + &tilde(app, &app.panels[index].dir);
    let guard = &app.guard;
    let p = &mut app.panels[index];
    let inner = area.height.saturating_sub(3) as usize;
    // Só monta as linhas visíveis: pastas enormes continuam fluidas.
    let cursor = p.table.selected().unwrap_or(0);
    let mut offset = p.table.offset().min(cursor);
    if cursor >= offset + inner.max(1) {
        offset = cursor + 1 - inner.max(1);
    }
    *p.table.offset_mut() = offset;
    app.zones.push((area, Zone::Files { panel: index, offset }));

    let show_bar = area.width >= 78;
    let show_date = area.width >= 56;
    // A barra mostra quanto cada item pesa em relação ao maior da pasta.
    let largest = (0..p.view.len()).filter_map(|i| p.entry(i)).map(Entry::bytes).max().unwrap_or(0).max(1);

    let rows: Vec<Row> = (offset..(offset + inner).min(p.view.len()))
        .filter_map(|i| p.entry(i))
        .map(|e| {
            let marked = p.selected.contains(&e.path);
            let lock = match guard.check_remove(&e.path) {
                Verdict::Block(_) => Span::styled("⊘", Style::new().fg(theme::current().danger)),
                Verdict::Confirm(_) => Span::styled("!", Style::new().fg(theme::current().warn)),
                Verdict::Allow => Span::raw(" "),
            };
            let style = if marked {
                Style::new().fg(theme::current().marked).add_modifier(Modifier::BOLD)
            } else {
                entry_style(e)
            };
            let suffix = match (e.is_dir, e.is_link) {
                (true, true) => "/ →",
                (true, false) => "/",
                (false, true) => " →",
                _ => "",
            };
            let mut mark = vec![Span::styled(if marked { "●" } else { " " }, Style::new().fg(theme::current().marked)), lock];
            if p.git_on {
                mark.push(Span::raw(p.git.get(&e.name).copied().unwrap_or(' ').to_string()));
            }
            let mut cells = vec![
                Cell::from(Line::from(mark)),
                Cell::from(format!("{}{suffix}", clean(&e.name.to_string_lossy()))).style(style),
                Cell::from(size_cell(e)),
            ];
            if show_bar {
                let n = (e.bytes().saturating_mul(10).div_ceil(largest)) as usize;
                cells.push(Cell::from(Line::from(vec![
                    Span::styled("━".repeat(n), Style::new().fg(accent())),
                    Span::styled("─".repeat(10 - n), Style::new().fg(dim())),
                ])));
            }
            if show_date {
                cells.push(Cell::from(date(e.mtime)).style(Style::new().fg(dim())));
            }
            Row::new(cells)
        })
        .collect();

    // Tamanho e data começam do maior; nome e extensão, de A a Z.
    let descending = matches!(p.sort, Sort::Size | Sort::Date) != p.reverse;
    let arrow = if descending { "↓" } else { "↑" };
    let label = |name: &str, sort: Sort| if p.sort == sort { format!("{name} {arrow}") } else { name.to_string() };
    let mut widths = vec![Constraint::Length(if p.git_on { 3 } else { 2 }), Constraint::Min(8), Constraint::Length(10)];
    let name = if p.sort == Sort::Ext { label(tr("Name (by extension)", "Nome (por extensão)"), Sort::Ext) } else { label(tr("Name", "Nome"), Sort::Name) };
    let mut header = vec![
        Cell::from(""),
        Cell::from(name),
        Cell::from(Line::from(label(tr("Size", "Tamanho"), Sort::Size)).right_aligned()),
    ];
    if show_bar {
        widths.push(Constraint::Length(10));
        header.push(Cell::from(""));
    }
    if show_date {
        widths.push(Constraint::Length(14));
        header.push(Cell::from(label(tr("Modified", "Modificado"), Sort::Date)));
    }

    let mut title = title;
    if !p.filter.is_empty() {
        title.push_str(&format!("  🔍 {}", clean(&p.filter)));
    }
    let measuring = p.measuring();
    let total: u64 = (0..p.view.len()).filter_map(|i| p.entry(i)).map(Entry::bytes).sum();
    let mut footer = tf!(" {} items · {}", " {} itens · {}", p.view.len(), human(total));
    if measuring > 0 {
        footer.push_str(&tf!(" {} sizing {measuring} folder(s)", " {} medindo {measuring} pasta(s)", spinner()));
    }
    if !p.selected.is_empty() {
        footer.push_str(&tf!(" · {} marked", " · {} marcados", p.selected.len()));
    }
    footer.push(' ');
    let border = if active { accent() } else { dim() };
    let frame = block(title, border).title_bottom(Line::from(footer).fg(border));

    // A tabela recebe só a fatia visível, então o estado é relativo a ela.
    let mut state = TableState::default();
    if !p.view.is_empty() {
        state.select(Some(cursor - offset));
    }
    let highlight = if active {
        Style::new().fg(accent()).add_modifier(Modifier::REVERSED | Modifier::BOLD)
    } else {
        Style::new().add_modifier(Modifier::UNDERLINED)
    };
    let table = Table::new(rows, widths)
        .header(Row::new(header).style(Style::new().fg(dim()).add_modifier(Modifier::BOLD)))
        .block(frame)
        .row_highlight_style(highlight);
    f.render_stateful_widget(table, area, &mut state);

    let note = match &p.error {
        Some(err) => Some((clean(err), theme::current().danger)),
        None if p.view.is_empty() => Some((tr("empty folder (. shows hidden)", "pasta vazia (. mostra ocultos)").into(), dim())),
        None => None,
    };
    if let Some((text, color)) = note {
        let r = Rect { x: area.x + 4, y: area.y + 2, width: area.width.saturating_sub(5), height: 1 };
        f.render_widget(Paragraph::new(text).fg(color), r.intersection(area));
    }
}

/// Painéis numerados da esquerda.
fn sidebar(f: &mut Frame, app: &mut App, area: Rect) {
    let names = [tr("[2] Places", "[2] Locais"), tr("[3] Bookmarks", "[3] Favoritos"), tr("[4] Disks", "[4] Discos")];
    // Cada painel pede o que precisa; o que está em foco fica com a sobra.
    let wanted = |i: usize| {
        let lines = app.side[i].len() * if SIDE[i] == Focus::Disks { 2 } else { 1 };
        (lines as u16 + 2).max(3)
    };
    // O painel em foco tem preferência quando falta altura.
    let heights = [0, 1, 2].map(|i| {
        if app.focus == SIDE[i] { Constraint::Length(wanted(i)) } else { Constraint::Max(wanted(i)) }
    });
    let areas = Layout::vertical(heights).flex(Flex::Start).split(area);
    for (i, rect) in areas.iter().enumerate() {
        let focused = app.focus == SIDE[i];
        let width = rect.width.saturating_sub(4) as usize;
        let items: Vec<ratatui::widgets::ListItem> = app.side[i]
            .iter()
            .map(|item| {
                // Caminhos longos mantêm o final, que é o que os distingue.
                let count = item.label.chars().count();
                let label = if count > width && width > 1 {
                    format!("…{}", item.label.chars().skip(count - width + 1).collect::<String>())
                } else {
                    item.label.clone()
                };
                let mut lines = vec![Line::raw(label)];
                if !item.detail.is_empty() {
                    lines.push(Line::from(format!("  {}", item.detail)).fg(dim()));
                }
                ratatui::widgets::ListItem::new(lines)
            })
            .collect();
        let empty = items.is_empty();
        let frame = block(names[i], if focused { accent() } else { dim() }).padding(Padding::horizontal(1));
        let mut widget = List::new(items).block(frame);
        if focused {
            widget = widget.highlight_style(Style::new().fg(accent()).add_modifier(Modifier::REVERSED));
        }
        let mut state = app.side_state[i];
        if !focused {
            state.select(None);
            *state.offset_mut() = 0;
        }
        f.render_stateful_widget(widget, *rect, &mut state);
        if focused {
            app.side_state[i] = state;
        }
        // Nos discos cada item ocupa duas linhas.
        if SIDE[i] != Focus::Disks {
            app.zones.push((*rect, Zone::Side { focus: SIDE[i], offset: state.offset() }));
        } else {
            for (row, item_y) in (rect.y + 1..rect.bottom().saturating_sub(1)).step_by(2).enumerate() {
                let zone = Rect { x: rect.x, y: item_y - 1, width: rect.width, height: 3 };
                app.zones.push((zone, Zone::Side { focus: SIDE[i], offset: state.offset() + row }));
            }
            app.zones.push((*rect, Zone::Side { focus: SIDE[i], offset: usize::MAX / 2 }));
        }
        if empty {
            let hint = Rect { x: rect.x + 2, y: rect.y + 1, width: rect.width.saturating_sub(3), height: 1 };
            f.render_widget(Paragraph::new(tr("b bookmarks a folder", "b favorita a pasta")).fg(dim()), hint.intersection(*rect));
        }
    }
}

/// Visão da direita, com abas.
fn preview(f: &mut Frame, app: &mut App, area: Rect) {
    let mut spans = vec![Span::raw(" ")];
    let mut x = area.x + 2;
    for (tab, en, pt) in TABS {
        let name = tr(en, pt);
        let width = name.chars().count() as u16 + 2;
        let style = if tab == app.tab {
            Style::new().fg(accent()).add_modifier(Modifier::REVERSED | Modifier::BOLD)
        } else {
            Style::new().fg(dim())
        };
        spans.push(Span::styled(format!(" {name} "), style));
        app.zones.push((Rect { x, y: area.y, width, height: 1 }.intersection(area), Zone::Tab(tab)));
        x += width;
    }
    let frame = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(dim()))
        .title(Line::from(spans))
        .title_bottom(Line::from(tr(" { } switch tab ", " { } troca de aba ")).right_aligned().fg(dim()))
        .padding(Padding::horizontal(1));
    let inner = frame.inner(area);
    f.render_widget(frame, area);

    let p = &app.panels[app.active];
    let Some(e) = p.current() else { return };
    let mut lines = vec![Line::from(clean(&e.name.to_string_lossy())).bold()];
    let size = match e.dir_size {
        Some(s) if s.done => human(s.bytes),
        Some(s) => format!("{} {}", spinner(), human(s.bytes)),
        None if e.is_dir => "—".into(),
        None => human(e.size),
    };
    lines.push(Line::from(format!("{size} · {} · {}", mode_string(e.mode), date(e.mtime))).fg(dim()));
    match app.guard.check_remove(&e.path) {
        Verdict::Block(_) => lines.push(Line::from(tr("⊘ protected: cannot be deleted or moved", "⊘ protegido: não pode ser excluído nem movido")).fg(theme::current().danger)),
        Verdict::Confirm(_) => lines.push(Line::from(tr("! sensitive: asks for confirmation", "! sensível: pede confirmação")).fg(theme::current().marked)),
        Verdict::Allow => {}
    }
    lines.push(Line::from("─".repeat(inner.width as usize)).fg(dim()));
    let room = (inner.height as usize).saturating_sub(lines.len());
    match app.tab {
        _ if app.preview.loading => lines.push(Line::from(tf!("{} loading...", "{} carregando...", spinner())).fg(dim())),
        Tab::Content => lines.extend(app.preview.lines.iter().take(room).map(|l| Line::raw(l.as_str()))),
        Tab::Info => {
            f.render_widget(Paragraph::new(lines), inner);
            let used = (inner.height as usize - room) as u16;
            let body = Rect { y: inner.y + used, height: inner.height.saturating_sub(used), ..inner };
            let text: Vec<Line> = app.preview.lines.iter().map(|l| Line::raw(l.as_str())).collect();
            f.render_widget(Paragraph::new(text).wrap(Wrap { trim: false }), body);
            return;
        }
        Tab::Usage if app.preview.usage.is_empty() => {
            lines.push(Line::from(tr("select a folder with content", "selecione uma pasta com conteúdo")).fg(dim()));
        }
        Tab::Usage => {
            let largest = app.preview.usage.iter().map(|u| u.bytes).max().unwrap_or(0).max(1);
            lines.extend(app.preview.usage.iter().take(room).map(|u| {
                let pending = u.is_dir && !u.size.is_some_and(|s| s.done);
                let size = if pending && u.bytes == 0 { spinner().to_string() } else { human(u.bytes) };
                let n = (u.bytes.saturating_mul(10).div_ceil(largest)) as usize;
                Line::from(vec![
                    Span::raw(format!("{size:>8} ")).fg(if pending { theme::current().marked } else { theme::current().fg }),
                    Span::raw("━".repeat(n)).fg(accent()),
                    Span::raw("─".repeat(10 - n)).fg(dim()),
                    Span::raw(format!(" {}{}", u.name, if u.is_dir { "/" } else { "" })),
                ])
            }));
        }
    }
    f.render_widget(Paragraph::new(lines), inner);
}

fn message_bar(f: &mut Frame, app: &App, area: Rect) {
    let line = if let Some(job) = app.job_status() {
        Line::from(vec![
            Span::styled(format!(" {} ", spinner()), Style::new().fg(theme::current().marked)),
            Span::raw(job),
            Span::styled(tr("  (Esc cancels)", "  (Esc cancela)"), Style::new().fg(dim())),
        ])
    } else if app.status_error {
        Line::from(format!(" ✗ {}", app.status)).fg(theme::current().danger).bold()
    } else {
        Line::from(format!(" {}", app.status)).fg(accent())
    };
    f.render_widget(Paragraph::new(line), area);
}

/// Barra inferior com as teclas do contexto atual.
fn key_bar(f: &mut Frame, app: &App, area: Rect) {
    let keys: Vec<(&str, &str)> = match &app.mode {
        Mode::Normal if app.focus == Focus::Marks => vec![
            ("↑↓", tr("Pick", "Escolher")), ("Enter", tr("Open", "Abrir")), ("d", tr("Remove bookmark", "Remover favorito")), ("1", tr("Files", "Arquivos")),
            ("?", tr("Help", "Ajuda")), ("q", tr("Quit", "Sair")),
        ],
        Mode::Normal if app.focus != Focus::Files => vec![
            ("↑↓", tr("Pick", "Escolher")), ("Enter", tr("Open", "Abrir")), ("Tab", tr("Next panel", "Próximo painel")), ("1", tr("Files", "Arquivos")),
            ("?", tr("Help", "Ajuda")), ("q", tr("Quit", "Sair")),
        ],
        Mode::Normal => vec![
            ("?", tr("Help", "Ajuda")), (":", tr("Commands", "Comandos")), ("Tab", tr("Panels", "Painéis")), (tr("Space", "Espaço"), tr("Mark", "Marcar")), ("y", tr("Copy", "Copiar")), ("x", tr("Cut", "Recortar")),
            ("p", tr("Paste", "Colar")), ("r", tr("Rename", "Renomear")), ("d", tr("Trash", "Lixeira")), ("/", tr("Filter", "Filtrar")), ("f", tr("Find", "Buscar")),
            ("s", tr("Sort", "Ordenar")), (",", tr("Settings", "Ajustes")), ("!", "Terminal"), ("q", tr("Quit", "Sair")),
        ],
        Mode::Input(i) if matches!(i.kind, InputKind::Command) => {
            vec![("Enter", tr("Run here", "Executar aqui")), ("Tab", tr("Run in terminal (interactive)", "Executar no terminal (interativo)")), ("↑↓", tr("History", "Histórico")), ("Esc", tr("Close", "Fechar"))]
        }
        Mode::Input(_) => vec![("Enter", tr("Confirm", "Confirmar")), ("Esc", tr("Cancel", "Cancelar")), ("Ctrl+u", tr("Clear to start", "Apagar até o início"))],
        Mode::Confirm(_) => vec![("Esc", tr("Cancel", "Cancelar"))],
        Mode::List(l) => match l.kind {
            ListKind::Palette => vec![(tr("type", "digite"), tr("Filter", "Filtrar")), ("↑↓", tr("Pick", "Escolher")), ("Enter", tr("Run", "Executar")), ("Esc", tr("Close", "Fechar"))],
            ListKind::Help => vec![("↑↓", tr("Scroll", "Rolar")), ("Esc", tr("Close", "Fechar"))],
            ListKind::Trash => vec![("r", tr("Restore", "Restaurar")), ("d", tr("Purge", "Apagar")), ("E", tr("Empty", "Esvaziar")), ("Esc", tr("Close", "Fechar"))],
            ListKind::Bookmarks => vec![("Enter", tr("Open", "Abrir")), ("d", tr("Remove", "Remover")), ("Esc", tr("Close", "Fechar"))],
            ListKind::Settings => vec![("↑↓", tr("Pick", "Escolher")), ("←→", tr("Change", "Mudar")), ("Esc", tr("Close", "Fechar"))],
            ListKind::Results => vec![("↑↓", tr("Move", "Navegar")), ("Enter", tr("Go to item", "Ir até o item")), ("Esc", tr("Close", "Fechar"))],
        },
    };
    let mut spans = vec![Span::raw(" ")];
    let mut used = 1;
    for (key, label) in &keys {
        used += key.chars().count() + label.chars().count() + 5;
        if used > area.width as usize + 2 {
            break;
        }
        spans.push(Span::styled(format!(" {key} "), Style::new().add_modifier(Modifier::REVERSED | Modifier::BOLD)));
        spans.push(Span::raw(format!(" {label}  ")).fg(dim()));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn popup(area: Rect, width: u16, height: u16) -> Rect {
    let (width, height) = (width.min(area.width), height.min(area.height));
    Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    }
}

fn overlay(f: &mut Frame, app: &mut App, area: Rect) {
    match &mut app.mode {
        Mode::Normal => {}
        Mode::Input(i) => {
            let r = popup(area, 76, 3);
            let room = r.width.saturating_sub(5) as usize;
            let start = i.cursor.saturating_sub(room);
            let text: String = i.text.iter().skip(start).take(room + 1).collect();
            clear(f, r);
            let frame = block(i.title.clone(), accent()).padding(Padding::horizontal(1));
            f.render_widget(Paragraph::new(clean(&text)).block(frame), r);
            f.set_cursor_position(Position::new(r.x + 2 + (i.cursor - start) as u16, r.y + 1));
        }
        Mode::Confirm(c) => {
            let mut lines: Vec<Line> = c.lines.iter().map(|l| Line::raw(l.as_str())).collect();
            lines.push(Line::raw(""));
            lines.push(match c.word {
                Some(w) => Line::from(vec![
                    Span::raw(tr("Type ", "Digite ")),
                    Span::raw(w).bold().fg(theme::current().danger),
                    Span::raw(tr(" and press Enter: ", " e Enter: ")),
                    Span::raw(c.typed.clone()).bold(),
                    Span::raw("▏"),
                ]),
                None => Line::from(tr("y confirms · any other key cancels", "s confirma · qualquer outra tecla cancela")).bold(),
            });
            let width = area.width.min(84);
            let room = width.saturating_sub(4).max(1) as usize;
            let height: usize = lines.iter().map(|l| l.width().max(1).div_ceil(room)).sum();
            let r = popup(area, width, height as u16 + 3);
            clear(f, r);
            let frame = block(tr("Confirmation", "Confirmação"), theme::current().danger).padding(Padding::horizontal(1));
            f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }).block(frame), r);
        }
        Mode::List(l) => match l.kind {
            ListKind::Help => help(f, l, area),
            ListKind::Palette => palette(f, l, area),
            _ => list(f, l, area),
        },
    }
}

fn list(f: &mut Frame, l: &ListView, area: Rect) {
    let widest = l.rows.iter().map(|r| r.text.chars().count()).max().unwrap_or(0);
    let width = (widest.max(l.title.chars().count()) + 6).max(60).min(area.width.saturating_sub(4) as usize);
    let r = popup(area, width as u16, (l.rows.len() + 2).clamp(5, area.height as usize) as u16);
    clear(f, r);
    let position = format!(" {}/{} ", (l.cursor + 1).min(l.rows.len()), l.rows.len());
    let frame = block(l.title.clone(), accent())
        .padding(Padding::horizontal(1))
        .title_bottom(Line::from(position).right_aligned().fg(dim()));
    let empty = l.rows.is_empty();
    let items: Vec<&str> = l.rows.iter().map(|r| r.text.as_str()).collect();
    let widget = List::new(if empty { vec![tr("(empty)", "(vazio)")] } else { items })
        .block(frame)
        .highlight_style(Style::new().fg(accent()).add_modifier(Modifier::REVERSED));
    let mut state = ListState::default().with_selected((!empty).then_some(l.cursor));
    f.render_stateful_widget(widget, r, &mut state);
}

/// Busca de comandos: campo de texto e resultados.
fn palette(f: &mut Frame, l: &ListView, area: Rect) {
    let r = popup(area, 74, area.height.min(22));
    clear(f, r);
    let frame = block(tr("Commands", "Comandos"), accent()).padding(Padding::horizontal(1));
    let inner = frame.inner(r);
    f.render_widget(frame, r);
    let [search, rule, results] =
        Layout::vertical([Constraint::Length(1), Constraint::Length(1), Constraint::Min(0)]).areas(inner);
    let prompt = Line::from(vec![Span::raw("› ").fg(accent()), Span::raw(clean(&l.query))]);
    f.set_cursor_position(Position::new(search.x + 2 + l.query.chars().count() as u16, search.y));
    f.render_widget(Paragraph::new(prompt), search);
    f.render_widget(Paragraph::new("─".repeat(rule.width as usize)).fg(dim()), rule);

    let matches = palette_matches(&l.query);
    let rows = matches.iter().map(|(action, keys, en, pt)| {
        Row::new(vec![
            Cell::from(tr(en, pt)),
            Cell::from(section_of(*action)).style(Style::new().fg(dim())),
            Cell::from(Line::from(*keys).right_aligned()).style(Style::new().fg(accent())),
        ])
    });
    let table = Table::new(rows, [Constraint::Min(20), Constraint::Length(12), Constraint::Length(9)])
        .row_highlight_style(Style::new().fg(accent()).add_modifier(Modifier::REVERSED));
    let mut state = TableState::default().with_selected((!matches.is_empty()).then_some(l.cursor));
    f.render_stateful_widget(table, results, &mut state);
    if matches.is_empty() {
        f.render_widget(Paragraph::new(tr("no matching command", "nenhum comando encontrado")).fg(dim()), results);
    }
}

/// Ajuda agrupada por assunto, em colunas.
fn help(f: &mut Frame, l: &mut ListView, area: Rect) {
    let r = popup(area, area.width.saturating_sub(2).min(150), area.height);
    clear(f, r);
    let columns = ((r.width / 48).max(1) as usize).min(3);
    let mut groups: Vec<Vec<Line>> = Vec::new();
    for (action, keys, en, pt) in ACTIONS {
        let section = section_of(*action);
        if groups.last().is_none_or(|g| g[0].to_string() != section) {
            groups.push(vec![Line::from(section).bold().fg(accent())]);
        }
        if let Some(group) = groups.last_mut() {
            group.push(Line::from(vec![Span::raw(format!(" {keys:<11}")).bold(), Span::raw(tr(en, pt))]));
        }
    }
    // Distribui os grupos inteiros, sempre na coluna mais curta.
    let mut cols: Vec<Vec<Line>> = vec![Vec::new(); columns];
    for mut group in groups {
        if let Some(col) = cols.iter_mut().min_by_key(|c| c.len()) {
            col.append(&mut group);
            col.push(Line::raw(""));
        }
    }
    let tallest = cols.iter().map(Vec::len).max().unwrap_or(0);
    let legend = tr(" ⊘ protected · ! asks for confirmation ", " ⊘ protegido · ! pede confirmação ");
    let frame = block(tr("Help", "Ajuda"), accent()).padding(Padding::horizontal(1)).title_bottom(Line::from(legend).fg(dim()));
    let inner = frame.inner(r);
    f.render_widget(frame, r);
    l.cursor = l.cursor.min(tallest.saturating_sub(inner.height as usize));
    let areas = Layout::horizontal(vec![Constraint::Fill(1); columns]).spacing(2).split(inner);
    for (col, rect) in cols.into_iter().zip(areas.iter()) {
        f.render_widget(Paragraph::new(col).scroll((l.cursor as u16, 0)), *rect);
    }
}
