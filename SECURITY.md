# Security Policy

## Supported Versions

Security fixes are released on the latest `0.x` minor release (and the latest major release once `1.0.0` is tagged).

## Reporting a Vulnerability

**Do not open a public GitHub issue for security vulnerabilities.**

Report vulnerabilities privately through GitHub Security Advisories:

- https://github.com/x-tangent-lab/machine/security/advisories/new

Include as much of the following as you can:
- Affected component and version (core library, JSON IR deserialization, runtime/shell executor, or `machine` CLI).
- Minimal reproduction `.machine` file, JSON IR payload, or CLI invocation.
- Impact assessment (shell/template interpolation bypass, process-group escape or leak, symlink/path traversal in module loading or `fmt`, or panic/DoS on untrusted JSON IR).

## Response Timeline

- **Acknowledgement:** within 72 hours.
- **Triage & plan:** within 7 days.
- **Fix & coordinated disclosure:** we coordinate fix release and advisory publication with the reporter before publishing details.
