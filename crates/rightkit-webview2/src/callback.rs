use windows::{
    core::{implement, IUnknown, Interface, Ref, BOOL, HRESULT, PCWSTR},
    Win32::System::Com::IStream,
};

use crate::{pwstr::string_from_pcwstr, Microsoft::Web::WebView2::Win32::*};

/// Replaces upstream's `#[completed_callback]` attribute (`webview2-com-macros` 0.8.1). The names the
/// proc macro derived from the struct name are passed in, because `macro_rules!` cannot join identifiers.
///
/// Each handler's `#[implement]` struct is written beside its call, not inside these macros:
/// `windows-implement` spells a `'found` label and its `break`s with different spans, which label
/// hygiene rejects when the attribute comes from a `macro_rules!` body.
macro_rules! completed_callback {
    (
        $name:ident, $name_impl:ident, $closure:ident, $interface:ident, $interface_impl:ident,
        $arg_1:ty, $arg_2:ty
    ) => {
        type $closure = CompletedClosure<$arg_1, $arg_2>;

        completed_callback!(@common $name, $closure, $interface, (arg_1, arg_2));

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

        completed_callback!(@common $name, $closure, $interface, (arg_1));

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
    (@common $name:ident, $closure:ident, $interface:ident, ($($arg:ident),+)) => {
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

        impl $name {
            pub fn create(closure: $closure) -> $interface {
                Self(closure.into()).into()
            }
        }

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

/// Implementation of [`ICoreWebView2IsDefaultDownloadDialogOpenChangedEventHandler_Impl`].
#[implement(ICoreWebView2IsDefaultDownloadDialogOpenChangedEventHandler)]
pub struct IsDefaultDownloadDialogOpenChangedEventHandler(
    ::std::cell::UnsafeCell<IsDefaultDownloadDialogOpenChangedEventHandlerClosure>,
);
event_callback!(
    IsDefaultDownloadDialogOpenChangedEventHandler,
    IsDefaultDownloadDialogOpenChangedEventHandler_Impl,
    IsDefaultDownloadDialogOpenChangedEventHandlerClosure,
    ICoreWebView2IsDefaultDownloadDialogOpenChangedEventHandler,
    ICoreWebView2IsDefaultDownloadDialogOpenChangedEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<IUnknown>
);

/// Implementation of [`ICoreWebView2IsDocumentPlayingAudioChangedEventHandler_Impl`].
#[implement(ICoreWebView2IsDocumentPlayingAudioChangedEventHandler)]
pub struct IsDocumentPlayingAudioChangedEventHandler(
    ::std::cell::UnsafeCell<IsDocumentPlayingAudioChangedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2IsMutedChangedEventHandler_Impl`].
#[implement(ICoreWebView2IsMutedChangedEventHandler)]
pub struct IsMutedChangedEventHandler(::std::cell::UnsafeCell<IsMutedChangedEventHandlerClosure>);
event_callback!(
    IsMutedChangedEventHandler,
    IsMutedChangedEventHandler_Impl,
    IsMutedChangedEventHandlerClosure,
    ICoreWebView2IsMutedChangedEventHandler,
    ICoreWebView2IsMutedChangedEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<IUnknown>
);

/// Implementation of [`ICoreWebView2CreateCoreWebView2EnvironmentCompletedHandler_Impl`].
#[implement(ICoreWebView2CreateCoreWebView2EnvironmentCompletedHandler)]
pub struct CreateCoreWebView2EnvironmentCompletedHandler(
    ::std::cell::UnsafeCell<Option<CreateCoreWebView2EnvironmentCompletedHandlerClosure>>,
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

/// Implementation of [`ICoreWebView2CreateCoreWebView2ControllerCompletedHandler_Impl`].
#[implement(ICoreWebView2CreateCoreWebView2ControllerCompletedHandler)]
pub struct CreateCoreWebView2ControllerCompletedHandler(
    ::std::cell::UnsafeCell<Option<CreateCoreWebView2ControllerCompletedHandlerClosure>>,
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

/// Implementation of [`ICoreWebView2NewBrowserVersionAvailableEventHandler_Impl`].
#[implement(ICoreWebView2NewBrowserVersionAvailableEventHandler)]
pub struct NewBrowserVersionAvailableEventHandler(
    ::std::cell::UnsafeCell<NewBrowserVersionAvailableEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2CreateCoreWebView2CompositionControllerCompletedHandler_Impl`].
#[implement(ICoreWebView2CreateCoreWebView2CompositionControllerCompletedHandler)]
pub struct CreateCoreWebView2CompositionControllerCompletedHandler(
    ::std::cell::UnsafeCell<Option<CreateCoreWebView2CompositionControllerCompletedHandlerClosure>>,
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

/// Implementation of [`ICoreWebView2CursorChangedEventHandler_Impl`].
#[implement(ICoreWebView2CursorChangedEventHandler)]
pub struct CursorChangedEventHandler(::std::cell::UnsafeCell<CursorChangedEventHandlerClosure>);
event_callback!(
    CursorChangedEventHandler,
    CursorChangedEventHandler_Impl,
    CursorChangedEventHandlerClosure,
    ICoreWebView2CursorChangedEventHandler,
    ICoreWebView2CursorChangedEventHandler_Impl,
    Option<ICoreWebView2CompositionController>,
    Option<IUnknown>
);

/// Implementation of [`ICoreWebView2ZoomFactorChangedEventHandler_Impl`].
#[implement(ICoreWebView2ZoomFactorChangedEventHandler)]
pub struct ZoomFactorChangedEventHandler(
    ::std::cell::UnsafeCell<ZoomFactorChangedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2MoveFocusRequestedEventHandler_Impl`].
#[implement(ICoreWebView2MoveFocusRequestedEventHandler)]
pub struct MoveFocusRequestedEventHandler(
    ::std::cell::UnsafeCell<MoveFocusRequestedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2FocusChangedEventHandler_Impl`].
#[implement(ICoreWebView2FocusChangedEventHandler)]
pub struct FocusChangedEventHandler(::std::cell::UnsafeCell<FocusChangedEventHandlerClosure>);
event_callback!(
    FocusChangedEventHandler,
    FocusChangedEventHandler_Impl,
    FocusChangedEventHandlerClosure,
    ICoreWebView2FocusChangedEventHandler,
    ICoreWebView2FocusChangedEventHandler_Impl,
    Option<ICoreWebView2Controller>,
    Option<IUnknown>
);

/// Implementation of [`ICoreWebView2AcceleratorKeyPressedEventHandler_Impl`].
#[implement(ICoreWebView2AcceleratorKeyPressedEventHandler)]
pub struct AcceleratorKeyPressedEventHandler(
    ::std::cell::UnsafeCell<AcceleratorKeyPressedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2ProcessInfosChangedEventHandler_Impl`].
#[implement(ICoreWebView2ProcessInfosChangedEventHandler)]
pub struct ProcessInfosChangedEventHandler(
    ::std::cell::UnsafeCell<ProcessInfosChangedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2RasterizationScaleChangedEventHandler_Impl`].
#[implement(ICoreWebView2RasterizationScaleChangedEventHandler)]
pub struct RasterizationScaleChangedEventHandler(
    ::std::cell::UnsafeCell<RasterizationScaleChangedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2NavigationStartingEventHandler_Impl`].
#[implement(ICoreWebView2NavigationStartingEventHandler)]
pub struct NavigationStartingEventHandler(
    ::std::cell::UnsafeCell<NavigationStartingEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2ContentLoadingEventHandler_Impl`].
#[implement(ICoreWebView2ContentLoadingEventHandler)]
pub struct ContentLoadingEventHandler(::std::cell::UnsafeCell<ContentLoadingEventHandlerClosure>);
event_callback!(
    ContentLoadingEventHandler,
    ContentLoadingEventHandler_Impl,
    ContentLoadingEventHandlerClosure,
    ICoreWebView2ContentLoadingEventHandler,
    ICoreWebView2ContentLoadingEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<ICoreWebView2ContentLoadingEventArgs>
);

/// Implementation of [`ICoreWebView2SourceChangedEventHandler_Impl`].
#[implement(ICoreWebView2SourceChangedEventHandler)]
pub struct SourceChangedEventHandler(::std::cell::UnsafeCell<SourceChangedEventHandlerClosure>);
event_callback!(
    SourceChangedEventHandler,
    SourceChangedEventHandler_Impl,
    SourceChangedEventHandlerClosure,
    ICoreWebView2SourceChangedEventHandler,
    ICoreWebView2SourceChangedEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<ICoreWebView2SourceChangedEventArgs>
);

/// Implementation of [`ICoreWebView2DOMContentLoadedEventHandler_Impl`].
#[implement(ICoreWebView2DOMContentLoadedEventHandler)]
pub struct DOMContentLoadedEventHandler(
    ::std::cell::UnsafeCell<DOMContentLoadedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2HistoryChangedEventHandler_Impl`].
#[implement(ICoreWebView2HistoryChangedEventHandler)]
pub struct HistoryChangedEventHandler(::std::cell::UnsafeCell<HistoryChangedEventHandlerClosure>);
event_callback!(
    HistoryChangedEventHandler,
    HistoryChangedEventHandler_Impl,
    HistoryChangedEventHandlerClosure,
    ICoreWebView2HistoryChangedEventHandler,
    ICoreWebView2HistoryChangedEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<IUnknown>
);

/// Implementation of [`ICoreWebView2NavigationCompletedEventHandler_Impl`].
#[implement(ICoreWebView2NavigationCompletedEventHandler)]
pub struct NavigationCompletedEventHandler(
    ::std::cell::UnsafeCell<NavigationCompletedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2ScriptDialogOpeningEventHandler_Impl`].
#[implement(ICoreWebView2ScriptDialogOpeningEventHandler)]
pub struct ScriptDialogOpeningEventHandler(
    ::std::cell::UnsafeCell<ScriptDialogOpeningEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2PermissionRequestedEventHandler_Impl`].
#[implement(ICoreWebView2PermissionRequestedEventHandler)]
pub struct PermissionRequestedEventHandler(
    ::std::cell::UnsafeCell<PermissionRequestedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2GetNonDefaultPermissionSettingsCompletedHandler_Impl`].
#[implement(ICoreWebView2GetNonDefaultPermissionSettingsCompletedHandler)]
pub struct GetNonDefaultPermissionSettingsCompletedHandler(
    ::std::cell::UnsafeCell<Option<GetNonDefaultPermissionSettingsCompletedHandlerClosure>>,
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

/// Implementation of [`ICoreWebView2SetPermissionStateCompletedHandler_Impl`].
#[implement(ICoreWebView2SetPermissionStateCompletedHandler)]
pub struct SetPermissionStateCompletedHandler(
    ::std::cell::UnsafeCell<Option<SetPermissionStateCompletedHandlerClosure>>,
);
completed_callback!(
    SetPermissionStateCompletedHandler,
    SetPermissionStateCompletedHandler_Impl,
    SetPermissionStateCompletedHandlerClosure,
    ICoreWebView2SetPermissionStateCompletedHandler,
    ICoreWebView2SetPermissionStateCompletedHandler_Impl,
    HRESULT
);

/// Implementation of [`ICoreWebView2ProcessFailedEventHandler_Impl`].
#[implement(ICoreWebView2ProcessFailedEventHandler)]
pub struct ProcessFailedEventHandler(::std::cell::UnsafeCell<ProcessFailedEventHandlerClosure>);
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

/// Implementation of [`ICoreWebView2PrintCompletedHandler_Impl`].
#[implement(ICoreWebView2PrintCompletedHandler)]
pub struct PrintCompletedHandler(::std::cell::UnsafeCell<Option<PrintCompletedHandlerClosure>>);
completed_callback!(
    PrintCompletedHandler,
    PrintCompletedHandler_Impl,
    PrintCompletedHandlerClosure,
    ICoreWebView2PrintCompletedHandler,
    ICoreWebView2PrintCompletedHandler_Impl,
    HRESULT,
    COREWEBVIEW2_PRINT_STATUS
);

/// Implementation of [`ICoreWebView2PrintToPdfCompletedHandler_Impl`].
#[implement(ICoreWebView2PrintToPdfCompletedHandler)]
pub struct PrintToPdfCompletedHandler(
    ::std::cell::UnsafeCell<Option<PrintToPdfCompletedHandlerClosure>>,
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

/// Implementation of [`ICoreWebView2PrintToPdfStreamCompletedHandler_Impl`].
#[implement(ICoreWebView2PrintToPdfStreamCompletedHandler)]
pub struct PrintToPdfStreamCompletedHandler(
    ::std::cell::UnsafeCell<Option<PrintToPdfStreamCompletedHandlerClosure>>,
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

/// Implementation of [`ICoreWebView2AddScriptToExecuteOnDocumentCreatedCompletedHandler_Impl`].
#[implement(ICoreWebView2AddScriptToExecuteOnDocumentCreatedCompletedHandler)]
pub struct AddScriptToExecuteOnDocumentCreatedCompletedHandler(
    ::std::cell::UnsafeCell<Option<AddScriptToExecuteOnDocumentCreatedCompletedHandlerClosure>>,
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

/// Implementation of [`ICoreWebView2ExecuteScriptCompletedHandler_Impl`].
#[implement(ICoreWebView2ExecuteScriptCompletedHandler)]
pub struct ExecuteScriptCompletedHandler(
    ::std::cell::UnsafeCell<Option<ExecuteScriptCompletedHandlerClosure>>,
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

/// Implementation of [`ICoreWebView2CapturePreviewCompletedHandler_Impl`].
#[implement(ICoreWebView2CapturePreviewCompletedHandler)]
pub struct CapturePreviewCompletedHandler(
    ::std::cell::UnsafeCell<Option<CapturePreviewCompletedHandlerClosure>>,
);
completed_callback!(
    CapturePreviewCompletedHandler,
    CapturePreviewCompletedHandler_Impl,
    CapturePreviewCompletedHandlerClosure,
    ICoreWebView2CapturePreviewCompletedHandler,
    ICoreWebView2CapturePreviewCompletedHandler_Impl,
    HRESULT
);

/// Implementation of [`ICoreWebView2WebMessageReceivedEventHandler_Impl`].
#[implement(ICoreWebView2WebMessageReceivedEventHandler)]
pub struct WebMessageReceivedEventHandler(
    ::std::cell::UnsafeCell<WebMessageReceivedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2CallDevToolsProtocolMethodCompletedHandler_Impl`].
#[implement(ICoreWebView2CallDevToolsProtocolMethodCompletedHandler)]
pub struct CallDevToolsProtocolMethodCompletedHandler(
    ::std::cell::UnsafeCell<Option<CallDevToolsProtocolMethodCompletedHandlerClosure>>,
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

/// Implementation of [`ICoreWebView2NewWindowRequestedEventHandler_Impl`].
#[implement(ICoreWebView2NewWindowRequestedEventHandler)]
pub struct NewWindowRequestedEventHandler(
    ::std::cell::UnsafeCell<NewWindowRequestedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2DocumentTitleChangedEventHandler_Impl`].
#[implement(ICoreWebView2DocumentTitleChangedEventHandler)]
pub struct DocumentTitleChangedEventHandler(
    ::std::cell::UnsafeCell<DocumentTitleChangedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2ContainsFullScreenElementChangedEventHandler_Impl`].
#[implement(ICoreWebView2ContainsFullScreenElementChangedEventHandler)]
pub struct ContainsFullScreenElementChangedEventHandler(
    ::std::cell::UnsafeCell<ContainsFullScreenElementChangedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2WebResourceRequestedEventHandler_Impl`].
#[implement(ICoreWebView2WebResourceRequestedEventHandler)]
pub struct WebResourceRequestedEventHandler(
    ::std::cell::UnsafeCell<WebResourceRequestedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2WebResourceResponseReceivedEventHandler_Impl`].
#[implement(ICoreWebView2WebResourceResponseReceivedEventHandler)]
pub struct WebResourceResponseReceivedEventHandler(
    ::std::cell::UnsafeCell<WebResourceResponseReceivedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2WebResourceResponseViewGetContentCompletedHandler_Impl`].
#[implement(ICoreWebView2WebResourceResponseViewGetContentCompletedHandler)]
pub struct WebResourceResponseViewGetContentCompletedHandler(
    ::std::cell::UnsafeCell<Option<WebResourceResponseViewGetContentCompletedHandlerClosure>>,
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

/// Implementation of [`ICoreWebView2WindowCloseRequestedEventHandler_Impl`].
#[implement(ICoreWebView2WindowCloseRequestedEventHandler)]
pub struct WindowCloseRequestedEventHandler(
    ::std::cell::UnsafeCell<WindowCloseRequestedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2DownloadStartingEventHandler_Impl`].
#[implement(ICoreWebView2DownloadStartingEventHandler)]
pub struct DownloadStartingEventHandler(
    ::std::cell::UnsafeCell<DownloadStartingEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2BytesReceivedChangedEventHandler_Impl`].
#[implement(ICoreWebView2BytesReceivedChangedEventHandler)]
pub struct BytesReceivedChangedEventHandler(
    ::std::cell::UnsafeCell<BytesReceivedChangedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2BrowserProcessExitedEventHandler_Impl`].
#[implement(ICoreWebView2BrowserProcessExitedEventHandler)]
pub struct BrowserProcessExitedEventHandler(
    ::std::cell::UnsafeCell<BrowserProcessExitedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2EstimatedEndTimeChangedEventHandler_Impl`].
#[implement(ICoreWebView2EstimatedEndTimeChangedEventHandler)]
pub struct EstimatedEndTimeChangedEventHandler(
    ::std::cell::UnsafeCell<EstimatedEndTimeChangedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2StateChangedEventHandler_Impl`].
#[implement(ICoreWebView2StateChangedEventHandler)]
pub struct StateChangedEventHandler(::std::cell::UnsafeCell<StateChangedEventHandlerClosure>);
event_callback!(
    StateChangedEventHandler,
    StateChangedEventHandler_Impl,
    StateChangedEventHandlerClosure,
    ICoreWebView2StateChangedEventHandler,
    ICoreWebView2StateChangedEventHandler_Impl,
    Option<ICoreWebView2DownloadOperation>,
    Option<IUnknown>
);

/// Implementation of [`ICoreWebView2DevToolsProtocolEventReceivedEventHandler_Impl`].
#[implement(ICoreWebView2DevToolsProtocolEventReceivedEventHandler)]
pub struct DevToolsProtocolEventReceivedEventHandler(
    ::std::cell::UnsafeCell<DevToolsProtocolEventReceivedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2FrameContentLoadingEventHandler_Impl`].
#[implement(ICoreWebView2FrameContentLoadingEventHandler)]
pub struct FrameContentLoadingEventHandler(
    ::std::cell::UnsafeCell<FrameContentLoadingEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2FrameCreatedEventHandler_Impl`].
#[implement(ICoreWebView2FrameCreatedEventHandler)]
pub struct FrameCreatedEventHandler(::std::cell::UnsafeCell<FrameCreatedEventHandlerClosure>);
event_callback!(
    FrameCreatedEventHandler,
    FrameCreatedEventHandler_Impl,
    FrameCreatedEventHandlerClosure,
    ICoreWebView2FrameCreatedEventHandler,
    ICoreWebView2FrameCreatedEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<ICoreWebView2FrameCreatedEventArgs>
);

/// Implementation of [`ICoreWebView2FrameDOMContentLoadedEventHandler_Impl`].
#[implement(ICoreWebView2FrameDOMContentLoadedEventHandler)]
pub struct FrameDOMContentLoadedEventHandler(
    ::std::cell::UnsafeCell<FrameDOMContentLoadedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2FrameDestroyedEventHandler_Impl`].
#[implement(ICoreWebView2FrameDestroyedEventHandler)]
pub struct FrameDestroyedEventHandler(::std::cell::UnsafeCell<FrameDestroyedEventHandlerClosure>);
event_callback!(
    FrameDestroyedEventHandler,
    FrameDestroyedEventHandler_Impl,
    FrameDestroyedEventHandlerClosure,
    ICoreWebView2FrameDestroyedEventHandler,
    ICoreWebView2FrameDestroyedEventHandler_Impl,
    Option<ICoreWebView2Frame>,
    Option<IUnknown>
);

/// Implementation of [`ICoreWebView2FrameNameChangedEventHandler_Impl`].
#[implement(ICoreWebView2FrameNameChangedEventHandler)]
pub struct FrameNameChangedEventHandler(
    ::std::cell::UnsafeCell<FrameNameChangedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2ClientCertificateRequestedEventHandler_Impl`].
#[implement(ICoreWebView2ClientCertificateRequestedEventHandler)]
pub struct ClientCertificateRequestedEventHandler(
    ::std::cell::UnsafeCell<ClientCertificateRequestedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2FrameNavigationCompletedEventHandler_Impl`].
#[implement(ICoreWebView2FrameNavigationCompletedEventHandler)]
pub struct FrameNavigationCompletedEventHandler(
    ::std::cell::UnsafeCell<Option<FrameNavigationCompletedEventHandlerClosure>>,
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

/// Implementation of [`ICoreWebView2FrameNavigationStartingEventHandler_Impl`].
#[implement(ICoreWebView2FrameNavigationStartingEventHandler)]
pub struct FrameNavigationStartingEventHandler(
    ::std::cell::UnsafeCell<FrameNavigationStartingEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2FrameWebMessageReceivedEventHandler_Impl`].
#[implement(ICoreWebView2FrameWebMessageReceivedEventHandler)]
pub struct FrameWebMessageReceivedEventHandler(
    ::std::cell::UnsafeCell<FrameWebMessageReceivedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2GetCookiesCompletedHandler_Impl`].
#[implement(ICoreWebView2GetCookiesCompletedHandler)]
pub struct GetCookiesCompletedHandler(
    ::std::cell::UnsafeCell<Option<GetCookiesCompletedHandlerClosure>>,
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

/// Implementation of [`ICoreWebView2TrySuspendCompletedHandler_Impl`].
#[implement(ICoreWebView2TrySuspendCompletedHandler)]
pub struct TrySuspendCompletedHandler(
    ::std::cell::UnsafeCell<Option<TrySuspendCompletedHandlerClosure>>,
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

/// Implementation of [`ICoreWebView2BasicAuthenticationRequestedEventHandler_Impl`].
#[implement(ICoreWebView2BasicAuthenticationRequestedEventHandler)]
pub struct BasicAuthenticationRequestedEventHandler(
    ::std::cell::UnsafeCell<BasicAuthenticationRequestedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2ContextMenuRequestedEventHandler_Impl`].
#[implement(ICoreWebView2ContextMenuRequestedEventHandler)]
pub struct ContextMenuRequestedEventHandler(
    ::std::cell::UnsafeCell<ContextMenuRequestedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2CustomItemSelectedEventHandler_Impl`].
#[implement(ICoreWebView2CustomItemSelectedEventHandler)]
pub struct CustomItemSelectedEventHandler(
    ::std::cell::UnsafeCell<CustomItemSelectedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2FramePermissionRequestedEventHandler_Impl`].
#[implement(ICoreWebView2FramePermissionRequestedEventHandler)]
pub struct FramePermissionRequestedEventHandler(
    ::std::cell::UnsafeCell<FramePermissionRequestedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2StatusBarTextChangedEventHandler_Impl`].
#[implement(ICoreWebView2StatusBarTextChangedEventHandler)]
pub struct StatusBarTextChangedEventHandler(
    ::std::cell::UnsafeCell<StatusBarTextChangedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2ClearBrowsingDataCompletedHandler_Impl`].
#[implement(ICoreWebView2ClearBrowsingDataCompletedHandler)]
pub struct ClearBrowsingDataCompletedHandler(
    ::std::cell::UnsafeCell<Option<ClearBrowsingDataCompletedHandlerClosure>>,
);
completed_callback!(
    ClearBrowsingDataCompletedHandler,
    ClearBrowsingDataCompletedHandler_Impl,
    ClearBrowsingDataCompletedHandlerClosure,
    ICoreWebView2ClearBrowsingDataCompletedHandler,
    ICoreWebView2ClearBrowsingDataCompletedHandler_Impl,
    HRESULT
);

/// Implementation of [`ICoreWebView2ClearServerCertificateErrorActionsCompletedHandler_Impl`].
#[implement(ICoreWebView2ClearServerCertificateErrorActionsCompletedHandler)]
pub struct ClearServerCertificateErrorActionsCompletedHandler(
    ::std::cell::UnsafeCell<Option<ClearServerCertificateErrorActionsCompletedHandlerClosure>>,
);
completed_callback!(
    ClearServerCertificateErrorActionsCompletedHandler,
    ClearServerCertificateErrorActionsCompletedHandler_Impl,
    ClearServerCertificateErrorActionsCompletedHandlerClosure,
    ICoreWebView2ClearServerCertificateErrorActionsCompletedHandler,
    ICoreWebView2ClearServerCertificateErrorActionsCompletedHandler_Impl,
    HRESULT
);

/// Implementation of [`ICoreWebView2ServerCertificateErrorDetectedEventHandler_Impl`].
#[implement(ICoreWebView2ServerCertificateErrorDetectedEventHandler)]
pub struct ServerCertificateErrorDetectedEventHandler(
    ::std::cell::UnsafeCell<ServerCertificateErrorDetectedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2FaviconChangedEventHandler_Impl`].
#[implement(ICoreWebView2FaviconChangedEventHandler)]
pub struct FaviconChangedEventHandler(::std::cell::UnsafeCell<FaviconChangedEventHandlerClosure>);
event_callback!(
    FaviconChangedEventHandler,
    FaviconChangedEventHandler_Impl,
    FaviconChangedEventHandlerClosure,
    ICoreWebView2FaviconChangedEventHandler,
    ICoreWebView2FaviconChangedEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<IUnknown>
);

/// Implementation of [`ICoreWebView2GetFaviconCompletedHandler_Impl`].
#[implement(ICoreWebView2GetFaviconCompletedHandler)]
pub struct GetFaviconCompletedHandler(
    ::std::cell::UnsafeCell<Option<GetFaviconCompletedHandlerClosure>>,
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

/// Implementation of [`ICoreWebView2LaunchingExternalUriSchemeEventHandler_Impl`].
#[implement(ICoreWebView2LaunchingExternalUriSchemeEventHandler)]
pub struct LaunchingExternalUriSchemeEventHandler(
    ::std::cell::UnsafeCell<LaunchingExternalUriSchemeEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2BrowserExtensionEnableCompletedHandler_Impl`].
#[implement(ICoreWebView2BrowserExtensionEnableCompletedHandler)]
pub struct BrowserExtensionEnableCompletedHandler(
    ::std::cell::UnsafeCell<Option<BrowserExtensionEnableCompletedHandlerClosure>>,
);
completed_callback!(
    BrowserExtensionEnableCompletedHandler,
    BrowserExtensionEnableCompletedHandler_Impl,
    BrowserExtensionEnableCompletedHandlerClosure,
    ICoreWebView2BrowserExtensionEnableCompletedHandler,
    ICoreWebView2BrowserExtensionEnableCompletedHandler_Impl,
    HRESULT
);

/// Implementation of [`ICoreWebView2BrowserExtensionRemoveCompletedHandler_Impl`].
#[implement(ICoreWebView2BrowserExtensionRemoveCompletedHandler)]
pub struct BrowserExtensionRemoveCompletedHandler(
    ::std::cell::UnsafeCell<Option<BrowserExtensionRemoveCompletedHandlerClosure>>,
);
completed_callback!(
    BrowserExtensionRemoveCompletedHandler,
    BrowserExtensionRemoveCompletedHandler_Impl,
    BrowserExtensionRemoveCompletedHandlerClosure,
    ICoreWebView2BrowserExtensionRemoveCompletedHandler,
    ICoreWebView2BrowserExtensionRemoveCompletedHandler_Impl,
    HRESULT
);

/// Implementation of [`ICoreWebView2ExecuteScriptWithResultCompletedHandler_Impl`].
#[implement(ICoreWebView2ExecuteScriptWithResultCompletedHandler)]
pub struct ExecuteScriptWithResultCompletedHandler(
    ::std::cell::UnsafeCell<Option<ExecuteScriptWithResultCompletedHandlerClosure>>,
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

/// Implementation of [`ICoreWebView2GetProcessExtendedInfosCompletedHandler_Impl`].
#[implement(ICoreWebView2GetProcessExtendedInfosCompletedHandler)]
pub struct GetProcessExtendedInfosCompletedHandler(
    ::std::cell::UnsafeCell<Option<GetProcessExtendedInfosCompletedHandlerClosure>>,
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

/// Implementation of [`ICoreWebView2ProfileAddBrowserExtensionCompletedHandler_Impl`].
#[implement(ICoreWebView2ProfileAddBrowserExtensionCompletedHandler)]
pub struct ProfileAddBrowserExtensionCompletedHandler(
    ::std::cell::UnsafeCell<Option<ProfileAddBrowserExtensionCompletedHandlerClosure>>,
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

/// Implementation of [`ICoreWebView2ProfileDeletedEventHandler_Impl`].
#[implement(ICoreWebView2ProfileDeletedEventHandler)]
pub struct ProfileDeletedEventHandler(::std::cell::UnsafeCell<ProfileDeletedEventHandlerClosure>);
event_callback!(
    ProfileDeletedEventHandler,
    ProfileDeletedEventHandler_Impl,
    ProfileDeletedEventHandlerClosure,
    ICoreWebView2ProfileDeletedEventHandler,
    ICoreWebView2ProfileDeletedEventHandler_Impl,
    Option<ICoreWebView2Profile>,
    Option<IUnknown>
);

/// Implementation of [`ICoreWebView2ProfileGetBrowserExtensionsCompletedHandler_Impl`].
#[implement(ICoreWebView2ProfileGetBrowserExtensionsCompletedHandler)]
pub struct ProfileGetBrowserExtensionsCompletedHandler(
    ::std::cell::UnsafeCell<Option<ProfileGetBrowserExtensionsCompletedHandlerClosure>>,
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

/// Implementation of [`ICoreWebView2NonClientRegionChangedEventHandler_Impl`].
#[implement(ICoreWebView2NonClientRegionChangedEventHandler)]
pub struct NonClientRegionChangedEventHandler(
    ::std::cell::UnsafeCell<NonClientRegionChangedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2FrameScreenCaptureStartingEventHandler_Impl`].
#[implement(ICoreWebView2FrameScreenCaptureStartingEventHandler)]
pub struct FrameScreenCaptureStartingEventHandler(
    ::std::cell::UnsafeCell<FrameScreenCaptureStartingEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2NotificationCloseRequestedEventHandler_Impl`].
#[implement(ICoreWebView2NotificationCloseRequestedEventHandler)]
pub struct NotificationCloseRequestedEventHandler(
    ::std::cell::UnsafeCell<NotificationCloseRequestedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2NotificationReceivedEventHandler_Impl`].
#[implement(ICoreWebView2NotificationReceivedEventHandler)]
pub struct NotificationReceivedEventHandler(
    ::std::cell::UnsafeCell<NotificationReceivedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2SaveAsUIShowingEventHandler_Impl`].
#[implement(ICoreWebView2SaveAsUIShowingEventHandler)]
pub struct SaveAsUIShowingEventHandler(::std::cell::UnsafeCell<SaveAsUIShowingEventHandlerClosure>);
event_callback!(
    SaveAsUIShowingEventHandler,
    SaveAsUIShowingEventHandler_Impl,
    SaveAsUIShowingEventHandlerClosure,
    ICoreWebView2SaveAsUIShowingEventHandler,
    ICoreWebView2SaveAsUIShowingEventHandler_Impl,
    Option<ICoreWebView2>,
    Option<ICoreWebView2SaveAsUIShowingEventArgs>
);

/// Implementation of [`ICoreWebView2SaveFileSecurityCheckStartingEventHandler_Impl`].
#[implement(ICoreWebView2SaveFileSecurityCheckStartingEventHandler)]
pub struct SaveFileSecurityCheckStartingEventHandler(
    ::std::cell::UnsafeCell<SaveFileSecurityCheckStartingEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2ScreenCaptureStartingEventHandler_Impl`].
#[implement(ICoreWebView2ScreenCaptureStartingEventHandler)]
pub struct ScreenCaptureStartingEventHandler(
    ::std::cell::UnsafeCell<ScreenCaptureStartingEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2FrameChildFrameCreatedEventHandler_Impl`].
#[implement(ICoreWebView2FrameChildFrameCreatedEventHandler)]
pub struct FrameChildFrameCreatedEventHandler(
    ::std::cell::UnsafeCell<FrameChildFrameCreatedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2FindActiveMatchIndexChangedEventHandler_Impl`].
#[implement(ICoreWebView2FindActiveMatchIndexChangedEventHandler)]
pub struct FindActiveMatchIndexChangedEventHandler(
    ::std::cell::UnsafeCell<FindActiveMatchIndexChangedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2FindMatchCountChangedEventHandler_Impl`].
#[implement(ICoreWebView2FindMatchCountChangedEventHandler)]
pub struct FindMatchCountChangedEventHandler(
    ::std::cell::UnsafeCell<FindMatchCountChangedEventHandlerClosure>,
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

/// Implementation of [`ICoreWebView2FindStartCompletedHandler_Impl`].
#[implement(ICoreWebView2FindStartCompletedHandler)]
pub struct FindStartCompletedHandler(
    ::std::cell::UnsafeCell<Option<FindStartCompletedHandlerClosure>>,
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

/// Implementation of [`ICoreWebView2ShowSaveAsUICompletedHandler_Impl`].
#[implement(ICoreWebView2ShowSaveAsUICompletedHandler)]
pub struct ShowSaveAsUICompletedHandler(
    ::std::cell::UnsafeCell<Option<ShowSaveAsUICompletedHandlerClosure>>,
);
completed_callback!(
    ShowSaveAsUICompletedHandler,
    ShowSaveAsUICompletedHandler_Impl,
    ShowSaveAsUICompletedHandlerClosure,
    ICoreWebView2ShowSaveAsUICompletedHandler,
    ICoreWebView2ShowSaveAsUICompletedHandler_Impl,
    HRESULT,
    COREWEBVIEW2_SAVE_AS_UI_RESULT
);

/// Implementation of [`ICoreWebView2DragStartingEventHandler_Impl`].
#[implement(ICoreWebView2DragStartingEventHandler)]
pub struct DragStartingEventHandler(::std::cell::UnsafeCell<DragStartingEventHandlerClosure>);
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
