//! Local AI models: what a picture shows (CLIP), faces, and text in pictures.
//!
//! Pictures in, numbers and text out. Nothing here touches the library, the user's files or the
//! network; models and ONNX Runtime are read from the folders the caller names.

pub mod clip;
pub mod face;
pub mod ocr;
pub mod runtime;

pub use runtime::Runtime;
