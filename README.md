# service-cryptocurrency

Owns the cryptocurrency tables in the shared `yield_sync_v1` database:

- `cryptocurrency`, `cryptocurrency_platform`, `query_cryptocurrency`
- the `v_asset_cryptocurrency` view
- the `create_cryptocurrency` procedure (server calls it to add a coin)

For now it only creates and migrates these. The cryptocurrency logic (CoinGecko lookups, the `/api/cryptocurrency`
routes) still lives in server and moves here later.

## Who owns which tables

Every Yield Sync service shares one MySQL 8 database (`yield_sync_v1`). Each service creates and changes only its own
tables, listed here. It can read the others, but never changes them.

| Service | Owns |
|---|---|
| server | `user`, `user_recovery`, `user_verification` |
| service-asset | `asset`, `sector`, `industry` |
| service-security | `security`, `security_profile`, `security_exchange_ticker`, `security_estimated_earnings_and_revenue`, `filing`, the `filing_*` tables, `sec_filing_info`, `sec_submission_file_hash`, and the `v_asset_security`, `v_security_*` and `v_stock` views |
| service-cryptocurrency | `cryptocurrency`, `cryptocurrency_platform`, `query_cryptocurrency`, the `v_asset_cryptocurrency` view and the `create_cryptocurrency` procedure |
| service-portfolio | `portfolio`, `portfolio_allocation_sector`, `position`, its triggers and the `v_position_detail` view |
| service-candle | `asset_candle` and the `v_candle_*` views |

The code that actually creates each service's tables is its migrations file.

## What it does on start

1. Checks that service-asset has already run (`asset.cryptocurrency_coingecko_id` exists). If not, it exits with an
   error; start service-asset first.
2. Runs its migrations (`src/schema.rs`) that haven't run yet, recorded in `service_cryptocurrency_schema_migration`.
   Every statement in `0001_initial_tables` is `IF NOT EXISTS`, so on a database that already has these tables it
   changes nothing.
3. Drops and recreates its view and procedure.

`create_cryptocurrency` also sets `asset.cryptocurrency_coingecko_id`, so coins added through server stay linked for
service-asset.

## API

### `GET /health`

Returns `ok`.

## Configuration

See `.env.example`.

| Variable | Required | |
|---|---|---|
| `APP__DATABASE__URL` | yes | e.g. `mysql://user:password@host:3306/yield_sync_v1` |
| `PORT` | no | Defaults to `8080` |

## Tests

The database tests are ignored by default. Point `APP__DATABASE__URL` at a scratch database that service-asset has
already set up, then run:

```sh
cargo test -- --include-ignored --test-threads=1
```
