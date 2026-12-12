//! This module contains outer middlewares.
//!
//! Middlewares are called `outer` if they are called before filters, inner middlewares and handlers.
//! These middlewares can modify the [`request`] (with [`context`] in it),
//! call the remaining routing work through [`Next`], and inspect or modify its [`response`].
//! They can run cleanup after processing, including when no handler matches or processing fails.
//!
//! Prefer to use outer middlewares over inner middlewares in some cases:
//! - If you need to call middlewares before filters, inner middlewares and handlers
//! - If you need to manipulate the [`request`] and the [`context`] in it
//!
//! You can check an example of using outer middlewares in `examples/stats_incoming_updates_middleware`.
//!
//! [`request`]: telers::Request
//! [`response`]: telers::router::Response
//! [`context`]: telers::context::Context
//! [`inner middlewares`]: telers::middlewares::inner

pub mod base;
pub mod fsm_context;
pub mod manager;
pub mod media_group;
pub mod user_context;

pub(crate) use base::{
    boxed_middleware_factory, wrap_to_next, BoxedCloneMiddlewareService, BoxedCloneRoutingService,
};

pub use base::{Middleware, MiddlewareResponse, MiddlewareResult, Next};
pub use fsm_context::FSMContext;
pub use manager::Manager;
pub use media_group::{Album, MediaGroup};
pub use user_context::UserContext;
