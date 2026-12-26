# Security model

Samsara assumes a trusted operator, worker, repository, toolchain and dependency set. Review the pinned Git tree, including build scripts, tests and procedural macros. Do not automatically approve pull requests or run fork code on a privileged machine.

- Use a dedicated unprivileged account without deployment credentials, SSH agents or sensitive files. Offline Cargo resolution does not disable network access for code it runs.
- Keep `CI_STATE`, registry, database, logs and cache private and outside workload checkouts. Code running as the worker user can access same-user files. Do not publish raw snapshots.
- Treat systemd limits as resource controls. Treat evidence hashes as corruption checks, not protection from a compromised host. Neither is tenant isolation.
- On suspected compromise, stop workers, isolate state and rotate exposed credentials. Rebuild from reviewed sources on a clean host before trusting results again.

## Reporting a vulnerability

Use GitHub's **Report a vulnerability** option on the repository Security tab if available. Otherwise ask the maintainers for a private contact channel without posting exploit details. Include the affected version and a minimal, sanitized reproduction privately. Never attach credentials or a live state directory.
