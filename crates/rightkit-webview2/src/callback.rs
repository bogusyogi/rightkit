use windows::{
    core::{implement, IUnknown, Interface, Ref, BOOL, HRESULT, PCWSTR},
    Win32::System::Com::IStream,
};

use crate::{pwstr::string_from_pcwstr, Microsoft::Web::WebView2::Win32::*};

/// Replaces upstream's `#[completed_callback]` attribute (`webview2-com-macros` 0.8.1). The names the
/// proc macro derived from the struct name are passed in, because `macro_rules!` cannot join identifiers.
macro_rules! completed_callback {
    (
        $name:ident, $name_impl:ident, $closure:ident, $interface:ident, $interface_impl:ident,
        $arg_1:ty, $arg_2:ty
    ) => {
        type $closure = CompletedClosure<$arg_1, $arg_2>;

        completed_callback!(@common $name, $closure, $interface, $interface_impl, (arg_1, arg_2));

        #[allow(non_snake_case)]
        impl $interface_impl for $name_impl {
            fn Invoke<'a>(
                &self,
                arg_1: <$arg_1 as InvokeArg<'a>>::Input,
                arg_2: <$arg_2 as InvokeArg<'a>>::Input,
            ) -> ::windows::core::Result<()> {
                match unsafe { (*self.0.get()).take() } {
                    Some(completed) => completed(
                        <$arg_1 as InvokeArg<'a>>::convert(arg_1),
                        <$arg_2 as InvokeArg<'a>>::convert(arg_2),
                    ),
                    None => Ok(()),
                }
            }
        }
    };
    (
        $name:ident, $name_impl:ident, $closure:ident, $interface:ident, $interface_impl:ident,
        $arg_1:ty
    ) => {
        type $closure =
            Box<dyn FnOnce(<$arg_1 as ClosureArg>::Output) -> ::windows::core::Result<()>>;

        completed_callback!(@common $name, $closure, $interface, $interface_impl, (arg_1));

        #[allow(non_snake_case)]
        impl $interface_impl for $name_impl {
            fn Invoke<'a>(
                &self,
                arg_1: <$arg_1 as InvokeArg<'a>>::Input,
            ) -> ::windows::core::Result<()> {
                match unsafe { (*self.0.get()).take() } {
                    Some(completed) => completed(<$arg_1 as InvokeArg<'a>>::convert(arg_1)),
                    None => Ok(()),
                }
            }
        }
    };
    (@common $name:ident, $closure:ident, $interface:ident, $interface_impl:ident, ($($arg:ident),+)) => {
        #[doc = concat!("Implementation of [`", stringify!($interface_impl), "`].")]
        #[implement($interface)]
        pub struct $name(::std::cell::UnsafeCell<Option<$closure>>);

        impl $name {
            pub fn create(closure: $closure) -> $interface {
                Self(Some(closure).into()).into()
            }

            pub fn wait_for_async_operation(
                closure: Box<dyn FnOnce($interface) -> crate::Result<()>>,
                completed: $closure,
            ) -> crate::Result<()> {
                let (tx, rx) = ::std::sync::mpsc::channel();
                let completed: $closure =
                    Box::new(move |$($arg),+| -> ::windows::core::Result<()> {
                        let result = completed($($arg),+).map_err(crate::Error::WindowsError);
                        tx.send(result).expect("send over mpsc channel");
                        Ok(())
                    });
                let callback = Self::create(completed);

                closure(callback)?;
                crate::wait_with_pump(rx)?
            }
        }
    };
}

/// Replaces upstream's `#[event_callback]` attribute, as [`completed_callback`] above.
macro_rules! event_callback {
    (
        $name:ident, $name_impl:ident, $closure:ident, $interface:ident, $interface_impl:ident,
        $arg_1:ty, $arg_2:ty
    ) => {
        type $closure = EventClosure<$arg_1, $arg_2>;

        #[doc = concat!("Implementation of [`", stringify!($interface_impl), "`].")]
        #[implement($interface)]
        pub struct $name(::std::cell::UnsafeCell<$closure>);

        impl $name {
            pub fn create(closure: $closure) -> $interface {
                Self(closure.into()).into()
            }
        }

        #[allow(non_snake_case)]
        impl $interface_impl for $name_impl {
            fn Invoke<'a>(
                &self,
                arg_1: <$arg_1 as InvokeArg<'a>>::Input,
                arg_2: <$arg_2 as InvokeArg<'a>>::Input,
            ) -> ::windows::core::Result<()> {
                unsafe {
                    (*self.0.get())(
                        <$arg_1 as InvokeArg<'a>>::convert(arg_1),
                        <$arg_2 as InvokeArg<'a>>::convert(arg_2),
                    )
                }
            }
        }
    };
}

pub trait ClosureArg {
    type Output: Sized;
}

pub trait InvokeArg<'a> {
    type Input: 'a;

    fn convert(input: Self::Input) -> <Self as ClosureArg>::Output
    where
        Self: ClosureArg;
}

impl ClosureArg for HRESULT {
    type Output = windows::core::Result<()>;
}

impl InvokeArg<'_> for HRESULT {
    type Input = Self;

    fn convert(input: HRESULT) -> windows::core::Result<()> {
        input.ok()
    }
}

impl ClosureArg for BOOL {
    type Output = bool;
}

