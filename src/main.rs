mod schema;

use std::env;
use std::time::Duration;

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
use sqlx::mysql::MySqlPoolOptions;
use sqlx::MySqlPool;
use tokio::net::TcpListener;


/// Most CoinGecko ids one batch lookup takes (a portfolio holds at most 150 positions)
const MAX_BATCH_COINGECKO_IDS: usize = 500;

#[derive(Clone)]
struct AppState
{
	db: MySqlPool,

	/// Other services send this as `Authorization: Bearer <key>`
	service_key: String,
}

#[derive(Deserialize)]
struct CryptocurrencyBatchRequest
{
	coingecko_ids: Vec<String>,
}

#[derive(Serialize, sqlx::FromRow)]
struct CryptocurrencyDetail
{
	coingecko_id: String,
	symbol: String,
}

/**
* Creates this service's tables (migrations run once each), then recreates its views and procedures.
*
* @dev Needs service-asset to have run first: cryptocurrency points at asset, and create_cryptocurrency writes
* asset.cryptocurrency_coingecko_id.
*/
async fn prepare_database(db: &MySqlPool) -> Result<(), Box<dyn std::error::Error>>
{
	let (asset_ready,): (i64,) = sqlx::query_as(
		r#"
			SELECT COUNT(*)
			FROM information_schema.columns
			WHERE table_schema = DATABASE() AND table_name = 'asset' AND column_name = 'cryptocurrency_coingecko_id'
		"#
	).fetch_one(
		db
	).await?;

	if asset_ready == 0
	{
		return Err("asset.cryptocurrency_coingecko_id doesn't exist yet. Start service-asset first.".into());
	}

	sqlx::query(
		r#"
			CREATE TABLE IF NOT EXISTS service_cryptocurrency_schema_migration (
				name VARCHAR(255) NOT NULL PRIMARY KEY,
				applied_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
			)
		"#
	).execute(
		db
	).await?;

	let applied: Vec<(String,)> = sqlx::query_as("SELECT name FROM service_cryptocurrency_schema_migration").fetch_all(
		db
	).await?;

	for (name, statements) in schema::MIGRATIONS
	{
		if applied.iter().any(|(applied_name,)| applied_name == name)
		{
			continue;
		}

		println!("Applying migration {}..", name);

		for statement in statements.iter()
		{
			sqlx::query(statement).execute(db).await.map_err(|e| format!("Migration {} failed: {}", name, e))?;
		}

		sqlx::query("INSERT INTO service_cryptocurrency_schema_migration (name) VALUES (?)").bind(name).execute(
			db
		).await?;
	}

	// raw_sql: MySQL can't run CREATE PROCEDURE as a prepared statement
	for statement in schema::RECREATED
	{
		sqlx::raw_sql(statement).execute(db).await?;
	}

	Ok(())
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
* The symbol of every cryptocurrency in `coingecko_ids`, so service-portfolio can show a whole portfolio with one call.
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

	let rows: Vec<CryptocurrencyDetail> = sqlx::query_as(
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

	Ok(Json(rows))
}

fn app(state: AppState) -> Router
{
	Router::new().route("/health", get(|| async { "ok" })).route(
		"/cryptocurrency/batch",
		post(get_cryptocurrency_batch),
	).with_state(
		state
	)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>>
{
	dotenv().ok();

	let database_url: String = env::var("APP__DATABASE__URL").map_err(
		|_| "APP__DATABASE__URL environment variable not set"
	)?;

	let service_key: String = env::var("APP__SERVICE_KEY").map(|key| key.trim().to_string()).unwrap_or_default();

	if service_key.is_empty()
	{
		return Err("APP__SERVICE_KEY environment variable not set".into());
	}

	let port: String = env::var("PORT").unwrap_or_else(|_| "8080".to_string());

	let db: MySqlPool = MySqlPoolOptions::new().max_connections(5).acquire_timeout(Duration::from_secs(10)).connect(
		&database_url
	).await?;

	prepare_database(&db).await?;

	// [::] so Railway's private network (IPv6) can reach it; 0.0.0.0 on machines without IPv6
	let listener: TcpListener = match TcpListener::bind(format!("[::]:{}", port)).await
	{
		Ok(listener) => listener,
		Err(_) => TcpListener::bind(format!("0.0.0.0:{}", port)).await?,
	};

	println!("service-cryptocurrency listening on port {}", port);

	axum::serve(listener, app(AppState { db, service_key })).await?;

	Ok(())
}

/**
* DB tests need APP__DATABASE__URL pointing at a scratch database that service-asset has already set up. Run with:
* cargo test -- --ignored --test-threads=1
*/
#[cfg(test)]
mod tests
{
	use super::*;
	use axum::body::Body;
	use axum::http::Request;
	use tower::ServiceExt;


	const KEY: &str = "test-key";

	async fn post_batch(db: &MySqlPool, authorization: Option<&str>, body: &str) -> (StatusCode, String)
	{
		let mut request = Request::builder().method("POST").uri("/cryptocurrency/batch").header(
			"content-type",
			"application/json",
		);

		if let Some(authorization) = authorization
		{
			request = request.header("authorization", authorization);
		}

		let response = app(AppState { db: db.clone(), service_key: KEY.to_string() }).oneshot(
			request.body(Body::from(body.to_string())).unwrap()
		).await.unwrap();

		let status: StatusCode = response.status();

		let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();

		(status, String::from_utf8(bytes.to_vec()).unwrap())
	}

	fn lazy_db() -> MySqlPool
	{
		MySqlPoolOptions::new().connect_lazy("mysql://nobody@127.0.0.1:1/none").unwrap()
	}

	#[tokio::test]
	async fn batch_needs_the_service_key()
	{
		let body: &str = r#"{"coingecko_ids":["bitcoin"]}"#;

		assert_eq!(post_batch(&lazy_db(), None, body).await.0, StatusCode::UNAUTHORIZED);
		assert_eq!(post_batch(&lazy_db(), Some("Bearer wrong"), body).await.0, StatusCode::UNAUTHORIZED);
	}

	#[tokio::test]
	async fn batch_rejects_too_many_ids_and_answers_empty_without_the_database()
	{
		let authorization: String = format!("Bearer {}", KEY);

		let too_many: String = format!(
			"{{\"coingecko_ids\":{}}}",
			serde_json::to_string(&(1..=501).map(|i| format!("coin-{}", i)).collect::<Vec<String>>()).unwrap(),
		);

		assert_eq!(post_batch(&lazy_db(), Some(&authorization), &too_many).await.0, StatusCode::BAD_REQUEST);

		let (status, body) = post_batch(&lazy_db(), Some(&authorization), r#"{"coingecko_ids":[]}"#).await;

		assert_eq!(status, StatusCode::OK);
		assert_eq!(body, "[]");
	}

	#[tokio::test]
	#[ignore]
	async fn batch_returns_symbols_for_known_ids_only()
	{
		let db: MySqlPool = test_db().await;

		sqlx::query(
			"DELETE FROM asset WHERE cryptocurrency_coingecko_id IN ('batch-coin-a', 'batch-coin-b')"
		).execute(
			&db
		).await.unwrap();

		sqlx::query("CALL create_cryptocurrency('batch-coin-a', 'BCA', 'Batch Coin A', 'Layer 1', 'Other')").execute(
			&db
		).await.unwrap();

		sqlx::query("CALL create_cryptocurrency('batch-coin-b', 'BCB', 'Batch Coin B', 'Layer 2', 'Other')").execute(
			&db
		).await.unwrap();

		let (status, body) = post_batch(
			&db,
			Some(&format!("Bearer {}", KEY)),
			r#"{"coingecko_ids":["batch-coin-b", "batch-coin-a", "batch-coin-a", "no-such-coin"]}"#,
		).await;

		assert_eq!(status, StatusCode::OK, "{}", body);

		let rows: serde_json::Value = serde_json::from_str(&body).unwrap();

		assert_eq!(
			rows,
			serde_json::json!([
				{ "coingecko_id": "batch-coin-a", "symbol": "BCA" },
				{ "coingecko_id": "batch-coin-b", "symbol": "BCB" },
			]),
			"a duplicate id comes back once and an unknown id is left out",
		);

		sqlx::query(
			"DELETE FROM asset WHERE cryptocurrency_coingecko_id IN ('batch-coin-a', 'batch-coin-b')"
		).execute(
			&db
		).await.unwrap();
	}

	async fn test_db() -> MySqlPool
	{
		dotenv().ok();

		let db: MySqlPool = MySqlPool::connect(&env::var("APP__DATABASE__URL").unwrap()).await.unwrap();

		prepare_database(&db).await.unwrap();

		db
	}

	#[tokio::test]
	#[ignore]
	async fn prepare_database_is_safe_to_run_twice()
	{
		let db: MySqlPool = test_db().await;

		prepare_database(&db).await.unwrap();

		let (count,): (i64,) = sqlx::query_as(
			"SELECT COUNT(*) FROM service_cryptocurrency_schema_migration WHERE name = '0001_initial_tables'"
		).fetch_one(
			&db
		).await.unwrap();

		assert_eq!(count, 1);
	}

	#[tokio::test]
	#[ignore]
	async fn create_cryptocurrency_links_asset_to_coingecko_id()
	{
		let db: MySqlPool = test_db().await;

		sqlx::query("DELETE FROM asset WHERE cryptocurrency_coingecko_id = 'test-coin'").execute(&db).await.unwrap();

		sqlx::query(
			"CALL create_cryptocurrency('test-coin', 'TST', 'Test Coin', 'Layer 1', 'Not An Industry')"
		).execute(
			&db
		).await.unwrap();

		let (asset_type, sector, industry): (String, String, String) = sqlx::query_as(
			"SELECT type, sector, industry FROM asset WHERE cryptocurrency_coingecko_id = 'test-coin'"
		).fetch_one(
			&db
		).await.unwrap();

		assert_eq!(asset_type, "cryptocurrency");
		assert_eq!(sector, "Layer 1");
		assert_eq!(industry, "Decentralized Protocol");

		let (name, symbol): (String, String) = sqlx::query_as(
			"SELECT name, symbol FROM v_asset_cryptocurrency WHERE coingecko_id = 'test-coin'"
		).fetch_one(
			&db
		).await.unwrap();

		assert_eq!(name, "Test Coin");
		assert_eq!(symbol, "TST");

		sqlx::query("DELETE FROM asset WHERE cryptocurrency_coingecko_id = 'test-coin'").execute(&db).await.unwrap();
	}
}
