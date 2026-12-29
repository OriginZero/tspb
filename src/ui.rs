use crate::app::{ActiveLogSnapshot, App, Focus, Layer, LogMenuItem, Mode, StatusFilter};
use crate::model::{LogLevelFilter, Origin, RowKind, RunState, SpringConfigKind, View};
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

/// PANES: the hovered window is yellow ("press Enter to enter"), everything
/// else stays dim. CONTENT: only the active window gets the accent border.
fn pane_border(app: &App, pane: Focus) -> Style {
    match app.layer {
        Layer::Content if app.focus == pane => Style::default().fg(ACCENT),
        Layer::Panes if app.hover == Some(pane) => Style::default().fg(PICKED),
        _ => Style::default().fg(BORDER),
    }
}

fn pane_title(app: &App, pane: Focus, base: &str) -> String {
    if app.layer == Layer::Panes && app.hover == Some(pane) {
        format!("{} [Enter] ", base.trim_end())
    } else {
        base.to_string()
    }
}

fn is_active(app: &App, pane: Focus) -> bool {
    app.layer == Layer::Content && app.focus == pane
}

fn state_color(s: RunState) -> Color {
    match s {
        RunState::Running => Color::Green,
        RunState::Starting => Color::Yellow,
        RunState::Failed => Color::Red,
        RunState::Exited => Color::DarkGray,
        RunState::Idle => Color::DarkGray,
    }
}

fn origin_color(o: Origin) -> Color {
    match o {
        Origin::Idea => Color::Magenta,
        Origin::Env => Color::Blue,
        Origin::Project => Color::Cyan,
        Origin::System => Color::DarkGray,
        Origin::Sdkman => Color::Yellow,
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
        Mode::Help => render_help(f, full, app),
        Mode::Goto => render_goto(f, full, app),
        Mode::JdkPicker => render_picker(f, full, app, "SELECT JDK"),
        Mode::MavenPicker => render_picker(f, full, app, "SELECT MAVEN"),
        Mode::ConfigPicker => render_picker(f, full, app, "SELECT LAUNCH CONFIG"),
        Mode::YmlPicker => render_yml_picker(f, full, app),
        Mode::Override => render_override(f, full, app),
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
            "Stop all managed apps and quit?",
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
        _ => {}
    }
}

