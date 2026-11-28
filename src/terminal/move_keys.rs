//! What shows while a key table with move keys is active: the focused
//! pane's border in another colour with an arrow on each side the keys can
//! move it toward, and the status bar's hints for the table's keys.
use super::{TerminalView, workspace_ui::WorkspaceAction};
use crate::actions::AppAction;
use egui::{Pos2, Rect, Vec2, pos2, vec2};

/// How thick the border is drawn in move mode, at least.
const BORDER: f32 = 2.0;
/// The side of the arrows on the sides move mode can move a pane toward.
const ARROW: f32 = 12.0;
/// How far the backdrop behind the pane being moved reaches past it.
const BACKDROP: f32 = 8.0;
/// How opaque the background is laid over everything but the pane being
/// moved.
pub(super) const DIM: f32 = 0.75;

/// Lays the background over the panes `others`, with `corner_radius`, so
/// the one being moved stands out.
pub(super) fn dim_others(
    painter: &egui::Painter,
    others: impl IntoIterator<Item = Rect>,
    corner_radius: f32,
) {
    let color = crate::colors::palette().background.gamma_multiply(DIM);
    for rect in others {
        painter.rect_filled(rect, corner_radius, color);
    }
}

/// An edge of a pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

impl Edge {
    const ALL: [Self; 4] = [Self::Left, Self::Right, Self::Top, Self::Bottom];
}

/// What a key table with move keys draws on the pane they act on.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) enum KeyOverlay {
    /// No such table is active.
    #[default]
    None,
    /// The sides, in `Edge::ALL` order, the move keys can move the pane
    /// toward.
    Move { sides: [bool; 4] },
}

impl KeyOverlay {
    pub(super) fn is_none(&self) -> bool {
        *self == Self::None
    }
    /// Draws on the pane or float with frame `rect`: a backdrop reaching
    /// past it in the panel colour tinted with the warning colour, its
    /// border, `width` thick or more, in a dimmed warning colour, and in the
    /// warning colour an arrow on each side it can move toward.
    pub(super) fn paint(
        &self,
        painter: &egui::Painter,
        rect: Rect,
        corner_radius: f32,
        width: f32,
    ) {
        if self.is_none() {
            return;
        }
        let width = width.max(BORDER);
        let palette = crate::colors::palette();
        painter.rect_stroke(
            rect,
            corner_radius,
            egui::Stroke::new(
                width + BACKDROP,
                crate::colors::blend(palette.panel_background, palette.warning, 0.12),
            ),
            egui::StrokeKind::Outside,
        );
        painter.rect_stroke(
            rect,
            corner_radius,
            egui::Stroke::new(width, palette.warning.gamma_multiply(0.45)),
            egui::StrokeKind::Outside,
        );
        // Centred on the middle of the border's stroke.
        let line = rect.expand(width / 2.0);
        let outline = egui::Stroke::new(1.0, palette.background);
        if let Self::Move { sides } = self {
            for (edge, _) in Edge::ALL.into_iter().zip(sides).filter(|(_, s)| **s) {
                let points = arrow(line, edge, ARROW.max(width + 6.0));
                painter.add(egui::Shape::convex_polygon(points.to_vec(), palette.warning, outline));
            }
        }
    }
}

/// A triangle of `size` on the middle of `rect`'s `edge`, pointing out.
fn arrow(rect: Rect, edge: Edge, size: f32) -> [Pos2; 3] {
    let (center, out) = match edge {
        Edge::Left => (rect.left_center(), -Vec2::X),
        Edge::Right => (rect.right_center(), Vec2::X),
        Edge::Top => (rect.center_top(), -Vec2::Y),
        Edge::Bottom => (rect.center_bottom(), Vec2::Y),
    };
    let across = out.rot90();
    let half = size / 2.0;
    // Its base sits across the border and its tip points away from the pane.
    let base = center - out * half * 0.5;
    [
        base + across * half,
        base + out * half * 1.5,
        base - across * half,
    ]
}

