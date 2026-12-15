//! Assemble a system prompt from ordered blocks, and keep it stable.
//!
//! This module renders text. It does not read files. Sources that load
//! instruction files live in `crates/robi`.
//!
//! A conversation keeps the system prompt it started with. Editing it changes the
//! prefix of every earlier turn, which drops the provider's prompt cache, and
//! Anthropic refuses a signed thinking block whose prefix changed. So the loop
//! pins the prompt on the transcript ([`PromptRecord::Pinned`]) and records what
//! changed later ([`PromptRecord::Changed`]) on the message the change precedes
//! the answer to. An adapter reads both back with [`pinned`] and [`change_after`].

use std::hash::{DefaultHasher, Hash, Hasher};

use serde::{Deserialize, Serialize};

use crate::ids::MessageId;
use crate::message::{Message, Role};
use crate::tool::ToolRegistry;

/// Marker prefixed when a block is longer than its byte budget.
///
/// The tail is kept, so the most local instructions survive.
pub const TRUNCATION_MARKER: &str = "[earlier instructions truncated]\n";

/// One section of the system prompt, in assembly order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptBlock {
    /// When set, `body` is wrapped in `<tag>…</tag>`.
    pub tag: Option<&'static str>,
    pub body: String,
}

impl PromptBlock {
    /// The block's text, wrapped in its tag. `None` when the body is empty.
    pub fn render(&self) -> Option<String> {
        let body = self.body.trim();
        if body.is_empty() {
            return None;
        }
        Some(match self.tag {
            Some(tag) => format!("<{tag}>\n{body}\n</{tag}>"),
            None => body.to_owned(),
        })
    }
}

/// One named part of the system prompt, already rendered.
///
/// The name is what a later version of the same part is matched on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptSection {
    pub name: String,
    pub text: String,
}

/// Join sections with a blank line.
pub fn join(sections: &[PromptSection]) -> String {
    if sections.is_empty() {
        return String::new();
    }
    let texts: Vec<&str> = sections
        .iter()
        .map(|section| section.text.as_str())
        .collect();
    texts.join("\n\n") + "\n"
}

/// What a message records about the system prompt in force when it was sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PromptRecord {
    /// The whole prompt, sent as the system prompt from this message on.
    Pinned {
        /// The transcript's first message at the time. A compaction replaces that
        /// message, which is how a pin made for the old history is recognised.
        head: MessageId,
        /// [`tools_fingerprint`] of the tools offered with this prompt.
        tools: u64,
        sections: Vec<PromptSection>,
    },
    /// The sections that differ from what the model was last told.
    Changed {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        sections: Vec<PromptSection>,
        /// Names of sections that no longer apply.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        removed: Vec<String>,
    },
}

/// The pin a transcript's requests are built from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pin<'a> {
    /// Where the pinning message sits. Thinking before it was produced under
    /// another prompt, tool list, or history, and must not be replayed.
    pub index: usize,
    pub tools: u64,
    pub sections: &'a [PromptSection],
}

/// The newest pin that still matches the transcript's start.
pub fn pinned(transcript: &[Message]) -> Option<Pin<'_>> {
    let first = transcript.first()?.id;
    transcript
        .iter()
        .enumerate()
        .rev()
        .find_map(|(index, message)| match &message.prompt {
            Some(PromptRecord::Pinned {
                head,
                tools,
                sections,
            }) if *head == first => Some(Pin {
                index,
                tools: *tools,
                sections,
            }),
            _ => None,
        })
}

/// A hash of every tool definition, in the order they are offered.
///
/// `DefaultHasher` may change between Rust releases. That costs a session one
/// new pin after an upgrade, and nothing else.
pub fn tools_fingerprint(tools: &ToolRegistry) -> u64 {
    let mut hasher = DefaultHasher::new();
    for tool in tools.tools() {
        tool.name().hash(&mut hasher);
        tool.description().hash(&mut hasher);
        tool.parameters().to_string().hash(&mut hasher);
    }
    hasher.finish()
}

