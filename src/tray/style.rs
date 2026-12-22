//! Native rendering muda cannot express: provider cards as AppKit views (logo, bars, pace
//! ticks, columns), logos on the Providers toggles, and grey suffixes. Applied to the
//! menu's `NSMenu` items after muda has built them.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AllocAnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAttributedStringAttachmentConveniences, NSBox, NSBoxType, NSColor, NSFont,
    NSFontAttributeName, NSFontWeightRegular, NSFontWeightSemibold, NSForegroundColorAttributeName,
    NSImage, NSImageView, NSLineBreakMode, NSMenu, NSMutableParagraphStyle,
    NSParagraphStyleAttributeName, NSTextAlignment, NSTextAttachment, NSTextField, NSTitlePosition,
    NSView,
};
use objc2_foundation::{
    NSAttributedString, NSData, NSDictionary, NSMutableAttributedString, NSPoint, NSRect, NSSize,
    NSString,
};

use super::menu::{Card, CardRow, LiveItemUpdate, Look, Tone};
use crate::providers::ProviderId;
use crate::render::{severity, Severity};

// Card geometry, in points.
pub const CARD_W: f64 = 500.0;
const INSET: f64 = 14.0;
const TEXT_X: f64 = 38.0;
const HEADER_H: f64 = 24.0;
const ROW_H: f64 = 20.0;
const LINE_H: f64 = 17.0;
const PAD_Y: f64 = 5.0;
const LABEL_W: f64 = 120.0;
const BAR_X: f64 = TEXT_X + LABEL_W + 6.0;
const BAR_W: f64 = 88.0;
const BAR_H: f64 = 6.0;
const VALUE_W: f64 = 44.0;
const TIME_X: f64 = BAR_X + BAR_W + VALUE_W + 10.0;
/// Roughly how many characters of 12 pt text fit on one line of a card.
const CHARS_PER_LINE: usize = 70;

/// Styles `items` (one per menu item, `None` to leave as is) on the menu behind `ns_menu`.
pub fn apply(ns_menu: *mut std::ffi::c_void, items: &[Option<&Look>]) {
    // SAFETY: the pointer comes from muda's `ContextMenu::ns_menu`, which owns a live NSMenu,
    // and this runs on the main thread inside the event loop.
    let Some(menu) = (unsafe { ns_menu.cast::<NSMenu>().as_ref() }) else {
        return;
    };
    let mtm = MainThreadMarker::new().expect("menus are styled on the main thread");
    for (i, look) in items.iter().enumerate() {
        let (Some(look), Some(item)) = (look, menu.itemAtIndex(i as isize)) else {
            continue;
        };
        match look {
            Look::Card(card) => item.setView(Some(&card_view(card, mtm))),
            // A template image: AppKit tints it for light and dark menus, and inverts it
            // on the highlighted item, which an inline text attachment cannot do.
            Look::Logo(id) => item.setImage(logo_image(*id, 14.0).as_deref()),
            Look::Suffixed { .. } => {
                item.setAttributedTitle(Some(&attributed(look, &item.title().to_string())))
            }
        }
    }
}

/// Updates one existing item in an already-open `NSMenu` in place so macOS keeps showing it
/// instead of dismissing it.
pub fn update_item(ns_menu: *mut std::ffi::c_void, index: usize, update: &LiveItemUpdate<'_>) {
    // SAFETY: the pointer comes from muda's `ContextMenu::ns_menu`, which owns a live NSMenu,
    // and this runs on the main thread inside the event loop.
    let Some(menu) = (unsafe { ns_menu.cast::<NSMenu>().as_ref() }) else {
        return;
    };
    let Some(item) = menu.itemAtIndex(index as isize) else {
        return;
    };
    let mtm = MainThreadMarker::new().expect("menus are styled on the main thread");
    match update {
        LiveItemUpdate::Hide => item.setHidden(true),
        LiveItemUpdate::ShowSeparator => item.setHidden(false),
        LiveItemUpdate::Card(card) => {
            item.setHidden(false);
            match item.view() {
                Some(view) => update_card_view(&view, card, mtm),
                None => item.setView(Some(&card_view(card, mtm))),
            }
        }
        LiveItemUpdate::Text {
            text,
            enabled,
            look,
        } => {
            item.setHidden(false);
            item.setEnabled(*enabled);
            item.setAttributedTitle(None);
            item.setTitle(&NSString::from_str(text));
            if let Some(look @ Look::Suffixed { .. }) = *look {
                item.setAttributedTitle(Some(&attributed(look, text)));
            }
        }
    }
    menu.itemChanged(&item);
}

