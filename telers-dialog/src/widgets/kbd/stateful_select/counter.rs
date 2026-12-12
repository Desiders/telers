use async_trait::async_trait;
use bon::bon;
use std::{borrow::Cow, fmt::Display};

use telers::types::{InlineKeyboardButton, InlineKeyboardMarkup, ReplyMarkup};
use tracing::{debug, warn};

use super::{
    super::{
        format_callback_data, macros::impl_button_row_helpers, parse_callback_data,
        render_button_row, when::is_allowed, Button, ButtonAction, ClickContext, Keyboard,
        WhenCondition,
    },
    change::{state_changed_action, OnStateChanged},
};
use crate::{
    entities::{Context, DataMap, RenderContext},
    widgets::ButtonAppearance,
};

/// Numeric counter widget stored in `widget_data`.
///
/// The counter renders a `[−] value [+]` triplet. The value is clamped to
/// `[min, max]` and incremented or decremented by `increment` on each click.
/// When `cycle` is `true`, hitting either bound wraps around to the opposite
/// bound instead of clamping in place. Setting `plus_hidden` / `minus_hidden`
/// to `true` removes the corresponding direction button.
pub struct Counter<WidgetId> {
    id: WidgetId,
    plus_text: Cow<'static, str>,
    minus_text: Cow<'static, str>,
    plus_hidden: bool,
    minus_hidden: bool,
    /// Lower bound. Kept `<= max` and finite by [`normalize_bounds`], as [`f64::clamp`] requires.
    min: f64,
    /// Upper bound. Kept `>= min` and finite by [`normalize_bounds`], as [`f64::clamp`] requires.
    max: f64,
    increment: f64,
    default: f64,
    cycle: bool,
    header_rows: Vec<Vec<Button>>,
    footer_rows: Vec<Vec<Button>>,
    when: Option<WhenCondition>,
    on_state_changed: Option<OnStateChanged>,
    minus_appearance: Option<ButtonAppearance>,
    value_appearance: Option<ButtonAppearance>,
    plus_appearance: Option<ButtonAppearance>,
}

/// Normalizes the counter bounds so that `min <= max` and neither bound is NaN
fn normalize_bounds(min: f64, max: f64) -> (f64, f64) {
    let (min, max) = match (min.is_nan(), max.is_nan()) {
        (true, true) => {
            warn!("Counter `min` and `max` are NaN, falling back to an unbounded range");
            (f64::NEG_INFINITY, f64::INFINITY)
        }
        (true, false) => {
            warn!(
                max,
                "Counter `min` is NaN, falling back to an unbounded lower bound"
            );
            (f64::NEG_INFINITY, max)
        }
        (false, true) => {
            warn!(
                min,
                "Counter `max` is NaN, falling back to an unbounded upper bound"
            );
            (min, f64::INFINITY)
        }
        (false, false) if min > max => {
            warn!(
                min,
                max, "Counter `min` is greater than `max`, swapping the bounds"
            );
            (max, min)
        }
        (false, false) => (min, max),
    };
    (min.clamp(f64::MIN, f64::MAX), max.clamp(f64::MIN, f64::MAX))
}

#[bon]
impl<WidgetId> Counter<WidgetId> {
    /// Create a counter widget.
    #[builder]
    #[must_use]
    pub fn new(
        #[builder(start_fn)] id: WidgetId,
        #[builder(field)] header_rows: Vec<Vec<Button>>,
        #[builder(field)] footer_rows: Vec<Vec<Button>>,
        #[builder(default = "+".into())] plus_text: Cow<'static, str>,
        #[builder(default = "-".into())] minus_text: Cow<'static, str>,
        #[builder(default = false)] plus_hidden: bool,
        #[builder(default = false)] minus_hidden: bool,
        #[builder(default = 0.0)] min: f64,
        #[builder(default = 999_999.0)] max: f64,
        #[builder(default = 1.0)] increment: f64,
        #[builder(default = 0.0)] default: f64,
        #[builder(default = false)] cycle: bool,
        when: Option<WhenCondition>,
        on_state_changed: Option<OnStateChanged>,
        minus_appearance: Option<ButtonAppearance>,
        value_appearance: Option<ButtonAppearance>,
        plus_appearance: Option<ButtonAppearance>,
    ) -> Self
    where
        WidgetId: Display,
    {
        let (min, max) = normalize_bounds(min, max);
        let increment = if increment.is_finite() {
            increment
        } else {
            warn!("Counter increment is nonfinite, falling back to 1");
            1.0
        };
        let default = if default.is_finite() {
            default
        } else {
            warn!("Counter default is nonfinite, falling back to 0");
            0.0
        };
        Self {
            id,
            plus_text,
            minus_text,
            plus_hidden,
            minus_hidden,
            min,
            max,
            increment,
            default,
            cycle,
            header_rows,
            footer_rows,
            when,
            on_state_changed,
            minus_appearance,
            value_appearance,
            plus_appearance,
        }
    }
}

