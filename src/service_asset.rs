use axum::http::StatusCode;
use reqwest::Client;
use serde::Deserialize;
use serde_json::json;


/// Every cryptocurrency's asset is stored with this industry; its sector is "Other"
const DEFAULT_INDUSTRY: &str = "Decentralized Protocol";

#[derive(Deserialize)]
struct AssetResponse
{
	asset_id: i32,
}

#[derive(Deserialize)]
pub struct AssetDetail
{
	pub asset_id: i32,
	pub name: String,
	pub sector: String,
	pub industry: String,
	pub updated_at: String,
}

/**
* Talks to service-asset, which owns the asset table. Its failures come back as 503 with a message.
*/
#[derive(Clone)]
pub struct ServiceAsset
{
	pub client: Client,

	/// e.g. http://service-asset.railway.internal:8080
	pub url: String,

	/// Sent as `Authorization: Bearer <key>`; must match service-asset's APP__SERVICE_KEY
	pub key: String,
}


impl ServiceAsset
{
	fn unavailable(error: impl std::fmt::Display) -> (StatusCode, String)
	{
		(StatusCode::SERVICE_UNAVAILABLE, format!("service-asset is unavailable: {}", error))
	}

	/**
	* Creates the cryptocurrency's asset row, or updates its name if it already has one. Returns the asset id, which is
	* the same every time for a given CoinGecko id.
	*/
	pub async fn put_cryptocurrency(&self, coingecko_id: &str, name: &str) -> Result<i32, (StatusCode, String)>
	{
		let response = self.client.post(format!("{}/asset/cryptocurrency", self.url)).bearer_auth(&self.key).json(
			&json!({ "coingecko_id": coingecko_id, "name": name, "sector": "Other", "industry": DEFAULT_INDUSTRY })
		).send().await.map_err(
			ServiceAsset::unavailable
		)?;

		let status: reqwest::StatusCode = response.status();

		if !status.is_success()
		{
			let body: String = response.text().await.unwrap_or_default();

			return Err(ServiceAsset::unavailable(format!("{} for {}: {}", status, coingecko_id, body)));
		}

		let asset: AssetResponse = response.json().await.map_err(ServiceAsset::unavailable)?;

		Ok(asset.asset_id)
	}

	/**
	* Name, sector, industry and last change of each asset. Ids service-asset doesn't have are left out.
	*/
	pub async fn batch(&self, asset_ids: &[i32]) -> Result<Vec<AssetDetail>, (StatusCode, String)>
	{
		if asset_ids.is_empty()
		{
			return Ok(Vec::new());
		}

		let response = self.client.post(format!("{}/asset/batch", self.url)).bearer_auth(&self.key).json(
			&json!({ "asset_ids": asset_ids })
		).send().await.map_err(
			ServiceAsset::unavailable
		)?;

		let status: reqwest::StatusCode = response.status();

		if !status.is_success()
		{
			let body: String = response.text().await.unwrap_or_default();

			return Err(ServiceAsset::unavailable(format!("{} for a batch: {}", status, body)));
		}

		response.json().await.map_err(ServiceAsset::unavailable)
	}

	/**
	* Deletes the cryptocurrency's asset, which cascades to its cryptocurrency row and positions. Returns false if
	* service-asset had no asset for it.
	*/
	pub async fn delete_cryptocurrency(&self, coingecko_id: &str) -> Result<bool, (StatusCode, String)>
	{
		let response = self.client.delete(format!("{}/asset/cryptocurrency/{}", self.url, coingecko_id)).bearer_auth(
			&self.key
		).send().await.map_err(
			ServiceAsset::unavailable
		)?;

		match response.status()
		{
			reqwest::StatusCode::NO_CONTENT => Ok(true),
			reqwest::StatusCode::NOT_FOUND => Ok(false),
			status =>
			{
				let body: String = response.text().await.unwrap_or_default();

				Err(ServiceAsset::unavailable(format!("{} deleting {}: {}", status, coingecko_id, body)))
			}
		}
	}
}
