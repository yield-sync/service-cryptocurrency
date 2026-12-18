static M0001_INITIAL_TABLES: &[&str] = &[
	r#"
		CREATE TABLE IF NOT EXISTS cryptocurrency (
			asset_id INT NOT NULL UNIQUE,
			FOREIGN KEY (asset_id) REFERENCES asset(id) ON DELETE CASCADE,

			coingecko_id VARCHAR(255) NOT NULL PRIMARY KEY,

			symbol VARCHAR(50) NOT NULL,

			-- Indexes
			INDEX idx_cryptocurrency_symbol (symbol)
		);
	"#,
	r#"
		CREATE TABLE IF NOT EXISTS cryptocurrency_platform (
			cryptocurrency_id VARCHAR(255) NOT NULL,
			FOREIGN KEY (cryptocurrency_id) REFERENCES cryptocurrency(coingecko_id) ON DELETE CASCADE,

			platform VARCHAR(50) NOT NULL,
			address VARCHAR(100) NOT NULL
		);
	"#,
	r#"
		CREATE TABLE IF NOT EXISTS query_cryptocurrency (
			id INT AUTO_INCREMENT PRIMARY KEY,
			last_updated DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP,
			query VARCHAR(20) NOT NULL UNIQUE
		);
	"#,
];

/**
* Numbered migrations for the tables this service owns. Each runs once and is recorded in
* service_cryptocurrency_schema_migration. Never edit one that has been deployed; add a new one instead.
*/
pub static MIGRATIONS: &[(&str, &[&str])] = &[
	("0001_initial_tables", M0001_INITIAL_TABLES),
];
