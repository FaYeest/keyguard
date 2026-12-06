#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use iced::futures::channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use iced::window::raw_window_handle::RawWindowHandle;
use iced::{Element, Size, Subscription, Task, Theme};

use keyguard::backend::Win32Backend;
use keyguard::backend::hotplug::hotplug_subscription;
use keyguard::backend::raw_input::{
    RawInputGuard, attach_raw_input_to_hwnd, raw_input_subscription,
};
use keyguard::i18n::detect_windows_language;
use keyguard::icon::window_icon_rgba;
use keyguard::state::{AppState, Message, SideEffect};
use keyguard::storage::default_state_path;
use keyguard::theme::{detect_windows_dark_mode, keyguard_theme};
use keyguard::ui;

struct KeyGuardApp {
    state: AppState,
    raw_input_tx: Option<UnboundedSender<String>>,
    raw_input_rx: Arc<Mutex<Option<UnboundedReceiver<String>>>>,
    raw_input_guard: Option<RawInputGuard>,
}

enum RuntimeMessage {
    App(Message),
    MainWindowReady(Option<iced::window::Id>),
    WindowOpened(iced::window::Id),
    RawInputAttached(Result<RawInputGuard, String>),
    NoOp,
}

fn main() -> iced::Result {
    let (rgba, width, height) = window_icon_rgba();
    let icon = iced::window::icon::from_rgba(rgba, width, height).ok();

    let window_settings = iced::window::Settings {
        size: Size::new(780.0, 620.0),
        min_size: Some(Size::new(660.0, 500.0)),
        position: iced::window::Position::Centered,
        icon,
        exit_on_close_request: false,
        ..Default::default()
    };

    iced::application(boot, update, view)
        .title("KeyGuard")
        .theme(theme)
        .subscription(subscription)
        .window(window_settings)
        .centered()
        .exit_on_close_request(false)
        .run()
}

fn boot() -> (KeyGuardApp, Task<RuntimeMessage>) {
    let state = AppState::new(
        Arc::new(Win32Backend::new()),
        default_state_path(),
        detect_windows_language(),
        detect_windows_dark_mode(),
    );

    let (raw_tx, raw_rx) = mpsc::unbounded();
    let app = KeyGuardApp {
        state,
        raw_input_tx: Some(raw_tx),
        raw_input_rx: Arc::new(Mutex::new(Some(raw_rx))),
        raw_input_guard: None,
    };

    let attach_task = iced::window::oldest().map(RuntimeMessage::MainWindowReady);
    (app, attach_task)
}

fn theme(app: &KeyGuardApp) -> Theme {
    keyguard_theme(app.state.persisted.theme, app.state.system_dark)
}

fn view(app: &KeyGuardApp) -> Element<'_, RuntimeMessage> {
    ui::view(&app.state).map(RuntimeMessage::App)
}

fn update(app: &mut KeyGuardApp, message: RuntimeMessage) -> Task<RuntimeMessage> {
    match message {
        RuntimeMessage::App(app_msg) => match app.state.update(app_msg) {
            SideEffect::None => Task::none(),
            SideEffect::CloseWindow(window_id) => {
                app.raw_input_guard = None;
                app.raw_input_tx = None;
                iced::window::close(window_id)
            }
            SideEffect::CopyClipboard(text) => iced::clipboard::write(text),
            SideEffect::ExportDialog { format, content } => {
                Task::perform(ui::save_export_dialog(format, content), |outcome| match outcome {
                    Some(result) => RuntimeMessage::App(Message::ExportCompleted(result)),
                    None => RuntimeMessage::NoOp,
                })
            }
        },
        RuntimeMessage::MainWindowReady(Some(window_id))
        | RuntimeMessage::WindowOpened(window_id) => {
            if let Some(tx) = app.raw_input_tx.take() {
                return iced::window::run(window_id, move |window| {
                    attach_raw_input_for_window(window, tx)
                })
                .map(RuntimeMessage::RawInputAttached);
            }
            Task::none()
        }
        RuntimeMessage::MainWindowReady(None) => Task::none(),
        RuntimeMessage::RawInputAttached(result) => {
            if let Ok(guard) = result {
                app.raw_input_guard = Some(guard);
            }
            Task::none()
        }
        RuntimeMessage::NoOp => Task::none(),
    }
}

fn subscription(app: &KeyGuardApp) -> Subscription<RuntimeMessage> {
    let mut subscriptions = vec![
        iced::window::close_requests()
            .map(|window_id| RuntimeMessage::App(Message::CloseRequested(window_id))),
        hotplug_subscription().map(|_| RuntimeMessage::App(Message::HotplugDetected)),
        raw_input_subscription(Arc::clone(&app.raw_input_rx))
            .map(|instance_id| RuntimeMessage::App(Message::RawInputIdentified(instance_id))),
    ];

    if app.raw_input_tx.is_some() {
        subscriptions.push(iced::window::open_events().map(RuntimeMessage::WindowOpened));
    }

    if app.state.countdown.is_some() || app.state.pulsed_device.is_some() {
        subscriptions.push(
            iced::time::every(Duration::from_secs(1))
                .map(|_| RuntimeMessage::App(Message::TickSecond)),
        );
    }

    Subscription::batch(subscriptions)
}

fn attach_raw_input_for_window(
    window: &dyn iced::window::Window,
    tx: UnboundedSender<String>,
) -> Result<RawInputGuard, String> {
    let handle = window
        .window_handle()
        .map_err(|err| format!("failed to query window handle: {err}"))?;

    match handle.as_raw() {
        RawWindowHandle::Win32(win32) => attach_raw_input_to_hwnd(win32.hwnd.get(), tx),
        _ => Err("Raw Input keyboard identification requires a Win32 HWND".to_string()),
    }
}
