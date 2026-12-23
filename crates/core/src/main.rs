//! `paseka`: command-line entry of the ecosystem core.
//!
//! `--version` and `contracts` are answered here; `inbox ...`, `status ...` and `doctor ...` run
//! the `paseka-inbox` binary next to this one (ADR-0007, ADR-0040), so this binary links no
//! `SQLite`, `report ...` runs `paseka-engine report ...` (ADR-0116), `feedback ...` runs
//! `paseka-feedback ...` (ADR-0127, ADR-0131) and `plugin ...` runs `paseka-plugins ...`
//! (ADR-0133).

#![forbid(unsafe_code)]
#![cfg_attr(not(test), warn(clippy::disallowed_methods))]

use std::io::Write;
use std::os::unix::process::CommandExt;
use std::process::{Command, ExitCode};

const USAGE: &str =
    "usage: paseka [--version | contracts | inbox ARGS... | status [--config PATH] \
| doctor [--config PATH] | report export [--config PATH] [--out PATH] | feedback ARGS...
| plugin list|enable NAME|disable NAME [--config PATH] | plugin check DIR
| plugin install DIR|ARCHIVE [--config PATH] | plugin remove NAME [--yes] [--config PATH] | --help]
  status   the daemons, the owner session and the gateway routes, one line each
  doctor   after an install: kernel, systemd, units, sockets, qb health, the hive's release, the bot token,
           a newer release of the install's channel and each connector, one ok or FAIL line each;
           exit 0 only when every check is ok
  report   export the engine's event journal, which holds no conversation text, into one
           file to send by hand; nothing is sent
  feedback cases, insights, a batch or bug report to approve by its hash and export
           (`paseka feedback --help`); nothing leaves without your yes
  plugin   the product plugins: list them, turn one on (its tools reach the bot at its next
           turn) or off (its data is kept), check a package folder, install your own plugin from
           a folder or archive (it stays off; an upgrade of paseka keeps it) or remove it
";

fn main() -> ExitCode {
    let arg = std::env::args_os().nth(1);
    let mut out = std::io::stdout().lock();
    let result = match arg.as_ref().and_then(|a| a.to_str()) {
        None | Some("--version" | "-V") => {
            writeln!(out, "paseka {}", paseka_contracts::BUILD_VERSION)
        }
        Some("contracts") => paseka_contracts::CONTRACTS
            .iter()
            .try_for_each(|c| writeln!(out, "{} {} {}", c.id, c.version, c.file)),
        Some("--help" | "-h") => out.write_all(USAGE.as_bytes()),
        Some("inbox") => return forward("paseka-inbox", 2),
        Some("status" | "doctor") => return forward("paseka-inbox", 1),
        Some("report") => return forward("paseka-engine", 1),
        Some("feedback") => return forward("paseka-feedback", 2),
        Some("plugin") => return forward("paseka-plugins", 2),
        Some(_) => {
            let _ = std::io::stderr().write_all(USAGE.as_bytes());
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::from(1),
    }
}

/// Replaces this process with the binary `name` from the directory of this executable, never
/// from `PATH`, passing the arguments from position `from` on unchanged; returns only on failure.
fn forward(name: &str, from: usize) -> ExitCode {
    let sibling = match std::env::current_exe() {
        Ok(exe) => exe.with_file_name(name),
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "paseka: own executable path: {e}");
            return ExitCode::from(1);
        }
    };
    let e = Command::new(&sibling)
        .args(std::env::args_os().skip(from))
        .exec();
    let _ = writeln!(
        std::io::stderr(),
        "paseka: cannot run {}: {e}",
        sibling.display()
    );
    ExitCode::from(1)
}
