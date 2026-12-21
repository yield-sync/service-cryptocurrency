use axum::http::StatusCode;
use reqwest::Client;
use serde_json::Value;


#[derive(Debug)]
pub struct Coin
{
	pub id: String,
	pub symbol: String,
	pub name: String,
}

/**
* Talks to CoinGecko. Its failures come back as 502 (or 404 when CoinGecko doesn't know the coin) with a message.
*/
#[derive(Clone)]
pub struct CoinGecko
{
	pub client: Client,

	/// e.g. https://api.coingecko.com
	pub url: String,

	/// Demo API key; works without one at a lower rate limit
	pub key: Option<String>,
}


impl CoinGecko
{
	async fn get_json(&self, path: &str, query: &[(&str, &str)]) -> Result<Value, (StatusCode, String)>
	{
		let mut request = self.client.get(format!("{}{}", self.url, path)).header("accept", "application/json").query(
			query
		);

		if let Some(key) = &self.key
		{
			request = request.header("x-cg-demo-api-key", key);
		}

		let response = request.send().await.map_err(
			|e| (StatusCode::BAD_GATEWAY, format!("CoinGecko request failed: {}", e))
		)?;

		let status: reqwest::StatusCode = response.status();

		if status == reqwest::StatusCode::NOT_FOUND
		{
			return Err((StatusCode::NOT_FOUND, "Not found at CoinGecko".to_string()));
		}

		if !status.is_success()
		{
			let body: String = response.text().await.unwrap_or_default();

			let excerpt: String = body.chars().take(300).collect();

			return Err((StatusCode::BAD_GATEWAY, format!("CoinGecko returned {}: {}", status, excerpt)));
		}

		response.json::<Value>().await.map_err(
			|e| (StatusCode::BAD_GATEWAY, format!("CoinGecko returned invalid JSON: {}", e))
		)
	}

	pub async fn search(&self, query: &str) -> Result<Vec<Coin>, (StatusCode, String)>
	{
		let body: Value = self.get_json("/api/v3/search", &[("query", query)]).await?;

		let coins: Vec<Coin> = body.get("coins").and_then(Value::as_array).map(
			|coins| coins.iter().filter_map(parse_coin).collect()
		).unwrap_or_default();

		Ok(coins)
	}

	pub async fn coin(&self, id: &str) -> Result<Coin, (StatusCode, String)>
	{
		let body: Value = self.get_json(
			&format!("/api/v3/coins/{}", id),
			&[
				("localization", "false"),
				("tickers", "false"),
				("market_data", "false"),
				("community_data", "false"),
				("developer_data", "false"),
			],
		).await?;

		parse_coin(&body).ok_or_else(
			|| (StatusCode::BAD_GATEWAY, "CoinGecko coin response is missing id, symbol or name".to_string())
		)
	}
}


fn parse_coin(value: &Value) -> Option<Coin>
{
	let field = |key: &str| -> Option<String>
	{
		value.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
	};

	Some(Coin { id: field("id")?, symbol: field("symbol")?, name: field("name")? })
}
