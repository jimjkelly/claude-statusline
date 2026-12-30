use clap::{Parser, Subcommand};

#[derive(Parser, Debug, Clone)]
#[command(version, about = "Claude Code statusline")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,

    /// Use Nerd Font glyphs in place of text labels.
    #[arg(long)]
    pub nerd: bool,

    /// Disable color output. Overrides `NO_COLOR` detection.
    #[arg(long)]
    pub no_color: bool,

    /// Pretty-print parsed stdin JSON to stderr (for troubleshooting).
    #[arg(long)]
    pub debug: bool,
}

#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Print host, rate-limit and session state as JSON, for agents, hooks and scripts.
    State {
        /// Report this session. Defaults to the one whose agent runs the command.
        #[arg(long, value_name = "ID")]
        session: Option<String>,
    },
}

impl Cli {
    #[must_use]
    pub fn parse_args() -> Self {
        Self::parse()
    }
}
