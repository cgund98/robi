//! Colour and style for the terminal front end.
//!
//! One constant per token in
//! `docs/src/design/shell/visual-style.md`, so the two front ends stay one
//! product: a change there is a change here, and neither invents a hex.
//!
//! Truecolor is assumed. A terminal that does not advertise
//! `COLORTERM=truecolor` still gets these RGB values; the open decision in the
//! T0 plan covers adding a 256-colour fallback.

use ratatui::style::{Color, Modifier, Style};

/// `0xRRGGBB` as a terminal colour.
///
/// `const` so every token below is a compile-time value, and a typo in the
/// token table cannot reach a running frame.
const fn rgb(hex: u32) -> Color {
    Color::Rgb(
        ((hex >> 16) & 0xff) as u8,
        ((hex >> 8) & 0xff) as u8,
        (hex & 0xff) as u8,
    )
}

// Surfaces.

/// `--bg-canvas`: the transcript background.
pub const BG_CANVAS: Color = rgb(0x0b0b0b);
/// `--bg-sidebar`: the legacy two-column sidebar. Unused by the TUI layout.
pub const BG_SIDEBAR: Color = rgb(0x1f1f1e);
/// `--bg-surface`: the composer field, elevated chips.
pub const BG_SURFACE: Color = rgb(0x1f1f1e);
/// `--bg-surface-hover`: a hovered row or control.
pub const BG_SURFACE_HOVER: Color = rgb(0x282827);
/// `--bg-surface-active`: a selected row, a pressed toggle.
pub const BG_SURFACE_ACTIVE: Color = rgb(0x333333);
/// `--bg-row`: file rows inside the edit summary widget.
pub const BG_ROW: Color = rgb(0x303030);
/// The band under a user message: the faint blue the token had before it went
/// grey.
///
/// `--bg-user` was `#15202c` until the webview swapped it for `#181817`, and the
/// swap is why a user message and a tool call stopped being telling apart in a
/// terminal: two near-black bands, one pixel of value apart. This is the older
/// value, which is `--accent` at about one part in eight over the canvas.
pub const BG_USER: Color = rgb(0x15202c);
/// The band under a tool call: the faint orange the card's rail used to wear.
///
/// `--mode-plan`'s `#e39a3c` at about one part in eight over the canvas, so the
/// two bands differ in hue rather than in how bright they are. Warm is the card,
/// cool is the message; the rest of the frame is near-black and neither.
pub const BG_CARD: Color = rgb(0x251c11);
/// `--code-bg`: an inline code chip, and a fenced block inside prose.
pub const CODE_BG: Color = rgb(0x1a1a19);

// Ink.

/// `--ink`: primary body text, warm rather than pure white.
pub const INK: Color = rgb(0xc3c2b8);
/// `--ink-strong`: titles and emphasis.
pub const INK_STRONG: Color = rgb(0xecece8);
/// `--ink-bright`: assistant prose, and the user bubble's text.
pub const INK_BRIGHT: Color = rgb(0xf7f6f2);
/// `--ink-muted`: labels, timestamps, activity lines.
pub const INK_MUTED: Color = rgb(0x8a8983);
/// `--ink-faint`: placeholders and disabled controls.
pub const INK_FAINT: Color = rgb(0x5c5c57);
/// `--code-ink`: inline code text.
pub const CODE_INK: Color = rgb(0xd4d3cb);

// Accent and state.

/// `--accent`: focus, links, active status. State, never decoration.
pub const ACCENT: Color = rgb(0x55a2fb);
/// `--accent-muted`: accent on dark fills.
pub const ACCENT_MUTED: Color = rgb(0x3a6fa8);
/// `--rule`: a hairline separator.
pub const RULE: Color = rgb(0x2a2a28);
/// `--danger`: a destructive action or a failed tool.
pub const DANGER: Color = rgb(0xe56767);
/// `--success`: a completed tool or an applied edit.
pub const SUCCESS: Color = rgb(0x6fbf7a);
/// `--warn`: reject-with-reason copy.
pub const WARN: Color = rgb(0xe8c547);

// Modes, diffs, find.

