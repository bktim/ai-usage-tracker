//! The menu-bar icon: one bar per provider, filled with its most-used limit.

use tray_icon::Icon;

use crate::model::{MeterKind, Usage};
use crate::render::{severity, Severity};

/// Highest percent-used limit of one provider. Balances are not limits and don't count.
pub fn worst(usage: &Usage) -> Option<f64> {
    usage
        .meters
        .iter()
        .filter_map(|m| match &m.kind {
            MeterKind::Percent { used_percent, .. } => Some(*used_percent),
            _ => None,
        })
        .reduce(f64::max)
}

/// The bar for one provider's usage: its most-used limit. A provider with only a prepaid
/// balance (DeepSeek) shows a healthy sliver while there is money left and a full red bar
/// once it is used up, since API calls then fail.
pub fn bar_for(usage: &Usage) -> Bar {
    if let Some(used) = worst(usage) {
        return Bar::Used(used);
    }
    let mut balances = usage.meters.iter().filter_map(|m| match &m.kind {
        MeterKind::Balance { amount, .. } => Some(*amount),
        _ => None,
    });
    match balances.next() {
        Some(first) if first <= 0.0 || balances.any(|a| a <= 0.0) => Bar::Used(100.0),
        Some(_) => Bar::Used(0.0),
        None => Bar::NoData,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Bar {
    Used(f64),
    NoData,
    Failed,
}

const ICON_H: u32 = 36; // 18 pt at 2x
const BAR_W: u32 = 7;
const GAP: u32 = 4;
const PAD: u32 = 2;

/// One vertical bar per provider, filled from the bottom with its highest limit.
pub fn bars_icon(bars: &[Bar]) -> Icon {
    let (rgba, w) = bars_rgba(bars);
    Icon::from_rgba_with_scale(rgba, w, ICON_H, 2.0).expect("icon size is valid")
}

fn bars_rgba(bars: &[Bar]) -> (Vec<u8>, u32) {
    let bars = if bars.is_empty() {
        &[Bar::NoData][..]
    } else {
        bars
    };
    let n = bars.len() as u32;
    let w = 2 * PAD + n * BAR_W + (n - 1) * GAP;
    let (top, bottom) = (4.0, ICON_H as f64 - 4.0);
    let radius = BAR_W as f64 / 2.0;
    const SS: u32 = 4;

    let mut out = vec![0u8; (w * ICON_H * 4) as usize];
    for (i, bar) in bars.iter().enumerate() {
        let x0 = (PAD + i as u32 * (BAR_W + GAP)) as f64;
        let (fill, rgb, track_alpha) = match *bar {
            Bar::Used(u) => {
                let rgb = match severity(u) {
                    Severity::Ok => [52, 199, 89],
                    Severity::Warn => [255, 159, 10],
                    Severity::Critical => [255, 59, 48],
                };
                // Always show a sliver so a fresh 0% bar is visibly "alive".
                ((u / 100.0).clamp(0.08, 1.0), rgb, 0.4)
            }
            Bar::NoData => (0.0, [0, 0, 0], 0.4),
            // Drawn as a dotted column below: clearly not "empty", even on a busy wallpaper.
            Bar::Failed => (0.0, [0, 0, 0], 0.0),
        };
        let dotted = *bar == Bar::Failed;
        let fill_top = bottom - fill * (bottom - top);
        for py in top as u32..bottom as u32 {
            for px in x0 as u32..x0 as u32 + BAR_W {
                let (mut fg, mut tr) = (0u32, 0u32);
                for sy in 0..SS {
                    for sx in 0..SS {
                        let x = px as f64 + (sx as f64 + 0.5) / SS as f64;
                        let y = py as f64 + (sy as f64 + 0.5) / SS as f64;
                        // Rounded ends: distance to the bar's centre line segment.
                        let cx = x0 + radius;
                        let cy = y.clamp(top + radius, bottom - radius);
                        if (x - cx).hypot(y - cy) > radius {
                            continue;
                        }
                        if dotted {
                            // Three dots, top, middle and bottom: "⋮".
                            let step = (bottom - top - 2.0 * radius) / 2.0;
                            let near = (0..3).any(|k| {
                                let dy = top + radius + k as f64 * step;
                                (x - cx).hypot(y - dy) <= radius
                            });
                            if near {
                                tr += 1;
                            }
                            continue;
                        }
                        if y >= fill_top {
                            fg += 1;
                        } else {
                            tr += 1;
                        }
                    }
                }
                let s = (SS * SS) as f64;
                let track_alpha = if dotted { 0.75 } else { track_alpha };
                let (a_fg, a_tr) = (fg as f64 / s, tr as f64 / s * track_alpha);
                let a = a_fg + a_tr;
                if a == 0.0 {
                    continue;
                }
                let track = 142.0;
                let mix = |c: u8| ((c as f64 * a_fg + track * a_tr) / a).round() as u8;
                let o = ((py * w + px) * 4) as usize;
                out[o..o + 4].copy_from_slice(&[
                    mix(rgb[0]),
                    mix(rgb[1]),
                    mix(rgb[2]),
                    (a * 255.0).round() as u8,
                ]);
            }
        }
    }
    (out, w)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Meter;

    #[test]
    fn worst_ignores_balances() {
        let usage = Usage {
            plan: None,
            meters: vec![
                Meter::percent("5-hour", 42.0, None, None),
                Meter::percent("Weekly", 81.0, None, None),
                Meter {
                    label: "Balance".into(),
                    kind: MeterKind::Balance {
                        amount: -0.01,
                        currency: "USD".into(),
                        detail: None,
                    },
                },
            ],
            notes: vec![],
        };
        assert_eq!(worst(&usage), Some(81.0));
        let balance_only = Usage {
            meters: usage.meters.into_iter().skip(2).collect(),
            ..Default::default()
        };
        assert_eq!(worst(&balance_only), None);
    }

    #[test]
    fn one_bar_per_provider_filled_from_bottom() {
        let (rgba, w) = bars_rgba(&[Bar::Used(50.0), Bar::Used(95.0)]);
        assert_eq!(w, 2 * PAD + 2 * BAR_W + GAP);
        let px = |x: u32, y: u32| {
            let i = ((y * w + x) * 4) as usize;
            [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
        };
        let mid1 = PAD + BAR_W / 2;
        let mid2 = mid1 + BAR_W + GAP;
        assert_eq!(px(mid1, 28), [52, 199, 89, 255]); // lower half green
        assert_eq!(px(mid1, 8)[..3], [142, 142, 142]); // upper half track
        assert_eq!(px(mid2, 8), [255, 59, 48, 255]); // 95% red almost to the top
        assert_eq!(px(PAD + BAR_W + 1, 18)[3], 0); // gap stays transparent
    }

    #[test]
    fn failed_bar_is_a_visible_dotted_column() {
        let (rgba, w) = bars_rgba(&[Bar::Failed]);
        let alpha = |y: u32| rgba[((y * w + PAD + BAR_W / 2) * 4 + 3) as usize];
        assert!(alpha(18) > 150, "middle dot"); // centre of the icon
        assert_eq!(alpha(11), 0, "gap between dots");
    }

    #[test]
    fn balance_only_providers_get_a_bar() {
        let balance = |amount| Usage {
            meters: vec![Meter {
                label: "Balance".into(),
                kind: MeterKind::Balance {
                    amount,
                    currency: "USD".into(),
                    detail: None,
                },
            }],
            ..Default::default()
        };
        assert_eq!(bar_for(&balance(5.0)), Bar::Used(0.0));
        assert_eq!(bar_for(&balance(-0.01)), Bar::Used(100.0));
        assert_eq!(bar_for(&Usage::default()), Bar::NoData);
    }
}
