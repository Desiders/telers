//! Application dependencies and request data stored by type.
//!
//! Register configuration, database pools and other application data with
//! [`DispatcherBuilder::extension`](crate::DispatcherBuilder::extension), then extract them in a
//! handler with [`Extension<T>`](Extension). No custom extractor is needed.
//!
//! ```rust
//! use telers::prelude::*;
//!
//! #[derive(Clone)]
//! struct Config {
//!     welcome_text: &'static str,
//! }
//!
//! async fn welcome(
//!     bot: Bot,
//!     message: Message,
//!     Extension(config): Extension<Config>,
//! ) -> HandlerResult<()> {
//!     bot.send(message.answer(config.welcome_text)).await?;
//!     Ok(())
//! }
//!
//! fn dispatcher(bot: Bot) -> Dispatcher {
//!     let router =
//!         Router::new("main").on_message(|observer| observer.register(Handler::new(welcome)));
//!
//!     Dispatcher::builder()
//!         .main_router(router.configure_default())
//!         .bot(bot)
//!         .extension(Config {
//!             welcome_text: "Hello!",
//!         })
//!         .build()
//! }
//! ```
//!
//! Values must implement `Clone + Send + Sync + 'static`. Use a database pool or
//! [`Arc`](std::sync::Arc) to share application state between handlers.
//! Middlewares and filters can add data for an update with `request.extensions.insert(value)`.
//! Outer middlewares make it available to filters and handlers; inner middlewares make it available
//! to the handler. See [`extractor`](crate::extractor) for optional extraction with `Option<Extension<T>>`.

use crate::any::AnyClone;

use std::{
    any::TypeId,
    collections::HashMap,
    fmt,
    hash::{BuildHasherDefault, Hasher},
};

type AnyMap = HashMap<TypeId, Box<dyn AnyClone + Send + Sync>, BuildHasherDefault<IdHasher>>;

#[derive(Debug, Clone, Copy, Default)]
#[must_use]
/// Extractor that takes a value of type `T` from the request [`Extensions`].
///
/// # Examples
/// ```rust
/// use telers::{event::telegram::HandlerResult, Extension};
///
/// #[derive(Clone)]
/// struct Config {
///     welcome_text: &'static str,
/// }
///
/// // Register `Config` with `Dispatcher::builder().extension(...)` or insert it in a middleware.
/// async fn handler(Extension(config): Extension<Config>) -> HandlerResult {
///     todo!()
/// }
/// ```
pub struct Extension<T>(pub T);

/// Type-keyed storage passed through the routing chain (see the [module docs](self)).
///
/// Unlike [`Context`](crate::Context), values are stored by their type instead of a string key,
/// so extracting them in handlers via [`Extension`] is type-safe and can't misspell a key.
///
/// # Examples
/// ```rust
/// use telers::Extensions;
///
/// #[derive(Clone, Debug, PartialEq)]
/// struct Config {
///     retries: u8,
/// }
///
/// let mut extensions = Extensions::new();
/// extensions.insert(Config {
///     retries: 3,
/// });
///
/// assert_eq!(
///     extensions.get::<Config>(),
///     Some(&Config {
///         retries: 3
///     })
/// );
/// ```
#[derive(Clone, Default)]
pub struct Extensions {
    map: Option<Box<AnyMap>>,
}

impl Extensions {
    #[inline]
    #[must_use]
    pub const fn new() -> Self {
        Self {
            map: None,
        }
    }

    pub fn insert<T: Clone + Send + Sync + 'static>(&mut self, val: T) -> Option<T> {
        self.map
            .get_or_insert_with(Box::default)
            .insert(TypeId::of::<T>(), Box::new(val))
            .and_then(|boxed| boxed.into_any().downcast().ok().map(|boxed| *boxed))
    }

    #[must_use]
    pub fn get<T: 'static>(&self) -> Option<&T> {
        self.map
            .as_ref()
            .and_then(|map| map.get(&TypeId::of::<T>()))
            .and_then(|boxed| (**boxed).as_any().downcast_ref())
    }

    pub fn get_mut<T: 'static>(&mut self) -> Option<&mut T> {
        self.map
            .as_mut()
            .and_then(|map| map.get_mut(&TypeId::of::<T>()))
            .and_then(|boxed| (**boxed).as_any_mut().downcast_mut())
    }

    #[allow(clippy::missing_panics_doc)]
    pub fn get_or_insert_with<T: Clone + Send + Sync + 'static, F: FnOnce() -> T>(
        &mut self,
        f: F,
    ) -> &mut T {
        let out = self
            .map
            .get_or_insert_with(Box::default)
            .entry(TypeId::of::<T>())
            .or_insert_with(|| Box::new(f()));
        (**out).as_any_mut().downcast_mut().unwrap()
    }

    pub fn get_or_insert<T: Clone + Send + Sync + 'static>(&mut self, value: T) -> &mut T {
        self.get_or_insert_with(|| value)
    }

    pub fn get_or_insert_default<T: Default + Clone + Send + Sync + 'static>(&mut self) -> &mut T {
        self.get_or_insert_with(T::default)
    }

    pub fn remove<T: 'static>(&mut self) -> Option<T> {
        self.map
            .as_mut()
            .and_then(|map| map.remove(&TypeId::of::<T>()))
            .and_then(|boxed| boxed.into_any().downcast().ok().map(|boxed| *boxed))
    }

    pub fn clear(&mut self) {
        if let Some(ref mut map) = self.map {
            map.clear();
        }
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

impl fmt::Debug for Extensions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Extensions").finish()
    }
}

/// With [`TypeId`]s as keys, there's no need to hash them. They are already hashes
/// themselves, coming from the compiler. The [`IdHasher`] just holds the u64 of
/// the [`TypeId`], and then returns it, instead of doing any bit fiddling.
#[derive(Default)]
struct IdHasher(u64);

impl Hasher for IdHasher {
    fn write(&mut self, _: &[u8]) {
        unreachable!("TypeId calls write_u64");
    }

    #[inline]
    fn write_u64(&mut self, id: u64) {
        self.0 = id;
    }

    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::Extensions;

    #[test]
    fn extensions() {
        #[derive(Clone, Debug, PartialEq)]
        struct MyType(i32);

        let mut extensions = Extensions::new();

        extensions.insert(5i32);
        extensions.insert(MyType(10));

        assert_eq!(extensions.get(), Some(&5i32));
        assert_eq!(extensions.get_mut(), Some(&mut 5i32));

        let ext2 = extensions.clone();

        assert_eq!(extensions.remove::<i32>(), Some(5i32));
        assert!(extensions.get::<i32>().is_none());

        // clone still has it
        assert_eq!(ext2.get(), Some(&5i32));
        assert_eq!(ext2.get(), Some(&MyType(10)));

        assert_eq!(extensions.get::<bool>(), None);
        assert_eq!(extensions.get(), Some(&MyType(10)));
    }
}
