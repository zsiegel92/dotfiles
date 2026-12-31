use crate::{
    actions::{handle, Action},
    preview::{self, Preview, Worker},
    repo::{Change, Repo, Source},
    screens::{Item, Mode, Screen},
    view,
};
use anyhow::Result;
use crossterm::{
    event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    execute,
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{backend::CrosstermBackend, Terminal};
use std::{
    collections::VecDeque,
    io,
    num::NonZeroUsize,
    path::Path,
    time::{Duration, Instant},
};

const OPTION_LOOKAHEAD: Duration = Duration::from_millis(40);

fn pressed_key(event: Event) -> Option<KeyEvent> {
    match event {
        Event::Key(key) if key.kind != KeyEventKind::Release => Some(key),
        _ => None,
    }
}

fn read_pressed_key(timeout: Duration) -> Result<Option<KeyEvent>> {
    let started = Instant::now();
    loop {
        let remaining = timeout.saturating_sub(started.elapsed());
        if !event::poll(remaining)? {
            return Ok(None);
        }
        if let Some(key) = pressed_key(event::read()?) {
            return Ok(Some(key));
        }
        if started.elapsed() >= timeout {
            return Ok(None);
        }
    }
}

fn option_arrow(code: KeyCode, shift: bool) -> KeyEvent {
    let mut modifiers = KeyModifiers::ALT;
    if shift {
        modifiers |= KeyModifiers::SHIFT;
    }
    KeyEvent::new(code, modifiers)
}

fn arrow_from_csi(sequence: &str) -> Option<KeyEvent> {
    let (body, last) = sequence.split_at(sequence.len().saturating_sub(1));
    let code = match last {
        "A" => KeyCode::Up,
        "B" => KeyCode::Down,
        "C" => KeyCode::Right,
        "D" => KeyCode::Left,
        _ => return None,
    };
    match body {
        "[" | "[1;3" | "[1;9" | "[3" | "[9" => Some(option_arrow(code, false)),
        "[1;2" | "[1;4" | "[1;10" | "[1;12" | "[4" | "[10" => Some(option_arrow(code, true)),
        _ => None,
    }
}

fn translate_option_key(key: KeyEvent, pending: &mut VecDeque<KeyEvent>) -> Result<KeyEvent> {
    if key.code != KeyCode::Esc {
        // Some macOS terminal mappings send Meta-p/n for Option arrows.
        if key
            .modifiers
            .intersects(KeyModifiers::ALT | KeyModifiers::META | KeyModifiers::SUPER)
        {
            match key.code {
                KeyCode::Char('p') => return Ok(option_arrow(KeyCode::Up, false)),
                KeyCode::Char('n') => return Ok(option_arrow(KeyCode::Down, false)),
                _ => {}
            }
        }
        return Ok(key);
    }
    // iTerm and some macOS terminals send Option-Up as ESC ESC [ A. Crossterm
    // reports that as Esc, '[', 'A', which would otherwise leave the picker.
    let Some(first) = read_pressed_key(OPTION_LOOKAHEAD)? else {
        return Ok(key);
    };
    if first.code == KeyCode::Enter {
        return Ok(KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT));
    }
    if matches!(
        first.code,
        KeyCode::Up | KeyCode::Down | KeyCode::Left | KeyCode::Right
    ) {
        return Ok(option_arrow(
            first.code,
            first.modifiers.contains(KeyModifiers::SHIFT),
        ));
    }
    if matches!(first.code, KeyCode::Char('O' | 'o')) {
        if let Some(second) = read_pressed_key(OPTION_LOOKAHEAD)? {
            if let KeyCode::Char(letter) = second.code {
                if let Some(translated) = arrow_from_csi(&format!("[{letter}")) {
                    return Ok(translated);
                }
            }
            pending.push_back(first);
            pending.push_back(second);
            return Ok(key);
        }
        pending.push_back(first);
        return Ok(key);
    }
    if first.code != KeyCode::Char('[') {
        pending.push_back(first);
        return Ok(key);
    }
    let mut sequence = String::from("[");
    let mut looked = vec![first];
    loop {
        let Some(next) = read_pressed_key(OPTION_LOOKAHEAD)? else {
            pending.extend(looked);
            return Ok(key);
        };
        looked.push(next);
        let KeyCode::Char(ch) = next.code else {
            pending.extend(looked);
            return Ok(key);
        };
        sequence.push(ch);
        if ch.is_ascii_alphabetic() || ch == '~' {
            if let Some(translated) = arrow_from_csi(&sequence) {
                return Ok(translated);
            }
            pending.extend(looked);
            return Ok(key);
        }
        if sequence.len() > 8 {
            pending.extend(looked);
            return Ok(key);
        }
    }
}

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

