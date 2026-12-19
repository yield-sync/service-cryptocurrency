# service-cryptocurrency

Owns the cryptocurrency tables in the shared `yield_sync_v1` database:

- `cryptocurrency`, `cryptocurrency_platform`, `query_cryptocurrency`
- the `create_cryptocurrency` procedure (server calls it to add a coin)

It also answers other services' lookups (`POST /cryptocurrency/batch`). The rest of the cryptocurrency logic
(CoinGecko lookups, the `/api/cryptocurrency` routes) still lives in server and moves here later.

## Who owns which tables

Every Yield Sync service shares one MySQL 8 database (`yield_sync_v1`). Each service creates and changes only its own
tables, listed here. It can read the others, but never changes them.

| Service | Owns |
|---|---|
| server | `user`, `user_recovery`, `user_verification` |
| service-asset | `asset`, `sector`, `industry` |
| service-security | `security`, `security_profile`, `security_exchange_ticker`, `security_estimated_earnings_and_revenue`, `filing`, the `filing_*` tables, `sec_filing_info`, `sec_submission_file_hash` |
| service-cryptocurrency | `cryptocurrency`, `cryptocurrency_platform`, `query_cryptocurrency` and the `create_cryptocurrency` procedure |
| service-portfolio | `portfolio`, `portfolio_allocation_sector`, `position` and its triggers |
| service-candle | `asset_candle` |

The code that actually creates each service's tables is its migrations file.

## What it does on start

1. Checks that service-asset has already run (`asset.cryptocurrency_coingecko_id` exists). If not, it exits with an
   error; start service-asset first.
2. Runs its migrations (`src/database_schema/migration.rs`) that haven't run yet, recorded in `service_cryptocurrency_schema_migration`.
   Every statement in `0001_initial_tables` is `IF NOT EXISTS`, so on a database that already has these tables it
   changes nothing.
3. Drops and recreates the `create_cryptocurrency` procedure, and drops the retired `v_asset_cryptocurrency` view
   (`src/database_schema/view.rs`).

`create_cryptocurrency` also sets `asset.cryptocurrency_coingecko_id`, so coins added through server stay linked for
service-asset.

## API

### `GET /health`

Returns `ok`. Needs no key.

### `POST /cryptocurrency/batch`

Looks up many cryptocurrencies at once (service-portfolio uses it to show a portfolio). Needs
`Authorization: Bearer <APP__SERVICE_KEY>` (wrong or missing: 401).

Body: `{ "coingecko_ids": ["bitcoin", "ethereum"] }`, at most 500. Response, one entry per cryptocurrency found
(unknown ids are left out, duplicates come back once):

```json
[
	{ "coingecko_id": "bitcoin", "symbol": "btc" },
	{ "coingecko_id": "ethereum", "symbol": "eth" }
]
```

400 if there are more than 500 ids.

## Configuration

See `.env.example`.

| Variable | Required | |
|---|---|---|
| `APP__DATABASE__URL` | yes | e.g. `mysql://user:password@host:3306/yield_sync_v1` |
| `APP__SERVICE_KEY` | yes | Shared secret other services send as a Bearer token. service-portfolio's `APP__SERVICE_CRYPTOCURRENCY__KEY` must be the same value |
| `PORT` | no | Defaults to `8080` |

On start it creates the database in the URL (e.g. `yield_sync_v1`) if it doesn't exist yet, so the MySQL user needs
`CREATE` permission on it.

## Tests

```sh
cargo test
```

runs the service key and input checks, which need no database. The database tests are ignored by default. Point `APP__DATABASE__URL` at a scratch database that service-asset has
already set up, then run:

```sh
cargo test -- --include-ignored --test-threads=1
```
