# Reporting a vulnerability

Please do not open a public issue for a security problem.

Report it privately through GitHub's **Report a vulnerability** button, on this
repository's Security tab. If the button is not there, write to
[info@yerly.tech](mailto:info@yerly.tech) with "security" in the subject, and do
not put exploit details in a public place. Say what you found, how it can be
reproduced, and which version or commit you tested. You will get an answer, and a
fix is made in private before anything is announced.

A workspace's data lives in a database of its own, and a change made through the
server is written to a per-workspace hash-linked chain. That guarantee has
limits: a person's own preferences and a write that reports it changed nothing
are not recorded. The change and its entry are two writes, but a write is noted
in the database before its handler runs, and a call that stops between the
change and its entry (a crash, a dropped request, a failed audit write) is taken
into the chain as a write that began and was not seen to end (ADR 0011). A few
entries written outside the action door, such as a sign-in's, are still only
logged when they fail. A way across
that boundary, or a way to change the chain without it showing, is the most
serious kind of report this project can receive.

If someone disables the append-only protection and deletes the newest entries,
the remaining chain can still pass verification. Record the head number and
hash from `admin audit` outside the database. At the next check, use the
[read-only lookup](docs/self-host.md#comparing-a-saved-audit-head) to compare
the hash at that number with the saved hash. A missing entry or a different hash
means the chain no longer matches your record.

## Supported versions

Until the first release, only `main` gets security fixes. `CHANGELOG.md` lists
`0.1.0` as unreleased.

From the first release on, the latest 0.1.x release and `main` get security
fixes.