impl InvokeArg<'_> for BOOL {
    type Input = Self;

    fn convert(input: BOOL) -> bool {
        input.as_bool()
    }
}

impl ClosureArg for PCWSTR {
    type Output = String;
}

impl<'a> InvokeArg<'a> for PCWSTR {
    type Input = &'a Self;

    fn convert(input: &PCWSTR) -> String {
        string_from_pcwstr(input)
    }
}

impl<I: Interface> ClosureArg for Option<I> {
    type Output = Self;
}

impl<'a, I: 'a + Interface + Clone> InvokeArg<'a> for Option<I> {
    type Input = Ref<'a, I>;

    fn convert(input: Ref<'a, I>) -> <Self as ClosureArg>::Output {
        input.cloned()
    }
}

/// Generic closure signature for [`completed_callback`].
pub type CompletedClosure<Arg1, Arg2> = Box<
    dyn FnOnce(
        <Arg1 as ClosureArg>::Output,
        <Arg2 as ClosureArg>::Output,
    ) -> ::windows::core::Result<()>,
>;

/// Generic closure signature for [`event_callback`].
pub type EventClosure<Arg1, Arg2> = Box<
    dyn FnMut(
        <Arg1 as ClosureArg>::Output,
        <Arg2 as ClosureArg>::Output,
    ) -> windows::core::Result<()>,
>;

event_callback!(
    IsDefaultDownloadDialogOpenChangedEventHandler,
    IsDefaultDownloadDialogOpenChangedEventHandler_Impl,
    IsDefaultDownloadDialogOpenChangedEventHandlerClosure,
    ICoreWebView2IsDefaultDownloadDialogOpenChangedEventHandler,
    ICoreWebView2IsDefaultDownloadDialogOpenChangedEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<IUnknown>
);

event_callback!(
    IsDocumentPlayingAudioChangedEventHandler,
    IsDocumentPlayingAudioChangedEventHandler_Impl,
    IsDocumentPlayingAudioChangedEventHandlerClosure,
    ICoreWebView2IsDocumentPlayingAudioChangedEventHandler,
    ICoreWebView2IsDocumentPlayingAudioChangedEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<IUnknown>
);

event_callback!(
    IsMutedChangedEventHandler,
    IsMutedChangedEventHandler_Impl,
    IsMutedChangedEventHandlerClosure,
    ICoreWebView2IsMutedChangedEventHandler,
    ICoreWebView2IsMutedChangedEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<IUnknown>
);

completed_callback!(
    CreateCoreWebView2EnvironmentCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler_Impl,
    CreateCoreWebView2EnvironmentCompletedHandlerClosure,
    ICoreWebView2CreateCoreWebView2EnvironmentCompletedHandler,
    ICoreWebView2CreateCoreWebView2EnvironmentCompletedHandler_Impl,
    HRESULT,
    Option<ICoreWebView2Environment>
);

completed_callback!(
    CreateCoreWebView2ControllerCompletedHandler,
    CreateCoreWebView2ControllerCompletedHandler_Impl,
    CreateCoreWebView2ControllerCompletedHandlerClosure,
    ICoreWebView2CreateCoreWebView2ControllerCompletedHandler,
    ICoreWebView2CreateCoreWebView2ControllerCompletedHandler_Impl,
    HRESULT,
    Option<ICoreWebView2Controller>
);

event_callback!(
    NewBrowserVersionAvailableEventHandler,
    NewBrowserVersionAvailableEventHandler_Impl,
    NewBrowserVersionAvailableEventHandlerClosure,
    ICoreWebView2NewBrowserVersionAvailableEventHandler,
    ICoreWebView2NewBrowserVersionAvailableEventHandler_Impl,
    Option<ICoreWebView2Environment>,
    Option<IUnknown>
);

completed_callback!(
    CreateCoreWebView2CompositionControllerCompletedHandler,
    CreateCoreWebView2CompositionControllerCompletedHandler_Impl,
    CreateCoreWebView2CompositionControllerCompletedHandlerClosure,
    ICoreWebView2CreateCoreWebView2CompositionControllerCompletedHandler,
    ICoreWebView2CreateCoreWebView2CompositionControllerCompletedHandler_Impl,
    HRESULT,
    Option<ICoreWebView2CompositionController>
);

event_callback!(
    CursorChangedEventHandler,
    CursorChangedEventHandler_Impl,
    CursorChangedEventHandlerClosure,
    ICoreWebView2CursorChangedEventHandler,
    ICoreWebView2CursorChangedEventHandler_Impl,
    Option<ICoreWebView2CompositionController>,
    Option<IUnknown>
);

event_callback!(
    ZoomFactorChangedEventHandler,
    ZoomFactorChangedEventHandler_Impl,
    ZoomFactorChangedEventHandlerClosure,
    ICoreWebView2ZoomFactorChangedEventHandler,
    ICoreWebView2ZoomFactorChangedEventHandler_Impl,
    Option<ICoreWebView2Controller>,
    Option<IUnknown>
);

event_callback!(
    MoveFocusRequestedEventHandler,
    MoveFocusRequestedEventHandler_Impl,
    MoveFocusRequestedEventHandlerClosure,
    ICoreWebView2MoveFocusRequestedEventHandler,
    ICoreWebView2MoveFocusRequestedEventHandler_Impl,
    Option<ICoreWebView2Controller>,
    Option<ICoreWebView2MoveFocusRequestedEventArgs>
);

