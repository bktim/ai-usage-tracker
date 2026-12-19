//! `aiu --tray-preview <png>`: draws the menu, exactly as the live one styles it, into an
//! image. Used to check the layout without opening the menu, and for README screenshots
//! (with `--demo`, so no real account data ends up in them).

use std::path::Path;

use chrono::Local;
use objc2::rc::Retained;
use objc2::{AllocAnyThread, MainThreadMarker};
use objc2_app_kit::{
    NSAffineTransformNSAppKitAdditions, NSAppearance, NSAppearanceCustomization,
    NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSAttributedStringNSStringDrawing,
    NSBezierPath, NSBitmapImageFileType, NSBitmapImageRep, NSColor, NSDeviceRGBColorSpace,
    NSGraphicsContext, NSView,
};
use objc2_foundation::{
    NSAffineTransform, NSAttributedString, NSDictionary, NSPoint, NSRect, NSSize,
};

use super::menu::{entries, Entry, Item, Look, State};
use super::style;
use crate::model::{Meter, Usage, DAY, HOUR, WEEK};
use crate::providers::ProviderId;
use crate::render::Report;

const WIDTH: f64 = style::CARD_W;
const ROW: f64 = 24.0;
const SEPARATOR: f64 = 11.0;
const PAD: f64 = 6.0;
const TEXT_X: f64 = 26.0;
const SCALE: f64 = 2.0;

pub fn render(
    path: &Path,
    enabled: &[ProviderId],
    reports: &[Report],
    dark: bool,
) -> Result<(), String> {
    let now = Local::now();
    let not_set_up: Vec<ProviderId> = reports
        .iter()
        .filter(|r| matches!(r.outcome, Err(crate::model::FetchError::NotConfigured(_))))
        .map(|r| r.id)
        .collect();
    let state = State {
        enabled,
        reports,
        stale: &[],
        updated: Some(now),
        last_refresh_failed: false,
        refreshing: false,
        open_at_login: true,
        checking: &[],
        waiting: &[],
        not_set_up: &not_set_up,
    };
    let entries = entries(&state, now);
    let height = PAD * 2.0
        + entries
            .iter()
            .map(|e| match e {
                Entry::Separator => SEPARATOR,
                Entry::Item(Item {
                    look: Some(Look::Card(c)),
                    ..
                }) => style::card_height(c),
                _ => ROW,
            })
            .sum::<f64>();

    // SAFETY: a plain 8-bit RGBA bitmap that allocates its own pixel buffer.
    let rep = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            (WIDTH * SCALE) as isize,
            (height * SCALE) as isize,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            0,
            32,
        )
    }
    .ok_or("cannot allocate bitmap")?;
    rep.setSize(NSSize::new(WIDTH, height));
    let ctx = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep)
        .ok_or("cannot create graphics context")?;
    NSGraphicsContext::saveGraphicsState_class();
    NSGraphicsContext::setCurrentContext(Some(&ctx));
    // SAFETY: plain reads of AppKit's appearance-name constants.
    let name = unsafe {
        if dark {
            NSAppearanceNameDarkAqua
        } else {
            NSAppearanceNameAqua
        }
    };
    let appearance = NSAppearance::appearanceNamed(name);
    // SAFETY: sets the appearance dynamic colours resolve against, on this (main) thread.
    // Deprecated in favour of a block-based API; fine for a one-shot drawing.
    #[allow(deprecated)]
    unsafe {
        NSAppearance::setCurrentAppearance(appearance.as_deref())
    };
    let mtm = MainThreadMarker::new().ok_or("the preview must run on the main thread")?;

    // Menu background.
    let bg = if dark {
        NSColor::colorWithSRGBRed_green_blue_alpha(0.17, 0.17, 0.18, 1.0)
    } else {
        NSColor::colorWithSRGBRed_green_blue_alpha(0.95, 0.95, 0.95, 1.0)
    };
    bg.setFill();
    NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(WIDTH, height)),
        10.0,
        10.0,
    )
    .fill();

    // AppKit draws bottom-up; walk the entries top-down.
    let mut top = PAD;
    for entry in &entries {
        match entry {
            Entry::Separator => {
                let y = height - top - SEPARATOR / 2.0;
                NSColor::separatorColor().setFill();
                NSBezierPath::fillRect(NSRect::new(
                    NSPoint::new(12.0, y),
                    NSSize::new(WIDTH - 24.0, 1.0),
                ));
                top += SEPARATOR;
                continue;
            }
            Entry::Submenu { text, .. } => {
                draw_line(&plain(text, true), TEXT_X, height, top);
                draw_right(&plain("›", false), height, top);
            }
            Entry::Item(Item {
                look: Some(Look::Card(card)),
                ..
            }) => {
                // Render the very view the menu uses, then place it.
                let view = style::card_view(card, mtm);
                view.setAppearance(appearance.as_deref());
                let h = style::card_height(card);
                draw_view(
                    &view,
                    NSRect::new(NSPoint::new(0.0, height - top - h), NSSize::new(WIDTH, h)),
                    &ctx,
                );
                top += h;
                continue;
            }
            Entry::Item(Item {
                text,
                enabled,
                checked,
                accelerator,
                look,
                ..
            }) => {
                if *checked == Some(true) {
                    draw_line(&plain("✓", true), 10.0, height, top);
                }
                let title = match look {
                    Some(l) => style::attributed(l, text),
                    None => plain(text, *enabled),
                };
                draw_line(&title, TEXT_X, height, top);
                if let Some(a) = accelerator {
                    let key = a.trim_start_matches("cmd+").to_uppercase();
                    draw_right(&plain(&format!("⌘{key}"), false), height, top);
                }
            }
        }
        top += ROW;
    }

    NSGraphicsContext::restoreGraphicsState_class();
    // SAFETY: PNG encoding with no options.
    let png = unsafe {
        rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }
    .ok_or("cannot encode PNG")?;
    std::fs::write(path, png.to_vec()).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