/// What the last message has to record so the model is told `current`.
///
/// Any record already on the last message is ignored: nothing has answered it,
/// so it can still be rewritten. A tool list that changed cannot be expressed by
/// appending, so it starts a new pin.
pub fn record_for_last(
    transcript: &[Message],
    current: &[PromptSection],
    tools: u64,
) -> Option<PromptRecord> {
    let head = transcript.first()?.id;
    let earlier = &transcript[..transcript.len() - 1];
    let Some(pin) = pinned(earlier).filter(|pin| pin.tools == tools) else {
        return Some(PromptRecord::Pinned {
            head,
            tools,
            sections: current.to_vec(),
        });
    };

    let mut told = pin.sections.to_vec();
    for message in &earlier[pin.index + 1..] {
        if let Some(PromptRecord::Changed { sections, removed }) = &message.prompt {
            told.retain(|section| !removed.contains(&section.name));
            for section in sections {
                replace(&mut told, section);
            }
        }
    }

    let sections: Vec<PromptSection> = current
        .iter()
        .filter(|section| !told.contains(section))
        .cloned()
        .collect();
    let removed: Vec<String> = told
        .iter()
        .filter(|old| !current.iter().any(|section| section.name == old.name))
        .map(|old| old.name.clone())
        .collect();
    if sections.is_empty() && removed.is_empty() {
        return None;
    }
    Some(PromptRecord::Changed { sections, removed })
}

/// The prompt change to send right after the message at `index`, if any.
///
/// A provider accepts a system message only before an assistant turn, or last.
/// When a turn failed and the user wrote again, several messages sit between two
/// assistant turns, so their changes are gathered and sent after the last one.
pub fn change_after(transcript: &[Message], index: usize) -> Option<String> {
    let pin = pinned(transcript)?;
    let answers = |message: &Message| message.role == Role::Assistant;
    if answers(&transcript[index]) || transcript.get(index + 1).is_some_and(|next| !answers(next)) {
        return None;
    }

    let start = transcript[..index]
        .iter()
        .rposition(answers)
        .map_or(0, |assistant| assistant + 1)
        .max(pin.index + 1);
    let mut sections: Vec<PromptSection> = Vec::new();
    let mut gone: Vec<String> = Vec::new();
    for message in transcript.get(start..=index)? {
        if let Some(PromptRecord::Changed {
            sections: changed,
            removed,
        }) = &message.prompt
        {
            sections.retain(|section| !removed.contains(&section.name));
            gone.retain(|name| !changed.iter().any(|section| section.name == *name));
            gone.extend(removed.iter().cloned());
            for section in changed {
                replace(&mut sections, section);
            }
        }
    }
    if sections.is_empty() && gone.is_empty() {
        return None;
    }

    let mut text = String::from(
        "Parts of the system prompt have changed. Each part below replaces the earlier \
         version of that part. Everything else still applies.",
    );
    for PromptSection { name, text: body } in &sections {
        text.push_str(&format!("\n\n<part name=\"{name}\">\n{body}\n</part>"));
    }
    for name in &gone {
        text.push_str(&format!("\n\nThe part named \"{name}\" no longer applies."));
    }
    Some(text)
}

fn replace(sections: &mut Vec<PromptSection>, with: &PromptSection) {
    match sections
        .iter_mut()
        .find(|section| section.name == with.name)
    {
        Some(section) => *section = with.clone(),
        None => sections.push(with.clone()),
    }
}

