//! `paseka-connector-custom`, the C11 connector that serves the user's own source: the library's
//! [`paseka_connector_custom::run`], whose docs hold its argv, recipe and error codes.

use std::process::ExitCode;

fn main() -> ExitCode {
    paseka_connector_custom::run()
}
