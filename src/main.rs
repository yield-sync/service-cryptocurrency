// Tabs inside /** */ comments are the house style
#![allow(clippy::tabs_in_doc_comments)]

mod coingecko;
mod database;
mod database_schema;
mod service_asset;

use std::env;

use axum::extract::Path;
use axum::extract::Query;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::routing::get;
use axum::routing::post;
use axum::Json;
use axum::Router;
use dotenvy::dotenv;
use serde::Deserialize;
use serde::Serialize;
use sqlx::MySqlPool;
use tokio::net::TcpListener;

use crate::database::database_connection::DatabaseConnection;
use crate::coingecko::{ Coin, CoinGecko };
use crate::service_asset::{ AssetDetail, ServiceAsset };


/// Most CoinGecko ids one batch lookup takes (a portfolio holds at most 150 positions)
const MAX_BATCH_COINGECKO_IDS: usize = 500;

/// A search query is fetched from CoinGecko again at most this often
const QUERY_REFRESH_DAYS: i64 = 7;

/// query_cryptocurrency.query is VARCHAR(20)
const MAX_QUERY_LENGTH: usize = 20;

#[derive(Clone)]
struct AppState
{
	db: MySqlPool,

	/// Other services send this as `Authorization: Bearer <key>`
	service_key: String,

	service_asset: ServiceAsset,
	coingecko: CoinGecko,
}

#[derive(Deserialize)]
struct SearchQuery
{
	q: String,
	limit: Option<u32>,
}

#[derive(Deserialize)]
struct ExternalSearchRequest
{
	query: String,
}

#[derive(Deserialize)]
struct CreateRequest
{
	coingecko_id: String,
}

#[derive(sqlx::FromRow)]
struct CryptocurrencyRow
{
	asset_id: i32,
	coingecko_id: String,
	symbol: String,
}

/// What server's `/api/cryptocurrency` routes return
#[derive(Serialize)]
struct Cryptocurrency
{
	asset_id: i32,

	/// CoinGecko id
	id: String,
	symbol: String,
	name: String,
	sector: String,
	industry: String,

	/// UTC, e.g. "2026-12-20T21:04:00Z"
	updated_at: String,
}

#[derive(Serialize)]
struct ExternalSearchResponse
{
	/// Whether CoinGecko was asked this time (at most once a week per query)
	external_request_made: bool,
	cryptocurrencies: Vec<Cryptocurrency>,
}

#[derive(Deserialize)]
struct CryptocurrencyBatchRequest
{
	coingecko_ids: Vec<String>,
}

#[derive(Serialize)]
struct StoredExchangePair
{
	asset_id: i32,
	coingecko_id: String,
	coinbase_product: Option<String>,
	binance_symbol: Option<String>,
}

#[derive(Serialize, sqlx::FromRow)]
struct CryptocurrencyDetail
{
	coingecko_id: String,
	symbol: String,

	/// USD, from CoinGecko; null if it has none or can't answer
	#[sqlx(skip)]
	price: Option<f64>,
}

fn authorize(state: &AppState, headers: &HeaderMap) -> Result<(), (StatusCode, String)>
{
	let expected_authorization: String = format!("Bearer {}", state.service_key);

	let authorization: Option<&str> = headers.get("authorization").and_then(|v| v.to_str().ok());

	if authorization != Some(expected_authorization.as_str())
	{
		return Err((StatusCode::UNAUTHORIZED, "Missing or wrong service key".to_string()));
	}

	Ok(())
}

/**
* The symbol and price of every cryptocurrency in `coingecko_ids`, so service-portfolio can show a whole portfolio with one call.
* Ids this service doesn't have are left out. Duplicates come back once.
*
* @dev The requested ids are compared as utf8mb4_bin: JSON_TABLE's column takes the connection's collation, which can
* differ from the table's and make MySQL refuse to compare them.
*/
async fn get_cryptocurrency_batch(
	State(state): State<AppState>,
	headers: HeaderMap,
	Json(request): Json<CryptocurrencyBatchRequest>,
) -> Result<Json<Vec<CryptocurrencyDetail>>, (StatusCode, String)>
{
	authorize(&state, &headers)?;

	if request.coingecko_ids.len() > MAX_BATCH_COINGECKO_IDS
	{
		return Err(
			(StatusCode::BAD_REQUEST, format!("At most {} coingecko_ids per request", MAX_BATCH_COINGECKO_IDS))
		);
	}

	if request.coingecko_ids.is_empty()
	{
		return Ok(Json(Vec::new()));
	}

	let coingecko_ids: String = serde_json::to_string(&request.coingecko_ids).map_err(
		|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("Failed to encode coingecko_ids: {}", e))
	)?;

	let mut rows: Vec<CryptocurrencyDetail> = sqlx::query_as(
		r#"
			SELECT
				c.coingecko_id,
				c.symbol
			FROM cryptocurrency c
			WHERE c.coingecko_id IN (
				SELECT requested.coingecko_id COLLATE utf8mb4_bin
				FROM JSON_TABLE(?, '$[*]' COLUMNS (coingecko_id VARCHAR(255) PATH '$')) AS requested
			)
			ORDER BY c.coingecko_id
		"#
	).bind(
		coingecko_ids
	).fetch_all(
		&state.db
	).await.map_err(
		|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("Failed to read cryptocurrencies: {}", e))
	)?;

	let found: Vec<String> = rows.iter().map(|row| row.coingecko_id.clone()).collect();
	let prices = state.coingecko.usd_prices(&found).await;

	for row in &mut rows
	{
		row.price = prices.get(&row.coingecko_id).copied();
	}

	Ok(Json(rows))
}

