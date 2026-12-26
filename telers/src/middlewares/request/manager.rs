//! Registration of outgoing request middleware.

use super::base::{
    boxed_middleware_factory, wrap_to_next, BoxedCloneMiddlewareService, Middleware, Next,
};

use std::sync::Arc;

/// Request middleware in registration order. Clones share the chain until
/// one of them registers another middleware.
#[derive(Clone, Default)]
pub struct Manager {
    middlewares: Arc<Vec<BoxedCloneMiddlewareService>>,
}

impl Manager {
    /// Append middleware to the chain.
    pub fn register(&mut self, middleware: impl Middleware) -> &mut Self {
        self.register_boxed(boxed_middleware_factory(middleware))
    }

    /// Append a boxed middleware to the chain.
    pub fn register_boxed(&mut self, middleware: BoxedCloneMiddlewareService) -> &mut Self {
        Arc::make_mut(&mut self.middlewares).push(middleware);
        self
    }

    /// Insert middleware at the given position.
    ///
    /// # Panics
    /// Panics if `index` exceeds the number of registered middlewares.
    pub fn register_at_position(&mut self, index: usize, middleware: impl Middleware) -> &mut Self {
        self.register_boxed_at_position(index, boxed_middleware_factory(middleware))
    }

    /// Insert a boxed middleware at the given position.
    ///
    /// # Panics
    /// Panics if `index` exceeds the number of registered middlewares.
    pub fn register_boxed_at_position(
        &mut self,
        index: usize,
        middleware: BoxedCloneMiddlewareService,
    ) -> &mut Self {
        Arc::make_mut(&mut self.middlewares).insert(index, middleware);
        self
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.middlewares.is_empty()
    }

    pub(crate) fn wrap_to_next<'a>(&'a self, session: Next<'a>) -> Next<'a> {
        wrap_to_next(session, &self.middlewares)
    }
}
