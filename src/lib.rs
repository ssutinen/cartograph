pub mod churn;
pub mod config;
pub mod html;
pub mod goparse;
pub mod index;
pub mod lang;
pub mod manifest;
pub mod model;
pub mod query;
pub mod rustparse;
pub mod tsparse;
pub mod validate;
pub mod walk;

pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
