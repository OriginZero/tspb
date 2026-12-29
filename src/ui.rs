use crate::app::{ActiveLogSnapshot, App, Focus, LayoutMode, LogMenuItem, Mode};
use crate::model::{LogLevelFilter, PendingOp, RowKind, RunState, SpringConfigKind, View};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::prelude::*;
use ratatui::widgets::{
    Block, Borders, Clear, List, ListItem, ListState, Paragraph, Scrollbar, ScrollbarOrientation,
    ScrollbarState, Wrap,
};

const BORDER: Color = Color::DarkGray;
const ACCENT: Color = Color::Cyan;
const DIM: Color = Color::DarkGray;
const PICKED: Color = Color::Yellow;

fn pane_border(app: &App, pane: Focus) -> Style {
    if app.focus == pane {
        Style::default().fg(ACCENT)
    } else {
        Style::default().fg(BORDER)
    }
}

fn state_color(s: RunState, building: bool) -> Color {
    if building {
        return Color::Cyan;
    }
    match s {
        RunState::Running => Color::Green,
        RunState::Starting => Color::Yellow,
        RunState::Failed => Color::Red,
        RunState::Exited | RunState::Idle => Color::DarkGray,
    }
}

pub fn render(f: &mut Frame<'_>, app: &mut App) {
    let full = f.area();
    app.hitboxes = Default::default();

    let outer = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(6),
        Constraint::Length(1),
    ])
    .split(full);
    let (header, body, footer) = (outer[0], outer[1], outer[2]);

    render_header(f, header, app);
    render_body(f, body, app);
    render_footer(f, footer, app);

    match app.mode {
        Mode::ProfilePicker => render_profile_picker(f, full, app),
        Mode::ConfigDrawer => render_config_drawer(f, full, app),
        Mode::ActionPalette => render_action_palette(f, full, app),
        Mode::Help => render_help(f, full),
        Mode::ConfirmStop => {
            let (title, body) = if !app.confirm_batch_pids.is_empty() {
                (
                    format!(
                        "Stop {} marked running service(s)?",
                        app.confirm_batch_pids.len()
                    ),
                    format!(
                        "pids: {}",
                        app.confirm_batch_pids
                            .iter()
                            .map(u32::to_string)
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                )
            } else {
                match app.confirm_pid.and_then(|pid| app.runner.find_by_pid(pid)) {
                    Some(m) => (
                        format!("Stop {}?", m.label),
                        format!(
                            "pid {} · started {} (managed by tspb).",
                            m.pid, m.started_at
                        ),
                    ),
                    None => (
                        "Stop external process?".to_string(),
                        "This process was started outside tspb (e.g. by IDEA).".to_string(),
                    ),
                }
            };
            render_confirm(f, full, &title, &body);
        }
        Mode::ConfirmQuit => render_confirm(
            f,
            full,
            "Stop all managed services and quit?",
            "Enter = stop everything   Esc = cancel (q detaches without stopping)",
        ),
        Mode::ConfirmKillPort => {
            let (title, body) = match &app.port_conflict {
                Some(c) => (
                    format!(
                        "Port :{} is occupied by {} (pid {})",
                        c.port, c.blocker_name, c.blocker_pid
                    ),
                    format!(
                        "Enter = kill pid {} and relaunch {}   Esc = cancel",
                        c.blocker_pid, c.project_name
                    ),
                ),
                None => (
                    "Resolve port conflict?".to_string(),
                    "Enter = stop blocker and retry   Esc = cancel".to_string(),
                ),
            };
            render_confirm(f, full, &title, &body);
        }
        Mode::LogMenu => render_log_menu(f, full, app),
        Mode::Normal | Mode::Filter | Mode::LogSearch => {}
    }
}

