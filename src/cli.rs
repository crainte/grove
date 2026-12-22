use anyhow::Result;
use clap::{ColorChoice, Parser, Subcommand, builder::styling};
use std::path::PathBuf;

use crate::commands;

// Custom styles for help output
const STYLES: styling::Styles = styling::Styles::styled()
    .header(styling::AnsiColor::Green.on_default().bold())
    .usage(styling::AnsiColor::Green.on_default().bold())
    .literal(styling::AnsiColor::Cyan.on_default().bold())
    .placeholder(styling::AnsiColor::Cyan.on_default());

#[derive(Parser)]
#[command(name = "grove")]
#[command(about = "🌳 A fast, simple git worktree manager")]
#[command(version)]
#[command(color = ColorChoice::Auto)]
#[command(styles = STYLES)]
#[command(after_help = "Run 'grove <command> --help' for more info on a command.")]
pub struct Cli {
    /// Run as if grove was started in <path>
    #[arg(short = 'C', global = true, value_name = "PATH")]
    pub directory: Option<PathBuf>,

    /// Emit machine-readable TSV records on stdout (see SPEC.md)
    #[arg(long, global = true)]
    pub porcelain: bool,

    /// Explain decisions (e.g. why `clean` keeps a worktree) on stderr
    #[arg(short = 'd', long, global = true)]
    pub debug: bool,

    #[command(subcommand)]
    command: Option<Commands>,

    /// Worktree name (shorthand for `grove go <name>`)
    #[arg(value_name = "NAME")]
    name: Option<String>,

    /// Base branch for new worktree
    #[arg(value_name = "BASE")]
    base: Option<String>,
}

#[derive(Subcommand)]
enum Commands {
    /// Go to worktree (create if needed, or fzf select if no name)
    #[command(visible_alias = "cd")]
    Go {
        #[arg(value_name = "NAME")]
        name: Option<String>,
        #[arg(value_name = "BASE")]
        base: Option<String>,
    },

    /// Create worktree without switching
    Add {
        name: String,
        #[arg(value_name = "BASE")]
        base: Option<String>,
    },

    /// Remove worktree
    #[command(visible_alias = "rm")]
    Remove {
        name: String,
        #[arg(short, long)]
        force: bool,
    },

    /// Merge a worktree's branch (--no-ff), git-style: <SOURCE> into here
    #[command(after_help = "Examples:\n  \
        grove merge feat                 merge feat into the branch checked out here\n  \
        grove merge --into main          merge this worktree into main\n  \
        grove merge feat --into main     merge feat into main, from anywhere\n\n\
        The merge runs in whichever worktree has the target checked out.")]
    Merge {
        /// Branch to merge (default with --into: the current worktree)
        #[arg(value_name = "SOURCE")]
        source: Option<String>,
        /// Branch to merge into (default: the branch checked out here)
        #[arg(long, value_name = "TARGET")]
        into: Option<String>,
        /// Commit message (default: [merge] message template)
        #[arg(short, long)]
        message: Option<String>,
        /// Remove the source worktree and branch after a successful merge
        #[arg(long)]
        rm: bool,
    },

    /// List worktrees
    #[command(visible_alias = "ls")]
    List,

    /// Clean stale worktree references
    Prune,

    /// Sync database with git worktrees (import existing, remove stale)
    Sync,

    /// Remove merged worktrees
    Clean {
        #[arg(value_name = "BRANCH")]
        branch: Option<String>,
        /// Show what would be removed without removing anything
        #[arg(short = 'n', long)]
        dry_run: bool,
    },

    /// Finish up: cd to main, pull, clean
    Done,

    /// Copy ignored files from main to current worktree
    Pull {
        #[arg(value_name = "PATH")]
        paths: Vec<String>,
    },

    /// Copy ignored files from current worktree to main
    Push {
        #[arg(value_name = "PATH")]
        paths: Vec<String>,
    },

    /// Print path to worktree
    Path { name: String },

    /// Output shell integration script
    Init {
        #[arg(value_enum)]
        shell: Shell,
    },

    /// Output completions (for shell integration)
    #[command(hide = true)]
    Complete {
        /// Subcommand context (go, rm, path, etc.)
        #[arg(value_name = "CMD")]
        cmd: Option<String>,
    },
}

#[derive(Clone, clap::ValueEnum)]
enum Shell {
    Bash,
    Zsh,
    Fish,
}

impl Cli {
    pub fn run(&self) -> Result<()> {
        // Check for orphaned worktree first (user stuck in deleted directory)
        // Only check for commands that need repo context and have no explicit target
        let needs_orphan_check = matches!(
            (&self.command, &self.name),
            (None, None) |  // bare `grove` -> list
            (Some(Commands::List), _) |
            (Some(Commands::Go { name: None, .. }), _) // interactive go
        );

        if needs_orphan_check && commands::check_orphaned_worktree()? {
            return Ok(()); // Already handled - cd'd to main repo
        }

        match &self.command {
            Some(Commands::Go {
                name: Some(name),
                base,
            }) => commands::go(name, base.as_deref()),
            Some(Commands::Go { name: None, .. }) => commands::go_interactive(),
            Some(Commands::Add { name, base }) => commands::add(name, base.as_deref()),
            Some(Commands::Remove { name, force }) => commands::rm(name, *force),
            Some(Commands::Merge {
                source,
                into,
                message,
                rm,
            }) => commands::merge(source.as_deref(), into.as_deref(), message.as_deref(), *rm),
            Some(Commands::List) => commands::list(),
            Some(Commands::Prune) => commands::prune(),
            Some(Commands::Sync) => commands::sync(),
            Some(Commands::Clean { branch, dry_run }) => {
                commands::clean(branch.as_deref(), *dry_run)
            }
            Some(Commands::Done) => commands::done(),
            Some(Commands::Pull { paths }) => commands::pull(paths),
            Some(Commands::Push { paths }) => commands::push(paths),
            Some(Commands::Path { name }) => commands::path(name),
            Some(Commands::Init { shell }) => match shell {
                Shell::Bash => crate::shell::init_bash(),
                Shell::Zsh => crate::shell::init_zsh(),
                Shell::Fish => crate::shell::init_fish(),
            },
            Some(Commands::Complete { cmd }) => commands::complete(cmd.as_deref()),
            None => {
                // No subcommand - check for positional name arg
                if let Some(name) = &self.name {
                    commands::go(name, self.base.as_deref())
                } else {
                    // No name - show list
                    commands::list()
                }
            }
        }
    }
}