/// Keep the end of `text` when it is longer than `max_bytes`.
///
/// The cut is moved forward to a character boundary so the result stays valid
/// UTF-8. A budget smaller than the truncation marker returns the marker alone.
pub fn keep_tail(text: &str, max_bytes: usize) -> String {
    if max_bytes == 0 || text.len() <= max_bytes {
        return text.to_owned();
    }
    if TRUNCATION_MARKER.len() >= max_bytes {
        return TRUNCATION_MARKER.to_owned();
    }
    let budget = max_bytes - TRUNCATION_MARKER.len();
    let mut start = text.len().saturating_sub(budget);
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    format!("{TRUNCATION_MARKER}{}", &text[start..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn section(name: &str, text: &str) -> PromptSection {
        PromptSection {
            name: name.into(),
            text: text.into(),
        }
    }

    /// Record `current` on the last message, as the loop does before a request.
    fn send(transcript: &mut [Message], current: &[PromptSection], tools: u64) {
        let record = record_for_last(transcript, current, tools);
        transcript.last_mut().unwrap().prompt = record;
    }

    #[test]
    fn a_block_wraps_its_tag_and_an_empty_one_renders_nothing() {
        let block = |tag, body: &str| PromptBlock {
            tag,
            body: body.into(),
        };
        assert_eq!(
            block(None, "  built in  ").render().as_deref(),
            Some("built in")
        );
        assert_eq!(block(Some("user_prompt"), "\n").render(), None);
        assert_eq!(
            block(Some("user_agents"), "global").render().as_deref(),
            Some("<user_agents>\nglobal\n</user_agents>")
        );
        assert_eq!(
            join(&[section("a", "one"), section("b", "two")]),
            "one\n\ntwo\n"
        );
        assert_eq!(join(&[]), "");
    }

    #[test]
    fn a_changed_section_is_appended_and_the_pin_stays() {
        let first = [section("core", "c"), section("git", "Base: HEAD")];
        let second = [section("core", "c"), section("git", "Base: origin/main")];
        let mut transcript = vec![Message::user("one")];
        send(&mut transcript, &first, 1);
        transcript.push(Message::assistant("ok"));
        transcript.push(Message::user("two"));
        send(&mut transcript, &second, 1);

        let pin = pinned(&transcript).unwrap();
        assert_eq!((pin.index, pin.sections), (0, &first[..]));
        assert_eq!(change_after(&transcript, 0), None);
        let change = change_after(&transcript, 2).unwrap();
        assert!(change.contains("<part name=\"git\">\nBase: origin/main\n</part>"));
        assert!(
            !change.contains("core"),
            "an unchanged part is not repeated"
        );

        // The change is now what the model knows, so it is not sent again.
        transcript.push(Message::assistant("ok"));
        transcript.push(Message::user("three"));
        assert_eq!(record_for_last(&transcript, &second, 1), None);
        // Going back to the pinned text is a change like any other.
        send(&mut transcript, &first, 1);
        assert!(change_after(&transcript, 4).unwrap().contains("Base: HEAD"));
    }

    #[test]
    fn a_section_that_goes_away_is_withdrawn() {
        let mut transcript = vec![Message::user("one")];
        send(
            &mut transcript,
            &[section("core", "c"), section("git", "g")],
            1,
        );
        transcript.push(Message::assistant("ok"));
        transcript.push(Message::user("two"));
        send(&mut transcript, &[section("core", "c")], 1);
        assert!(change_after(&transcript, 2)
            .unwrap()
            .contains("The part named \"git\" no longer applies."));
        transcript.push(Message::assistant("ok"));
        transcript.push(Message::user("three"));
        assert_eq!(
            record_for_last(&transcript, &[section("core", "c")], 1),
            None
        );
    }

    #[test]
    fn changes_from_unanswered_messages_are_sent_once_after_the_last() {
        let mut transcript = vec![Message::user("one")];
        send(&mut transcript, &[section("git", "a")], 1);
        transcript.push(Message::assistant("ok"));
        transcript.push(Message::user("failed"));
        send(&mut transcript, &[section("git", "b")], 1);
        transcript.push(Message::user("again"));
        send(&mut transcript, &[section("git", "c")], 1);

        assert_eq!(change_after(&transcript, 2), None);
        let change = change_after(&transcript, 3).unwrap();
        assert!(change.contains("\nc\n"), "the newest text wins: {change}");
        assert!(!change.contains("\nb\n"));
    }

    #[test]
    fn a_changed_tool_list_or_a_compaction_starts_a_new_pin() {
        let current = [section("core", "c")];
        let mut transcript = vec![Message::user("one")];
        send(&mut transcript, &current, 1);
        transcript.push(Message::assistant("ok"));
        transcript.push(Message::user("two"));
        send(&mut transcript, &current, 2);
        assert_eq!(pinned(&transcript).unwrap().index, 2);

        // The pin survives in the tail, but it was made for the old history.
        transcript.splice(..2, [Message::summary("earlier work")]);
        assert_eq!(pinned(&transcript), None);
        transcript.push(Message::assistant("ok"));
        transcript.push(Message::user("three"));
        send(&mut transcript, &current, 2);
        assert_eq!(pinned(&transcript).unwrap().index, 3);
    }

    #[test]
    fn recording_twice_for_one_message_gives_the_same_record() {
        let current = [section("core", "c")];
        let mut transcript = vec![Message::user("one")];
        send(&mut transcript, &current, 1);
        let record = transcript[0].prompt.clone();
        send(&mut transcript, &current, 1);
        assert_eq!(transcript[0].prompt, record);
    }

    #[test]
    fn keep_tail_keeps_the_end_and_a_character_boundary() {
        let text = format!("HEAD {} TAIL", "é".repeat(40));
        let kept = keep_tail(&text, TRUNCATION_MARKER.len() + 8);
        assert!(kept.starts_with(TRUNCATION_MARKER));
        assert!(kept.ends_with("TAIL"));
        assert!(kept.len() <= TRUNCATION_MARKER.len() + 8);
    }
}
