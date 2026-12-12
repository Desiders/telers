//! Pass named values through a single update.
//!
//! Use [`Context`] when the **key** matters, for example to distinguish two
//! values of the same type. Use [`Extension<T>`](crate::extensions) for a
//! dependency identified by its type, or [FSM storage](crate::fsm) for
//! conversation data that must outlive the update.
//!
//! # Read a value by name
//!
//! [`UserContext`](crate::middlewares::outer::UserContext) supplies the
//! `event_user` and `event_chat` keys when available. [`Context::get`]
//! returns `None` if the key is absent or the type differs.
//!
//! ```rust
//! use telers::{types::User, Context};
//!
//! async fn log_sender(context: Context) {
//!     if let Some(user) = context.get::<User>("event_user") {
//!         println!("Sender {}", user.id);
//!     }
//! }
//! # use telers::prelude::*;
//! # let _: Router = Router::new("log").on_message(|o| o.register(Handler::new(log_sender)));
//! ```
//!
//! # Pass a named argument
//!
//! Set a value for every update with [`DispatcherBuilder::context`](crate::DispatcherBuilder::context)
//! or insert it in [middleware](crate::middlewares). Derive [`FromContext`](crate::FromContext)
//! to request the value directly in a handler.
//!
//! ```rust
//! use telers::{middlewares::OuterNext, prelude::*, FromContext, Request};
//!
//! #[derive(Clone, FromContext)]
//! #[context(key = "request_id")]
//! struct RequestId(i64);
//!
//! async fn log_request(RequestId(id): RequestId) {
//!     println!("Handling request {id}");
//! }
//!
//! let router: Router = Router::new("main")
//!     .on_update_middleware(|mut req: Request, next: OuterNext| async move {
//!         req.context
//!             .insert("request_id", RequestId(req.update.update_id()));
//!         next(req).await
//!     })
//!     .on_message(|o| o.register(Handler::new(log_request)));
//! ```

use crate::any::AnyClone;

use std::{collections::HashMap, fmt};

type AnyMap = HashMap<&'static str, Box<dyn AnyClone + Send + Sync>>;

/// Key-value storage passed through the routing chain (see the [module docs](self)).
///
/// Values are stored by a string key together with their type:
/// reading a key with a different type behaves as if the key is absent.
///
/// # Examples
/// ```rust
/// use telers::Context;
///
/// let mut context = Context::new();
/// context.insert("counter", 1_i32);
///
/// assert_eq!(context.get::<i32>("counter"), Some(&1));
/// // A type mismatch reads as absent instead of panicking
/// assert!(context.get::<String>("counter").is_none());
/// ```
#[derive(Clone, Default)]
pub struct Context {
    map: Option<Box<AnyMap>>,
}

impl Context {
    #[inline]
    #[must_use]
    pub const fn new() -> Self {
        Self {
            map: None,
        }
    }

    pub fn insert<T: Clone + Send + Sync + 'static>(
        &mut self,
        key: &'static str,
        val: T,
    ) -> Option<T> {
        self.map
            .get_or_insert_with(Box::default)
            .insert(key, Box::new(val))
            .and_then(|boxed| boxed.into_any().downcast().ok().map(|boxed| *boxed))
    }

    #[must_use]
    pub fn get<T: 'static>(&self, key: &'static str) -> Option<&T> {
        self.map
            .as_ref()
            .and_then(|map| map.get(key))
            .and_then(|boxed| (**boxed).as_any().downcast_ref())
    }

    pub fn get_mut<T: 'static>(&mut self, key: &'static str) -> Option<&mut T> {
        self.map
            .as_mut()
            .and_then(|map| map.get_mut(key))
            .and_then(|boxed| (**boxed).as_any_mut().downcast_mut())
    }

    // The final `expect` can't fire: the matched entry is guaranteed to hold a `T` right above.
    #[allow(clippy::missing_panics_doc)]
    pub fn get_or_insert_with<T: Clone + Send + Sync + 'static, F: FnOnce() -> T>(
        &mut self,
        key: &'static str,
        f: F,
    ) -> &mut T {
        use std::collections::hash_map::Entry;

        let out = match self.map.get_or_insert_with(Box::default).entry(key) {
            Entry::Occupied(entry) if (**entry.get()).as_any().is::<T>() => entry.into_mut(),
            Entry::Occupied(mut entry) => {
                entry.insert(Box::new(f()));
                entry.into_mut()
            }
            Entry::Vacant(entry) => entry.insert(Box::new(f())),
        };

        (**out)
            .as_any_mut()
            .downcast_mut()
            .expect("the entry was just ensured to hold a `T`")
    }

    pub fn get_or_insert<T: Clone + Send + Sync + 'static>(
        &mut self,
        key: &'static str,
        value: T,
    ) -> &mut T {
        self.get_or_insert_with(key, || value)
    }

    pub fn get_or_insert_default<T: Default + Clone + Send + Sync + 'static>(
        &mut self,
        key: &'static str,
    ) -> &mut T {
        self.get_or_insert_with(key, T::default)
    }

    pub fn remove<T: 'static>(&mut self, key: &'static str) -> Option<T> {
        self.map
            .as_mut()
            .and_then(|map| map.remove(key))
            .and_then(|boxed| boxed.into_any().downcast().ok().map(|boxed| *boxed))
    }

    pub fn clear(&mut self) {
        if let Some(ref mut map) = self.map {
            map.clear();
        }
    }

    #[must_use]
    pub fn contains_key(&self, key: &'static str) -> bool {
        self.map.as_ref().is_some_and(|map| map.contains_key(key))
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.map.as_ref().is_none_or(|map| map.is_empty())
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.map.as_ref().map_or(0, |map| map.len())
    }

    pub fn extend(&mut self, other: Self) {
        if let Some(other) = other.map {
            if let Some(map) = &mut self.map {
                map.extend(*other);
            } else {
                self.map = Some(other);
            }
        }
    }
}