fn render_header(f: &mut Frame<'_>, area: Rect, app: &mut App) {
    let root = app
        .scan_root
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| app.scan_root.to_string_lossy().into_owned());

    let svc_count = app.view_count(View::Services);
    let run_count = app.view_count(View::Running);
    let tab1_text = format!(" [1] {} ({svc_count}) ", View::Services.title());
    let tab2_text = format!(" [2] {} ({run_count}) ", View::Running.title());

    let brand = " tspb ";
    let repo_str = format!(" @{root} ");

    // Record clickable tab hitboxes for mouse navigation.
    let mut x = area.x;
    x = x.saturating_add(brand.chars().count() as u16 + repo_str.chars().count() as u16 + 1);
    let t1_w = tab1_text.chars().count() as u16;
    let t2_w = tab2_text.chars().count() as u16;
    app.hitboxes.tab_services = Rect {
        x,
        y: area.y,
        width: t1_w,
        height: 1,
    };
    app.hitboxes.tab_running = Rect {
        x: x.saturating_add(t1_w + 1),
        y: area.y,
        width: t2_w,
        height: 1,
    };

    let tab1_style = if app.view == View::Services {
        Style::default().fg(Color::Black).bg(ACCENT).bold()
    } else {
        Style::default().fg(DIM)
    };
    let tab2_style = if app.view == View::Running {
        Style::default().fg(Color::Black).bg(Color::Green).bold()
    } else {
        Style::default().fg(DIM)
    };

    let mut spans = vec![
        Span::styled(brand, Style::default().fg(Color::Black).bg(ACCENT).bold()),
        Span::styled(repo_str, Style::default().fg(ACCENT).bold()),
        Span::raw(" "),
        Span::styled(tab1_text, tab1_style),
        Span::raw(" "),
        Span::styled(tab2_text, tab2_style),
    ];

    if app.zoom {
        spans.push(Span::raw(" "));
        spans.push(Span::styled(
            " ZOOM ",
            Style::default().fg(Color::Black).bg(Color::Magenta).bold(),
        ));
    }
    if !app.marked_projects.is_empty() {
        spans.push(Span::raw(" "));
        spans.push(Span::styled(
            format!(" ✓ {} ", app.marked_projects.len()),
            Style::default().fg(Color::Black).bg(PICKED).bold(),
        ));
    }
    if app.eco_mode {
        spans.push(Span::raw(" "));
        spans.push(Span::styled(
            " ECO ",
            Style::default().fg(Color::Black).bg(Color::Green).bold(),
        ));
    }
    if app.is_rescanning() {
        spans.push(Span::raw(" "));
        spans.push(Span::styled(
            " SCAN… ",
            Style::default().fg(Color::Black).bg(Color::Yellow).bold(),
        ));
    }
    if app.has_pending_ops() {
        spans.push(Span::raw(" "));
        spans.push(Span::styled(
            " BUSY… ",
            Style::default().fg(Color::Black).bg(PICKED).bold(),
        ));
    }

    spans.push(Span::styled(
        format!("  build: {}", app.cfg.effective_build_mode().label()),
        Style::default().fg(DIM),
    ));

    let ram_mb = app.total_running_memory_mb();
    if ram_mb > 0 {
        spans.push(Span::styled(
            format!("  ·  RAM {ram_mb} MB"),
            Style::default().fg(Color::Green),
        ));
    }

    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn render_body(f: &mut Frame<'_>, body: Rect, app: &mut App) {
    let snap = app.active_log_snapshot();

    if app.zoom {
        match app.focus {
            Focus::Services => {
                let parts =
                    Layout::vertical([Constraint::Min(4), Constraint::Length(1)]).split(body);
                app.hitboxes.list = parts[0];
                app.log_view_height = 0;
                render_services(f, parts[0], app);
                render_context_strip(f, parts[1], app);
            }
            Focus::Log => {
                app.hitboxes.log = body;
                app.log_view_height = body.height.saturating_sub(2) as usize;
                render_log(f, body, app, snap.as_ref());
            }
        }
        return;
    }

    match app.layout {
        LayoutMode::Stacked => {
            let list_height = ((body.height as usize) * 44 / 100).clamp(6, 18) as u16;
            let parts = Layout::vertical([
                Constraint::Length(list_height),
                Constraint::Length(1),
                Constraint::Min(5),
            ])
            .split(body);
            app.hitboxes.list = parts[0];
            app.hitboxes.log = parts[2];
            app.log_view_height = parts[2].height.saturating_sub(2) as usize;

            render_services(f, parts[0], app);
            render_context_strip(f, parts[1], app);
            render_log(f, parts[2], app, snap.as_ref());
        }
        LayoutMode::Split => {
            let cols = Layout::horizontal([Constraint::Percentage(48), Constraint::Percentage(52)])
                .split(body);
            let left = Layout::vertical([Constraint::Min(4), Constraint::Length(1)]).split(cols[0]);
            app.hitboxes.list = left[0];
            app.hitboxes.log = cols[1];
            app.log_view_height = cols[1].height.saturating_sub(2) as usize;

            render_services(f, left[0], app);
            render_context_strip(f, left[1], app);
            render_log(f, cols[1], app, snap.as_ref());
        }
    }
}

