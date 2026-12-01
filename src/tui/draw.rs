use super::{App, Focus, Mode, Tab};
use ratatui::layout::{Constraint, Flex, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, List, ListItem, ListState, Paragraph, Tabs, Wrap};
use ratatui::Frame;

const ACCENT: Color = Color::Rgb(255, 140, 66);
const MUTED: Color = Color::DarkGray;

fn panel(title: &str, focused: bool) -> Block<'static> {
    let border = if focused { Style::new().fg(ACCENT) } else { Style::new().fg(MUTED) };
    Block::new().borders(Borders::ALL).border_type(BorderType::Rounded).border_style(border).title(format!(" {title} "))
}

pub fn draw(frame: &mut Frame, app: &App) {
    let [title, tabs, body, status] =
        Layout::vertical([Constraint::Length(1), Constraint::Length(1), Constraint::Min(5), Constraint::Length(2)]).areas(frame.area());
    draw_title(frame, app, title);
    draw_tabs(frame, app, tabs);
    if app.project.is_none() {
        draw_welcome(frame, app, body);
    } else if app.tab.has_list() {
        let [list, form] = Layout::horizontal([Constraint::Percentage(32), Constraint::Percentage(68)]).areas(body);
        draw_list(frame, app, list);
        draw_form(frame, app, form);
    } else if app.tab == Tab::Overview {
        let [summary, form] = Layout::vertical([Constraint::Min(4), Constraint::Length(9)]).areas(body);
        draw_summary(frame, app, summary);
        draw_form(frame, app, form);
    } else {
        draw_form(frame, app, body);
    }
    draw_status(frame, app, status);
    draw_mode(frame, app);
}

fn draw_title(frame: &mut Frame, app: &App, area: Rect) {
    let mut spans = vec![Span::styled(" kiln ", Style::new().fg(Color::Black).bg(ACCENT).bold()), Span::raw(" ")];
    match &app.project {
        Some(project) => {
            let kind = if project.is_workspace { "workspace" } else { "project" };
            spans.push(Span::styled(format!("{kind} {}", project.root.display()), Style::new().fg(MUTED)));
            if project.is_workspace && matches!(app.tab, Tab::Project | Tab::Dependencies | Tab::Build) {
                spans.push(Span::raw("   editing "));
                spans.push(Span::styled(app.member_name(), Style::new().fg(ACCENT).bold()));
                spans.push(Span::styled("  ([ ] to switch)", Style::new().fg(MUTED)));
            }
        }
        None => spans.push(Span::styled(app.cwd.display().to_string(), Style::new().fg(MUTED))),
    }
    frame.render_widget(Line::from(spans), area);
}

fn draw_tabs(frame: &mut Frame, app: &App, area: Rect) {
    let tabs = app.tabs();
    let titles: Vec<String> = tabs.iter().enumerate().map(|(index, tab)| format!("{} {}", index + 1, tab.title())).collect();
    let selected = tabs.iter().position(|tab| *tab == app.tab).unwrap_or(0);
    let widget = Tabs::new(titles)
        .select(selected)
        .style(Style::new().fg(MUTED))
        .highlight_style(Style::new().fg(ACCENT).bold().add_modifier(Modifier::UNDERLINED))
        .divider(" ");
    frame.render_widget(widget, area);
}

fn draw_welcome(frame: &mut Frame, app: &App, area: Rect) {
    let text = vec![
        Line::from(""),
        Line::from(Span::styled(
            if super::has_manifest_above(&app.cwd) { "The kiln.toml here could not be loaded, see the message below." } else { "There is no kiln.toml here yet." },
            Style::new().bold(),
        )),
        Line::from(""),
        Line::from(format!("Folder: {}", app.cwd.display())),
        Line::from(""),
        Line::from(vec![Span::styled("  n  ", Style::new().fg(ACCENT).bold()), Span::raw("make a new project in a new folder")]),
        Line::from(vec![Span::styled("  i  ", Style::new().fg(ACCENT).bold()), Span::raw("set up this folder as a project (leave the name empty)")]),
        Line::from(vec![Span::styled("  q  ", Style::new().fg(ACCENT).bold()), Span::raw("quit")]),
    ];
    frame.render_widget(Paragraph::new(text).block(panel("Welcome", true)), area);
}