/// `--mode-ask`.
pub const MODE_ASK: Color = rgb(0x6fbf7a);
/// `--mode-plan`.
pub const MODE_PLAN: Color = rgb(0xe39a3c);
/// `--diff-add`: `+N` line counts.
pub const DIFF_ADD: Color = rgb(0x5db27b);
/// `--diff-del`: `-N` line counts.
pub const DIFF_DEL: Color = rgb(0xc46b6b);
/// `--find-hit`: a find-in-document match.
pub const FIND_HIT: Color = rgb(0x6b5416);
/// `--find-hit-current`: the active match.
pub const FIND_HIT_CURRENT: Color = rgb(0xe39a3c);

/// The frame background. Every cell the view paints sits on this.
/// The landing page's greeting. `--mode-ask`, the tokens' one green, so a new
/// chat opens in the same colour the desktop shell gives it.
pub fn landing_greeting() -> Style {
    Style::default().bg(BG_CANVAS).fg(MODE_ASK)
}

pub fn canvas() -> Style {
    Style::default().bg(BG_CANVAS).fg(INK)
}

/// Assistant prose.
pub fn prose() -> Style {
    Style::default().bg(BG_CANVAS).fg(INK_BRIGHT)
}

/// A user message: a raised band, the peer of a tool call's card.
pub fn user_bubble() -> Style {
    Style::default().bg(BG_USER).fg(INK_BRIGHT)
}

/// The ink a message's rail wears, from the mode that produced the turn.
///
/// One function so the transcript, the composer and the facts row cannot
/// disagree about what a mode looks like. Agent is `--accent`, the product's
/// blue, because there is no `--mode-agent` token and inventing a value the
/// design's palette does not have would put one front end ahead of the other.
pub fn mode_ink(mode: crate::domain::chat_session::model::AgentMode) -> Color {
    use crate::domain::chat_session::model::AgentMode;
    match mode {
        AgentMode::Ask => MODE_ASK,
        AgentMode::Plan => MODE_PLAN,
        AgentMode::Agent => ACCENT,
    }
}

/// One muted line: a tool call, a hint, a timestamp.
pub fn muted() -> Style {
    Style::default().bg(BG_CANVAS).fg(INK_MUTED)
}

/// The header's product mark and separators.
pub fn faint() -> Style {
    Style::default().bg(BG_CANVAS).fg(INK_FAINT)
}

/// The header's workspace name and session title.
pub fn strong() -> Style {
    Style::default().bg(BG_CANVAS).fg(INK_STRONG)
}

/// A divider row, such as **Context compacted**.
pub fn divider() -> Style {
    Style::default().bg(BG_CANVAS).fg(INK_FAINT)
}

/// A notice that reports a failure.
pub fn error() -> Style {
    Style::default()
        .bg(BG_CANVAS)
        .fg(DANGER)
        .add_modifier(Modifier::BOLD)
}

/// A notice that reports a startup fact.
pub fn info() -> Style {
    Style::default().bg(BG_CANVAS).fg(ACCENT)
}

/// A tool call's card: a band of its own, with no drawn border.
///
/// `BG_CARD` rather than `CODE_BG` so the card's surface is one thing from its
/// padding row to its last line. An inline code chip is `CODE_BG`, which is a
/// neutral near-black, and a card painted in it read as canvas with faint text on
/// it.
pub fn tool_card() -> Style {
    Style::default().bg(BG_CARD).fg(CODE_INK)
}

/// The composer band: the same raised surface a tool card uses, so "this is a
/// surface" means one thing in the whole frame.
pub fn composer_surface() -> Style {
    Style::default().bg(BG_SURFACE).fg(INK_BRIGHT)
}

/// The composer's metadata row: mode, model, provider, effort, and the meter.
pub fn composer_status() -> Style {
    Style::default().bg(BG_SURFACE).fg(INK_MUTED)
}

/// The mode word on the composer's facts row: the mode's own ink, on the band's
/// own surface, so the row is a label rather than a break in the band.
pub fn facts_mode(mode: crate::domain::chat_session::model::AgentMode) -> Style {
    Style::default().bg(BG_SURFACE).fg(mode_ink(mode))
}

/// The header's activity segment. `--ink-muted`, the same tone as a timestamp:
/// state the user can glance at, not state that competes with the title.
pub fn activity() -> Style {
    Style::default().bg(BG_CANVAS).fg(INK_MUTED)
}

/// The footer progress widget's track. `--ink-faint`, the tone
/// `visual-style.md` gives a running agent's spinner track.
pub fn progress_track() -> Style {
    Style::default().bg(BG_CANVAS).fg(INK_FAINT)
}