event_callback!(
    FocusChangedEventHandler,
    FocusChangedEventHandler_Impl,
    FocusChangedEventHandlerClosure,
    ICoreWebView2FocusChangedEventHandler,
    ICoreWebView2FocusChangedEventHandler_Impl,
    Option<ICoreWebView2Controller>,
    Option<IUnknown>
);

event_callback!(
    AcceleratorKeyPressedEventHandler,
    AcceleratorKeyPressedEventHandler_Impl,
    AcceleratorKeyPressedEventHandlerClosure,
    ICoreWebView2AcceleratorKeyPressedEventHandler,
    ICoreWebView2AcceleratorKeyPressedEventHandler_Impl,
    Option<ICoreWebView2Controller>,
    Option<ICoreWebView2AcceleratorKeyPressedEventArgs>
);

event_callback!(
    ProcessInfosChangedEventHandler,
    ProcessInfosChangedEventHandler_Impl,
    ProcessInfosChangedEventHandlerClosure,
    ICoreWebView2ProcessInfosChangedEventHandler,
    ICoreWebView2ProcessInfosChangedEventHandler_Impl,
    Option<ICoreWebView2Environment>,
    Option<IUnknown>
);

event_callback!(
    RasterizationScaleChangedEventHandler,
    RasterizationScaleChangedEventHandler_Impl,
    RasterizationScaleChangedEventHandlerClosure,
    ICoreWebView2RasterizationScaleChangedEventHandler,
    ICoreWebView2RasterizationScaleChangedEventHandler_Impl,
    Option<ICoreWebView2Controller>,
    Option<IUnknown>
);

event_callback!(
    NavigationStartingEventHandler,
    NavigationStartingEventHandler_Impl,
    NavigationStartingEventHandlerClosure,
    ICoreWebView2NavigationStartingEventHandler,
    ICoreWebView2NavigationStartingEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<ICoreWebView2NavigationStartingEventArgs>
);

event_callback!(
    ContentLoadingEventHandler,
    ContentLoadingEventHandler_Impl,
    ContentLoadingEventHandlerClosure,
    ICoreWebView2ContentLoadingEventHandler,
    ICoreWebView2ContentLoadingEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<ICoreWebView2ContentLoadingEventArgs>
);

event_callback!(
    SourceChangedEventHandler,
    SourceChangedEventHandler_Impl,
    SourceChangedEventHandlerClosure,
    ICoreWebView2SourceChangedEventHandler,
    ICoreWebView2SourceChangedEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<ICoreWebView2SourceChangedEventArgs>
);

event_callback!(
    DOMContentLoadedEventHandler,
    DOMContentLoadedEventHandler_Impl,
    DOMContentLoadedEventHandlerClosure,
    ICoreWebView2DOMContentLoadedEventHandler,
    ICoreWebView2DOMContentLoadedEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<ICoreWebView2DOMContentLoadedEventArgs>
);

event_callback!(
    HistoryChangedEventHandler,
    HistoryChangedEventHandler_Impl,
    HistoryChangedEventHandlerClosure,
    ICoreWebView2HistoryChangedEventHandler,
    ICoreWebView2HistoryChangedEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<IUnknown>
);

event_callback!(
    NavigationCompletedEventHandler,
    NavigationCompletedEventHandler_Impl,
    NavigationCompletedEventHandlerClosure,
    ICoreWebView2NavigationCompletedEventHandler,
    ICoreWebView2NavigationCompletedEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<ICoreWebView2NavigationCompletedEventArgs>
);

event_callback!(
    ScriptDialogOpeningEventHandler,
    ScriptDialogOpeningEventHandler_Impl,
    ScriptDialogOpeningEventHandlerClosure,
    ICoreWebView2ScriptDialogOpeningEventHandler,
    ICoreWebView2ScriptDialogOpeningEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<ICoreWebView2ScriptDialogOpeningEventArgs>
);

event_callback!(
    PermissionRequestedEventHandler,
    PermissionRequestedEventHandler_Impl,
    PermissionRequestedEventHandlerClosure,
    ICoreWebView2PermissionRequestedEventHandler,
    ICoreWebView2PermissionRequestedEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<ICoreWebView2PermissionRequestedEventArgs>
);

completed_callback!(
    GetNonDefaultPermissionSettingsCompletedHandler,
    GetNonDefaultPermissionSettingsCompletedHandler_Impl,
    GetNonDefaultPermissionSettingsCompletedHandlerClosure,
    ICoreWebView2GetNonDefaultPermissionSettingsCompletedHandler,
    ICoreWebView2GetNonDefaultPermissionSettingsCompletedHandler_Impl,
    HRESULT,
    Option<ICoreWebView2PermissionSettingCollectionView>
);

completed_callback!(
    SetPermissionStateCompletedHandler,
    SetPermissionStateCompletedHandler_Impl,
    SetPermissionStateCompletedHandlerClosure,
    ICoreWebView2SetPermissionStateCompletedHandler,
    ICoreWebView2SetPermissionStateCompletedHandler_Impl,
    HRESULT
);

event_callback!(
    ProcessFailedEventHandler,
    ProcessFailedEventHandler_Impl,
    ProcessFailedEventHandlerClosure,
    ICoreWebView2ProcessFailedEventHandler,
    ICoreWebView2ProcessFailedEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<ICoreWebView2ProcessFailedEventArgs>
);

