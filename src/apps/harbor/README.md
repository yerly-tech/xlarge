# xlarge

`xlarge` installs and runs [Yerly XL](https://xl.yerly.app), the ERP for small
businesses, on your own server. It is one command with three faces: a terminal
UI, a command line whose reading commands take `--json`, and an MCP server for
an AI agent.

```sh
cargo install xlarge
```

This builds the command from source. It needs Rust 1.97.1 or newer and a C
compiler.

```sh
xlarge             # the terminal UI
xlarge check       # can this machine run it? Changes nothing.
xlarge status      # each service's health, the disk, the memory
xlarge doctor      # findings, in sentences. Changes nothing.
xlarge backup      # take a backup; `xlarge backup list` shows them
xlarge mcp         # the same actions for an agent; writes stay off by default
```

`xlarge install` and `xlarge update` read a release manifest and take it only
when both of its signatures verify against the keys built into the command. This
version carries no release key yet, so it refuses every signed release. A
manifest you built yourself installs with `--unsigned-manifest`, and the command
says what it skipped.

The server needs Linux, two processors, 4 GiB of memory, 10 GiB of free disk and
Docker with Compose v2.

- [What Yerly XL is](https://github.com/yerly-tech/xlarge#readme)
- [Every command](https://github.com/yerly-tech/xlarge/blob/main/docs/installer.md)
- [Self-hosting, step by step](https://github.com/yerly-tech/xlarge/blob/main/docs/self-host.md)

The package also installs `xlharbor`, the command's previous name. It prints the
new name and runs the same command, and it goes away after one release.

## Licence

[FSL-1.1-ALv2](https://github.com/yerly-tech/xlarge/blob/main/LICENSE): free to
run for your own company. Each release becomes Apache-2.0 two years after it is
published.
