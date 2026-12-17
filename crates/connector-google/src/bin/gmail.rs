//! `paseka-connector-gmail`: the Gmail source connector of C11 (ADR-0191), one run per start.

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    paseka_connector_google::gmail::main(
        &args,
        &mut std::io::stdin().lock(),
        std::io::stdout().lock(),
    )
}