impl ClosureArg for COREWEBVIEW2_PRINT_STATUS {
    type Output = Self;
}

impl InvokeArg<'_> for COREWEBVIEW2_PRINT_STATUS {
    type Input = Self;

    fn convert(input: Self) -> Self {
        input
    }
}

completed_callback!(
    PrintCompletedHandler,
    PrintCompletedHandler_Impl,
    PrintCompletedHandlerClosure,
    ICoreWebView2PrintCompletedHandler,
    ICoreWebView2PrintCompletedHandler_Impl,
    HRESULT,
    COREWEBVIEW2_PRINT_STATUS
);

completed_callback!(
    PrintToPdfCompletedHandler,
    PrintToPdfCompletedHandler_Impl,
    PrintToPdfCompletedHandlerClosure,
    ICoreWebView2PrintToPdfCompletedHandler,
    ICoreWebView2PrintToPdfCompletedHandler_Impl,
    HRESULT,
    BOOL
);

completed_callback!(
    PrintToPdfStreamCompletedHandler,
    PrintToPdfStreamCompletedHandler_Impl,
    PrintToPdfStreamCompletedHandlerClosure,
    ICoreWebView2PrintToPdfStreamCompletedHandler,
    ICoreWebView2PrintToPdfStreamCompletedHandler_Impl,
    HRESULT,
    Option<IStream>
);

completed_callback!(
    AddScriptToExecuteOnDocumentCreatedCompletedHandler,
    AddScriptToExecuteOnDocumentCreatedCompletedHandler_Impl,
    AddScriptToExecuteOnDocumentCreatedCompletedHandlerClosure,
    ICoreWebView2AddScriptToExecuteOnDocumentCreatedCompletedHandler,
    ICoreWebView2AddScriptToExecuteOnDocumentCreatedCompletedHandler_Impl,
    HRESULT,
    PCWSTR
);

completed_callback!(
    ExecuteScriptCompletedHandler,
    ExecuteScriptCompletedHandler_Impl,
    ExecuteScriptCompletedHandlerClosure,
    ICoreWebView2ExecuteScriptCompletedHandler,
    ICoreWebView2ExecuteScriptCompletedHandler_Impl,
    HRESULT,
    PCWSTR
);

completed_callback!(
    CapturePreviewCompletedHandler,
    CapturePreviewCompletedHandler_Impl,
    CapturePreviewCompletedHandlerClosure,
    ICoreWebView2CapturePreviewCompletedHandler,
    ICoreWebView2CapturePreviewCompletedHandler_Impl,
    HRESULT
);

event_callback!(
    WebMessageReceivedEventHandler,
    WebMessageReceivedEventHandler_Impl,
    WebMessageReceivedEventHandlerClosure,
    ICoreWebView2WebMessageReceivedEventHandler,
    ICoreWebView2WebMessageReceivedEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<ICoreWebView2WebMessageReceivedEventArgs>
);

completed_callback!(
    CallDevToolsProtocolMethodCompletedHandler,
    CallDevToolsProtocolMethodCompletedHandler_Impl,
    CallDevToolsProtocolMethodCompletedHandlerClosure,
    ICoreWebView2CallDevToolsProtocolMethodCompletedHandler,
    ICoreWebView2CallDevToolsProtocolMethodCompletedHandler_Impl,
    HRESULT,
    PCWSTR
);

event_callback!(
    NewWindowRequestedEventHandler,
    NewWindowRequestedEventHandler_Impl,
    NewWindowRequestedEventHandlerClosure,
    ICoreWebView2NewWindowRequestedEventHandler,
    ICoreWebView2NewWindowRequestedEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<ICoreWebView2NewWindowRequestedEventArgs>
);

event_callback!(
    DocumentTitleChangedEventHandler,
    DocumentTitleChangedEventHandler_Impl,
    DocumentTitleChangedEventHandlerClosure,
    ICoreWebView2DocumentTitleChangedEventHandler,
    ICoreWebView2DocumentTitleChangedEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<IUnknown>
);

event_callback!(
    ContainsFullScreenElementChangedEventHandler,
    ContainsFullScreenElementChangedEventHandler_Impl,
    ContainsFullScreenElementChangedEventHandlerClosure,
    ICoreWebView2ContainsFullScreenElementChangedEventHandler,
    ICoreWebView2ContainsFullScreenElementChangedEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<IUnknown>
);

event_callback!(
    WebResourceRequestedEventHandler,
    WebResourceRequestedEventHandler_Impl,
    WebResourceRequestedEventHandlerClosure,
    ICoreWebView2WebResourceRequestedEventHandler,
    ICoreWebView2WebResourceRequestedEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<ICoreWebView2WebResourceRequestedEventArgs>
);

event_callback!(
    WebResourceResponseReceivedEventHandler,
    WebResourceResponseReceivedEventHandler_Impl,
    WebResourceResponseReceivedEventHandlerClosure,
    ICoreWebView2WebResourceResponseReceivedEventHandler,
    ICoreWebView2WebResourceResponseReceivedEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<ICoreWebView2WebResourceResponseReceivedEventArgs>
);

