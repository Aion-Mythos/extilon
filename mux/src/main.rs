// SPDX-License-Identifier: GPL-3.0-or-later
//! Starts the daemon. Windows do this by themselves when it is not running.

use std::process::ExitCode;

use extilon_mux::Server;

fn main() -> ExitCode {
    // Leaves the terminal and the process group it was started from, so that
    // closing that terminal or pressing Ctrl+C there does not reach it. Fails
    // only if it leads a group already, and then a shell started it by hand.
    let _ = rustix::process::setsid();
    // Otherwise the directory it was started in could never be unmounted.
    let _ = std::env::set_current_dir("/");

    let run = || Server::bind(&extilon_proto::path()?)?.map_or(Ok(()), Server::run);
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("extilon-mux: {error}");
            ExitCode::FAILURE
        }
    }
}
