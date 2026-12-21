# What this service owns

service-cryptocurrency owns the `cryptocurrency`, `cryptocurrency_platform` and `query_cryptocurrency` tables in the
shared yield_sync_v1 database. No other service creates or alters them. It holds all the cryptocurrency logic (search,
CoinGecko, add, delete); server's `/api/cryptocurrency` calls it.

- Change these tables only by adding a new numbered migration in `src/database_schema/migration.rs`; never edit one
  that has been deployed. Migrations are recorded in `service_cryptocurrency_schema_migration`.
- Views and procedures (`RECREATED` in `src/database_schema/view.rs`) are dropped and created again on every start;
  edit them in place. There are none now: it only drops the retired `v_asset_cryptocurrency` view and
  `create_cryptocurrency` procedure.
- The `asset` table belongs to service-asset. This service never reads or writes it: it calls service-asset instead,
  and a test (`sql_only_touches_this_services_tables`) fails if its SQL touches any table but its own.

# Yield Sync services

All services share one MySQL 8 database (`yield_sync_v1`) on Railway. Each service creates and migrates only its own
tables. It may read another service's tables, but never changes them: it asks the owning service over HTTP instead.

| Service | Owns |
|---|---|
| server | `user`, `user_recovery`, `user_verification` |
| service-asset | `asset`, `sector`, `industry` |
| service-security | `security`, `security_profile`, `security_exchange_ticker`, `security_estimated_earnings_and_revenue`, `filing`, the `filing_*` tables, `sec_filing_info`, `sec_submission_file_hash` |
| service-cryptocurrency | `cryptocurrency`, `cryptocurrency_platform`, `query_cryptocurrency` |
| service-portfolio | `portfolio`, `portfolio_allocation_sector`, `position`, its triggers |
| service-candle | `asset_candle` |

## How the services talk

- service-security → service-asset `POST /asset/security` (CIK, name, sector, industry) to create or update a
  security's asset and get its `asset_id`. The same CIK always gets the same asset.
- service-candle → service-asset `GET /asset/security` once per ticker-map reload, for every CIK's asset id.
- `asset` holds the CIK (`security_cik`) and CoinGecko id (`cryptocurrency_coingecko_id`), so other services identify
  an asset by those, not by storing `asset_id` themselves.
- Calls to service-asset send `Authorization: Bearer <key>`, matching service-asset's `APP__SERVICE_KEY`.
- service-portfolio → service-asset `POST /asset/batch`, then service-security `POST /security/batch` (CIKs) and
  service-cryptocurrency `POST /cryptocurrency/batch` (CoinGecko ids) at the same time, to show a portfolio. One call
  each, never one per position. It never reads the `asset`, `security` or `cryptocurrency` tables.
- Calls to service-security and service-cryptocurrency send `Authorization: Bearer <key>`, matching that service's
  `APP__SERVICE_KEY`.
- server → service-cryptocurrency for every `/api/cryptocurrency` route, service-security (`GET /security/{cik}`,
  `/security/ticker/{ticker}`, `/security/search`) for `/api/stock`, and service-asset `GET /sector` for `/api/sector`.
  server checks the user's login and the input, then calls them. It reads no table but its own.
- service-cryptocurrency → service-asset `POST /asset/cryptocurrency` to create a coin's asset, `POST /asset/batch` for
  names, sectors and industries, and `DELETE /asset/cryptocurrency/{coingecko_id}` to remove a coin (it cascades to the
  `cryptocurrency` row and positions). CoinGecko lookups live in service-cryptocurrency.
- service-security → service-asset `POST /asset/batch` for a stock's name, sector and industry.

## Tables and migrations

- On start each service checks that the tables it depends on exist (and exits with an error naming them if not), runs
  its numbered migrations that haven't run yet (recorded in `service_<name>_schema_migration`), then recreates its
  views.
- To change a table, add a new migration. Never edit one that has been deployed, and never drop data that can't be
  pulled again.
- Write the `position` table as `` `position` `` (backticks): `POSITION` is also a SQL function.
- Test database changes against MySQL 8 (what production runs), not only MariaDB.

## Deploy order

server → service-asset → service-security → service-cryptocurrency → service-candle → service-portfolio

Each service creates its own tables on start, then checks only for tables from services earlier in this order, never
later ones. server checks for nothing: it only uses its own tables. So on an empty database, starting them in this
order just works. Keep it that way: a service that needs a later service's table would make the two wait on each
other.

# Code style

There is no auto-formatter in this repo. Do not add `rustfmt.toml`, do not run `cargo fmt`, and do not reformat code
you aren't otherwise changing. Every Rust file you touch must follow these rules by hand.

## Basics

- Indent with tabs, never spaces.
- Lines are at most 120 characters.
- LF line endings, UTF-8, and a newline at the end of every file. No trailing whitespace.
- Prefer easy-to-read code over compact or clever code. Write SQL as full, readable query strings, not built up from
  fragments.

## Braces

Opening braces go on their own line for functions, impls, structs, enums, traits, `match`, `if`, `for`, `while` and
closures with block bodies:

```rust
pub async fn select_tickers(db: &MySqlPool, cik: &str) -> Result<Vec<Ticker>, sqlx::Error>
{
	let row: StockRow = match row
	{
		Some(row) => row,
		None => return Ok(None),
	};
}
```

## Blank lines

- Two blank lines between the imports and the first item.
- One blank line between items (functions, structs, impls) after that.
- A blank line before any `if`/`for`/`while`/`match`/`loop` that isn't the first statement in its block.
- A blank line after an indented block ends, before the next statement.
- A blank line before `return` or the final expression, unless the function body is a single line.
- A blank line between consecutive multi-line statements.
- Keep runs of related single-line statements (imports, constants, similar calls) together with no blank lines.

## Long lines

Never move the value of an assignment onto its own line after `=`. Keep `let x = ` on the same line as the start of the
value and break inside the call or chain instead.

Wrong:

```rust
let database_url =
	std::env::var("APP__DATABASE__URL").map_err(|_| "APP__DATABASE__URL environment variable not set")?;
```

Right:

```rust
let database_url = std::env::var("APP__DATABASE__URL").map_err(
	|_| "APP__DATABASE__URL environment variable not set"
)?;
```

## Method chains

Fill the first line up to the 120-character limit. Then break each remaining call so its arguments sit on their own
lines, with the closing `)` and the next call joined as `).next(`:

```rust
sqlx::query_as::<_, Ticker>(
	"SELECT ticker, exchange FROM security_exchange_ticker WHERE security_cik = ? ORDER BY ticker, exchange"
).bind(
	cik
).fetch_all(
	db
).await
```

```rust
let token: &str = parts.headers.get("authorization").and_then(|v| v.to_str().ok()).and_then(
	|v| v.strip_prefix("Bearer ")
).map(
	str::trim
).ok_or_else(
	...
)?;
```

When a call needs more than one argument on separate lines, put one argument per line with a trailing comma:

```rust
let claim: IdClaim = decode::<IdClaim>(
	token,
	&DecodingKey::from_secret(state.config.secret_key.as_bytes()),
	&Validation::default(),
).map_err(
	...
)?;
```

## Comments

Use `/** ... */` with `*` on each line for doc comments on items, and `///` for short field comments.

# Git

Never push to `main`. Work on a branch and open a pull request; only the repo owner merges.
