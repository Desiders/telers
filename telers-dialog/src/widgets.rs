//! Choose the content and controls for a [window](fn@crate::window).
//!
//! | Task | Widgets |
//! | --- | --- |
//! | Display a label or fill in `{field}` from dialog data | [`text`], [`FormatText`] |
//! | Combine lines or choose text conditionally | [`MultiText`], [`Case`] |
//! | Navigate between windows | [`InlineKeyboard`], [`Button::next`], [`Button::back`] |
//! | Choose one or more items | [`Select`], [`Radio`], [`Multiselect`] |
//! | Collect a date, time or number | [`Calendar`], [`TimeSelect`], [`Counter`] |
//! | Repeat a keyboard for each item | [`ListGroup`] |
//! | Offer reply buttons or remove them | [`ReplyKeyboard`], [`ReplyKeyboardRemove`] |
//! | Read and filter messages | [`TextInput`], [`MessageInput`], [`MultiInput`] |
//! | Request contact details or a location | [`RequestContact`], [`RequestLocation`] |
//! | Show a photo or other media | [`StaticMedia`], [`DynamicMedia`] |
//!
//! Wrap controls with [`keyboard`], [`input`] or [`media()`](fn@media)
//! to combine them with text in a window. The optional `template` feature
//! adds `TemplateText` for MiniJinja templates.
//!
//! ```rust
//! use telers_dialog::{
//!     widgets::{keyboard, text, Button, InlineKeyboard},
//!     window,
//! };
//!
//! let navigation = InlineKeyboard::builder()
//!     .row([Button::back("prev", "Back"), Button::done("finish", "Done")])
//!     .build();
//! let summary = window("summary", [text("Review your order"), keyboard(navigation)]);
//! ```

mod input;
mod kbd;
mod link_preview;
pub mod media;
mod text;
mod widget;

pub(crate) use kbd::callback_intent_id;
#[cfg(any(test, feature = "test-tools"))]
pub(crate) use kbd::parse_callback_data;
pub(super) use kbd::MultiKeyboard;
pub(crate) use widget::ensure_widgets;

pub use input::{
    FilteredInput, Input, MessageInput, MessageInputContext, MultiInput, TextInput,
    TextInputContext,
};
pub use kbd::{
    sync_scroll, sync_scrolls, BaseScroll, Button, ButtonAction, ButtonAppearance, ButtonStyle,
    Calendar, CalendarAppearance, CalendarAppearanceBuilder, CalendarBuilder, CalendarButtonKind,
    CalendarConfig, CalendarDate, CalendarScope, CalendarScopeRows, CalendarState,
    CalendarUserConfig, CalendarViewContext, CalendarViews, CalendarViewsBuilder, Checkbox,
    ClickContext, Counter, CurrentPage, FirstPage, ForceReply, Group, InlineKeyboard, Keyboard,
    KeyboardGroup, LastPage, ListGroup, Multiselect, NextPage, NumberedPager, OnPageChanged,
    OnStateChanged, PageChange, PageDirection, PagerBinding, PrevPage, Radio, ReplyButton,
    ReplyKeyboard, ReplyKeyboardRemove, RequestContact, RequestLocation, RequestPoll, Scroll,
    ScrollingGroup, Select, SelectClickContext, StateChange, StubScroll, StubScrollPages,
    SwitchPage, TimeSelect, Toggle, WhenCondition, WhenContext,
};
pub use link_preview::{LinkPreview, LinkPreviewWidget};
pub use media::{
    DynamicMedia, InMemoryMediaIdStorage, Media, MediaAttachment, MediaContentType, MediaId,
    MediaIdStorage, MediaScroll, StaticMedia,
};
pub use text::{
    Case, ConditionalText, FirstText, FnText, FormatText, ListText, MultiText, Progress,
    ScrollingText, Text,
};
#[cfg(feature = "template")]
pub use text::{TemplateEnvBuilder, TemplateText};
pub use widget::{fn_text, format_text, input, keyboard, link_preview, media, text, WidgetKind};