completed_callback!(
    WebResourceResponseViewGetContentCompletedHandler,
    WebResourceResponseViewGetContentCompletedHandler_Impl,
    WebResourceResponseViewGetContentCompletedHandlerClosure,
    ICoreWebView2WebResourceResponseViewGetContentCompletedHandler,
    ICoreWebView2WebResourceResponseViewGetContentCompletedHandler_Impl,
    HRESULT,
    Option<IStream>
);

event_callback!(
    WindowCloseRequestedEventHandler,
    WindowCloseRequestedEventHandler_Impl,
    WindowCloseRequestedEventHandlerClosure,
    ICoreWebView2WindowCloseRequestedEventHandler,
    ICoreWebView2WindowCloseRequestedEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<IUnknown>
);

event_callback!(
    DownloadStartingEventHandler,
    DownloadStartingEventHandler_Impl,
    DownloadStartingEventHandlerClosure,
    ICoreWebView2DownloadStartingEventHandler,
    ICoreWebView2DownloadStartingEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<ICoreWebView2DownloadStartingEventArgs>
);

event_callback!(
    BytesReceivedChangedEventHandler,
    BytesReceivedChangedEventHandler_Impl,
    BytesReceivedChangedEventHandlerClosure,
    ICoreWebView2BytesReceivedChangedEventHandler,
    ICoreWebView2BytesReceivedChangedEventHandler_Impl,
    Option<ICoreWebView2DownloadOperation>,
    Option<IUnknown>
);

event_callback!(
    BrowserProcessExitedEventHandler,
    BrowserProcessExitedEventHandler_Impl,
    BrowserProcessExitedEventHandlerClosure,
    ICoreWebView2BrowserProcessExitedEventHandler,
    ICoreWebView2BrowserProcessExitedEventHandler_Impl,
    Option<ICoreWebView2Environment>,
    Option<ICoreWebView2BrowserProcessExitedEventArgs>
);

event_callback!(
    EstimatedEndTimeChangedEventHandler,
    EstimatedEndTimeChangedEventHandler_Impl,
    EstimatedEndTimeChangedEventHandlerClosure,
    ICoreWebView2EstimatedEndTimeChangedEventHandler,
    ICoreWebView2EstimatedEndTimeChangedEventHandler_Impl,
    Option<ICoreWebView2DownloadOperation>,
    Option<IUnknown>
);

event_callback!(
    StateChangedEventHandler,
    StateChangedEventHandler_Impl,
    StateChangedEventHandlerClosure,
    ICoreWebView2StateChangedEventHandler,
    ICoreWebView2StateChangedEventHandler_Impl,
    Option<ICoreWebView2DownloadOperation>,
    Option<IUnknown>
);

event_callback!(
    DevToolsProtocolEventReceivedEventHandler,
    DevToolsProtocolEventReceivedEventHandler_Impl,
    DevToolsProtocolEventReceivedEventHandlerClosure,
    ICoreWebView2DevToolsProtocolEventReceivedEventHandler,
    ICoreWebView2DevToolsProtocolEventReceivedEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<ICoreWebView2DevToolsProtocolEventReceivedEventArgs>
);

event_callback!(
    FrameContentLoadingEventHandler,
    FrameContentLoadingEventHandler_Impl,
    FrameContentLoadingEventHandlerClosure,
    ICoreWebView2FrameContentLoadingEventHandler,
    ICoreWebView2FrameContentLoadingEventHandler_Impl,
    Option<ICoreWebView2Frame>,
    Option<ICoreWebView2ContentLoadingEventArgs>
);

event_callback!(
    FrameCreatedEventHandler,
    FrameCreatedEventHandler_Impl,
    FrameCreatedEventHandlerClosure,
    ICoreWebView2FrameCreatedEventHandler,
    ICoreWebView2FrameCreatedEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<ICoreWebView2FrameCreatedEventArgs>
);

event_callback!(
    FrameDOMContentLoadedEventHandler,
    FrameDOMContentLoadedEventHandler_Impl,
    FrameDOMContentLoadedEventHandlerClosure,
    ICoreWebView2FrameDOMContentLoadedEventHandler,
    ICoreWebView2FrameDOMContentLoadedEventHandler_Impl,
    Option<ICoreWebView2Frame>,
    Option<ICoreWebView2DOMContentLoadedEventArgs>
);

event_callback!(
    FrameDestroyedEventHandler,
    FrameDestroyedEventHandler_Impl,
    FrameDestroyedEventHandlerClosure,
    ICoreWebView2FrameDestroyedEventHandler,
    ICoreWebView2FrameDestroyedEventHandler_Impl,
    Option<ICoreWebView2Frame>,
    Option<IUnknown>
);

event_callback!(
    FrameNameChangedEventHandler,
    FrameNameChangedEventHandler_Impl,
    FrameNameChangedEventHandlerClosure,
    ICoreWebView2FrameNameChangedEventHandler,
    ICoreWebView2FrameNameChangedEventHandler_Impl,
    Option<ICoreWebView2Frame>,
    Option<IUnknown>
);

event_callback!(
    ClientCertificateRequestedEventHandler,
    ClientCertificateRequestedEventHandler_Impl,
    ClientCertificateRequestedEventHandlerClosure,
    ICoreWebView2ClientCertificateRequestedEventHandler,
    ICoreWebView2ClientCertificateRequestedEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<ICoreWebView2ClientCertificateRequestedEventArgs>
);