fn render_services(f: &mut Frame<'_>, area: Rect, app: &mut App) {
    let active = app.focus == Focus::Services;
    let title = format!(
        " SERVICES ({}){}{} ",
        app.rows.len(),
        if app.filter.is_empty() {
            String::new()
        } else {
            format!(" /{}", app.filter)
        },
        if app.mode == Mode::Filter {
            " [typing]"
        } else {
            ""
        }
    );
    let block = Block::bordered()
        .title(title)
        .border_style(pane_border(app, Focus::Services));
    let inner = block.inner(area);
    f.render_widget(block, area);

    if inner.height == 0 || inner.width < 12 {
        return;
    }

    let chunks = Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).split(inner);
    let header_area = chunks[0];
    let list_area = chunks[1];

    let total_w = inner.width as usize;
    let status_w = 8usize;
    let port_w = 8usize;
    let ram_w = 8usize;
    let mode_w = 8usize;
    let show_extra = total_w >= 62;
    let profile_w = if show_extra { 14usize } else { 0usize };
    let fixed_w = 2
        + status_w
        + 1
        + if show_extra {
            profile_w + 1 + port_w + 1 + ram_w + 1 + mode_w
        } else {
            port_w + 1
        };
    let name_w = total_w.saturating_sub(fixed_w).max(10);

    // Compact table header
    let col_header = if show_extra {
        Line::from(Span::styled(
            format!(
                "  {:<status_w$} {:<name_w$} {:<profile_w$} {:<port_w$} {:<ram_w$} {:<mode_w$}",
                "STATUS", "SERVICE", "PROFILE", "PORT", "RAM", "MODE"
            ),
            Style::default().fg(DIM).bold(),
        ))
    } else {
        Line::from(Span::styled(
            format!(
                "  {:<status_w$} {:<name_w$} {:<port_w$}",
                "STATUS", "SERVICE", "PORT"
            ),
            Style::default().fg(DIM).bold(),
        ))
    };
    f.render_widget(Paragraph::new(col_header), header_area);

    if app.rows.is_empty() {
        let empty = Paragraph::new(Span::styled(
            if app.filter.is_empty() {
                "  No services in this tab (press 1 for Services or x -> Rescan)"
            } else {
                "  No matching services (press Esc to clear filter)"
            },
            Style::default().fg(DIM),
        ));
        f.render_widget(empty, list_area);
        return;
    }

    let items: Vec<ListItem> = app
        .rows
        .iter()
        .map(|r| {
            let (st_color, st_glyph, st_word) = if let Some(op) = r.pending_op {
                let c = match op {
                    PendingOp::Stopping => Color::Yellow,
                    PendingOp::Restarting | PendingOp::Launching => Color::Cyan,
                };
                (c, "\u{25d0}", op.label())
            } else {
                let w = if r.building {
                    "BUILD"
                } else {
                    r.state.marker()
                };
                (state_color(r.state, r.building), r.state.glyph(), w)
            };
            let marked = app.is_row_marked(r);
            let mark_prefix = if marked { "✓ " } else { "" };
            let conflict_tag = if r.port_conflict { " [PORT!]" } else { "" };
            let name_text = format!("{mark_prefix}{}{conflict_tag}", r.label);

            let port_str = if r.ports.is_empty() {
                "—".to_string()
            } else {
                format!(
                    ":{}",
                    r.ports
                        .iter()
                        .map(u16::to_string)
                        .collect::<Vec<_>>()
                        .join(",")
                )
            };
            let ram_str = r
                .memory_mb
                .map(|m| format!("{m} MB"))
                .unwrap_or_else(|| "—".into());
            let mode_str = match r.kind {
                RowKind::App { pid: Some(_), .. } => {
                    if r.managed {
                        "managed"
                    } else {
                        "external"
                    }
                }
                RowKind::App { pid: None, .. } => "project",
            };

            let mut spans = vec![
                Span::styled(
                    format!("{st_glyph} {:<6}", st_word),
                    Style::default().fg(st_color).bold(),
                ),
                Span::raw(" "),
                Span::styled(
                    format!("{:<name_w$}", truncate(&name_text, name_w)),
                    if r.port_conflict {
                        Style::default().fg(Color::Red).bold()
                    } else if marked {
                        Style::default().fg(PICKED).bold()
                    } else {
                        Style::default()
                    },
                ),
            ];
            if show_extra {
                spans.push(Span::raw(" "));
                spans.push(Span::styled(
                    format!("{:<profile_w$}", truncate(&r.profile, profile_w)),
                    if r.profile_overridden {
                        Style::default().fg(PICKED).bold()
                    } else if r.profile != "default" && r.profile != "-" {
                        Style::default().fg(ACCENT)
                    } else {
                        Style::default().fg(DIM)
                    },
                ));
                spans.push(Span::raw(" "));
                spans.push(Span::styled(
                    format!("{:<port_w$}", truncate(&port_str, port_w)),
                    if r.port_overridden {
                        Style::default().fg(PICKED)
                    } else if !r.ports.is_empty() {
                        Style::default().fg(Color::White)
                    } else {
                        Style::default().fg(DIM)
                    },
                ));
                spans.push(Span::raw(" "));
                spans.push(Span::styled(
                    format!("{:<ram_w$}", truncate(&ram_str, ram_w)),
                    if r.memory_mb.is_some() {
                        Style::default().fg(Color::Green)
                    } else {
                        Style::default().fg(DIM)
                    },
                ));
                spans.push(Span::raw(" "));
                spans.push(Span::styled(
                    format!("{:<mode_w$}", mode_str),
                    if mode_str == "external" {
                        Style::default().fg(Color::Magenta)
                    } else {
                        Style::default().fg(DIM)
                    },
                ));
            } else {
                spans.push(Span::raw(" "));
                spans.push(Span::styled(
                    format!("{:<port_w$}", truncate(&port_str, port_w)),
                    Style::default().fg(DIM),
                ));
            }
            ListItem::new(Line::from(spans))
        })
        .collect();

    let highlight_style = if active {
        Style::default().add_modifier(Modifier::REVERSED)
    } else {
        Style::default().fg(ACCENT).bold()
    };
    let list = List::new(items)
        .highlight_style(highlight_style)
        .highlight_symbol("▸ ");
    let mut state = ListState::default();
    state.select(Some(app.selected.min(app.rows.len().saturating_sub(1))));
    f.render_stateful_widget(list, list_area, &mut state);
    app.list_scroll_offset = state.offset();
}

/// Single-line compact context strip replacing the old Sidebar + 6-row Detail box.
fn render_context_strip(f: &mut Frame<'_>, area: Rect, app: &App) {
    let Some(row) = app.current_row() else {
        f.render_widget(
            Paragraph::new(Span::styled(
                " no service selected",
                Style::default().fg(DIM),
            )),
            area,
        );
        return;
    };
    let RowKind::App { project, pid } = row.kind;
    let main_class = project
        .and_then(|pi| app.inv.projects.get(pi))
        .and_then(|p| p.main_class.as_deref())
        .and_then(|mc| mc.rsplit('.').next())
        .unwrap_or("-");
    let pid_str = pid
        .map(|p| format!("pid {p}"))
        .unwrap_or_else(|| "stopped".into());
    let jdk_str = app.resolved_jdk_label_for_selected();
    let mvn_str = app.maven_label();
    let cfg_str = app.current_config_label();

    let spans = vec![
        Span::styled(" JDK ", Style::default().fg(DIM)),
        Span::styled(truncate(&jdk_str, 22), Style::default().fg(Color::Green)),
        Span::styled("  ·  MVN ", Style::default().fg(DIM)),
        Span::styled(truncate(&mvn_str, 20), Style::default().fg(Color::Blue)),
        Span::styled("  ·  CFG ", Style::default().fg(DIM)),
        Span::styled(truncate(&cfg_str, 18), Style::default().fg(Color::Magenta)),
        Span::styled("  ·  ", Style::default().fg(DIM)),
        Span::styled(truncate(main_class, 28), Style::default()),
        Span::styled(format!("  ·  {pid_str}"), Style::default().fg(DIM)),
    ];
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

// -------------------------------------------------------------------- Live Log

pub(crate) fn log_spans(text: &str) -> Vec<Span<'static>> {
    use ansi_to_tui::IntoText as _;
    if let Ok(parsed) = text.as_bytes().into_text() {
        let spans: Vec<Span<'static>> = parsed.lines.into_iter().flat_map(|l| l.spans).collect();
        if spans.iter().any(|s| s.style != Style::default()) {
            return spans;
        }
    }
    vec![Span::styled(text.to_owned(), keyword_style(text))]
}

