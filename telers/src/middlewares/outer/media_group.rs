//! Collect incoming albums before filters and handlers run.

use super::{Middleware, MiddlewareResponse, MiddlewareResult, Next};
use crate::{
    enums::UpdateType,
    event::bases::PropagateEventResult,
    types::{Message, Update},
    FromContext, Request,
};

use std::{
    collections::{btree_map::Entry, BTreeMap, HashMap},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use tokio::time::{sleep_until, Instant};

/// Messages received for one album, ordered by message ID.
/// Use `Option<Album>` in a handler that also receives individual messages.
#[derive(Clone, Debug, FromContext)]
#[context(
    key = "media_group",
    description = "An album collected by the MediaGroup middleware."
)]
pub struct Album {
    pub messages: Arc<[Message]>,
}

#[derive(Debug, PartialEq, Eq, Hash)]
struct GroupKey {
    bot_id: i64,
    chat_id: i64,
    business_connection_id: Option<Box<str>>,
    update_type: UpdateType,
    media_group_id: Box<str>,
}

#[derive(Debug)]
struct Pending {
    updates: BTreeMap<i64, Arc<Update>>,
    deadline: Instant,
}

type Groups = Mutex<HashMap<Arc<GroupKey>, Pending>>;

// Remove the unfinished album if the first request is cancelled while waiting.
struct GroupGuard<'a> {
    groups: &'a Groups,
    key: Option<&'a GroupKey>,
}

impl Drop for GroupGuard<'_> {
    fn drop(&mut self) {
        if let Some(key) = self.key {
            self.groups
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(key);
        }
    }
}

/// Route an album once, using the message with the lowest ID for filters and handlers.
///
/// New messages and channel posts with a media group ID wait for 500 ms of
/// inactivity by default. Edits and individual messages pass through immediately.
/// Telegram sends no end marker. Albums may be incomplete, and late items
/// can form a separate album.
///
/// Updates must be processed concurrently. Register this before FSM event isolation.
///
/// ```rust
/// use telers::{
///     filters::SmartFilter,
///     middlewares::outer::{Album, MediaGroup},
///     prelude::*,
/// };
///
/// async fn receive(album: Album) {
///     for message in album.messages.iter() {
///         println!("{}", message.message_id());
///     }
/// }
///
/// let router: Router = Router::new("albums")
///     .on_update_middleware(MediaGroup::new())
///     .on_message(|observer| {
///         observer.register(Handler::new(receive).filter(SmartFilter::media_group_id().is_some()))
///     });
/// ```
#[derive(Clone, Debug)]
pub struct MediaGroup {
    groups: Arc<Groups>,
    timeout: Duration,
}

impl Default for MediaGroup {
    fn default() -> Self {
        Self {
            groups: Arc::default(),
            timeout: Duration::from_millis(500),
        }
    }
}

impl MediaGroup {
    #[inline]
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Wait this long after the last new item.
    #[must_use]
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    async fn collect(
        &self,
        key: GroupKey,
        message_id: i64,
        update: &Arc<Update>,
    ) -> Option<(Arc<Update>, Album)> {
        let (key, mut deadline) = {
            let mut groups = self.groups.lock().unwrap_or_else(PoisonError::into_inner);
            let deadline = Instant::now() + self.timeout;
            if let Some(group) = groups.get_mut(&key) {
                if let Entry::Vacant(entry) = group.updates.entry(message_id) {
                    entry.insert(update.clone());
                    group.deadline = deadline;
                }
                return None;
            }

            let key = Arc::new(key);
            groups.insert(
                key.clone(),
                Pending {
                    updates: BTreeMap::from([(message_id, update.clone())]),
                    deadline,
                },
            );
            (key, deadline)
        };

        let mut guard = GroupGuard {
            groups: &self.groups,
            key: Some(&key),
        };
        let updates = loop {
            sleep_until(deadline).await;
            let mut groups = self.groups.lock().unwrap_or_else(PoisonError::into_inner);
            deadline = groups.get(&key)?.deadline;
            if Instant::now() >= deadline {
                guard.key = None;
                break groups.remove(&key)?.updates;
            }
        };

        // The first update to arrive may not be the first message in the album.
        let first = updates.first_key_value()?.1.clone();
        let messages = updates
            .into_values()
            .map(Arc::unwrap_or_clone)
            .map(|update| Message::try_from(update).expect("only message updates are grouped"))
            .collect();
        Some((
            first,
            Album {
                messages,
            },
        ))
    }
}

impl<Client: Send + Sync + 'static> Middleware<Client> for MediaGroup {
    async fn call(
        &mut self,
        mut request: Request<Client>,
        next: Next<Client>,
    ) -> MiddlewareResult<Client> {
        let update = request.update.as_ref();
        let Some(id) = update.media_group_id() else {
            return next(request).await;
        };
        let Some(message) = update
            .message()
            .or_else(|| update.channel_post())
            .or_else(|| update.business_message())
            .or_else(|| update.guest_message())
        else {
            return next(request).await;
        };
        if request.context.get::<Album>("media_group").is_some() {
            return next(request).await;
        }

        let key = GroupKey {
            bot_id: request.bot.id,
            chat_id: message.chat().id(),
            business_connection_id: message.business_connection_id().map(Into::into),
            update_type: UpdateType::from(update),
            media_group_id: id.into(),
        };
        let Some((first, album)) = self
            .collect(key, message.message_id(), &request.update)
            .await
        else {
            return Ok(MiddlewareResponse::new(
                request,
                PropagateEventResult::Rejected,
            ));
        };

        request.update = first;
        request.context.insert("media_group", album);
        next(request).await
    }
}
