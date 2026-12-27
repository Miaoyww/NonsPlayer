//! Resolves and watches the system default output endpoint.
//!
//! cpal 0.18.2 initializes COM as STA on Windows endpoint-notification threads, so its
//! default-device stream handle (`ActivateAudioInterfaceAsync`) fails permanently with
//! `RPC_E_CHANGED_MODE` in a process that also has an MTA thread. Default output therefore
//! resolves the endpoint itself and only uses cpal's specific-device activation path.

#[cfg(windows)]
mod platform {
    use std::sync::mpsc;
    use tokio::sync::mpsc as async_mpsc;

    use windows::Win32::Foundation::{E_FAIL, PROPERTYKEY, RPC_E_CHANGED_MODE};
    use windows::Win32::Media::Audio::{
        eConsole, eRender, EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient,
        IMMNotificationClient_Impl, MMDeviceEnumerator, DEVICE_STATE,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
        COINIT_MULTITHREADED,
    };

    use crate::model::AppResult;
    use crate::playback::player::Command;

    enum Signal {
        Changed,
        Stop,
    }

    /// Keeps the current thread in a multithreaded apartment for as long as it is alive.
    pub(crate) struct ComScope {
        owned: bool,
    }

    impl ComScope {
        pub(crate) fn initialize() -> Self {
            let result = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            if result.is_ok() {
                return Self { owned: true };
            }
            if result != RPC_E_CHANGED_MODE {
                let error = result.ok().unwrap_err();
                crate::infrastructure::diagnostics::warn("playback.audio.com_initialize", error);
            }
            Self { owned: false }
        }
    }

    impl Drop for ComScope {
        fn drop(&mut self) {
            if self.owned {
                unsafe { CoUninitialize() };
            }
        }
    }

    fn create_enumerator() -> windows::core::Result<IMMDeviceEnumerator> {
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
    }

    fn query_default_endpoint_id(
        enumerator: &IMMDeviceEnumerator,
    ) -> windows::core::Result<String> {
        unsafe {
            let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?;
            let id = device.GetId()?;
            let result = id.to_string().map_err(|error| {
                windows::core::Error::new(E_FAIL, format!("无效的音频设备标识：{error}"))
            });
            CoTaskMemFree(Some(id.0 as *const core::ffi::c_void));
            result
        }
    }

    pub(crate) fn default_output_device_id() -> AppResult<String> {
        let _com = ComScope::initialize();
        let enumerator = create_enumerator().map_err(|error| {
            crate::infrastructure::diagnostics::warn_error(
                "playback.audio.default_endpoint",
                &error,
            );
            format!("打开音频设备枚举器失败：{error}")
        })?;
        query_default_endpoint_id(&enumerator).map_err(|error| {
            crate::infrastructure::diagnostics::warn_error(
                "playback.audio.default_endpoint",
                &error,
            );
            "没有可用的音频输出设备".to_string()
        })
    }

    #[windows::core::implement(IMMNotificationClient)]
    struct EndpointNotification {
        signals: mpsc::Sender<Signal>,
    }

    impl IMMNotificationClient_Impl for EndpointNotification_Impl {
        fn OnDeviceStateChanged(
            &self,
            _device_id: &windows::core::PCWSTR,
            _new_state: DEVICE_STATE,
        ) -> windows::core::Result<()> {
            let _ = self.signals.send(Signal::Changed);
            Ok(())
        }

        fn OnDeviceAdded(&self, _device_id: &windows::core::PCWSTR) -> windows::core::Result<()> {
            Ok(())
        }

        fn OnDeviceRemoved(&self, _device_id: &windows::core::PCWSTR) -> windows::core::Result<()> {
            let _ = self.signals.send(Signal::Changed);
            Ok(())
        }

        fn OnDefaultDeviceChanged(
            &self,
            flow: EDataFlow,
            role: ERole,
            _default_device_id: &windows::core::PCWSTR,
        ) -> windows::core::Result<()> {
            if flow == eRender && role == eConsole {
                let _ = self.signals.send(Signal::Changed);
            }
            Ok(())
        }

