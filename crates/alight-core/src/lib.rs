//! Alight core: in-place media library indexing.
//!
//! Safety rule for the whole crate: everything here only READS the user's media
//! volumes. The only writes go to the library directory (database + caches).
//! Moving or "deleting" (quarantining) media files happens only in `ops`, through a
//! planned, journaled, undoable operation. Emptying the quarantine (`purge`) is the one
//! permanent deletion: planned, explicitly confirmed, journaled, not undoable.

pub mod ai;
pub mod dates;
pub mod db;
pub mod dedupe;
pub mod eagle;
pub mod edits;
pub mod fsops;
pub mod gate;
pub mod grouping;
pub mod hashing;
pub mod library;
pub mod media;
pub mod metadata;
pub mod memories;
pub mod ops;
pub mod paths;
pub mod picture;
pub mod places;
pub mod playback;
pub mod progress;
pub mod purge;
pub mod query;
pub mod scanner;
pub mod smart;
pub mod storage;
pub mod tags;
pub mod thumbs;
pub mod tools;
pub mod vector;
pub mod volume;

pub use library::Library;
