use crate::app::{App, ScreenMode};
use crate::bigfont;
use crate::book::{ParaKind, SpanStyle};
use crate::layout::PageLine;
use crate::theme::Theme;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, List, ListItem, ListState, Paragraph, Wrap};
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
        ScreenMode::Footnotes => {
            draw_reader(frame, app, area);
            draw_footnotes(frame, app, area);
        }
        ScreenMode::Goto => {
            draw_reader(frame, app, area);
            draw_goto(frame, app, area);
        }
        ScreenMode::Note => {
            draw_reader(frame, app, area);
            draw_note(frame, app, area);
        }
        ScreenMode::NotesView => {
            draw_reader(frame, app, area);
            draw_notes_view(frame, app, area);
        }
        ScreenMode::Dict => {
            draw_reader(frame, app, area);
            draw_dict(frame, app, area);
        }
        ScreenMode::Stats => {
            if app.stats_return_mode == ScreenMode::Library {
                draw_library(frame, app, area);
            } else {
                draw_reader(frame, app, area);
            }
            draw_stats(frame, app, area);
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
    if let Some(rem) = app.esc_hold_remaining_secs()
        && rem > 0
            && app
                .esc_hold_start
                .is_some_and(|s| s.elapsed().as_millis() > 350)
        {
            return format!(" Hold ESC to quit ({rem}s)...");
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

    let header_line = if app.lib_filtering || !app.lib_filter.is_empty() {
        let cursor = if app.lib_filtering { "_" } else { "" };
        Line::from(vec![
            Span::styled(
                " Filter: ",
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{}{}", app.lib_filter, cursor),
                Style::default().fg(theme.fg),
            ),
            Span::styled(
                format!(" ({})", app.library.len()),
                Style::default().fg(theme.muted),
            ),
        ])
    } else {
        let sort_tag = if app.config.sort_by_recent {
            "Recent"
        } else {
            "A-Z"
        };
        let sub = app
            .lib_subdir
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .map_or_else(String::new, |s| format!("/{s}"));
        Line::from(vec![
            Span::styled(
                format!(" zread{sub} "),
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("· {} · {sort_tag} · {}p", app.library.len(), app.state.pages_read),
                Style::default().fg(theme.muted),
            ),
        ])
    };
    frame.render_widget(Paragraph::new(header_line), header_area);

    if app.library.is_empty() {
        let msg = if app.lib_filter.is_empty() {
            "No books here\nPress g (online) or u (Wi-Fi upload)"
        } else {
            "No matching books (Esc to clear filter)"
        };
        let empty = Paragraph::new(msg)
            .style(Style::default().fg(theme.muted))
            .alignment(Alignment::Center);
        frame.render_widget(empty, body_area);
    } else {
        let avail_w = body_area.width as usize;
        let items: Vec<ListItem> = app
            .library
            .iter()
            .map(|entry| {
                let mark = if entry.is_dir {
                    "/"
                } else if entry.finished {
                    "✓"
                } else if entry.protected {
                    "!"
                } else if entry.pct.is_some() {
                    "*"
                } else {
                    " "
                };
                let right_tag = if entry.is_dir {
                    String::new()
                } else if entry.finished {
                    " DONE".to_string()
                } else {
                    entry.pct.map_or_else(String::new, |p| format!(" {p:>3}%"))
                };
                let prefix = format!("{mark}[{}] ", entry.ext);
                let label_raw = if !entry.author.is_empty() && !entry.is_dir && avail_w >= 44 {
                    format!("{} - {}", entry.name, entry.author)
                } else {
                    entry.name.clone()
                };
                let name_max = avail_w
                    .saturating_sub(UnicodeWidthStr::width(prefix.as_str()) + right_tag.len() + 2);
                let display_name = truncate_with_ellipsis(&label_raw, name_max);
                let mut spans = vec![
                    Span::styled(
                        prefix,
                        Style::default().fg(if entry.is_dir {
                            theme.accent
                        } else {
                            theme.muted
                        }),
                    ),
                    Span::styled(display_name, Style::default().fg(theme.fg)),
                ];
                if !right_tag.is_empty() {
                    spans.push(Span::styled(right_tag, Style::default().fg(theme.accent)));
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

    let default_status = if app.lib_filtering {
        " Type to filter · Enter:done · Esc:clear".to_string()
    } else if area.width >= 44 {
        " c:open /:find g:get u:web i:stats ?:help".to_string()
    } else {
        " c:open /:find g:get u:web ?:help".to_string()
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
            let base = match l.kind {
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
            if l.spans.is_empty() {
                return Line::from(Span::styled(l.text.as_str(), base));
            }
            let spans: Vec<Span> = l
                .spans
                .iter()
                .map(|s| {
                    let st = match s.style {
                        SpanStyle::Normal => base,
                        SpanStyle::Italic => base.add_modifier(Modifier::ITALIC),
                        SpanStyle::Bold => base.add_modifier(Modifier::BOLD),
                        SpanStyle::BoldItalic => {
                            base.add_modifier(Modifier::BOLD | Modifier::ITALIC)
                        }
                    };
                    Span::styled(s.text.as_str(), st)
                })
                .collect();
            Line::from(spans)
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
        if let Some(pag) = &app.paginated
            && let Some(page) = pag.pages.get(app.current_page) {
                render_page_lines(frame, &page.lines, theme, text_area);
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

    if let (Some(book), Some(pag)) = (&app.book, &app.paginated)
        && let Some(page) = pag.pages.get(app.current_page) {
            let total_pages = pag.pages.len().max(1);
            let pct = app.current_pct();
            let bm_mark = if app.is_current_page_bookmarked() {
                "★ "
            } else {
                ""
            };
            let fn_mark = if app.current_page_footnotes().is_empty() {
                ""
            } else {
                "[fn] "
            };
            let right_label = format!(" {fn_mark}{bm_mark}{pct}% ");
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

            let default_status = if app.auto_turn_active {
                if app.auto_turn_paused {
                    format!(
                        " [AUTO PAUSED] {}/{} · Spc:go +/-:{}s A:off",
                        app.current_page + 1,
                        total_pages,
                        app.config.auto_turn_secs
                    )
                } else {
                    format!(
                        " [AUTO {}s] {}/{} · Spc:pause +/-:spd A:off",
                        app.auto_turn_remaining_secs(),
                        app.current_page + 1,
                        total_pages
                    )
                }
            } else {
                let ch_num = page.start_chapter + 1;
                let ch_min = app.chapter_minutes_left();
                let info = if footer_area.width >= 52 {
                    format!(
                        "Ch{} (~{}m) {}/{} Ent:menu ?:help",
                        ch_num,
                        ch_min,
                        app.current_page + 1,
                        total_pages
                    )
                } else if footer_area.width >= 44 {
                    format!(
                        "Ch{} {}/{} ~{}m Ent:menu",
                        ch_num,
                        app.current_page + 1,
                        total_pages,
                        ch_min
                    )
                } else {
                    format!(
                        "Ch{} {}/{} ~{}m",
                        ch_num,
                        app.current_page + 1,
                        total_pages,
                        ch_min
                    )
                };
                let info_w = UnicodeWidthStr::width(info.as_str());
                let bar_w = (footer_area.width as usize).saturating_sub(info_w + 3);
                if bar_w >= 5 {
                    let filled = ((app.current_page + 1) * bar_w) / total_pages;
                    let bar = format!(
                        "{}{}",
                        "━".repeat(filled),
                        "─".repeat(bar_w.saturating_sub(filled))
                    );
                    format!(" {bar} {info}")
                } else {
                    format!(" {info}")
                }
            };
            let footer = Paragraph::new(status_bar_text(app, default_status))
                .style(Style::default().bg(theme.status_bg).fg(theme.status_fg));
            frame.render_widget(footer, footer_area);
        }
}

fn draw_quick_menu(frame: &mut Frame, app: &App, area: Rect) {
    let theme = app.theme();
    let popup = centered_rect(88, 88, area);
    frame.render_widget(Clear, popup);

    let bm_count = app
        .book
        .as_ref()
        .map_or(0, |b| app.state.get_bookmarks(&b.path).len());
    let fn_count = app.current_page_footnotes().len();
    let bm_action = if app.is_current_page_bookmarked() {
        "Remove Bookmark"
    } else {
        "Add Bookmark"
    };
    let auto_label = if app.auto_turn_active {
        format!("Auto-Turn: ON ({}s)", app.config.auto_turn_secs)
    } else {
        format!("Auto-Turn: Off ({}s)", app.config.auto_turn_secs)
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
        format!("Footnotes ({fn_count})"),
        "Go to Page / %".to_string(),
        "Search in Book".to_string(),
        "Dictionary Lookup".to_string(),
        "Add Quick Note".to_string(),
        "View Book Notes".to_string(),
        format!("RSVP Speed-Read ({} WPM)", app.config.wpm),
        auto_label,
        "Reading Stats".to_string(),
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

fn draw_footnotes(frame: &mut Frame, app: &mut App, area: Rect) {
    let theme = app.theme();
    let popup = centered_rect(92, 72, area);
    frame.render_widget(Clear, popup);

    let fns = app.current_page_footnotes();
    let mut lines: Vec<Line> = Vec::new();
    for (idx, (id, txt)) in fns.iter().enumerate() {
        lines.push(Line::from(Span::styled(
            format!("[{}] ({id})", idx + 1),
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        )));
        lines.push(Line::from(Span::styled(
            txt.as_str(),
            Style::default().fg(theme.fg),
        )));
        lines.push(Line::from(""));
    }
    let max_scroll = lines
        .len()
        .saturating_sub(popup.height.saturating_sub(2) as usize);
    app.fn_scroll = app.fn_scroll.min(max_scroll);

    let widget = Paragraph::new(lines)
        .wrap(Wrap { trim: true })
        .scroll((app.fn_scroll as u16, 0))
        .block(
            Block::default()
                .title(" Footnotes ")
                .title_bottom(" f/x:scroll z/F:close ")
                .borders(ratatui::widgets::Borders::ALL)
                .style(Style::default().bg(theme.bg).fg(theme.accent)),
        );
    frame.render_widget(widget, popup);
}

fn draw_notes_view(frame: &mut Frame, app: &App, area: Rect) {
    let theme = app.theme();
    let popup = centered_rect(94, 82, area);
    frame.render_widget(Clear, popup);

    let block = Block::default()
        .title(" Book Notes ")
        .title_bottom(" f/x:nav n:add d:del z:back ")
        .borders(ratatui::widgets::Borders::ALL)
        .style(Style::default().bg(theme.bg).fg(theme.accent));

    if app.notes_lines.is_empty() {
        let empty = Paragraph::new("No notes for this book yet.\nPress 'n' to add one.")
            .block(block)
            .style(Style::default().fg(theme.muted))
            .alignment(Alignment::Center);
        frame.render_widget(empty, popup);
        return;
    }

    let max_w = (popup.width as usize).saturating_sub(4);
    let items: Vec<ListItem> = app
        .notes_lines
        .iter()
        .map(|l| {
            ListItem::new(Span::styled(
                truncate_with_ellipsis(l, max_w),
                Style::default().fg(theme.fg),
            ))
        })
        .collect();
    let list = List::new(items).block(block).highlight_style(
        Style::default()
            .bg(theme.status_bg)
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD),
    );
    let mut state = ListState::default();
    state.select(Some(app.notes_selected));
    frame.render_stateful_widget(list, popup, &mut state);
}

fn draw_dict(frame: &mut Frame, app: &App, area: Rect) {
    let theme = app.theme();
    let popup = centered_rect(94, 82, area);
    frame.render_widget(Clear, popup);

    if app.dict_busy {
        let widget = Paragraph::new("Looking up definition...\n(Esc to cancel)")
            .alignment(Alignment::Center)
            .block(
                Block::default()
                    .title(" Dictionary ")
                    .borders(ratatui::widgets::Borders::ALL)
                    .style(Style::default().bg(theme.bg).fg(theme.accent)),
            )
            .style(Style::default().fg(theme.accent));
        frame.render_widget(widget, popup);
        return;
    }

    if let Some(res) = &app.dict_result {
        let lines = match res {
            Ok(entry) => {
                let mut v = vec![Line::from(vec![
                    Span::styled(
                        &entry.word,
                        Style::default()
                            .fg(theme.accent)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!(" {} [{}]", entry.phonetic, entry.source),
                        Style::default().fg(theme.muted),
                    ),
                ])];
                for (i, d) in entry.definitions.iter().enumerate() {
                    v.push(Line::from(Span::styled(
                        format!("{}. {d}", i + 1),
                        Style::default().fg(theme.fg),
                    )));
                }
                v
            }
            Err(e) => vec![Line::from(Span::styled(
                e.as_str(),
                Style::default().fg(theme.muted),
            ))],
        };
        let widget = Paragraph::new(lines).wrap(Wrap { trim: true }).block(
            Block::default()
                .title(" Definition ")
                .title_bottom(" z/Enter:back ")
                .borders(ratatui::widgets::Borders::ALL)
                .style(Style::default().bg(theme.bg).fg(theme.accent)),
        );
        frame.render_widget(widget, popup);
        return;
    }

    if app.dict_typing {
        let widget = Paragraph::new(format!("{}_", app.dict_query))
            .alignment(Alignment::Center)
            .block(
                Block::default()
                    .title(" Lookup Word ")
                    .title_bottom(" Enter:define Esc:back ")
                    .borders(ratatui::widgets::Borders::ALL)
                    .style(Style::default().bg(theme.bg).fg(theme.accent)),
            )
            .style(Style::default().fg(theme.fg));
        frame.render_widget(widget, popup);
        return;
    }

    let items: Vec<ListItem> = app
        .dict_words
        .iter()
        .map(|w| ListItem::new(Span::styled(w.as_str(), Style::default().fg(theme.fg))))
        .collect();
    let list = List::new(items)
        .block(
            Block::default()
                .title(" Pick Word (Page) ")
                .title_bottom(" f/x:pick c:def /:type z:back ")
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
    if !app.dict_words.is_empty() {
        state.select(Some(app.dict_selected));
    }
    frame.render_stateful_widget(list, popup, &mut state);
}

fn format_duration_mins(total_secs: u64) -> String {
    let mins = total_secs / 60;
    if mins >= 60 {
        format!("{}h {}m", mins / 60, mins % 60)
    } else if mins > 0 {
        format!("{mins}m")
    } else {
        format!("{total_secs}s")
    }
}

fn draw_stats(frame: &mut Frame, app: &App, area: Rect) {
    let theme = app.theme();
    let popup = centered_rect(90, 82, area);
    frame.render_widget(Clear, popup);

    let st = &app.state.stats;
    let mut lines = vec![
        Line::from(Span::styled(
            format!(
                "Streak: {} day(s) · Finished: {} book(s)",
                st.streak_days,
                app.state.finished.len()
            ),
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(format!(
            "Today: {}p · {}",
            st.today_pages,
            format_duration_mins(st.today_secs)
        )),
        Line::from(format!(
            "All-time: {}p · {}",
            app.state.pages_read,
            format_duration_mins(st.total_reading_secs)
        )),
    ];

    if let (Some(book), Some(pag)) = (&app.book, &app.paginated) {
        let ch_m = app.chapter_minutes_left();
        let bk_m = app.book_minutes_left();
        let bk_eta = if bk_m >= 60 {
            format!("{}h {}m", bk_m / 60, bk_m % 60)
        } else {
            format!("{bk_m}m")
        };
        lines.push(Line::from(""));
        let title_with_author = if book.author.is_empty() {
            book.title.clone()
        } else {
            format!("{} — {}", book.title, book.author)
        };
        lines.push(Line::from(Span::styled(
            truncate_with_ellipsis(&title_with_author, popup.width.saturating_sub(4) as usize),
            Style::default().fg(theme.accent),
        )));
        lines.push(Line::from(format!(
            "Page {}/{} ({}%) · {}p left in ch",
            app.current_page + 1,
            pag.pages.len().max(1),
            app.current_pct(),
            app.chapter_pages_remaining()
        )));
        lines.push(Line::from(format!(
            "Est. left @ {} WPM: ~{ch_m}m ch · ~{bk_eta} book",
            app.config.wpm
        )));
    }

    let widget = Paragraph::new(lines)
        .wrap(Wrap { trim: true })
        .block(
            Block::default()
                .title(" Reading Stats ")
                .title_bottom(" z/i/Enter:close ")
                .borders(ratatui::widgets::Borders::ALL)
                .style(Style::default().bg(theme.bg).fg(theme.fg)),
        );
    frame.render_widget(widget, popup);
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
                .title_bottom(" Enter:jump z/Esc:cancel ")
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
        .wrap(Wrap { trim: false })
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

    let list = List::new(items).block(block).highlight_style(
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
    let url = app
        .upload_server
        .as_ref()
        .map_or("(stopped)", |s| s.url.as_str());
    let local_url = app
        .upload_server
        .as_ref()
        .and_then(|s| s.local_url.as_deref());
    let qr_fits = app
        .upload_qr
        .as_ref()
        .is_some_and(|qr| usize::from(area.height) >= qr.size.div_ceil(2));

    // Compact QR view adapts vertical quiet zone to terminal height:
    // >= (size+2)/2 rows -> full quiet zone (12 rows for V1),
    // == size.div_ceil(2) rows -> compact 11-row QR (all 21 modules intact),
    // < size.div_ceil(2) rows -> fall back cleanly to URL + Upload Log.
    if app.upload_show_qr && qr_fits
        && let Some(qr) = &app.upload_qr {
            let full_rows = (qr.size + 2).div_ceil(2);
            let h = usize::from(area.height);
            let quiet_y = usize::from(h >= full_rows);
            let rendered = qr.to_half_block_lines_with_quiet(quiet_y);
            let qr_w = rendered.first().map_or(23, |l| l.chars().count()) as u16;
            let qr_lines: Vec<Line> = rendered
                .iter()
                .map(|r| {
                    Line::from(Span::styled(
                        r.as_str(),
                        Style::default()
                            .fg(ratatui::style::Color::White)
                            .bg(ratatui::style::Color::Black),
                    ))
                })
                .collect();

            if area.width >= qr_w + 13 {
                let [left, right] = Layout::default()
                    .direction(Direction::Horizontal)
                    .constraints([Constraint::Length(qr_w + 1), Constraint::Min(12)])
                    .areas(area);
                frame.render_widget(Paragraph::new(qr_lines), left);

                let mut info = vec![
                    Line::from(Span::styled(
                        "Wi-Fi Portal",
                        Style::default()
                            .fg(theme.accent)
                            .add_modifier(Modifier::BOLD),
                    )),
                    Line::from(Span::styled(url, Style::default().fg(theme.fg))),
                ];
                if let Some(lurl) = local_url {
                    info.push(Line::from(Span::styled(
                        lurl,
                        Style::default().fg(theme.muted),
                    )));
                }
                info.push(Line::from(""));
                info.push(Line::from(Span::styled(
                    "Spc:log z:stop",
                    Style::default().fg(theme.muted),
                )));
                for ev in app.upload_log.iter().rev().take(4) {
                    info.push(Line::from(Span::styled(
                        ev.as_str(),
                        Style::default().fg(theme.accent),
                    )));
                }
                frame.render_widget(Paragraph::new(info).wrap(Wrap { trim: true }), right);
            } else {
                frame.render_widget(Paragraph::new(qr_lines).alignment(Alignment::Center), area);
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

    frame.render_widget(
        Paragraph::new(Span::styled(
            " Wi-Fi Upload & Settings Portal ",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        )),
        header_area,
    );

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
    ];
    if let Some(lurl) = local_url {
        lines.push(Line::from(Span::styled(
            lurl,
            Style::default().fg(theme.fg),
        )));
    }
    lines.push(Line::from(""));
    if app.upload_log.is_empty() {
        lines.push(Line::from(Span::styled(
            "Upload books, download notes, or edit settings.",
            Style::default().fg(theme.muted),
        )));
    } else {
        for ev in app.upload_log.iter().rev().take(4) {
            lines.push(Line::from(Span::styled(
                ev.as_str(),
                Style::default().fg(theme.fg),
            )));
        }
    }

    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: true })
            .alignment(Alignment::Center),
        body_area,
    );

    let footer_hint = if qr_fits {
        " Spc:QR/log · z/Esc/Enter:stop portal".to_string()
    } else {
        " z / Esc / Enter : Stop portal & return".to_string()
    };
    frame.render_widget(
        Paragraph::new(status_bar_text(app, footer_hint))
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
        Line::from(" F             : View page footnotes"),
        Line::from(" D             : Dictionary lookup"),
        Line::from(" A             : Toggle Auto-Page-Turn"),
        Line::from(" N             : Add quick note"),
        Line::from(" i             : Reading stats & ETA"),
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
        Line::from(" c/Enter/4     : Open book / folder"),
        Line::from(" /             : Filter library live"),
        Line::from(" g / 5         : Online catalog (SE/PG)"),
        Line::from(" u             : Wi-Fi portal + QR code"),
        Line::from(" F / h         : Mark done / Hide done"),
        Line::from(" i             : Reading stats"),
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
        Line::from(" z / c         : RSVP ±sentence (±1 paused)"),
        Line::from(" [ / ]         : RSVP ±paragraph"),
        Line::from(" s             : RSVP size (S/M/L)"),
        Line::from(" z / Esc       : Back out of overlay"),
        Line::from(" Hold Esc / Q  : Save & Quit"),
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

/// Optimal Recognition Point: index of the character the eye should fixate on.
/// Optimal Recognition Point for an alphanumeric word of length `len`.
fn rsvp_orp(len: usize) -> usize {
    match len {
        0..=1 => 0,
        2..=5 => 1,
        6..=9 => 2,
        10..=13 => 3,
        _ => 4,
    }
}

/// Char index of the ORP character within `word`, ignoring leading/trailing punctuation.
fn rsvp_orp_index(word: &str) -> usize {
    let mut first_alnum: Option<usize> = None;
    let mut last_alnum = 0usize;
    let mut len = 0usize;
    for (idx, ch) in word.chars().enumerate() {
        len = idx + 1;
        if ch.is_alphanumeric() {
            if first_alnum.is_none() {
                first_alnum = Some(idx);
            }
            last_alnum = idx;
        }
    }
    if let Some(start) = first_alnum {
        start + rsvp_orp(last_alnum - start + 1)
    } else {
        rsvp_orp(len)
    }
}

fn rsvp_pivot_col(width: u16) -> usize {
    let w = usize::from(width);
    (w * 2 / 5).min(w.saturating_sub(1))
}

fn draw_rsvp_rail(
    frame: &mut Frame,
    area: Rect,
    pivot_col: usize,
    progress_cols: Option<usize>,
    marker: char,
    theme: &Theme,
) {
    let width = usize::from(area.width);
    if width == 0 || area.height == 0 {
        return;
    }
    let pivot = pivot_col.min(width - 1);
    let fill = progress_cols.unwrap_or(0).min(width);
    let filled_style = Style::default().fg(theme.muted);
    let empty_style = Style::default().fg(theme.muted).add_modifier(Modifier::DIM);
    let marker_style = Style::default()
        .fg(theme.accent)
        .add_modifier(Modifier::BOLD);

    let mut spans = Vec::with_capacity(5);
    let left_fill = fill.min(pivot);
    let left_empty = pivot - left_fill;
    if left_fill > 0 {
        spans.push(Span::styled("━".repeat(left_fill), filled_style));
    }
    if left_empty > 0 {
        spans.push(Span::styled("─".repeat(left_empty), empty_style));
    }
    spans.push(Span::styled(marker.to_string(), marker_style));

    let after = pivot + 1;
    let right_fill = fill.saturating_sub(after);
    let right_empty = width.saturating_sub(after + right_fill);
    if right_fill > 0 {
        spans.push(Span::styled("━".repeat(right_fill), filled_style));
    }
    if right_empty > 0 {
        spans.push(Span::styled("─".repeat(right_empty), empty_style));
    }

    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn draw_rsvp_header(frame: &mut Frame, app: &App, pct: usize, area: Rect) {
    let width = usize::from(area.width);
    if width < 10 || area.height == 0 {
        return;
    }
    let theme = app.theme();
    let total = app.rsvp_words.len();
    let remaining = total.saturating_sub(app.rsvp_idx + 1);
    let wpm = usize::from(app.config.wpm.max(60));
    let rem_mins = remaining.div_ceil(wpm);
    let eta = if remaining == 0 {
        "0m".to_string()
    } else if rem_mins >= 60 {
        format!("{}h{:02}m", rem_mins / 60, rem_mins % 60)
    } else {
        format!("{rem_mins}m")
    };
    let right = format!("{pct}% · {eta}");
    let right_w = UnicodeWidthStr::width(right.as_str());

    let ch_idx = app
        .rsvp_words
        .get(app.rsvp_idx)
        .map_or(0, |&(_, ch, _, _)| ch);
    let left_raw = if let Some(book) = &app.book {
        let ch_count = book.chapters.len().max(1);
        let ch_title = book.chapters.get(ch_idx).map_or("", |c| c.title.trim());
        if ch_title.is_empty() {
            format!("Ch {}/{ch_count}", ch_idx + 1)
        } else {
            format!("Ch {}/{ch_count} · {ch_title}", ch_idx + 1)
        }
    } else {
        String::new()
    };

    let max_left = width.saturating_sub(right_w + 3);
    let left = truncate_with_ellipsis(&left_raw, max_left);
    let left_w = UnicodeWidthStr::width(left.as_str());
    let gap = width.saturating_sub(left_w + right_w + 2);
    let header = format!(" {left}{}{right} ", " ".repeat(gap));
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            header,
            Style::default().fg(theme.muted),
        ))),
        area,
    );
}

fn fit_left_tail(s: &str, max_width: usize) -> String {
    if UnicodeWidthStr::width(s) <= max_width {
        return s.to_string();
    }
    if max_width == 0 {
        return String::new();
    }
    if max_width == 1 {
        return "…".to_string();
    }
    let limit = max_width - 1;
    let mut rev_chars = Vec::new();
    let mut w = 0usize;
    for ch in s.chars().rev() {
        let cw = ch.width().unwrap_or(0);
        if w + cw > limit {
            break;
        }
        rev_chars.push(ch);
        w += cw;
    }
    let mut out = String::from("…");
    for ch in rev_chars.into_iter().rev() {
        out.push(ch);
    }
    out
}

fn fit_right_head(s: &str, max_width: usize) -> String {
    if UnicodeWidthStr::width(s) <= max_width {
        return s.to_string();
    }
    if max_width == 0 {
        return String::new();
    }
    if max_width == 1 {
        return "…".to_string();
    }
    let limit = max_width - 1;
    let mut out = String::new();
    let mut w = 0usize;
    for ch in s.chars() {
        let cw = ch.width().unwrap_or(0);
        if w + cw > limit {
            break;
        }
        out.push(ch);
        w += cw;
    }
    out.push('…');
    out
}

struct RsvpContextToken {
    text: String,
    para: usize,
    offset: usize,
    is_current: bool,
}

fn rsvp_context_window(app: &App) -> Option<(String, String, String)> {
    let &(_, cur_ch, _, _) = app.rsvp_words.get(app.rsvp_idx)?;
    let mut win_start = app.rsvp_idx;
    let left_limit = app.rsvp_idx.saturating_sub(36);
    while win_start > left_limit
        && app
            .rsvp_words
            .get(win_start - 1)
            .is_some_and(|&(_, ch, _, _)| ch == cur_ch)
    {
        win_start -= 1;
    }
    if let Some(&(_, _, start_para, start_off)) = app.rsvp_words.get(win_start) {
        while win_start > 0
            && app.rsvp_words.get(win_start - 1).is_some_and(|&(_, ch, p, o)| {
                ch == cur_ch && p == start_para && o == start_off
            })
        {
            win_start -= 1;
        }
    }

    let mut win_end = app.rsvp_idx;
    let right_limit = app
        .rsvp_words
        .len()
        .saturating_sub(1)
        .min(app.rsvp_idx + 36);
    while win_end < right_limit
        && app
            .rsvp_words
            .get(win_end + 1)
            .is_some_and(|&(_, ch, _, _)| ch == cur_ch)
    {
        win_end += 1;
    }
    if let Some(&(_, _, end_para, end_off)) = app.rsvp_words.get(win_end) {
        while app
            .rsvp_words
            .get(win_end + 1)
            .is_some_and(|&(_, ch, p, o)| ch == cur_ch && p == end_para && o == end_off)
        {
            win_end += 1;
        }
    }

    let mut tokens: Vec<RsvpContextToken> = Vec::new();
    for idx in win_start..=win_end {
        let Some((word, _, para, offset)) = app.rsvp_words.get(idx) else {
            continue;
        };
        let is_cur = idx == app.rsvp_idx;
        if let Some(last) = tokens.last_mut()
            && last.para == *para
            && last.offset == *offset
        {
            if !last.text.ends_with(['—', '–'])
                && let Some(stripped) = last.text.strip_suffix('-')
            {
                last.text = stripped.to_string();
            }
            last.text.push_str(word);
            last.is_current |= is_cur;
        } else {
            tokens.push(RsvpContextToken {
                text: word.clone(),
                para: *para,
                offset: *offset,
                is_current: is_cur,
            });
        }
    }

    let cur_pos = tokens.iter().position(|t| t.is_current)?;
    let cur_tok = tokens.get(cur_pos)?;
    let left_start = cur_pos.saturating_sub(12);
    let right_end = (cur_pos + 13).min(tokens.len());

    let mut before = String::new();
    for i in left_start..cur_pos {
        let Some(tok) = tokens.get(i) else { continue };
        if let Some(prev) = tokens.get(i.saturating_sub(1))
            && i > left_start
            && prev.para != tok.para
        {
            before.push_str(" ¶ ");
        } else if !before.is_empty() {
            before.push(' ');
        }
        before.push_str(&tok.text);
    }
    if let Some(prev) = cur_pos.checked_sub(1).and_then(|p| tokens.get(p))
        && !before.is_empty()
    {
        if prev.para == cur_tok.para {
            before.push(' ');
        } else {
            before.push_str(" ¶ ");
        }
    }

    let mut after = String::new();
    for i in (cur_pos + 1)..right_end {
        let Some(tok) = tokens.get(i) else { continue };
        let prev_para = if i == cur_pos + 1 {
            cur_tok.para
        } else {
            tokens.get(i - 1).map_or(tok.para, |p| p.para)
        };
        if prev_para == tok.para {
            after.push(' ');
        } else {
            after.push_str(" ¶ ");
        }
        after.push_str(&tok.text);
    }

    Some((before, cur_tok.text.clone(), after))
}

fn draw_rsvp_pause_context(frame: &mut Frame, app: &App, area: Rect) {
    let width = usize::from(area.width);
    if width < 6 || area.height == 0 {
        return;
    }
    let Some((before, cur, after)) = rsvp_context_window(app) else {
        return;
    };
    let theme = app.theme();
    let cur_w = UnicodeWidthStr::width(cur.as_str());
    if cur_w >= width {
        let shown = fit_right_head(&cur, width);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                shown,
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            )))
            .alignment(Alignment::Center),
            area,
        );
        return;
    }

    let rem = width - cur_w;
    let raw_before_w = UnicodeWidthStr::width(before.as_str());
    let raw_after_w = UnicodeWidthStr::width(after.as_str());
    let (left_budget, right_budget) = if raw_before_w + raw_after_w <= rem {
        (raw_before_w, raw_after_w)
    } else {
        let half = rem / 2;
        if raw_before_w < half {
            (raw_before_w, rem - raw_before_w)
        } else if raw_after_w < rem - half {
            (rem - raw_after_w, raw_after_w)
        } else {
            (half, rem - half)
        }
    };

    let left = fit_left_tail(&before, left_budget);
    let right = fit_right_head(&after, right_budget);
    let used = UnicodeWidthStr::width(left.as_str())
        + cur_w
        + UnicodeWidthStr::width(right.as_str());
    let outer_pad = width.saturating_sub(used) / 2;

    let muted = Style::default().fg(theme.muted);
    let focus = Style::default()
        .fg(theme.accent)
        .add_modifier(Modifier::BOLD);
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::raw(" ".repeat(outer_pad)),
            Span::styled(left, muted),
            Span::styled(cur, focus),
            Span::styled(right, muted),
        ])),
        area,
    );
}

fn draw_rsvp(frame: &mut Frame, app: &App, area: Rect) {
    let theme = app.theme();
    let word = app
        .rsvp_words
        .get(app.rsvp_idx)
        .map_or("", |(w, _, _, _)| w.as_str());
    let orp = rsvp_orp_index(word);
    let pivot_col = rsvp_pivot_col(area.width);

    let font = bigfont::for_size(app.config.rsvp_font, area.height);
    let word_rows = font.map_or(1, bigfont::Font::cell_rows);
    let [top_pad, top_guide, word_area, bot_guide, bot_pad, footer_area] = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(0),
            Constraint::Length(1),
            Constraint::Length(word_rows),
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .areas(area);

    let total = app.rsvp_words.len();
    let pct = if total <= 1 {
        100
    } else {
        (app.rsvp_idx * 100) / (total - 1)
    };
    let progress_cols = if total <= 1 {
        usize::from(area.width)
    } else {
        (app.rsvp_idx * usize::from(area.width)) / (total - 1)
    };

    if !app.rsvp_playing {
        if bot_pad.height >= 1 {
            if top_pad.height >= 1 {
                draw_rsvp_header(frame, app, pct, Rect { height: 1, ..top_pad });
            }
            draw_rsvp_pause_context(frame, app, Rect { height: 1, ..bot_pad });
        } else if top_pad.height >= 1 {
            draw_rsvp_pause_context(frame, app, Rect { height: 1, ..top_pad });
        }
    } else if top_pad.height >= 1 {
        draw_rsvp_header(frame, app, pct, Rect { height: 1, ..top_pad });
    }

    draw_rsvp_rail(frame, top_guide, pivot_col, Some(progress_cols), '▼', &theme);

    let rendered_big = font
        .is_some_and(|f| draw_rsvp_big_word(frame, app, f, word, orp, pivot_col, word_area));
    if !rendered_big {
        // Normal-size text: centered vertically within the word area.
        let mid = Rect {
            y: word_area.y + word_area.height / 2,
            height: word_area.height.min(1),
            ..word_area
        };
        draw_rsvp_small_word(frame, app, word, orp, pivot_col, mid);
    }

    draw_rsvp_rail(frame, bot_guide, pivot_col, None, '▲', &theme);

    let default_status = if app.rsvp_playing {
        format!(
            " [>] {}wpm {pct}% f/x:spd z/c:sent s:sz r:exit",
            app.config.wpm
        )
    } else {
        format!(
            " [||] {}wpm {pct}% z/c:±1 f/x:spd s:sz r:exit",
            app.config.wpm
        )
    };
    frame.render_widget(
        Paragraph::new(status_bar_text(app, default_status))
            .style(Style::default().bg(theme.status_bg).fg(theme.status_fg)),
        footer_area,
    );
}

/// Single-line RSVP word with the focus character aligned on `pivot_col`.
fn draw_rsvp_small_word(
    frame: &mut Frame,
    app: &App,
    word: &str,
    orp: usize,
    pivot_col: usize,
    area: Rect,
) {
    let theme = app.theme();
    let chars: Vec<char> = word.chars().collect();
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

    let prefix_w = UnicodeWidthStr::width(prefix.as_str());
    let total_w = prefix_w
        + UnicodeWidthStr::width(focus.as_str())
        + UnicodeWidthStr::width(suffix.as_str());
    let max_pad = usize::from(area.width).saturating_sub(total_w);
    let left_pad = pivot_col.saturating_sub(prefix_w).min(max_pad);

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
    frame.render_widget(Paragraph::new(line), area);
}

/// Horizontal placement of a big word, in sub-pixel columns.
/// Keeps the focus glyph centered on the fixed `pivot_col` reticle when the word fits there;
/// otherwise shifts the word just enough to fit. Returns `origin` or `None` if too wide.
fn rsvp_big_placement(
    raster: &bigfont::Raster,
    orp: usize,
    avail: usize,
    pivot_col: usize,
) -> Option<usize> {
    let total = raster.width();
    if total > avail {
        return None;
    }
    let (fx, fw) = raster.glyphs.get(orp).copied().unwrap_or((0, 0));
    let focus_center = fx + fw / 2;
    let pivot_sub = (pivot_col * 2 + 1).min(avail.saturating_sub(1));
    let origin = pivot_sub.saturating_sub(focus_center).min(avail - total);
    Some(origin)
}

/// Draw `word` in the big quadrant font. Returns `false` if the word can't be shown big
/// (unsupported characters or too wide).
fn draw_rsvp_big_word(
    frame: &mut Frame,
    app: &App,
    font: &bigfont::Font,
    word: &str,
    orp: usize,
    pivot_col: usize,
    area: Rect,
) -> bool {
    let theme = app.theme();
    let avail = usize::from(area.width) * 2;
    let Some(raster) = font.rasterize_fit(word, avail) else {
        return false;
    };
    let Some(origin) = rsvp_big_placement(&raster, orp, avail, pivot_col) else {
        return false;
    };

    let normal = Style::default().fg(theme.fg);
    let focus = Style::default().fg(theme.accent);
    let buf = frame.buffer_mut();
    for cy in 0..area.height {
        for cx in 0..area.width {
            let x0 = (usize::from(cx) * 2).checked_sub(origin);
            let x1 = (usize::from(cx) * 2 + 1).checked_sub(origin);
            let r0 = usize::from(cy) * 2;
            let bit = |x: Option<usize>, r: usize, b: u8| {
                if x.is_some_and(|x| raster.lit(x, r)) {
                    b
                } else {
                    0
                }
            };
            let ch = bigfont::quadrant(
                bit(x0, r0, bigfont::TL)
                    | bit(x1, r0, bigfont::TR)
                    | bit(x0, r0 + 1, bigfont::BL)
                    | bit(x1, r0 + 1, bigfont::BR),
            );
            if ch == ' ' {
                continue;
            }
            // GAP between glyphs guarantees a cell never mixes two glyphs.
            let owner = x0
                .and_then(|x| raster.owner(x))
                .or_else(|| x1.and_then(|x| raster.owner(x)));
            let style = if owner == Some(orp) { focus } else { normal };
            if let Some(cell) = buf.cell_mut((area.x + cx, area.y + cy)) {
                cell.set_char(ch).set_style(style);
            }
        }
    }
    true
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
    use crate::qr::QrCode;
    use crate::state::AppState;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;
    use std::collections::HashMap;
    use std::path::PathBuf;

    #[test]
    fn render_all_screens_across_tiny_cardputer_and_desktop_sizes() {
        let mut app = App::new_in_memory(Config::default(), AppState::default());
        let mut footnotes = HashMap::new();
        footnotes.insert("fn1".to_string(), "Footnote explanation text.".to_string());
        let mut first_para = Paragraph::new(ParaKind::Heading, "The Raven");
        first_para.footnotes = vec!["fn1".to_string()];
        app.book = Some(Book {
            title: "日本語テスト — Poe's Complete Works 📖".to_string(),
            author: "Edgar Allan Poe".to_string(),
            path: PathBuf::from("/tmp/zread_ui_test.epub"),
            chapters: vec![Chapter {
                title: "Chapter 1".to_string(),
                paragraphs: vec![
                    first_para,
                    Paragraph::new(ParaKind::Verse, "Once upon a midnight\nWhile I pondered"),
                    Paragraph::new(ParaKind::Quote, "Nevermore"),
                    Paragraph::new(ParaKind::ListItem, "First item"),
                    Paragraph::body("Regular body paragraph with enough text to wrap."),
                ],
            }],
            footnotes,
        });
        app.rsvp_words = vec![("supercalifragilistic".to_string(), 0, 0, 0)];
        app.search_query = "never".to_string();
        app.search_matches = vec![(0, "Nevermore".to_string())];
        app.dict_words = vec!["midnight".to_string(), "nevermore".to_string()];
        app.notes_lines = vec!["**Ch 1 (10%):** Great opening".to_string()];
        app.upload_qr = QrCode::encode("http://10.0.0.35:8080");

        let modes = [
            ScreenMode::Library,
            ScreenMode::Reader,
            ScreenMode::QuickMenu,
            ScreenMode::Toc,
            ScreenMode::Bookmarks,
            ScreenMode::Footnotes,
            ScreenMode::Goto,
            ScreenMode::Note,
            ScreenMode::NotesView,
            ScreenMode::Dict,
            ScreenMode::Stats,
            ScreenMode::Search,
            ScreenMode::Catalog,
            ScreenMode::Upload,
            ScreenMode::Help,
            ScreenMode::Rsvp,
        ];

        for (w, h) in [(12u16, 6u16), (40, 10), (40, 14), (100, 30)] {
            app.ensure_layout(w, h);
            let backend = TestBackend::new(w, h);
            let Ok(mut term) = Terminal::new(backend);
            for &mode in &modes {
                app.mode = mode;
                app.help_scroll = 999;
                assert!(term.draw(|f| draw(f, &mut app)).is_ok());
            }
            app.config.zen_mode = true;
            app.mode = ScreenMode::Reader;
            app.set_toast("Bookmarked!");
            assert!(term.draw(|f| draw(f, &mut app)).is_ok());
            app.config.zen_mode = false;
        }
    }

    #[test]
    fn rsvp_orp_ignores_leading_and_trailing_punctuation() {
        assert_eq!(rsvp_orp_index("\u{201C}I\u{201D}"), 1);
        assert_eq!(rsvp_orp_index("\u{201C}Nevermore.\u{201D}"), 3);
        assert_eq!(rsvp_orp_index("(a)"), 1);
        assert_eq!(rsvp_orp_index("\u{2014}the"), 2);
        assert_eq!(rsvp_orp_index("hello"), 1);
        assert_eq!(rsvp_orp_index("\u{2014}"), 0);
    }

    fn row_text(buf: &ratatui::buffer::Buffer, y: u16, width: u16) -> String {
        (0..width)
            .filter_map(|x| buf.cell((x, y)).map(ratatui::buffer::Cell::symbol))
            .collect()
    }

    #[test]
    fn rsvp_reticle_locked_and_pause_context_fits_45x10() {
        use crate::config::RsvpFont;

        let mut app = App::new_in_memory(Config::default(), AppState::default());
        app.mode = ScreenMode::Rsvp;
        app.rsvp_words = vec![
            ("Once".to_string(), 0, 0, 0),
            ("upon".to_string(), 0, 0, 5),
            ("supercalifragilistic".to_string(), 0, 0, 10),
            ("midnight".to_string(), 0, 0, 31),
        ];
        let pivot = rsvp_pivot_col(45);
        assert_eq!(pivot, 18);

        for font in [RsvpFont::Small, RsvpFont::Medium, RsvpFont::Large] {
            for &word_idx in &[0usize, 2usize] {
                for &playing in &[true, false] {
                    app.config.rsvp_font = font;
                    app.rsvp_idx = word_idx;
                    app.rsvp_playing = playing;
                    let backend = TestBackend::new(45, 10);
                    let Ok(mut term) = Terminal::new(backend);
                    assert!(term.draw(|f| draw(f, &mut app)).is_ok());

                    let buf = term.backend().buffer();
                    let top_rail_y = (0..10u16)
                        .find(|&y| row_text(buf, y, 45).contains('▼'));
                    let bot_rail_y = (0..10u16)
                        .find(|&y| row_text(buf, y, 45).contains('▲'));
                    assert!(top_rail_y.is_some());
                    assert!(bot_rail_y.is_some());
                    if let (Some(ty), Some(by)) = (top_rail_y, bot_rail_y) {
                        assert_eq!(
                            buf.cell((u16::try_from(pivot).unwrap_or(0), ty))
                                .map(ratatui::buffer::Cell::symbol),
                            Some("▼")
                        );
                        assert_eq!(
                            buf.cell((u16::try_from(pivot).unwrap_or(0), by))
                                .map(ratatui::buffer::Cell::symbol),
                            Some("▲")
                        );
                    }

                    let footer = row_text(buf, 9, 45);
                    assert!(
                        footer.contains("r:exit"),
                        "footer clipped for {font:?} playing={playing}: {footer:?}"
                    );

                    if !playing && word_idx == 2 {
                        let all_rows: String = (0..9u16)
                            .map(|y| row_text(buf, y, 45))
                            .collect::<Vec<_>>()
                            .join("\n");
                        assert!(
                            all_rows.contains("midnight") || all_rows.contains("upon"),
                            "missing pause context for {font:?}: {all_rows}"
                        );
                    }
                }
            }
        }
    }
}
