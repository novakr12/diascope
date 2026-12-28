//! Keyboard shortcuts: which key does what in the viewer and in the grid.

use iced::keyboard::key::Named;
use iced::keyboard::{Key, Modifiers};
use iced::widget::operation;
use iced::{Task, Vector, window};

use super::timeline::{self, Timeline};
use super::viewer::ZOOM_STEP;
use super::{App, Message, SEARCH_INPUT};

impl App {
    pub(super) fn key_pressed(&mut self, key: &Key, modifiers: Modifiers) -> Task<Message> {
        if *key == Key::Named(Named::F11)
            && let Some(id) = self.window
        {
            self.is_fullscreen = !self.is_fullscreen;
            let mode = if self.is_fullscreen {
                window::Mode::Fullscreen
            } else {
                window::Mode::Windowed
            };
            return window::set_mode(id, mode);
        }
        if modifiers.command() {
            if self.viewer.is_some() && matches!(key.as_ref(), Key::Character("c" | "C")) {
                return self.update(Message::CopyCurrentImage);
            }
            return Task::none();
        }
        if modifiers.alt() {
            return Task::none();
        }
        if self.viewer.is_some() {
            self.viewer_key(key)
        } else {
            self.grid_key(key)
        }
    }

    fn viewer_key(&mut self, key: &Key) -> Task<Message> {
        let message = match key.as_ref() {
            Key::Named(Named::Escape) => Message::CloseViewer,
            Key::Named(Named::ArrowLeft) => {
                self.slideshow = false;
                Message::Step(-1)
            }
            Key::Named(Named::ArrowRight) => {
                self.slideshow = false;
                Message::Step(1)
            }
            Key::Named(Named::Enter) if self.video.is_some() => Message::OpenWithSystem,
            Key::Named(Named::Space) if self.video.is_some() => Message::VideoToggle,
            Key::Character("m" | "M") if self.video.is_some() => Message::VideoMute,
            Key::Character("i" | "I") => Message::ToggleDetails,
            Key::Character("o" | "O") => Message::ShowInFolder,
            Key::Character("f" | "F") => {
                if let Some(viewer) = &self.viewer {
                    Message::ToggleStar(viewer.item.id)
                } else {
                    return Task::none();
                }
            }
            Key::Character("s" | "S") => Message::ToggleSlideshow,
            Key::Character("z" | "Z") => Message::ToggleZoom(Vector::ZERO),
            Key::Character("+" | "=") => Message::StepZoom(ZOOM_STEP),
            Key::Character("-" | "_") => Message::StepZoom(1.0 / ZOOM_STEP),
            Key::Character("0") => Message::StepZoom(0.0),
            _ => return Task::none(),
        };
        if !matches!(message, Message::CloseViewer) {
            self.flight = None;
        }
        self.update(message)
    }

    fn grid_key(&mut self, key: &Key) -> Task<Message> {
        let page = f64::from(self.grid.height * 0.9);
        let to: fn(&Timeline, usize) -> Option<usize> = match key.as_ref() {
            Key::Named(Named::Escape) => {
                self.share.is_open = false;
                if self.settings_open {
                    self.settings_open = false;
                    return Task::none();
                }
                if !self.multi_selected.is_empty() {
                    self.multi_selected.clear();
                    self.multi_anchor = None;
                    return Task::none();
                }
                self.selected = None;
                return Task::none();
            }
            Key::Character("/") => return operation::focus(SEARCH_INPUT),
            Key::Named(Named::PageUp) => return self.scroll_to(self.scroll - page),
            Key::Named(Named::PageDown) => return self.scroll_to(self.scroll + page),
            Key::Named(Named::Home) => return self.scroll_to(0.0),
            Key::Named(Named::End) => return self.scroll_to(f64::MAX),
            Key::Named(Named::Enter | Named::Space) => {
                return self
                    .selected
                    .map_or_else(Task::none, |index| self.on_open(index));
            }
            Key::Named(Named::ArrowLeft) => |_, index| index.checked_sub(1),
            Key::Named(Named::ArrowRight) => |_, index| Some(index + 1),
            Key::Named(Named::ArrowUp) => |timeline, index| timeline.beside(index, -1),
            Key::Named(Named::ArrowDown) => |timeline, index| timeline.beside(index, 1),
            _ => return Task::none(),
        };
        let next = match self.selected {
            Some(index) => to(&self.timeline, index),
            None => {
                let top = self.scroll + f64::from(timeline::DAY_HEAD);
                let row = self.timeline.rows_between(top, f64::MAX).first();
                row.map(|row| row.items.start)
            }
        };
        match next.filter(|index| *index < self.timeline.items.len()) {
            Some(index) => self.select(index),
            None => Task::none(),
        }
    }
}

/// Whether holding the key down should keep sending it: only the ones that
/// move or zoom, so that typing and Enter are never repeated.
pub(super) fn repeats(key: &Key) -> bool {
    use Named::{ArrowDown, ArrowLeft, ArrowRight, ArrowUp, PageDown, PageUp};
    match key {
        Key::Named(ArrowUp | ArrowDown | ArrowLeft | ArrowRight | PageUp | PageDown) => true,
        Key::Character(key) => matches!(key.as_str(), "+" | "=" | "-" | "_"),
        _ => false,
    }
}
