# What this service owns

service-cryptocurrency owns the `cryptocurrency`, `cryptocurrency_platform` and `query_cryptocurrency` tables in the
shared yield_sync_v1 database, plus the `v_asset_cryptocurrency` view and the `create_cryptocurrency` procedure. No
other service creates or alters them.

- Change these tables only by adding a new numbered migration in `src/schema.rs`; never edit one that has been
  deployed. Migrations are recorded in `service_cryptocurrency_schema_migration`.
- Views and procedures (`RECREATED` in `src/schema.rs`) are dropped and created again on every start; edit them in
  place.
- The `asset` table belongs to service-asset. This service never changes its shape.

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