/// A hint in the status bar: keys, then what they do.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct KeyHint {
    pub(super) keys: Vec<String>,
    pub(super) label: String,
}

fn hint(keys: Vec<String>, label: impl Into<String>) -> KeyHint {
    KeyHint {
        keys,
        label: label.into(),
    }
}

/// How a key is shown on a keycap.
fn key_label(key: egui::Key, mods: egui::Modifiers) -> String {
    use egui::Key;
    let name = match key {
        Key::ArrowLeft => "←",
        Key::ArrowRight => "→",
        Key::ArrowUp => "↑",
        Key::ArrowDown => "↓",
        Key::Escape => "Esc",
        key => key.symbol_or_name(),
    };
    format!("{}{name}", mods_label(mods))
}

/// The modifiers before a key on a keycap, each followed by `+`.
fn mods_label(mods: egui::Modifiers) -> String {
    let mut label = String::new();
    for (on, name) in [(mods.ctrl, "Ctrl+"), (mods.alt, "Alt+"), (mods.shift, "Shift+")] {
        if on {
            label.push_str(name);
        }
    }
    label
}

/// The key in `table` that runs `action`, preferring an arrow.
fn key_for(
    table: &[(egui::Key, egui::Modifiers, AppAction)],
    action: &AppAction,
) -> Option<(egui::Key, egui::Modifiers)> {
    let mut keys = table.iter().filter(|(_, _, a)| a == action);
    let first = keys.clone().next()?;
    let arrow = keys.find(|(key, ..)| {
        use egui::Key::*;
        matches!(key, ArrowLeft | ArrowRight | ArrowUp | ArrowDown)
    });
    let (key, mods, _) = arrow.unwrap_or(first);
    Some((*key, *mods))
}

/// The hint for the table's keys that run `actions`, one per direction, as
/// `label`. Where they share modifiers, those are shown once: `Alt+←→↑↓`.
fn direction_hint(
    table: &[(egui::Key, egui::Modifiers, AppAction)],
    actions: [WorkspaceAction; 4],
    label: &str,
) -> Option<KeyHint> {
    let keys: Vec<_> = actions
        .into_iter()
        .filter_map(|a| key_for(table, &AppAction::Workspace(a)))
        .collect();
    let (_, mods) = *keys.first()?;
    let keys = if keys.iter().all(|(_, m)| *m == mods) {
        let names: String = keys.iter().map(|(key, _)| key_label(*key, egui::Modifiers::NONE)).collect();
        vec![format!("{}{names}", mods_label(mods))]
    } else {
        keys.iter().map(|(key, mods)| key_label(*key, *mods)).collect()
    };
    Some(hint(keys, label))
}

/// The hints for a key table's keys `table`, most useful first: moving,
/// and moving as far as it goes; then focus, switching to another table
/// and leaving, which any table can have.
pub(super) fn hints(table: &[(egui::Key, egui::Modifiers, AppAction)]) -> Vec<KeyHint> {
    use WorkspaceAction::*;
    let mut result = Vec::new();
    result.extend(direction_hint(table, [MoveLeft, MoveRight, MoveUp, MoveDown], "move"));
    result.extend(direction_hint(table, [MoveFarLeft, MoveFarRight, MoveFarUp, MoveFarDown], "all the way"));
    result.extend(direction_hint(table, [FocusLeft, FocusRight, FocusUp, FocusDown], "focus"));
    let single = |action: &AppAction, label: &str| {
        key_for(table, action).map(|(key, mods)| hint(vec![key_label(key, mods)], label))
    };
    for (_, _, action) in table {
        if let AppAction::EnterKeyTable(name) = action
            && !result.iter().any(|h| h.label == *name)
        {
            result.extend(single(action, name));
        }
    }
    // Escape leaves unless the table binds it; otherwise show its own key.
    let escape_bound = table.iter().any(|(key, ..)| *key == egui::Key::Escape);
    let done = if escape_bound {
        key_for(table, &AppAction::ExitKeyTable).map(|(key, mods)| key_label(key, mods))
    } else {
        Some("Esc".into())
    };
    if let Some(done) = done {
        result.push(hint(vec![done], "done"));
    }
    result
}