/// The lit cell of the footer progress widget: the spinner's leading edge,
/// which `visual-style.md` puts in `--ink`.
pub fn progress_head() -> Style {
    Style::default().bg(BG_CANVAS).fg(INK)
}

/// The transcript scrollbar's track: `--rule`, dark enough that a full-height
/// track reads as the gutter's edge rather than as a second rule.
pub fn scroll_track() -> Style {
    Style::default().bg(BG_CANVAS).fg(RULE)
}

/// The transcript scrollbar's thumb: `--ink-faint`, the same quiet grey as a
/// card's rail, so the bar answers "where am I" without competing with prose.
pub fn scroll_thumb() -> Style {
    Style::default().bg(BG_CANVAS).fg(INK_FAINT)
}

/// The caret drawn at the end of streaming text.
pub fn caret() -> Style {
    Style::default().bg(BG_CANVAS).fg(ACCENT)
}

// Markdown. One function per construct `tui/state/markdown.rs` asks for, so the
// assistant's prose is styled from this file and nowhere else.

/// A markdown heading. Weight replaces the `#` marker; level 1 also underlines,
/// which is the only distinction a terminal has left after brightness.
pub fn markdown_heading(level: u8) -> Style {
    let style = Style::default()
        .bg(BG_CANVAS)
        .fg(INK_STRONG)
        .add_modifier(Modifier::BOLD);
    if level <= 1 {
        style.add_modifier(Modifier::UNDERLINED)
    } else {
        style
    }
}

/// A link's label and its appended destination. `--accent`, underlined, so it
/// reads as something the reader could open even though a terminal cannot.
pub fn markdown_link() -> Style {
    Style::default()
        .bg(BG_CANVAS)
        .fg(ACCENT)
        .add_modifier(Modifier::UNDERLINED)
}

/// A blockquote's `>` prefix and its body.
pub fn markdown_quote() -> Style {
    Style::default()
        .bg(BG_CANVAS)
        .fg(INK_MUTED)
        .add_modifier(Modifier::ITALIC)
}

/// A table's header row. On the canvas, because the box-drawing border already
/// delimits the cell and a band would fight it.
pub fn markdown_table_header() -> Style {
    Style::default()
        .bg(BG_CANVAS)
        .fg(INK_STRONG)
        .add_modifier(Modifier::BOLD)
}

/// An ordinary table cell: the prose ink, one step quieter than a body sentence.
pub fn markdown_table_cell() -> Style {
    Style::default().bg(BG_CANVAS).fg(INK)
}

/// A table's box-drawing border. `--ink-faint`, the hairline tone, so the box
/// frames the data without competing with it.
pub fn markdown_table_border() -> Style {
    Style::default().bg(BG_CANVAS).fg(INK_FAINT)
}

/// A GFM alert (`> [!NOTE]`) heading and body. `--warn`: it is a callout, and
/// the accent is already the link's.
pub fn markdown_alert() -> Style {
    Style::default().bg(BG_CANVAS).fg(WARN)
}

/// A tool card's heading. Gray rather than the card's bright ink, so the name
/// of the tool reads as a label and the command below it is what stands out.
pub fn tool_card_heading() -> Style {
    Style::default().bg(BG_CARD).fg(INK_MUTED)
}

/// The background of a selected block.
///
/// Every row of the selection wears it, whatever kind of block it is: a band that
/// was already raised steps up to the hover tone, and prose on the canvas steps up
/// from the canvas. One tone for both is what makes "this is selected" read the
/// same on a message, a paragraph, and a card.
pub const BG_SELECTED: Color = BG_SURFACE_HOVER;

/// A selected block's background, with the row's own foreground kept.
pub fn selected(base: Style) -> Style {
    base.bg(BG_SELECTED)
}

/// A card waiting on the user: a tool call whose approval is still `pending`.
///
/// Cyan, and deliberately not a mode's colour: it was `--mode-plan`'s orange under
/// its own name, and the palette gained its first cyan so that "this needs you"
/// read as a channel of its own. The card's **words** are `--accent` blue; this is
/// the tone a session that is waiting wears in the list, where a colour is all
/// there is room for.
pub const ATTENTION: Color = rgb(0x4ec9d6);

