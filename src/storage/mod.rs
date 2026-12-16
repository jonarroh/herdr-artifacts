//! Persistence: artifact metadata, history, ingested files and the event log.

pub mod repository;

pub(crate) use repository::redact_secrets;
pub use repository::{Repository, discard_file, ingest, ingest_file, random_hex, read_events};