fn render_header(f: &mut Frame<'_>, area: Rect, app: &App) {
    let prefix = format!("ctrl+{}", app.prefix_char);
    let prefix_span = if app.prefix_active {
        Span::styled(
            format!(" PREFIX [{}] ", prefix),
            Style::default().fg(Color::Black).bg(Color::Yellow).bold(),
        )
    } else {
        Span::styled(format!(" prefix {} ", prefix), Style::default().fg(DIM))
    };
    let view = Span::styled(
        format!(" {} ", app.view.title()),
        Style::default().fg(ACCENT).bold(),
    );
    let layer = match app.layer {
        Layer::Panes => Span::styled(
            " PANES ",
            Style::default().fg(Color::Black).bg(PICKED).bold(),
        ),
        Layer::Content => Span::styled(
            format!(
                " {}:{} ",
                if app.visual_anchor.is_some() {
                    "VISUAL"
                } else {
                    "CONTENT"
                },
                app.focus.label()
            ),
            Style::default().fg(Color::Black).bg(ACCENT).bold(),
        ),
    };
    let yml_part = match app.current_yml_info() {
        Some((label, count, overridden)) if overridden || count > 0 => {
            format!("  |  YML: {}", truncate(&label, 28))
        }
        _ => String::new(),
    };
    let tools = Span::styled(
        format!(
            " JDK: {}  |  MVN: {}  |  CFG: {}{} ",
            app.jdk_label(),
            app.maven_label(),
            app.current_config_label(),
            yml_part
        ),
        Style::default().fg(DIM),
    );
    let root = app
        .scan_root
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| app.scan_root.to_string_lossy().into_owned());
    let mut spans = vec![
        Span::styled(
            " tspb ",
            Style::default().fg(Color::Black).bg(ACCENT).bold(),
        ),
        Span::raw(" "),
        view,
        layer,
    ];
    // Full screen hides the other panes: say so, or the missing layout looks
    // like a rendering problem.
    if app.zoom.is_some() {
        spans.push(Span::styled(
            " ZOOM ",
            Style::default().fg(Color::Black).bg(Color::Magenta).bold(),
        ));
    }
    if app.eco_mode {
        spans.push(Span::styled(
            " ECO ",
            Style::default().fg(Color::Black).bg(Color::Green).bold(),
        ));
    }
    if !app.cfg.build_on_launch {
        spans.push(Span::styled(
            " NO-BUILD ",
            Style::default().fg(Color::Black).bg(Color::Cyan).bold(),
        ));
    }
    if app.is_rescanning() {
        spans.push(Span::styled(
            " SCAN… ",
            Style::default().fg(Color::Black).bg(Color::Yellow).bold(),
        ));
    }
    spans.extend([
        Span::styled(format!(" @{root} "), Style::default().fg(Color::Cyan)),
        prefix_span,
        tools,
    ]);
    let ram_mb = app.total_running_memory_mb();
    if ram_mb > 0 {
        spans.push(Span::styled(
            format!(" RAM {ram_mb} MB "),
            Style::default().fg(Color::Green),
        ));
    }
    if !app.marked_projects.is_empty() {
        spans.push(Span::styled(
            format!(" [✓ {}] ", app.marked_projects.len()),
            Style::default().fg(PICKED).bold(),
        ));
    }
    if let Some(sf) = app.status_filter {
        spans.push(Span::styled(
            format!(" [{}] ", sf.label()),
            Style::default().fg(Color::Yellow).bold(),
        ));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn render_body(f: &mut Frame<'_>, body: Rect, app: &mut App) {
    if let Some(z) = app.zoom {
        let area = Layout::vertical([Constraint::Min(1)]).split(body)[0];
        app.log_view_height = area.height.saturating_sub(2) as usize;
        match z {
            Focus::Sidebar => {
                app.hitboxes.sidebar = area;
                render_sidebar(f, area, app);
            }
            Focus::List => {
                app.hitboxes.list = area;
                render_list(f, area, app);
            }
            Focus::Log => {
                app.hitboxes.log = area;
                let snap = app.active_log_snapshot();
                render_log(f, area, app, snap.as_ref());
            }
        }
        return;
    }

    let show_sidebar = app.show_sidebar;
    let cols = if show_sidebar {
        vec![Constraint::Length(26), Constraint::Min(20)]
    } else {
        vec![Constraint::Min(20)]
    };
    let chunks = Layout::horizontal(cols).split(body);
    let (sidebar_area, right) = if show_sidebar {
        (chunks[0], chunks[1])
    } else {
        (Rect::default(), chunks[0])
    };
    app.hitboxes.sidebar = sidebar_area;

    let mut rows = vec![Constraint::Min(5), Constraint::Length(6)];
    if app.show_log {
        // DETAIL gained the LIVE LOG line, so the log keeps the 24-row total.
        rows.push(Constraint::Length(11));
    }
    let parts = Layout::vertical(rows).split(right);
    app.hitboxes.list = parts[0];
    app.hitboxes.detail = parts[1];
    app.hitboxes.log = if app.show_log {
        parts[2]
    } else {
        Rect::default()
    };
    app.log_view_height = app.hitboxes.log.height.saturating_sub(2) as usize;

    // Single-pass log snapshot shared by DETAIL and LOG in this frame.
    let snap = app.active_log_snapshot();

    if show_sidebar {
        render_sidebar(f, sidebar_area, app);
    }
    render_list(f, parts[0], app);
    render_detail(f, parts[1], app, snap.as_ref());
    if app.show_log {
        render_log(f, parts[2], app, snap.as_ref());
    }
}

fn render_sidebar(f: &mut Frame<'_>, area: Rect, app: &App) {
    let mut lines: Vec<Line> = Vec::new();
    for v in View::ALL.iter() {
        let active = *v == app.view;
        let marker = if active { "▸" } else { " " };
        let style = if active {
            Style::default().fg(ACCENT).bold()
        } else {
            Style::default()
        };
        lines.push(Line::from(vec![
            Span::styled(format!("{marker} "), style),
            Span::styled(format!("{:<16}", v.title()), style),
            Span::styled(
                format!("{:>3}", app.view_count(*v)),
                Style::default().fg(DIM),
            ),
        ]));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "TOOLCHAIN",
        Style::default().fg(DIM).bold(),
    )));
    lines.push(Line::from(Span::styled(
        format!("  {}", truncate(&app.jdk_label(), 22)),
        Style::default().fg(Color::Green),
    )));
    lines.push(Line::from(Span::styled(
        format!("  {}", truncate(&app.maven_label(), 22)),
        Style::default().fg(Color::Blue),
    )));
    lines.push(Line::from(Span::styled(
        if app.eco_mode {
            "  ECO: ON (-Xmx256m)".to_string()
        } else {
            "  ECO: off (press E)".to_string()
        },
        if app.eco_mode {
            Style::default().fg(Color::Green).bold()
        } else {
            Style::default().fg(DIM)
        },
    )));
    let ram_mb = app.total_running_memory_mb();
    if ram_mb > 0 {
        lines.push(Line::from(Span::styled(
            format!("  JVM RAM: {ram_mb} MB"),
            Style::default().fg(Color::Cyan),
        )));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "STATUS",
        Style::default().fg(DIM).bold(),
    )));
    for (key, label) in [
        ('w', "WORKING"),
        ('b', "BLOCKED"),
        ('i', "IDLE"),
        ('d', "DONE"),
    ] {
        let on = app.status_filter.map(|f| match f {
            StatusFilter::Working => 'w',
            StatusFilter::Blocked => 'b',
            StatusFilter::Idle => 'i',
            StatusFilter::Done => 'd',
        }) == Some(key);
        lines.push(Line::from(vec![
            Span::styled(format!("  {key} "), Style::default().fg(Color::Yellow)),
            Span::styled(
                label,
                if on {
                    Style::default().bold()
                } else {
                    Style::default().fg(DIM)
                },
            ),
        ]));
    }

    let block = Block::bordered()
        .title(pane_title(app, Focus::Sidebar, " WORKSPACES "))
        .border_style(pane_border(app, Focus::Sidebar));
    f.render_widget(Paragraph::new(lines).block(block), area);
}

