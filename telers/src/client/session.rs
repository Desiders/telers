//! [`Session`] sends Bot API requests and checks the responses. [`Reqwest`]
//! is the default implementation. [`SessionManager`] runs [request middleware](crate::middlewares::request)
//! around each call to [`Session::make_request`], including response parsing.

pub mod base;
mod manager;
pub mod reqwest;

pub use self::reqwest::Reqwest;
pub use base::{ClientResponse, ClientStreamResponse, ContentStream, Session, StatusCode};
pub use manager::SessionManager;
