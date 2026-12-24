//! [`app`]: an iced application with the haiiro fonts, drawn at the user's text size and
//! contrast and following them while it runs ([`crate::access`]).

use iced::application::{ThemeFn, TitleFn};
use iced::{Element, Subscription, Task, window};

use crate::access::{self, Access};
use crate::fonts;

/// An application on the kit. It takes iced's builder calls; [`App::run`] runs it.
pub struct App<P: iced::Program>(iced::Application<P>);

/// Adds the haiiro fonts, the default face (IBM VGA at 16px), the theme and the accessibility
/// settings to an iced application.
pub fn app<P: iced::Program + 'static>(mut application: iced::Application<P>) -> App<P> {
    for font in fonts::files().fonts {
        application = application.font(font);
    }
    access::load();
    App(application.default_font(fonts::MONO))
}

impl<P: iced::Program + 'static> App<P> {
    /// [`iced::Application::subscription`].
    pub fn subscription(
        self,
        f: impl Fn(&P::State) -> Subscription<P::Message>,
    ) -> App<impl iced::Program<State = P::State, Message = P::Message, Theme = P::Theme>> {
        App(self.0.subscription(f))
    }

    /// [`iced::Application::title`].
    pub fn title(
        self,
        title: impl TitleFn<P::State>,
    ) -> App<impl iced::Program<State = P::State, Message = P::Message, Theme = P::Theme>> {
        App(self.0.title(title))
    }

    /// [`iced::Application::theme`].
    pub fn theme(
        self,
        f: impl ThemeFn<P::State, P::Theme>,
    ) -> App<impl iced::Program<State = P::State, Message = P::Message, Theme = P::Theme>> {
        App(self.0.theme(f))
    }

    /// [`iced::Application::style`].
    pub fn style(
        self,
        f: impl Fn(&P::State, &P::Theme) -> iced::theme::Style,
    ) -> App<impl iced::Program<State = P::State, Message = P::Message, Theme = P::Theme>> {
        App(self.0.style(f))
    }

    /// [`iced::Application::window`].
    pub fn window(self, window: window::Settings) -> Self {
        App(self.0.window(window))
    }

    /// Runs the application.
    pub fn run(self) -> iced::Result
    where
        P::Message: Clone + std::fmt::Debug,
        P::Theme: 'static,
        P::Renderer: 'static,
    {
        Ok(iced_winit::run(Live(self.0))?)
    }
}

/// The application's own messages, and the settings as they change.
#[derive(Clone, Debug)]
enum Message<M> {
    App(M),
    Access(Access),
}

/// The application with the settings applied around it.
struct Live<P>(P);

impl<P> iced::Program for Live<P>
where
    P: iced::Program,
    P::Message: 'static,
    P::Theme: 'static,
    P::Renderer: 'static,
{
    type State = P::State;
    type Message = Message<P::Message>;
    type Theme = P::Theme;
    type Renderer = P::Renderer;
    type Executor = P::Executor;

    fn name() -> &'static str {
        P::name()
    }

    fn settings(&self) -> iced::Settings {
        self.0.settings()
    }

    fn window(&self) -> Option<window::Settings> {
        let mut window = self.0.window()?;
        // iced_winit puts the text size on the first size, not on the smallest one.
        window.min_size = window.min_size.map(|s| s * access::scale());
        Some(window)
    }

    fn boot(&self) -> (Self::State, Task<Self::Message>) {
        let (state, task) = self.0.boot();
        (state, task.map(Message::App))
    }

    fn update(&self, state: &mut Self::State, message: Self::Message) -> Task<Self::Message> {
        match message {
            Message::App(message) => self.0.update(state, message).map(Message::App),
            // The scale factor and everything drawn are read again after any update.
            Message::Access(access) => {
                access::set(access);
                Task::none()
            }
        }
    }

    fn view<'a>(
        &self,
        state: &'a Self::State,
        window: window::Id,
    ) -> Element<'a, Self::Message, Self::Theme, Self::Renderer> {
        self.0.view(state, window).map(Message::App)
    }

    fn title(&self, state: &Self::State, window: window::Id) -> String {
        self.0.title(state, window)
    }

    fn subscription(&self, state: &Self::State) -> Subscription<Self::Message> {
        Subscription::batch([
            self.0.subscription(state).map(Message::App),
            access::watch().map(Message::Access),
        ])
    }

    fn theme(&self, state: &Self::State, window: window::Id) -> Option<Self::Theme> {
        self.0.theme(state, window)
    }

    fn style(&self, state: &Self::State, theme: &Self::Theme) -> iced::theme::Style {
        self.0.style(state, theme)
    }

    fn scale_factor(&self, state: &Self::State, window: window::Id) -> f32 {
        self.0.scale_factor(state, window) * access::scale()
    }
}