fn render_list(f: &mut Frame<'_>, area: Rect, app: &mut App) {
    let width = area.width.saturating_sub(4) as usize;
    let mut items: Vec<ListItem> = Vec::new();
    for entry in app.lines() {
        match entry.row {
            None => {
                items.push(ListItem::new(Line::from(Span::styled(
                    format!("── {} ──", entry.group),
                    Style::default().fg(ACCENT).bold(),
                ))));
            }
            Some(i) => {
                let r = &app.rows[i];
                let c = state_color(r.state);
                let marked = app.is_row_marked(r);
                let mark_w = if marked { 2 } else { 0 };
                let label_w = 30usize.saturating_sub(mark_w).min(width);
                let rest_w = width.saturating_sub(label_w + mark_w + 24);
                let mut spans = vec![
                    Span::styled(format!("{} ", r.state.glyph()), Style::default().fg(c)),
                    Span::styled(format!("{:<8}", r.state.marker()), Style::default().fg(c)),
                ];
                if marked {
                    spans.push(Span::styled("✓ ", Style::default().fg(PICKED).bold()));
                }
                spans.extend([
                    Span::styled(
                        format!("{:<width$}", truncate(&r.label, label_w), width = label_w),
                        Style::default(),
                    ),
                    Span::styled(
                        format!(" {:<7}", r.origin.label()),
                        Style::default().fg(origin_color(r.origin)),
                    ),
                    Span::styled(truncate(&r.detail, rest_w), Style::default().fg(DIM)),
                ]);
                items.push(ListItem::new(Line::from(spans)));
            }
        }
    }
    let focus = is_active(app, Focus::List);
    let mark_note = if app.marked_projects.is_empty() {
        String::new()
    } else {
        format!(" · {} marked", app.marked_projects.len())
    };
    let title = format!(
        " ITEMS ({}{mark_note}){}{} ",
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
        },
    );
    let list = List::new(items)
        .block(
            Block::bordered()
                .title(pane_title(app, Focus::List, &title))
                .border_style(pane_border(app, Focus::List)),
        )
        .highlight_style(Style::default().add_modifier(Modifier::REVERSED))
        .highlight_symbol("▸ ");
    let mut state = ListState::default();
    // In PANES no window is active, so no list row is highlighted either.
    if focus {
        state.select(app.selected_line());
    }
    f.render_stateful_widget(list, area, &mut state);
    app.list_scroll_offset = state.offset();
}

