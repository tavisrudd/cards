//! Socket-backed presentation preserves the ordinary CLI's output decisions.
use crate::{
    display,
    model::Card,
    output::{OutputOptions, trim_banner, viewer},
    packet::{self, PacketOutput},
    project::Project,
    provider::CardFilesystem,
    provider_socket::{self, ViewerStyle},
};
use anyhow::Result;
use std::io::{IsTerminal, Write};

pub fn packet(project: &Project, options: &OutputOptions, packet: PacketOutput) -> Result<i32> {
    let pretty =
        options.pretty || (options.command == "members" && std::io::stdout().is_terminal());
    let name = if pretty {
        String::new()
    } else {
        format!(
            "*c {}*",
            if options.command == "next" {
                "status"
            } else {
                &options.command
            }
        )
    };
    let mut backend = CardFilesystem::new(project.clone());
    let context = if packet.sources.len() == 1 {
        packet
            .sources
            .first()
            .filter(|source| source.revision.is_none())
            .map(|source| backend.publish_context_source(&source.path))
            .transpose()?
    } else {
        None
    };
    let sources = packet
        .sources
        .iter()
        .map(|source| source.path.clone())
        .collect::<Vec<_>>();
    let uri = backend.publish_packet(
        display::text(&packet.text),
        name,
        options.cwd.clone(),
        context,
        &crate::provider::packet_label(&options.command, &packet.text, &sources),
    )?;
    let result = provider_socket::launch(
        backend,
        vec![uri],
        &viewer()?,
        if pretty {
            ViewerStyle::Pretty
        } else {
            ViewerStyle::Interactive
        },
    )?;
    if pretty {
        std::io::stdout().write_all(trim_banner(&result.stdout))?;
    }
    Ok(result.code)
}

pub fn pretty_full(project: &Project, cards: &[Card]) -> Result<i32> {
    let packet = PacketOutput {
        text: cards
            .iter()
            .map(packet::pretty_full)
            .collect::<Result<Vec<_>>>()?
            .join("\n\n")
            + "\n",
        sources: cards
            .iter()
            .map(|card| {
                Ok(packet::SourceOrigin {
                    path: card.path.canonicalize()?,
                    revision: None,
                })
            })
            .collect::<Result<_>>()?,
    };
    self::packet(
        project,
        &OutputOptions {
            command: "show-full".into(),
            pretty: true,
            print: false,
            json: false,
            cwd: project.root.clone(),
            members_count: None,
            stale_count: None,
        },
        packet,
    )
}
