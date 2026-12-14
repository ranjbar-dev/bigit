# Security policy

## Reporting a vulnerability

Please do not report security problems in public issues, pull requests or discussions.

Report them privately through GitHub's private vulnerability reporting for this repository: open the **Security** tab of <https://github.com/ranjbar-dev/bigit> and choose **Report a vulnerability**. If that button is not available, open a public issue that only asks for a private contact, without any details of the problem.

Please include:

- the affected component (server, web app, runner, registry, deployment files) and version or commit;
- the steps to reproduce, or a proof of concept;
- the impact as you understand it.

We acknowledge reports within 7 days, keep you informed while we work on a fix and credit you in the release notes unless you ask us not to. Please give us a reasonable time to release a fix before you disclose the problem publicly.

## Supported versions

BiGit is released from the `master` branch; fixes go into the latest commit. Self-hosted installations should upgrade to the release that contains the fix (docs/admin/UPGRADE.md). Release notes call out security fixes.

## Scope

In scope: the code and deployment files in this repository. Out of scope: findings that need an already compromised host or administrator account, denial of service by volume alone, and reports from automated scanners without a demonstrated impact.

The controls BiGit is built to meet are listed in [docs/SECURITY.md](docs/SECURITY.md).
