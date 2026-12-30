//! Pipes, brackets and redirects: where each command's input and output go.

use super::super::fed::Input;
use super::{Tokenizer, find_matching_paren};

impl Tokenizer {
    /// `|`, `|&` or `||`. Only the first two hand output to what follows.
    pub(super) fn bar(&mut self) {
        self.finish_word();
        let before = self.commands.len();
        self.finish_command();
        self.index += 1;
        let next = self.chars.get(self.index);
        if next != Some(&'|') {
            // Nothing just ended: the output is a group's.
            let from = (self.commands.len() > before).then_some(before);
            self.input = Some(Input::Pipe(from));
        }
        if matches!(next, Some('|' | '&')) {
            self.index += 1;
        }
    }

    pub(super) fn paren(&mut self, ch: char) {
        self.finish_word();
        if ch == '(' {
            self.open += 1;
        } else if self.open == 0 {
            self.input = None;
        } else {
            self.open -= 1;
        }
        self.finish_command();
        self.index += 1;
    }

    pub(super) fn redirect(&mut self) {
        // Input for another descriptor is not the standard input.
        let mut standard = true;
        if self.have_word && self.current.chars().all(|ch| ch.is_ascii_digit()) {
            standard = self.current == "0";
            self.current.clear();
            self.have_word = false;
        } else {
            self.finish_word();
        }
        let start = self.index;
        self.index += 1;
        while self
            .chars
            .get(self.index)
            .is_some_and(|ch| matches!(ch, '<' | '>' | '|'))
        {
            self.index += 1;
        }
        let operator = &self.chars[start..self.index];
        let output = operator.contains(&'>');
        // A here-document's body is data, but it is read here as commands, and
        // a lone quote in it would swallow the commands that follow.
        self.opaque |= operator.starts_with(&['<', '<']) && operator.get(2) != Some(&'<');
        let reads = standard && operator.first() == Some(&'<');
        let string = operator.starts_with(&['<', '<', '<']);
        let heredoc = !string && operator.starts_with(&['<', '<']);
        if self.chars.get(self.index) == Some(&'(') {
            self.process(output);
            return;
        }
        if heredoc && reads {
            self.input = Some(Input::Heredoc);
        } else if reads && self.chars.get(self.index) != Some(&'&') {
            self.input_pending = Some(if string { Input::Text } else { Input::File });
        }
        if self.chars.get(self.index) == Some(&'&') {
            self.index += 1;
            if self
                .chars
                .get(self.index)
                .is_some_and(|ch| ch.is_ascii_digit() || *ch == '-')
            {
                while self
                    .chars
                    .get(self.index)
                    .is_some_and(|ch| ch.is_ascii_digit() || *ch == '-')
                {
                    self.index += 1;
                }
            } else {
                self.skip_next_word = true;
                self.output_pending = output;
            }
        } else {
            self.skip_next_word = true;
            self.output_pending = output;
        }
    }

    /// `<(...)` or `>(...)`. What is inside is read as commands of its own.
    fn process(&mut self, output: bool) {
        if output {
            // The first command inside is fed by whatever writes to it.
            self.output_pending = true;
            self.finish_command();
            self.input = Some(Input::Pipe(None));
        } else if let Some(close) = find_matching_paren(&self.chars, self.index) {
            let inner = self.chars[self.index + 1..close].iter().collect();
            self.input = Some(Input::Process(inner));
            self.input_pending = None;
            self.skip_next_word = false;
        }
    }
}