completed_callback!(
    FrameNavigationCompletedEventHandler,
    FrameNavigationCompletedEventHandler_Impl,
    FrameNavigationCompletedEventHandlerClosure,
    ICoreWebView2FrameNavigationCompletedEventHandler,
    ICoreWebView2FrameNavigationCompletedEventHandler_Impl,
    Option<ICoreWebView2Frame>,
    Option<ICoreWebView2NavigationCompletedEventArgs>
);

event_callback!(
    FrameNavigationStartingEventHandler,
    FrameNavigationStartingEventHandler_Impl,
    FrameNavigationStartingEventHandlerClosure,
    ICoreWebView2FrameNavigationStartingEventHandler,
    ICoreWebView2FrameNavigationStartingEventHandler_Impl,
    Option<ICoreWebView2Frame>,
    Option<ICoreWebView2NavigationStartingEventArgs>
);

event_callback!(
    FrameWebMessageReceivedEventHandler,
    FrameWebMessageReceivedEventHandler_Impl,
    FrameWebMessageReceivedEventHandlerClosure,
    ICoreWebView2FrameWebMessageReceivedEventHandler,
    ICoreWebView2FrameWebMessageReceivedEventHandler_Impl,
    Option<ICoreWebView2Frame>,
    Option<ICoreWebView2WebMessageReceivedEventArgs>
);

completed_callback!(
    GetCookiesCompletedHandler,
    GetCookiesCompletedHandler_Impl,
    GetCookiesCompletedHandlerClosure,
    ICoreWebView2GetCookiesCompletedHandler,
    ICoreWebView2GetCookiesCompletedHandler_Impl,
    HRESULT,
    Option<ICoreWebView2CookieList>
);

completed_callback!(
    TrySuspendCompletedHandler,
    TrySuspendCompletedHandler_Impl,
    TrySuspendCompletedHandlerClosure,
    ICoreWebView2TrySuspendCompletedHandler,
    ICoreWebView2TrySuspendCompletedHandler_Impl,
    HRESULT,
    BOOL
);

event_callback!(
    BasicAuthenticationRequestedEventHandler,
    BasicAuthenticationRequestedEventHandler_Impl,
    BasicAuthenticationRequestedEventHandlerClosure,
    ICoreWebView2BasicAuthenticationRequestedEventHandler,
    ICoreWebView2BasicAuthenticationRequestedEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<ICoreWebView2BasicAuthenticationRequestedEventArgs>
);

event_callback!(
    ContextMenuRequestedEventHandler,
    ContextMenuRequestedEventHandler_Impl,
    ContextMenuRequestedEventHandlerClosure,
    ICoreWebView2ContextMenuRequestedEventHandler,
    ICoreWebView2ContextMenuRequestedEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<ICoreWebView2ContextMenuRequestedEventArgs>
);

event_callback!(
    CustomItemSelectedEventHandler,
    CustomItemSelectedEventHandler_Impl,
    CustomItemSelectedEventHandlerClosure,
    ICoreWebView2CustomItemSelectedEventHandler,
    ICoreWebView2CustomItemSelectedEventHandler_Impl,
    Option<ICoreWebView2ContextMenuItem>,
    Option<IUnknown>
);

event_callback!(
    FramePermissionRequestedEventHandler,
    FramePermissionRequestedEventHandler_Impl,
    FramePermissionRequestedEventHandlerClosure,
    ICoreWebView2FramePermissionRequestedEventHandler,
    ICoreWebView2FramePermissionRequestedEventHandler_Impl,
    Option<ICoreWebView2Frame>,
    Option<ICoreWebView2PermissionRequestedEventArgs2>
);

event_callback!(
    StatusBarTextChangedEventHandler,
    StatusBarTextChangedEventHandler_Impl,
    StatusBarTextChangedEventHandlerClosure,
    ICoreWebView2StatusBarTextChangedEventHandler,
    ICoreWebView2StatusBarTextChangedEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<IUnknown>
);

completed_callback!(
    ClearBrowsingDataCompletedHandler,
    ClearBrowsingDataCompletedHandler_Impl,
    ClearBrowsingDataCompletedHandlerClosure,
    ICoreWebView2ClearBrowsingDataCompletedHandler,
    ICoreWebView2ClearBrowsingDataCompletedHandler_Impl,
    HRESULT
);

completed_callback!(
    ClearServerCertificateErrorActionsCompletedHandler,
    ClearServerCertificateErrorActionsCompletedHandler_Impl,
    ClearServerCertificateErrorActionsCompletedHandlerClosure,
    ICoreWebView2ClearServerCertificateErrorActionsCompletedHandler,
    ICoreWebView2ClearServerCertificateErrorActionsCompletedHandler_Impl,
    HRESULT
);

event_callback!(
    ServerCertificateErrorDetectedEventHandler,
    ServerCertificateErrorDetectedEventHandler_Impl,
    ServerCertificateErrorDetectedEventHandlerClosure,
    ICoreWebView2ServerCertificateErrorDetectedEventHandler,
    ICoreWebView2ServerCertificateErrorDetectedEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<ICoreWebView2ServerCertificateErrorDetectedEventArgs>
);