fn render_detail(f: &mut Frame<'_>, area: Rect, app: &App, snap: Option<&ActiveLogSnapshot>) {
    let selected = app.current_row();
    let (label, state, origin, detail) = selected
        .map(|r| (r.label.as_str(), r.state, r.origin, r.detail.as_str()))
        .unwrap_or(("nothing selected", RunState::Idle, Origin::System, ""));
    let project_path = selected
        .and_then(|r| match r.kind {
            RowKind::App {
                project: Some(pi), ..
            } => Some(app.inv.projects[pi].path.display().to_string()),
            _ => None,
        })
        .unwrap_or_default();
    let main_class = selected
        .and_then(|r| match r.kind {
            RowKind::App {
                project: Some(pi), ..
            } => app.inv.projects[pi].main_class.clone(),
            _ => None,
        })
        .unwrap_or_else(|| "-".into());
    let override_note = selected
        .and_then(|r| match r.kind {
            RowKind::App {
                project: Some(pi), ..
            } => app.overrides.get(&app.inv.projects[pi].path),
            _ => None,
        })
        .filter(|ov| !ov.is_empty())
        .map(|ov| format!("  OVR [{}]", ov.summary()))
        .unwrap_or_default();

    let log_line = match snap {
        Some(s) => {
            let pid = s.pid.unwrap_or(0);
            let lines = s.lines.len();
            let file_desc = if let Some(path_str) = s.id.strip_prefix("file://") {
                let fname = std::path::Path::new(path_str)
                    .file_name()
                    .map(|f| f.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "file".to_string());
                if let Some((matched, total_raw)) = s.shared_counts {
                    format!("(shared: {fname}, {matched}/{total_raw})  ")
                } else {
                    format!("(file: {fname})  ")
                }
            } else {
                String::new()
            };
            let pid_desc = if pid > 0 {
                format!("pid {pid}  ")
            } else {
                String::new()
            };
            let lvl_desc = if app.log_level_filter != LogLevelFilter::All {
                format!("[{}]  ", app.log_level_filter.label())
            } else {
                String::new()
            };
            Line::from(vec![
                Span::styled(" LIVE LOG  ", Style::default().fg(DIM)),
                Span::styled(
                    format!("{pid_desc}{file_desc}{lvl_desc}{lines} lines  "),
                    Style::default().fg(Color::Cyan),
                ),
                Span::styled(
                    if app.log_follow { "FOLLOW" } else { "SCROLL" },
                    Style::default().fg(if app.log_follow {
                        Color::Green
                    } else {
                        Color::Yellow
                    }),
                ),
            ])
        }
        None => Line::from(vec![
            Span::styled(" LIVE LOG  ", Style::default().fg(DIM)),
            Span::styled("no stream for this row", Style::default().fg(DIM)),
        ]),
    };

    let lines = vec![
        Line::from(vec![
            Span::styled(" SELECTED  ", Style::default().fg(DIM)),
            Span::styled(label, Style::default().bold()),
            Span::styled(
                format!("  {} {}", state.glyph(), state.short()),
                Style::default().fg(state_color(state)),
            ),
            Span::styled(
                format!("  [{}]", origin.label()),
                Style::default().fg(origin_color(origin)),
            ),
            Span::styled(override_note, Style::default().fg(PICKED)),
        ]),
        Line::from(vec![
            Span::styled(" PATH/MAIN ", Style::default().fg(DIM)),
            Span::styled(
                truncate(
                    &if project_path.is_empty() {
                        detail.to_string()
                    } else {
                        project_path
                    },
                    70,
                ),
                Style::default(),
            ),
            Span::styled(
                format!("  {}", truncate(&main_class, 36)),
                Style::default().fg(DIM),
            ),
        ]),
        Line::from({
            let mut tc_spans = vec![
                Span::styled(" TOOLCHAIN ", Style::default().fg(DIM)),
                Span::styled(
                    format!("JDK {}  ", app.jdk_label()),
                    Style::default().fg(Color::Green),
                ),
                Span::styled(
                    format!("MVN {}  ", app.maven_label()),
                    Style::default().fg(Color::Blue),
                ),
                Span::styled(
                    format!("CFG {}", app.current_config_label()),
                    Style::default().fg(Color::Magenta),
                ),
            ];
            if let Some((yml_label, count, overridden)) = app.current_yml_info() {
                let yml_text = if overridden {
                    format!("  YML {}", truncate(&yml_label, 30))
                } else if count > 0 {
                    format!("  YML {} ({count}·p)", truncate(&yml_label, 24))
                } else {
                    format!("  YML {}", truncate(&yml_label, 24))
                };
                tc_spans.push(Span::styled(
                    yml_text,
                    if overridden {
                        Style::default().fg(PICKED).bold()
                    } else if count > 0 {
                        Style::default().fg(ACCENT)
                    } else {
                        Style::default().fg(DIM)
                    },
                ));
            }
            if app.eco_mode {
                tc_spans.push(Span::styled(
                    "  [ECO]",
                    Style::default().fg(Color::Green).bold(),
                ));
            }
            tc_spans
        }),
        log_line,
    ];
    f.render_widget(
        Paragraph::new(lines).block(
            Block::bordered()
                .title(" DETAIL ")
                .border_style(Style::default().fg(BORDER)),
        ),
        area,
    );
}

