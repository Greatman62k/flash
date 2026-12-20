//! Where the real `rm` or `mv` stops reading options.

use std::ffi::OsStr;

/// GNU tools read options anywhere among the operands, so `rm file -rf` is a
/// recursive, forced removal of `file`. With `POSIXLY_CORRECT` set they stop at
/// the first operand, and `-rf` is the name of a second file to remove. The
/// shim passes its environment on to the real tool, so it must read the
/// arguments the same way or it checkpoints the wrong paths.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OptionOrder {
    Anywhere,
    UntilFirstOperand,
}

impl OptionOrder {
    /// Every order the real tool may read this process's command line in.
    pub(super) fn possible_from_environment() -> &'static [Self] {
        Self::possible(
            std::env::var_os("POSIXLY_CORRECT").as_deref(),
            cfg!(target_os = "macos"),
        )
    }

    /// With the variable set, every tool the shim can meet stops at the first
    /// operand: GNU because of the variable (glibc's `getopt` only asks
    /// whether it is set, so an empty value counts), and BSD because it stops
    /// there anyway. Without it, GNU reads options anywhere. On macOS the real
    /// tool may be the system's BSD `rm` and `mv`, which are believed to stop
    /// at the first operand, or GNU coreutils put first on `PATH`; the shim
    /// cannot tell which without running the tool, so it keeps both readings
    /// and a command counts as touching a workspace if either one says so. The
    /// cost is a checkpoint, on macOS only, for a command that names nothing
    /// inside a workspace except an option-like word after its first operand.
    fn possible(variable: Option<&OsStr>, bsd_tools_possible: bool) -> &'static [Self] {
        match (variable, bsd_tools_possible) {
            (Some(_), _) => &[Self::UntilFirstOperand],
            (None, true) => &[Self::Anywhere, Self::UntilFirstOperand],
            (None, false) => &[Self::Anywhere],
        }
    }

    pub(super) fn ends_at_first_operand(self) -> bool {
        self == Self::UntilFirstOperand
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANY: OptionOrder = OptionOrder::Anywhere;
    const UNTIL: OptionOrder = OptionOrder::UntilFirstOperand;

    #[test]
    fn any_value_of_the_variable_ends_options_at_the_first_operand() {
        for value in ["1", "", "0", "no"] {
            let value = Some(OsStr::new(value));
            assert_eq!(OptionOrder::possible(value, false), [UNTIL], "{value:?}");
            // BSD tools ignore the variable and stop there anyway.
            assert_eq!(OptionOrder::possible(value, true), [UNTIL], "{value:?}");
        }
    }

    #[test]
    fn without_the_variable_gnu_reads_options_anywhere() {
        assert_eq!(OptionOrder::possible(None, false), [ANY]);
    }

    #[test]
    fn without_the_variable_a_platform_with_bsd_tools_keeps_both_readings() {
        assert_eq!(OptionOrder::possible(None, true), [ANY, UNTIL]);
    }
}
