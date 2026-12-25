# Security policy

rattleDB is alpha software. Don't expose it to untrusted networks or store data you can't afford to lose.

## Report a vulnerability

Please don't open a public issue. Use [private vulnerability reporting](https://github.com/Dampish0/rattledb/security/advisories/new) and include the version or commit, the configuration, and the steps that show the problem.

## Supported versions

Only the latest release and `main` receive fixes.

## What to know before you run it

- Without `--hba`, the server trusts every connection. [docs/auth.md](docs/auth.md) covers passwords and access rules.
- Native TLS is experimental and hasn't had an independent review. [docs/tls-proxy.md](docs/tls-proxy.md) shows how to put a reviewed TLS proxy in front.
- The build proves memory safety. It doesn't prove that access rules, cryptography or SQL privileges are correct, so problems there are in scope.
