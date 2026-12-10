# Security Policy

## Supported Versions

| Version | Supported |
| ------- | --------- |
| 1.0.x   | Yes       |

## Reporting a Vulnerability

Slipstream handles network sockets, VPN interface binding (`slipstream-net`),
protocol encryption (`slipstream-mse`), local HTTP 206 streaming, and `0600`
Unix domain socket IPC. We take security vulnerabilities seriously.

**Please do not report security vulnerabilities through public GitHub issues.**

Instead, please use GitHub's **Private Vulnerability Reporting** ("Report a
vulnerability" under the repository's **Security** tab) and include:

- A clear description of the vulnerability and its potential impact
- Steps to reproduce or a minimal proof-of-concept
- Affected component(s) (e.g. `slipstream-net`, `slipstream-mse`, `slipstream-core`, `src-tauri`)

We will acknowledge receipt within 72 hours and work with you to validate and
patch the issue before coordinated disclosure.