        fn OnPropertyValueChanged(
            &self,
            _device_id: &windows::core::PCWSTR,
            _key: &PROPERTYKEY,
        ) -> windows::core::Result<()> {
            Ok(())
        }
    }

    pub(crate) struct OutputDeviceMonitor {
        stop: Option<mpsc::Sender<Signal>>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl OutputDeviceMonitor {
        pub(crate) fn start(commands: async_mpsc::Sender<Command>) -> Self {
            let (signals, receiver) = mpsc::channel::<Signal>();
            let callback_signals = signals.clone();
            match std::thread::Builder::new()
                .name("nons-audio-device".to_owned())
                .spawn(move || watch(callback_signals, receiver, commands))
            {
                Ok(thread) => Self {
                    stop: Some(signals),
                    thread: Some(thread),
                },
                Err(error) => {
                    crate::infrastructure::diagnostics::warn(
                        "playback.audio.device_monitor.spawn",
                        error,
                    );
                    Self {
                        stop: None,
                        thread: None,
                    }
                }
            }
        }
    }

    impl Drop for OutputDeviceMonitor {
        fn drop(&mut self) {
            if let Some(stop) = self.stop.take() {
                let _ = stop.send(Signal::Stop);
            }
            if let Some(thread) = self.thread.take() {
                let _ = thread.join().inspect_err(|error| {
                    let reason = error
                        .downcast_ref::<String>()
                        .map(String::as_str)
                        .or_else(|| error.downcast_ref::<&str>().copied())
                        .unwrap_or("audio device monitor panicked");
                    crate::infrastructure::diagnostics::warn(
                        "playback.audio.device_monitor.join",
                        reason,
                    );
                });
            }
        }
    }

    fn watch(
        signals: mpsc::Sender<Signal>,
        receiver: mpsc::Receiver<Signal>,
        commands: async_mpsc::Sender<Command>,
    ) {
        let _com = ComScope::initialize();
        let enumerator = match create_enumerator() {
            Ok(enumerator) => enumerator,
            Err(error) => {
                crate::infrastructure::diagnostics::warn_error(
                    "playback.audio.device_monitor.enumerator",
                    &error,
                );
                return;
            }
        };
        let client: IMMNotificationClient = EndpointNotification { signals }.into();
        if let Err(error) = unsafe { enumerator.RegisterEndpointNotificationCallback(&client) } {
            crate::infrastructure::diagnostics::warn_error(
                "playback.audio.device_monitor.register",
                &error,
            );
            return;
        }
        let mut current = query_default_endpoint_id(&enumerator).ok();
        while let Ok(signal) = receiver.recv() {
            if matches!(signal, Signal::Stop) {
                break;
            }
            let next = query_default_endpoint_id(&enumerator).ok();
            if next == current {
                continue;
            }
            current = next;
            if let Err(error) = commands.blocking_send(Command::DefaultDeviceChanged) {
                crate::infrastructure::diagnostics::warn(
                    "playback.audio.device_monitor.enqueue",
                    error,
                );
                break;
            }
        }
        if let Err(error) = unsafe { enumerator.UnregisterEndpointNotificationCallback(&client) } {
            crate::infrastructure::diagnostics::warn_error(
                "playback.audio.device_monitor.unregister",
                &error,
            );
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use tokio::sync::mpsc as async_mpsc;

    use crate::playback::player::Command;

    pub(crate) struct OutputDeviceMonitor;

    impl OutputDeviceMonitor {
        pub(crate) fn start(_commands: async_mpsc::Sender<Command>) -> Self {
            Self
        }
    }
}

#[cfg(not(windows))]
pub(crate) use platform::OutputDeviceMonitor;
#[cfg(windows)]
pub(crate) use platform::{default_output_device_id, ComScope, OutputDeviceMonitor};
