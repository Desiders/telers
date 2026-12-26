/// Use this method to edit the name of the 'General' topic in a forum supergroup chat. The bot must be an administrator in the chat for this to work and must have the `can_manage_topics` administrator right. Returns `true` on success.
/// # Documentation
/// <https://core.telegram.org/bots/api#editgeneralforumtopic>
/// # Returns
/// - `bool`
#[derive(Clone, Debug)]
#[cfg_attr(feature = "deser", derive(deser::Serialize))]
#[cfg_attr(not(feature = "deser"), derive(serde::Serialize))]
pub struct EditGeneralForumTopic {
    /// Unique identifier for the target chat or username of the target supergroup in the format @username
    pub chat_id: crate::types::ChatIdKind,
    /// New topic name, 1-128 characters
    pub name: Box<str>,
}
impl EditGeneralForumTopic {
    /// Creates a new `EditGeneralForumTopic`.
    ///
    /// # Arguments
    /// * `chat_id` - Unique identifier for the target chat or username of the target supergroup in the format @username
    /// * `name` - New topic name, 1-128 characters
    #[must_use]
    pub fn new<T0: Into<crate::types::ChatIdKind>, T1: Into<Box<str>>>(
        chat_id: T0,
        name: T1,
    ) -> Self {
        Self {
            chat_id: chat_id.into(),
            name: name.into(),
        }
    }

    /// Unique identifier for the target chat or username of the target supergroup in the format @username
    #[must_use]
    pub fn chat_id<T: Into<crate::types::ChatIdKind>>(mut self, val: T) -> Self {
        self.chat_id = val.into();
        self
    }

    /// New topic name, 1-128 characters
    #[must_use]
    pub fn name<T: Into<Box<str>>>(mut self, val: T) -> Self {
        self.name = val.into();
        self
    }
}
impl super::TelegramMethod for EditGeneralForumTopic {
    type Method = Self;
    type Return = bool;

    fn method_name(&self) -> &'static str {
        "editGeneralForumTopic"
    }

    fn build_request(self) -> super::Request<Self::Method> {
        super::Request::new(self.method_name(), self, None)
    }
}
