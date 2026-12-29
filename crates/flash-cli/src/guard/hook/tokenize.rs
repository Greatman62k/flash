//! Shell tokenizer for agent hooks.

use super::SimpleCommand;

struct Tokenizer {
    chars: Vec<char>,
    index: usize,
    commands: Vec<SimpleCommand>,
    words: Vec<String>,
    subs: Vec<String>,
    current: String,
    have_word: bool,
    skip_next_word: bool,
    /// The word being skipped is where output goes.
    output_pending: bool,
    writes: bool,
    /// The files output goes to.
    outputs: Vec<String>,
    opaque: bool,
}

/// A command line split into its simple commands.
pub(super) struct Tokens {
    pub(super) commands: Vec<SimpleCommand>,
    /// Part of the line was not understood, so the commands may not be all
    /// that runs.
    pub(super) opaque: bool,
}

/// The words of `line` if it is one command, with nothing substituted and no
/// output sent to a file.
pub(in crate::guard::hook) fn plain_command(line: &str) -> Option<Vec<String>> {
    let mut tokens = tokenize(line);
    if tokens.opaque || tokens.commands.len() != 1 {
        return None;
    }
    let command = tokens.commands.pop()?;
    (command.subs.is_empty() && !command.writes).then_some(command.words)
}

pub(super) fn tokenize(input: &str) -> Tokens {
    let mut tokenizer = Tokenizer {
        chars: input.chars().collect(),
        index: 0,
        commands: Vec::new(),
        words: Vec::new(),
        subs: Vec::new(),
        current: String::new(),
        have_word: false,
        skip_next_word: false,
        output_pending: false,
        writes: false,
        outputs: Vec::new(),
        opaque: false,
    };
    tokenizer.run();
    Tokens {
        commands: tokenizer.commands,
        opaque: tokenizer.opaque,
    }
}

impl Tokenizer {
    fn run(&mut self) {
        while let Some(&ch) = self.chars.get(self.index) {
            match ch {
                '\'' => self.single_quoted(),
                '"' => self.double_quoted(),
                '\\' => self.backslash(),
                '\n' => {
                    self.finish_word();
                    self.finish_command();
                    self.index += 1;
                }
                ';' => {
                    self.finish_word();
                    self.finish_command();
                    self.index += 1;
                }
                '|' => {
                    self.finish_word();
                    self.finish_command();
                    self.index += 1;
                    if matches!(self.chars.get(self.index), Some('|' | '&')) {
                        self.index += 1;
                    }
                }
                '(' | ')' => {
                    self.finish_word();
                    self.finish_command();
                    self.index += 1;
                }
                '&' => self.ampersand(),
                '<' | '>' => self.redirect(),
                '#' if !self.have_word => {
                    while self.chars.get(self.index).is_some_and(|ch| *ch != '\n') {
                        self.index += 1;
                    }
                }
                '$' if self.chars.get(self.index + 1) == Some(&'(') => self.substitution(),
                '`' => self.backtick(),
                // `$'...'` has its own escapes, which would end a quote early.
                '$' if self.chars.get(self.index + 1) == Some(&'\'') => {
                    self.opaque = true;
                    self.index += 1;
                }
                ch if ch.is_whitespace() => {
                    self.finish_word();
                    self.index += 1;
                }
                other => {
                    self.current.push(other);
                    self.have_word = true;
                    self.index += 1;
                }
            }
        }
        self.finish_word();
        self.finish_command();
    }

    fn single_quoted(&mut self) {
        self.index += 1;
        let mut closed = false;
        while let Some(&ch) = self.chars.get(self.index) {
            self.index += 1;
            if ch == '\'' {
                closed = true;
                break;
            }
            self.current.push(ch);
        }
        self.opaque |= !closed;
        self.have_word = true;
    }

    fn double_quoted(&mut self) {
        self.index += 1;
        let mut closed = false;
        while let Some(&ch) = self.chars.get(self.index) {
            match ch {
                '"' => {
                    self.index += 1;
                    closed = true;
                    break;
                }
                '\\' => {
                    if let Some(&next) = self.chars.get(self.index + 1) {
                        if matches!(next, '"' | '\\' | '$' | '`') {
                            self.current.push(next);
                        } else if next != '\n' {
                            self.current.push('\\');
                            self.current.push(next);
                        }
                        self.index += 2;
                    } else {
                        self.index += 1;
                    }
                }
                '$' if self.chars.get(self.index + 1) == Some(&'(') => {
                    self.substitution();
                }
                '`' => self.backtick(),
                other => {
                    self.current.push(other);
                    self.index += 1;
                }
            }
        }
        self.opaque |= !closed;
        self.have_word = true;
    }

