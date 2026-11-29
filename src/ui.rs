use crate::app::{App, ScreenMode};
use crate::book::ParaKind;
use crate::layout::PageLine;
use crate::theme::Theme;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, List, ListItem, ListState, Paragraph};
use ratatui::Frame;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

pub fn draw(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    let theme = app.theme();

    frame.render_widget(Clear, area);
    frame.render_widget(
        Block::default().style(Style::default().bg(theme.bg).fg(theme.fg)),
        area,
    );

    match app.mode {
        ScreenMode::Library => draw_library(frame, app, area),
        ScreenMode::Reader => draw_reader(frame, app, area),
        ScreenMode::QuickMenu => {
            draw_reader(frame, app, area);
            draw_quick_menu(frame, app, area);
        }
        ScreenMode::Toc => {
            draw_reader(frame, app, area);
            draw_toc(frame, app, area);
        }
        ScreenMode::Bookmarks => {
            draw_reader(frame, app, area);
            draw_bookmarks(frame, app, area);
        }
        ScreenMode::Goto => {
            draw_reader(frame, app, area);
            draw_goto(frame, app, area);
        }
        ScreenMode::Note => {
            draw_reader(frame, app, area);
            draw_note(frame, app, area);
        }
        ScreenMode::Search => {
            draw_reader(frame, app, area);
            draw_search(frame, app, area);
        }
        ScreenMode::Catalog => draw_catalog(frame, app, area),
        ScreenMode::Upload => draw_upload(frame, app, area),
        ScreenMode::Help => {
            if app.help_return_mode == ScreenMode::Library {
                draw_library(frame, app, area);
            } else {
                draw_reader(frame, app, area);
            }
            draw_help(frame, app, area);
        }
        ScreenMode::Rsvp => draw_rsvp(frame, app, area),
    }
}

fn status_bar_text(app: &App, default_text: String) -> String {
    if let Some(rem) = app.esc_hold_remaining_secs() {
        if rem > 0
            && app
                .esc_hold_start
                .is_some_and(|s| s.elapsed().as_millis() > 350)
        {
            return format!(" Hold ESC to quit ({rem}s)...");
        }
    }
    if let Some(toast) = app.active_status_msg() {
        return format!(" {toast}");
    }
    default_text
}

