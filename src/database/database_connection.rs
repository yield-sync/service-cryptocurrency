use std::env;
use std::str::FromStr;
use std::time::Duration;

use sqlx::mysql::{ MySqlConnectOptions, MySqlPoolOptions };
use sqlx::MySqlPool;

use crate::database_schema;


pub struct DatabaseConnection
{
	pool: MySqlPool,
}


impl DatabaseConnection
{
	pub async fn new() -> Result<Self, Box<dyn std::error::Error>>
	{
		let database_url: String = env::var("APP__DATABASE__URL").map_err(
			|_| "APP__DATABASE__URL environment variable not set"
		)?;

		println!("Creating connection to Database..");

		let options: MySqlConnectOptions = MySqlConnectOptions::from_str(&database_url)?;

		database_schema::create_database(&options).await?;

		let pool: MySqlPool = MySqlPoolOptions::new().max_connections(5).acquire_timeout(
			Duration::from_secs(10)
		).connect_with(
			options
		).await?;

		println!("Database connection established");

		database_schema::prepare(&pool).await?;

		Ok(Self { pool })
	}

	pub fn pool(&self) -> &MySqlPool
	{
		&self.pool
	}
}