pub(crate) fn log_spans_highlighted(text: &str, needle: &str) -> Vec<Span<'static>> {
    let base = log_spans(text);
    if needle.is_empty() {
        return base;
    }
    base.into_iter()
        .flat_map(|s| highlight_span(s, needle))
        .collect()
}

fn highlight_span(span: Span<'static>, needle: &str) -> Vec<Span<'static>> {
    let hay = span.content.as_ref();
    let ranges = find_case_insensitive_ranges(hay, needle);
    if ranges.is_empty() {
        return vec![span];
    }
    let hi_style = Style::default()
        .fg(Color::Black)
        .bg(Color::Yellow)
        .add_modifier(Modifier::BOLD);
    let mut out = Vec::with_capacity(ranges.len() * 2 + 1);
    let mut cursor = 0usize;
    for (start, end) in ranges {
        if start > cursor {
            out.push(Span::styled(hay[cursor..start].to_owned(), span.style));
        }
        out.push(Span::styled(hay[start..end].to_owned(), hi_style));
        cursor = end;
    }
    if cursor < hay.len() {
        out.push(Span::styled(hay[cursor..].to_owned(), span.style));
    }
    out
}

fn find_case_insensitive_ranges(hay: &str, needle: &str) -> Vec<(usize, usize)> {
    let needle_chars: Vec<char> = needle.chars().flat_map(char::to_lowercase).collect();
    if needle_chars.is_empty() {
        return Vec::new();
    }
    let hay_indexed: Vec<(usize, usize, Vec<char>)> = hay
        .char_indices()
        .map(|(byte_idx, ch)| {
            (
                byte_idx,
                byte_idx + ch.len_utf8(),
                ch.to_lowercase().collect(),
            )
        })
        .collect();
    let mut ranges = Vec::new();
    let mut i = 0;
    while i < hay_indexed.len() {
        let mut matched = 0usize;
        let mut j = i;
        let mut ok = true;
        while j < hay_indexed.len() && matched < needle_chars.len() {
            let lc = &hay_indexed[j].2;
            if matched + lc.len() > needle_chars.len()
                || lc.as_slice() != &needle_chars[matched..matched + lc.len()]
            {
                ok = false;
                break;
            }
            matched += lc.len();
            j += 1;
        }
        if ok && matched == needle_chars.len() && j > i {
            ranges.push((hay_indexed[i].0, hay_indexed[j - 1].1));
            i = j;
        } else {
            i += 1;
        }
    }
    ranges
}

fn keyword_style(text: &str) -> Style {
    let lower = text.to_lowercase();
    let color =
        if lower.contains("error") || lower.contains("exception") || lower.contains("failed") {
            Color::Red
        } else if lower.contains("warn") {
            Color::Yellow
        } else if lower.contains("started") || lower.contains("build success") {
            Color::Green
        } else if text.contains("$ ") || text.contains("[pre-build") || text.contains("[no-build") {
            Color::Cyan
        } else {
            Color::Reset
        };
    Style::default().fg(color)
}

pub(crate) fn visual_rows(raw_line: &str, content_width: usize) -> usize {
    if content_width <= 1 {
        return 1;
    }
    let plain = crate::runner::plain_text(raw_line);
    let mut rows = 1usize;
    let mut col = 1usize;
    for chunk in plain.split_inclusive(char::is_whitespace) {
        let w = Line::from(chunk).width();
        if w == 0 {
            continue;
        }
        if col > 0 && col + w > content_width {
            rows += 1;
            col = 0;
        }
        if w > content_width {
            rows += (w - 1) / content_width;
            col = w % content_width;
            if col == 0 {
                col = content_width;
            }
        } else {
            col += w;
        }
    }
    rows.max(1)
}

fn render_log(f: &mut Frame<'_>, area: Rect, app: &mut App, snap: Option<&ActiveLogSnapshot>) {
    app.log_line_rows.clear();
    let active = app.focus == Focus::Log;
    let height = area.height.saturating_sub(2) as usize;
    let mut lines: Vec<Line> = Vec::new();
    let svc_label = app
        .current_row()
        .map(|r| r.label.as_str())
        .unwrap_or("LIVE LOG");
    let mut title = format!(" LIVE LOG · {svc_label} ");
    let mut total = 0usize;

    let search_query = app.log_search.trim().to_string();

    if let Some(s) = snap {
        let id = &s.id;
        let raw = &s.lines;
        total = raw.len();
        let shared_counts = s.shared_counts;
        if let Some(path_str) = id.strip_prefix("file://") {
            let filename = std::path::Path::new(path_str)
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_else(|| "file".to_string());
            let pid_str = s.pid.map(|p| format!("pid {p} ")).unwrap_or_default();
            let shared_note = match shared_counts {
                Some((matched, total_raw)) => format!(" · shared {matched}/{total_raw}"),
                None => String::new(),
            };
            title = format!(" LIVE LOG · {svc_label} ({pid_str}{filename}{shared_note})");
            if raw.is_empty()
                && app.log_level_filter == LogLevelFilter::All
                && let Some((_, total_raw)) = shared_counts
                && total_raw > 0
            {
                let pid_label = s.pid.unwrap_or(0);
                lines.push(Line::from(Span::styled(
                    format!(
                        "Shared log [{filename}] has 0/{total_raw} lines matching pid {pid_label} yet."
                    ),
                    Style::default().fg(Color::Yellow),
                )));
                lines.push(Line::from(Span::styled(
                    "Send a request to this service, or stop & launch from tspb for isolated stdout.",
                    Style::default().fg(DIM),
                )));
            }
        } else {
            title = format!(" LIVE LOG · {svc_label} (pid {})", s.pid.unwrap_or(0));
        }
        if app.log_level_filter != LogLevelFilter::All {
            title.push_str(&format!(" [{}]", app.log_level_filter.label()));
        }
        if app.mode == Mode::LogSearch {
            title.push_str(&format!(" /{} [typing]", app.log_search));
        } else if !search_query.is_empty() {
            title.push_str(&format!(" /{search_query}"));
        }
        title.push(' ');

        let content_width = area.width.saturating_sub(2).max(1) as usize;
        let (start, end) = if app.log_follow {
            let mut budget = height.max(1);
            let mut s_idx = total;
            for (i, line) in raw.iter().enumerate().rev() {
                let vrows = visual_rows(line, content_width);
                if budget >= vrows {
                    budget -= vrows;
                    s_idx = i;
                } else {
                    if s_idx == total {
                        s_idx = i;
                    }
                    break;
                }
            }
            (s_idx, total)
        } else {
            let mut s_idx = app.log_scroll.min(total.saturating_sub(1));
            let cursor = app.log_cursor.min(total.saturating_sub(1));
            if cursor >= s_idx && height > 0 {
                let mut span_rows: usize = raw[s_idx..=cursor]
                    .iter()
                    .map(|l| visual_rows(l, content_width))
                    .sum();
                while span_rows > height && s_idx < cursor {
                    span_rows = span_rows.saturating_sub(visual_rows(&raw[s_idx], content_width));
                    s_idx += 1;
                }
            }
            let mut used = 0usize;
            let mut e_idx = s_idx;
            for line in raw.iter().skip(s_idx) {
                let vrows = visual_rows(line, content_width);
                if e_idx > s_idx && used + vrows > height {
                    break;
                }
                used += vrows;
                e_idx += 1;
                if used >= height {
                    break;
                }
            }
            (s_idx, e_idx)
        };
        let selection = app.log_selection();
        for (offset, text) in raw[start..end].iter().enumerate() {
            let abs = start + offset;
            let mut spans = log_spans_highlighted(text, &search_query);
            let mut overlay = Style::default();
            if active && selection.is_some_and(|(a, b)| abs >= a && abs <= b) {
                overlay = overlay.bg(Color::DarkGray).bold();
            }
            if active && abs == app.log_cursor {
                overlay = overlay.add_modifier(Modifier::REVERSED);
            }
            if overlay != Style::default() {
                if spans.is_empty() || (spans.len() == 1 && spans[0].content.is_empty()) {
                    spans = vec![Span::styled(" ".to_string(), overlay)];
                } else {
                    for span in &mut spans {
                        span.style = span.style.patch(overlay);
                    }
                }
            }
            let vrows = visual_rows(text, content_width);
            for _ in 0..vrows {
                app.log_line_rows.push(abs);
            }
            let marker = if active && abs == app.log_cursor {
                Span::styled("▸", Style::default().fg(PICKED))
            } else {
                Span::raw(" ")
            };
            let mut line = vec![marker];
            line.extend(spans);
            lines.push(Line::from(line));
        }
    } else if let Some(row) = app.current_row() {
        let RowKind::App { pid, .. } = row.kind;
        if let Some(pid) = pid {
            lines.push(Line::from(Span::styled(
                format!("pid {pid} was started outside tspb (e.g. from IDEA)."),
                Style::default().fg(Color::Yellow),
            )));
            lines.push(Line::from(Span::styled(
                "No log file was found for this process. Press s to stop it, then Enter to launch with live logs.",
                Style::default().fg(DIM),
            )));
        } else {
            lines.push(Line::from(Span::styled(
                "Service is stopped. Press Enter to start it and stream live logs here.",
                Style::default().fg(DIM),
            )));
        }
    } else {
        lines.push(Line::from(Span::styled(
            "no log stream",
            Style::default().fg(DIM),
        )));
    }

    let mode = if app.visual_anchor.is_some() {
        "VISUAL"
    } else if app.log_follow {
        "FOLLOW"
    } else {
        "SCROLL"
    };
    let pos = if total == 0 {
        0
    } else {
        app.log_cursor.min(total - 1) + 1
    };
    let hint = if active {
        format!(
            " {mode} {pos}/{total} · j/k scroll · G tail · / search(n/N) · L level · [/] err · y/Y copy · c clear · Esc back "
        )
    } else {
        format!(" {mode} {pos}/{total} · Tab focus log · R-click menu ")
    };
    let block = Block::bordered()
        .title(title)
        .title_bottom(Line::from(Span::styled(hint, Style::default().fg(DIM))))
        .border_style(pane_border(app, Focus::Log));
    f.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        area,
    );

    if total > 0 && area.width > 4 && area.height > 3 {
        let track = Rect {
            x: area.x + area.width.saturating_sub(2),
            y: area.y + 1,
            width: 1,
            height: area.height.saturating_sub(2),
        };
        let mut state = ScrollbarState::new(total)
            .position(app.log_cursor.min(total - 1))
            .viewport_content_length(height.max(1));
        let bar = Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .thumb_style(Style::default().fg(ACCENT))
            .track_style(Style::default().fg(BORDER))
            .begin_symbol(Some("↑"))
            .end_symbol(Some("↓"));
        f.render_stateful_widget(bar, track, &mut state);
    }
}

