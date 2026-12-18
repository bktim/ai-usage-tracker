# Security policy

aiu works with the logins of your AI tools, so security reports are welcome and taken
seriously.

## Reporting a vulnerability

Please **don't open a public issue**. Report it privately through GitHub:
[**Report a vulnerability**](https://github.com/bktim/ai-usage-tracker/security/advisories/new)
(Security tab → *Report a vulnerability*).

Useful to include: the aiu version (`aiu --version`), your OS, what an attacker could do,
and how to reproduce it. Please don't include real tokens or keys — redact them.

You can expect an answer within a week. Fixes ship as a new release, with a GitHub security
advisory describing the problem once a fixed version is out.

## What counts

In scope, for example:

- a credential (token, API key, cookie) sent anywhere but its own provider, written to a
  file, log, cache or error message, or exposed to other programs;
- aiu changing or breaking another tool's login;
- TLS or certificate checking that can be bypassed;
- the release, Homebrew or signing pipeline delivering something other than this source.

Out of scope: a provider changing its private endpoints (that is a bug — open an issue), and
anything that needs an attacker who already runs code as your user.

## Supported versions

Only the latest release gets fixes.