/// The words on a card that is waiting for a decision: `--accent` blue on the
/// card's own surface.
///
/// Blue rather than the quieter grey of a status word, because this is not a
/// status: it is the one thing in the frame that is waiting on the person reading
/// it. It reads as a call to action beside a heading that is otherwise muted.
pub fn requires_approval() -> Style {
    Style::default().bg(BG_CARD).fg(ACCENT)
}

/// The `$` before a card's command, and the `>` before a non-shell subject.
pub fn tool_card_marker() -> Style {
    Style::default().bg(BG_CARD).fg(INK_MUTED)
}

/// A line an edit adds: `--diff-add` on the card's own band.
///
/// The ink is the token's; the background stays `BG_CARD` so a diff row is still
/// part of the card rather than a stripe across it.
pub fn diff_add() -> Style {
    Style::default().bg(BG_CARD).fg(DIFF_ADD)
}

/// A line an edit removes: `--diff-del`.
pub fn diff_del() -> Style {
    Style::default().bg(BG_CARD).fg(DIFF_DEL)
}

/// The cursor marker on a selected tool card's heading: `--accent` on the
/// card's band, the same tone a focused control wears elsewhere.
pub fn cursor_marker() -> Style {
    Style::default().bg(BG_CARD).fg(ACCENT)
}

