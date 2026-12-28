# Security

## Reporting a problem

Please do not open a public issue.
[Report it in private](https://github.com/echevemaster/hazelrod/security/advisories/new)
with the version, the steps to reproduce it and what someone could do with it.
Remove API keys and real data first.

## Supported versions

Fixes go into the latest release only.

## What to expect from a deployment

- The API listens on localhost. Put a reverse proxy with TLS in front of it.
- `HAZELROD_API_KEY` can read, write and delete. Keep it on your server, and
  give applications that only search the key in `HAZELROD_SEARCH_KEY`.
- Manticore and the model servers have no authentication. `compose.yml` keeps
  them in a private network; `compose.dev.yml` opens them on localhost and is
  for development only.