fn render_footer(f: &mut Frame<'_>, area: Rect, app: &App) {
    let hint = match app.focus {
        Focus::Services => {
            " Enter start/log · s stop · r restart · p profile · c config · x actions · / filter · Tab log · z zoom · ? help "
        }
        Focus::Log => {
            " j/k scroll · G tail · / search(n/N) · L level · [/] err · v/y/Y copy · c clear · x actions · Tab services · z zoom "
        }
    };
    let keys = Span::styled(hint, Style::default().fg(DIM));
    let msg_style = if app.message.starts_with("launch failed")
        || app.message.starts_with("stop failed")
        || app.message.starts_with("rescan failed")
        || app.message.starts_with("port :")
    {
        Style::default().fg(Color::Red)
    } else {
        Style::default().fg(Color::Yellow)
    };
    let msg = Span::styled(format!(" {} ", truncate(&app.message, 52)), msg_style);
    f.render_widget(Paragraph::new(Line::from(vec![keys, msg])), area);
}

// -------------------------------------------------------------------- Overlays

fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let w = width.min(area.width.saturating_sub(2)).max(20);
    let h = height.min(area.height.saturating_sub(2)).max(4);
    Rect {
        x: area.x + (area.width.saturating_sub(w)) / 2,
        y: area.y + (area.height.saturating_sub(h)) / 2,
        width: w,
        height: h,
    }
}

