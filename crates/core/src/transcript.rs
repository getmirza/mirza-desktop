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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::parse_server_message;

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
