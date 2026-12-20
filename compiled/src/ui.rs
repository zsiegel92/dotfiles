use crate::{
    actions::{handle, Action},
    preview::{self, Preview, Worker},
    repo::{Change, Repo, Source},
    screens::{Item, Mode, Screen},
    view,
};
use anyhow::Result;
use crossterm::{
    event::{self, Event, KeyEventKind},
    execute,
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{backend::CrosstermBackend, Terminal};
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
        if let Item::Change(Change { path, .. }) = &entry.item {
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
    // Interactive panels rely on colors for status, syntax and selection,
    // just as the legacy previews explicitly request colored output.
    crossterm::style::force_color_output(true);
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
        let mut rendered: Option<(usize, bool, Vec<ratatui::text::Line<'static>>)> = None;
        let mut cache = lru::LruCache::new(NonZeroUsize::new(64).unwrap());
        let mut status = String::new();
        let mut redraw = true;
        let started = Instant::now();
        loop {
            let screen = stack.last_mut().unwrap();
            let request = requested(screen, repo);
            if active != request {
                active = request;
                rendered = None;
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
                    if active.as_ref() == Some(&preview) {
                        rendered = None;
                    }
                    cache.put(preview, rows);
                }
            }
            let rows = active.as_ref().and_then(|p| cache.peek(p));
            let loading = active.is_some() && rows.is_none();
            if redraw {
                let spinner = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"]
                    [(started.elapsed().as_millis() / 100 % 10) as usize];
                terminal.draw(|frame| {
                    let width = view::preview_width(frame.area(), screen);
                    if let Some(rows) = rows {
                        if !rendered
                            .as_ref()
                            .is_some_and(|(w, side, _)| *w == width && *side == screen.side)
                        {
                            rendered = Some((
                                width,
                                screen.side,
                                preview::render(rows, screen.side, width),
                            ));
                        }
                    } else {
                        rendered = None;
                    }
                    view::draw(
                        frame,
                        screen,
                        rendered.as_ref().map(|(_, _, lines)| lines.as_slice()),
                        loading,
                        spinner,
                        &status,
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
                    if let Some((_, _, lines)) = &rendered {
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
                    rendered = None;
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