/// Parse one captured line into styled spans. The buffer keeps raw ANSI, so the
/// app's own colours survive; when a line carries no styling at all (Maven,
/// plain println) the pane's keyword rules colour it instead.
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

/// Estimate visual terminal rows needed for a log line when wrapped at `content_width`,
/// accounting for the 1-col cursor marker, CJK wide characters, and word boundaries.
pub(crate) fn visual_rows(raw_line: &str, content_width: usize) -> usize {
    if content_width <= 1 {
        return 1;
    }
    let plain = crate::runner::plain_text(raw_line);
    let mut rows = 1usize;
    let mut col = 1usize; // leading cursor/space marker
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
    let active = is_active(app, Focus::Log);
    let height = area.height.saturating_sub(2) as usize;
    let mut lines: Vec<Line> = Vec::new();
    let mut title = String::from(" LOG ");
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
            let pid_val = s.pid;
            let pid_str = pid_val.map(|p| format!("pid {p} ")).unwrap_or_default();
            let shared_note = match shared_counts {
                Some((matched, total_raw)) => format!(" · shared {matched}/{total_raw}"),
                None => String::new(),
            };
            title = format!(" LOG  {pid_str}[{filename}{shared_note}]");
            if raw.is_empty()
                && app.log_level_filter == LogLevelFilter::All
                && let Some((_, total_raw)) = shared_counts
                && total_raw > 0
            {
                let pid_label = pid_val.unwrap_or(0);
                lines.push(Line::from(Span::styled(
                    format!(
                        "Shared log [{filename}] has 0/{total_raw} lines matching pid {pid_label} yet."
                    ),
                    Style::default().fg(Color::Yellow),
                )));
                lines.push(Line::from(Span::styled(
                    "Send a request to this service, or launch it from PROJECTS for isolated stdout.",
                    Style::default().fg(DIM),
                )));
            }
        } else {
            title = format!(" LOG  pid {}", s.pid.unwrap_or(0));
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
        if let RowKind::App { pid: Some(pid), .. } = row.kind {
            lines.push(Line::from(Span::styled(
                format!("pid {pid} was started outside tspb (e.g. from IDEA).",),
                Style::default().fg(Color::Yellow),
            )));
            lines.push(Line::from(Span::styled(
                "No log file was found for this application. Its stdout/stderr belongs to that JVM's console.",
                Style::default().fg(DIM),
            )));
            lines.push(Line::from(Span::styled(
                "Press s to stop it, or select the matching project and press Enter to relaunch with live logs.",
                Style::default().fg(DIM),
            )));
        } else {
            lines.push(Line::from(Span::styled(
                "Select a project and press Enter to launch it. Live stdout/stderr appears here.",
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
            " {mode} {pos}/{total} · / search(n/N) · L level · [/] err · S save · C clear · v/y/Y copy · G tail "
        )
    } else {
        format!(" {mode} {pos}/{total} · pick LOG (j) then Enter / R-click ")
    };
    let block = Block::bordered()
        .title(pane_title(app, Focus::Log, &title))
        .title_bottom(Line::from(Span::styled(hint, Style::default().fg(DIM))))
        .border_style(pane_border(app, Focus::Log));
    f.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        area,
    );

    // Scrollbar sits on the last content column, leaving the border untouched.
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
    let hint = match app.layer {
        Layer::Panes => {
            " PANES: h/j/k/l pick · Enter enter · E eco · ? help · r rescan · q detach · Esc clear "
        }
        Layer::Content => match app.focus {
            Focus::List => {
                " ITEMS: j/k move · Enter act · p yml · o override · E eco · s/R/B/f · Space mark · / filter "
            }
            Focus::Sidebar => {
                " WORKSPACES: j/k switch view · E eco · Enter act · z full · Esc panes "
            }
            Focus::Log => {
                " LOG: j/k line · / search(n/N) · L level · [/] err · S save · C clear · v/y/Y copy · G tail "
            }
        },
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

// -------------------------------------------------------------------- overlays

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

fn render_help(f: &mut Frame<'_>, full: Rect, app: &App) {
    let area = centered(full, 92, 40);
    f.render_widget(Clear, area);
    let prefix = format!("ctrl+{}", app.prefix_char);
    let text = vec![
        h("KEYBOARD - Vim-style two-layer model"),
        s(""),
        h("  PANES (default: NO window is selected)"),
        k("h/j/k/l (arrows)", "pick WORKSPACES / LOG / ITEMS window"),
        k("Enter", "enter the picked window -> CONTENT layer"),
        k("Esc", "clear filters / marks / log search / zoom"),
        s(""),
        h("  CONTENT - h/j/k/l act INSIDE the active window"),
        k("ITEMS j/k, h/l", "move selection / switch workspace"),
        k("WORKSPACES j/k/h/l", "switch workspace (view)"),
        k("z", "full screen this window (again to restore)"),
        k("LOG j/k, h/l", "move yank cursor / page up-down"),
        k("LOG g / G / End", "first line / live tail"),
        k("Esc", "back to PANES (cancels VISUAL first)"),
        s(""),
        h("  LOG: search, level filter, copy + export"),
        k("/ then n / N", "search log lines & jump next / prev match"),
        k("L", "cycle severity filter (ALL -> WARN+ -> ERROR)"),
        k("] / [", "jump to next / previous error or exception"),
        k("S", "save/export active log stream to file"),
        k("Enter", "insert blank separator line(s) at tail"),
        k(
            "C / Ctrl+L / R-click",
            "clear log / open IDEA-style LOG menu",
        ),
        k("v  then  y / Y", "VISUAL line range / yank line(s) or all"),
        s(""),
        h("  ITEM & MICROSERVICE ACTIONS"),
        k("Enter", "launch (or batch launch marked) / attach log"),
        k(
            "Space / u",
            "mark/unmark projects for batch start/stop / clear",
        ),
        k("p", "switch YML / Spring profile config (R/f/B launch)"),
        k("o", "launch overrides (profiles, yml file, port, VM)"),
        k("E", "toggle JVM Eco mode (-Xmx256m, C1 fast startup)"),
        k("B", "force reactor pre-build & launch/restart"),
        k(
            "f",
            "fast launch without compiling (falls back if classes missing)",
        ),
        k("O", "open listening service in default browser"),
        k("K", "kill port-conflict blocker & retry failed launch"),
        k("/ w b i d a s R", "filter, status filters, stop, restart"),
        k("J / M / c / Tab", "JDK / Maven / launch config pickers"),
        k(
            "r ? q Q Ctrl+C",
            "async rescan, help, detach, stop-all, exit",
        ),
        s(""),
        h(&format!(
            "  PREFIX {prefix}: h/l/j jump into a window; ? q Q g v x z b r [ still work"
        )),
        s("  ● DONE running  ◐ WORKING starting  ✖ BLOCKED failed  ○ IDLE stopped"),
        s("  Esc or Enter closes this panel"),
    ];
    let height = area.height.saturating_sub(2) as usize;
    let visible: Vec<Line> = text
        .into_iter()
        .skip(app.help_scroll)
        .take(height)
        .collect();
    let block = Block::bordered()
        .title(" HELP ")
        .border_style(Style::default().fg(ACCENT));
    f.render_widget(
        Paragraph::new(visible)
            .block(block)
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn h(text: &str) -> Line<'static> {
    Line::from(Span::styled(
        text.to_string(),
        Style::default().fg(ACCENT).bold(),
    ))
}
fn s(text: &str) -> Line<'static> {
    Line::from(Span::styled(text.to_string(), Style::default().fg(DIM)))
}
fn k(key: &str, desc: &str) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("  {:<22}", key), Style::default().fg(Color::Yellow)),
        Span::styled(desc.to_string(), Style::default()),
    ])
}

