//! Invocation-scoped discovery and caches shared by command handlers.
//!
//! Argument parsing stays independent of this module so help never reads a
//! project, probes Git, or searches agent transcripts.

use crate::{
    Result,
    cli::{Cli, Command},
    model::{Card, CardId},
    project::Project,
    provenance::{self, AgentContext},
    scheduling::{self, Graph},
};
use anyhow::bail;
use std::{cell::OnceCell, collections::BTreeMap, path::PathBuf};

pub struct CommandContext {
    pub arguments: Cli,
    pub project: Project,
    pub caller_directory: PathBuf,
    environment: BTreeMap<String, String>,
    identity: OnceCell<AgentContext>,
    graph: OnceCell<Graph>,
    standalone_edit: bool,
}

impl CommandContext {
    pub fn discover(arguments: Cli) -> Result<Self> {
        let current_directory = std::env::current_dir()?;
        let root = arguments.root.as_deref().unwrap_or(&current_directory);
        let standalone_edit = arguments.root.is_none()
            && matches!(
                arguments.command,
                Some(Command::Todo { .. } | Command::Stamp { .. })
            )
            && !current_directory
                .ancestors()
                .any(|path| path.join("AGENTS.md").is_file());
        let project = if standalone_edit {
            Project::for_file_edits(root)?
        } else {
            Project::discover(
                root,
                arguments.root.is_some(),
                arguments.notes_dir.as_deref(),
            )?
        };
        Ok(Self {
            arguments,
            project,
            caller_directory: current_directory,
            environment: std::env::vars().collect(),
            identity: OnceCell::new(),
            graph: OnceCell::new(),
            standalone_edit,
        })
    }

    pub fn is_standalone_edit(&self) -> bool {
        self.standalone_edit
    }

    pub fn environment(&self) -> &BTreeMap<String, String> {
        &self.environment
    }

    /// Read-only commands do not need to resolve agent provenance.
    pub fn identity(&self) -> Result<&AgentContext> {
        if self.identity.get().is_none() {
            let identity = provenance::resolve(&self.arguments.context, &self.environment)?;
            let _ = self.identity.set(identity);
        }
        Ok(self.identity.get().expect("identity initialized above"))
    }

    pub fn graph(&self) -> Result<&Graph> {
        if self.graph.get().is_none() {
            let graph = scheduling::snapshot(&self.project)?;
            let _ = self.graph.set(graph);
        }
        Ok(self.graph.get().expect("graph initialized above"))
    }

    /// A successful mutation invalidates the snapshot before producing a receipt.
    pub fn invalidate_graph(&mut self) {
        self.graph.take();
    }

    pub fn card(&self, id: CardId) -> Result<&Card> {
        let card = self.graph()?.get(id)?;
        if let Some(lane) = &self.arguments.lane
            && card.lane != *lane
        {
            bail!("{} belongs to {}", card.id, card.lane);
        }
        Ok(card)
    }

    /// A card a mutation may edit: it must parse fully, headings included,
    /// even though the tolerant snapshot lets reads proceed without that.
    pub fn editable_card(&self, id: CardId) -> Result<&Card> {
        self.card(id)?;
        self.graph()?.editable(id)
    }
}
