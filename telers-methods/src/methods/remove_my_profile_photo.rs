/// Removes the profile photo of the bot. Requires no parameters. Returns `true` on success.
/// # Documentation
/// <https://core.telegram.org/bots/api#removemyprofilephoto>
/// # Returns
/// - `bool`
#[derive(Clone, Debug)]
#[cfg_attr(feature = "deser", derive(deser::Serialize))]
#[cfg_attr(not(feature = "deser"), derive(serde::Serialize))]
pub struct RemoveMyProfilePhoto {}
impl RemoveMyProfilePhoto {
    /// Creates a new `RemoveMyProfilePhoto`.
    #[must_use]
    pub const fn new() -> Self {
        Self {}
    }
}
impl Default for RemoveMyProfilePhoto {
    fn default() -> Self {
        Self::new()
    }
}
impl super::TelegramMethod for RemoveMyProfilePhoto {
    type Method = Self;
    type Return = bool;

    fn method_name(&self) -> &'static str {
        "removeMyProfilePhoto"
    }

    fn build_request(self) -> super::Request<Self::Method> {
        super::Request::new(self.method_name(), self, None)
    }
}
