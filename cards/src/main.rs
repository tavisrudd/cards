use clap::{CommandFactory, Parser};

fn main() {
    let arguments =
        cards::cli::Cli::parse_from(cards::cli::normalize(std::env::args_os().collect()));
    if arguments.pretty
        && arguments.print
        && !matches!(arguments.command, Some(cards::cli::Command::Check))
    {
        cards::cli::Cli::command()
            .error(
                clap::error::ErrorKind::ArgumentConflict,
                "--pretty conflicts with --plain/--print",
            )
            .exit();
    }
    let code = match cards::app::run(arguments) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("c: {}", cards::display::text(&format!("{error:#}")));
            1
        }
    };
    std::process::exit(code);
}