event_callback!(
    FaviconChangedEventHandler,
    FaviconChangedEventHandler_Impl,
    FaviconChangedEventHandlerClosure,
    ICoreWebView2FaviconChangedEventHandler,
    ICoreWebView2FaviconChangedEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<IUnknown>
);

completed_callback!(
    GetFaviconCompletedHandler,
    GetFaviconCompletedHandler_Impl,
    GetFaviconCompletedHandlerClosure,
    ICoreWebView2GetFaviconCompletedHandler,
    ICoreWebView2GetFaviconCompletedHandler_Impl,
    HRESULT,
    Option<IStream>
);

event_callback!(
    LaunchingExternalUriSchemeEventHandler,
    LaunchingExternalUriSchemeEventHandler_Impl,
    LaunchingExternalUriSchemeEventHandlerClosure,
    ICoreWebView2LaunchingExternalUriSchemeEventHandler,
    ICoreWebView2LaunchingExternalUriSchemeEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<ICoreWebView2LaunchingExternalUriSchemeEventArgs>
);

completed_callback!(
    BrowserExtensionEnableCompletedHandler,
    BrowserExtensionEnableCompletedHandler_Impl,
    BrowserExtensionEnableCompletedHandlerClosure,
    ICoreWebView2BrowserExtensionEnableCompletedHandler,
    ICoreWebView2BrowserExtensionEnableCompletedHandler_Impl,
    HRESULT
);

completed_callback!(
    BrowserExtensionRemoveCompletedHandler,
    BrowserExtensionRemoveCompletedHandler_Impl,
    BrowserExtensionRemoveCompletedHandlerClosure,
    ICoreWebView2BrowserExtensionRemoveCompletedHandler,
    ICoreWebView2BrowserExtensionRemoveCompletedHandler_Impl,
    HRESULT
);

completed_callback!(
    ExecuteScriptWithResultCompletedHandler,
    ExecuteScriptWithResultCompletedHandler_Impl,
    ExecuteScriptWithResultCompletedHandlerClosure,
    ICoreWebView2ExecuteScriptWithResultCompletedHandler,
    ICoreWebView2ExecuteScriptWithResultCompletedHandler_Impl,
    HRESULT,
    Option<ICoreWebView2ExecuteScriptResult>
);

completed_callback!(
    GetProcessExtendedInfosCompletedHandler,
    GetProcessExtendedInfosCompletedHandler_Impl,
    GetProcessExtendedInfosCompletedHandlerClosure,
    ICoreWebView2GetProcessExtendedInfosCompletedHandler,
    ICoreWebView2GetProcessExtendedInfosCompletedHandler_Impl,
    HRESULT,
    Option<ICoreWebView2ProcessExtendedInfoCollection>
);

completed_callback!(
    ProfileAddBrowserExtensionCompletedHandler,
    ProfileAddBrowserExtensionCompletedHandler_Impl,
    ProfileAddBrowserExtensionCompletedHandlerClosure,
    ICoreWebView2ProfileAddBrowserExtensionCompletedHandler,
    ICoreWebView2ProfileAddBrowserExtensionCompletedHandler_Impl,
    HRESULT,
    Option<ICoreWebView2BrowserExtension>
);

event_callback!(
    ProfileDeletedEventHandler,
    ProfileDeletedEventHandler_Impl,
    ProfileDeletedEventHandlerClosure,
    ICoreWebView2ProfileDeletedEventHandler,
    ICoreWebView2ProfileDeletedEventHandler_Impl,
    Option<ICoreWebView2Profile>,
    Option<IUnknown>
);

completed_callback!(
    ProfileGetBrowserExtensionsCompletedHandler,
    ProfileGetBrowserExtensionsCompletedHandler_Impl,
    ProfileGetBrowserExtensionsCompletedHandlerClosure,
    ICoreWebView2ProfileGetBrowserExtensionsCompletedHandler,
    ICoreWebView2ProfileGetBrowserExtensionsCompletedHandler_Impl,
    HRESULT,
    Option<ICoreWebView2BrowserExtensionList>
);

event_callback!(
    NonClientRegionChangedEventHandler,
    NonClientRegionChangedEventHandler_Impl,
    NonClientRegionChangedEventHandlerClosure,
    ICoreWebView2NonClientRegionChangedEventHandler,
    ICoreWebView2NonClientRegionChangedEventHandler_Impl,
    Option<ICoreWebView2CompositionController>,
    Option<ICoreWebView2NonClientRegionChangedEventArgs>
);

event_callback!(
    FrameScreenCaptureStartingEventHandler,
    FrameScreenCaptureStartingEventHandler_Impl,
    FrameScreenCaptureStartingEventHandlerClosure,
    ICoreWebView2FrameScreenCaptureStartingEventHandler,
    ICoreWebView2FrameScreenCaptureStartingEventHandler_Impl,
    Option<ICoreWebView2Frame>,
    Option<ICoreWebView2ScreenCaptureStartingEventArgs>
);

event_callback!(
    NotificationCloseRequestedEventHandler,
    NotificationCloseRequestedEventHandler_Impl,
    NotificationCloseRequestedEventHandlerClosure,
    ICoreWebView2NotificationCloseRequestedEventHandler,
    ICoreWebView2NotificationCloseRequestedEventHandler_Impl,
    Option<ICoreWebView2Notification>,
    Option<IUnknown>
);

