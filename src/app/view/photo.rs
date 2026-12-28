use diascope::db::{MediaItem, TimelineItem};
use iced::widget::text::Wrapping;
use iced::widget::{Space, button, column, container, opaque, row, slider, stack, text};
use iced::{Alignment, Color, Element, Font, Length, Vector};

use super::{PHOTO_BAR, medium, name_line, rule, scroll_area, semibold, tip};
use crate::app::icons::{Icon, symbol};
use crate::app::theme::{self, VIEWER};
use crate::app::video::VideoPlayer;
use crate::app::viewer::{Stage, Viewer};
use crate::app::{App, Message, format};

const DETAILS_WIDTH: f32 = 320.0;
const LABEL_WIDTH: f32 = 84.0;

impl App {
    pub(super) fn photo_page<'a>(&'a self, viewer: &'a Viewer) -> Element<'a, Message> {
        let stage = Stage {
            viewer,
            video: self.video.as_ref().and_then(|video| video.frame.clone()),
            preview: self.preview_of(viewer.item),
            scale: self.scale,
        };
        let footer: Option<Element<'a, Message>> = if viewer.item.is_video {
            self.video_controls(viewer)
        } else {
            Some(self.position_label(viewer))
        };
        let layers = stack![
            stage,
            self.step_buttons(viewer),
            footer,
            self.photo_note(viewer),
        ];
        let details = viewer.has_details.then(|| self.details(viewer));
        let page = column![self.photo_bar(viewer), rule(VIEWER), row![layers, details]];
        container(page)
            .style(|_| theme::filled(VIEWER.surface, 0.0)(&iced::Theme::Dark).color(VIEWER.text))
            .into()
    }

    fn preview_of(&self, item: TimelineItem) -> Option<iced::widget::image::Handle> {
        let thumbnail = self.thumbnails.get(item.id)?;
        Some(thumbnail.handle.clone())
    }

    fn photo_bar<'a>(&self, viewer: &'a Viewer) -> Element<'a, Message> {
        let name = viewer
            .media
            .as_ref()
            .map_or("", |media| media.filename.as_str());
        let date = format::date_label(viewer.item.taken_at);
        let title = column![
            name_line(name, 13.0, semibold(), VIEWER.text),
            name_line(&date, 11.5, Font::DEFAULT, VIEWER.muted),
        ]
        .spacing(1);
        let tool =
            |icon, hint, is_on, message| self.icon_button(icon, hint, VIEWER, is_on, message);
        let zoom = (!viewer.item.is_video).then_some(Message::ToggleZoom(Vector::ZERO));
        let zoom_hint = if viewer.is_zoomed() {
            "Fit to window (Z)"
        } else {
            "Zoom in (Z)"
        };
        let details_hint = if viewer.has_details {
            "Hide details (I)"
        } else {
            "Details (I)"
        };
        let open_hint = if viewer.item.is_video {
            "Open in your video player (Enter)"
        } else {
            "Open in another program"
        };
        let is_starred = self.starred.contains(&viewer.item.id);
        let star_btn =
            tip(
                button(
                    container(text(if is_starred { "★" } else { "☆" }).size(16).color(
                        if is_starred {
                            Color::from_rgb8(0xFB, 0xBF, 0x24)
                        } else {
                            VIEWER.text
                        },
                    ))
                    .center(Length::Fill),
                )
                .width(34)
                .height(34)
                .padding(0)
                .style(theme::quiet_button(VIEWER, is_starred))
                .on_press(Message::ToggleStar(viewer.item.id)),
                if is_starred {
                    "Remove from Favorites (F)"
                } else {
                    "Add to Favorites (F)"
                },
                VIEWER,
            );
        let slideshow_btn = tip(
            button(
                container(
                    text(if self.slideshow { "Pause" } else { "Play" })
                        .size(11.5)
                        .font(medium()),
                )
                .center_y(Length::Fill),
            )
            .height(30)
            .padding([0, 9])
            .style(theme::quiet_button(VIEWER, self.slideshow))
            .on_press(Message::ToggleSlideshow),
            "Slideshow (S)",
            VIEWER,
        );
        let copy_btn = (!viewer.item.is_video).then(|| {
            tip(
                button(container(text("Copy").size(11.5).font(medium())).center_y(Length::Fill))
                    .height(30)
                    .padding([0, 9])
                    .style(theme::quiet_button(VIEWER, false))
                    .on_press(Message::CopyCurrentImage),
                "Copy image (Ctrl+C)",
                VIEWER,
            )
        });
        let dropline_btn = self.dropline_available.then(|| {
            tip(
                button(container(text("Send").size(11.5).font(medium())).center_y(Length::Fill))
                    .height(30)
                    .padding([0, 9])
                    .style(theme::quiet_button(VIEWER, false))
                    .on_press(Message::SendToDropline(vec![viewer.item.id])),
                "Send to device via Dropline",
                VIEWER,
            )
        });
        row![
            title,
            row![
                star_btn,
                slideshow_btn,
                copy_btn,
                dropline_btn,
                tool(Icon::Zoom, zoom_hint, viewer.is_zoomed(), zoom),
                tool(
                    Icon::OpenWithSystem,
                    open_hint,
                    false,
                    Some(Message::OpenWithSystem)
                ),
                tool(
                    Icon::Folder,
                    "Show in folder (O)",
                    false,
                    Some(Message::ShowInFolder)
                ),
                tool(
                    Icon::Details,
                    details_hint,
                    viewer.has_details,
                    Some(Message::ToggleDetails)
                ),
                tool(
                    Icon::Close,
                    "Close (Esc)",
                    false,
                    Some(Message::CloseViewer)
                ),
            ]
            .spacing(4)
            .align_y(Alignment::Center),
        ]
        .spacing(12)
        .height(PHOTO_BAR - 1.0)
        .padding(iced::padding::all(10).left(16))
        .align_y(Alignment::Center)
        .into()
    }

    fn photo_note<'a>(&self, viewer: &'a Viewer) -> Option<Element<'a, Message>> {
        let note: Element<'_, Message> = if viewer.item.is_video {
            if self.video.as_ref().is_some_and(VideoPlayer::is_on) {
                return None;
            }
            let play = symbol(Icon::Play, 32.0, self.scale);
            let play = button(container(play).center(Length::Fill))
                .width(72)
                .height(72)
                .padding(0)
                .style(theme::floating_button(36.0))
                .on_press(Message::VideoToggle);
            let hint = self
                .video
                .as_ref()
                .and_then(|video| video.error.as_deref())
                .unwrap_or("Play video (Space)")
                .to_owned();
            let hint = on_photo(hint, VIEWER.text);
            column![play, hint]
                .spacing(14)
                .align_x(Alignment::Center)
                .into()
        } else {
            let error = text(viewer.error()?)
                .size(12.5)
                .color(VIEWER.muted)
                .wrapping(Wrapping::WordOrGlyph)
                .center();
            column![
                text("This photo cannot be opened")
                    .size(15)
                    .font(semibold()),
                error
            ]
            .spacing(6)
            .max_width(420)
            .align_x(Alignment::Center)
            .into()
        };
        Some(
            container(note)
                .center(Length::Fill)
                .padding([20, 72])
                .into(),
        )
    }

    fn step_buttons<'a>(&self, viewer: &Viewer) -> Element<'a, Message> {
        let step = |icon, hint, distance, is_possible: bool| {
            let icon = container(symbol(icon, 22.0, self.scale)).center(Length::Fill);
            let step = button(icon)
                .width(44)
                .height(44)
                .padding(0)
                .style(move |theme, status| {
                    let status = if is_possible {
                        status
                    } else {
                        button::Status::Disabled
                    };
                    theme::floating_button(22.0)(theme, status)
                })
                .on_press(Message::Step(distance));
            opaque(tip(step, hint, VIEWER))
        };
        let has_next = viewer.index + 1 < self.timeline.items.len();
        let buttons = row![
            step(Icon::ChevronLeft, "Previous", -1, viewer.index > 0),
            Space::new().width(Length::Fill),
            step(Icon::ChevronRight, "Next", 1, has_next),
        ];
        container(buttons)
            .center_y(Length::Fill)
            .padding([0, 12])
            .into()
    }

    fn position_label<'a>(&self, viewer: &Viewer) -> Element<'a, Message> {
        let position = format::count(viewer.index + 1);
        let mut label = format!("{position} / {}", format::count(self.timeline.items.len()));
        if viewer.is_zoomed() {
            label += &format!(" · {:.0}%", viewer.zoom.scale * 100.0);
        }
        if viewer.is_loading() {
            label += " · Loading…";
        }
        container(on_photo(label, VIEWER.muted))
            .center_x(Length::Fill)
            .align_bottom(Length::Fill)
            .padding(14)
            .into()
    }

    fn video_controls<'a>(&'a self, viewer: &'a Viewer) -> Option<Element<'a, Message>> {
        if !viewer.item.is_video {
            return None;
        }
        let video = self.video.as_ref()?;
        let ready = video.has_source();
        let tool =
            |icon, hint, is_on, message| self.icon_button(icon, hint, VIEWER, is_on, message);
        let play_icon = if video.is_on() {
            Icon::Pause
        } else {
            Icon::Play
        };
        let play_hint = if video.is_on() {
            "Pause (Space)"
        } else {
            "Play (Space)"
        };
        let mute_icon = if video.is_muted {
            Icon::Mute
        } else {
            Icon::Volume
        };
        let mute_hint = if video.is_muted {
            "Unmute (M)"
        } else {
            "Mute (M)"
        };
        let scrub = (video.duration_ms > 0).then(|| {
            let end = video.duration_ms as f64;
            let position = (video.position_ms as f64).min(end);
            slider(0.0..=end, position, |position| {
                Message::VideoScrub(position as u64)
            })
            .on_release(Message::VideoSeek)
        });
        let scrub = container(scrub).width(Length::Fill);
        let clock = text(format!(
            "{} / {}",
            format::duration(video.position_ms),
            format::duration(video.duration_ms),
        ))
        .size(11.5)
        .font(Font::MONOSPACE)
        .color(VIEWER.muted);
        let bar = row![
            tool(
                play_icon,
                play_hint,
                video.is_on(),
                ready.then_some(Message::VideoToggle)
            ),
            clock,
            scrub,
            tool(
                mute_icon,
                mute_hint,
                video.is_muted,
                ready.then_some(Message::VideoMute)
            ),
            tool(
                Icon::OpenWithSystem,
                "Open in your video player (Enter)",
                false,
                Some(Message::OpenWithSystem)
            ),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        let pill = opaque(
            container(bar)
                .max_width(560.0)
                .padding([6, 12])
                .style(theme::outlined(
                    Color::from_rgba8(14, 14, 16, 0.88),
                    VIEWER.line_strong,
                    14.0,
                )),
        );
        Some(
            container(pill)
                .center_x(Length::Fill)
                .align_bottom(Length::Fill)
                .padding(16)
                .into(),
        )
    }

    fn details<'a>(&self, viewer: &'a Viewer) -> Element<'a, Message> {
        let groups = viewer.media.as_ref().map(|media| self.detail_groups(media));
        let groups = container(groups).padding(iced::padding::horizontal(16).bottom(16));
        let body = scroll_area(groups, VIEWER)
            .width(Length::Fill)
            .height(Length::Fill);
        let edge = container(Space::new().width(1).height(Length::Fill))
            .style(theme::filled(VIEWER.line, 0.0));
        container(row![edge, body])
            .width(DETAILS_WIDTH.min(self.size.width / 2.0))
            .style(theme::filled(VIEWER.panel, 0.0))
            .into()
    }

    fn detail_groups<'a>(&self, media: &'a MediaItem) -> Element<'a, Message> {
        let mut content = column![];
        for (title, facts) in facts_of(media) {
            let facts: Vec<_> = facts.into_iter().filter_map(fact_line).collect();
            if facts.is_empty() {
                continue;
            }
            let title = text(title).size(12).font(medium()).color(VIEWER.faint);
            let group = column![title].extend(facts).spacing(9).padding([14, 0]);
            content = content.push(group).push(rule(VIEWER));
        }
        let copy = button(container(symbol(Icon::Copy, 14.0, self.scale)).center(Length::Fill))
            .width(28)
            .height(28)
            .padding(0)
            .style(theme::raised_button(VIEWER))
            .on_press(Message::Copy(media.rel_path.clone(), "Path copied"));
        let path = row![
            container(fact_line(("Path", Some(media.rel_path.clone())))).width(Length::Fill),
            tip(copy, "Copy path", VIEWER),
        ]
        .spacing(8);
        let title = text("File").size(12).font(medium()).color(VIEWER.faint);
        let name = fact_line(("Name", Some(media.filename.clone())));
        content
            .push(column![title, name, path].spacing(9).padding([14, 0]))
            .into()
    }
}

