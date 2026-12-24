// SPDX-License-Identifier: GPL-3.0-or-later
//! The commands of `extilon`, such as `extilon ls`. They run before Qt starts,
//! and those that do not open a window never start it.

use std::{env, fmt};

use extilon_config::load_layout;
use extilon_layout::Layout;
use extilon_proto::{
    ConnectError, Connection, Named, SessionInfo, Start, Target, ToDaemon, ToWindow, path,
};

use crate::client::plain_shell;

const HELP: &str = "\
Usage: extilon [COMMAND]

Without a command, a window shows the session that was left last.

Commands:
  attach NAME            Show the session with this name, or create it
  ls                     List all sessions
  kill [--anyway] NAME   End a session and everything that runs in it
  layout NAME            Open the panes described in layouts/NAME.lua: in a new
                         tab, or in a new window outside of Extilon
  help                   Show this text";

#[derive(Debug, PartialEq)]
enum Command {
    Window(Named),
    List,
    Kill { name: String, anyway: bool },
    Layout(String),
    Help,
}

/// Why a command did not work, for the user.
#[derive(Debug, PartialEq)]
pub(crate) struct Error(String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl<E: std::error::Error> From<E> for Error {
    fn from(error: E) -> Self {
        Self(error.to_string())
    }
}

/// Does what the arguments ask for. If that needs a window, returns the session
/// for it, and what to start if the session is new.
pub(crate) fn run() -> Result<Option<(Named, Layout<Start>)>, Error> {
    let args: Vec<_> = env::args_os().skip(1).map(|arg| arg.to_string_lossy().into()).collect();
    match parse(&args)? {
        Command::Window(session) => return Ok(Some((session, plain_shell()))),
        Command::Layout(name) => {
            let layout = load_layout(&extilon_config::directory(), &name)?;
            // Set in every pane, see `extilon-mux`.
            let Ok(session) = env::var("EXTILON_SESSION") else {
                return Ok(Some((Named::New, layout)));
            };
            ask(&ToDaemon::NewTab { session: Some(session), layout })?;
        }
        Command::List => match ask(&ToDaemon::List) {
            Ok(sessions) => print!("{}", table(&sessions)),
            Err(Refused::Connect(ConnectError::NotRunning)) => {}
            Err(error) => return Err(error.into()),
        },
        Command::Kill { name, anyway } => {
            match ask(&ToDaemon::Close { target: Target::Session(name.clone()), anyway }) {
                Err(Refused::Connect(ConnectError::NotRunning)) => {
                    return Err(Error(format!("there is no session \"{name}\"")));
                }
                result => drop(result?),
            }
        }
        Command::Help => println!("{HELP}"),
    }
    Ok(None)
}

fn parse(args: &[String]) -> Result<Command, Error> {
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    Ok(match args[..] {
        [] => Command::Window(Named::Any),
        ["attach", name] => Command::Window(Named::Name(name.into())),
        ["ls"] => Command::List,
        ["kill", "--anyway", name] | ["kill", name, "--anyway"] => {
            Command::Kill { name: name.into(), anyway: true }
        }
        ["kill", name] if name != "--anyway" => Command::Kill { name: name.into(), anyway: false },
        ["layout", name] => Command::Layout(name.into()),
        ["help" | "--help" | "-h"] => Command::Help,
        ["attach" | "kill" | "layout", ..] => {
            return Err(Error(format!("{} needs one name", args[0])));
        }
        _ => return Err(Error(format!("unknown command \"{}\"\n\n{HELP}", args.join(" ")))),
    })
}

/// Why the daemon did not do something.
#[derive(Debug)]
enum Refused {
    Connect(ConnectError),
    Failed(String),
    Risky(String),
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connect(error) => error.fmt(f),
            Self::Failed(text) => f.write_str(text),
            Self::Risky(reason) => write!(f, "{reason}. Use --anyway to end the session anyway"),
        }
    }
}

impl std::error::Error for Refused {}

/// Sends one message and waits for the answer: the sessions, or nothing if a
/// tab was opened.
fn ask(message: &ToDaemon) -> Result<Vec<SessionInfo>, Refused> {
    let io = |error| Refused::Connect(ConnectError::Io(error));
    let mut connection = Connection::open(&path().map_err(io)?).map_err(Refused::Connect)?;
    connection.send(message).map_err(io)?;
    loop {
        match connection.receive().map_err(io)? {
            ToWindow::Sessions(sessions) => return Ok(sessions),
            ToWindow::Opened { .. } => return Ok(Vec::new()),
            ToWindow::Failed(text) => return Err(Refused::Failed(text)),
            ToWindow::Risky { reason, .. } => return Err(Refused::Risky(reason)),
            _ => {}
        }
    }
}

fn table(sessions: &[SessionInfo]) -> String {
    let width = sessions.iter().map(|session| session.name.chars().count()).max().unwrap_or(0);
    let count = |number, what| format!("{number} {what}{}", if number == 1 { "" } else { "s" });
    let line = |session: &SessionInfo| {
        let (tabs, panes) = (count(session.tabs, "tab"), count(session.panes, "pane"));
        let windows = count(session.windows, "window");
        format!("{:width$}  {tabs}, {panes}, {windows}\n", session.name)
    };
    sessions.iter().map(line).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(line: &str) -> Result<Command, Error> {
        parse(&line.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn commands_are_understood() {
        let kill = |anyway| Ok(Command::Kill { name: "work".into(), anyway });
        assert_eq!(command(""), Ok(Command::Window(Named::Any)));
        assert_eq!(command("attach work"), Ok(Command::Window(Named::Name("work".into()))));
        assert_eq!(command("ls"), Ok(Command::List));
        assert_eq!(command("kill work"), kill(false));
        assert_eq!(command("kill work --anyway"), kill(true));
        assert_eq!(command("kill --anyway work"), kill(true));
        assert_eq!(command("layout dev"), Ok(Command::Layout("dev".into())));
        assert_eq!(command("--help"), Ok(Command::Help));
        for line in ["kill", "kill --anyway", "attach", "attach a b", "ls all", "-x"] {
            assert!(command(line).is_err(), "{line}");
        }
    }

    #[test]
    fn sessions_are_listed_in_columns() {
        let info =
            |name: &str, tabs, windows| SessionInfo { name: name.into(), tabs, panes: 3, windows };
        let text = table(&[info("1", 1, 0), info("work", 2, 1)]);
        assert_eq!(text, "1     1 tab, 3 panes, 0 windows\nwork  2 tabs, 3 panes, 1 window\n");
    }
}
