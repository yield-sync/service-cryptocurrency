use std::collections::HashMap;
use std::sync::{ Arc, Mutex };
use std::time::{ Duration, Instant };

use axum::http::StatusCode;
use reqwest::Client;
use serde_json::Value;


/// How long a price is reused, to stay within CoinGecko's rate limit
const PRICE_LIFETIME: Duration = Duration::from_secs(300);

/// CoinGecko id to when it was asked and its USD price (None if CoinGecko has none)
pub type PriceCache = Arc<Mutex<HashMap<String, (Instant, Option<f64>)>>>;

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

	pub prices: PriceCache,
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

	/**
	* USD prices by CoinGecko id, asking CoinGecko once for all ids without a recent one. If it can't answer, older
	* prices are used and the rest are left out: a price is extra information, so callers work without it.
	*/
	pub async fn usd_prices(&self, ids: &[String]) -> HashMap<String, f64>
	{
		let stale: Vec<&str> =
		{
			let cache = self.prices.lock().unwrap();

			ids.iter().filter(
				|id| !cache.get(*id).is_some_and(|(asked, _)| asked.elapsed() < PRICE_LIFETIME)
			).map(
				String::as_str
			).collect()
		};

		if !stale.is_empty()
		{
			let joined: String = stale.join(",");

			match self.get_json("/api/v3/simple/price", &[("ids", joined.as_str()), ("vs_currencies", "usd")]).await
			{
				Ok(body) =>
				{
					let mut cache = self.prices.lock().unwrap();

					for id in stale
					{
						let price: Option<f64> = body.get(id).and_then(|coin| coin.get("usd")).and_then(Value::as_f64);

						cache.insert(id.to_string(), (Instant::now(), price));
					}
				}
				Err((_, message)) => eprintln!("Failed to get prices: {}", message),
			}
		}

		let cache = self.prices.lock().unwrap();

		ids.iter().filter_map(|id| cache.get(id).and_then(|(_, price)| price.map(|price| (id.clone(), price)))).collect()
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


#[cfg(test)]
mod tests
{
	use std::sync::atomic::{ AtomicUsize, Ordering };

	use axum::routing::get;
	use axum::{ Json, Router };
	use serde_json::json;
	use tokio::net::TcpListener;

	use super::*;


	#[tokio::test]
	async fn prices_are_asked_once_and_reused()
	{
		let asked: Arc<AtomicUsize> = Arc::default();
		let counter: Arc<AtomicUsize> = asked.clone();

		let router: Router = Router::new().route(
			"/api/v3/simple/price",
			get(
				move || async move
				{
					counter.fetch_add(1, Ordering::SeqCst);

					Json(json!({ "bitcoin": { "usd": 100.5 } }))
				}
			),
		);

		let listener: TcpListener = TcpListener::bind("127.0.0.1:0").await.unwrap();
		let url: String = format!("http://{}", listener.local_addr().unwrap());

		tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

		let coingecko: CoinGecko = CoinGecko { client: Client::new(), url, key: None, prices: Default::default() };
		let ids: [String; 2] = ["bitcoin".to_string(), "no-price-coin".to_string()];

		for _ in 0..2
		{
			assert_eq!(coingecko.usd_prices(&ids).await, HashMap::from([("bitcoin".to_string(), 100.5)]));
		}

		assert_eq!(asked.load(Ordering::SeqCst), 1);
	}
}
