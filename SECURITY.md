# Security Policy

## Supported Versions

Security updates are applied to the latest `0.3.x` release line on `main`:

| Version | Supported |
|---|---|
| `0.3.x` (latest on `main`) | Yes |
| `< 0.3.0` | No |

## Reporting a Vulnerability

**Please do not report security vulnerabilities through public GitHub issues, pull requests, or discussions.**

Instead, please report suspected vulnerabilities privately using [GitHub Security Advisories](https://github.com/wendadawen/CrossAgents/security/advisories/new).

When submitting a report, please include as much of the following as possible:

- Affected component(s) (e.g., Hub HTTP/SSE API, `iroh` link/tunnel, Tauri proxy, CLI driver, Android/PWA client, or orchestrator)
- CrossAgents version or commit SHA, and operating system
- Clear reproduction steps or proof-of-concept
- Potential security impact (e.g., unauthorized remote command execution, secret disclosure, privilege escalation, route allowlist bypass)

We will acknowledge receipt as soon as possible, investigate and validate the report, and coordinate a fix and advisory before public disclosure.

## Security Architecture & Scope

For an overview of CrossAgents' trust boundaries, pairing and permission model, desktop route allowlist (`apps/gui/shared/hub-routes.json`), secret storage (`.crossagents-api-key` `0600` permissions, proxy redaction, egress guards), and Tauri/WebView CSP posture, see [docs/SECURITY-MODEL.md](docs/SECURITY-MODEL.md).