fn draw_summary(frame: &mut Frame, app: &App, area: Rect) {
    let Some(project) = &app.project else { return };
    let mut lines = Vec::new();
    for member in &project.members {
        let kind = match member.manifest.package.kind {
            crate::manifest::Kind::Bin => "program",
            crate::manifest::Kind::Lib => "static library",
            crate::manifest::Kind::Shared => "shared library",
        };
        let deps = member.manifest.dependencies.len() + member.manifest.dev_dependencies.len();
        lines.push(Line::from(vec![
            Span::styled(format!("  {:<22}", member.name()), Style::new().bold()),
            Span::raw(format!("{kind:<16}")),
            Span::styled(format!("{deps} dependencies"), Style::new().fg(MUTED)),
        ]));
    }
    if project.is_workspace {
        let hint = if project.members.is_empty() { "  No projects yet. Press a to create the first one." } else { "  Press a to add a project." };
        lines.push(Line::from(Span::styled(hint, Style::new().fg(MUTED))));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        format!("  {} profiles, {} features", crate::profile::profile_names(&project.profiles).len(), project.features.len()),
        Style::new().fg(MUTED),
    )));
    let title = if project.is_workspace { "Workspace" } else { "Project" };
    frame.render_widget(Paragraph::new(lines).block(panel(title, false)), area);
}

fn draw_list(frame: &mut Frame, app: &App, area: Rect) {
    let entries = app.list_entries();
    let focused = app.focus == Focus::List;
    let items: Vec<ListItem> = entries
        .iter()
        .map(|entry| {
            let mut spans = vec![Span::raw(entry.label.clone())];
            if !entry.detail.is_empty() {
                spans.push(Span::styled(format!("  {}", entry.detail), Style::new().fg(MUTED)));
            }
            ListItem::new(Line::from(spans))
        })
        .collect();
    let empty_hint = match app.tab {
        Tab::Dependencies => "No dependencies yet. Press a to add one.",
        Tab::Profiles => "Press a to add a profile.",
        Tab::Features => "No features yet. Press a to add one.",
        Tab::Toolchains => "No compilers found. Press a to add one.",
        Tab::Workspace => "No projects yet. Press a to create the first one.",
        _ => "",
    };
    let block = panel(app.tab.title(), focused);
    if items.is_empty() {
        frame.render_widget(Paragraph::new(empty_hint).style(Style::new().fg(MUTED)).wrap(Wrap { trim: true }).block(block), area);
        return;
    }
    let highlight = if focused { Style::new().fg(Color::Black).bg(ACCENT) } else { Style::new().fg(ACCENT) };
    let list = List::new(items).block(block).highlight_style(highlight).highlight_symbol("> ");
    let mut state = ListState::default().with_selected(Some(app.list_index));
    frame.render_stateful_widget(list, area, &mut state);
}

fn form_title(app: &App) -> String {
    let selected = app.list_entries().get(app.list_index).map(|entry| entry.label.clone());
    let named = |kind: &str| match &selected {
        Some(name) => format!("{kind} {name}"),
        None => kind.to_owned(),
    };
    match app.tab {
        Tab::Overview => "Build, run and test".to_owned(),
        Tab::Project => format!("Project {}", app.member_name()),
        Tab::Dependencies => named("Dependency"),
        Tab::Build => format!("Build settings, {}", selected.unwrap_or_default().to_lowercase()),
        Tab::Profiles => named("Profile"),
        Tab::Features => named("Feature"),
        Tab::Toolchains => named("Toolchain"),
        Tab::Workspace => "Workspace settings".to_owned(),
    }
}