/// Compact 1-screen Help Sheet (no scrolling required).
fn render_help(f: &mut Frame<'_>, full: Rect) {
    let area = centered(full, 88, 22);
    f.render_widget(Clear, area);

    let block = Block::bordered()
        .title(" KEYMAP — Quick Reference (Esc / Enter to close) ")
        .border_style(Style::default().fg(ACCENT));
    let inner = block.inner(area);
    f.render_widget(block, area);

    let cols =
        Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)]).split(inner);

    let left = vec![
        h("GLOBAL"),
        k("Tab", "Switch focus: Services <-> Live Log"),
        k("1 / 2", "Switch view tab: Services / Running"),
        k("z", "Zoom / restore active pane"),
        k("x  or  :", "Open Context Action Palette (all extras)"),
        k("q / Q", "Detach (keep running) / Stop all & quit"),
        s(""),
        h("SERVICES"),
        k("j / k (↑/↓)", "Move selection (auto-switches log)"),
        k("Enter", "Start service (or focus Log if running)"),
        k("s / r", "Stop / Restart (supports marked batch)"),
        k("p / c", "Quick Profile picker / Unified Config"),
        k("/  ·  Space", "Inline filter · Multi-select mark"),
    ];

    let right = vec![
        h("LIVE LOG (less / vim style)"),
        k("j / k", "Scroll line by line (freezes FOLLOW)"),
        k("h / l · PgUp/Dn", "Page up / Page down"),
        k("g / G", "First line / Tail & re-arm FOLLOW"),
        k("/  ·  n / N", "Search log · Next / Previous hit"),
        k("L", "Cycle level filter (ALL -> WARN+ -> ERR)"),
        k("[ / ]", "Jump to previous / next ERROR"),
        k("v / y / Y", "Visual select / Copy line / Copy all"),
        k("c / Enter", "Clear log / Insert blank separator"),
        s(""),
        h("STATUS LEGEND"),
        Line::from(vec![
            Span::styled("  ● RUN ", Style::default().fg(Color::Green).bold()),
            Span::raw("running  "),
            Span::styled("◐ BUILD/BOOT ", Style::default().fg(Color::Yellow).bold()),
            Span::raw("starting"),
        ]),
        Line::from(vec![
            Span::styled("  ✖ FAIL ", Style::default().fg(Color::Red).bold()),
            Span::raw("failed  "),
            Span::styled("○ STOP ", Style::default().fg(DIM)),
            Span::raw("idle / stopped"),
        ]),
    ];

    f.render_widget(Paragraph::new(left).wrap(Wrap { trim: false }), cols[0]);
    f.render_widget(Paragraph::new(right).wrap(Wrap { trim: false }), cols[1]);
}

fn h(text: &str) -> Line<'static> {
    Line::from(Span::styled(
        format!(" {text}"),
        Style::default().fg(ACCENT).bold(),
    ))
}
fn s(text: &str) -> Line<'static> {
    Line::from(Span::styled(text.to_string(), Style::default().fg(DIM)))
}
fn k(key: &str, desc: &str) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("  {:<14}", key), Style::default().fg(Color::Yellow)),
        Span::styled(desc.to_string(), Style::default()),
    ])
}