event_callback!(
    NotificationReceivedEventHandler,
    NotificationReceivedEventHandler_Impl,
    NotificationReceivedEventHandlerClosure,
    ICoreWebView2NotificationReceivedEventHandler,
    ICoreWebView2NotificationReceivedEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<ICoreWebView2NotificationReceivedEventArgs>
);

event_callback!(
    SaveAsUIShowingEventHandler,
    SaveAsUIShowingEventHandler_Impl,
    SaveAsUIShowingEventHandlerClosure,
    ICoreWebView2SaveAsUIShowingEventHandler,
    ICoreWebView2SaveAsUIShowingEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<ICoreWebView2SaveAsUIShowingEventArgs>
);

event_callback!(
    SaveFileSecurityCheckStartingEventHandler,
    SaveFileSecurityCheckStartingEventHandler_Impl,
    SaveFileSecurityCheckStartingEventHandlerClosure,
    ICoreWebView2SaveFileSecurityCheckStartingEventHandler,
    ICoreWebView2SaveFileSecurityCheckStartingEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<ICoreWebView2SaveFileSecurityCheckStartingEventArgs>
);

event_callback!(
    ScreenCaptureStartingEventHandler,
    ScreenCaptureStartingEventHandler_Impl,
    ScreenCaptureStartingEventHandlerClosure,
    ICoreWebView2ScreenCaptureStartingEventHandler,
    ICoreWebView2ScreenCaptureStartingEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<ICoreWebView2ScreenCaptureStartingEventArgs>
);

event_callback!(
    FrameChildFrameCreatedEventHandler,
    FrameChildFrameCreatedEventHandler_Impl,
    FrameChildFrameCreatedEventHandlerClosure,
    ICoreWebView2FrameChildFrameCreatedEventHandler,
    ICoreWebView2FrameChildFrameCreatedEventHandler_Impl,
    Option<ICoreWebView2Frame>,
    Option<ICoreWebView2FrameCreatedEventArgs>
);

event_callback!(
    FindActiveMatchIndexChangedEventHandler,
    FindActiveMatchIndexChangedEventHandler_Impl,
    FindActiveMatchIndexChangedEventHandlerClosure,
    ICoreWebView2FindActiveMatchIndexChangedEventHandler,
    ICoreWebView2FindActiveMatchIndexChangedEventHandler_Impl,
    Option<ICoreWebView2Find>,
    Option<IUnknown>
);

event_callback!(
    FindMatchCountChangedEventHandler,
    FindMatchCountChangedEventHandler_Impl,
    FindMatchCountChangedEventHandlerClosure,
    ICoreWebView2FindMatchCountChangedEventHandler,
    ICoreWebView2FindMatchCountChangedEventHandler_Impl,
    Option<ICoreWebView2Find>,
    Option<IUnknown>
);

completed_callback!(
    FindStartCompletedHandler,
    FindStartCompletedHandler_Impl,
    FindStartCompletedHandlerClosure,
    ICoreWebView2FindStartCompletedHandler,
    ICoreWebView2FindStartCompletedHandler_Impl,
    HRESULT
);

impl ClosureArg for COREWEBVIEW2_SAVE_AS_UI_RESULT {
    type Output = Self;
}

impl InvokeArg<'_> for COREWEBVIEW2_SAVE_AS_UI_RESULT {
    type Input = Self;

    fn convert(input: Self) -> Self {
        input
    }
}

completed_callback!(
    ShowSaveAsUICompletedHandler,
    ShowSaveAsUICompletedHandler_Impl,
    ShowSaveAsUICompletedHandlerClosure,
    ICoreWebView2ShowSaveAsUICompletedHandler,
    ICoreWebView2ShowSaveAsUICompletedHandler_Impl,
    HRESULT,
    COREWEBVIEW2_SAVE_AS_UI_RESULT
);

event_callback!(
    DragStartingEventHandler,
    DragStartingEventHandler_Impl,
    DragStartingEventHandlerClosure,
    ICoreWebView2DragStartingEventHandler,
    ICoreWebView2DragStartingEventHandler_Impl,
    Option<ICoreWebView2CompositionController>,
    Option<ICoreWebView2DragStartingEventArgs>
);

#[cfg(test)]
mod test {
    use std::collections::BTreeSet;

    use regex::Regex;

    use crate::declared_interfaces;

    #[test]
    fn all_implemented() {
        let contents = include_str!("callback.rs");
        let pattern = Regex::new(r#"(ICoreWebView2[A-Za-z0-9]+Handler)"#).expect("valid regex");
        let implemented: BTreeSet<&str> = contents
            .lines()
            .filter_map(|line| pattern.captures(line))
            .filter_map(|captures| captures.get(1))
            .map(|match_1| match_1.as_str())
            .collect();
        let all_declared_callbacks = declared_interfaces::all_declared_callbacks();
        let missing: Vec<_> = all_declared_callbacks
            .iter()
            .filter_map(|name| {
                if implemented.contains(name) {
                    None
                } else {
                    Some(name.to_string())
                }
            })
            .collect();
        let extra: Vec<_> = implemented
            .iter()
            .filter_map(|name| {
                if all_declared_callbacks.contains(name) {
                    None
                } else {
                    Some(name.to_string())
                }
            })
            .collect();
        assert!(
            missing.is_empty() && extra.is_empty(),
            "missing: {missing:?}\nextra: {extra:?}"
        );
    }
}