impl<S, WidgetId> CounterBuilder<WidgetId, S>
where
    S: counter_builder::State,
    WidgetId: Display,
{
    impl_button_row_helpers!();
}

#[async_trait]
impl<WidgetId> Keyboard for Counter<WidgetId>
where
    WidgetId: Display + Send + Sync + 'static,
{
    async fn is_visible(&self, ctx: &Context, data: &DataMap) -> bool {
        is_allowed(self.when.as_ref(), ctx, data).await
    }

    async fn render_keyboard(&self, render_ctx: &RenderContext) -> Option<ReplyMarkup> {
        let ctx = render_ctx.context.as_ref();
        let data = render_ctx.data.as_ref();
        if !self.is_visible(ctx, data).await {
            return None;
        }
        let widget_id = self.id.to_string();
        let value = ctx
            .widget_value_as::<f64>(&widget_id)
            .unwrap_or(self.default)
            .clamp(self.min, self.max);

        let mut rows = Vec::new();
        for row in &self.header_rows {
            rows.push(render_button_row(row, render_ctx).await);
        }

        let mut counter_row = Vec::new();
        if !self.minus_hidden {
            let button = InlineKeyboardButton::new(self.minus_text.as_ref())
                .callback_data(format_callback_data(ctx, &self.id, Some("-")));
            let button = match &self.minus_appearance {
                Some(appearance) => appearance.apply(button, render_ctx).await,
                None => button,
            };
            counter_row.push(button);
        }
        let button = InlineKeyboardButton::new(render_value(value))
            .callback_data(format_callback_data(ctx, &self.id, Some("")));
        let button = match &self.value_appearance {
            Some(appearance) => appearance.apply(button, render_ctx).await,
            None => button,
        };
        counter_row.push(button);
        if !self.plus_hidden {
            let button = InlineKeyboardButton::new(self.plus_text.as_ref())
                .callback_data(format_callback_data(ctx, &self.id, Some("+")));
            let button = match &self.plus_appearance {
                Some(appearance) => appearance.apply(button, render_ctx).await,
                None => button,
            };
            counter_row.push(button);
        }
        rows.push(counter_row.into_boxed_slice());

        for row in &self.footer_rows {
            rows.push(render_button_row(row, render_ctx).await);
        }

        rows.retain(|row| !row.is_empty());
        Some(InlineKeyboardMarkup::new(rows).into())
    }

    async fn handle_callback(&self, click: &ClickContext) -> Option<ButtonAction> {
        let ctx = click.context.as_ref();
        let callback_data = click.callback_data.as_str();
        let data = click.data.as_ref();
        if !self.is_visible(ctx, data).await {
            return None;
        }
        for button in self
            .header_rows
            .iter()
            .chain(self.footer_rows.iter())
            .flat_map(|row| row.iter())
        {
            if let Some(action) = button.resolve_callback(click).await {
                return Some(action);
            }
        }

        let parsed = parse_callback_data(ctx, callback_data)?;
        if parsed.target_id != self.id.to_string() {
            return None;
        }

        let current = ctx
            .widget_value_as::<f64>(&self.id.to_string())
            .unwrap_or(self.default)
            .clamp(self.min, self.max);

        match parsed.payload? {
            "+" if !self.plus_hidden => {
                let mut next = current + self.increment;
                if next > self.max {
                    next = if self.cycle { self.min } else { self.max };
                } else if next < self.min {
                    next = if self.cycle { self.max } else { self.min };
                }
                debug!(
                    context_id = %ctx.id,
                    widget_id = %self.id,
                    current,
                    next,
                    "Resolved counter increment callback"
                );
                Some(
                    state_changed_action(
                        click,
                        self.id.to_string(),
                        Some(current.into()),
                        next.into(),
                        self.on_state_changed.as_ref(),
                    )
                    .await,
                )
            }
            "-" if !self.minus_hidden => {
                let mut next = current - self.increment;
                if next < self.min {
                    next = if self.cycle { self.max } else { self.min };
                } else if next > self.max {
                    next = if self.cycle { self.min } else { self.max };
                }
                debug!(
                    context_id = %ctx.id,
                    widget_id = %self.id,
                    current,
                    next,
                    "Resolved counter decrement callback"
                );
                Some(
                    state_changed_action(
                        click,
                        self.id.to_string(),
                        Some(current.into()),
                        next.into(),
                        self.on_state_changed.as_ref(),
                    )
                    .await,
                )
            }
            "" => Some(ButtonAction::noop()),
            _ => None,
        }
    }
}

fn render_value(value: f64) -> String {
    value.to_string()
}