/// Inline code and fenced blocks.
pub fn code() -> Style {
    Style::default().bg(CODE_BG).fg(CODE_INK)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_modes_ink_colours_what_a_person_asked_for() {
        use crate::domain::chat_session::model::AgentMode;
        assert_eq!(mode_ink(AgentMode::Agent), ACCENT);
        assert_eq!(mode_ink(AgentMode::Ask), MODE_ASK);
        assert_eq!(mode_ink(AgentMode::Plan), MODE_PLAN);
        // Three inks, three values: a plan turn must not read as an ask turn.
        assert_ne!(mode_ink(AgentMode::Plan), mode_ink(AgentMode::Ask));

        // The facts row names the mode in the mode's ink, on the band's surface.
        assert_eq!(facts_mode(AgentMode::Plan).bg, Some(BG_SURFACE));
        assert_eq!(facts_mode(AgentMode::Plan).fg, Some(MODE_PLAN));
        assert_eq!(facts_mode(AgentMode::Ask).fg, Some(MODE_ASK));
    }

    #[test]
    fn a_reply_carries_no_mode_ink() {
        // The mode is what a person asked for, so it colours the rule that opens the
        // turn and the composer's facts row. A reply is the model's; colouring it by
        // mode made the transcript claim the assistant was in ask or plan mode.
        assert_eq!(prose().fg, Some(INK_BRIGHT));
        assert_eq!(prose().bg, Some(BG_CANVAS), "the canvas is unbroken");
        for ink in [MODE_ASK, MODE_PLAN, ACCENT] {
            assert_ne!(prose().fg, Some(ink), "never a mode's ink");
        }
    }

    #[test]
    fn attention_is_cyan_and_is_not_a_modes_colour() {
        // It was `--mode-plan`'s orange under its own name, held there so the two
        // could diverge. The session list is where it is read now: the card itself
        // says its phrase in `--accent`, which is the one tone a terminal uses for
        // "act on this", and the cyan stays out of the mode set.
        assert_eq!(ATTENTION, rgb(0x4ec9d6));
        for ink in [MODE_ASK, MODE_PLAN, ACCENT] {
            assert_ne!(ATTENTION, ink, "cyan must not be a mode's ink");
        }
        assert_ne!(
            ATTENTION, FIND_HIT_CURRENT,
            "a search hit keeps its own orange"
        );
        // The card's words are blue, not the cyan: the phrase has to read as
        // something to act on, and it has to stand out from a muted heading.
        assert_eq!(requires_approval().fg, Some(ACCENT));
        assert_eq!(
            requires_approval().bg,
            Some(BG_CARD),
            "the card is unbroken"
        );
    }

    #[test]
    fn the_user_bubble_is_lighter_than_the_canvas() {
        let (Color::Rgb(cr, _, _), Color::Rgb(ur, _, _)) = (BG_CANVAS, BG_USER) else {
            panic!("the tokens are RGB");
        };
        assert!(ur > cr, "the bubble must step above the canvas");
    }

    #[test]
    fn the_two_bands_differ_in_hue_not_only_in_brightness() {
        // With no rail down the left edge, the band is the only thing that says
        // whether a block is a message or a tool call. Two near-blacks a pixel
        // apart in value said nothing, so the message is the faint blue and the
        // card the faint orange the rail used to wear.
        let (Color::Rgb(ur, _, ub), Color::Rgb(_, _, cb), Color::Rgb(ar, _, _)) =
            (BG_USER, BG_CARD, BG_CANVAS)
        else {
            panic!("the tokens are RGB");
        };
        // Blue is the message's strongest channel, and the card barely has any,
        // so the two read as different colours rather than different brightnesses.
        assert!(ub > ur, "the message is blue");
        assert!(cb < ub, "the card is not blue");
        // Both are bands, and both stay close to the canvas so text stays legible.
        for band in [BG_USER, BG_CARD] {
            let Color::Rgb(r, g, b) = band else {
                panic!("the tokens are RGB")
            };
            assert!(
                u16::from(r) + u16::from(g) + u16::from(b) > u16::from(ar) * 3,
                "a band must be lighter than the canvas"
            );
            assert!(r < 0x60 && g < 0x60 && b < 0x60, "a band stays dark");
        }
        // And the ink still reads on both.
        assert_eq!(user_bubble().fg, Some(INK_BRIGHT));
        assert_eq!(tool_card().fg, Some(CODE_INK));
        assert_eq!(user_bubble().bg, Some(BG_USER));
        assert_eq!(tool_card().bg, Some(BG_CARD));
        // The card's own parts never punch a hole in its band.
        for style in [
            tool_card_heading(),
            tool_card_marker(),
            requires_approval(),
            diff_add(),
            diff_del(),
            cursor_marker(),
        ] {
            assert_eq!(style.bg, Some(BG_CARD), "the band is unbroken");
        }
        // An inline code chip is still the neutral code tone, not the card's.
        assert_eq!(code().bg, Some(CODE_BG));
        assert_ne!(BG_CARD, CODE_BG);
    }

    #[test]
    fn a_cards_heading_and_marker_are_gray_rather_than_its_ink() {
        // The card's body is near-white; the label and the `$` are gray, so the
        // command is what stands out on the band.
        let ink = match tool_card().fg {
            Some(Color::Rgb(r, g, b)) => (r, g, b),
            other => panic!("the card ink is RGB: {other:?}"),
        };
        for style in [tool_card_heading(), tool_card_marker()] {
            let (r, g, b) = match style.fg {
                Some(Color::Rgb(r, g, b)) => (r, g, b),
                other => panic!("{other:?} is not RGB"),
            };
            assert_eq!(
                (r, g, b),
                (0x8a, 0x89, 0x83),
                "both are the `--ink-muted` token"
            );
            assert!(
                r < ink.0 && g < ink.1 && b < ink.2,
                "the gray is darker than the card ink"
            );
            assert_eq!(style.bg, tool_card().bg, "the band is unbroken");
        }
    }

    #[test]
    fn every_token_is_an_opaque_rgb_value() {
        // A named colour would render with the terminal's own palette and the
        // two front ends would stop matching.
        let tokens = [
            BG_CANVAS,
            BG_SIDEBAR,
            BG_SURFACE,
            BG_SURFACE_HOVER,
            BG_SURFACE_ACTIVE,
            BG_SELECTED,
            ATTENTION,
            BG_ROW,
            BG_USER,
            BG_CARD,
            CODE_BG,
            INK,
            INK_STRONG,
            INK_BRIGHT,
            INK_MUTED,
            INK_FAINT,
            CODE_INK,
            ACCENT,
            ACCENT_MUTED,
            RULE,
            DANGER,
            SUCCESS,
            WARN,
            MODE_ASK,
            MODE_PLAN,
            DIFF_ADD,
            DIFF_DEL,
            FIND_HIT,
            FIND_HIT_CURRENT,
        ];
        for token in tokens {
            match token {
                Color::Rgb(_, _, _) => {}
                other => panic!("{other:?} is not an RGB token"),
            }
        }
    }

    #[test]
    fn rgb_unpacks_channel_by_channel() {
        assert_eq!(rgb(0x55a2fb), Color::Rgb(0x55, 0xa2, 0xfb));
        assert_eq!(rgb(0x000000), Color::Rgb(0, 0, 0));
        assert_eq!(rgb(0xffffff), Color::Rgb(255, 255, 255));
    }
}