/// Tells AppKit to recalculate layout for an open menu after in-place item updates.
pub fn finish_live_update(ns_menu: *mut std::ffi::c_void) {
    // SAFETY: the pointer comes from muda's `ContextMenu::ns_menu`, which owns a live NSMenu,
    // and this runs on the main thread inside the event loop.
    let Some(menu) = (unsafe { ns_menu.cast::<NSMenu>().as_ref() }) else {
        return;
    };
    menu.update();
}

/// The styled title for a text look; `plain` is the item's own title (used by `Look::Logo`,
/// for the preview image — the live menu gives those items a template image instead).
pub fn attributed(look: &Look, plain: &str) -> Retained<NSAttributedString> {
    let mut t = Text::new();
    match look {
        Look::Logo(id) => {
            t.logo(*id);
            t.push(&format!(" {plain}"), Weight::Regular, None);
        }
        Look::Suffixed { text, suffix } => {
            t.push(text, Weight::Regular, None);
            t.push(
                suffix,
                Weight::Regular,
                Some(NSColor::secondaryLabelColor()),
            );
        }
        Look::Card(card) => t.push(card.name, Weight::Regular, None),
    }
    t.0.into_super()
}

/// Lines a status message wraps to (at most two; longer ones are cut, with the full text
/// in the tooltip).
fn status_lines(text: &str) -> usize {
    if text.chars().count() > CHARS_PER_LINE {
        2
    } else {
        1
    }
}

/// Height of a card's view, so the preview can lay out the menu.
pub fn card_height(card: &Card) -> f64 {
    let body = match &card.status {
        Some((text, _)) => status_lines(text) as f64 * LINE_H + 3.0,
        None => card.rows.len() as f64 * ROW_H,
    };
    PAD_Y * 2.0 + HEADER_H + body + card.footer.len() as f64 * LINE_H
}

/// A provider card: logo, name and plan, then one row per limit.
pub fn card_view(card: &Card, mtm: MainThreadMarker) -> Retained<NSView> {
    let height = card_height(card);
    let view = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, CARD_W, height));
    populate_card_view(&view, card, mtm);
    view
}

/// Replaces the contents of an existing card view in place so an open menu repaints
/// immediately without dismissing it.
fn update_card_view(view: &NSView, card: &Card, mtm: MainThreadMarker) {
    for sub in view.subviews().to_vec() {
        sub.removeFromSuperview();
    }
    view.setFrameSize(NSSize::new(CARD_W, card_height(card)));
    populate_card_view(view, card, mtm);
    view.layoutSubtreeIfNeeded();
    view.setNeedsDisplay(true);
}