fn draw_library(frame: &mut Frame, app: &App, area: Rect) {
    let theme = app.theme();
    let [header_area, body_area, footer_area] = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .areas(area);

    let sort_tag = if app.config.sort_by_recent {
        "Recent"
    } else {
        "A-Z"
    };
    let header = Paragraph::new(Line::from(vec![
        Span::styled(
            " zread ",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(
                "· {} books · {sort_tag} · {}p",
                app.library.len(),
                app.state.pages_read
            ),
            Style::default().fg(theme.muted),
        ),
    ]));
    frame.render_widget(header, header_area);

    if app.library.is_empty() {
        let empty = Paragraph::new("No .epub/.md/.txt files\nPress g (online) or u (Wi-Fi upload)")
            .style(Style::default().fg(theme.muted))
            .alignment(Alignment::Center);
        frame.render_widget(empty, body_area);
    } else {
        let avail_w = body_area.width as usize;
        let items: Vec<ListItem> = app
            .library
            .iter()
            .map(|entry| {
                let mark = if entry.protected {
                    "!"
                } else if entry.pct.is_some() {
                    "*"
                } else {
                    " "
                };
                let pct_str = entry
                    .pct
                    .map_or_else(String::new, |p| format!(" {p:>3}%"));
                let prefix = format!("{mark}[{}] ", entry.ext);
                let name_max = avail_w
                    .saturating_sub(UnicodeWidthStr::width(prefix.as_str()) + pct_str.len() + 2);
                let display_name = truncate_with_ellipsis(&entry.name, name_max);
                let mut spans = vec![
                    Span::styled(prefix, Style::default().fg(theme.muted)),
                    Span::styled(display_name, Style::default().fg(theme.fg)),
                ];
                if !pct_str.is_empty() {
                    spans.push(Span::styled(pct_str, Style::default().fg(theme.accent)));
                }
                ListItem::new(Line::from(spans))
            })
            .collect();

        let list = List::new(items)
            .highlight_style(
                Style::default()
                    .bg(theme.status_bg)
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            )
            .highlight_symbol(">");

        let mut list_state = ListState::default();
        list_state.select(Some(app.lib_selected));
        frame.render_stateful_widget(list, body_area, &mut list_state);
    }

    let default_status = if area.width >= 48 {
        " c:open g:online u:web s:sort d:del v:theme ?:help".to_string()
    } else {
        " c:open g:get u:web s:sort ?:help".to_string()
    };
    let footer = Paragraph::new(status_bar_text(app, default_status))
        .style(Style::default().bg(theme.status_bg).fg(theme.status_fg));
    frame.render_widget(footer, footer_area);

    if let Some(target) = &app.lib_confirm_delete {
        let popup = centered_rect(90, 45, area);
        frame.render_widget(Clear, popup);
        let msg = vec![
            Line::from(Span::styled(
                format!("Delete {}?", truncate_with_ellipsis(&target.name, 26)),
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(""),
            Line::from("y / Enter : Yes   n / z : No"),
        ];
        let confirm = Paragraph::new(msg)
            .alignment(Alignment::Center)
            .block(
                Block::default()
                    .title(" Confirm ")
                    .borders(ratatui::widgets::Borders::ALL)
                    .style(Style::default().bg(theme.bg).fg(theme.fg)),
            );
        frame.render_widget(confirm, popup);
    }
}

fn render_page_lines(frame: &mut Frame, page_lines: &[PageLine], theme: Theme, text_area: Rect) {
    let lines: Vec<Line> = page_lines
        .iter()
        .map(|l| {
            let style = match l.kind {
                ParaKind::Heading => Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
                ParaKind::Quote => Style::default()
                    .fg(theme.muted)
                    .add_modifier(Modifier::ITALIC),
                ParaKind::Verse => Style::default()
                    .fg(theme.fg)
                    .add_modifier(Modifier::ITALIC),
                ParaKind::Body | ParaKind::ListItem => Style::default().fg(theme.fg),
            };
            Line::from(Span::styled(l.text.as_str(), style))
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), text_area);
}

fn draw_reader(frame: &mut Frame, app: &App, area: Rect) {
    let theme = app.theme();
    let margin = app.margin_chars();

    if app.config.zen_mode {
        let text_area = Rect {
            x: area.x.saturating_add(margin),
            y: area.y,
            width: area.width.saturating_sub(margin.saturating_mul(2)),
            height: area.height,
        };
        if let Some(pag) = &app.paginated {
            if let Some(page) = pag.pages.get(app.current_page) {
                render_page_lines(frame, &page.lines, theme, text_area);
            }
        }
        let transient = status_bar_text(app, String::new());
        if !transient.is_empty() {
            let [_, bar] = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Min(1), Constraint::Length(1)])
                .areas(area);
            frame.render_widget(
                Paragraph::new(transient)
                    .style(Style::default().bg(theme.status_bg).fg(theme.status_fg)),
                bar,
            );
        }
        return;
    }

    let [header_area, body_area, footer_area] = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .areas(area);

    let text_area = Rect {
        x: body_area.x.saturating_add(margin),
        y: body_area.y,
        width: body_area.width.saturating_sub(margin.saturating_mul(2)),
        height: body_area.height,
    };

    if let (Some(book), Some(pag)) = (&app.book, &app.paginated) {
        if let Some(page) = pag.pages.get(app.current_page) {
            let total_pages = pag.pages.len().max(1);
            let pct = app.current_pct();
            let bm_mark = if app.is_current_page_bookmarked() {
                "★ "
            } else {
                ""
            };
            let right_label = format!(" {bm_mark}{pct}% ");
            let right_w = UnicodeWidthStr::width(right_label.as_str());
            let max_title_w = (header_area.width as usize).saturating_sub(right_w + 2);
            let title_str = truncate_with_ellipsis(&book.title, max_title_w);
            let title_w = UnicodeWidthStr::width(title_str.as_str());
            let pad = (header_area.width as usize).saturating_sub(title_w + right_w + 1);
            let top_line = format!(" {title_str}{}{right_label}", " ".repeat(pad));
            frame.render_widget(
                Paragraph::new(top_line)
                    .style(Style::default().bg(theme.status_bg).fg(theme.accent)),
                header_area,
            );

            render_page_lines(frame, &page.lines, theme, text_area);

            let ch_num = page.start_chapter + 1;
            let ch_rem = app.chapter_pages_remaining();
            let info = if footer_area.width >= 50 {
                format!(
                    "Ch{} (-{}p) {}/{} Ent:menu ?:help",
                    ch_num,
                    ch_rem,
                    app.current_page + 1,
                    total_pages
                )
            } else {
                format!(
                    "Ch{} {}/{} Ent:menu",
                    ch_num,
                    app.current_page + 1,
                    total_pages
                )
            };
            let info_w = UnicodeWidthStr::width(info.as_str());
            let bar_w = (footer_area.width as usize).saturating_sub(info_w + 3);
            let default_status = if bar_w >= 5 {
                let filled = ((app.current_page + 1) * bar_w) / total_pages;
                let bar = format!(
                    "{}{}",
                    "━".repeat(filled),
                    "─".repeat(bar_w.saturating_sub(filled))
                );
                format!(" {bar} {info}")
            } else {
                format!(" {info}")
            };
            let footer = Paragraph::new(status_bar_text(app, default_status))
                .style(Style::default().bg(theme.status_bg).fg(theme.status_fg));
            frame.render_widget(footer, footer_area);
        }
    }
}

