# Contracts

| Id | Contract |
|---|---|
| C1 | event of the owner inbox |
| C2 | MCP tools of the core |
| C3 | card → head → report |
| C4 | qb API (vendored) |
| C4G | qb model gateway (vendored) |
| C5 | A2A gate, owner side |
| C6 | runtime adapter protocol |
| C7 | garden search and proposals |
| C8 | session journal of the engine |
| C9 | `paseka.toml`, the deployment config |
| C10 | archive of raw source items |
| C11 | source connector and its runner |
| C12 | product plugin: its package, program and tools |
| C13 | batch of anonymous statistics of the feedback |
| C14 | bug report |

They are JSON Schema 2020-12 / OpenAPI 3.1 files in [`contracts/`](../../contracts/), with golden
fixtures and a changelog, so components in any language (including the existing Python
ones) can use them. [`contracts/index.json`](../../contracts/index.json) names each one's file and
version; the rules are in [`contracts/README.md`](../../contracts/README.md).
