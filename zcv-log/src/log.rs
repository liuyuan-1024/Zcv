//! 本地日志：入口持有运行时，业务模块只使用生态 `log` 门面。
mod maintenance;
mod platform;
mod policy;
mod runtime;
mod session;
mod time;

pub use maintenance::cleanup;
pub use platform::create_file;
pub use policy::Policy;
pub use runtime::Runtime;
pub use session::{PreparedSession, Session, SessionLease};
