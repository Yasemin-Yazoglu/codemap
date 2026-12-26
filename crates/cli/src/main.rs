use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use codemap_cli::{explain, find, indexer, notes, report};
use codemap_core::store::Store;
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "codemap", version, about = "Understand your Next.js codebase")]
struct Cli {
    /// Project root (the directory containing package.json).
    #[arg(long, short, global = true, default_value = ".")]
    root: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Parse the project and update the index in `.codemap/`.
    Index,
    /// List App Router routes with their layouts and route-handler methods.
    Routes,
    /// Show where a function, component or variable is defined and who imports it.
    Show { name: String },
    /// Show the JSX render structure of a component.
    Tree { name: String },

    /// Show where a component is rendered, up to its route.
    Usages { name: String },

    /// Show which props a component receives and where the values come from.
    Props { name: String },

    /// What is it, what does it do, where is it used?
    Explain { name: String },

    /// Find the code for a change described in plain English.
    Find {
        #[arg(required = true)]
        question: Vec<String>,
    },

    /// List components, hooks and functions without a doc comment.
    Undocumented,

    /// Hand-written explanations (JSON output, used by the editor extension).
    Note {
        action: NoteAction,
        /// Path relative to the project root.
        file: String,
        /// Function or component name (not needed for `list`).
        name: Option<String>,
    },

    /// Show everything that gets rendered for a route.
    Flow { url: String },
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum NoteAction {
    Get,
    /// Reads the text from standard input.
    Set,
    Approve,
    Delete,
    List,
    /// Where the function or component is used.
    Uses,
}

fn open_store(root: &std::path::Path) -> Result<Store> {
    let dir = root.join(".codemap");
    std::fs::create_dir_all(&dir)?;
    // Keep the index out of version control without touching the user's own .gitignore.
    let ignore = dir.join(".gitignore");
    if !ignore.exists() {
        std::fs::write(ignore, "*\n")?;
    }
    Store::open(&dir.join("index.db"))
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let root = cli.root.canonicalize()?;
    if !root.join("package.json").exists() {
        bail!(
            "{} has no package.json; pass the project root with --root",
            root.display()
        );
    }
    let mut store = open_store(&root)?;
    // Queries always see a fresh index; unchanged files are skipped by hash, so this is cheap.
    let rep = indexer::index_project(&root, &mut store)?;

    match cli.command {
        Command::Index => {
            let (files, symbols, imports) = store.counts()?;
            println!(
                "Indexed {} files ({} updated, {} removed): {symbols} symbols, {imports} imports",
                files, rep.reindexed, rep.removed
            );
            for (path, err) in &rep.failed {
                eprintln!("warning: {path}: {err}");
            }
        }
        Command::Routes => print!("{}", report::routes(&store)?),
        Command::Show { name } => print!("{}", report::show(&store, &name)?),
        Command::Tree { name } => print!("{}", report::tree(&store, &name)?),
        Command::Usages { name } => print!("{}", report::usages(&store, &name)?),
        Command::Props { name } => print!("{}", report::props(&store, &name)?),
        Command::Explain { name } => print!("{}", explain::explain(&store, &root, &name)?),
        Command::Find { question } => print!("{}", find::find(&store, &root, &question.join(" "))?),
        Command::Undocumented => print!("{}", explain::undocumented(&store)?),
        Command::Note { action, file, name } => {
            let name = || name.as_deref().context("this action needs a function name");
            let result = match action {
                NoteAction::Get => notes::get(&store, &root, &file, name()?)?,
                NoteAction::Set => {
                    let text = std::io::read_to_string(std::io::stdin())?;
                    notes::set(&store, &root, &file, name()?, &text)?
                }
                NoteAction::Approve => notes::approve(&store, &root, &file, name()?)?,
                NoteAction::Delete => notes::delete(&store, &root, &file, name()?)?,
                NoteAction::List => notes::list(&store, &root, &file)?,
                NoteAction::Uses => notes::uses(&store, &root, &file, name()?)?,
            };
            println!("{result}");
        }
        Command::Flow { url } => print!("{}", report::flow(&store, &url)?),
    }
    Ok(())
}