fn render_profile_picker(f: &mut Frame<'_>, full: Rect, app: &App) {
    let Some(picker) = &app.profile_picker else {
        return;
    };
    let area = centered(full, 84, 18);
    f.render_widget(Clear, area);

    let inner_w = area.width.saturating_sub(4) as usize;
    let height = area.height.saturating_sub(2) as usize;
    let offset = picker.selected.saturating_sub(height.saturating_sub(1));
    let list: Vec<ListItem> = picker
        .items
        .iter()
        .skip(offset)
        .take(height)
        .map(|cfg| {
            let active = app.is_spring_config_active(picker.project_idx, cfg);
            let check = if active { "✓ " } else { "  " };
            let (tag, tag_color) = match &cfg.kind {
                SpringConfigKind::Default => ("[default]".to_string(), DIM),
                SpringConfigKind::Profile(p) => (format!("[profile: {p}]"), Color::Green),
                SpringConfigKind::ConfigFile {
                    profile: Some(p), ..
                } => (format!("[yml + {p}]"), Color::Cyan),
                SpringConfigKind::ConfigFile { profile: None, .. } => {
                    ("[yml file]".to_string(), Color::Cyan)
                }
            };
            let label_w = 32usize.min(inner_w.saturating_sub(16));
            let tag_w = tag.chars().count() + 2;
            let src_w = inner_w.saturating_sub(2 + label_w + tag_w);
            ListItem::new(Line::from(vec![
                Span::styled(
                    check,
                    if active {
                        Style::default().fg(Color::Green).bold()
                    } else {
                        Style::default().fg(DIM)
                    },
                ),
                Span::styled(
                    format!("{:<width$}", truncate(&cfg.label, label_w), width = label_w),
                    if active {
                        Style::default().fg(PICKED).bold()
                    } else {
                        Style::default()
                    },
                ),
                Span::styled(format!(" {tag} "), Style::default().fg(tag_color)),
                Span::styled(truncate(&cfg.source, src_w), Style::default().fg(DIM)),
            ]))
        })
        .collect();

    let title = format!(
        " SWITCH PROFILE / YML · {} ({} found) ",
        picker.project_name,
        picker.items.len().saturating_sub(1)
    );
    let widget = List::new(list)
        .block(
            Block::bordered()
                .title(title)
                .title_bottom(" Enter apply · r apply & restart · c full config · Esc cancel ")
                .border_style(Style::default().fg(ACCENT)),
        )
        .highlight_style(Style::default().add_modifier(Modifier::REVERSED))
        .highlight_symbol("▸ ");
    let mut state = ListState::default();
    state.select(Some(picker.selected.saturating_sub(offset)));
    f.render_stateful_widget(widget, area, &mut state);
}

fn render_config_drawer(f: &mut Frame<'_>, full: Rect, app: &App) {
    let Some(draft) = &app.config_draft else {
        return;
    };
    let area = centered(full, 88, 22);
    f.render_widget(Clear, area);

    let active_tokens: Vec<String> = draft
        .profiles
        .split(',')
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();

    let mut lines: Vec<Line> = Vec::new();
    if !draft.discovered_profiles.is_empty() {
        let mut chip_spans = vec![Span::styled("  Detected   ", Style::default().fg(DIM))];
        for (i, prof) in draft.discovered_profiles.iter().enumerate() {
            let on = active_tokens.iter().any(|t| t == &prof.to_lowercase());
            let focused_chip = draft.field == 0 && i == draft.chip_cursor;
            let style = if on {
                Style::default().fg(Color::Black).bg(Color::Green).bold()
            } else if focused_chip {
                Style::default().fg(PICKED).bold()
            } else {
                Style::default().fg(DIM)
            };
            let prefix = if on { "✓ " } else { "" };
            chip_spans.push(Span::styled(format!(" [{prefix}{prof}] "), style));
        }
        lines.push(Line::from(chip_spans));
    } else {
        lines.push(Line::from(Span::styled(
            "  Tip: Use ↑/↓ or Tab to switch fields, ←/→ or Space to cycle options",
            Style::default().fg(DIM),
        )));
    }
    lines.push(Line::from(""));

    let jdk_val = match draft.jdk_choice {
        None => "Auto (from .idea / pom.xml)".to_string(),
        Some(idx) => app
            .inv
            .jdks
            .get(idx)
            .map(|j| format!("{} ({}) [{}]", j.name, j.version, j.origin.label()))
            .unwrap_or_else(|| "Auto".into()),
    };
    let maven_val = app
        .inv
        .mavens
        .get(draft.maven_idx)
        .map(|m| format!("{} ({}) [{}]", m.name, m.version, m.origin.label()))
        .unwrap_or_else(|| "PATH mvn".into());
    let idea_cfg_val = app
        .inv
        .projects
        .get(draft.project_idx)
        .and_then(|p| p.launch_configs.get(draft.config_idx))
        .map(|c| format!("{} [{}]", c.name, c.origin))
        .unwrap_or_else(|| "spring-boot:run".into());
    let build_val = draft.build_mode.description().to_string();
    let eco_val = if draft.eco_mode {
        "ON  (-Xms64m -Xmx256m -XX:TieredStopAtLevel=1)".to_string()
    } else {
        "OFF (standard JVM defaults)".to_string()
    };

    let rows: [(&str, String, &str, bool); 10] = [
        (
            "Active Profiles",
            draft.profiles.clone(),
            "e.g. dev,local (←/→ toggles chips)",
            true,
        ),
        (
            "Config File",
            draft.config_file.clone(),
            "e.g. config/local.yml",
            true,
        ),
        (
            "Server Port",
            draft.port.clone(),
            "e.g. 8081 (blank = default)",
            true,
        ),
        ("JDK", jdk_val, "", false),
        ("Maven", maven_val, "", false),
        ("Launch Config", idea_cfg_val, "", false),
        ("Build Mode", build_val, "", false),
        ("JVM Eco Mode", eco_val, "", false),
        (
            "VM Options",
            draft.vm_options.clone(),
            "e.g. -Xmx512m -Dfoo=bar",
            true,
        ),
        (
            "Program Args",
            draft.extra_args.clone(),
            "e.g. --debug",
            true,
        ),
    ];

    for (idx, (label, val, placeholder, is_text)) in rows.iter().enumerate() {
        let sel = draft.field == idx;
        let marker = if sel { "▸ " } else { "  " };
        let lstyle = if sel {
            Style::default().fg(Color::Magenta).bold()
        } else {
            Style::default().fg(DIM)
        };
        let vspan = if *is_text {
            if val.is_empty() {
                if sel {
                    Span::styled(format!("▎{placeholder}"), Style::default().fg(DIM))
                } else {
                    Span::styled((*placeholder).to_string(), Style::default().fg(DIM))
                }
            } else if sel {
                Span::styled(format!("{val}▎"), Style::default().fg(PICKED).bold())
            } else {
                Span::styled(val.clone(), Style::default())
            }
        } else if sel {
            Span::styled(format!("◀ {val} ▶"), Style::default().fg(ACCENT).bold())
        } else {
            Span::styled(val.clone(), Style::default().fg(Color::White))
        };
        lines.push(Line::from(vec![
            Span::styled(marker, lstyle),
            Span::styled(format!("{:<16}: ", label), lstyle),
            vspan,
        ]));
    }

    lines.push(Line::from(""));
    let preview = app.preview_config_draft(draft);
    let max_prev = area.width.saturating_sub(14) as usize;
    lines.push(Line::from(vec![
        Span::styled("  Preview: ", Style::default().fg(DIM)),
        Span::styled(truncate(&preview, max_prev), Style::default().fg(ACCENT)),
    ]));

    let block = Block::bordered()
        .title(format!(" RUN CONFIGURATION · {} ", draft.project_name))
        .title_bottom(" Tab/↑↓ field · ←/→/Space cycle · Ctrl+U clear · Enter save · Esc cancel ")
        .border_style(Style::default().fg(Color::Magenta));
    f.render_widget(Paragraph::new(lines).block(block), area);
}

