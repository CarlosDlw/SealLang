//! The `expand` subcommand.
//!
//! It answers "what did the compiler actually see": every macro call that ran,
//! the rule it matched, the mark it carried, the captures the call supplied,
//! the tokens the template printed, and the call that contains it. Nothing is
//! expanded beyond what `check` already expands, and no artifact is written.

use clap::Args;

use super::compile::CompileArgs;

/// Prints the expansion records of each input.
#[derive(Debug, Args)]
#[command(
    after_help = "Examples:\n  sealc expand examples/011_macros.sl\n  sealc expand --plan-file target/plan.json"
)]
pub(crate) struct ExpandArgs {
    #[command(flatten)]
    pub(crate) compile: CompileArgs,

    /// Print the `expand.v1` JSON document instead of text.
    #[arg(long, conflicts_with = "trace")]
    pub(crate) json: bool,

    /// Print the expansion chain identifiers with the text records.
    #[arg(long)]
    pub(crate) trace: bool,
}
