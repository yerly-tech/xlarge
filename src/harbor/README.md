# xlarge-installer

The library behind [`xlarge`](https://crates.io/crates/xlarge), the command that
installs, checks, backs up and updates a self-hosted
[Yerly XL](https://xl.yerly.app). To get the command:

```sh
cargo install xlarge
```

Every action (check, install, status, logs, backup, restore, update, rollback) is
a function here that returns a typed result; the terminal UI, the command line
and the MCP server in `xlarge` only draw it. The library is published because the
command needs it. Its functions may change in any release, so a program of your
own is better served by `xlarge … --json`.

The [main README](https://github.com/yerly-tech/xlarge#readme) says what Yerly XL
is.

## Licence

[FSL-1.1-ALv2](https://github.com/yerly-tech/xlarge/blob/main/LICENSE).
