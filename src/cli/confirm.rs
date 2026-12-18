use std::io::IsTerminal;

use anyhow::Result;
use dialoguer::Confirm;

fn ensure_interactive(command: &str, is_terminal: bool) -> Result<()> {
    if !is_terminal {
        anyhow::bail!(
            "`cortexmem {command}` needs confirmation; rerun with --yes in non-interactive shells"
        );
    }
    Ok(())
}

/// Ask a yes/no question that defaults to no, failing with a hint to pass `--yes` when stdin is
/// not a terminal instead of dialoguer's bare "not a terminal" error.
pub(crate) fn confirm_destructive(command: &str, prompt: &str) -> Result<bool> {
    ensure_interactive(command, std::io::stdin().is_terminal())?;
    Ok(Confirm::new()
        .with_prompt(prompt)
        .default(false)
        .interact()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_point_to_yes_flag_when_stdin_is_not_a_terminal() {
        let err = ensure_interactive("scrub", false).unwrap_err().to_string();

        assert!(err.contains("cortexmem scrub"), "{err}");
        assert!(err.contains("--yes"), "{err}");
    }

    #[test]
    fn should_allow_prompt_when_stdin_is_a_terminal() {
        assert!(ensure_interactive("scrub", true).is_ok());
    }
}