fn render_override(f: &mut Frame<'_>, full: Rect, app: &App) {
    let Some(draft) = &app.override_draft else {
        return;
    };
    let area = centered(full, 82, 19);
    f.render_widget(Clear, area);

    let active_tokens: Vec<String> = draft
        .profiles
        .split(',')
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();

    let mut lines: Vec<Line> = Vec::new();
    if draft.discovered_profiles.is_empty() {
        lines.push(Line::from(Span::styled(
            "  No application-<profile>.* files found; type profile names or YML path manually.",
            Style::default().fg(DIM),
        )));
    } else {
        let mut chip_spans = vec![Span::styled("  Profiles   ", Style::default().fg(DIM))];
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
    }
    lines.push(Line::from(""));

    let fields = [
        (
            "Active Profiles",
            &draft.profiles,
            "e.g. dev,local (←/→ toggles chips)",
        ),
        ("Server Port", &draft.port, "e.g. 8081 (--server.port)"),
        ("VM Options", &draft.vm_options, "e.g. -Xmx512m -Dfoo=bar"),
        ("Program Args", &draft.extra_args, "e.g. --debug"),
        (
            "Config File",
            &draft.config_file,
            "e.g. config/local.yml (--spring.config.additional-location)",
        ),
    ];
    for (idx, (name, val, placeholder)) in fields.iter().enumerate() {
        let selected = draft.field == idx;
        let marker = if selected { "▸ " } else { "  " };
        let label_style = if selected {
            Style::default().fg(ACCENT).bold()
        } else {
            Style::default().fg(DIM)
        };
        let value_span = if val.is_empty() {
            if selected {
                Span::styled(format!("▎{placeholder}"), Style::default().fg(DIM))
            } else {
                Span::styled((*placeholder).to_string(), Style::default().fg(DIM))
            }
        } else if selected {
            Span::styled(format!("{val}▎"), Style::default().fg(Color::Yellow).bold())
        } else {
            Span::styled((*val).clone(), Style::default())
        };
        lines.push(Line::from(vec![
            Span::styled(marker, label_style),
            Span::styled(format!("{:<16}: ", name), label_style),
            value_span,
        ]));
        lines.push(Line::from(""));
    }

    let block = Block::bordered()
        .title(format!(" LAUNCH OVERRIDES · {} ", draft.project_name))
        .title_bottom(
            " Tab/↑↓ field · ←/→ toggle profile · Ctrl+U clear · Enter save · Esc cancel ",
        )
        .border_style(Style::default().fg(ACCENT));
    f.render_widget(Paragraph::new(lines).block(block), area);
}

