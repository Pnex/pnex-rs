//! Notebooks (notebooks.md D1314, D1315): what a cell computes is described, never
//! executed, by its code. Wasm-safe, but for the Starlark API itself.

pub mod document;
pub mod plan;
#[cfg(feature = "starlark")]
pub mod starlark_api;