fn populate_card_view(view: &NSView, card: &Card, mtm: MainThreadMarker) {
    let height = card_height(card);
    let tooltip = card.tooltip.as_deref().map(NSString::from_str);
    view.setToolTip(tooltip.as_deref());
    // AppKit's y axis points up; lay out top-down.
    let y = |top: f64, h: f64| height - top - h;

    if let Some(img) = logo_image(card.id, 16.0) {
        let logo = NSImageView::imageViewWithImage(&img, mtm);
        logo.setContentTintColor(Some(&NSColor::labelColor()));
        logo.setFrame(rect(INSET + 2.0, y(PAD_Y + 4.0, 16.0), 16.0, 16.0));
        view.addSubview(&logo);
    }

    let name = label(card.name, 13.5, Weight::Bold, &NSColor::labelColor(), mtm);
    name.setFrame(rect(TEXT_X, y(PAD_Y + 2.0, 20.0), 200.0, 20.0));
    view.addSubview(&name);
    if let Some(plan) = &card.plan {
        let plan = label(
            plan,
            12.0,
            Weight::Regular,
            &NSColor::secondaryLabelColor(),
            mtm,
        );
        plan.setAlignment(NSTextAlignment::Right);
        plan.setFrame(rect(
            CARD_W - INSET - 160.0,
            y(PAD_Y + 4.0, 17.0),
            160.0,
            17.0,
        ));
        view.addSubview(&plan);
    }

    let mut top = PAD_Y + HEADER_H;
    if let Some((text, is_error)) = &card.status {
        let color = if *is_error {
            NSColor::systemRedColor()
        } else {
            NSColor::secondaryLabelColor()
        };
        let lines = status_lines(text);
        let h = lines as f64 * LINE_H;
        let status = label(text, 12.0, Weight::Regular, &color, mtm);
        if lines > 1 {
            status.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
            status.setMaximumNumberOfLines(lines as isize);
            status.setUsesSingleLineMode(false);
            if let Some(cell) = status.cell() {
                cell.setTruncatesLastVisibleLine(true);
            }
        }
        status.setToolTip(tooltip.as_deref());
        status.setFrame(rect(TEXT_X, y(top + 1.0, h), CARD_W - TEXT_X - INSET, h));
        view.addSubview(&status);
        top += h + 3.0;
    } else {
        for r in &card.rows {
            let row = row_view(r, mtm);
            row.setFrame(rect(0.0, y(top, ROW_H), CARD_W, ROW_H));
            view.addSubview(&row);
            top += ROW_H;
        }
    }
    for (text, tone) in &card.footer {
        let line = label(text, 11.5, Weight::Regular, &tone_color(*tone), mtm);
        // The full text, in case it was cut short; a stale card's tooltip says why.
        let own = NSString::from_str(text);
        line.setToolTip(Some(tooltip.as_deref().unwrap_or(&own)));
        line.setFrame(rect(
            TEXT_X,
            y(top + 1.0, LINE_H),
            CARD_W - TEXT_X - INSET,
            LINE_H,
        ));
        view.addSubview(&line);
        top += LINE_H;
    }
}

fn tone_color(tone: Tone) -> Retained<NSColor> {
    match tone {
        Tone::Secondary => NSColor::secondaryLabelColor(),
        Tone::Warn => NSColor::systemOrangeColor(),
        Tone::Alert => NSColor::systemRedColor(),
    }
}

/// Visual severity of a card row (`Critical` renders in red).
pub(crate) fn row_severity(r: &CardRow) -> Option<Severity> {
    match (r.alert, r.used) {
        (true, _) => Some(Severity::Critical),
        (false, Some(u)) => Some(severity(u)),
        (false, None) => None,
    }
}

fn row_view(r: &CardRow, mtm: MainThreadMarker) -> Retained<NSView> {
    let row = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, CARD_W, ROW_H));
    if let Some(tip) = &r.tooltip {
        row.setToolTip(Some(&NSString::from_str(tip)));
    }
    let text_y = (ROW_H - 16.0) / 2.0;

    let name = label(&r.label, 12.0, Weight::Regular, &NSColor::labelColor(), mtm);
    name.setFrame(rect(TEXT_X, text_y, LABEL_W, 16.0));
    row.addSubview(&name);

    let tone = row_severity(r);
    let bar_color = tone.map_or_else(NSColor::labelColor, severity_color);
    // Green text is hard to read on a light menu; plain text says "fine" just as well.
    let value_color = match tone {
        None | Some(Severity::Ok) => NSColor::labelColor(),
        Some(s) => severity_color(s),
    };

    let value_x = if let Some((fill, tick)) = r.bar {
        let bar_y = (ROW_H - BAR_H) / 2.0;
        row.addSubview(&pill(
            rect(BAR_X, bar_y, BAR_W, BAR_H),
            &NSColor::quaternaryLabelColor(),
            mtm,
        ));
        if fill > 0.0 {
            // At least a dot, so a little usage is visible.
            let w = (fill * BAR_W).max(BAR_H);
            row.addSubview(&pill(rect(BAR_X, bar_y, w, BAR_H), &bar_color, mtm));
        }
        if let Some(t) = tick {
            // Centred on the pace point, but never sticking out past either end.
            let x = (BAR_X + t.clamp(0.0, 1.0) * BAR_W - 1.0).clamp(BAR_X, BAR_X + BAR_W - 2.0);
            let tick_color = NSColor::labelColor().colorWithAlphaComponent(0.55);
            row.addSubview(&pill(
                rect(x, bar_y - 3.0, 2.0, BAR_H + 6.0),
                &tick_color,
                mtm,
            ));
        }
        BAR_X + BAR_W
    } else {
        BAR_X
    };

    let value = label(&r.value, 12.0, Weight::Bold, &value_color, mtm);
    value.setAlignment(NSTextAlignment::Right);
    value.setFrame(rect(
        value_x,
        text_y,
        BAR_X + BAR_W + VALUE_W - value_x,
        16.0,
    ));
    row.addSubview(&value);

    if !r.time.is_empty() {
        let mut runs = Text::new();
        for (text, tone) in &r.time {
            runs.push_sized(text, 11.5, Weight::Regular, Some(tone_color(*tone)));
        }
        let time = label(
            "",
            11.5,
            Weight::Regular,
            &NSColor::secondaryLabelColor(),
            mtm,
        );
        runs.truncate_tail();
        time.setAttributedStringValue(&runs.0);
        time.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        time.setFrame(rect(TIME_X, text_y + 0.5, CARD_W - TIME_X - INSET, 16.0));
        row.addSubview(&time);
    }
    row
}

