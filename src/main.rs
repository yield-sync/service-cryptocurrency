mod schema;

use std::env;
use std::time::Duration;

use axum::routing::get;
use axum::Router;
use dotenvy::dotenv;
use sqlx::mysql::MySqlPoolOptions;
use sqlx::MySqlPool;
use tokio::net::TcpListener;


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

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>>
{
	dotenv().ok();

	let database_url: String = env::var("APP__DATABASE__URL").map_err(
		|_| "APP__DATABASE__URL environment variable not set"
	)?;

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

	axum::serve(listener, Router::new().route("/health", get(|| async { "ok" }))).await?;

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