/**
* GET /exchange-pairs: every stored cryptocurrency that trades on Coinbase or Binance.US, so service-candle knows what
* to subscribe to and which asset each market's candles belong to
*/
async fn get_exchange_pairs(
	State(state): State<AppState>,
	headers: HeaderMap,
) -> Result<Json<Vec<StoredExchangePair>>, (StatusCode, String)>
{
	authorize(&state, &headers)?;

	let rows: Vec<CryptocurrencyRow> = sqlx::query_as(
		"SELECT asset_id, coingecko_id, symbol FROM cryptocurrency ORDER BY coingecko_id"
	).fetch_all(
		&state.db
	).await.map_err(
		|e| database_error("Failed to read cryptocurrencies", e)
	)?;

	let pairs = state.coingecko.exchange_pairs().await?;

	let stored: Vec<StoredExchangePair> = rows.into_iter().filter_map(
		|row|
		{
			let pair = pairs.iter().find(|pair| pair.coingecko_id == row.coingecko_id)?;

			Some(
				StoredExchangePair
				{
					asset_id: row.asset_id,
					coinbase_product: pair.coinbase_product.clone(),
					binance_symbol: pair.binance_symbol.clone(),
					coingecko_id: row.coingecko_id,
				}
			)
		}
	).collect();

	Ok(Json(stored))
}

fn database_error(context: &str, error: sqlx::Error) -> (StatusCode, String)
{
	(StatusCode::INTERNAL_SERVER_ERROR, format!("{}: {}", context, error))
}

/**
* CoinGecko ids are lowercase letters, digits, dashes and underscores (e.g. "wrapped-bitcoin")
*/
fn parse_coingecko_id(input: &str) -> Result<String, (StatusCode, String)>
{
	let id: String = input.trim().to_lowercase();

	if id.is_empty() || id.len() > 255 || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
	{
		return Err((StatusCode::BAD_REQUEST, "Invalid cryptocurrency id".to_string()));
	}

	Ok(id)
}

fn parse_query(input: &str) -> Result<String, (StatusCode, String)>
{
	let query: String = input.trim().to_lowercase().chars().take(MAX_QUERY_LENGTH).collect::<String>().trim().to_string();

	if query.is_empty()
	{
		return Err((StatusCode::BAD_REQUEST, "A search query is required".to_string()));
	}

	Ok(query)
}

/**
* Adds each row's name, sector, industry and last change from service-asset. A row whose asset service-asset doesn't
* have is left out.
*/
async fn with_assets(
	state: &AppState,
	rows: Vec<CryptocurrencyRow>,
) -> Result<Vec<Cryptocurrency>, (StatusCode, String)>
{
	let asset_ids: Vec<i32> = rows.iter().map(|row| row.asset_id).collect();

	let assets: Vec<AssetDetail> = state.service_asset.batch(&asset_ids).await?;

	let cryptocurrencies: Vec<Cryptocurrency> = rows.into_iter().filter_map(
		|row|
		{
			let asset: &AssetDetail = assets.iter().find(|asset| asset.asset_id == row.asset_id)?;

			Some(
				Cryptocurrency
				{
					asset_id: row.asset_id,
					id: row.coingecko_id,
					symbol: row.symbol,
					name: asset.name.clone(),
					sector: asset.sector.clone(),
					industry: asset.industry.clone(),
					updated_at: asset.updated_at.clone(),
				}
			)
		}
	).collect();

	Ok(cryptocurrencies)
}

async fn select_by_id(state: &AppState, coingecko_id: &str) -> Result<Option<CryptocurrencyRow>, (StatusCode, String)>
{
	sqlx::query_as("SELECT asset_id, coingecko_id, symbol FROM cryptocurrency WHERE coingecko_id = ?").bind(
		coingecko_id
	).fetch_optional(
		&state.db
	).await.map_err(
		|e| database_error("Failed to read cryptocurrency", e)
	)
}