type Fact = (&'static str, Option<String>);

fn facts_of(media: &MediaItem) -> [(&'static str, Vec<Fact>); 2] {
    let known = |text: &Option<String>| text.clone().filter(|text| !text.trim().is_empty());
    let (width, height) = (media.width as usize, media.height as usize);
    let part = |text: &Option<String>| text.clone().unwrap_or_default();
    let camera = format::camera(&part(&media.camera_make), &part(&media.camera_model));
    let duration = media.duration_ms.filter(|ms| *ms > 0).map(format::duration);
    [
        (
            "Media",
            vec![
                ("Captured", Some(format::full_date(media.taken_at))),
                ("Resolution", format::resolution(width, height)),
                ("Duration", duration),
                ("Size", Some(format::bytes(media.size_bytes))),
            ],
        ),
        (
            "Camera",
            vec![
                ("Camera", camera),
                ("Lens", known(&media.lens_model)),
                ("Focal length", known(&media.focal_length)),
                ("Aperture", known(&media.aperture)),
                ("Shutter", known(&media.exposure)),
                (
                    "ISO",
                    media.iso.filter(|iso| *iso > 0).map(|iso| iso.to_string()),
                ),
            ],
        ),
    ]
}

fn fact_line<'a>((label, value): Fact) -> Option<Element<'a, Message>> {
    let value = text(format::one_line(&value?).into_owned())
        .size(12.5)
        .width(Length::Fill)
        .wrapping(Wrapping::WordOrGlyph);
    let label = text(label)
        .size(12.5)
        .color(VIEWER.muted)
        .width(LABEL_WIDTH);
    Some(row![label, value].spacing(8).into())
}

fn on_photo<'a>(label: String, color: Color) -> Element<'a, Message> {
    container(text(label).size(11.5).color(color))
        .padding([4, 10])
        .style(theme::filled(theme::FLOATING.scale_alpha(0.7), 12.0))
        .into()
}
