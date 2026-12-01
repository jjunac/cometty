//! Route macOS AppKit termination requests (Dock Quit, `Cmd+Tab → Q`, Apple
//! Events) through the app's close-confirmation guard without replacing
//! winit's `NSApplicationDelegate`.
//!
//! Menu-bar `Cmd+Q` is handled directly via `MenuAction::Quit`, so this hook
//! covers external `-[NSApplication terminate:]` paths. It installs an
//! ivar-free direct subclass on winit's existing delegate instance (the same
//! isolated pattern as `platform::titlebar`) implementing
//! `applicationShouldTerminate:`.
//!
//! When confirmation is enabled and the quit is not a macOS system
//! logout/restart/shutdown, `applicationShouldTerminate:` wakes the event loop
//! with `UserEvent::TerminateRequested` and returns `NSTerminateCancel` so the
//! in-app egui modal runs in normal `NSDefaultRunLoopMode` (returning
//! `NSTerminateLater` would enter `NSModalPanelRunLoopMode`, where standard
//! non-modal windows do not receive normal input). If no foreground jobs are
//! running, `App` exits immediately via `event_loop.exit()`.

use std::ffi::CStr;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, OnceLock};

use anyhow::{Context, ensure};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, ClassBuilder, Sel};
use objc2::{MainThreadMarker, msg_send, sel};
use objc2_app_kit::{NSApplication, NSApplicationTerminateReply};
use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventManager};

use crate::config::ConfirmCloseMode;

type DelegateClass = OnceLock<Option<&'static AnyClass>>;
static DELEGATE_CLASS: DelegateClass = OnceLock::new();

static CONFIRM_MODE: AtomicU8 = AtomicU8::new(encode_mode(ConfirmCloseMode::Running));
static EXITING: AtomicBool = AtomicBool::new(false);
static WAKE: OnceLock<Arc<dyn Fn() + Send + Sync>> = OnceLock::new();

/// Apple Event `kAEQuitReason` (`'why?'`) attribute/parameter keyword.
const K_AE_QUIT_REASON: u32 = u32::from_be_bytes(*b"why?");
/// macOS logout/restart/shutdown `kAEQuitReason` enum codes (`AERegistry.h`).
const K_AE_LOG_OUT: u32 = u32::from_be_bytes(*b"logo");
const K_AE_REALLY_LOG_OUT: u32 = u32::from_be_bytes(*b"rlgo");
const K_AE_RESTART: u32 = u32::from_be_bytes(*b"rest");
const K_AE_SHUT_DOWN: u32 = u32::from_be_bytes(*b"shut");

const fn encode_mode(mode: ConfirmCloseMode) -> u8 {
    match mode {
        ConfirmCloseMode::Never => 0,
        ConfirmCloseMode::Running => 1,
        ConfirmCloseMode::Always => 2,
    }
}

fn decode_mode(raw: u8) -> ConfirmCloseMode {
    match raw {
        0 => ConfirmCloseMode::Never,
        2 => ConfirmCloseMode::Always,
        _ => ConfirmCloseMode::Running,
    }
}

/// Keep the termination hook in sync with `[window] confirm_close`.
pub(crate) fn set_mode(mode: ConfirmCloseMode) {
    CONFIRM_MODE.store(encode_mode(mode), Ordering::Relaxed);
}

/// Record that the app has entered `ApplicationHandler::exiting()`, so any
/// subsequent AppKit termination query returns `NSTerminateNow`.
pub(crate) fn mark_exiting() {
    EXITING.store(true, Ordering::Release);
}

/// Unhide and activate the macOS app so a confirmation dialog triggered while
/// hidden (`Cmd+H`) or unfocused (Dock Quit / `Cmd+Tab → Q`) becomes visible.
pub(crate) fn activate_app() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    app.unhide(None);
    // `activate()` requires macOS 14+; Cometty targets macOS 13+.
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);
}

/// Install once on the main thread from `resumed()`. `wake` must clone the
/// shared `Arc<EventLoopProxy>`, never the proxy itself.
pub(crate) fn install(wake: Arc<dyn Fn() + Send + Sync>) -> anyhow::Result<()> {
    let mtm = MainThreadMarker::new().context("termination hook requires the main thread")?;
    let _ = WAKE.set(wake);
    let app = NSApplication::sharedApplication(mtm);
    let delegate = app.delegate().context("NSApplication has no delegate")?;
    let delegate_obj: &AnyObject = delegate.as_ref();
    let changed = install_on_delegate(
        delegate_obj,
        &DELEGATE_CLASS,
        c"ComettyAppTerminationDelegate",
    )?;
    if changed {
        // Refresh NSApplication's cached `respondsToSelector:` delegate flags
        // so AppKit starts invoking `applicationShouldTerminate:`. Keeping
        // `delegate` retained here prevents deallocation while toggling.
        app.setDelegate(None);
        app.setDelegate(Some(&delegate));
    }
    Ok(())
}