/**
* Symbol prefix search: an exact symbol first, then shorter symbols
*/
async fn search_by_symbol(
	state: &AppState,
	query: &str,
	limit: u32,
) -> Result<Vec<Cryptocurrency>, (StatusCode, String)>
{
	let pattern: String = format!("{}%", query.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));

	let rows: Vec<CryptocurrencyRow> = sqlx::query_as(
		r#"
			SELECT asset_id, coingecko_id, symbol
			FROM cryptocurrency
			WHERE symbol LIKE ?
			ORDER BY symbol = ? DESC, CHAR_LENGTH(symbol), symbol, coingecko_id
			LIMIT ?
		"#
	).bind(
		pattern
	).bind(
		query
	).bind(
		limit
	).fetch_all(
		&state.db
	).await.map_err(
		|e| database_error("Failed to search cryptocurrencies", e)
	)?;

	with_assets(state, rows).await
}

/**
* Asks service-asset for the coin's asset id, then stores the cryptocurrency row. If storing fails, the asset stays and
* the next try reuses it (service-asset returns the same asset for the same CoinGecko id).
*/
async fn store_coin(state: &AppState, coin: &Coin) -> Result<(), (StatusCode, String)>
{
	let asset_id: i32 = state.service_asset.put_cryptocurrency(&coin.id, &coin.name).await?;

	sqlx::query("INSERT INTO cryptocurrency (asset_id, coingecko_id, symbol) VALUES (?, ?, ?)").bind(asset_id).bind(
		&coin.id
	).bind(
		coin.symbol.chars().take(50).collect::<String>()
	).execute(
		&state.db
	).await.map_err(
		|e| match e.as_database_error().map(|db_error| db_error.is_unique_violation())
		{
			Some(true) => (StatusCode::CONFLICT, format!("Cryptocurrency {} already exists", coin.id)),
			_ => database_error("Failed to store cryptocurrency", e),
		}
	)?;

	Ok(())
}

/**
* GET /cryptocurrency/search?q=eth&limit=25 (database only)
*/
async fn get_search(
	State(state): State<AppState>,
	headers: HeaderMap,
	Query(query): Query<SearchQuery>,
) -> Result<Json<Vec<Cryptocurrency>>, (StatusCode, String)>
{
	authorize(&state, &headers)?;

	let q: String = parse_query(&query.q)?;

	Ok(Json(search_by_symbol(&state, &q, query.limit.unwrap_or(25).clamp(1, 100)).await?))
}

/**
* POST /cryptocurrency/search { "query": "eth" }: stores CoinGecko's results for the query first (at most once a week
* per query), then searches. A coin that can't be stored is skipped and logged.
*/
async fn post_search(
	State(state): State<AppState>,
	headers: HeaderMap,
	Json(request): Json<ExternalSearchRequest>,
) -> Result<Json<ExternalSearchResponse>, (StatusCode, String)>
{
	authorize(&state, &headers)?;

	let query: String = parse_query(&request.query)?;

	let (recently_fetched,): (bool,) = sqlx::query_as(
		r#"
			SELECT EXISTS (
				SELECT 1
				FROM query_cryptocurrency
				WHERE query = ? AND last_updated > UTC_TIMESTAMP() - INTERVAL ? DAY
			)
		"#
	).bind(
		&query
	).bind(
		QUERY_REFRESH_DAYS
	).fetch_one(
		&state.db
	).await.map_err(
		|e| database_error("Failed to read the query cache", e)
	)?;

	if !recently_fetched
	{
		for coin in state.coingecko.search(&query).await?
		{
			if select_by_id(&state, &coin.id).await?.is_some()
			{
				continue;
			}

			if let Err((_, error)) = store_coin(&state, &coin).await
			{
				eprintln!("Could not store cryptocurrency {}: {}", coin.id, error);
			}
		}

		sqlx::query(
			r#"
				INSERT INTO query_cryptocurrency (query, last_updated) VALUES (?, UTC_TIMESTAMP())
				ON DUPLICATE KEY UPDATE last_updated = UTC_TIMESTAMP()
			"#
		).bind(
			&query
		).execute(
			&state.db
		).await.map_err(
			|e| database_error("Failed to update the query cache", e)
		)?;
	}

	let cryptocurrencies: Vec<Cryptocurrency> = search_by_symbol(&state, &query, 25).await?;

	Ok(Json(ExternalSearchResponse { external_request_made: !recently_fetched, cryptocurrencies }))
}