fn render_yml_picker(f: &mut Frame<'_>, full: Rect, app: &App) {
    let Some(picker) = &app.yml_picker else {
        return;
    };
    let area = centered(full, 86, 20);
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

    let title = if picker.items.len() <= 1 {
        format!(
            " SELECT YML / PROFILE · {} (none found, press o for custom) ",
            picker.project_name
        )
    } else {
        format!(
            " SELECT YML / PROFILE · {} ({} configs) ",
            picker.project_name,
            picker.items.len() - 1
        )
    };
    let widget = List::new(list)
        .block(
            Block::bordered()
                .title(title)
                .title_bottom(
                    " Enter select · R launch/restart · f fast-launch · B rebuild · o custom · Esc cancel ",
                )
                .border_style(Style::default().fg(ACCENT)),
        )
        .highlight_style(Style::default().add_modifier(Modifier::REVERSED))
        .highlight_symbol("▸ ");
    let mut state = ListState::default();
    state.select(Some(picker.selected.saturating_sub(offset)));
    f.render_stateful_widget(widget, area, &mut state);
}

fn render_goto(f: &mut Frame<'_>, full: Rect, app: &App) {
    let area = centered(full, 78, 24);
    f.render_widget(Clear, area);
    let items = app.goto_items();
    let height = area.height.saturating_sub(4) as usize;
    let list: Vec<ListItem> = items
        .iter()
        .skip(app.picker_selected.saturating_sub(height.saturating_sub(1)))
        .take(height)
        .map(|(label, _)| ListItem::new(Line::from(label.clone())))
        .collect();
    let block = Block::bordered()
        .title(format!(
            " GOTO  /{} ({} matches) ",
            app.goto_filter,
            items.len()
        ))
        .title_bottom(" Enter jump · Up/Down move · type to search · Esc cancel ")
        .border_style(Style::default().fg(ACCENT));
    let widget = List::new(list)
        .block(block)
        .highlight_style(Style::default().add_modifier(Modifier::REVERSED))
        .highlight_symbol("▸ ");
    let mut state = ListState::default();
    let offset = app.picker_selected.saturating_sub(height.saturating_sub(1));
    state.select(Some(app.picker_selected.saturating_sub(offset)));
    f.render_stateful_widget(widget, area, &mut state);
}