fn severity_color(s: Severity) -> Retained<NSColor> {
    match s {
        Severity::Ok => NSColor::systemGreenColor(),
        Severity::Warn => NSColor::systemOrangeColor(),
        Severity::Critical => NSColor::systemRedColor(),
    }
}

/// A filled rounded rectangle (bars, ticks) without custom drawing code.
fn pill(frame: NSRect, color: &NSColor, mtm: MainThreadMarker) -> Retained<NSBox> {
    let b = NSBox::initWithFrame(NSBox::alloc(mtm), frame);
    b.setBoxType(NSBoxType::Custom);
    b.setTitlePosition(NSTitlePosition::NoTitle);
    b.setBorderWidth(0.0);
    b.setCornerRadius(frame.size.width.min(frame.size.height) / 2.0);
    b.setFillColor(color);
    b
}

fn label(
    text: &str,
    size: f64,
    weight: Weight,
    color: &NSColor,
    mtm: MainThreadMarker,
) -> Retained<NSTextField> {
    let l = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    l.setFont(Some(&font(size, weight)));
    l.setTextColor(Some(color));
    l.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    l
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

fn font(size: f64, weight: Weight) -> Retained<NSFont> {
    // SAFETY: plain reads of AppKit's font-weight constants.
    let w = unsafe {
        match weight {
            Weight::Regular => NSFontWeightRegular,
            Weight::Bold => NSFontWeightSemibold,
        }
    };
    // Monospaced digits keep numbers from jittering between rows and refreshes.
    NSFont::monospacedDigitSystemFontOfSize_weight(size, w)
}

fn logo_svg(id: ProviderId) -> &'static str {
    match id {
        ProviderId::Claude => include_str!("../../assets/logos/claude.svg"),
        ProviderId::Codex => include_str!("../../assets/logos/openai.svg"),
        ProviderId::Grok => include_str!("../../assets/logos/grok.svg"),
        ProviderId::Copilot => include_str!("../../assets/logos/githubcopilot.svg"),
        ProviderId::Antigravity => include_str!("../../assets/logos/antigravity.svg"),
        ProviderId::Opencode => include_str!("../../assets/logos/opencode.svg"),
        ProviderId::Deepseek => include_str!("../../assets/logos/deepseek.svg"),
        ProviderId::Moonshot => include_str!("../../assets/logos/moonshotai.svg"),
        ProviderId::Siliconflow => include_str!("../../assets/logos/siliconflow.svg"),
        ProviderId::Mistral => include_str!("../../assets/logos/mistralai.svg"),
        ProviderId::Gemini => include_str!("../../assets/logos/googlegemini.svg"),
        ProviderId::Cursor => include_str!("../../assets/logos/cursor.svg"),
        ProviderId::Openrouter => include_str!("../../assets/logos/openrouter.svg"),
    }
}

