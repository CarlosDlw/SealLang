//! Static site assets embedded into the documentation output.

/// Shared stylesheet written to `assets/style.css`.
pub(crate) const STYLE: &str = include_str!("../assets/style.css");

/// Client interactions written to `assets/app.js`.
pub(crate) const APP_JS: &str = include_str!("../assets/app.js");
