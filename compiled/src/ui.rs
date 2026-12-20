use crate::{
    actions::{handle, Action},
    preview::{self, Preview, Worker},
    repo::{Repo, Source},
    screens::{Item, Mode, Screen},
};
use anyhow::Result;
use crossterm::{
    event::{self, Event, KeyEventKind},
    execute,
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout},
    style::{Color, Style},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap},
    Terminal,
};
use std::{
    io,
    num::NonZeroUsize,
    path::Path,
    time::{Duration, Instant},
};
fn requested(screen: &Screen, repo: Option<&Repo>) -> Option<Preview> {
    let entry = screen.current()?;
    if let Mode::Changes {
        file_preview: true, ..
    } = screen.mode
    {
        if let Item::Change(path, _, _) = &entry.item {
            return Some(Preview::File {
                path: repo?.root.join(path),
                source: Source::Worktree,
                directory: false,
            });
        }
    }
    Some(entry.preview.clone())
}

pub fn run_ui(first: Screen, repo: Option<&Repo>, cwd: &Path) -> Result<()> {
    terminal::enable_raw_mode()?;
    let mut stdout = io::stdout();
    if let Err(error) = execute!(stdout, EnterAlternateScreen) {
        terminal::disable_raw_mode()?;
        return Err(error.into());
    }
    let result = (|| {
        let mut terminal = Terminal::new(CrosstermBackend::new(stdout))?;
        let mut stack = vec![first];
        let worker = Worker::new(repo.map(Repo::worker_handle).transpose()?);
        let mut generation = 0;
        let mut active = None;
        let mut cache = lru::LruCache::new(NonZeroUsize::new(64).unwrap());
        let mut status = String::new();
        let mut redraw = true;
        let started = Instant::now();
        loop {
            let screen = stack.last_mut().unwrap();
            let request = requested(screen, repo);
            if active != request {
                active = request;
                let mut work = Vec::new();
                if let Some(preview) = &active {
                    if cache.get(preview).is_none() {
                        work.push(preview.clone());
                    }
                    if !matches!(
                        screen.mode,
                        Mode::Changes {
                            file_preview: true,
                            ..
                        }
                    ) {
                        for pos in [screen.cursor.checked_sub(1), screen.cursor.checked_add(1)]
                            .into_iter()
                            .flatten()
                        {
                            if let Some(entry) =
                                screen.matches.get(pos).and_then(|i| screen.entries.get(*i))
                            {
                                if cache.peek(&entry.preview).is_none()
                                    && !work.contains(&entry.preview)
                                {
                                    work.push(entry.preview.clone());
                                }
                            }
                        }
                    }
                }
                worker.send.send((generation, work))?;
            }
            while let Ok((epoch, preview, rows)) = worker.receive.try_recv() {
                if epoch == generation {
                    redraw = true;
                    cache.put(preview, rows);
                }
            }
            let rows = active.as_ref().and_then(|p| cache.peek(p));
            let loading = active.is_some() && rows.is_none();
            if redraw {
                terminal.draw(|frame| {
                    let outer = Layout::vertical([
                        Constraint::Length(3),
                        Constraint::Length(3),
                        Constraint::Min(3),
                        Constraint::Length(1),
                    ])
                    .split(frame.area());
                    let title = match &screen.mode {
                        Mode::Explorer {
                            current,
                            recursive,
                            sort,
                            ..
                        } => format!(
                            "{} · {} · {}",
                            current.display(),
                            if *recursive { "recursive" } else { "shallow" },
                            ["name", "modified", "added"][*sort]
                        ),
                        Mode::Changes {
                            filter,
                            content_mode,
                            ..
                        } => format!(
                            "{} · {} · {}",
                            screen.title,
                            ["all", "a", "d", "m"][*filter],
                            if *content_mode { "content" } else { "filename" }
                        ),
                        _ => screen.title.clone(),
                    };
                    frame.render_widget(
                        Paragraph::new(format!("> {}", screen.query))
                            .block(Block::default().borders(Borders::ALL).title(title)),
                        outer[0],
                    );
                    frame.render_widget(
                        Paragraph::new(screen.header()).wrap(Wrap { trim: true }),
                        outer[1],
                    );
                    let full_pager = matches!(screen.mode, Mode::Pager { changeset: false });
                    let panels = Layout::default()
                        .direction(if outer[2].width < 90 {
                            Direction::Vertical
                        } else {
                            Direction::Horizontal
                        })
                        .constraints([
                            Constraint::Percentage(if full_pager { 0 } else { screen.selector }),
                            Constraint::Percentage(if full_pager {
                                100
                            } else {
                                100 - screen.selector
                            }),
                        ])
                        .split(outer[2]);
                    let list = screen
                        .matches
                        .iter()
                        .map(|&i| {
                            let entry = &screen.entries[i];
                            let mark = if let Mode::Stage { selected, .. } = &screen.mode {
                                if let Item::Change(path, _, staged) = &entry.item {
                                    format!(
                                        "{} {} ",
                                        if selected.contains(path) {
                                            "●"
                                        } else {
                                            "○"
                                        },
                                        if *staged { "staged" } else { "unstaged" }
                                    )
                                } else {
                                    String::new()
                                }
                            } else {
                                String::new()
                            };
                            ListItem::new(format!("{mark}{}", entry.label))
                        })
                        .collect::<Vec<_>>();
                    let mut state = ListState::default()
                        .with_selected((!screen.matches.is_empty()).then_some(screen.cursor));
                    if !full_pager {
                        frame.render_stateful_widget(
                            List::new(list)
                                .block(Block::default().borders(Borders::ALL).title(format!(
                                    "{}/{}",
                                    screen.matches.len(),
                                    screen.entries.len()
                                )))
                                .highlight_symbol("› ")
                                .highlight_style(
                                    Style::default().fg(Color::Cyan).bg(Color::DarkGray),
                                ),
                            panels[0],
                            &mut state,
                        );
                    }
                    let lines = rows
                        .map(|r| {
                            preview::render(
                                r,
                                screen.side,
                                panels[1].width.saturating_sub(2) as usize,
                            )
                        })
                        .unwrap_or_else(|| {
                            if active.is_some() {
                                vec![ratatui::text::Line::raw(format!(
                                    "{} Loading…",
                                    ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"]
                                        [(started.elapsed().as_millis() / 100 % 10) as usize]
                                ))]
                            } else {
                                vec![]
                            }
                        });
                    screen.scroll = screen.scroll.min(lines.len().saturating_sub(1));
                    frame.render_widget(
                        Paragraph::new(lines)
                            .block(
                                Block::default()
                                    .borders(Borders::ALL)
                                    .title(if screen.side {
                                        " side-by-side "
                                    } else {
                                        " preview "
                                    }),
                            )
                            .scroll((screen.scroll.min(u16::MAX as usize) as u16, 0))
                            .wrap(Wrap { trim: false }),
                        panels[1],
                    );
                    frame.render_widget(
                        Paragraph::new(status.as_str()).style(Style::default().fg(Color::Yellow)),
                        outer[3],
                    );
                })?;
            }
            if !event::poll(Duration::from_millis(50))? {
                redraw = loading;
                continue;
            }
            let event = event::read()?;
            redraw = true;
            let Event::Key(key) = event else {
                continue;
            };
            if key.kind == KeyEventKind::Release {
                continue;
            }
            status.clear();
            if let Mode::Pager { changeset: false } = stack.last().unwrap().mode {
                if let event::KeyCode::Char(direction @ ('n' | 'N')) = key.code {
                    if let Some(rows) = active.as_ref().and_then(|p| cache.peek(p)) {
                        let width = terminal.size()?.width.saturating_sub(2) as usize;
                        let lines = preview::render(rows, true, width);
                        let screen = stack.last_mut().unwrap();
                        let hunks = lines
                            .iter()
                            .enumerate()
                            .filter(|(_, line)| {
                                line.spans
                                    .first()
                                    .is_some_and(|span| span.content.starts_with("@@"))
                            })
                            .map(|(i, _)| i);
                        if let Some(index) = if direction == 'n' {
                            hunks.filter(|&i| i > screen.scroll).min()
                        } else {
                            hunks.filter(|&i| i < screen.scroll).max()
                        } {
                            screen.scroll = index;
                        }
                    }
                    continue;
                }
            }
            match handle(stack.last_mut().unwrap(), key, repo, cwd) {
                Ok(Action::Stay) => {}
                Ok(Action::Pop) => {
                    stack.pop();
                    if stack.is_empty() {
                        break;
                    }
                }
                Ok(Action::Push(screen)) => stack.push(*screen),
                Ok(Action::Refresh) => {
                    if let Err(error) = stack.last_mut().unwrap().refresh(repo) {
                        status = format!("{error:#}");
                    }
                    generation += 1;
                    active = None;
                    let mutable = cache
                        .iter()
                        .filter(|(preview, _)| !preview.immutable())
                        .map(|(preview, _)| preview.clone())
                        .collect::<Vec<_>>();
                    for preview in mutable {
                        cache.pop(&preview);
                    }
                }
                Err(error) => status = format!("{error:#}"),
            }
        }
        Ok(())
    })();
    let _ = terminal::disable_raw_mode();
    let _ = execute!(io::stdout(), LeaveAlternateScreen, crossterm::cursor::Show);
    result
}
