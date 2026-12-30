//! `phineas view`: explore a scan in the browser.

use std::path::PathBuf;

use phineas_view::{Scan, Server};

use crate::CommandResult;

#[derive(Debug, clap::Args)]
pub struct Args {
    /// Folder that `phineas scan --out` wrote
    #[arg(value_name = "FOLDER")]
    folder: PathBuf,

    /// Port to serve the page on [default: any free one]
    #[arg(long, value_name = "N", default_value_t = 0, hide_default_value = true)]
    port: u16,

    /// Print the address, but do not open a browser
    #[arg(long)]
    no_open: bool,
}

pub fn run(args: &Args) -> CommandResult {
    let server = Server::bind(Scan::open(&args.folder)?, args.port)?;
    let url = server.url();
    println!("Showing {} at {url}", args.folder.display());
    println!("Only this computer can open it. Press Ctrl+C to stop.");
    if !args.no_open
        && let Err(error) = open::that_detached(&url)
    {
        eprintln!("warning: could not open a browser ({error}). Open the address above yourself");
    }
    Ok(server.run()?)
}
