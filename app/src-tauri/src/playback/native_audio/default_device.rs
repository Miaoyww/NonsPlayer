//! Resolves and watches the system default output endpoint on Windows.
//!
//! cpal 0.18.2 initializes COM as STA on Windows endpoint-notification threads, so its
//! default-device stream handle (`ActivateAudioInterfaceAsync`) fails permanently with
//! `RPC_E_CHANGED_MODE` in a process that also has an MTA thread. Default output therefore
//! resolves the endpoint itself (preferring `eMultimedia` with fallback to `eConsole`) and only
//! uses cpal's specific-device activation path.

#[cfg(windows)]
mod platform {
    use windows::Win32::Foundation::{E_FAIL, PROPERTYKEY, RPC_E_CHANGED_MODE};
    use windows::Win32::Media::Audio::{
        eConsole, eMultimedia, eRender, EDataFlow, ERole, IMMDeviceEnumerator,
        IMMNotificationClient, IMMNotificationClient_Impl, MMDeviceEnumerator, DEVICE_STATE,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
        COINIT_MULTITHREADED,
    };

    use crate::model::AppResult;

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

    pub(crate) fn create_enumerator() -> windows::core::Result<IMMDeviceEnumerator> {
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
    }

    pub(crate) fn query_default_endpoint_id(
        enumerator: &IMMDeviceEnumerator,
    ) -> windows::core::Result<String> {
        unsafe {
            let device = enumerator
                .GetDefaultAudioEndpoint(eRender, eMultimedia)
                .or_else(|_| enumerator.GetDefaultAudioEndpoint(eRender, eConsole))?;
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
        on_change: Box<dyn Fn() + Send + Sync>,
    }

    impl IMMNotificationClient_Impl for EndpointNotification_Impl {
        fn OnDeviceStateChanged(
            &self,
            _device_id: &windows::core::PCWSTR,
            _new_state: DEVICE_STATE,
        ) -> windows::core::Result<()> {
            (self.on_change)();
            Ok(())
        }

        fn OnDeviceAdded(&self, _device_id: &windows::core::PCWSTR) -> windows::core::Result<()> {
            (self.on_change)();
            Ok(())
        }

        fn OnDeviceRemoved(&self, _device_id: &windows::core::PCWSTR) -> windows::core::Result<()> {
            (self.on_change)();
            Ok(())
        }

        fn OnDefaultDeviceChanged(
            &self,
            flow: EDataFlow,
            role: ERole,
            _default_device_id: &windows::core::PCWSTR,
        ) -> windows::core::Result<()> {
            if flow == eRender && (role == eMultimedia || role == eConsole) {
                (self.on_change)();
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

    /// Registers an endpoint notification callback on the calling thread's COM apartment.
    /// Must be created and dropped on a thread where COM is initialized (e.g. `nons-audio-output`).
    pub(crate) struct EndpointWatcher {
        enumerator: IMMDeviceEnumerator,
        client: IMMNotificationClient,
    }

    impl EndpointWatcher {
        pub(crate) fn register(on_change: impl Fn() + Send + Sync + 'static) -> Option<Self> {
            let enumerator = match create_enumerator() {
                Ok(enumerator) => enumerator,
                Err(error) => {
                    crate::infrastructure::diagnostics::warn_error(
                        "playback.audio.device_monitor.enumerator",
                        &error,
                    );
                    return None;
                }
            };
            let client: IMMNotificationClient = EndpointNotification {
                on_change: Box::new(on_change),
            }
            .into();
            if let Err(error) = unsafe { enumerator.RegisterEndpointNotificationCallback(&client) }
            {
                crate::infrastructure::diagnostics::warn_error(
                    "playback.audio.device_monitor.register",
                    &error,
                );
                return None;
            }
            Some(Self { enumerator, client })
        }
    }

    impl Drop for EndpointWatcher {
        fn drop(&mut self) {
            if let Err(error) = unsafe {
                self.enumerator
                    .UnregisterEndpointNotificationCallback(&self.client)
            } {
                crate::infrastructure::diagnostics::warn_error(
                    "playback.audio.device_monitor.unregister",
                    &error,
                );
            }
        }
    }
}

#[cfg(not(windows))]
mod platform {
    pub(crate) struct EndpointWatcher;

    impl EndpointWatcher {
        pub(crate) fn register(_on_change: impl Fn() + Send + Sync + 'static) -> Option<Self> {
            None
        }
    }
}

pub(crate) use platform::EndpointWatcher;
#[cfg(windows)]
pub(crate) use platform::{
    create_enumerator, default_output_device_id, query_default_endpoint_id, ComScope,
};
