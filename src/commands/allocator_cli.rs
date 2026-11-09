//! `c allocator`: inspect, validate or reserve `_meta_c_state` allocator state.
use super::query::{json_packet, text_packet};
use crate::{
    Result, allocator, command_context::CommandContext, coordination, packet::PacketOutput,
};
use anyhow::Context;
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
    if let Action::Reserve {
        count,
        lane,
        purpose,
        json,
    } = parsed.action
    {
        context.project.mutation_ready()?;
        coordination::primary_only(&context.project)?;
        let reservation = allocator::reserve(&context.project, count, &lane, &purpose)?;
        if json {
            return json_packet(&reservation);
        }
        let first = reservation["first"]
            .as_u64()
            .context("reservation lacks first ID")?;
        let last = reservation["last"]
            .as_u64()
            .context("reservation lacks last ID")?;
        return Ok(text_packet(format!(
            "RESERVED {}",
            allocator::display_range(first, last)
        )));
    }
    let state = allocator::read(&context.project)?;
    let next = state["next_id"]
        .as_u64()
        .context("allocator state lacks next ID")?;
    if matches!(parsed.action, Action::Peek) {
        return Ok(text_packet(format!("C{next}")));
    }
    let allocations = state["allocations"]
        .as_array()
        .context("allocator state lacks allocations")?;
    Ok(text_packet(format!(
        "PASS _meta_c_state next=C{next} allocations={}",
        allocations.len()
    )))
}