/// A template image: tinted by its image view or menu item, so it follows light and dark
/// mode. `None` where AppKit can't read SVG (older macOS): the row simply has no logo.
fn logo_image(id: ProviderId, size: f64) -> Option<Retained<NSImage>> {
    let data = NSData::with_bytes(logo_svg(id).as_bytes());
    let img = NSImage::initWithData(NSImage::alloc(), &data)?;
    img.setSize(NSSize::new(size, size));
    img.setTemplate(true);
    Some(img)
}

/// The provider's logo as a dialog icon, in a neutral grey that reads in light and dark.
pub fn dialog_icon(id: ProviderId) -> Option<Retained<NSImage>> {
    let svg = logo_svg(id).replacen("<svg ", r##"<svg fill="#8E8E93" "##, 1);
    let img = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(svg.as_bytes()))?;
    img.setSize(NSSize::new(64.0, 64.0));
    Some(img)
}

/// The logo filled with the current text colour, for the preview image's attributed titles
/// (text attachments don't tint template images).
fn logo_for_text(id: ProviderId) -> Option<Retained<NSImage>> {
    let dark = objc2_app_kit::NSAppearance::currentDrawingAppearance()
        .name()
        .to_string()
        .contains("Dark");
    let fill = if dark { "#FFFFFF" } else { "#000000" };
    let svg = logo_svg(id).replacen("<svg ", &format!(r#"<svg fill="{fill}" "#), 1);
    let img = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(svg.as_bytes()))?;
    img.setSize(NSSize::new(13.0, 13.0));
    Some(img)
}

#[derive(Clone, Copy)]
enum Weight {
    Regular,
    Bold,
}

/// Builds an attributed menu title from styled runs.
struct Text(Retained<NSMutableAttributedString>);

impl Text {
    fn new() -> Self {
        Text(NSMutableAttributedString::new())
    }

    fn logo(&mut self, id: ProviderId) {
        let Some(img) = logo_for_text(id) else { return };
        let att = NSTextAttachment::new();
        att.setImage(Some(&img));
        att.setBounds(rect(0.0, -2.0, 13.0, 13.0));
        self.0
            .appendAttributedString(&NSAttributedString::attributedStringWithAttachment(&att));
    }

    /// Cut with "…" when too long, rather than wrapping onto an invisible second line.
    fn truncate_tail(&mut self) {
        let style = NSMutableParagraphStyle::new();
        style.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        let range = objc2_foundation::NSRange::new(0, self.0.length());
        // SAFETY: a paragraph style is the documented value for this attribute.
        unsafe {
            self.0
                .addAttribute_value_range(NSParagraphStyleAttributeName, &style, range);
        }
    }

    fn push(&mut self, s: &str, weight: Weight, color: Option<Retained<NSColor>>) {
        self.push_sized(s, 13.0, weight, color);
    }

    fn push_sized(&mut self, s: &str, size: f64, weight: Weight, color: Option<Retained<NSColor>>) {
        // SAFETY: plain reads of AppKit's constant attribute names.
        let (font_key, color_key) =
            unsafe { (NSFontAttributeName, NSForegroundColorAttributeName) };
        let color = color.unwrap_or_else(NSColor::labelColor);
        let attrs: Retained<NSDictionary<NSString, AnyObject>> =
            NSDictionary::from_retained_objects(
                &[font_key, color_key],
                &[
                    Retained::into_super(Retained::into_super(font(size, weight))),
                    Retained::into_super(Retained::into_super(color)),
                ],
            );
        // SAFETY: the dictionary holds valid values for these attribute names.
        let run = unsafe {
            NSAttributedString::initWithString_attributes(
                NSAttributedString::alloc(),
                &NSString::from_str(s),
                Some(&attrs),
            )
        };
        self.0.appendAttributedString(&run);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appkit_loads_every_logo() {
        for id in ProviderId::ALL {
            assert!(logo_image(id, 16.0).is_some(), "{id:?}");
            assert!(logo_for_text(id).is_some(), "{id:?}");
        }
    }
}
