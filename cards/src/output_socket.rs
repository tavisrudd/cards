//! Socket-backed presentation for the interactive pere TUI only. Static output
//! (--print, --json, plain and --pretty renders) never opens the socket; see
//! output::emit and output::full.
use crate::{
    display,
    output::{OutputOptions, viewer},
    packet::PacketOutput,
    project::Project,
    provider::CardFilesystem,
    provider_socket::{self, ViewerStyle},
};
use anyhow::Result;

pub fn packet(project: &Project, options: &OutputOptions, packet: PacketOutput) -> Result<i32> {
    let name = format!(
        "*c {}*",
        if options.command == "next" {
            "status"
        } else {
            &options.command
        }
    );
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
    if let Some(overview) = &options.overview {
        backend.make_live(&uri, overview.clone());
    }
    backend.list_only_packet(&uri)?;
    let result = provider_socket::launch(backend, vec![uri], &viewer()?, ViewerStyle::Interactive)?;
    Ok(result.code)
}