    fn backslash(&mut self) {
        if let Some(&next) = self.chars.get(self.index + 1) {
            if next != '\n' {
                self.current.push(next);
                self.have_word = true;
            }
            self.index += 2;
        } else {
            self.index += 1;
        }
    }

    fn ampersand(&mut self) {
        if self.chars.get(self.index + 1) == Some(&'>') {
            self.finish_word();
            self.index += 2;
            if self.chars.get(self.index) == Some(&'>') {
                self.index += 1;
            }
            self.skip_next_word = true;
            self.output_pending = true;
        } else {
            self.finish_word();
            self.finish_command();
            self.index += 1;
            if self.chars.get(self.index) == Some(&'&') {
                self.index += 1;
            }
        }
    }

    fn redirect(&mut self) {
        if self.have_word && self.current.chars().all(|ch| ch.is_ascii_digit()) {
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

    fn substitution(&mut self) {
        let open = self.index + 1;
        let Some(close) = find_matching_paren(&self.chars, open) else {
            self.opaque = true;
            self.index = self.chars.len();
            return;
        };
        let inner: String = self.chars[open + 1..close].iter().collect();
        if inner.starts_with('(') && inner.ends_with(')') {
            // Arithmetic, unless it is really two subshells.
            let plain = |ch: char| ch.is_ascii_alphanumeric() || "_ +-*/%()$".contains(ch);
            self.opaque |= inner.contains("$(") || !inner.chars().all(plain);
        } else {
            self.subs.push(inner);
        }
        self.filled_in();
        self.index = close + 1;
    }

    /// Stand in for text a command fills in. Inside a path it is written as a
    /// variable, so that it is not taken for the name of one file.
    fn filled_in(&mut self) {
        let stand_in = if self.current.contains('/') {
            "${_}"
        } else {
            "_"
        };
        self.current.push_str(stand_in);
        self.have_word = true;
    }

    fn backtick(&mut self) {
        let Some(close) = find_matching_backtick(&self.chars, self.index) else {
            self.opaque = true;
            self.index = self.chars.len();
            return;
        };
        let inner: String = self.chars[self.index + 1..close].iter().collect();
        self.subs.push(inner);
        self.filled_in();
        self.index = close + 1;
    }

    fn finish_word(&mut self) {
        if !self.have_word {
            return;
        }
        let word = std::mem::take(&mut self.current);
        self.have_word = false;
        if self.skip_next_word {
            self.skip_next_word = false;
            let nowhere = matches!(word.as_str(), "/dev/null" | "/dev/stdout" | "/dev/stderr");
            if std::mem::take(&mut self.output_pending) && !nowhere {
                self.writes = true;
                self.outputs.push(word);
            }
        } else {
            self.words.push(word);
        }
    }

    fn finish_command(&mut self) {
        self.skip_next_word = false;
        // Output with no readable target still counts.
        self.writes |= std::mem::take(&mut self.output_pending);
        if self.words.is_empty() && self.subs.is_empty() && !self.writes {
            return;
        }
        self.commands.push(SimpleCommand {
            words: std::mem::take(&mut self.words),
            subs: std::mem::take(&mut self.subs),
            writes: std::mem::take(&mut self.writes),
            outputs: std::mem::take(&mut self.outputs),
        });
    }
}

fn find_matching_paren(chars: &[char], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut index = open;
    let mut single = false;
    let mut double = false;
    while let Some(&ch) = chars.get(index) {
        if single {
            if ch == '\'' {
                single = false;
            }
        } else if double {
            if ch == '"' {
                double = false;
            } else if ch == '\\' {
                index += 1;
            }
        } else {
            match ch {
                '\'' => single = true,
                '"' => double = true,
                '\\' => index += 1,
                '(' => depth += 1,
                ')' => {
                    depth = depth.checked_sub(1)?;
                    if depth == 0 {
                        return Some(index);
                    }
                }
                _ => {}
            }
        }
        index += 1;
    }
    None
}

fn find_matching_backtick(chars: &[char], open: usize) -> Option<usize> {
    let mut index = open + 1;
    while let Some(&ch) = chars.get(index) {
        if ch == '\\' {
            index += 2;
            continue;
        }
        if ch == '`' {
            return Some(index);
        }
        index += 1;
    }
    None
}
