//! Compatibility entry point for the separately callable allocator interface.
use super::query::{json_packet, text_packet};
use crate::{
    Result, allocator, command_context::CommandContext, coordination, packet::PacketOutput,
};
use anyhow::{Context, bail};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "c allocator")]
struct Arguments {
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    Reserve {
        #[arg(long)]
        count: u64,
        #[arg(long)]
        lane: String,
        #[arg(long)]
        purpose: String,
        #[arg(long)]
        json: bool,
    },
    Peek,
    Check,
    SelfTest,
}

pub fn run(context: &CommandContext, arguments: &[String]) -> Result<PacketOutput> {
    let parsed = Arguments::try_parse_from(
        std::iter::once("c allocator").chain(arguments.iter().map(String::as_str)),
    )?;
    if matches!(parsed.action, Action::SelfTest) {
        allocator::self_test()?;
        return Ok(text_packet(
            "PASS atomic concurrent task-ID reservation self-test".into(),
        ));
    }
    let shared = coordination::snapshot(&context.project)?.is_some();
    if let Action::Reserve {
        count,
        lane,
        purpose,
        json,
    } = parsed.action
    {
        context.project.mutation_ready()?;
        coordination::primary_only(&context.project)?;
        let reservation = allocator::reserve(&context.project, count, &lane, &purpose, false)?;
        if json {
            return json_packet(&reservation);
        }
        let first = reservation["first"]
            .as_u64()
            .context("reservation lacks first ID")?;
        let last = reservation["last"]
            .as_u64()
            .context("reservation lacks last ID")?;
        let range = display_range(first, last);
        let receipt = if shared {
            format!("RESERVED {range}")
        } else {
            format!(
                "RESERVED {range} count={} sequence={} lane={lane}",
                reservation["count"], reservation["sequence"]
            )
        };
        return Ok(text_packet(receipt));
    }
    let state = allocator::read(&context.project)?;
    let next = state["next_id"].as_u64().context("ledger lacks next ID")?;
    if matches!(parsed.action, Action::Peek) {
        return Ok(text_packet(format!("C{next}")));
    }
    let allocations = state["allocations"]
        .as_array()
        .context("ledger lacks allocations")?;
    if shared {
        return Ok(text_packet(format!(
            "PASS _meta_c_state next=C{next} allocations={}",
            allocations.len()
        )));
    }
    let Some(latest) = allocations.last() else {
        bail!("ledger has no allocations");
    };
    let first = latest["first"]
        .as_u64()
        .context("allocation lacks first ID")?;
    let last = latest["last"]
        .as_u64()
        .context("allocation lacks last ID")?;
    Ok(text_packet(format!(
        "PASS {} next=C{next} allocations={} latest={}",
        context
            .project
            .notes
            .join("codex-task-id-allocations.json")
            .display(),
        allocations.len(),
        display_range(first, last)
    )))
}

fn display_range(first: u64, last: u64) -> String {
    if first == last {
        format!("C{first}")
    } else {
        format!("C{first}-C{last}")
    }
}
