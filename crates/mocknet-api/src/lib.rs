//! The fleet and its storage, live metrics, and the REST API on top of them.

mod activity;
mod bulk;
mod file_limit;
mod fleet;
mod http;
mod live;
mod model;
mod store;

pub use activity::Activity;
pub use file_limit::{FileLimit, TooManyDevices};
pub use fleet::{Fleet, FleetError};
pub use http::{ApiState, openapi, router};
pub use live::Live;
pub use model::{BulkDevices, Credentials, NewDevice};
pub use store::{Store, StoreError};
