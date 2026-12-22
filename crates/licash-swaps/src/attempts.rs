//! What the node knew of an invoice's hash before the provider took its
//! payment: a success it shows later of another attempt is the payment's
//! own, whatever the node's clock says ([`licash_lightning::judge`]).
//!
//! A payment without a record, as one taken before they were kept, proves
//! nothing: the clocks alone judge it.

use rusqlite::{params, Connection, OptionalExtension};

use crate::{store, Error};

/// The component the records are, and its version.
const COMPONENT: &str = "provider_attempts";
const VERSION: i64 = 1;

const SCHEMA: &str = "
-- The attempt at its hash the node knew when the payment for the client's
-- lock `id` was taken: `created_ns` as the node says it started, in
-- nanoseconds by its own clock, NULL if it knew none.
CREATE TABLE provider_attempts (
    id BLOB PRIMARY KEY CHECK (length(id) = 32),
    created_ns INTEGER
) STRICT;
";

/// Record that the node knew the attempt started at `created_ns`, or none,
/// before the payment `id`.
pub(crate) fn record(c: &Connection, id: &[u8; 32], created_ns: Option<u64>) -> Result<(), Error> {
    licash_store::component_in(c, COMPONENT, VERSION, SCHEMA).map_err(store::setup)?;
    c.execute(
        "INSERT INTO provider_attempts (id, created_ns) VALUES (?1, ?2)",
        params![id, created_ns.map(store::sat).transpose()?],
    )?;
    Ok(())
}

/// Whether the attempt started at `created_ns` is one the node did not know
/// before the payment `id`: none if that was not recorded.
pub(crate) fn since(c: &Connection, id: &[u8; 32], created_ns: u64) -> Result<Option<bool>, Error> {
    if licash_store::component_version(c, COMPONENT)
        .map_err(store::setup)?
        .is_none()
    {
        return Ok(None);
    }
    let before: Option<Option<i64>> = c
        .query_row(
            "SELECT created_ns FROM provider_attempts WHERE id = ?1",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    let created_ns = store::sat(created_ns)?;
    Ok(before.map(|before| before != Some(created_ns)))
}
