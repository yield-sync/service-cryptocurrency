# service-cryptocurrency

Owns the cryptocurrency tables in the shared `yield_sync_v1` database:

- `cryptocurrency`, `cryptocurrency_platform`, `query_cryptocurrency`
- the `v_asset_cryptocurrency` view
- the `create_cryptocurrency` procedure (server calls it to add a coin)

For now it only creates and migrates these. The cryptocurrency logic (CoinGecko lookups, the `/api/cryptocurrency`
routes) still lives in server and moves here later.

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
