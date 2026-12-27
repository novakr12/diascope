use iced::widget::image::FilterMethod;
use iced::widget::text::{LineHeight, Wrapping};
use iced::widget::{
    Space, button, column, container, image, mouse_area, opaque, row, stack, text, toggler,
};
use iced::{Alignment, Color, Element, Font, Length};

use super::{medium, rule, scroll_area, semibold, tip};
use crate::app::icons::{Icon, symbol};
use crate::app::theme;
use crate::app::{App, Message, ShareLink};

const WIDTH: f32 = 292.0;
const TOP: f32 = 60.0;

impl App {
    pub(super) fn share_layer(&self) -> Element<'_, Message> {
        let palette = self.palette();
        let outside = Space::new().width(Length::Fill).height(Length::Fill);
        let outside = opaque(mouse_area(outside).on_press(Message::ToggleSharePanel));
        let content = container(self.share_content()).padding([14, 16]);
        let panel = scroll_area(content, palette).width(WIDTH);
        let panel = container(panel)
            .max_height(self.size.height - TOP - 12.0)
            .padding(1)
            .style(theme::outlined(palette.panel, palette.line_strong, 14.0));
        let place = container(opaque(panel))
            .padding(iced::padding::top(TOP).right(12))
            .align_right(Length::Fill);
        stack![outside, place].into()
    }

    fn share_content(&self) -> Element<'_, Message> {
        let palette = self.palette();
        let is_on = self.share.session.is_some();
        let switch = toggler(is_on)
            .size(22)
            .style(theme::switch(palette))
            .on_toggle_maybe((!self.share.is_busy).then_some(Message::SetSharing));
        let head = row![
            text("Share on network")
                .size(13)
                .font(semibold())
                .width(Length::Fill),
            tip(
                switch,
                if is_on {
                    "Stop sharing"
                } else {
                    "Start sharing"
                },
                palette
            ),
        ]
        .align_y(Alignment::Center);
        let hint = if is_on {
            "Scan the code or copy the link, the address alone does not open it. Turning Share off ends old links."
        } else {
            "Turn this on to let other devices on your network browse the library read-only."
        };
        let hint = text(hint).size(12).color(palette.muted);
        let mut content = column![column![head, hint].spacing(8)].spacing(14);
        if let Some(session) = &self.share.session
            && self.share.links.is_empty()
        {
            let nothing = text!(
                "No LAN or Tailscale address was found. Put this computer's address in {}",
                session.link("ADDRESS")
            )
            .size(12)
            .wrapping(Wrapping::WordOrGlyph)
            .color(palette.muted);
            let nothing = container(nothing)
                .width(Length::Fill)
                .padding([10, 12])
                .style(theme::outlined(palette.raised, palette.line_strong, 10.0));
            content = content.push(nothing);
        }
        for (index, link) in self.share.links.iter().enumerate() {
            content = content.push((index > 0).then(|| rule(palette)));
            content = content.push(self.share_link(link));
        }
        content.into()
    }

    fn share_link<'a>(&self, link: &'a ShareLink) -> Element<'a, Message> {
        let palette = self.palette();
        let label = container(
            text(link.label)
                .size(11)
                .font(medium())
                .color(palette.muted),
        )
        .padding([3, 9])
        .style(theme::outlined(palette.raised, palette.line_strong, 11.0));
        let code = match &link.qr {
            Some(code) => container(self.qr_image(code)).padding(6),
            None => {
                let missing = text("QR code unavailable").size(11.5).color(Color::BLACK);
                container(missing).padding(60)
            }
        };
        let url = text(&link.display_url)
            .size(12)
            .font(Font::MONOSPACE)
            .line_height(LineHeight::Absolute(16.into()))
            .wrapping(Wrapping::WordOrGlyph)
            .width(Length::Fill);
        let copy = row![url, symbol(Icon::Copy, 14.0, self.scale)]
            .spacing(8)
            .align_y(Alignment::Center);
        let copy = button(copy)
            .width(Length::Fill)
            .padding([8, 10])
            .style(theme::raised_button(palette))
            .on_press(Message::Copy(link.url.clone(), "Link copied"));
        column![
            label,
            code.style(theme::filled(Color::WHITE, 10.0)),
            tip(copy, "Copy link", palette),
        ]
        .spacing(10)
        .align_x(Alignment::Center)
        .into()
    }

    fn qr_image<'a>(&self, code: &image::Handle) -> Element<'a, Message> {
        let image::Handle::Rgba { width, .. } = code else {
            return Space::new().into();
        };
        let side = *width as f32 * self.scale.floor().max(1.0) / self.scale;
        image(code.clone())
            .width(side)
            .height(side)
            .filter_method(FilterMethod::Nearest)
            .into()
    }
}
