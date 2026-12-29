use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEvent, MouseEventKind,
};

/// Clean, single-layer semantic actions for tspb v2.
///
/// No tmux prefix chords, no empty PANES layer: keys map directly to intuitive
/// actions interpreted by the currently focused pane (`Services` or `Log`) or
/// active modal (`ProfilePicker`, `ConfigDrawer`, `ActionPalette`, `Help`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    None,
    /// Key-up / auto-repeat / mouse-move pseudo-events dropped before the state machine.
    Ignored,
    /// `(stop_all_managed_before_leaving)`
    Quit(bool),
    /// `Tab` / `BackTab`: switch focus between Services and Live Log (or fields in ConfigDrawer).
    SwitchPane,
    Tab,
    BackTab,
    /// `1` / `2`: switch top view tabs (`Services` / `Running`).
    ViewTab(usize),
    /// `j/k` or `Up/Down`.
    Move(i32),
    /// `h/l` or `Left/Right`.
    MoveHorizontal(i32),
    PageUp,
    PageDown,
    Home,
    End,
    Enter,
    Esc,
    /// Inline text editing actions (Filter, LogSearch, ActionPalette, ConfigDrawer).
    Char(char),
    Backspace,
    ClearInput,
    /// `/` inline filter (Services) or search (Log).
    Search,
    /// `?` compact 1-screen help sheet.
    Help,
    /// `z` full-screen / restore active pane.
    Zoom,
    /// `x` or `:` Context Action Palette (all advanced/low-frequency actions).
    Palette,
    /// `s` stop selected/marked service (with confirmation).
    Stop,
    /// `r` / `R` restart selected/marked service (or apply & restart inside ProfilePicker).
    Restart,
    /// `p` quick Profile / YML switcher.
    ProfilePicker,
    /// `c`: Unified Run Config Drawer in Services / ProfilePicker, or Clear Log in Log.
    ConfigOrClear,
    /// `C` / `Ctrl+L`: explicitly clear active log stream.
    ClearLog,
    /// `Space`: toggle multi-select mark on a service.
    ToggleMark,
    /// `n` / `N`: next / previous match in Log search.
    SearchNext,
    SearchPrev,
    /// `L`: cycle Log severity filter (`ALL -> WARN+ -> ERROR`).
    CycleLogLevel,
    /// `]` / `[`: jump to next / previous error or exception line in Log.
    NextError,
    PrevError,
    /// `v`: toggle visual line selection in Log.
    Visual,
    /// `y` / `Y`: yank current line (or selection) / all log lines.
    CopyLine,
    CopyAll,
    /// `S`: save/export active log stream to a `.log` file.
    SaveLog,
    Mouse(MouseEvent),
}

fn is_ctrl(k: &KeyEvent) -> bool {
    k.modifiers.contains(KeyModifiers::CONTROL)
}

fn plain(k: &KeyEvent) -> bool {
    !k.modifiers.intersects(
        KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER | KeyModifiers::HYPER,
    )
}

pub fn translate(ev: Event, editing: bool) -> Action {
    match ev {
        // Win32 reports key-down (Press) AND key-up (Release) for every keystroke;
        // enhanced terminals also emit Repeat while held. Only Press is a user action.
        Event::Key(k) if !matches!(k.kind, KeyEventKind::Press) => Action::Ignored,
        Event::Mouse(m) if matches!(m.kind, MouseEventKind::Moved) => Action::Ignored,
        Event::Mouse(m) => Action::Mouse(m),
        Event::Resize(_, _) => Action::None,
        Event::Key(k) => translate_key(k, editing),
        _ => Action::None,
    }
}

fn translate_key(k: KeyEvent, editing: bool) -> Action {
    // Ctrl+C always exits cleanly, even mid-edit.
    if is_ctrl(&k) && matches!(k.code, KeyCode::Char('c')) {
        return Action::Quit(false);
    }

    if editing {
        if is_ctrl(&k) && matches!(k.code, KeyCode::Char('u') | KeyCode::Char('l')) {
            return Action::ClearInput;
        }
        return match k.code {
            KeyCode::Esc => Action::Esc,
            KeyCode::Enter => Action::Enter,
            KeyCode::Tab => Action::Tab,
            KeyCode::BackTab => Action::BackTab,
            KeyCode::Backspace => Action::Backspace,
            KeyCode::Up => Action::Move(-1),
            KeyCode::Down => Action::Move(1),
            KeyCode::Left => Action::MoveHorizontal(-1),
            KeyCode::Right => Action::MoveHorizontal(1),
            KeyCode::Char(c) if plain(&k) || k.modifiers.contains(KeyModifiers::SHIFT) => {
                Action::Char(c)
            }
            _ => Action::None,
        };
    }

    if is_ctrl(&k) {
        return match k.code {
            KeyCode::Char('f') | KeyCode::Char('d') => Action::PageDown,
            KeyCode::Char('u') | KeyCode::Char('b') => Action::PageUp,
            KeyCode::Char('l') => Action::ClearLog,
            _ => Action::None,
        };
    }

    match k.code {
        KeyCode::Tab | KeyCode::BackTab => Action::SwitchPane,
        KeyCode::Char('1') => Action::ViewTab(0),
        KeyCode::Char('2') => Action::ViewTab(1),
        KeyCode::Char('j') | KeyCode::Down => Action::Move(1),
        KeyCode::Char('k') | KeyCode::Up => Action::Move(-1),
        KeyCode::Char('h') | KeyCode::Left => Action::MoveHorizontal(-1),
        KeyCode::Char('l') | KeyCode::Right => Action::MoveHorizontal(1),
        KeyCode::PageDown => Action::PageDown,
        KeyCode::PageUp => Action::PageUp,
        KeyCode::Home | KeyCode::Char('g') => Action::Home,
        KeyCode::End | KeyCode::Char('G') | KeyCode::Char('F') => Action::End,
        KeyCode::Enter => Action::Enter,
        KeyCode::Esc => Action::Esc,
        KeyCode::Backspace => Action::Backspace,
        KeyCode::Char('/') => Action::Search,
        KeyCode::Char('?') => Action::Help,
        KeyCode::Char('z') => Action::Zoom,
        KeyCode::Char('x') | KeyCode::Char(':') => Action::Palette,
        KeyCode::Char('q') => Action::Quit(false),
        KeyCode::Char('Q') => Action::Quit(true),
        KeyCode::Char('s') => Action::Stop,
        KeyCode::Char('r') | KeyCode::Char('R') => Action::Restart,
        KeyCode::Char('p') => Action::ProfilePicker,
        KeyCode::Char('c') => Action::ConfigOrClear,
        KeyCode::Char('C') => Action::ClearLog,
        KeyCode::Char(' ') => Action::ToggleMark,
        KeyCode::Char('n') => Action::SearchNext,
        KeyCode::Char('N') => Action::SearchPrev,
        KeyCode::Char('L') => Action::CycleLogLevel,
        KeyCode::Char(']') => Action::NextError,
        KeyCode::Char('[') => Action::PrevError,
        KeyCode::Char('v') => Action::Visual,
        KeyCode::Char('y') => Action::CopyLine,
        KeyCode::Char('Y') => Action::CopyAll,
        KeyCode::Char('S') => Action::SaveLog,
        _ => Action::None,
    }
}
