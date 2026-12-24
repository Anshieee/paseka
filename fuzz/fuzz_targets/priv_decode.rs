//! The request line of `paseka-priv serve` (ADR-0073 section 7), a root daemon's input from other
//! uids: arbitrary bytes into `wire::decode`, never a panic. Anything but `{"op":"list"}` or a
//! well-formed `run` is a `Fault`; an accepted request encodes back to a line that decodes to
//! itself; a `run` resolves against a fixed policy only by an id the policy has, with exactly one
//! listed argument for a command with a slot and none for one without.
#![no_main]
use std::sync::OnceLock;

use libfuzzer_sys::fuzz_target;
use paseka_priv::policy::{self, Policy, Refusal};
use paseka_priv::wire::{self, Request};

const POLICY: &str = r#"
allowed_uids = [1000]

[[command]]
id = "echo"
argv = ["/bin/echo", "a"]

[[command]]
id = "status"
argv = ["/usr/bin/systemctl", "is-active", "{arg}"]
arg = ["a.service", "b.service"]
"#;

fn policy() -> &'static Policy {
    static POLICY_OF: OnceLock<Policy> = OnceLock::new();
    POLICY_OF.get_or_init(|| policy::parse(POLICY).expect("the synthetic policy parses"))
}

fuzz_target!(|data: &[u8]| {
    let Ok(req) = wire::decode(data) else { return };
    let line = wire::encode(&req);
    assert_eq!(line.last(), Some(&b'\n'), "a request line ends with its newline");
    let body = &line[..line.len() - 1];
    assert!(!body.contains(&b'\n'), "one line");
    assert_eq!(wire::decode(body), Ok(req.clone()), "encode then decode is the request");
    let Request::Run { id, args } = req else { return };
    let policy = policy();
    match policy.resolve(&id, &args) {
        Ok((cmd, argv)) => {
            assert_eq!(cmd.id, id, "resolved to the command asked for");
            assert_eq!(argv.len(), cmd.argv.len(), "the policy's argv, filled in");
            if cmd.arg.is_empty() {
                assert!(args.is_empty(), "no argument for a command without a slot");
                assert_eq!(argv, cmd.argv, "argv unchanged without a slot");
            } else {
                assert!(args.len() == 1 && cmd.arg.contains(&args[0]), "one listed argument");
            }
        }
        Err(Refusal::UnknownCommand) => {
            assert!(policy.commands.iter().all(|c| c.id != id), "a known id refused as unknown");
        }
        Err(Refusal::BadArgument) => {
            assert!(policy.commands.iter().any(|c| c.id == id), "an unknown id refused as bad argument");
        }
    }
});
