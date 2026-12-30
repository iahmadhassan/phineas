//! `phineas view`: explore a scan in the browser.

use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use phineas_view::{Scan, Server};

use crate::CommandResult;

#[derive(Debug, clap::Args)]
pub struct Args {
    /// Folder that `phineas scan --out` wrote
    #[arg(value_name = "FOLDER")]
    folder: PathBuf,

    /// The prompts file that was given to `phineas scan`, to show what the model read
    #[arg(long, value_name = "FILE")]
    prompts: Option<PathBuf>,

    /// Port to serve the page on [default: any free one]
    #[arg(long, value_name = "N", default_value_t = 0, hide_default_value = true)]
    port: u16,

    /// Print the address, but do not open a browser
    #[arg(long)]
    no_open: bool,
}

pub fn run(args: &Args) -> CommandResult {
    let mut scan = Scan::open(&args.folder)?;
    if let Some(prompts) = &args.prompts {
        scan.add_texts(prompts)?;
    }
    let server = Server::bind(scan, args.port)?;
    let url = server.url();
    println!("Showing {} at {url}", args.folder.display());
    println!("The address is secret and works only on this computer. Press Ctrl+C to stop.");
    if !args.no_open
        && let Err(error) = open_browser(&url)
    {
        eprintln!("warning: could not open a browser ({error}). Open the address above yourself");
    }
    Ok(server.run()?)
}

/// Every account on a computer can see the arguments of a running program. So the browser
/// gets the path of a file that only this user can read, and that file leads to the address.
fn open_browser(url: &str) -> std::io::Result<()> {
    let mut file = tempfile::Builder::new()
        .prefix("phineas-")
        .suffix(".html")
        .tempfile()?;
    write!(
        file,
        "<!doctype html><meta charset=\"utf-8\"><title>phineas</title>\
         <meta http-equiv=\"refresh\" content=\"0; url={url}\">\
         <p><a href=\"{url}\">Open phineas</a></p>"
    )?;
    file.flush()?;
    open::that_detached(file.path())?;
    // A browser that has to start first can take a while to read it.
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(60));
        drop(file);
    });
    Ok(())
}