/// Returns `Ok(true)` when the delegate's class changed to the subclass,
/// `Ok(false)` when already installed.
fn install_on_delegate(
    delegate: &AnyObject,
    slot: &DelegateClass,
    name: &CStr,
) -> anyhow::Result<bool> {
    let original = delegate.class();
    let subclass = slot
        .get_or_init(|| {
            let mut class = ClassBuilder::new(name, original)?;
            // SAFETY: `applicationShouldTerminate:` takes one `NSApplication*`
            // argument and returns `NSApplicationTerminateReply` (`NSUInteger`).
            // No ivars, deallocator, or winit delegate methods are replaced.
            unsafe {
                class.add_method(
                    sel!(applicationShouldTerminate:),
                    should_terminate
                        as extern "C" fn(_, Sel, *const AnyObject) -> NSApplicationTerminateReply,
                );
            }
            Some(class.register())
        })
        .context("could not register the app termination delegate subclass")?;
    if original == subclass {
        return Ok(false);
    }
    ensure!(
        subclass.superclass() == Some(original),
        "unexpected app delegate class"
    );
    ensure!(
        subclass.instance_size() == original.instance_size(),
        "termination delegate subclass changed instance layout"
    );
    // SAFETY: ivar-free direct subclass with identical instance size and ABI;
    // `delegate.is_kind_of::<WinitApplicationDelegate>()` stays true. Runs on
    // the main thread during startup before external termination events.
    let previous = unsafe { AnyObject::set_class(delegate, subclass) };
    assert_eq!(
        previous, original,
        "app delegate class changed during setup"
    );
    Ok(true)
}

fn is_system_shutdown_reason(code: u32) -> bool {
    matches!(
        code,
        K_AE_LOG_OUT | K_AE_REALLY_LOG_OUT | K_AE_RESTART | K_AE_SHUT_DOWN
    )
}

fn is_system_shutdown_event() -> bool {
    let manager = NSAppleEventManager::sharedAppleEventManager();
    let Some(event) = manager.currentAppleEvent() else {
        return false;
    };
    // SAFETY: `attributeDescriptorForKeyword:` and `paramDescriptorForKeyword:`
    // take a 32-bit `AEKeyword` (`u32`) and return nullable
    // `NSAppleEventDescriptor*`.
    let reason: Option<Retained<NSAppleEventDescriptor>> = unsafe {
        let attr: Option<Retained<NSAppleEventDescriptor>> =
            msg_send![&*event, attributeDescriptorForKeyword: K_AE_QUIT_REASON];
        attr.or_else(|| msg_send![&*event, paramDescriptorForKeyword: K_AE_QUIT_REASON])
    };
    let Some(reason) = reason else {
        return false;
    };
    // SAFETY: `enumCodeValue` returns `OSType` (`u32`).
    let code: u32 = unsafe { msg_send![&*reason, enumCodeValue] };
    is_system_shutdown_reason(code)
}

/// Pure policy behind `applicationShouldTerminate:`: returns `true` for
/// `NSTerminateNow`, or `false` to wake the event loop and return
/// `NSTerminateCancel`.
fn should_terminate_now(
    mode: ConfirmCloseMode,
    exiting: bool,
    is_system_shutdown: bool,
    has_wake: bool,
) -> bool {
    exiting || mode == ConfirmCloseMode::Never || is_system_shutdown || !has_wake
}

