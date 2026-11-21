//! Collects the text of one dictation from the server's `final` and `partial` messages.

use crate::protocol::ServerMessage;

/// Settled text plus the current not-yet-settled tail.
#[derive(Debug, Default)]
pub struct TranscriptAccumulator {
    finals: String,
    partial: String,
}

impl TranscriptAccumulator {
    pub fn new() -> Self {
        Self::default()
    }

    /// A `final` is appended and clears the tail; a `partial` replaces the tail.
    pub fn apply(&mut self, message: &ServerMessage) {
        match message {
            ServerMessage::Final(text) => {
                self.finals.push_str(text);
                self.partial.clear();
            }
            ServerMessage::Partial(text) => self.partial.clone_from(text),
            _ => {}
        }
    }

    pub fn final_text(&self) -> &str {
        &self.finals
    }

    /// What the user has said so far: the settled text and the tail.
    pub fn live_text(&self) -> String {
        format!("{}{}", self.finals, self.partial)
    }
}

/// Removes `open … close` pieces (a tag or a bracketed mark with something inside).
fn without_marks(text: &str, open: char, close: char) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(open) {
        let inside = &rest[start + open.len_utf8()..];
        match inside.find(close) {
            Some(end) if end > 0 => {
                out.push_str(&rest[..start]);
                rest = &inside[end + close.len_utf8()..];
            }
            // "<>" or no closing mark: this one stays, the search goes on after it.
            _ => {
                out.push_str(&rest[..start + open.len_utf8()]);
                rest = inside;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Removes what the recogniser adds that nobody said: tags (`<noise>`), bracketed marks
/// (`[laughter]`) and a closing "end". The rule of the Android keyboard.
pub fn clean_transcript(text: &str) -> String {
    let text = without_marks(&without_marks(text, '<', '>'), '[', ']');
    let body = text.trim_end_matches(|c: char| c == '.' || c.is_whitespace());
    let cut = body.len().saturating_sub(3);
    let closing_end = body.is_char_boundary(cut)
        && body[cut..].eq_ignore_ascii_case("end")
        && !body[..cut]
            .chars()
            .next_back()
            .is_some_and(|before| before.is_alphanumeric() || before == '_');
    let text = if closing_end { &body[..cut] } else { &text };
    text.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::parse_server_message;

    #[test]
    fn marks_of_the_recogniser_are_removed() {
        assert_eq!(
            clean_transcript(" سلام <noise> دنیا [laughter] "),
            "سلام  دنیا"
        );
        assert_eq!(clean_transcript("<end>"), "");
        // Not marks: nothing inside, or never closed.
        assert_eq!(clean_transcript("a <> b [] c"), "a <> b [] c");
        assert_eq!(clean_transcript("۳ < ۵ و [باز"), "۳ < ۵ و [باز");
        assert_eq!(clean_transcript("x <a<b> y"), "x  y");
    }

    #[test]
    fn a_closing_end_is_removed_and_the_word_inside_a_sentence_is_not() {
        assert_eq!(clean_transcript("سلام دنیا end."), "سلام دنیا");
        assert_eq!(clean_transcript("سلام دنیا End . \n"), "سلام دنیا");
        assert_eq!(clean_transcript("end"), "");
        assert_eq!(clean_transcript("the end of it"), "the end of it");
        assert_eq!(clean_transcript("we must bend."), "we must bend.");
        assert_eq!(clean_transcript("سلام دنیا."), "سلام دنیا.");
        assert_eq!(clean_transcript("  "), "");
    }

    fn feed(lines: &[&str]) -> TranscriptAccumulator {
        let mut transcript = TranscriptAccumulator::new();
        for line in lines {
            transcript.apply(&parse_server_message(line));
        }
        transcript
    }

    #[test]
    fn finals_add_up_and_partials_replace_each_other() {
        let transcript = feed(&[
            r#"{"type":"partial","text":"سلا","tokens":[{"text":"سلا","is_final":false}]}"#,
            r#"{"type":"partial","text":"سلام دن","tokens":[]}"#,
            r#"{"type":"final","text":"سلام ","tokens":[{"text":"سلام ","is_final":true}]}"#,
            r#"{"type":"partial","text":"دنیا","tokens":[]}"#,
        ]);
        assert_eq!(transcript.final_text(), "سلام ");
        assert_eq!(transcript.live_text(), "سلام دنیا");
    }

    #[test]
    fn a_final_clears_the_tail() {
        let transcript = feed(&[
            r#"{"type":"partial","text":"سلام دنیا"}"#,
            r#"{"type":"final","text":"سلام دنیا."}"#,
        ]);
        assert_eq!(transcript.live_text(), "سلام دنیا.");
    }

    #[test]
    fn one_server_frame_can_carry_a_final_then_a_partial() {
        // Soniox sends settled and unsettled tokens together; the server splits them
        // into a `final` followed by a `partial`.
        let transcript = feed(&[
            r#"{"type":"final","text":"فردا ساعت ده "}"#,
            r#"{"type":"partial","text":"با تیم"}"#,
            r#"{"type":"final","text":"با تیم جلسه داریم."}"#,
            r#"{"type":"finished","final_audio_proc_ms":4000,"total_audio_proc_ms":4000}"#,
        ]);
        assert_eq!(transcript.final_text(), "فردا ساعت ده با تیم جلسه داریم.");
        assert_eq!(transcript.live_text(), transcript.final_text());
    }

    #[test]
    fn other_messages_change_nothing() {
        let transcript = feed(&[
            r#"{"type":"final","text":"متن"}"#,
            r#"{"type":"session","billing":"coin","reason":"no_seconds"}"#,
            r#"{"type":"error","detail":"Realtime session failed"}"#,
            "garbage",
        ]);
        assert_eq!(transcript.live_text(), "متن");
    }
}
