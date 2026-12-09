//! The worktree card: drawn in the composer's place while the open session's
//! worktree waits on the reader.
//!
//! Three cards. The approval card lists what the setup would run, host commands
//! first and in the warning colour, because they run as the user outside every
//! sandbox. The failure card shows the message the build stored (the command,
//! how it ended, the end of its output) and where the full log is. The merge
//! card shows a merge that stopped in the tree: the conflicted files, a failed
//! check, or a refusal from the main checkout. Each ends
//! with its keys; `state::worktree` builds the lines and `App::worktree_key`
//! takes the keys.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::tui::state::worktree::{Card, CardLine};
use crate::tui::theme;

/// Cells kept clear inside each edge, as the composer does.
const PAD_X: u16 = 1;
/// The width of a field's label column.
const LABEL_WIDTH: usize = 9;

pub fn draw(frame: &mut Frame, area: Rect, card: Card, lines: &[CardLine]) {
    if area.height == 0 || area.width == 0 {
        return;
    }
    let surface = theme::composer_surface();
    frame.render_widget(Paragraph::new("").style(surface), area);
    let content = Rect {
        x: area.x.saturating_add(PAD_X),
        y: area.y.saturating_add(1),
        width: area.width.saturating_sub(PAD_X * 2),
        height: area.height.saturating_sub(2),
    };
    let rows: Vec<Line<'static>> = lines.iter().map(|line| render(card, line)).collect();
    frame.render_widget(Paragraph::new(rows).style(surface), content);
}

fn render(card: Card, line: &CardLine) -> Line<'static> {
    let surface = theme::composer_surface();
    let muted = surface.fg(theme::INK_MUTED);
    match line {
        CardLine::Title(text) => {
            let ink = match card {
                Card::Approval | Card::Merge => theme::WARN,
                Card::Failed => theme::DANGER,
            };
            Line::from(Span::styled(
                text.clone(),
                surface.fg(ink).add_modifier(Modifier::BOLD),
            ))
        }
        CardLine::Field(label, text) => Line::from(vec![
            Span::styled(format!("{label:<LABEL_WIDTH$}"), muted),
            Span::styled(text.clone(), surface),
        ]),
        CardLine::Warning(text) => Line::from(Span::styled(text.clone(), surface.fg(theme::WARN))),
        CardLine::Command(text) => Line::from(vec![
            Span::styled(format!("{:LABEL_WIDTH$}$ ", ""), muted),
            Span::styled(text.clone(), surface.fg(theme::CODE_INK)),
        ]),
        CardLine::Output(text) => Line::from(Span::styled(text.clone(), surface)),
        CardLine::Keys(text) => Line::from(Span::styled(text.clone(), keys_style(muted))),
    }
}

fn keys_style(base: Style) -> Style {
    base.add_modifier(Modifier::ITALIC)
}
