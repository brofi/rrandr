use std::error::Error;
use std::process::{Command, Stdio};
use std::thread;

use glib::shell_parse_argv;
use gtk::glib;
use log::{error, log, warn, Level};

pub fn spawn(hook: &str) -> Result<(), Box<dyn Error>> {
    let args = shell_parse_argv(hook)?;
    let (cmd, args) = args.split_first().ok_or("Empty hook command")?;
    let child = Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    thread::spawn(move || match child.wait_with_output() {
        Ok(output) if output.status.success() => log_stream(&output.stdout, Level::Info),
        Ok(output) => {
            warn!("Hook exited with {}", output.status);
            log_stream(&output.stderr, Level::Warn);
        }
        Err(e) => error!("Failed to wait for hook: {e}"),
    });
    Ok(())
}

fn log_stream(bytes: &[u8], lvl: Level) {
    let text = String::from_utf8_lossy(bytes);
    let text = text.trim_end_matches('\n');
    if !text.is_empty() {
        log!(lvl, "{text}");
    }
}
