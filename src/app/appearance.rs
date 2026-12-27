#[cfg(not(target_os = "linux"))]
pub use elsewhere::{at_start, changes};
#[cfg(target_os = "linux")]
pub use linux::{at_start, changes};

#[cfg(target_os = "linux")]
mod linux {
    use std::time::Duration;

    use ashpd::desktop::settings::{ColorScheme, Settings};
    use iced::futures::channel::mpsc::Sender;
    use iced::futures::{SinkExt, StreamExt};
    use iced::theme::Mode;
    use iced::{Subscription, stream};

    const LONGEST_WAIT: Duration = Duration::from_millis(200);

    pub async fn at_start() -> Mode {
        let scheme = async { Settings::new().await?.color_scheme().await };
        match tokio::time::timeout(LONGEST_WAIT, scheme).await {
            Ok(Ok(scheme)) => mode_of(scheme),
            _ => Mode::None,
        }
    }

    pub fn changes() -> Subscription<Mode> {
        Subscription::run(|| {
            stream::channel(1, async |mut modes| {
                let _ = follow(&mut modes).await;
            })
        })
    }

    async fn follow(modes: &mut Sender<Mode>) -> ashpd::Result<()> {
        let settings = Settings::new().await?;
        let mut changes = std::pin::pin!(settings.receive_color_scheme_changed().await?);
        let mut scheme = settings.color_scheme().await?;
        while modes.send(mode_of(scheme)).await.is_ok() {
            let Some(next) = changes.next().await else {
                break;
            };
            scheme = next;
        }
        Ok(())
    }

    fn mode_of(scheme: ColorScheme) -> Mode {
        match scheme {
            ColorScheme::NoPreference => Mode::None,
            ColorScheme::PreferDark => Mode::Dark,
            ColorScheme::PreferLight => Mode::Light,
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod elsewhere {
    use iced::theme::Mode;
    use iced::{Subscription, system};

    pub async fn at_start() -> Mode {
        Mode::None
    }

    pub fn changes() -> Subscription<Mode> {
        system::theme_changes()
    }
}
