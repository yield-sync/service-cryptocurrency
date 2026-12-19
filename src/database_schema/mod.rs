mod migration;
mod view;

use sqlx::mysql::{ MySqlConnectOptions, MySqlConnection };
use sqlx::{ ConnectOptions, Connection, MySqlPool };


/**
* Creates the database named in the URL if it doesn't exist yet. Connects through information_schema first, since the
* named database can't be connected to before it exists.
*/
pub async fn create_database(options: &MySqlConnectOptions) -> Result<(), Box<dyn std::error::Error>>
{
	let name: &str = options.get_database().ok_or("Database URL has no database name")?;

	let mut connection: MySqlConnection = options.clone().database("information_schema").connect().await?;

	sqlx::query(&format!("CREATE DATABASE IF NOT EXISTS `{}`", name.replace('`', "``"))).execute(
		&mut connection
	).await?;

	connection.close().await?;

	Ok(())
}

/**
* Creates this service's tables (migrations run once each), then recreates its views and procedures.
*
* @dev Needs service-asset to have run first: cryptocurrency points at asset, and create_cryptocurrency writes
* asset.cryptocurrency_coingecko_id.
*/
pub async fn prepare(db: &MySqlPool) -> Result<(), Box<dyn std::error::Error>>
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

	for (name, statements) in migration::MIGRATIONS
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
	for statement in view::RECREATED
	{
		sqlx::raw_sql(statement).execute(db).await?;
	}

	Ok(())
}


/**
* DB tests need APP__DATABASE__URL pointing at a scratch database that service-asset has already set up. Run with:
* cargo test -- --ignored --test-threads=1
*/
#[cfg(test)]
mod tests
{
	use std::env;

	use dotenvy::dotenv;

	use super::*;


	async fn test_db() -> MySqlPool
	{
		dotenv().ok();

		let db: MySqlPool = MySqlPool::connect(&env::var("APP__DATABASE__URL").unwrap()).await.unwrap();

		prepare(&db).await.unwrap();

		db
	}

	#[tokio::test]
	#[ignore]
	async fn prepare_is_safe_to_run_twice()
	{
		let db: MySqlPool = test_db().await;

		prepare(&db).await.unwrap();

		let (count,): (i64,) = sqlx::query_as(
			"SELECT COUNT(*) FROM service_cryptocurrency_schema_migration WHERE name = '0001_initial_tables'"
		).fetch_one(
			&db
		).await.unwrap();

		assert_eq!(count, 1);
	}

	#[tokio::test]
	#[ignore]
	async fn prepare_drops_the_retired_view()
	{
		let db: MySqlPool = test_db().await;

		sqlx::query("CREATE OR REPLACE VIEW v_asset_cryptocurrency AS SELECT 1 AS id").execute(&db).await.unwrap();

		prepare(&db).await.unwrap();

		let (count,): (i64,) = sqlx::query_as(
			r#"
				SELECT COUNT(*)
				FROM information_schema.views
				WHERE table_schema = DATABASE() AND table_name = 'v_asset_cryptocurrency'
			"#
		).fetch_one(
			&db
		).await.unwrap();

		assert_eq!(count, 0);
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
			r#"
				SELECT a.name, c.symbol
				FROM cryptocurrency c
				JOIN asset a ON a.cryptocurrency_coingecko_id = c.coingecko_id
				WHERE c.coingecko_id = 'test-coin'
			"#
		).fetch_one(
			&db
		).await.unwrap();

		assert_eq!(name, "Test Coin");
		assert_eq!(symbol, "TST");

		sqlx::query("DELETE FROM asset WHERE cryptocurrency_coingecko_id = 'test-coin'").execute(&db).await.unwrap();
	}

	#[tokio::test]
	#[ignore]
	async fn create_database_creates_a_missing_database()
	{
		dotenvy::dotenv().ok();

		let name: &str = "service_cryptocurrency_create_database_test";

		let url: String = std::env::var("APP__DATABASE__URL").unwrap();

		let options: MySqlConnectOptions = url.parse::<MySqlConnectOptions>().unwrap().database(name);

		let mut connection: MySqlConnection = options.clone().database("information_schema").connect().await.unwrap();

		sqlx::query(&format!("DROP DATABASE IF EXISTS {}", name)).execute(&mut connection).await.unwrap();

		create_database(&options).await.unwrap();

		// Running it again on a database that exists changes nothing
		create_database(&options).await.unwrap();

		let (count,): (i64,) = sqlx::query_as(
			"SELECT COUNT(*) FROM information_schema.schemata WHERE schema_name = ?"
		).bind(
			name
		).fetch_one(
			&mut connection
		).await.unwrap();

		sqlx::query(&format!("DROP DATABASE {}", name)).execute(&mut connection).await.unwrap();

		assert_eq!(count, 1);
	}
}
