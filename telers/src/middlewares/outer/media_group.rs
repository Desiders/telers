//! Collect incoming albums before filters and handlers run.

use super::{Middleware, MiddlewareResponse, MiddlewareResult, Next};
use crate::{
    enums::UpdateType,
    event::bases::PropagateEventResult,
    types::{Message, Update},
    FromContext, Request,
};

use std::{
    collections::{BTreeMap, HashMap},
    mem,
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

type Groups = Mutex<HashMap<Arc<GroupKey>, Vec<Pending>>>;

// Only the request with the lowest message ID continues through the router.
// An expired group may still be waiting for its timer to be polled.
struct Waiter<'a> {
    groups: &'a Groups,
    key: Arc<GroupKey>,
    update: &'a Arc<Update>,
}

impl Waiter<'_> {
    fn is_first(&self, group: &Pending) -> bool {
        group
            .updates
            .first_key_value()
            .is_some_and(|(_, first)| Arc::ptr_eq(first, self.update))
    }

    async fn wait(&self, mut deadline: Instant) -> Option<Album> {
        let updates = loop {
            sleep_until(deadline).await;
            let mut groups = self.groups.lock().unwrap_or_else(PoisonError::into_inner);
            let group = groups
                .get_mut(&self.key)?
                .iter_mut()
                .find(|group| self.is_first(group))?;
            deadline = group.deadline;
            if Instant::now() >= deadline {
                break mem::take(&mut group.updates);
            }
        };

        let messages = updates
            .into_values()
            .map(Arc::unwrap_or_clone)
            .map(|update| Message::try_from(update).expect("only message updates are grouped"))
            .collect();
        Some(Album {
            messages,
        })
    }
}

impl Drop for Waiter<'_> {
    fn drop(&mut self) {
        let mut groups = self.groups.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(pending) = groups.get_mut(&self.key) {
            pending.retain(|group| !group.updates.is_empty() && !self.is_first(group));
            if pending.is_empty() {
                groups.remove(&self.key);
            }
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
/// Register this before FSM event isolation so items can arrive concurrently.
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

    async fn collect(&self, key: GroupKey, message_id: i64, update: &Arc<Update>) -> Option<Album> {
        let key = Arc::new(key);
        let deadline = {
            let mut groups = self.groups.lock().unwrap_or_else(PoisonError::into_inner);
            let pending = groups.entry(key.clone()).or_default();
            if pending
                .iter()
                .any(|group| group.updates.contains_key(&message_id))
            {
                return None;
            }
            let now = Instant::now();
            let deadline = now + self.timeout;
            if let Some(group) = pending.last_mut().filter(|group| group.deadline > now) {
                group.updates.insert(message_id, update.clone());
                group.deadline = deadline;
                if group.updates.first_key_value()?.0 != &message_id {
                    return None;
                }
            } else {
                pending.push(Pending {
                    updates: BTreeMap::from([(message_id, update.clone())]),
                    deadline,
                });
            }
            deadline
        };
        Waiter {
            groups: &self.groups,
            key,
            update,
        }
        .wait(deadline)
        .await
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
        let Some(album) = self
            .collect(key, message.message_id(), &request.update)
            .await
        else {
            return Ok(MiddlewareResponse::new(
                request,
                PropagateEventResult::Rejected,
            ));
        };

        request.context.insert("media_group", album);
        next(request).await
    }
}