impl fmt::Debug for Context {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Context").finish()
    }
}

#[cfg(test)]
mod tests {
    use super::Context;

    #[test]
    fn new_is_empty() {
        let ctx = Context::new();

        assert!(ctx.is_empty());
        assert_eq!(ctx.len(), 0);
        assert!(!ctx.contains_key("missing"));
        assert!(ctx.get::<i32>("missing").is_none());
    }

    #[test]
    fn insert_returns_previous_value() {
        let mut ctx = Context::new();

        assert_eq!(ctx.insert("k", 1_i32), None);
        assert_eq!(ctx.len(), 1);
        assert!(!ctx.is_empty());
        assert!(ctx.contains_key("k"));

        assert_eq!(ctx.insert("k", 2_i32), Some(1));
        assert_eq!(ctx.get::<i32>("k"), Some(&2));
        assert_eq!(ctx.len(), 1);
    }

    #[test]
    fn get_respects_type() {
        let mut ctx = Context::new();
        ctx.insert("k", String::from("v"));

        assert_eq!(ctx.get::<String>("k"), Some(&"v".to_owned()));
        // A type mismatch reads as absent rather than panicking.
        assert!(ctx.get::<i32>("k").is_none());
    }

    #[test]
    fn get_mut_allows_in_place_mutation() {
        let mut ctx = Context::new();
        ctx.insert("count", 1_i32);

        *ctx.get_mut::<i32>("count").expect("present") += 41;

        assert_eq!(ctx.get::<i32>("count"), Some(&42));
    }

    #[test]
    fn get_or_insert_with_only_inserts_when_absent() {
        let mut ctx = Context::new();

        assert_eq!(*ctx.get_or_insert_with("k", || 10_i32), 10);
        assert_eq!(*ctx.get_or_insert_with("k", || 999_i32), 10);
    }

    #[test]
    fn get_or_insert_with_replaces_a_value_of_a_different_type() {
        let mut ctx = Context::new();
        ctx.insert("k", String::from("v"));

        // The key already holds a `String`; requesting an `i32` under the same key used to panic on
        // the failed downcast. It must replace the stale value instead.
        assert_eq!(*ctx.get_or_insert_with("k", || 7_i32), 7);
        assert_eq!(ctx.get::<i32>("k"), Some(&7));
        assert!(ctx.get::<String>("k").is_none());

        // The delegating helpers inherit the same behavior.
        ctx.insert("k", String::from("v"));
        assert_eq!(*ctx.get_or_insert("k", 8_i32), 8);
        ctx.insert("k", String::from("v"));
        assert_eq!(*ctx.get_or_insert_default::<i32>("k"), 0);
    }

    #[test]
    fn get_or_insert_with_calls_f_at_most_once() {
        use std::cell::Cell;

        let calls = Cell::new(0);
        let mut ctx = Context::new();

        // Absent -> `f` runs once.
        ctx.get_or_insert_with("k", || {
            calls.set(calls.get() + 1);
            1_i32
        });
        // Present with the right type -> `f` must not run.
        ctx.get_or_insert_with("k", || {
            calls.set(calls.get() + 1);
            2_i32
        });

        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn get_or_insert_variants() {
        let mut ctx = Context::new();

        assert_eq!(*ctx.get_or_insert("a", 5_i32), 5);
        assert_eq!(*ctx.get_or_insert("a", 6_i32), 5);
        assert_eq!(*ctx.get_or_insert_default::<i32>("b"), 0);
        assert_eq!(*ctx.get_or_insert_default::<String>("c"), String::new());
    }

    #[test]
    fn remove_returns_value_once() {
        let mut ctx = Context::new();
        ctx.insert("k", 7_i32);

        assert_eq!(ctx.remove::<i32>("k"), Some(7));
        assert_eq!(ctx.remove::<i32>("k"), None);
        assert!(!ctx.contains_key("k"));
    }

    #[test]
    fn clear_empties_the_context() {
        let mut ctx = Context::new();
        ctx.insert("a", 1_i32);
        ctx.insert("b", 2_i32);

        ctx.clear();

        assert!(ctx.is_empty());
        assert!(ctx.get::<i32>("a").is_none());
    }

    #[test]
    fn extend_merges_and_overwrites() {
        let mut base = Context::new();
        base.insert("a", 1_i32);
        base.insert("shared", 1_i32);

        let mut other = Context::new();
        other.insert("b", 2_i32);
        other.insert("shared", 2_i32);

        base.extend(other);

        assert_eq!(base.get::<i32>("a"), Some(&1));
        assert_eq!(base.get::<i32>("b"), Some(&2));
        // Keys from the extending context overwrite existing ones.
        assert_eq!(base.get::<i32>("shared"), Some(&2));
    }

    #[test]
    fn extend_into_empty_adopts_other_map() {
        let mut empty = Context::new();
        let mut other = Context::new();
        other.insert("a", 1_i32);

        empty.extend(other);
        assert_eq!(empty.get::<i32>("a"), Some(&1));

        empty.extend(Context::new());
        assert_eq!(empty.len(), 1);
    }
}