fn push_layer(stack: &mut Vec<Screen>, mut screen: Screen) {
    let parent = stack.last().unwrap();
    screen.hide_breadcrumbs = parent.hide_breadcrumbs;
    screen.trail = stack
        .iter()
        .rev()
        .take(2)
        .rev()
        .map(|s| format!("{} › ", s.title.chars().take(14).collect::<String>()))
        .collect();
    screen.hide_legend = parent.hide_legend;
    screen.selector = parent.selector;
    stack.push(screen);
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
    let result = (|| -> Result<()> {
        let mut terminal = Terminal::new(CrosstermBackend::new(stdout))?;
        let mut stack = vec![first];
        if stack[0].start_help {
            let help = stack[0].help();
            push_layer(&mut stack, help);
        }
        let worker = Worker::new(repo.map(Repo::worker_handle).transpose()?);
        let mut generation = 0;
        let mut active = None;
        let mut rendered: Option<(usize, bool, preview::RenderedPreview)> = None;
        let mut cache = lru::LruCache::new(NonZeroUsize::new(64).unwrap());
        let mut status = String::new();
        let mut redraw = true;
        let mut pending_keys = VecDeque::new();
        let mut reload_keys = VecDeque::new();
        let mut pending_reload: Option<std::sync::mpsc::Receiver<Result<Screen>>> = None;
        let started = Instant::now();
        loop {
            if let Some(receiver) = &pending_reload {
                match receiver.try_recv() {
                    Ok(result) => {
                        pending_reload = None;
                        pending_keys.append(&mut reload_keys);
                        match result {
                            Ok(screen) => *stack.last_mut().unwrap() = screen,
                            Err(error) => status = format!("{error:#}"),
                        }
                        generation += 1;
                        cache.clear();
                        active = None;
                        redraw = true;
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        pending_reload = None;
                        pending_keys.append(&mut reload_keys);
                        status = "Reload worker disconnected".into();
                        redraw = true;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                }
            }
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
            let loading = pending_reload.is_some() || active.is_some() && rows.is_none();
            if redraw {
                let spinner = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"]
                    [(started.elapsed().as_millis() / 100 % 10) as usize];
                terminal.draw(|frame| {
                    let width = view::preview_width(frame.area(), screen, !status.is_empty());
                    let side = screen.diff_side_by_side(frame.area().width);
                    if let Some(rows) = rows.filter(|_| pending_reload.is_none()) {
                        if !rendered.as_ref().is_some_and(|(w, rendered_side, _)| {
                            *w == width && *rendered_side == side
                        }) {
                            rendered = Some((width, side, preview::render(rows, side, width)));
                        }
                    } else {
                        rendered = None;
                    }
                    view::draw(
                        frame,
                        screen,
                        rendered
                            .as_ref()
                            .map(|(_, _, preview)| preview.lines.as_slice()),
                        loading,
                        spinner,
                        &status,
                    );
                })?;
            }
            let key = if let Some(key) = pending_keys.pop_front() {
                key
            } else {
                if !event::poll(Duration::from_millis(50))? {
                    redraw = loading;
                    continue;
                }
                let input = event::read()?;
                if matches!(input, Event::Resize(..)) {
                    redraw = true;
                    continue;
                }
                let Some(key) = pressed_key(input) else {
                    continue;
                };
                key
            };
            let key = translate_option_key(key, &mut pending_keys)?;
            redraw = true;
            if pending_reload.is_some() {
                if key.code == KeyCode::Esc
                    || (key.code == KeyCode::Char('c')
                        && key.modifiers.contains(KeyModifiers::CONTROL))
                {
                    pending_reload = None;
                    reload_keys.clear();
                    stack.pop();
                    if stack.is_empty() {
                        break;
                    }
                    active = None;
                } else {
                    reload_keys.push_back(key);
                }
                continue;
            }
            status.clear();
            if let Mode::Pager = stack.last().unwrap().mode {
                if let event::KeyCode::Char(direction @ ('n' | 'N')) = key.code {
                    if let Some((_, _, lines)) = &rendered {
                        let screen = stack.last_mut().unwrap();
                        let hunks = lines
                            .lines
                            .iter()
                            .enumerate()
                            .filter(|(_, line)| {
                                line.spans
                                    .first()
                                    .is_some_and(|span| span.content.contains('┐'))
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
            let anchor = if key.code == KeyCode::Enter
                || (key.code == KeyCode::Char('d') && key.modifiers.contains(KeyModifiers::CONTROL))
            {
                active
                    .as_ref()
                    .zip(rendered.as_ref())
                    .and_then(|(preview, (_, _, rendered))| {
                        let location = rendered.location_at(stack.last().unwrap().scroll)?;
                        Some(preview::Anchor { preview, location })
                    })
            } else {
                None
            };
            match handle(stack.last_mut().unwrap(), key, repo, cwd, anchor) {
                Ok(Action::ToggleBreadcrumbs) => {
                    for layer in &mut stack {
                        layer.hide_breadcrumbs = !layer.hide_breadcrumbs;
                    }
                }
                Ok(Action::SetLegend(visible)) => {
                    if matches!(stack.last().unwrap().mode, Mode::Help) {
                        let help = stack.pop().unwrap();
                        stack.last_mut().unwrap().selector = help.selector;
                    }
                    for screen in &mut stack {
                        screen.hide_legend = !visible;
                    }
                }
                Ok(Action::Stay) => {}
                Ok(Action::Pop) => {
                    let child = stack.pop().unwrap();
                    if let Some(parent) = stack.last_mut() {
                        parent.selector = child.selector;
                    }
                    if stack.is_empty() {
                        break;
                    }
                }
                Ok(Action::Push(screen)) => {
                    push_layer(&mut stack, *screen);
                }
                Ok(Action::Refresh) => {
                    terminal.draw(|frame| {
                        view::draw(
                            frame,
                            stack.last_mut().unwrap(),
                            None,
                            true,
                            "⠋",
                            "Refreshing…",
                        );
                    })?;
                    let screen = stack.last_mut().unwrap();
                    if matches!(screen.mode, Mode::Explorer { .. }) {
                        let mut next = screen.clone();
                        let worker_repo = repo.map(Repo::worker_handle).transpose()?;
                        let (send, receive) = std::sync::mpsc::channel();
                        pending_reload = Some(receive);
                        std::thread::spawn(move || {
                            let result = next.reload(worker_repo.as_ref()).map(|()| next);
                            let _ = send.send(result);
                        });
                    } else if let Err(error) = screen.reload(repo) {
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