/// Draws `hints` in the status bar after the mode chip `chip`, each key on a
/// keycap followed by what it does, leaving out those that would pass
/// `right`, at `scale` times the default size.
pub(super) fn paint_hints(painter: &egui::Painter, hints: &[KeyHint], chip: Rect, right: f32, scale: f32) {
    let palette = crate::colors::palette();
    let key_font = egui::FontId::monospace(12.0 * scale);
    let label_font = egui::FontId::monospace(13.0 * scale);
    let cap_height = (chip.height() - 2.0).max(8.0);
    let y = chip.center().y;
    let mut x = chip.right() + 14.0;
    for hint in hints {
        let caps: Vec<_> = hint
            .keys
            .iter()
            .map(|key| painter.layout_no_wrap(key.clone(), key_font.clone(), palette.text))
            .collect();
        let widths: Vec<f32> = caps
            .iter()
            .map(|cap| (cap.size().x + 10.0 * scale).max(cap_height))
            .collect();
        let label =
            painter.layout_no_wrap(hint.label.clone(), label_font.clone(), palette.muted_text);
        let width = widths.iter().map(|w| w + 3.0).sum::<f32>() + 3.0 + label.size().x;
        if x + width > right {
            break;
        }
        for (galley, w) in caps.into_iter().zip(widths) {
            let cap = Rect::from_min_size(pos2(x, y - cap_height / 2.0), vec2(w, cap_height));
            painter.rect(
                cap,
                4.0,
                egui::Color32::from_white_alpha(10),
                egui::Stroke::new(1.0, palette.border),
                egui::StrokeKind::Inside,
            );
            painter.galley(cap.center() - galley.size() / 2.0, galley, palette.text);
            x += w + 3.0;
        }
        x += 3.0;
        let width = label.size().x;
        painter.galley(pos2(x, y - label.size().y / 2.0), label, palette.muted_text);
        x += width + 16.0;
    }
}

impl TerminalView {
    /// Whether the active key table has move keys, so the pane they move
    /// is shown.
    pub(super) fn key_table_moves(&self) -> bool {
        self.key_table.as_deref().is_some_and(|name| self.picker_bindings.key_table_moves(name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(hints: &[KeyHint]) -> Vec<String> {
        hints.iter().map(|h| format!("{} {}", h.keys.join(" "), h.label)).collect()
    }

    #[test]
    fn move_hints_show_moving_then_what_else_the_table_does() {
        let bindings = crate::picker::config::Bindings::default();
        let table = bindings.key_table_keys("move");
        assert_eq!(
            texts(&hints(&table)),
            ["←→↑↓ move", "Shift+←→↑↓ all the way", "Alt+←→↑↓ focus", "Esc done"]
        );
    }

    #[test]
    fn move_arrows_point_away_from_the_pane() {
        let inside = Rect::from_min_max(pos2(100.0, 100.0), pos2(900.0, 700.0));
        let tip = |edge| arrow(inside, edge, 12.0)[1];
        assert!(tip(Edge::Left).x < inside.left());
        assert!(tip(Edge::Right).x > inside.right());
        assert!(tip(Edge::Top).y < inside.top());
        assert!(tip(Edge::Bottom).y > inside.bottom());
    }

    #[test]
    fn hints_follow_rebound_keys() {
        use WorkspaceAction::*;
        let none = egui::Modifiers::NONE;
        let table = vec![
            (egui::Key::W, none, AppAction::Workspace(MoveUp)),
            (egui::Key::S, none, AppAction::Workspace(MoveDown)),
            (egui::Key::Q, egui::Modifiers::CTRL, AppAction::ExitKeyTable),
        ];
        assert_eq!(texts(&hints(&table)), ["WS move", "Esc done"]);
    }
}