extern "C" fn should_terminate(
    _: &AnyObject,
    _: Sel,
    _sender: *const AnyObject,
) -> NSApplicationTerminateReply {
    let mode = decode_mode(CONFIRM_MODE.load(Ordering::Relaxed));
    let exiting = EXITING.load(Ordering::Acquire);
    let system_shutdown = is_system_shutdown_event();
    let wake = WAKE.get();
    if should_terminate_now(mode, exiting, system_shutdown, wake.is_some()) {
        return NSApplicationTerminateReply::TerminateNow;
    }
    if let Some(wake) = wake {
        wake();
    }
    NSApplicationTerminateReply::TerminateCancel
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2::ClassType;
    use objc2::runtime::NSObject;

    #[test]
    fn termination_decision_respects_mode_exiting_system_shutdown_and_wake() {
        // Mode Never always terminates immediately.
        assert!(should_terminate_now(
            ConfirmCloseMode::Never,
            false,
            false,
            true
        ));
        // Already exiting always terminates immediately.
        assert!(should_terminate_now(
            ConfirmCloseMode::Running,
            true,
            false,
            true
        ));
        assert!(should_terminate_now(
            ConfirmCloseMode::Always,
            true,
            false,
            true
        ));
        // macOS logout / restart / shutdown is never aborted.
        assert!(should_terminate_now(
            ConfirmCloseMode::Running,
            false,
            true,
            true
        ));
        assert!(should_terminate_now(
            ConfirmCloseMode::Always,
            false,
            true,
            true
        ));
        // Missing wake falls back safely to immediate termination.
        assert!(should_terminate_now(
            ConfirmCloseMode::Running,
            false,
            false,
            false
        ));
        // Normal user quit (Dock / Cmd+Tab Q) with guard active defers to App.
        assert!(!should_terminate_now(
            ConfirmCloseMode::Running,
            false,
            false,
            true
        ));
        assert!(!should_terminate_now(
            ConfirmCloseMode::Always,
            false,
            false,
            true
        ));
    }

    #[test]
    fn shutdown_reason_codes_match_macos_ae_constants() {
        for reason in [
            K_AE_LOG_OUT,
            K_AE_REALLY_LOG_OUT,
            K_AE_RESTART,
            K_AE_SHUT_DOWN,
        ] {
            assert!(is_system_shutdown_reason(reason));
        }
        assert!(!is_system_shutdown_reason(0));
        assert!(!is_system_shutdown_reason(u32::from_be_bytes(*b"quit")));
    }

    #[test]
    fn mode_encoding_roundtrips_all_modes() {
        for mode in ConfirmCloseMode::ALL {
            assert_eq!(decode_mode(encode_mode(mode)), mode);
        }
    }

    #[test]
    fn delegate_subclass_preserves_layout_inheritance_and_is_idempotent() {
        let mut class = ClassBuilder::new(c"ComettyTerminateTestBase", NSObject::class()).unwrap();
        class.add_ivar::<usize>(c"comettyDelegateState");
        let base = class.register();
        // SAFETY: inherits NSObject's owning `new` constructor.
        let delegate: Retained<NSObject> = unsafe { msg_send![base, new] };
        let other: Retained<NSObject> = unsafe { msg_send![base, new] };
        let ivar = base.instance_variable(c"comettyDelegateState").unwrap();
        // SAFETY: `base` defines this usize ivar on `delegate`.
        unsafe { ivar.load_ptr::<usize>(&delegate).write(0xbeef) };

        let slot = DelegateClass::new();
        assert!(
            install_on_delegate(&delegate, &slot, c"ComettyTerminateTestSub").unwrap(),
            "first install changes class"
        );
        let sub = delegate.class();
        assert_eq!(sub.superclass(), Some(base));
        assert_eq!(sub.instance_size(), base.instance_size());
        assert_eq!(other.class(), base, "unrelated instances are untouched");
        // SAFETY: `isKindOfClass:` matches how winit validates its delegate.
        let is_kind: bool = unsafe { msg_send![&*delegate, isKindOfClass: base] };
        assert!(
            is_kind,
            "winit is_kind_of::<ApplicationDelegate>() stays true"
        );
        // SAFETY: same instance size and inherited ivar layout.
        assert_eq!(unsafe { ivar.load_ptr::<usize>(&delegate).read() }, 0xbeef);
        assert!(
            !install_on_delegate(&delegate, &slot, c"ComettyTerminateTestSub").unwrap(),
            "second install is idempotent"
        );
        // SAFETY: selector matches our registered method ABI; WAKE is unset in
        // this windowless test, so it safely returns TerminateNow.
        let reply: NSApplicationTerminateReply = unsafe {
            msg_send![&*delegate, applicationShouldTerminate: std::ptr::null::<AnyObject>()]
        };
        assert_eq!(reply, NSApplicationTerminateReply::TerminateNow);

        let incompatible = NSObject::new();
        assert!(install_on_delegate(&incompatible, &slot, c"ComettyTerminateTestSub").is_err());
        assert_eq!(incompatible.class(), NSObject::class());
    }
}