fn draw_form(frame: &mut Frame, app: &App, area: Rect) {
    let rows = app.form_rows();
    let focused = app.focus == Focus::Form;
    let block = panel(&form_title(app), focused);
    if rows.is_empty() {
        let text = match app.tab {
            Tab::Dependencies => "Pick a dependency on the left, or press a to add one.",
            Tab::Features => "Press a to add a feature.",
            _ => "Nothing to edit here.",
        };
        frame.render_widget(Paragraph::new(text).style(Style::new().fg(MUTED)).block(block), area);
        return;
    }
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let [list_area, help_area] = Layout::vertical([Constraint::Min(1), Constraint::Length(3)]).areas(inner);
    let width = rows.iter().map(|row| row.label.len()).max().unwrap_or(10) + 2;
    let items: Vec<ListItem> = rows
        .iter()
        .map(|row| {
            let value = match &row.value {
                Some(value) => Span::raw(value.clone()),
                None => Span::styled(row.placeholder.clone(), Style::new().fg(MUTED).italic()),
            };
            ListItem::new(Line::from(vec![Span::styled(format!("{:<width$}", row.label), Style::new().bold()), value]))
        })
        .collect();
    let highlight = if focused { Style::new().bg(Color::Rgb(60, 40, 25)) } else { Style::new() };
    let list = List::new(items).highlight_style(highlight).highlight_symbol(if focused { "> " } else { "  " });
    let mut state = ListState::default().with_selected(Some(app.field_index));
    frame.render_stateful_widget(list, list_area, &mut state);
    if focused {
        if let Some(row) = rows.get(app.field_index) {
            let help = Paragraph::new(row.help.clone()).style(Style::new().fg(MUTED)).wrap(Wrap { trim: true });
            frame.render_widget(help.block(Block::new().borders(Borders::TOP).border_style(Style::new().fg(MUTED))), help_area);
        }
    }
}

fn hints(app: &App) -> &'static str {
    match &app.mode {
        Mode::Edit { .. } | Mode::Prompt { .. } => "enter save  esc cancel  lists are comma separated",
        Mode::Pick { multi: true, .. } => "space pick  enter done  esc cancel",
        Mode::Pick { .. } => "up/down choose  enter pick  esc cancel",
        Mode::Confirm { .. } => "y yes  n no",
        Mode::Help => "any key to close",
        Mode::Normal if app.project.is_none() => "n new project  i set up this folder  q quit",
        Mode::Normal if app.tab == Tab::Overview && app.project.as_ref().is_some_and(|project| project.is_workspace) => {
            "a new project  enter change  b r t build run test  ? help  q quit"
        }
        Mode::Normal => match (app.tab, app.focus) {
            (Tab::Dependencies, Focus::List) => "a add  d remove  v tests only  enter edit  [ ] project  b r t build run test  ? help  q quit",
            (Tab::Profiles | Tab::Features | Tab::Toolchains, Focus::List) => "a add  d remove  enter edit  tab next tab  b r t build run test  ? help  q quit",
            (Tab::Workspace, Focus::List) => "a new project  enter open project  right settings  b r t build run test  ? help  q quit",
            (_, Focus::List) => "up/down choose  enter edit  tab next tab  b r t build run test  ? help  q quit",
            (_, Focus::Form) => "enter change  x clear  esc back  tab next tab  b r t build run test  ? help  q quit",
        },
    }
}

fn draw_status(frame: &mut Frame, app: &App, area: Rect) {
    let [message, keys] = Layout::vertical([Constraint::Length(1), Constraint::Length(1)]).areas(area);
    if let Some((text, error)) = &app.message {
        let style = if *error { Style::new().fg(Color::Red).bold() } else { Style::new().fg(Color::Green) };
        frame.render_widget(Paragraph::new(format!(" {text}")).style(style), message);
    }
    frame.render_widget(Paragraph::new(format!(" {}", hints(app))).style(Style::new().fg(MUTED)), keys);
}

fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let [horizontal] = Layout::horizontal([Constraint::Length(width.min(area.width))]).flex(Flex::Center).areas(area);
    let [rect] = Layout::vertical([Constraint::Length(height.min(area.height))]).flex(Flex::Center).areas(horizontal);
    rect
}