/**
* GET /cryptocurrency/:coingecko_id
*/
async fn get_cryptocurrency(
	State(state): State<AppState>,
	headers: HeaderMap,
	Path(coingecko_id): Path<String>,
) -> Result<Json<Cryptocurrency>, (StatusCode, String)>
{
	authorize(&state, &headers)?;

	let not_found = || (StatusCode::NOT_FOUND, "Cryptocurrency not found".to_string());

	let row: CryptocurrencyRow = select_by_id(&state, &parse_coingecko_id(&coingecko_id)?).await?.ok_or_else(not_found)?;

	with_assets(&state, vec![row]).await?.pop().map(Json).ok_or_else(not_found)
}

/**
* POST /cryptocurrency { "coingecko_id": "ethereum" }: adds a coin CoinGecko knows. 409 if it's already here, 404 if
* CoinGecko doesn't know it.
*/
async fn post_cryptocurrency(
	State(state): State<AppState>,
	headers: HeaderMap,
	Json(request): Json<CreateRequest>,
) -> Result<(StatusCode, Json<Cryptocurrency>), (StatusCode, String)>
{
	authorize(&state, &headers)?;

	let coingecko_id: String = parse_coingecko_id(&request.coingecko_id)?;

	if select_by_id(&state, &coingecko_id).await?.is_some()
	{
		return Err((StatusCode::CONFLICT, format!("Cryptocurrency {} already exists", coingecko_id)));
	}

	let coin: Coin = state.coingecko.coin(&coingecko_id).await?;

	store_coin(&state, &coin).await?;

	let row: CryptocurrencyRow = select_by_id(&state, &coin.id).await?.ok_or_else(
		|| (StatusCode::INTERNAL_SERVER_ERROR, format!("Created cryptocurrency {} could not be read back", coin.id))
	)?;

	let created: Cryptocurrency = with_assets(&state, vec![row]).await?.pop().ok_or_else(
		|| (StatusCode::INTERNAL_SERVER_ERROR, format!("service-asset has no asset for {}", coin.id))
	)?;

	Ok((StatusCode::CREATED, Json(created)))
}

/**
* DELETE /cryptocurrency/:coingecko_id: service-asset deletes the asset, which cascades to the cryptocurrency row and
* every position holding it
*/
async fn delete_cryptocurrency(
	State(state): State<AppState>,
	headers: HeaderMap,
	Path(coingecko_id): Path<String>,
) -> Result<StatusCode, (StatusCode, String)>
{
	authorize(&state, &headers)?;

	match state.service_asset.delete_cryptocurrency(&parse_coingecko_id(&coingecko_id)?).await?
	{
		true => Ok(StatusCode::NO_CONTENT),
		false => Err((StatusCode::NOT_FOUND, "Cryptocurrency not found".to_string())),
	}
}