fn render_action_palette(f: &mut Frame<'_>, full: Rect, app: &App) {
    let area = centered(full, 84, 22);
    f.render_widget(Clear, area);

    let items = app.palette_actions();
    let inner_w = area.width.saturating_sub(4) as usize;
    let height = area.height.saturating_sub(2) as usize;
    let selected = app.action_selected.min(items.len().saturating_sub(1));
    let offset = selected.saturating_sub(height.saturating_sub(1));

    let list: Vec<ListItem> = if items.is_empty() {
        vec![ListItem::new(Line::from(Span::styled(
            "  No matching actions",
            Style::default().fg(DIM),
        )))]
    } else {
        items
            .iter()
            .skip(offset)
            .take(height)
            .map(|act| {
                let badge = format!("[{}]", act.badge);
                let badge_w = badge.len() + 2;
                let title_w = inner_w.saturating_sub(badge_w + 2);
                let title_style = if act.pinned {
                    Style::default().fg(Color::Red).bold()
                } else {
                    Style::default()
                };
                let badge_style = if act.pinned {
                    Style::default().fg(Color::Black).bg(Color::Red).bold()
                } else {
                    Style::default().fg(ACCENT)
                };
                ListItem::new(Line::from(vec![
                    Span::styled(
                        format!("{:<width$}", truncate(&act.title, title_w), width = title_w),
                        title_style,
                    ),
                    Span::raw(" "),
                    Span::styled(badge, badge_style),
                ]))
            })
            .collect()
    };

    let title = format!(
        " ACTIONS PALETTE  /{} ({} actions) ",
        app.action_filter,
        items.len()
    );
    let widget = List::new(list)
        .block(
            Block::bordered()
                .title(title)
                .title_bottom(" Type to filter · ↑/↓ select · Enter run · Esc close ")
                .border_style(Style::default().fg(PICKED)),
        )
        .highlight_style(Style::default().add_modifier(Modifier::REVERSED))
        .highlight_symbol("▸ ");
    let mut state = ListState::default();
    if !items.is_empty() {
        state.select(Some(selected.saturating_sub(offset)));
    }
    f.render_stateful_widget(widget, area, &mut state);
}

fn render_confirm(f: &mut Frame<'_>, full: Rect, title: &str, body: &str) {
    let area = centered(full, 68, 7);
    f.render_widget(Clear, area);
    let text = vec![
        Line::from(Span::styled(
            title.to_string(),
            Style::default().fg(Color::Yellow).bold(),
        )),
        Line::from(""),
        Line::from(Span::styled(body.to_string(), Style::default().fg(DIM))),
        Line::from(""),
        Line::from(Span::styled(
            "  Enter = confirm      Esc = cancel  ",
            Style::default().fg(ACCENT),
        )),
    ];
    f.render_widget(
        Paragraph::new(text).block(
            Block::bordered()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Yellow)),
        ),
        area,
    );
}

fn render_log_menu(f: &mut Frame<'_>, full: Rect, app: &mut App) {
    let Some(menu) = app.log_menu else {
        return;
    };
    let w = 30u16.min(full.width.max(4));
    let h = (LogMenuItem::ALL.len() as u16 + 2).min(full.height.max(3));
    let x = menu.x.min(full.x + full.width.saturating_sub(w));
    let y = menu.y.min(full.y + full.height.saturating_sub(h));
    let area = Rect {
        x,
        y,
        width: w,
        height: h,
    };
    app.hitboxes.log_menu = area;
    f.render_widget(Clear, area);

    let has_selection = app.visual_anchor.is_some();
    let inner_w = w.saturating_sub(4) as usize;
    let items: Vec<ListItem> = LogMenuItem::ALL
        .iter()
        .map(|item| {
            let label = item.label(has_selection);
            let shortcut = item.shortcut();
            let pad = inner_w.saturating_sub(label.len() + shortcut.len()).max(1);
            ListItem::new(Line::from(vec![
                Span::raw(label),
                Span::raw(" ".repeat(pad)),
                Span::styled(shortcut, Style::default().fg(DIM)),
            ]))
        })
        .collect();
    let widget = List::new(items)
        .block(
            Block::bordered()
                .title(" LOG ")
                .border_style(Style::default().fg(ACCENT)),
        )
        .highlight_style(Style::default().add_modifier(Modifier::REVERSED))
        .highlight_symbol("▸ ");
    let mut state = ListState::default();
    state.select(Some(
        menu.selected.min(LogMenuItem::ALL.len().saturating_sub(1)),
    ));
    f.render_stateful_widget(widget, area, &mut state);
}

fn truncate(s: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max {
        return s.to_string();
    }
    let mut out: String = chars.iter().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}