fn render_picker(f: &mut Frame<'_>, full: Rect, app: &App, title: &str) {
    let area = centered(full, 76, 18);
    f.render_widget(Clear, area);
    let items: Vec<String> = match app.mode {
        Mode::JdkPicker => app
            .inv
            .jdks
            .iter()
            .map(|j| {
                format!(
                    "{}  {}  [{}]  {}",
                    j.name,
                    j.version,
                    j.origin.label(),
                    j.home.display()
                )
            })
            .collect(),
        Mode::MavenPicker => app
            .inv
            .mavens
            .iter()
            .map(|m| {
                format!(
                    "{}  {}  [{}]  {}",
                    m.name,
                    m.version,
                    m.origin.label(),
                    m.home.display()
                )
            })
            .collect(),
        Mode::ConfigPicker => app
            .current_row()
            .and_then(|r| match r.kind {
                RowKind::App {
                    project: Some(pi), ..
                } => Some(&app.inv.projects[pi]),
                _ => None,
            })
            .map(|p| {
                p.launch_configs
                    .iter()
                    .map(|c| {
                        format!(
                            "{}  [{}]  main={}",
                            c.name,
                            c.origin,
                            c.main_class.as_deref().unwrap_or("auto")
                        )
                    })
                    .collect()
            })
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    let height = area.height.saturating_sub(2) as usize;
    let offset = app.picker_selected.saturating_sub(height.saturating_sub(1));
    let list: Vec<ListItem> = items
        .iter()
        .skip(offset)
        .take(height)
        .map(|s| {
            ListItem::new(Line::from(truncate(
                s,
                area.width.saturating_sub(4) as usize,
            )))
        })
        .collect();
    let widget = List::new(list)
        .block(
            Block::bordered()
                .title(format!(" {title} "))
                .border_style(Style::default().fg(ACCENT)),
        )
        .highlight_style(Style::default().add_modifier(Modifier::REVERSED))
        .highlight_symbol("▸ ");
    let mut state = ListState::default();
    state.select(Some(app.picker_selected.saturating_sub(offset)));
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
