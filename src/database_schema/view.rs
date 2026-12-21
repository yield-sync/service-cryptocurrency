/**
* Views and procedures, dropped and created again on every start so edits here always reach the database.
*/
pub static RECREATED: &[&str] = &[
	// v_asset_cryptocurrency is retired: nothing read it
	"DROP VIEW IF EXISTS v_asset_cryptocurrency;",

	// create_cryptocurrency is retired: it wrote to asset, which belongs to service-asset
	"DROP PROCEDURE IF EXISTS create_cryptocurrency;",
];
