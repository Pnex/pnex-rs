# API load tests

[k6](https://grafana.com/docs/k6/) scripts that only read. They answer two questions: which call is
slow on its own, and what happens when clients read a lot at once.

| Script | Load | Reads |
|---|---|---|
| `endpoints.js` | one user, one call at a time | every list of the contract (`docs/contracts/openapi.json`), slowest first |
| `catalog.js` | `CLIENTS` clients, `PARALLEL` pages at once each | every object of a type, every POI, a few objects with their graph, then the change feed |

## Run

1. In Access, create a service account with the Viewer role, then an access key. The key fixes the org.
2. Run:

```bash
export PNEX_URL=http://localhost:5150 PNEX_KEY=pnex_sk_...
task k6:endpoints
TYPE=organization LINK=employs:out CLIENTS=5 task k6:catalog
```

| Variable | Default | |
|---|---|---|
| `PNEX_URL` | `http://localhost:5150` | server |
| `PNEX_KEY` | required | access key, never committed |
| `PNEX_ORG` | unset | org id, only when `PNEX_KEY` is the access token of a person |
| `ROUNDS` | `5` | `endpoints.js`: calls per operation |
| `TYPE` | required | `catalog.js`: object type to read |
| `LINK` | unset | `catalog.js`: also read what this link reaches from `TYPE`, `<link type>:<in\|out>` |
| `CLIENTS` | `1` | `catalog.js`: clients that start together |
| `PARALLEL` | `8` | `catalog.js`: pages one client asks at once |
| `OPEN` | `10` | `catalog.js`: objects opened one by one |
| `FEED_PAGES` | `10` | `catalog.js`: pages of the change feed, 1,000 changes each |

## Read the result

- `meta_version` is the network and the server alone. `iam_me_permissions` adds authentication and
  permissions. The rest of a call's time is its own work.
- `catalog.js`: `group_duration` is how long a client waits for a step.
- Median flat from 1 to 5 clients: the server keeps up. Median growing with `CLIENTS`: calls queue.
  A `503 server-busy` means that the database pool (`DB_MAX_CONNECTIONS`) is full.
- Compare a debug build only with a debug build.

`catalog.js` loads the server for real: agree on a time before you aim it at an instance people use.