fn plain(text: &str, primary: bool) -> Retained<NSAttributedString> {
    let look = if primary {
        Look::Suffixed {
            text: text.into(),
            suffix: String::new(),
        }
    } else {
        Look::Suffixed {
            text: String::new(),
            suffix: text.into(),
        }
    };
    style::attributed(&look, "")
}

/// Draws `view` into the current graphics context with its origin at `dest`'s origin.
fn draw_view(view: &NSView, dest: NSRect, ctx: &NSGraphicsContext) {
    NSGraphicsContext::saveGraphicsState_class();
    let shift = NSAffineTransform::transform();
    shift.translateXBy_yBy(dest.origin.x, dest.origin.y);
    shift.concat();
    view.displayRectIgnoringOpacity_inContext(view.bounds(), ctx);
    NSGraphicsContext::restoreGraphicsState_class();
}

fn draw_line(s: &NSAttributedString, x: f64, height: f64, top: f64) {
    let line_h = s.size().height;
    s.drawAtPoint(NSPoint::new(x, height - top - (ROW + line_h) / 2.0));
}

fn draw_right(s: &NSAttributedString, height: f64, top: f64) {
    let w = s.size().width;
    draw_line(s, WIDTH - 16.0 - w, height, top);
}

/// Fixed sample data for screenshots: plausible numbers, no real account.
pub fn demo_reports() -> (Vec<ProviderId>, Vec<Report>) {
    let at = |h: i64| Some(Local::now().to_utc() + chrono::Duration::minutes(h));
    let ok = |id, plan: &str, meters| Report {
        id,
        outcome: Ok(Usage {
            plan: Some(plan.into()),
            meters,
            notes: vec![],
        }),
    };
    let reports = vec![
        ok(
            ProviderId::Claude,
            "Max 5x",
            vec![
                Meter::percent("5-hour", 42.0, None, at(168)).window(Some(5 * HOUR)),
                Meter::percent("Weekly", 23.0, None, at(5 * 1440 + 900)).window(Some(WEEK)),
            ],
        ),
        ok(
            ProviderId::Codex,
            "Plus",
            vec![
                Meter::percent("5-hour", 76.0, None, at(95)).window(Some(5 * HOUR)),
                Meter::percent("Weekly", 31.0, None, at(3 * 1440 + 300)).window(Some(WEEK)),
            ],
        ),
        ok(
            ProviderId::Gemini,
            "Google AI Pro",
            vec![
                Meter::percent("Pro", 64.0, None, at(610)).window(Some(DAY)),
                Meter::percent("Flash", 8.0, None, at(610)).window(Some(DAY)),
            ],
        ),
        ok(
            ProviderId::Cursor,
            "Pro",
            vec![Meter::percent(
                "Monthly",
                37.0,
                Some("$7.40 / $20.00".into()),
                at(19 * 1440),
            )
            .window(Some(30 * DAY))],
        ),
        ok(
            ProviderId::Copilot,
            "Pro",
            vec![Meter::percent(
                "Premium requests",
                41.0,
                Some("123 / 300".into()),
                at(14 * 1440),
            )
            .window(Some(30 * DAY))],
        ),
    ];
    let enabled = reports.iter().map(|r| r.id).collect();
    (enabled, reports)
}

/// Draws `id`'s setup dialog into a PNG.
pub fn setup_dialog(path: &Path, id: ProviderId, dark: bool) -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("must run on the main thread")?;
    let _ = std::fs::remove_file(path);
    super::onboard::snapshot(id, path, dark, mtm)
}

/// Draws a window's content (laid out, not shown) into a PNG at 2x.
pub fn draw_window(window: &objc2_app_kit::NSWindow, path: &Path, dark: bool) {
    let Some(view) = window.contentView() else {
        return;
    };
    let name = if dark {
        unsafe { objc2_app_kit::NSAppearanceNameDarkAqua }
    } else {
        unsafe { objc2_app_kit::NSAppearanceNameAqua }
    };
    window.setAppearance(objc2_app_kit::NSAppearance::appearanceNamed(name).as_deref());
    view.layoutSubtreeIfNeeded();
    let bounds = view.bounds();
    let Some(rep) = view.bitmapImageRepForCachingDisplayInRect(bounds) else {
        return;
    };
    view.cacheDisplayInRect_toBitmapImageRep(bounds, &rep);
    // SAFETY: PNG encoding with no options.
    if let Some(png) = unsafe {
        rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    } {
        let _ = std::fs::write(path, png.to_vec());
    }
}
