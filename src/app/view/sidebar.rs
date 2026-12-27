use iced::widget::tooltip::Position;
use iced::widget::{Space, button, column, container, row, text};
use iced::{Alignment, Element, Font, Length};

use super::folder_list::FolderList;
use super::{medium, name_line, rule, scroll_area, semibold, tip_at};
use crate::app::icons::{Icon, symbol};
use crate::app::theme;
use crate::app::{App, Message, format};

const WIDTH: f32 = 252.0;

impl App {
    pub(super) fn sidebar(&self) -> Element<'_, Message> {
        let palette = self.palette();
        let icon = symbol(Icon::Folder, 16.0, self.scale);
        let change = row![icon, text("Change folder…").size(12.5).font(medium())]
            .spacing(7)
            .height(Length::Fill)
            .align_y(Alignment::Center);
        let change = button(change)
            .width(Length::Fill)
            .height(32)
            .padding([0, 10])
            .style(theme::raised_button(palette))
            .on_press(Message::PickFolder);
        let head = column![
            container(name_line(
                &self.library_name(),
                13.0,
                semibold(),
                palette.text
            ))
            .padding([0, 2]),
            change,
        ]
        .spacing(9)
        .padding(iced::padding::all(12).top(14));

        let folders = FolderList {
            rows: self.folders.rows(),
            selected: self.query.folder.as_deref(),
            scale: self.scale,
            palette,
        };
        let folders = scroll_area(folders, palette)
            .width(Length::Fill)
            .height(Length::Fill);

        let content = column![head, folders, rule(palette), self.library_facts()];
        let edge = container(Space::new().width(1).height(Length::Fill))
            .style(theme::filled(palette.line, 0.0));
        container(row![content, edge])
            .width(WIDTH)
            .style(theme::filled(palette.panel, 0.0))
            .into()
    }

    fn library_facts(&self) -> Element<'_, Message> {
        let palette = self.palette();
        let photos = format::count(self.stats.total_photos);
        let videos = format::count(self.stats.total_videos);
        let mut facts = format!("{photos} photos · {videos} videos");
        if self.stats.total_bytes > 0 {
            facts += &format!(" · {}", format::bytes(self.stats.total_bytes));
        }
        let path = self.library.root_dir.display().to_string();
        let path_line = name_line(&path, 11.0, Font::DEFAULT, palette.muted);
        column![
            text(facts).size(11).color(palette.muted),
            tip_at(Position::Top, path_line, path, palette),
        ]
        .spacing(2)
        .padding([10, 14])
        .into()
    }
}