fn draw_input(frame: &mut Frame, area: Rect, title: &str, hint: &str, buffer: &str, cursor: usize) {
    let rect = centered(area, 72, 6);
    frame.render_widget(Clear, rect);
    let block = panel(title, true);
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    let [input, help] = Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(inner);
    let visible = inner.width.saturating_sub(1) as usize;
    let skip = cursor.saturating_sub(visible);
    let shown: String = buffer.chars().skip(skip).collect();
    frame.render_widget(Paragraph::new(shown), input);
    frame.render_widget(Paragraph::new(hint.to_owned()).style(Style::new().fg(MUTED)).wrap(Wrap { trim: true }), help);
    frame.set_cursor_position((input.x + (cursor - skip) as u16, input.y));
}

fn draw_mode(frame: &mut Frame, app: &App) {
    let area = frame.area();
    match &app.mode {
        Mode::Normal => {}
        Mode::Edit { field, buffer, cursor, .. } => {
            let hint = match field.kind {
                super::schema::FieldKind::List => format!("{} Separate entries with commas, leave empty to clear.", field.help),
                _ => format!("{} Leave empty to clear.", field.help),
            };
            draw_input(frame, area, field.label, &hint, buffer, *cursor);
        }
        Mode::Prompt { title, hint, buffer, cursor, .. } => draw_input(frame, area, title, hint, buffer, *cursor),
        Mode::Pick { title, options, selected, multi, .. } => {
            let height = (options.len() as u16 + 2).clamp(5, area.height.saturating_sub(4));
            let rect = centered(area, 76, height);
            frame.render_widget(Clear, rect);
            let items: Vec<ListItem> = options
                .iter()
                .map(|option| {
                    let mut spans = Vec::new();
                    if *multi {
                        spans.push(Span::styled(if option.checked { "[x] " } else { "[ ] " }, Style::new().fg(ACCENT)));
                    }
                    spans.push(Span::raw(option.label.clone()));
                    if !option.detail.is_empty() {
                        spans.push(Span::styled(format!("  {}", option.detail), Style::new().fg(MUTED)));
                    }
                    ListItem::new(Line::from(spans))
                })
                .collect();
            let list = List::new(items)
                .block(panel(title, true))
                .highlight_style(Style::new().fg(Color::Black).bg(ACCENT))
                .highlight_symbol("> ");
            let mut state = ListState::default().with_selected(Some(*selected));
            frame.render_stateful_widget(list, rect, &mut state);
        }
        Mode::Confirm { message, .. } => {
            let rect = centered(area, 60, 5);
            frame.render_widget(Clear, rect);
            let text = vec![Line::from(message.clone()), Line::from(""), Line::from(Span::styled("y yes   n no", Style::new().fg(MUTED)))];
            frame.render_widget(Paragraph::new(text).block(panel("Confirm", true)), rect);
        }
        Mode::Help => {
            let rect = centered(area, 78, 23);
            frame.render_widget(Clear, rect);
            let key = |keys: &str, what: &str| Line::from(vec![Span::styled(format!("  {keys:<14}"), Style::new().fg(ACCENT).bold()), Span::raw(what.to_owned())]);
            let text = vec![
                key("tab, 1-8", "switch tabs"),
                key("up/down", "move through a list or the settings"),
                key("left/right", "move between the list and the settings"),
                key("enter, space", "change the selected setting"),
                key("x, delete", "clear the selected setting back to its default"),
                key("a", "add a dependency, profile, feature, toolchain or project"),
                key("d", "remove the selected item"),
                key("v", "move a dependency between normal and tests only"),
                key("[ and ]", "switch which project of a workspace you are editing"),
                key("enter", "on the Workspace tab, open the selected project"),
                key("b, r, t", "build, run or test with the Overview tab's profile"),
                key("f, u", "format the code, update built-in libraries"),
                key("q", "quit"),
                Line::from(""),
                Line::from(Span::styled(
                    "  Every change is saved to kiln.toml right away and checked first.",
                    Style::new().fg(MUTED),
                )),
                Line::from(Span::styled("  A change that would break the project is undone and explained here.", Style::new().fg(MUTED))),
            ];
            frame.render_widget(Paragraph::new(text).block(panel("Keys", true)), rect);
        }
    }
}
