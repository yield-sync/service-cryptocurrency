# service-cryptocurrency

Owns the cryptocurrency tables in the shared `yield_sync_v1` database:

- `cryptocurrency`, `cryptocurrency_platform`, `query_cryptocurrency`

It holds all the cryptocurrency logic: searching, adding coins from CoinGecko, reading and deleting them. server's
`/api/cryptocurrency` routes check the user's login and then call this service. It also answers service-portfolio's
lookups (`POST /cryptocurrency/batch`).

It never writes to `asset`: when it adds a coin, it asks service-asset to create the coin's asset row
(`POST /asset/cryptocurrency`) and gets the name, sector and industry back from it (`POST /asset/batch`). Deleting a coin
asks service-asset to delete the asset (`DELETE /asset/cryptocurrency/{coingecko_id}`), which cascades to the
`cryptocurrency` row and every position holding it.

## Who owns which tables

Every Yield Sync service shares one MySQL 8 database (`yield_sync_v1`). Each service creates and changes only its own
tables, listed here. It can read the others, but never changes them.

| Service | Owns |
|---|---|
| server | `user`, `user_recovery`, `user_verification` |
| service-asset | `asset`, `sector`, `industry` |
| service-security | `security`, `security_profile`, `security_exchange_ticker`, `security_estimated_earnings_and_revenue`, `filing`, the `filing_*` tables, `sec_filing_info`, `sec_submission_file_hash` |
| service-cryptocurrency | `cryptocurrency`, `cryptocurrency_platform`, `query_cryptocurrency` |
| service-portfolio | `portfolio`, `portfolio_allocation_sector`, `position` and its triggers |
| service-candle | `asset_candle` |

The code that actually creates each service's tables is its migrations file.

## What it does on start

1. Checks that service-asset has already run (`asset.cryptocurrency_coingecko_id` exists). If not, it exits with an
   error; start service-asset first.
2. Runs its migrations (`src/database_schema/migration.rs`) that haven't run yet, recorded in `service_cryptocurrency_schema_migration`.
   Every statement in `0001_initial_tables` is `IF NOT EXISTS`, so on a database that already has these tables it
   changes nothing.
3. Drops the retired `v_asset_cryptocurrency` view and `create_cryptocurrency` procedure
   (`src/database_schema/view.rs`). The procedure wrote to `asset`, which belongs to service-asset.

## API

### `GET /health`

Returns `ok`. Needs no key.

Every route below needs `Authorization: Bearer <APP__SERVICE_KEY>` (wrong or missing: 401). A cryptocurrency comes
back as:

```json
{
	"asset_id": 7,
	"id": "ethereum",
	"symbol": "eth",
	"name": "Ethereum",
	"sector": "DeFi",
	"industry": "Decentralized Protocol",
	"updated_at": "2026-12-20T21:04:00Z"
}
```

`id` is the CoinGecko id. `name`, `sector`, `industry` and `updated_at` come from service-asset. If service-asset is down,
routes that need it answer 503.

### `GET /exchange-pairs`

Every stored cryptocurrency that trades on Coinbase or Binance.US, for service-candle. Listings come from CoinGecko's
exchange tickers (matched on the CoinGecko id, not the symbol) and are reused for a day.

```json
[{ "asset_id": 7, "coingecko_id": "bitcoin", "coinbase_product": "BTC-USD", "binance_symbol": "BTCUSDT" }]
```

### `GET /cryptocurrency/search?q=eth&limit=25`

Searches the database by symbol prefix: an exact symbol first, then shorter symbols. `limit` defaults to 25, at most
100. 400 if `q` is empty.

### `POST /cryptocurrency/search`

Body: `{ "query": "eth" }`. Asks CoinGecko for the query first, stores any coins this service doesn't have yet, then
searches like the `GET` route (25 results). CoinGecko is asked at most once a week per query (`query_cryptocurrency`).
A coin that can't be stored is skipped and logged. Response:
`{ "external_request_made": true, "cryptocurrencies": [...] }`.

### `GET /cryptocurrency/{coingecko_id}`

One cryptocurrency, or 404.

### `POST /cryptocurrency`

Body: `{ "coingecko_id": "ethereum" }`. Adds a coin CoinGecko knows, with sector "DeFi" and industry "Decentralized
Protocol". 201 with the cryptocurrency, 409 if it's already here, 404 if CoinGecko doesn't know it, 502 if CoinGecko
fails.

### `DELETE /cryptocurrency/{coingecko_id}`

Deletes the coin through service-asset (see above). 204, or 404.

### `POST /cryptocurrency/batch`

Looks up many cryptocurrencies at once (service-portfolio uses it to show a portfolio).

Body: `{ "coingecko_ids": ["bitcoin", "ethereum"] }`, at most 500. Response, one entry per cryptocurrency found
(unknown ids are left out, duplicates come back once):

```json
[
	{ "coingecko_id": "bitcoin", "symbol": "btc", "price": 98000.5 },
	{ "coingecko_id": "ethereum", "symbol": "eth", "price": 3500.25 }
]
```

`price` is in USD from CoinGecko, reused for 5 minutes, and null if CoinGecko has none or can't answer.

400 if there are more than 500 ids.

## Configuration

See `.env.example`.

| Variable | Required | |
|---|---|---|
| `APP__DATABASE__URL` | yes | e.g. `mysql://user:password@host:3306/yield_sync_v1` |
| `APP__SERVICE_KEY` | yes | Shared secret other services send as a Bearer token. service-portfolio's and server's `APP__SERVICE_CRYPTOCURRENCY__KEY` must be the same value |
| `APP__SERVICE_ASSET__URL` | yes | service-asset, e.g. `http://localhost:8081` |
| `APP__SERVICE_ASSET__KEY` | yes | Must match service-asset's `APP__SERVICE_KEY` |
| `API__COINGECKO__URL` | no | Defaults to `https://api.coingecko.com` |
| `API__COINGECKO__KEY` | no | CoinGecko demo API key; works without one at a lower rate limit |
| `PORT` | no | Defaults to `8080` |

On start it creates the database in the URL (e.g. `yield_sync_v1`) if it doesn't exist yet, so the MySQL user needs
`CREATE` permission on it.

## Tests

```sh
cargo test
```

runs the service key and input checks, which need no database, and checks that this service's SQL only touches its own
tables. The database tests are ignored by default. Point `APP__DATABASE__URL` at a scratch database that service-asset
has already set up, then run:

```sh
cargo test -- --include-ignored --test-threads=1
```

They stand in for service-asset and CoinGecko with small fake servers, so they need neither running.
