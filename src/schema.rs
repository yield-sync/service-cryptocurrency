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

/**
* Views and procedures, dropped and created again on every start so edits here always reach the database.
*/
pub static RECREATED: &[&str] = &[
	"DROP VIEW IF EXISTS v_asset_cryptocurrency;",
	r#"
		CREATE VIEW v_asset_cryptocurrency AS
			SELECT
				a.name,
				a.industry,
				a.sector,
				a.updated_at,
				c.*
			FROM cryptocurrency c
			LEFT JOIN asset a
			ON c.asset_id = a.id
		;
	"#,

	/*
	* create_cryptocurrency (called by server): writes the asset row and the cryptocurrency row in one transaction.
	* A sector / industry that is NULL or unknown falls back to "Other" / "Decentralized Protocol".
	*/
	"DROP PROCEDURE IF EXISTS create_cryptocurrency;",
	r#"
		CREATE PROCEDURE create_cryptocurrency(
			IN p_coingecko_id VARCHAR(255),
			IN p_symbol VARCHAR(50),
			IN p_name VARCHAR(255),
			IN p_sector VARCHAR(255),
			IN p_industry VARCHAR(255)
		)
		BEGIN
			DECLARE v_asset_id INT;

			-- Any error: undo both inserts, then pass the original error back to the caller
			DECLARE EXIT HANDLER FOR SQLEXCEPTION
			BEGIN
				ROLLBACK;
				RESIGNAL;
			END;

			START TRANSACTION;

			INSERT INTO asset (cryptocurrency_coingecko_id, industry, sector, name, `type`) VALUES (
				p_coingecko_id,
				COALESCE((SELECT i.industry FROM industry i WHERE i.industry = p_industry), 'Decentralized Protocol'),
				COALESCE((SELECT s.sector FROM sector s WHERE s.sector = p_sector), 'Other'),
				p_name,
				'cryptocurrency'
			);

			SET v_asset_id = LAST_INSERT_ID();

			INSERT INTO cryptocurrency (asset_id, coingecko_id, symbol) VALUES (v_asset_id, p_coingecko_id, p_symbol);

			COMMIT;

			SELECT v_asset_id AS asset_id;
		END;
	"#,
];
