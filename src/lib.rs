pub mod churn;
pub mod config;
pub mod html;
pub mod goparse;
pub mod index;
pub mod lang;
pub mod manifest;
pub mod model;
pub mod plan;
pub mod query;
pub mod rustparse;
pub mod trace;
pub mod tsconfig;
pub mod tsparse;
pub mod validate;
pub mod walk;

pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

pub fn build_commit() -> Option<&'static str> {
    match option_env!("CARTO_BUILD_COMMIT") {
        Some(c) if c != "unknown" && !c.is_empty() => Some(c),
        _ => None,
    }
}

pub fn build_dirty() -> Option<bool> {
    match option_env!("CARTO_BUILD_DIRTY") {
        Some("true") => Some(true),
        Some("false") => Some(false),
        _ => None,
    }
}
