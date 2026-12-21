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
}

pub(super) fn tokenize(input: &str) -> Vec<SimpleCommand> {
    let mut tokenizer = Tokenizer {
        chars: input.chars().collect(),
        index: 0,
        commands: Vec::new(),
        words: Vec::new(),
        subs: Vec::new(),
        current: String::new(),
        have_word: false,
        skip_next_word: false,
    };
    tokenizer.run();
    tokenizer.commands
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
        while let Some(&ch) = self.chars.get(self.index) {
            self.index += 1;
            if ch == '\'' {
                break;
            }
            self.current.push(ch);
        }
        self.have_word = true;
    }

    fn double_quoted(&mut self) {
        self.index += 1;
        while let Some(&ch) = self.chars.get(self.index) {
            match ch {
                '"' => {
                    self.index += 1;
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
        self.index += 1;
        while self
            .chars
            .get(self.index)
            .is_some_and(|ch| matches!(ch, '<' | '>' | '|'))
        {
            self.index += 1;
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
            }
        } else {
            self.skip_next_word = true;
        }
    }

    fn substitution(&mut self) {
        let open = self.index + 1;
        let Some(close) = find_matching_paren(&self.chars, open) else {
            self.index = self.chars.len();
            return;
        };
        let inner: String = self.chars[open + 1..close].iter().collect();
        if !(inner.starts_with('(') && inner.ends_with(')')) {
            self.subs.push(inner);
        }
        self.current.push('_');
        self.have_word = true;
        self.index = close + 1;
    }

    fn backtick(&mut self) {
        let Some(close) = find_matching_backtick(&self.chars, self.index) else {
            self.index = self.chars.len();
            return;
        };
        let inner: String = self.chars[self.index + 1..close].iter().collect();
        self.subs.push(inner);
        self.current.push('_');
        self.have_word = true;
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
        } else {
            self.words.push(word);
        }
    }

    fn finish_command(&mut self) {
        self.skip_next_word = false;
        if self.words.is_empty() && self.subs.is_empty() {
            return;
        }
        self.commands.push(SimpleCommand {
            words: std::mem::take(&mut self.words),
            subs: std::mem::take(&mut self.subs),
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