fn app(state: AppState) -> Router
{
	Router::new().route("/health", get(|| async { "ok" })).route("/exchange-pairs", get(get_exchange_pairs)).route(
		"/cryptocurrency",
		post(post_cryptocurrency),
	).route(
		"/cryptocurrency/batch",
		post(get_cryptocurrency_batch),
	).route(
		"/cryptocurrency/search",
		get(get_search).post(post_search),
	).route(
		"/cryptocurrency/:coingecko_id",
		get(get_cryptocurrency).delete(delete_cryptocurrency),
	).with_state(
		state
	)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>>
{
	dotenv().ok();

	let service_key: String = env::var("APP__SERVICE_KEY").map(|key| key.trim().to_string()).unwrap_or_default();

	if service_key.is_empty()
	{
		return Err("APP__SERVICE_KEY environment variable not set".into());
	}

	let required = |name: &str| -> Result<String, String>
	{
		env::var(name).map(|value| value.trim().to_string()).ok().filter(|value| !value.is_empty()).ok_or(
			format!("{} environment variable not set", name)
		)
	};

	let service_asset: ServiceAsset = ServiceAsset
	{
		client: reqwest::Client::new(),
		url: required("APP__SERVICE_ASSET__URL")?.trim_end_matches('/').to_string(),
		key: required("APP__SERVICE_ASSET__KEY")?,
	};

	let coingecko: CoinGecko = CoinGecko
	{
		client: reqwest::Client::new(),
		url: env::var("API__COINGECKO__URL").unwrap_or_else(|_| "https://api.coingecko.com".to_string()),
		key: env::var("API__COINGECKO__KEY").ok().filter(|key| !key.trim().is_empty()),
		prices: Default::default(),
		pairs: Default::default(),
	};

	let port: String = env::var("PORT").unwrap_or_else(|_| "8080".to_string());

	let db_connection: DatabaseConnection = DatabaseConnection::new().await?;

	// [::] so Railway's private network (IPv6) can reach it; 0.0.0.0 on machines without IPv6
	let listener: TcpListener = match TcpListener::bind(format!("[::]:{}", port)).await
	{
		Ok(listener) => listener,
		Err(_) => TcpListener::bind(format!("0.0.0.0:{}", port)).await?,
	};

	println!("service-cryptocurrency listening on port {}", port);

	let state: AppState = AppState { db: db_connection.pool().clone(), service_key, service_asset, coingecko };

	axum::serve(listener, app(state)).await?;

	Ok(())
}


/**
* DB tests need APP__DATABASE__URL pointing at a scratch database that service-asset has already set up. Run with:
* cargo test -- --ignored --test-threads=1
*/
#[cfg(test)]
mod tests
{
	use std::sync::atomic::{ AtomicUsize, Ordering };
	use std::sync::Arc;

	use super::*;
	use sqlx::mysql::MySqlPoolOptions;
	use axum::body::Body;
	use axum::http::Request;
	use serde_json::{ json, Value };
	use tower::ServiceExt;


	const KEY: &str = "test-key";
	const ASSET_KEY: &str = "asset-test-key";

	/// CoinGecko ids and symbols the tests create, so cleanup can find them
	const TEST_COINS: [&str; 4] = ["test-coin-a", "test-coin-b", "test-coin-c", "test-batch-coin"];

	/**
	* Stands in for service-asset on the test database, answering the calls this service makes the way service-asset
	* does, and checking the key
	*/
	async fn fake_service_asset(db: MySqlPool) -> String
	{
		let check_key = |headers: &HeaderMap| -> Result<(), StatusCode>
		{
			match headers.get("authorization").and_then(|v| v.to_str().ok()) == Some(&format!("Bearer {}", ASSET_KEY))
			{
				true => Ok(()),
				false => Err(StatusCode::UNAUTHORIZED),
			}
		};

		let put_db: MySqlPool = db.clone();
		let batch_db: MySqlPool = db.clone();
		let delete_db: MySqlPool = db.clone();

		let router: Router = Router::new().route(
			"/asset/cryptocurrency",
			post(
				move |headers: HeaderMap, Json(body): Json<Value>| async move
				{
					check_key(&headers)?;

					let result = sqlx::query(
						r#"
							INSERT INTO asset (cryptocurrency_coingecko_id, name, type, sector, industry)
							VALUES (?, ?, 'cryptocurrency', ?, ?)
							ON DUPLICATE KEY UPDATE id = LAST_INSERT_ID(id), name = VALUES(name)
						"#
					).bind(
						body["coingecko_id"].as_str()
					).bind(
						body["name"].as_str()
					).bind(
						body["sector"].as_str()
					).bind(
						body["industry"].as_str()
					).execute(
						&put_db
					).await.unwrap();

					Ok::<Json<Value>, StatusCode>(Json(json!({ "asset_id": result.last_insert_id() })))
				}
			),
		).route(
			"/asset/batch",
			post(
				move |headers: HeaderMap, Json(body): Json<Value>| async move
				{
					check_key(&headers)?;

					let mut assets: Vec<Value> = Vec::new();

					for asset_id in body["asset_ids"].as_array().unwrap()
					{
						let row: Option<(i32, String, String, String, String)> = sqlx::query_as(
							r#"
								SELECT id, name, sector, industry, DATE_FORMAT(updated_at, '%Y-%m-%dT%H:%i:%sZ')
								FROM asset
								WHERE id = ?
							"#
						).bind(
							asset_id.as_i64()
						).fetch_optional(
							&batch_db
						).await.unwrap();

						if let Some((asset_id, name, sector, industry, updated_at)) = row
						{
							assets.push(
								json!({
									"asset_id": asset_id,
									"name": name,
									"sector": sector,
									"industry": industry,
									"updated_at": updated_at,
								})
							);
						}
					}

					Ok::<Json<Value>, StatusCode>(Json(Value::Array(assets)))
				}
			),
		).route(
			"/asset/cryptocurrency/:coingecko_id",
			axum::routing::delete(
				move |headers: HeaderMap, Path(coingecko_id): Path<String>| async move
				{
					check_key(&headers)?;

					let result = sqlx::query("DELETE FROM asset WHERE cryptocurrency_coingecko_id = ?").bind(
						coingecko_id
					).execute(
						&delete_db
					).await.unwrap();

					match result.rows_affected()
					{
						0 => Err(StatusCode::NOT_FOUND),
						_ => Ok(StatusCode::NO_CONTENT),
					}
				}
			),
		);

		serve(router).await
	}

	/**
	* Stands in for CoinGecko: knows test-coin-a, test-coin-b and test-coin-c (symbols TCA, TCB, TCC), and counts the
	* search calls it gets
	*/
	async fn fake_coingecko(searches: Arc<AtomicUsize>) -> String
	{
		let coin = |id: &str| -> Option<Value>
		{
			let symbol: String = match id
			{
				"test-coin-a" => "tca".to_string(),
				"test-coin-b" => "tcb".to_string(),
				"test-coin-c" => "tcc".to_string(),
				_ => return None,
			};

			Some(json!({ "id": id, "symbol": symbol, "name": format!("Test Coin {}", &symbol[2..].to_uppercase()) }))
		};

		let router: Router = Router::new().route(
			"/api/v3/search",
			get(
				move || async move
				{
					searches.fetch_add(1, Ordering::SeqCst);

					Json(json!({ "coins": [coin("test-coin-a"), coin("test-coin-b"), { "id": "broken" }] }))
				}
			),
		).route(
			"/api/v3/coins/:id",
			get(move |Path(id): Path<String>| async move { coin(&id).map(Json).ok_or(StatusCode::NOT_FOUND) }),
		).route(
			"/api/v3/simple/price",
			get(|| async { Json(json!({ "test-coin-a": { "usd": 2.5 } })) }),
		);

		serve(router).await
	}

	async fn serve(router: Router) -> String
	{
		let listener: TcpListener = TcpListener::bind("127.0.0.1:0").await.unwrap();

		let url: String = format!("http://{}", listener.local_addr().unwrap());

		tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

		url
	}

	fn state(db: &MySqlPool, service_asset_url: &str, coingecko_url: &str) -> AppState
	{
		AppState
		{
			db: db.clone(),
			service_key: KEY.to_string(),
			service_asset: ServiceAsset
			{
				client: reqwest::Client::new(),
				url: service_asset_url.to_string(),
				key: ASSET_KEY.to_string(),
			},
			coingecko: CoinGecko
			{
				client: reqwest::Client::new(),
				url: coingecko_url.to_string(),
				key: None,
				prices: Default::default(),
				pairs: Default::default(),
			},
		}
	}

	async fn send(state: AppState, method: &str, uri: &str, key: Option<&str>, body: Option<&str>) -> (StatusCode, String)
	{
		let mut request = Request::builder().method(method).uri(uri).header("content-type", "application/json");

		if let Some(key) = key
		{
			request = request.header("authorization", format!("Bearer {}", key));
		}

		let response = app(state).oneshot(
			request.body(Body::from(body.unwrap_or_default().to_string())).unwrap()
		).await.unwrap();

		let status: StatusCode = response.status();

		let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();

		(status, String::from_utf8(bytes.to_vec()).unwrap())
	}

	fn lazy_db() -> MySqlPool
	{
		MySqlPoolOptions::new().connect_lazy("mysql://nobody@127.0.0.1:1/none").unwrap()
	}

	/// Nothing listens on port 1
	fn offline_state() -> AppState
	{
		state(&lazy_db(), "http://127.0.0.1:1", "http://127.0.0.1:1")
	}

	async fn test_db() -> MySqlPool
	{
		dotenv().ok();

		let db: MySqlPool = MySqlPool::connect(&env::var("APP__DATABASE__URL").unwrap()).await.unwrap();

		database_schema::prepare(&db).await.unwrap();

		for coingecko_id in TEST_COINS
		{
			sqlx::query("DELETE FROM asset WHERE cryptocurrency_coingecko_id = ?").bind(coingecko_id).execute(
				&db
			).await.unwrap();
		}

		sqlx::query("DELETE FROM query_cryptocurrency WHERE query = 'tc'").execute(&db).await.unwrap();

		db
	}

	#[tokio::test]
	async fn every_route_but_health_needs_the_service_key()
	{
		let routes: [(&str, &str, Option<&str>); 7] = [
			("GET", "/exchange-pairs", None),
			("POST", "/cryptocurrency/batch", Some(r#"{"coingecko_ids":["bitcoin"]}"#)),
			("GET", "/cryptocurrency/search?q=btc", None),
			("POST", "/cryptocurrency/search", Some(r#"{"query":"btc"}"#)),
			("GET", "/cryptocurrency/bitcoin", None),
			("POST", "/cryptocurrency", Some(r#"{"coingecko_id":"bitcoin"}"#)),
			("DELETE", "/cryptocurrency/bitcoin", None),
		];

		for (method, uri, body) in routes
		{
			assert_eq!(send(offline_state(), method, uri, None, body).await.0, StatusCode::UNAUTHORIZED, "{}", uri);
			assert_eq!(
				send(offline_state(), method, uri, Some("wrong"), body).await.0,
				StatusCode::UNAUTHORIZED,
				"{}",
				uri,
			);
		}

		assert_eq!(send(offline_state(), "GET", "/health", None, None).await.0, StatusCode::OK);
	}

	#[tokio::test]
	async fn rejects_bad_ids_and_empty_queries_before_touching_anything()
	{
		assert_eq!(send(offline_state(), "GET", "/cryptocurrency/bad!id", Some(KEY), None).await.0, StatusCode::BAD_REQUEST);
		assert_eq!(
			send(offline_state(), "POST", "/cryptocurrency", Some(KEY), Some(r#"{"coingecko_id":"  "}"#)).await.0,
			StatusCode::BAD_REQUEST,
		);
		assert_eq!(
			send(offline_state(), "GET", "/cryptocurrency/search?q=%20", Some(KEY), None).await.0,
			StatusCode::BAD_REQUEST,
		);
		assert_eq!(
			send(offline_state(), "POST", "/cryptocurrency/search", Some(KEY), Some(r#"{"query":""}"#)).await.0,
			StatusCode::BAD_REQUEST,
		);
	}

	#[tokio::test]
	async fn answers_503_when_service_asset_is_down()
	{
		let (status, body) = send(offline_state(), "DELETE", "/cryptocurrency/bitcoin", Some(KEY), None).await;

		assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{}", body);
	}

	#[tokio::test]
	async fn batch_rejects_too_many_ids_and_answers_empty_without_the_database()
	{
		let too_many: String = format!(
			"{{\"coingecko_ids\":{}}}",
			serde_json::to_string(&(1..=501).map(|i| format!("coin-{}", i)).collect::<Vec<String>>()).unwrap(),
		);

		let (status, _) = send(offline_state(), "POST", "/cryptocurrency/batch", Some(KEY), Some(&too_many)).await;

		assert_eq!(status, StatusCode::BAD_REQUEST);

		let (status, body) = send(
			offline_state(),
			"POST",
			"/cryptocurrency/batch",
			Some(KEY),
			Some(r#"{"coingecko_ids":[]}"#),
		).await;

		assert_eq!(status, StatusCode::OK);
		assert_eq!(body, "[]");
	}

	/**
	* service-asset owns `asset`, so this service's own SQL (tests aside) must only touch its own tables
	*/
	#[test]
	fn sql_only_touches_this_services_tables()
	{
		let own_tables: [&str; 4] = [
			"cryptocurrency",
			"cryptocurrency_platform",
			"query_cryptocurrency",
			"service_cryptocurrency_schema_migration",
		];

		let mut directories: Vec<std::path::PathBuf> = vec![
			std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/src")),
		];
		let mut source: String = String::new();

		while let Some(directory) = directories.pop()
		{
			for entry in std::fs::read_dir(&directory).unwrap()
			{
				let path: std::path::PathBuf = entry.unwrap().path();

				if path.is_dir()
				{
					directories.push(path);
				}
				else if path.extension().is_some_and(|extension| extension == "rs")
				{
					let file: String = std::fs::read_to_string(&path).unwrap();

					source.push_str(file.split("#[cfg(test)]").next().unwrap());
				}
			}
		}

		let words: Vec<&str> = source.split_whitespace().collect();

		// "ON DUPLICATE KEY UPDATE column" and "ON UPDATE CURRENT_TIMESTAMP" don't name a table
		for triple in words.windows(3)
		{
			if ["FROM", "JOIN", "INTO", "UPDATE"].contains(&triple[1]) && triple[0] != "KEY" && triple[0] != "ON"
			{
				let table: String = triple[2].trim_start_matches('`').chars().take_while(
					|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '.'
				).collect();

				// A subquery or JSON_TABLE(...), not a table
				if table.is_empty() || table == "JSON_TABLE"
				{
					continue;
				}

				assert!(
					table.starts_with("information_schema.") || own_tables.contains(&table.as_str()),
					"this service's SQL touches `{}`, which it doesn't own",
					table,
				);
			}
		}
	}

	#[tokio::test]
	#[ignore]
	async fn create_stores_the_coin_through_service_asset()
	{
		let db: MySqlPool = test_db().await;
		let state: AppState = state(&db, &fake_service_asset(db.clone()).await, &fake_coingecko(Arc::default()).await);

		let (status, body) = send(
			state.clone(),
			"POST",
			"/cryptocurrency",
			Some(KEY),
			Some(r#"{"coingecko_id":"Test-Coin-A"}"#),
		).await;

		assert_eq!(status, StatusCode::CREATED, "{}", body);

		let created: Value = serde_json::from_str(&body).unwrap();

		assert_eq!(created["id"], "test-coin-a");
		assert_eq!(created["symbol"], "tca");
		assert_eq!(created["name"], "Test Coin A", "the name comes from service-asset");
		assert_eq!(created["sector"], "DeFi");
		assert_eq!(created["industry"], "Decentralized Protocol");
		assert!(created["updated_at"].as_str().unwrap().ends_with('Z'));

		let (status, body) = send(state.clone(), "GET", "/cryptocurrency/test-coin-a", Some(KEY), None).await;

		assert_eq!(status, StatusCode::OK, "{}", body);
		assert_eq!(serde_json::from_str::<Value>(&body).unwrap(), created);

		let (status, _) = send(
			state.clone(),
			"POST",
			"/cryptocurrency",
			Some(KEY),
			Some(r#"{"coingecko_id":"test-coin-a"}"#),
		).await;

		assert_eq!(status, StatusCode::CONFLICT, "adding it again is a 409");

		let (status, _) = send(state, "POST", "/cryptocurrency", Some(KEY), Some(r#"{"coingecko_id":"no-such-coin"}"#)).await;

		assert_eq!(status, StatusCode::NOT_FOUND, "a coin CoinGecko doesn't know is a 404");
	}

	#[tokio::test]
	#[ignore]
	async fn external_search_stores_new_coins_and_asks_coingecko_once_a_week()
	{
		let db: MySqlPool = test_db().await;
		let searches: Arc<AtomicUsize> = Arc::default();
		let state: AppState = state(&db, &fake_service_asset(db.clone()).await, &fake_coingecko(searches.clone()).await);

		let (status, body) = send(
			state.clone(),
			"POST",
			"/cryptocurrency/search",
			Some(KEY),
			Some(r#"{"query":"TC"}"#),
		).await;

		assert_eq!(status, StatusCode::OK, "{}", body);

		let first: Value = serde_json::from_str(&body).unwrap();

		assert_eq!(first["external_request_made"], true);
		assert_eq!(
			first["cryptocurrencies"].as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap()).collect::<Vec<&str>>(),
			["test-coin-a", "test-coin-b"],
			"both coins CoinGecko found are stored; the broken one is skipped",
		);

		let (_, body) = send(state.clone(), "POST", "/cryptocurrency/search", Some(KEY), Some(r#"{"query":"tc"}"#)).await;

		assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["external_request_made"], false);
		assert_eq!(searches.load(Ordering::SeqCst), 1, "the same query within a week doesn't ask CoinGecko again");

		let (status, body) = send(state, "GET", "/cryptocurrency/search?q=tcb", Some(KEY), None).await;

		assert_eq!(status, StatusCode::OK, "{}", body);
		assert_eq!(serde_json::from_str::<Value>(&body).unwrap()[0]["name"], "Test Coin B");
	}

	#[tokio::test]
	#[ignore]
	async fn delete_goes_through_service_asset()
	{
		let db: MySqlPool = test_db().await;
		let state: AppState = state(&db, &fake_service_asset(db.clone()).await, &fake_coingecko(Arc::default()).await);

		send(state.clone(), "POST", "/cryptocurrency", Some(KEY), Some(r#"{"coingecko_id":"test-coin-c"}"#)).await;

		assert_eq!(
			send(state.clone(), "DELETE", "/cryptocurrency/test-coin-c", Some(KEY), None).await.0,
			StatusCode::NO_CONTENT,
		);
		assert_eq!(
			send(state.clone(), "GET", "/cryptocurrency/test-coin-c", Some(KEY), None).await.0,
			StatusCode::NOT_FOUND,
			"the cryptocurrency row went with its asset",
		);
		assert_eq!(send(state, "DELETE", "/cryptocurrency/test-coin-c", Some(KEY), None).await.0, StatusCode::NOT_FOUND);
	}

	#[tokio::test]
	#[ignore]
	async fn batch_returns_symbols_for_known_ids_only()
	{
		let db: MySqlPool = test_db().await;
		let state: AppState = state(&db, &fake_service_asset(db.clone()).await, &fake_coingecko(Arc::default()).await);

		send(state.clone(), "POST", "/cryptocurrency", Some(KEY), Some(r#"{"coingecko_id":"test-coin-b"}"#)).await;
		send(state.clone(), "POST", "/cryptocurrency", Some(KEY), Some(r#"{"coingecko_id":"test-coin-a"}"#)).await;

		let (status, body) = send(
			state,
			"POST",
			"/cryptocurrency/batch",
			Some(KEY),
			Some(r#"{"coingecko_ids":["test-coin-b", "test-coin-a", "test-coin-a", "no-such-coin"]}"#),
		).await;

		assert_eq!(status, StatusCode::OK, "{}", body);
		assert_eq!(
			serde_json::from_str::<Value>(&body).unwrap(),
			json!([
				{ "coingecko_id": "test-coin-a", "symbol": "tca", "price": 2.5 },
				{ "coingecko_id": "test-coin-b", "symbol": "tcb", "price": null },
			]),
			"a duplicate id comes back once and an unknown id is left out",
		);
	}
}