fn draw_quick_menu(frame: &mut Frame, app: &App, area: Rect) {
    let theme = app.theme();
    let popup = centered_rect(86, 86, area);
    frame.render_widget(Clear, popup);

    let bm_count = app
        .book
        .as_ref()
        .map_or(0, |b| app.state.get_bookmarks(&b.path).len());
    let bm_action = if app.is_current_page_bookmarked() {
        "Remove Bookmark"
    } else {
        "Add Bookmark"
    };
    let para_mode = if app.config.compact_paragraphs {
        "Compact"
    } else {
        "Relaxed"
    };
    let zen_mode = if app.config.zen_mode { "On" } else { "Off" };

    let labels = [
        "Table of Contents".to_string(),
        bm_action.to_string(),
        format!("Bookmarks ({bm_count})"),
        "Go to Page / %".to_string(),
        "Search in Book".to_string(),
        "Add Quick Note".to_string(),
        format!("RSVP Speed-Read ({} WPM)", app.config.wpm),
        format!("Margins: {}", app.margin_label()),
        format!("Paragraphs: {para_mode}"),
        format!("Zen Mode: {zen_mode}"),
        format!("Theme: {}", app.theme().name),
        "Back to Library".to_string(),
        "Save & Quit".to_string(),
    ];

    let items: Vec<ListItem> = labels
        .iter()
        .map(|label| ListItem::new(Span::styled(label.as_str(), Style::default().fg(theme.fg))))
        .collect();

    let list = List::new(items)
        .block(
            Block::default()
                .title(" Reader Menu ")
                .title_bottom(" f/x:nav c:ok z:close ")
                .borders(ratatui::widgets::Borders::ALL)
                .style(Style::default().bg(theme.bg).fg(theme.accent)),
        )
        .highlight_style(
            Style::default()
                .bg(theme.status_bg)
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("> ");

    let mut state = ListState::default();
    state.select(Some(app.menu_selected));
    frame.render_stateful_widget(list, popup, &mut state);
}

fn draw_goto(frame: &mut Frame, app: &App, area: Rect) {
    let theme = app.theme();
    let popup = centered_rect(84, 42, area);
    frame.render_widget(Clear, popup);

    let total = app.paginated.as_ref().map_or(1, |p| p.pages.len().max(1));
    let content = vec![
        Line::from(Span::styled(
            format!("Page (1-{total}) or % (e.g. 50%):"),
            Style::default().fg(theme.muted),
        )),
        Line::from(Span::styled(
            format!("{}_", app.goto_buf),
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        )),
    ];
    let widget = Paragraph::new(content)
        .alignment(Alignment::Center)
        .block(
            Block::default()
                .title(" Go To ")
                .title_bottom(" Enter:jump Esc:cancel ")
                .borders(ratatui::widgets::Borders::ALL)
                .style(Style::default().bg(theme.bg).fg(theme.accent)),
        );
    frame.render_widget(widget, popup);
}

fn truncate_with_ellipsis(s: &str, max_width: usize) -> String {
    if UnicodeWidthStr::width(s) <= max_width {
        return s.to_string();
    }
    if max_width <= 3 {
        let mut out = String::new();
        let mut w = 0;
        for c in s.chars() {
            let cw = c.width().unwrap_or(0);
            if w + cw > max_width {
                break;
            }
            out.push(c);
            w += cw;
        }
        return out;
    }
    let limit = max_width - 3;
    let mut out = String::new();
    let mut w = 0;
    for c in s.chars() {
        let cw = c.width().unwrap_or(0);
        if w + cw > limit {
            break;
        }
        out.push(c);
        w += cw;
    }
    format!("{}...", out.trim_end())
}

fn draw_note(frame: &mut Frame, app: &App, area: Rect) {
    let theme = app.theme();
    let popup = centered_rect(92, 55, area);
    frame.render_widget(Clear, popup);

    let widget = Paragraph::new(format!("{}_", app.note_buf))
        .wrap(ratatui::widgets::Wrap { trim: false })
        .block(
            Block::default()
                .title(" Quick Note (~/Books/Notes) ")
                .title_bottom(" Enter:save  Esc:cancel ")
                .borders(ratatui::widgets::Borders::ALL)
                .style(Style::default().bg(theme.bg).fg(theme.accent)),
        )
        .style(Style::default().fg(theme.fg));
    frame.render_widget(widget, popup);
}

fn draw_bookmarks(frame: &mut Frame, app: &App, area: Rect) {
    let theme = app.theme();
    let popup = centered_rect(94, 80, area);
    frame.render_widget(Clear, popup);

    let Some(book) = &app.book else {
        return;
    };
    let bookmarks = app.state.get_bookmarks(&book.path);
    let block = Block::default()
        .title(" Bookmarks ")
        .title_bottom(" f/x:nav c:go m:tog d:del z:back ")
        .borders(ratatui::widgets::Borders::ALL)
        .style(Style::default().bg(theme.bg).fg(theme.accent));

    if bookmarks.is_empty() {
        let empty = Paragraph::new("No bookmarks yet.\nPress 'm' to add one.")
            .block(block)
            .style(Style::default().fg(theme.muted))
            .alignment(Alignment::Center);
        frame.render_widget(empty, popup);
        return;
    }

    let items: Vec<ListItem> = bookmarks
        .iter()
        .map(|bm| ListItem::new(Span::styled(&bm.label, Style::default().fg(theme.fg))))
        .collect();

    let list = List::new(items)
        .block(block)
        .highlight_style(
            Style::default()
                .bg(theme.status_bg)
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        );

    let mut state = ListState::default();
    state.select(Some(app.bm_selected));
    frame.render_stateful_widget(list, popup, &mut state);
}

fn draw_toc(frame: &mut Frame, app: &App, area: Rect) {
    let theme = app.theme();
    let popup = centered_rect(90, 80, area);
    frame.render_widget(Clear, popup);

    let Some(book) = &app.book else {
        return;
    };
    let items: Vec<ListItem> = book
        .chapters
        .iter()
        .enumerate()
        .map(|(i, ch)| {
            let pg = app
                .paginated
                .as_ref()
                .and_then(|p| p.chapter_start_pages.get(i))
                .map_or(1, |idx| idx + 1);
            let max_w = (popup.width as usize).saturating_sub(12);
            let label = truncate_with_ellipsis(&format!("{}. {}", i + 1, ch.title), max_w);
            ListItem::new(Line::from(vec![
                Span::styled(label, Style::default().fg(theme.fg)),
                Span::styled(format!("  p.{pg}"), Style::default().fg(theme.muted)),
            ]))
        })
        .collect();

    let list = List::new(items)
        .block(
            Block::default()
                .title(" Table of Contents ")
                .title_bottom(" f/x:nav c:jump z:back ")
                .borders(ratatui::widgets::Borders::ALL)
                .style(Style::default().bg(theme.bg).fg(theme.accent)),
        )
        .highlight_style(
            Style::default()
                .bg(theme.status_bg)
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        );

    let mut state = ListState::default();
    state.select(Some(app.toc_selected));
    frame.render_stateful_widget(list, popup, &mut state);
}

fn draw_catalog(frame: &mut Frame, app: &App, area: Rect) {
    let theme = app.theme();
    let [header_area, body_area, footer_area] = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .areas(area);

    let cursor = if app.cat_typing { "_" } else { "" };
    let header = Paragraph::new(Line::from(vec![
        Span::styled(
            " Catalog: ",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("{}{}", app.cat_query, cursor),
            Style::default().fg(theme.fg),
        ),
    ]));
    frame.render_widget(header, header_area);

    if app.cat_results.is_empty() {
        let msg = if app.cat_busy {
            app.cat_status.as_deref().unwrap_or("Searching...")
        } else if app.cat_typing {
            "Search free ebooks (e.g. 'poe', 'sherlock')"
        } else {
            "No results"
        };
        frame.render_widget(
            Paragraph::new(msg)
                .style(Style::default().fg(if app.cat_busy {
                    theme.accent
                } else {
                    theme.muted
                }))
                .alignment(Alignment::Center),
            body_area,
        );
    } else {
        let items: Vec<ListItem> = app
            .cat_results
            .iter()
            .map(|b| {
                ListItem::new(Line::from(vec![
                    Span::styled(format!("[{}] ", b.source), Style::default().fg(theme.muted)),
                    Span::styled(&b.title, Style::default().fg(theme.fg)),
                    Span::styled(
                        format!(" - {}", b.author),
                        Style::default().fg(theme.muted),
                    ),
                ]))
            })
            .collect();

        let list = List::new(items)
            .highlight_style(
                Style::default()
                    .bg(theme.status_bg)
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            )
            .highlight_symbol(">");

        let mut state = ListState::default();
        state.select(Some(app.cat_selected));
        frame.render_stateful_widget(list, body_area, &mut state);
    }

    let status = app.cat_status.clone().unwrap_or_else(|| {
        if app.cat_typing {
            " Type query · Enter:search · Esc:back".to_string()
        } else {
            " f/x:nav c:get /:new z:back".to_string()
        }
    });
    frame.render_widget(
        Paragraph::new(status_bar_text(app, status))
            .style(Style::default().bg(theme.status_bg).fg(theme.status_fg)),
        footer_area,
    );
}

fn draw_upload(frame: &mut Frame, app: &App, area: Rect) {
    let theme = app.theme();
    let [header_area, body_area, footer_area] = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .areas(area);

    frame.render_widget(
        Paragraph::new(Span::styled(
            " Wi-Fi Upload Portal ",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        )),
        header_area,
    );

    let url = app
        .upload_server
        .as_ref()
        .map_or("(stopped)", |s| s.url.as_str());
    let mut lines = vec![
        Line::from(Span::styled(
            "Open in your browser:",
            Style::default().fg(theme.muted),
        )),
        Line::from(Span::styled(
            url,
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
    ];
    if app.upload_log.is_empty() {
        lines.push(Line::from(Span::styled(
            "Waiting for .epub / .md / .txt uploads...",
            Style::default().fg(theme.muted),
        )));
    } else {
        for ev in app.upload_log.iter().rev().take(6) {
            lines.push(Line::from(Span::styled(
                ev.as_str(),
                Style::default().fg(theme.fg),
            )));
        }
    }

    frame.render_widget(
        Paragraph::new(lines).alignment(Alignment::Center),
        body_area,
    );

    frame.render_widget(
        Paragraph::new(status_bar_text(
            app,
            " z / Esc / Enter : Stop portal & return".to_string(),
        ))
        .style(Style::default().bg(theme.status_bg).fg(theme.status_fg)),
        footer_area,
    );
}

fn draw_search(frame: &mut Frame, app: &App, area: Rect) {
    let theme = app.theme();
    let popup = centered_rect(94, 78, area);
    frame.render_widget(Clear, popup);

    let cursor = if app.search_typing { "_" } else { "" };
    let count_suffix = if app.search_truncated {
        format!(" ({}+)", app.search_matches.len())
    } else if !app.search_matches.is_empty() {
        format!(" ({})", app.search_matches.len())
    } else {
        String::new()
    };
    let bottom_hint = if app.search_typing {
        " Enter:browse ↑/↓:pick Esc:back "
    } else {
        " f/x:nav c:jump /:edit z:back "
    };

    let block = Block::default()
        .title(format!(" Search: {}{}{} ", app.search_query, cursor, count_suffix))
        .title_bottom(bottom_hint)
        .borders(ratatui::widgets::Borders::ALL)
        .style(Style::default().bg(theme.bg).fg(theme.accent));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let items: Vec<ListItem> = app
        .search_matches
        .iter()
        .map(|(pg, snippet)| {
            ListItem::new(Span::styled(
                format!("p{}: {}", pg + 1, snippet),
                Style::default().fg(theme.fg),
            ))
        })
        .collect();

    let list = List::new(items).highlight_style(
        Style::default()
            .bg(theme.status_bg)
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD),
    );
    if app.search_matches.is_empty() {
        let hint = if app.search_query.trim().len() < 2 {
            "Type 2+ chars to search"
        } else {
            "No matches"
        };
        frame.render_widget(
            Paragraph::new(hint)
                .style(Style::default().fg(theme.muted))
                .alignment(Alignment::Center),
            inner,
        );
    } else {
        let mut state = ListState::default();
        state.select(Some(app.search_selected));
        frame.render_stateful_widget(list, inner, &mut state);
    }
}

fn draw_help(frame: &mut Frame, app: &mut App, area: Rect) {
    let theme = app.theme();
    let popup = centered_rect(94, 88, area);
    frame.render_widget(Clear, popup);

    let help_lines = vec![
        Line::from(Span::styled(
            "Reader",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(" c/x/Space/→/↓ : Next page"),
        Line::from(" z/f/←/↑       : Prev page"),
        Line::from(" Enter / o     : Reader Quick Menu"),
        Line::from(" Backspace     : Jump back (history)"),
        Line::from(" :             : Go to page or %"),
        Line::from(" t / 4         : Table of Contents"),
        Line::from(" [ / ]         : Prev / Next chapter"),
        Line::from(" g/G/Home/End  : First / Last page"),
        Line::from(" m/5 / b       : Toggle / Manage marks"),
        Line::from(" N             : Add quick note"),
        Line::from(" / / 6         : Search in book"),
        Line::from(" r / 7         : RSVP speed-read"),
        Line::from(" v             : Cycle color theme"),
        Line::from(" M / P / H     : Margins / Paras / Zen"),
        Line::from(" l             : Open Library"),
        Line::from(Span::styled(
            "Library & Online",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(" f/x           : Move selection"),
        Line::from(" c/Enter/4     : Open / Download book"),
        Line::from(" g / 5         : Online catalog (SE/PG)"),
        Line::from(" u             : Wi-Fi upload portal"),
        Line::from(" s             : Sort Recent / A-Z"),
        Line::from(" d / 6         : Delete book"),
        Line::from(" v / 7         : Cycle color theme"),
        Line::from(" R             : Refresh library"),
        Line::from(" ? / 8         : Commands help"),
        Line::from(Span::styled(
            "RSVP & General",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(" Space         : Pause / Resume RSVP"),
        Line::from(" f/x or +/-    : RSVP WPM (+/- 20)"),
        Line::from(" z / c         : RSVP skip -/+10 words"),
        Line::from(" z / Esc       : Back out of overlay"),
        Line::from(" Hold Esc (3s) : Save & Quit"),
        Line::from(" Q / Ctrl-C    : Save & Quit now"),
    ];

    let max_scroll = help_lines
        .len()
        .saturating_sub(popup.height.saturating_sub(2) as usize);
    app.help_scroll = app.help_scroll.min(max_scroll);
    let scroll = app.help_scroll as u16;

    let widget = Paragraph::new(help_lines)
        .scroll((scroll, 0))
        .block(
            Block::default()
                .title(" Commands ")
                .title_bottom(" f/x:scroll z/?/Esc:close ")
                .borders(ratatui::widgets::Borders::ALL)
                .style(Style::default().bg(theme.bg).fg(theme.fg)),
        );
    frame.render_widget(widget, popup);
}

fn draw_rsvp(frame: &mut Frame, app: &App, area: Rect) {
    let theme = app.theme();
    let [_, top_guide, word_area, bot_guide, _, footer_area] = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .areas(area);

    let word = app
        .rsvp_words
        .get(app.rsvp_idx)
        .map_or("", |(w, _, _, _)| w.as_str());

    let chars: Vec<char> = word.chars().collect();
    let orp = match chars.len() {
        0..=1 => 0,
        2..=5 => 1,
        6..=9 => 2,
        10..=13 => 3,
        _ => 4,
    };

    let prefix: String = chars
        .get(..orp.min(chars.len()))
        .unwrap_or_default()
        .iter()
        .collect();
    let focus: String = chars
        .get(orp)
        .map_or_else(String::new, std::string::ToString::to_string);
    let suffix: String = chars
        .get(orp.saturating_add(1)..)
        .unwrap_or_default()
        .iter()
        .collect();

    // Pin the ORP focal character to a fixed horizontal column so eyes never jump.
    let pivot_col = ((word_area.width as usize) * 2 / 5).max(4);
    let prefix_w = UnicodeWidthStr::width(prefix.as_str());
    let left_pad = pivot_col.saturating_sub(prefix_w);

    let guide_pad = " ".repeat(pivot_col);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            format!("{guide_pad}▼"),
            Style::default().fg(theme.muted),
        ))),
        top_guide,
    );

    let line = Line::from(vec![
        Span::raw(" ".repeat(left_pad)),
        Span::styled(prefix, Style::default().fg(theme.fg)),
        Span::styled(
            focus,
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(suffix, Style::default().fg(theme.fg)),
    ]);
    frame.render_widget(Paragraph::new(line), word_area);

    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            format!("{guide_pad}▲"),
            Style::default().fg(theme.muted),
        ))),
        bot_guide,
    );

    let state_label = if app.rsvp_playing { "PLAY" } else { "PAUSE" };
    let default_status = format!(
        " RSVP[{state_label}] {}WPM f/x:wpm z/c:±10 Spc:play r:exit",
        app.config.wpm
    );
    frame.render_widget(
        Paragraph::new(status_bar_text(app, default_status))
            .style(Style::default().bg(theme.status_bg).fg(theme.status_fg)),
        footer_area,
    );
}

fn centered_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let [_, v_mid, _] = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .areas(area);

    let [_, center, _] = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .areas(v_mid);
    center
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{Book, Chapter, Paragraph};
    use crate::config::Config;
    use crate::state::AppState;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;
    use std::path::PathBuf;

    #[test]
    fn render_all_screens_across_tiny_cardputer_and_desktop_sizes() {
        let mut app = App::new_in_memory(Config::default(), AppState::default());
        app.book = Some(Book {
            title: "日本語テスト — Poe's Complete Works 📖".to_string(),
            path: PathBuf::from("/tmp/zread_ui_test.epub"),
            chapters: vec![Chapter {
                title: "Chapter 1".to_string(),
                paragraphs: vec![
                    Paragraph::new(ParaKind::Heading, "The Raven"),
                    Paragraph::new(ParaKind::Verse, "Once upon a midnight\nWhile I pondered"),
                    Paragraph::new(ParaKind::Quote, "Nevermore"),
                    Paragraph::new(ParaKind::ListItem, "First item"),
                    Paragraph::body("Regular body paragraph with enough text to wrap."),
                ],
            }],
        });
        app.rsvp_words = vec![("supercalifragilistic".to_string(), 0, 0, 0)];
        app.search_query = "never".to_string();
        app.search_matches = vec![(0, "Nevermore".to_string())];

        let modes = [
            ScreenMode::Library,
            ScreenMode::Reader,
            ScreenMode::QuickMenu,
            ScreenMode::Toc,
            ScreenMode::Bookmarks,
            ScreenMode::Goto,
            ScreenMode::Note,
            ScreenMode::Search,
            ScreenMode::Catalog,
            ScreenMode::Upload,
            ScreenMode::Help,
            ScreenMode::Rsvp,
        ];

        for (w, h) in [(12u16, 6u16), (40, 10), (40, 14), (100, 30)] {
            app.ensure_layout(w, h);
            let backend = TestBackend::new(w, h);
            if let Ok(mut term) = Terminal::new(backend) {
                for &mode in &modes {
                    app.mode = mode;
                    app.help_scroll = 999; // verify draw_help clamps without panic
                    assert!(term.draw(|f| draw(f, &mut app)).is_ok());
                }
                // Also render Zen mode with active toast
                app.config.zen_mode = true;
                app.mode = ScreenMode::Reader;
                app.set_toast("Bookmarked!");
                assert!(term.draw(|f| draw(f, &mut app)).is_ok());
                app.config.zen_mode = false;
            }
        }
    }
}
